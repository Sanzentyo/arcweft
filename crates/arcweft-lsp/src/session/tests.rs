use super::*;
use crate::custom::ArcweftCustomRequest;
use crate::requests::SignatureRequestRuntime;
use crate::test_support::{TestProject, file_uri};
use arcweft_adapter_metadata::{
    AdapterFunctionExport, AdapterMetadata, AdapterParameter, AdapterTarget, AdapterTypeExport,
    AdapterTypeField, AdapterTypeShape, FunctionPurity,
};
use arcweft_manifest_model::{
    AdapterOpaqueTypeProducerId, AdapterTypeName, FieldName, FunctionName, ManifestVisibility,
    RawDigest, TypeReference,
};
use lsp_server::{Connection, Message};
use lsp_types::{
    ClientCapabilities, CodeActionContext, DidChangeTextDocumentParams,
    DidChangeWatchedFilesParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    GotoDefinitionResponse, InlayHint, InlayHintLabel, PartialResultParams, Position, Range,
    SignatureHelp, SignatureHelpParams, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, TextDocumentPositionParams, Uri, VersionedTextDocumentIdentifier,
    WorkDoneProgressParams,
};
use std::sync::{Arc, RwLock};

const ADAPTER_METADATA: &str =
    include_str!("../../../arcweft-adapter-metadata/tests/fixtures/truck-rust.adapter.json");

#[test]
fn capabilities_advertise_full_sync_and_p0_features() {
    let mut session = ArcweftLspSession::new(&LspConfig::default());
    let capabilities = session.initialize(&InitializeParams {
        capabilities: ClientCapabilities::default(),
        ..InitializeParams::default()
    });

    assert_eq!(
        capabilities.text_document_sync,
        Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL))
    );
    assert!(capabilities.hover_provider.is_some());
    assert!(capabilities.definition_provider.is_some());
    assert!(capabilities.references_provider.is_some());
    assert!(capabilities.completion_provider.is_some());
    assert!(capabilities.code_action_provider.is_some());
    assert!(capabilities.execute_command_provider.is_none());
    assert!(capabilities.inlay_hint_provider.is_some());
}

fn agent_session(kind: lsp_types::PositionEncodingKind) -> ArcweftLspSession {
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("agent"));
    let capabilities = session.initialize(&InitializeParams {
        capabilities: ClientCapabilities {
            general: Some(lsp_types::GeneralClientCapabilities {
                position_encodings: Some(vec![kind.clone()]),
                ..lsp_types::GeneralClientCapabilities::default()
            }),
            ..ClientCapabilities::default()
        },
        ..InitializeParams::default()
    });
    assert_eq!(capabilities.position_encoding, Some(kind));
    session
}

#[test]
fn entry_definition_protocol_dispatch_honors_utf8_utf16_and_utf32_positions() {
    let project = TestProject::new("entry-definition-position-encodings");
    let source = r#"
fn smoke() -> Result<Unit, AgentError>
effects {}
{
    let result: Result<Unit, AgentError> = Ok(())
    result
}

fn selected_entry() -> Unit {
    let selected = ("😀", @entry.agent.main)
    ()
}

entry agent @entry.agent.main {
    controller = smoke
}
"#;
    project.write(
        "arcw.toml",
        r#"schema = 1

[package]
id = "org.arcweft.tests.entry-definition-position-encodings"
version = "0.1.0"

[profiles.agent]
kind = "agent"
entry = "@entry.agent.main"
source = "src/main.arcw"
"#,
    );
    project.write("src/main.arcw", source);
    let uri = file_uri(&project.path("src/main.arcw"));
    let reference = source.find("@entry.agent.main").expect("entry reference") + 1;

    for (kind, encoding) in [
        (
            lsp_types::PositionEncodingKind::UTF8,
            crate::positions::PositionEncoding::Utf8,
        ),
        (
            lsp_types::PositionEncodingKind::UTF16,
            crate::positions::PositionEncoding::Utf16,
        ),
        (
            lsp_types::PositionEncodingKind::UTF32,
            crate::positions::PositionEncoding::Utf32,
        ),
    ] {
        let mut session = agent_session(kind);
        open_text(&mut session, uri.clone(), source);
        let accepted = session.profile_for_uri(&uri).accepted_environment();
        assert!(
            accepted.is_some(),
            "Entry definition profile was not accepted: {:#?}",
            session.profile_for_uri(&uri).diagnostics()
        );
        let accepted = accepted.expect("accepted Entry profile");
        assert_eq!(
            accepted.project().entry_references().len(),
            1,
            "accepted Entry reference must retain one exact final-HIR source owner"
        );
        let line_index = crate::positions::LineIndex::new(source.to_owned(), encoding);
        let response = session.handle_request(Request {
            id: RequestId::from(41),
            method: GotoDefinition::METHOD.to_owned(),
            params: serde_json::json!(GotoDefinitionParams {
                text_document_position_params: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                    position: line_index.position_from_byte_offset(reference),
                },
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            }),
        });
        assert!(response.error.is_none(), "{:?}", response.error);
        let definition = serde_json::from_value::<GotoDefinitionResponse>(
            response.result.expect("definition response"),
        )
        .expect("definition response decodes");
        let GotoDefinitionResponse::Scalar(location) = definition else {
            panic!("entry definition is a scalar location");
        };
        assert_eq!(location.uri, uri);
    }
}

#[test]
fn dialogue_line_navigation_and_explicit_rename_share_typed_project_facts() {
    let source = r"
pub character alice {}

fn opening() {
    alice(
        id = @say.story.greeting,
        text_key = @text.story.fixed,
    )[前#strong()[強調]後];
}

fn other() {
    alice(id = @say.story.other)[別#strong()[行]];
}

fn reference() {
    let selected: Ref<DialogueLine> = @say.story.greeting
}
";
    let (_project, session, uri) =
        accepted_dialogue_project_session("dialogue-line-navigation", source);
    let profile = session.profile_for_uri(&uri);
    assert!(
        profile.accepted_environment().is_some(),
        "dialogue-line project must be accepted: {:?}",
        profile.diagnostics()
    );
    assert!(
        profile
            .accepted_environment()
            .is_some_and(|accepted| accepted.executable().is_some()),
        "dialogue-line project must be executable: {:?}",
        profile.diagnostics()
    );
    let document = session.documents.get(&uri).expect("open source document");
    let reference_offset = source.rfind("@say.story.greeting").expect("line reference") + 1;

    let definition =
        crate::features::dialogue_lines::definition(profile, document, reference_offset)
            .expect("typed line definition");
    let GotoDefinitionResponse::Scalar(definition) = definition else {
        panic!("dialogue line definition is scalar")
    };
    assert_eq!(definition.uri, uri);

    let references =
        crate::features::dialogue_lines::references(profile, document, reference_offset)
            .expect("typed line references");
    assert_eq!(references.len(), 2, "declaration plus one reference");

    let prepared =
        crate::features::dialogue_lines::prepare_rename(profile, document, reference_offset)
            .expect("explicit line rename preparation");
    assert!(matches!(
        prepared,
        lsp_types::PrepareRenameResponse::RangeWithPlaceholder { ref placeholder, .. }
            if placeholder == "@say.story.greeting"
    ));

    let edit = crate::features::dialogue_lines::rename(
        profile,
        &session.documents,
        document,
        reference_offset,
        "say.story.renamed",
    )
    .expect("typed line rename edits");
    let edits = edit
        .changes
        .expect("workspace changes")
        .remove(&uri)
        .expect("source edits");
    assert_eq!(edits.len(), 2);
    assert!(
        edits
            .iter()
            .all(|edit| edit.new_text == "@say.story.renamed")
    );
    assert!(
        crate::features::dialogue_lines::rename(
            profile,
            &session.documents,
            document,
            reference_offset,
            "say.story.other",
        )
        .is_none(),
        "rename must reject an accepted project collision"
    );
}

#[test]
fn dialogue_stabilize_action_edits_all_drafts_and_preserves_explicit_keys() {
    let source = r"
pub character alice {}
flow opening() {
    alice: 🌅 おはよう。[p]
    alice(text_key=@text.shared,)[二行目。[p]]
    alice(id=@.line_001): 確定。[p]
}
";
    let (_project, session, uri) =
        accepted_dialogue_project_session("stable-dialogue-action", source);
    let document = session.documents.get(&uri).unwrap();
    let position = |word: &str| {
        document
            .line_index()
            .position_from_byte_offset(source.find(word).unwrap())
    };
    let actions_at = |word, kind| {
        let caret = position(word);
        session.code_actions(&action_request(&uri, Range::new(caret, caret), kind))
    };
    let actions = actions_at("おはよう", lsp_types::CodeActionKind::REFACTOR);
    let [CodeActionOrCommand::CodeAction(action)] = actions.as_slice() else {
        panic!("one project-wide action on a draft")
    };
    assert_eq!(
        action.kind,
        Some(lsp_types::CodeActionKind::REFACTOR_REWRITE)
    );
    let edits = &action.edit.as_ref().unwrap().changes.as_ref().unwrap()[&uri];
    assert_eq!(edits.len(), 2, "{edits:?}");
    assert_eq!(edits[0].new_text, "(id = @say.flow.opening.line_002)");
    assert_eq!(edits[0].range.start, position(": 🌅"));
    assert_eq!(edits[1].new_text, " id = @say.flow.opening.line_003");
    assert_eq!(edits[1].range.start, position(")[二行目"));
    assert!(edits.iter().all(|edit| edit.range.start == edit.range.end));
    assert!(actions_at("確定", lsp_types::CodeActionKind::REFACTOR).is_empty());
    assert!(actions_at("おはよう", lsp_types::CodeActionKind::QUICKFIX).is_empty());
}

#[test]
fn generated_dialogue_line_rename_materializes_immediate_id_coordinate() {
    let source = r"
pub character alice {}

fn opening() {
    alice()[前#strong()[生成]後];
}
";
    let (_project, session, uri) =
        accepted_dialogue_project_session("generated-dialogue-line-rename", source);
    let profile = session.profile_for_uri(&uri);
    let accepted = profile
        .accepted_environment()
        .expect("generated dialogue-line project is accepted");
    assert!(
        accepted.executable().is_some(),
        "generated dialogue-line project must be executable: {:?}",
        profile.diagnostics()
    );
    let [line] = accepted
        .executable()
        .expect("accepted executable")
        .analysis_lease()
        .final_analysis()
        .dialogue_lines()
        .records()
    else {
        panic!("one generated dialogue line")
    };
    assert!(line.source().id_coordinate_span().is_none());
    let document = session.documents.get(&uri).expect("open source document");
    let bracket_offset = source.find("()[").expect("dialogue bracket") + 2;
    assert!(matches!(
        crate::features::dialogue_lines::prepare_rename(profile, document, bracket_offset),
        Some(lsp_types::PrepareRenameResponse::DefaultBehavior {
            default_behavior: true
        })
    ));

    let edit = crate::features::dialogue_lines::rename(
        profile,
        &session.documents,
        document,
        bracket_offset,
        "say.story.materialized",
    )
    .expect("generated line materialization edit");
    let edits = edit
        .changes
        .expect("workspace changes")
        .remove(&uri)
        .expect("source edits");
    let [insertion] = edits.as_slice() else {
        panic!("one generated ID insertion")
    };
    assert_eq!(insertion.new_text, "id = @say.story.materialized");
    assert_eq!(insertion.range.start, insertion.range.end);
    assert_eq!(
        insertion.range.start,
        document
            .line_index()
            .position_from_byte_offset(source.find("alice()").expect("target call") + 6)
    );

    let materialized = source.replacen("alice()", "alice(id = @say.story.materialized)", 1);
    let (_project, materialized_session, materialized_uri) =
        accepted_dialogue_project_session("materialized-dialogue-line", &materialized);
    let materialized_profile = materialized_session.profile_for_uri(&materialized_uri);
    let materialized_project = materialized_profile
        .accepted_environment()
        .expect("materialized project is accepted");
    let [line] = materialized_project
        .executable()
        .expect("materialized executable")
        .analysis_lease()
        .final_analysis()
        .dialogue_lines()
        .records()
    else {
        panic!("one materialized dialogue line")
    };
    assert_eq!(line.id().as_str(), "say.story.materialized");
    assert_eq!(
        line.id_origin(),
        arcweft_lang_hir::line_identity::DialogueLineIdOrigin::ExplicitAbsolute
    );
}

#[test]
fn generated_dialogue_line_rename_uses_typed_call_and_target_insertion_sites() {
    let call_source = r"
pub character alice {}

fn opening() {
    alice(text_key = @text.story.fixed)[前#strong()[生成]後];
}
";
    let (_project, call_session, call_uri) =
        accepted_dialogue_project_session("generated-line-call-insertion", call_source);
    let call_profile = call_session.profile_for_uri(&call_uri);
    assert!(call_profile.accepted_environment().is_some());
    assert!(
        call_profile
            .accepted_environment()
            .is_some_and(|accepted| accepted.executable().is_some()),
        "dialogue call project must be executable: {:?}",
        call_profile.diagnostics()
    );
    let call_document = call_session
        .documents
        .get(&call_uri)
        .expect("open call source");
    let call_bracket = call_source.find(")[").expect("call dialogue bracket") + 1;
    let call_edit = crate::features::dialogue_lines::rename(
        call_profile,
        &call_session.documents,
        call_document,
        call_bracket,
        "say.story.call_materialized",
    )
    .expect("nonempty call materialization");
    let mut call_edits = call_edit
        .changes
        .expect("call workspace changes")
        .remove(&call_uri)
        .expect("call source edits");
    assert_eq!(call_edits.len(), 1);
    let call_edit = call_edits.pop().expect("one call edit");
    assert_eq!(call_edit.new_text, ", id = @say.story.call_materialized");
    assert_eq!(call_edit.range.start, call_edit.range.end);

    let path_source = r"
pub character alice {}

fn opening() {
    alice[前#strong()[生成]後];
}
";
    let (_project, path_session, path_uri) =
        accepted_dialogue_project_session("generated-line-target-insertion", path_source);
    let path_profile = path_session.profile_for_uri(&path_uri);
    assert!(path_profile.accepted_environment().is_some());
    let path_document = path_session
        .documents
        .get(&path_uri)
        .expect("open path source");
    let path_bracket = path_source.find("alice[").expect("path dialogue bracket") + 5;
    let path_edit = crate::features::dialogue_lines::rename(
        path_profile,
        &path_session.documents,
        path_document,
        path_bracket,
        "say.story.path_materialized",
    )
    .expect("path target materialization");
    let mut path_edits = path_edit
        .changes
        .expect("path workspace changes")
        .remove(&path_uri)
        .expect("path source edits");
    assert_eq!(path_edits.len(), 1);
    let path_edit = path_edits.pop().expect("one path edit");
    assert_eq!(path_edit.new_text, "(id = @say.story.path_materialized)");
    assert_eq!(path_edit.range.start, path_edit.range.end);
}

#[test]
fn synthetic_dialogue_line_rename_uses_outer_source_site_and_semantic_candidate() {
    let source = r"
pub character alice {}

fn opening() {
    alice[Hello[p]];
}
";
    let (_project, session, uri) =
        accepted_dialogue_project_session("synthetic-dialogue-line-rename", source);
    let profile = session.profile_for_uri(&uri);
    let accepted = profile
        .accepted_environment()
        .expect("synthetic dialogue project is accepted");
    let executable = accepted.executable().unwrap_or_else(|| {
        panic!(
            "synthetic executable diagnostics: {:?}",
            profile.diagnostics()
        )
    });
    let [line] = executable
        .analysis_lease()
        .final_analysis()
        .dialogue_lines()
        .records()
    else {
        panic!("one synthetic dialogue line")
    };
    assert!(matches!(
        line.source().topology(),
        arcweft_lang_hir::line_identity::HirDialogueLineSiteTopology::OuterPostfixBracket { .. }
    ));
    assert_ne!(
        line.source().source_application(),
        line.source().semantic_application()
    );
    let document = session.documents.get(&uri).expect("open source document");
    let offset = source.find("alice[").expect("synthetic source site") + 5;
    let edit = crate::features::dialogue_lines::rename(
        profile,
        &session.documents,
        document,
        offset,
        "say.fn.opening.renamed",
    )
    .expect("synthetic generated line materialization edit");
    let edits = edit
        .changes
        .expect("workspace changes")
        .remove(&uri)
        .expect("source edit");
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].new_text, "(id = @say.fn.opening.renamed)");
}

#[test]
fn workspace_edit_normalization_is_deterministic_and_deduplicated() {
    let current = "file:///b.arcw".parse::<Uri>().expect("current URI");
    let other = "file:///a.arcw".parse::<Uri>().expect("other URI");
    let mut documents = crate::documents::DocumentStore::default();
    documents
        .open(
            DidOpenTextDocumentParams {
                text_document: TextDocumentItem::new(
                    current.clone(),
                    "arcweft".to_owned(),
                    7,
                    String::new(),
                ),
            },
            PositionEncoding::Utf16,
        )
        .expect("current document parse");
    documents
        .open(
            DidOpenTextDocumentParams {
                text_document: TextDocumentItem::new(
                    other.clone(),
                    "arcweft".to_owned(),
                    9,
                    String::new(),
                ),
            },
            PositionEncoding::Utf16,
        )
        .expect("other document parse");
    let later = lsp_types::TextEdit::new(
        Range::new(Position::new(3, 4), Position::new(3, 8)),
        "later".to_owned(),
    );
    let earlier = lsp_types::TextEdit::new(
        Range::new(Position::new(1, 2), Position::new(1, 6)),
        "earlier".to_owned(),
    );
    let insert = |text: &str| lsp_types::TextEdit::new(Range::default(), text.to_owned());
    let edit = lsp_types::WorkspaceEdit {
        changes: Some(std::collections::HashMap::from([
            (current.clone(), vec![later.clone(), earlier.clone(), later]),
            (
                other.clone(),
                vec![earlier, insert("z"), insert("a"), insert("a")],
            ),
        ])),
        document_changes: None,
        change_annotations: None,
    };
    let normalized = WorkspaceEditPolicy {
        document_changes: true,
    }
    .normalize(edit, &documents);
    let Some(lsp_types::DocumentChanges::Edits(edits)) = normalized.document_changes else {
        panic!("normalized document edits");
    };
    assert_eq!(
        edits
            .iter()
            .map(|edit| edit.text_document.uri.clone())
            .collect::<Vec<_>>(),
        [other, current]
    );
    let inserted = edits[0]
        .edits
        .iter()
        .filter_map(|edit| match edit {
            OneOf::Left(edit) if edit.range == Range::default() => Some(edit.new_text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(inserted, ["z", "a", "a"]);
    assert_eq!(edits[1].edits.len(), 2);
    assert_eq!(edits[0].text_document.version, Some(9));
    assert_eq!(edits[1].text_document.version, Some(7));
    let lsp_types::OneOf::Left(first) = &edits[1].edits[0] else {
        panic!("plain text edit");
    };
    assert_eq!(first.range.start, Position::new(1, 2));
}

#[test]
fn full_sync_publishes_one_syntax_edit_and_clears_it_after_repair() {
    use lsp_types::{
        DiagnosticSeverity, NumberOrString, PositionEncodingKind, PublishDiagnosticsParams,
    };

    let project = TestProject::new("syntax-edit");
    project.write(
        "arcw.toml",
        &canonical_project_manifest(
            "syntax-edit",
            r#"
[profiles.agent]
kind = "agent"
entry = "@entry.agent.main"
source = "src/main.arcw"
"#,
        ),
    );
    let broken = "fn value() -> i32 { /* 前😀 */ 10%3 }\nfn control() -> Result<Unit, AgentError> effects {} { Ok(()) }\nentry agent @entry.agent.main { controller = control }\n";
    let original = broken.replace("10%3", "10 % 3");
    project.write("src/main.arcw", &original);
    let uri = file_uri(&project.path("src/main.arcw"));

    let publish = |session: &mut ArcweftLspSession, event: Notification, version| {
        let notifications = session.handle_notification(event).unwrap();
        let [notification] = notifications.as_slice() else {
            panic!("one diagnostics publication")
        };
        assert_eq!(notification.method, PublishDiagnostics::METHOD);
        let report: PublishDiagnosticsParams =
            serde_json::from_value(notification.params.clone()).unwrap();
        assert_eq!(report.uri, uri);
        assert_eq!(report.version, Some(version));
        report.diagnostics
    };
    let change = |version, text| {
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
                    text,
                }],
            },
        )
    };
    for (kind, start) in [
        (PositionEncodingKind::UTF8, 36),
        (PositionEncodingKind::UTF16, 32),
        (PositionEncodingKind::UTF32, 31),
    ] {
        let mut session = agent_session(kind);
        let open = Notification::new(
            DidOpenTextDocument::METHOD.to_owned(),
            DidOpenTextDocumentParams {
                text_document: TextDocumentItem::new(
                    uri.clone(),
                    "arcweft".into(),
                    1,
                    original.clone(),
                ),
            },
        );
        let initial = publish(&mut session, open, 1);
        assert_open_snapshot_matches_accepted_compiler(&session, &uri);
        assert!(
            initial
                .iter()
                .all(|d| d.severity != Some(DiagnosticSeverity::ERROR)),
            "{initial:?}"
        );

        let diagnostics = publish(&mut session, change(2, broken.into()), 2);
        let [diagnostic] = diagnostics.as_slice() else {
            panic!("one source diagnostic: {diagnostics:?}")
        };
        assert_eq!(
            diagnostic.code,
            Some(NumberOrString::String(
                "syntax.expression.percent_suffix".into()
            ))
        );
        assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(
            diagnostic.range,
            Range::new(Position::new(0, start), Position::new(0, start + 1))
        );
        let data = diagnostic.data.as_ref().expect("grammar suggestion");
        let [suggestion] = data["suggestions"].as_array().unwrap().as_slice() else {
            panic!("one suggestion")
        };
        assert_eq!(suggestion["applicability"], "maybe_incorrect");
        let [edit] = suggestion["edits"].as_array().unwrap().as_slice() else {
            panic!("one edit")
        };
        let mut request =
            action_request(&uri, diagnostic.range, lsp_types::CodeActionKind::QUICKFIX);
        let mut stale = diagnostic.clone();
        stale.data.as_mut().unwrap()["suggestions"][0]["edits"][0]["replacement"] = "wrong".into();
        request.context.diagnostics.push(stale);
        let actions = session.code_actions(&request);
        let [CodeActionOrCommand::CodeAction(action)] = actions.as_slice() else {
            panic!("one remainder repair: {actions:?}")
        };
        assert_eq!(action.diagnostics.as_deref(), Some(diagnostics.as_slice()));
        assert_eq!(action.kind, Some(lsp_types::CodeActionKind::QUICKFIX));
        assert_eq!(action.is_preferred, Some(false));
        let changes = action.edit.as_ref().unwrap().changes.as_ref().unwrap();
        let [replacement] = changes[&uri].as_slice() else {
            panic!("one replacement")
        };
        let range = replacement.range;
        assert_eq!(range, diagnostic.range);
        assert_eq!(edit["range"], serde_json::json!(range));
        assert_eq!(edit["replacement"], replacement.new_text);
        let document = session.documents.get(&uri).unwrap();
        let index = document.line_index();
        let from = index.try_byte_offset_from_position(range.start).unwrap();
        let to = index.try_byte_offset_from_position(range.end).unwrap();
        let mut repaired = document.text().to_owned();
        assert_eq!(&repaired[from..to], "%");
        repaired.replace_range(from..to, &replacement.new_text);
        assert_eq!(repaired, original);
        let final_diagnostics = publish(&mut session, change(3, repaired), 3);
        assert_eq!(final_diagnostics, initial);
        assert!(session.code_actions(&request).is_empty());
        assert_open_snapshot_matches_accepted_compiler(&session, &uri);
    }
}

#[test]
fn semantic_analysis_cache_is_exact_reused_and_bounded_per_open_uri() {
    let project = TestProject::new("lsp-analysis-cache");
    project.write(
        "arcw.toml",
        &canonical_project_manifest(
            "lsp-analysis-cache",
            r#"
[profiles.dev]
kind = "game"
source = "src/main.arcw"
"#,
        ),
    );
    let first = "flow @flow.main main {\n    let value = \"one\"\n}\n";
    project.write("src/main.arcw", first);
    let uri = file_uri(&project.path("src/main.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, uri.clone(), first);

    assert_eq!(session.analyses_by_uri.len(), 1);
    let first_analysis = Arc::clone(
        &session
            .analyses_by_uri
            .get(&crate::uri_key::LspUriKey::from_uri(&uri))
            .expect("open analysis")
            .analysis,
    );
    assert_analysis_cache_requires_exact_source_lease(&session, &uri, first, &first_analysis);
    assert_code_actions_reuse_analysis(&session, &uri, &first_analysis);

    let second = first.replace("\"one\"", "\"two\"");
    session
        .handle_notification(Notification::new(
            DidChangeTextDocument::METHOD.to_owned(),
            DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier {
                    uri: uri.clone(),
                    version: 2,
                },
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text: second,
                }],
            },
        ))
        .expect("full text change");
    assert_eq!(session.analyses_by_uri.len(), 1);
    let changed = Arc::clone(
        &session
            .analyses_by_uri
            .get(&crate::uri_key::LspUriKey::from_uri(&uri))
            .expect("changed analysis")
            .analysis,
    );
    assert!(!Arc::ptr_eq(&first_analysis, &changed));

    let saved_analysis = assert_notification_rebuilds_analysis(
        &mut session,
        &uri,
        Notification::new(
            DidSaveTextDocument::METHOD.to_owned(),
            DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                text: None,
            },
        ),
        &changed,
        "save document",
    );
    let configuration_analysis = assert_notification_rebuilds_analysis(
        &mut session,
        &uri,
        Notification::new(
            DidChangeConfiguration::METHOD.to_owned(),
            DidChangeConfigurationParams {
                settings: serde_json::Value::Null,
            },
        ),
        &saved_analysis,
        "configuration change",
    );
    assert_notification_rebuilds_analysis(
        &mut session,
        &uri,
        Notification::new(
            DidChangeWatchedFiles::METHOD.to_owned(),
            DidChangeWatchedFilesParams {
                changes: Vec::new(),
            },
        ),
        &configuration_analysis,
        "project context refresh",
    );

    session
        .handle_notification(Notification::new(
            DidCloseTextDocument::METHOD.to_owned(),
            DidCloseTextDocumentParams {
                text_document: TextDocumentIdentifier { uri },
            },
        ))
        .expect("close document");
    assert!(session.analyses_by_uri.is_empty());
}

fn assert_analysis_cache_requires_exact_source_lease(
    session: &ArcweftLspSession,
    uri: &Uri,
    source: &str,
    expected: &Arc<DocumentAnalysis>,
) {
    let open_snapshot = session.documents.get(uri).expect("open snapshot");
    assert_open_snapshot_matches_accepted_compiler(session, uri);
    assert!(Arc::ptr_eq(
        expected.snapshot().source_document(),
        open_snapshot.source_document()
    ));
    assert!(Arc::ptr_eq(
        expected,
        &session
            .cached_analysis(open_snapshot)
            .expect("exact source lease is cached")
    ));

    let mut independent_store = crate::documents::DocumentStore::default();
    let equal_bytes_with_a_different_lease = independent_store
        .open(
            DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: uri.clone(),
                    language_id: "arcweft".to_owned(),
                    version: open_snapshot.version(),
                    text: source.to_owned(),
                },
            },
            session.position_encoding,
        )
        .expect("independent document parse");
    assert!(
        session
            .cached_analysis(&equal_bytes_with_a_different_lease)
            .is_none()
    );
}

fn assert_open_snapshot_matches_accepted_compiler(session: &ArcweftLspSession, uri: &Uri) {
    let open = session.documents.get(uri).expect("open snapshot");
    let accepted = session
        .profile_for_uri(uri)
        .accepted_environment()
        .expect("accepted live profile");
    let source = accepted
        .project()
        .sources()
        .by_uri(uri)
        .expect("accepted source adapter");
    let key = accepted
        .project()
        .module_key(source.document().identity())
        .expect("accepted source module key");
    let parsed = accepted
        .project()
        .parsed_source(&key)
        .expect("compiler-retained grammar lease");
    assert!(open.parsed_source().is_same_snapshot(parsed));
    assert!(Arc::ptr_eq(
        open.parsed_source().document_lease(),
        parsed.document_lease()
    ));
}

fn assert_notification_rebuilds_analysis(
    session: &mut ArcweftLspSession,
    uri: &Uri,
    notification: Notification,
    previous: &Arc<DocumentAnalysis>,
    context: &str,
) -> Arc<DocumentAnalysis> {
    let previous_generation = session
        .profile_for_uri(uri)
        .accepted_environment()
        .map(|environment| environment.generation().get());
    session.handle_notification(notification).expect(context);
    let current_generation = session
        .profile_for_uri(uri)
        .accepted_environment()
        .map(|environment| environment.generation().get());
    if let (Some(previous), Some(current)) = (previous_generation, current_generation) {
        assert!(current > previous);
    }
    assert_eq!(session.analyses_by_uri.len(), 1);
    let current = Arc::clone(
        &session
            .analyses_by_uri
            .get(&crate::uri_key::LspUriKey::from_uri(uri))
            .expect("rebuilt analysis")
            .analysis,
    );
    assert_open_snapshot_matches_accepted_compiler(session, uri);
    assert!(!Arc::ptr_eq(previous, &current));
    current
}

pub(super) fn action_request(
    uri: &Uri,
    range: Range,
    kind: lsp_types::CodeActionKind,
) -> CodeActionParams {
    CodeActionParams {
        text_document: TextDocumentIdentifier { uri: uri.clone() },
        range,
        context: CodeActionContext {
            only: Some(vec![kind]),
            ..CodeActionContext::default()
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    }
}

fn assert_code_actions_reuse_analysis(
    session: &ArcweftLspSession,
    uri: &Uri,
    expected: &Arc<DocumentAnalysis>,
) {
    let _ = session.code_actions(&action_request(
        uri,
        Range::new(Position::new(0, 0), Position::new(4, 0)),
        lsp_types::CodeActionKind::QUICKFIX,
    ));
    assert!(Arc::ptr_eq(
        expected,
        &session
            .analyses_by_uri
            .get(&crate::uri_key::LspUriKey::from_uri(uri))
            .expect("reused analysis")
            .analysis
    ));
}

#[test]
fn repl_command_respects_requested_diagnostic_visibility_without_an_executor() {
    use arcweft_agent_repl::command::{ReplCommandDiagnosticCode, ReplCommandDiagnosticSeverity};
    let mut session = ArcweftLspSession::new(&LspConfig::default());
    for (id, include) in [(12, true), (13, false)] {
        let response = session.handle_request(Request {
            id: RequestId::from(id),
            method: ArcweftCustomRequest::ReplCommand.as_str().to_owned(),
            params: serde_json::json!({
                "input": ":tasks",
                "command_id": 77,
                "include_diagnostics": include,
            }),
        });
        assert_eq!(response.id, RequestId::from(id));
        assert!(response.error.is_none());
        let payload: crate::repl_command::LspReplCommandResponse =
            serde_json::from_value(response.result.unwrap()).unwrap();
        assert!(payload.is_error);
        assert_eq!(payload.result["command_id"], 77);
        assert_eq!(payload.result["status"], "error");
        assert_eq!(payload.result["evidence"]["kind"], "empty");
        assert!(payload.result.get("formatted_text").is_none());
        assert_eq!(
            payload.result["diagnostics"],
            serde_json::to_value(&payload.diagnostics).unwrap()
        );
        if include {
            let [diagnostic] = payload.diagnostics.as_slice() else {
                panic!("one command rejection")
            };
            assert_eq!(diagnostic.code, ReplCommandDiagnosticCode::HostUnavailable);
            assert_eq!(diagnostic.severity, ReplCommandDiagnosticSeverity::Error);
        } else {
            assert!(payload.diagnostics.is_empty());
        }
    }
}

#[test]
fn did_open_refreshes_project_profile_for_completion() {
    let project = TestProject::new("lsp-session-profile");
    let metadata = adapter_metadata_with_function("echo", "String", "String");
    project.write(
        "arcw.toml",
        &external_module_project_manifest(
            "lsp-session-profile",
            "custom-echo",
            "custom",
            "generated/custom-echo.adapter.json",
            &metadata,
        ),
    );
    project.write("src/main.arcw", "flow @flow.main main {}\n");
    project.write("generated/custom-echo.adapter.json", &metadata);
    let uri = file_uri(&project.path("src/main.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, uri.clone(), "flow @flow.main main {}\n");

    let completions = completion_labels(&mut session, uri);
    assert!(completions.iter().any(|item| item.label == "custom.echo"));
}

#[test]
fn completions_include_standard_enum_variant_shorthands() {
    let (_project, mut session, uri) = accepted_project_session(
        "standard-enum-variant-shorthands",
        "flow @flow.opening opening {}\n",
    );

    let completions = completion_labels(&mut session, uri);
    let json = completions
        .iter()
        .filter(|item| item.label == ".Json")
        .collect::<Vec<_>>();

    assert!(
        json.iter()
            .all(|item| item.kind == Some(lsp_types::CompletionItemKind::ENUM_MEMBER))
    );
    assert!(
        json.iter()
            .any(|item| item.detail.as_deref() == Some("DataFormat.Json")),
        "DataFormat.Json must remain one of the typed .Json owners: {json:?}"
    );
    assert!(
        json.iter()
            .any(|item| item.detail.as_deref() == Some("AgentResourceBody.Json")),
        "equal shorthand spellings retain each distinct typed owner: {json:?}"
    );
    assert!(completions.iter().any(|item| item.label == ".MessagePack"));
}

#[test]
fn completions_and_hover_expose_standard_dialogue_view_nominal_contract() {
    let uri = "file:///dialogue-view.arcw".parse::<Uri>().expect("uri");
    let mut session = ArcweftLspSession::new(&LspConfig::default());
    let source = r"
pub view DialoguePanel(dialogue: DialogueView) {
    Column {
        Text(dialogue.character.display_name)
        RichText(dialogue.content)
    }
}
";
    open_text(&mut session, uri.clone(), source);

    let completions = completion_labels(&mut session, uri.clone());
    for expected in [
        "DialogueView",
        "character",
        "display_name",
        "content",
        "occurrence",
        "stage",
        "reveal",
        "primary_action",
        "read",
    ] {
        assert!(
            completions.iter().any(|item| item.label == expected),
            "missing `{expected}` completion: {completions:?}"
        );
    }

    let hover = hover_text(&mut session, uri, source, "DialogueView");
    assert!(hover.contains("#[dialogue_view]"));
    assert!(hover.contains("primary_action: DialogueAction"));
    assert!(hover.contains("read: bool"));
}

#[test]
fn completion_and_hover_use_custom_dialogue_view_role_inventory() {
    let source = r"
#[dialogue_view]
pub struct StoryDialogue {
    character: DialogueCharacter
    content: DialogueContent
    occurrence: DialogueOccurrenceId
    stage: DialogueOccurrenceStage
    reveal: DialogueReveal
    primary_action: DialogueAction
    read: bool
}
";
    let (_project, mut session, uri) = accepted_project_session("custom-dialogue-view", source);
    assert!(
        session
            .profile_for_uri(&uri)
            .accepted_environment()
            .is_some(),
        "custom dialogue View project must be accepted: {:?}",
        session.profile_for_uri(&uri).diagnostics()
    );

    let completions = completion_labels(&mut session, uri.clone());
    assert!(
        completions.iter().any(|item| item.label == "StoryDialogue"),
        "custom role model is absent: {completions:?}"
    );
    let hover = hover_text(&mut session, uri, source, "StoryDialogue");
    assert!(
        hover.contains("pub struct StoryDialogue"),
        "unexpected custom dialogue View hover: {hover}"
    );
    assert!(
        hover.contains("occurrence: DialogueOccurrenceId"),
        "unexpected custom dialogue View hover: {hover}"
    );
}

#[test]
fn completions_use_document_scoped_profiles() {
    let alpha = TestProject::new("lsp-session-alpha");
    let alpha_metadata = adapter_metadata_with_function("call", "String", "String");
    alpha.write(
        "arcw.toml",
        &external_module_project_manifest(
            "lsp-session-alpha",
            "alpha",
            "alpha",
            "generated/alpha.adapter.json",
            &alpha_metadata,
        ),
    );
    alpha.write("src/main.arcw", "flow @flow.main main {}\n");
    alpha.write("generated/alpha.adapter.json", &alpha_metadata);
    let beta = TestProject::new("lsp-session-beta");
    let beta_metadata = adapter_metadata_with_function("call", "String", "String");
    beta.write(
        "arcw.toml",
        &external_module_project_manifest(
            "lsp-session-beta",
            "beta",
            "beta",
            "generated/beta.adapter.json",
            &beta_metadata,
        ),
    );
    beta.write("src/main.arcw", "flow @flow.main main {}\n");
    beta.write("generated/beta.adapter.json", &beta_metadata);
    let alpha_uri = file_uri(&alpha.path("src/main.arcw"));
    let beta_uri = file_uri(&beta.path("src/main.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, alpha_uri.clone(), "flow @flow.main main {}\n");
    open_text(&mut session, beta_uri.clone(), "flow @flow.main main {}\n");

    let alpha_completions = completion_labels(&mut session, alpha_uri);
    let beta_completions = completion_labels(&mut session, beta_uri);

    assert!(
        alpha_completions
            .iter()
            .any(|item| item.label == "alpha.call")
    );
    assert!(
        !alpha_completions
            .iter()
            .any(|item| item.label == "beta.call")
    );
    assert!(
        beta_completions
            .iter()
            .any(|item| item.label == "beta.call")
    );
    assert!(
        !beta_completions
            .iter()
            .any(|item| item.label == "alpha.call")
    );
}

#[test]
fn watched_file_change_refreshes_profile_metadata() {
    let project = TestProject::new("lsp-session-watch-refresh");
    let before_metadata = adapter_metadata_with_function("before", "String", "String");
    project.write(
        "arcw.toml",
        &external_module_project_manifest(
            "lsp-session-watch-refresh",
            "custom",
            "custom",
            "generated/custom.adapter.json",
            &before_metadata,
        ),
    );
    project.write("src/main.arcw", "flow @flow.main main {}\n");
    project.write("generated/custom.adapter.json", &before_metadata);
    let uri = file_uri(&project.path("src/main.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, uri.clone(), "flow @flow.main main {}\n");
    assert!(
        completion_labels(&mut session, uri.clone())
            .iter()
            .any(|item| item.label == "custom.before")
    );

    let after_metadata = adapter_metadata_with_function("after", "String", "String");
    project.write("generated/custom.adapter.json", &after_metadata);
    project.write(
        "arcw.toml",
        &external_module_project_manifest(
            "lsp-session-watch-refresh",
            "custom",
            "custom",
            "generated/custom.adapter.json",
            &after_metadata,
        ),
    );
    let refresh = Notification::new(
        DidChangeWatchedFiles::METHOD.to_owned(),
        DidChangeWatchedFilesParams {
            changes: Vec::new(),
        },
    );
    let notifications = session.handle_notification(refresh).expect("refresh");

    assert_eq!(notifications.len(), 1);
    let completions = completion_labels(&mut session, uri);
    assert!(completions.iter().any(|item| item.label == "custom.after"));
    assert!(!completions.iter().any(|item| item.label == "custom.before"));
}

#[test]
fn watched_file_change_refreshes_external_module_metadata() {
    let project = TestProject::new("lsp-session-rust-watch-refresh");
    let metadata = quest_adapter_metadata();
    project.write(
        "arcw.toml",
        &external_module_project_manifest(
            "lsp-session-rust-watch-refresh",
            "quest",
            "quest",
            "generated/quest.adapter.json",
            &metadata,
        ),
    );
    project.write("src/main.arcw", "flow @flow.main main {}\n");
    project.write("generated/quest.adapter.json", "{ not json");
    let uri = file_uri(&project.path("src/main.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, uri.clone(), "flow @flow.main main {}\n");
    assert!(
        !completion_labels(&mut session, uri.clone())
            .iter()
            .any(|item| item.label == "quest.quest_evaluate")
    );

    project.write("generated/quest.adapter.json", &metadata);
    let refresh = Notification::new(
        DidChangeWatchedFiles::METHOD.to_owned(),
        DidChangeWatchedFilesParams {
            changes: Vec::new(),
        },
    );
    let notifications = session.handle_notification(refresh).expect("refresh");

    assert_eq!(notifications.len(), 1);
    assert!(
        completion_labels(&mut session, uri)
            .iter()
            .any(|item| item.label == "quest.quest_evaluate")
    );
}

#[test]
fn session_reads_external_module_metadata_for_completion_and_hover() {
    let project = TestProject::new("lsp-session-rust-metadata");
    let metadata = quest_adapter_metadata();
    project.write(
        "arcw.toml",
        &external_module_project_manifest(
            "lsp-session-rust-metadata",
            "quest",
            "quest",
            "generated/quest.adapter.json",
            &metadata,
        ),
    );
    project.write("generated/quest.adapter.json", &metadata);
    let source = "entry server @entry.server.main { goto @flow.main }\n\
flow @flow.main main {}\n";
    project.write("src/main.arcw", source);
    let uri = file_uri(&project.path("src/main.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, uri.clone(), source);
    assert!(
        session
            .profile_for_uri(&uri)
            .accepted_environment()
            .is_some(),
        "external-module profile was not accepted: {:#?}",
        session.profile_for_uri(&uri).diagnostics()
    );

    let completions = completion_labels(&mut session, uri.clone());
    assert_eq!(
        completions
            .iter()
            .filter(|item| item.label == "quest.PlayerStats")
            .count(),
        1,
        "the accepted nominal catalog is the single completion owner: {:?}",
        completions
            .iter()
            .filter(|item| item.label == "quest.PlayerStats")
            .collect::<Vec<_>>()
    );
    let player_stats = completions
        .iter()
        .find(|item| item.label == "quest.PlayerStats")
        .expect("mounted PlayerStats completion");
    assert_eq!(
        player_stats.detail.as_deref(),
        Some("environment:adapter:sans-io::quest.PlayerStats")
    );
    let evaluate = completions
        .iter()
        .find(|item| item.label == "quest.quest_evaluate")
        .expect("mounted quest_evaluate completion");
    assert_eq!(
        evaluate.detail.as_deref(),
        Some("quest.quest_evaluate(stats: quest.PlayerStats) -> String")
    );
    let hover = arcweft_verify_lsp::profile_hover(
        &session.profile_for_uri(&uri).context(),
        "quest.PlayerStats",
    )
    .expect("mounted type hover");
    assert!(matches!(
        hover.contents,
        lsp_types::HoverContents::Scalar(lsp_types::MarkedString::String(text))
            if text == "quest.PlayerStats: quest.PlayerStats"
    ));
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "the end-to-end test verifies result projection plus hit, miss, stable-none, and error cache behavior"
)]
fn signature_help_uses_native_registered_adapter_candidate() {
    let project = TestProject::new("lsp-session-signature-adapter");
    project.write(
        "arcw.toml",
        r#"
schema = 1

[package]
id = "org.arcweft.tests.lsp.signature"
version = "0.1.0"

[profiles.dev]
kind = "server"
entry = "@entry.server.main"
source = "src/main.arcw"
adapter = "inference-tensor"
"#,
    );
    let source = "fn evaluate_tensor(value: TensorF32) -> TensorF32 {\n    infer.add_f32(value, value)\n}\n\
entry server @entry.server.main { goto @flow.main }\n\
flow @flow.main main {}\n";
    project.write("src/main.arcw", source);
    let uri = file_uri(&project.path("src/main.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, uri.clone(), source);
    let signature_profile = session.profile_for_uri(&uri);
    let signature_environment = signature_profile.accepted_environment();
    assert!(
        signature_environment.is_some(),
        "signature profile diagnostics: {:#?}",
        signature_profile.diagnostics()
    );
    assert!(
        signature_environment
            .as_ref()
            .is_some_and(|accepted| accepted.executable().is_some()),
        "signature executable diagnostics: {:#?}",
        signature_profile.diagnostics()
    );
    let session = Arc::new(RwLock::new(session));
    let (server, client) = Connection::memory();
    let runtime =
        SignatureRequestRuntime::new(&server, Arc::clone(&session)).expect("signature runtime");

    let response = native_signature_response(
        &session,
        &runtime,
        &client,
        3,
        uri.clone(),
        position_after(source, "infer.add_f32("),
    );
    let first_result = response.result.expect("signature help response");
    let signature: SignatureHelp =
        serde_json::from_value(first_result.clone()).expect("signature help response decodes");

    let first = signature.signatures.first().expect("signature item");
    assert_eq!(
        first.label,
        "infer.add_f32(lhs: TensorF32, rhs: TensorF32) -> TensorF32"
    );
    assert!(
        first.documentation.is_none(),
        "the authored path is the canonical function owner"
    );
    assert_eq!(
        first.parameters.as_ref().expect("parameters"),
        &[
            lsp_types::ParameterInformation {
                label: lsp_types::ParameterLabel::LabelOffsets([14, 28]),
                documentation: None,
            },
            lsp_types::ParameterInformation {
                label: lsp_types::ParameterLabel::LabelOffsets([30, 44]),
                documentation: None,
            },
        ]
    );
    assert_eq!(signature.active_signature, Some(0));
    assert_eq!(signature.active_parameter, Some(0));

    let accepted = session
        .read()
        .expect("session read")
        .profile_for_uri(&uri)
        .accepted_environment()
        .expect("accepted environment");
    let first_cache = accepted.signature_cache_snapshot_for_test();
    assert_eq!(first_cache.entries, 1);
    assert_eq!(first_cache.misses, 1);
    assert_eq!(first_cache.insertions, 1);
    assert_eq!(first_cache.hits, 0);

    let cached = native_signature_response(
        &session,
        &runtime,
        &client,
        4,
        uri.clone(),
        position_after(source, "infer.add_f32("),
    );
    assert_eq!(cached.result, Some(first_result));
    let cached_snapshot = accepted.signature_cache_snapshot_for_test();
    assert_eq!(cached_snapshot.entries, 1);
    assert_eq!(cached_snapshot.misses, 1);
    assert_eq!(cached_snapshot.insertions, 1);
    assert_eq!(cached_snapshot.hits, 1);

    let outside = native_signature_response(
        &session,
        &runtime,
        &client,
        5,
        uri.clone(),
        position_of(source, "infer.add_f32"),
    );
    assert_eq!(outside.result, Some(serde_json::Value::Null));
    assert!(outside.error.is_none());
    let outside_cached = native_signature_response(
        &session,
        &runtime,
        &client,
        6,
        uri.clone(),
        position_of(source, "infer.add_f32"),
    );
    assert_eq!(outside_cached.result, Some(serde_json::Value::Null));
    assert!(outside_cached.error.is_none());
    let stable_none = accepted.signature_cache_snapshot_for_test();
    assert_eq!(stable_none.entries, 2);
    assert_eq!(stable_none.misses, 2);
    assert_eq!(stable_none.insertions, 2);
    assert_eq!(stable_none.hits, 2);

    let invalid = native_signature_response(
        &session,
        &runtime,
        &client,
        7,
        uri,
        Position::new(u32::MAX, 0),
    );
    let error = invalid.error.expect("invalid position error");
    assert_eq!(error.code, ErrorCode::InvalidParams as i32);
    assert_eq!(
        error.data,
        Some(serde_json::json!({
            "code": "aw.signature.request.invalid_lsp_position"
        }))
    );
    assert_eq!(
        accepted.signature_cache_snapshot_for_test(),
        stable_none,
        "invalid positions never mutate the semantic cache"
    );

    runtime.shutdown();
}

#[test]
fn inlay_hint_request_reports_inferred_function_types() {
    let source = r"
flow @flow.function_inlays function_inlays {
    let zero = || 1
}
";
    let (_project, mut session, uri) = accepted_project_session("function-inlays", source);

    let labels = inlay_hint_labels(&mut session, uri);

    assert!(
        labels.iter().any(|label| label == ": () -> i32"),
        "expected inferred closure function type inlay, got {labels:?}"
    );
}

#[test]
fn inlay_hint_request_reports_unsuffixed_numeric_fallback_types() {
    let source = r"
flow @flow.numeric_inlays numeric_inlays {
    let count = 42
    let ratio = 1_2.5_0
    let negative = -1
    let total = 1 + 2
    let values = [1, 2]
    let explicit: u64 = 42
}
";
    let (_project, mut session, uri) = accepted_project_session("numeric-inlays", source);

    let labels = inlay_hint_labels(&mut session, uri);

    assert!(labels.iter().any(|label| label == ": i32"), "{labels:?}");
    assert!(labels.iter().any(|label| label == ": f64"), "{labels:?}");
    assert!(
        labels.iter().any(|label| label == ": Vec<i32>"),
        "numeric sequence fallback should expose its container type: {labels:?}"
    );
    assert!(
        labels
            .iter()
            .filter(|label| label.as_str() == ": i32")
            .count()
            >= 3,
        "literal, unary, and binary fallback sites should all receive hints: {labels:?}"
    );
    assert!(
        !labels.iter().any(|label| label == ": u64"),
        "explicit numeric type should not receive a duplicate inlay: {labels:?}"
    );
}

#[test]
fn expression_inlays_distinguish_float_formats_and_record_constructors() {
    let source = r"
struct Weight { amount: bf16 }
fn make(weight: bf16) -> Weight { Weight { amount = weight } }
flow main() {
    let half = std.f16.sqrt(4f16)
    let weight = std.f16.to_bf16(half)
    let wide = std.bf16.to_f128(weight)
    let tiny = std.f128.epsilon
    let record = make(weight)
}
";
    let (_project, _default, uri) = accepted_project_session("float-inlays", source);
    let mut session = ArcweftLspSession::new(
        &LspConfig::default()
            .with_profile_id("dev")
            .with_arbitrary_expression_type_inlays(true),
    );
    open_text(&mut session, uri.clone(), source);
    let labels = inlay_hint_labels(&mut session, uri);
    for expected in [": f16", ": bf16", ": f128"] {
        assert!(
            labels.iter().any(|label| label == expected),
            "{expected}: {labels:?}"
        );
    }
    // A call returning the nominal type gets a hint. Its record literal does not.
    assert_eq!(
        labels
            .iter()
            .filter(|label| label.as_str() == ": Weight")
            .count(),
        1,
        "{labels:?}"
    );
}

#[test]
fn numeric_inlays_keep_nested_sites_separate_from_neighbors() {
    let source = r"
flow main() {
    let before = 9i32
    let outer = {
        let first = 1
        let second = 2i32
        first + second
    }
    let after = 3i32
}
";
    let (_project, mut session, uri) = accepted_project_session("nested-number-inlays", source);
    let hints = inlay_hints(&mut session, uri);
    let lines: Vec<_> = hints.iter().map(|hint| hint.position.line).collect();
    assert_eq!(lines, [3, 4], "{hints:?}");
}

#[test]
fn inlay_hint_request_without_accepted_project_returns_empty() {
    let uri = "file:///unaccepted-inlays.arcw"
        .parse::<Uri>()
        .expect("uri");
    let source = r"
flow @flow.unaccepted_inlays unaccepted_inlays {
    let matcher = _ > 80i64
    let count = 42
}
";
    let mut session = ArcweftLspSession::new(&LspConfig::default());
    open_text(&mut session, uri.clone(), source);

    assert!(
        inlay_hint_labels(&mut session, uri).is_empty(),
        "standalone parsing must not create a second semantic authority"
    );
}

#[test]
fn inlay_hints_require_the_exact_accepted_project_source() {
    let source = r"
flow @flow.accepted_inlays accepted_inlays {
    let matcher = _ > 80i64
    let count = 42
}
";
    let (_project, session, uri) = accepted_project_session("accepted-inlay-boundary", source);
    let profile = session.profile_for_uri(&uri).clone();
    let mut documents = crate::documents::DocumentStore::default();

    let stale = documents
        .open(
            DidOpenTextDocumentParams {
                text_document: TextDocumentItem::new(
                    uri.clone(),
                    "arcweft".to_owned(),
                    2,
                    source.replacen("80i64", "81i64", 1),
                ),
            },
            PositionEncoding::Utf16,
        )
        .expect("stale document parse");
    assert!(
        crate::features::inlay::hints(&profile, &stale).is_empty(),
        "same-length stale editor bytes must not reuse or reconstruct accepted semantics"
    );

    let foreign_uri = "file:///foreign-inlays.arcw"
        .parse::<Uri>()
        .expect("foreign URI");
    let foreign = documents
        .open(
            DidOpenTextDocumentParams {
                text_document: TextDocumentItem::new(
                    foreign_uri,
                    "arcweft".to_owned(),
                    1,
                    source.to_owned(),
                ),
            },
            PositionEncoding::Utf16,
        )
        .expect("foreign document parse");
    assert!(
        crate::features::inlay::hints(&profile, &foreign).is_empty(),
        "matching bytes from a foreign document must not borrow accepted semantics"
    );
}

#[test]
fn expression_type_inlays_are_profile_gated_and_skip_trivial_sites() {
    let source = r"
struct MenuOption {
    label: String,
    enabled: bool,
}

fn option_label(option: MenuOption) -> String {
    option.label
}

flow @flow.expression_inlays expression_inlays {
    let base = 2i64
    let copy = base
    let total = base + 3i64
}
";

    let (_project, mut default_session, uri) =
        accepted_project_session("expression-inlays", source);
    let default_labels = inlay_hint_labels(&mut default_session, uri.clone());
    assert!(
        !default_labels.iter().any(|label| label == ": i64"),
        "expression type inlays should be opt-in, got {default_labels:?}"
    );

    let mut enabled_session = ArcweftLspSession::new(
        &LspConfig::default()
            .with_profile_id("dev")
            .with_arbitrary_expression_type_inlays(true),
    );
    open_text(&mut enabled_session, uri.clone(), source);
    assert!(
        enabled_session
            .profile_for_uri(&uri)
            .accepted_environment()
            .is_some(),
        "expression-inlay profile was not accepted: {:#?}",
        enabled_session.profile_for_uri(&uri).diagnostics()
    );
    let enabled_hints = inlay_hints(&mut enabled_session, uri);
    let enabled_labels = inlay_hint_string_labels(&enabled_hints);
    let i64_inlays = enabled_labels
        .iter()
        .filter(|label| label.as_str() == ": i64")
        .count();
    assert!(
        i64_inlays >= 1,
        "expected an expression inlay for the binary expression; got {enabled_labels:?}"
    );
    assert!(
        i64_inlays < 3,
        "literal and trivial path expression sites should stay suppressed; got {enabled_labels:?}"
    );
    assert!(
        enabled_labels.iter().any(|label| label == ": String"),
        "enabled expression inlays should include non-trivial selector expressions; got {enabled_labels:?}"
    );
    assert!(
        !enabled_labels.iter().any(|label| label == ": MenuOption"),
        "aggregate literal sites should stay suppressed under the conservative expression inlay policy; got {enabled_labels:?}"
    );
    let unique_sites = enabled_hints
        .iter()
        .filter_map(|hint| {
            let InlayHintLabel::String(label) = &hint.label else {
                return None;
            };
            Some((hint.position.line, hint.position.character, label.as_str()))
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        unique_sites.len(),
        enabled_hints.len(),
        "expression inlays should not duplicate the same label at the same source position: {enabled_hints:?}"
    );
}

#[test]
fn hover_in_child_module_uses_exact_dialogue_application_character() {
    let project = TestProject::new("hover-child-dialogue-character");
    project.write(
        "arcw.toml",
        r#"schema = 1

[package]
id = "org.arcweft.tests.dialogue.application"
version = "0.1.0"

[profiles.dev]
kind = "game"
source = "src/main.arcw"
"#,
    );
    let root_source = r"use crate.side.child_helper

pub character root_speaker {}

flow @flow.root_dialogue root_dialogue {
    root_speaker[Hello[p]]
}
";
    project.write("src/main.arcw", root_source);
    let child_source = r"mod crate.side

pub character child_speaker {}

pub fn child_helper() -> Unit {
    ()
}

flow @flow.child_dialogue child_dialogue {
    child_speaker[Hello[p]]
}
";
    project.write("src/side.arcw", child_source);

    let root_uri = file_uri(&project.path("src/main.arcw"));
    let uri = file_uri(&project.path("src/side.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, root_uri, root_source);
    open_text(&mut session, uri.clone(), child_source);
    let profile = session.profile_for_uri(&uri);
    assert!(
        profile.accepted_environment().is_some(),
        "child document should belong to an accepted project generation: {:?}",
        profile.diagnostics()
    );
    let accepted = profile
        .accepted_environment()
        .expect("child document accepted environment");
    assert!(
        accepted.executable().is_some(),
        "child dialogue project must be executable: {:?}",
        profile.diagnostics()
    );

    let hover = hover_text(&mut session, uri, child_source, "child_speaker[");
    assert!(
        hover.contains("CharacterDialogue content application"),
        "{hover}"
    );
    assert!(hover.contains("@character.side.child_speaker"), "{hover}");
    assert!(hover.contains("DialogueLine"), "{hover}");
    assert!(!hover.contains("@character.root_speaker"), "{hover}");
}

fn accepted_project_session(name: &str, source: &str) -> (TestProject, ArcweftLspSession, Uri) {
    let project = TestProject::new(name);
    project.write(
        "arcw.toml",
        r#"schema = 1

[package]
id = "org.arcweft.tests.accepted.project"
version = "0.1.0"

[profiles.dev]
kind = "game"
source = "src/main.arcw"
"#,
    );
    project.write("src/main.arcw", source);
    let uri = file_uri(&project.path("src/main.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, uri.clone(), source);
    (project, session, uri)
}

fn accepted_dialogue_project_session(
    name: &str,
    source: &str,
) -> (TestProject, ArcweftLspSession, Uri) {
    let project = TestProject::new(name);
    project.write(
        "arcw.toml",
        r#"schema = 1

[package]
id = "org.arcweft.tests.accepted.dialogue"
version = "0.1.0"

[profiles.dev]
kind = "game"
source = "src/main.arcw"
"#,
    );
    project.write("src/main.arcw", source);
    let uri = file_uri(&project.path("src/main.arcw"));
    let mut session = ArcweftLspSession::new(&LspConfig::default().with_profile_id("dev"));
    open_text(&mut session, uri.clone(), source);
    (project, session, uri)
}

pub(super) fn open_text(session: &mut ArcweftLspSession, uri: Uri, text: &str) {
    let open = Notification::new(
        DidOpenTextDocument::METHOD.to_owned(),
        crate::test_support::open_params(uri, text),
    );
    session.handle_notification(open).expect("open fixture");
}

fn completion_labels(session: &mut ArcweftLspSession, uri: Uri) -> Vec<lsp_types::CompletionItem> {
    let response = session.handle_request(Request {
        id: RequestId::from(1),
        method: Completion::METHOD.to_owned(),
        params: serde_json::json!(CompletionParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position: Position::new(0, 0),
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: None,
        }),
    });
    let response = response.result.expect("completion response");
    match serde_json::from_value::<CompletionResponse>(response)
        .expect("completion response decodes")
    {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    }
}

fn quest_adapter_metadata() -> String {
    let mut metadata = base_adapter_metadata();
    metadata.exports.types = vec![AdapterTypeExport {
        name: AdapterTypeName::new("PlayerStats").expect("type name"),
        visibility: ManifestVisibility::Public,
        opaque_producer: AdapterOpaqueTypeProducerId::try_new("fixture.project.external-types")
            .expect("opaque type producer"),
        shape: AdapterTypeShape::Record {
            fields: vec![
                AdapterTypeField {
                    name: FieldName::new("score").expect("field name"),
                    ty: TypeReference::new("i32").expect("type reference"),
                },
                AdapterTypeField {
                    name: FieldName::new("tags").expect("field name"),
                    ty: TypeReference::new("Vec<String>").expect("type reference"),
                },
            ],
        },
    }];
    metadata.exports.functions = vec![AdapterFunctionExport {
        name: FunctionName::new("quest_evaluate").expect("function name"),
        visibility: ManifestVisibility::Public,
        params: vec![AdapterParameter {
            name: FieldName::new("stats").expect("field name"),
            ty: TypeReference::new("PlayerStats").expect("type reference"),
        }],
        return_type: TypeReference::new("String").expect("type reference"),
        purity: FunctionPurity::Pure,
        effects: Vec::new(),
    }];
    encode_adapter_metadata(metadata)
}

fn hover_text(session: &mut ArcweftLspSession, uri: Uri, source: &str, needle: &str) -> String {
    let response = session.handle_request(Request {
        id: RequestId::from(2),
        method: HoverRequest::METHOD.to_owned(),
        params: serde_json::json!(HoverParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position: position_of(source, needle),
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        }),
    });
    let hover =
        serde_json::from_value::<lsp_types::Hover>(response.result.expect("hover response"))
            .expect("hover response decodes");
    match hover.contents {
        lsp_types::HoverContents::Scalar(lsp_types::MarkedString::String(text)) => text,
        other => panic!("unexpected hover contents: {other:?}"),
    }
}

fn native_signature_response(
    session: &Arc<RwLock<ArcweftLspSession>>,
    runtime: &SignatureRequestRuntime,
    client: &Connection,
    request_id: i32,
    uri: Uri,
    position: Position,
) -> Response {
    let id = RequestId::from(request_id);
    let prepared = session
        .read()
        .expect("session read")
        .prepare_signature_request(
            id.clone(),
            SignatureHelpParams {
                text_document_position_params: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri },
                    position,
                },
                work_done_progress_params: WorkDoneProgressParams::default(),
                context: None,
            },
            runtime.registry(),
        )
        .expect("prepared signature request");
    runtime
        .submit(prepared)
        .expect("submitted signature request");
    match client
        .receiver
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("signature response")
    {
        Message::Response(response) => response,
        other => panic!("unexpected signature message: {other:?}"),
    }
}

fn inlay_hint_labels(session: &mut ArcweftLspSession, uri: Uri) -> Vec<String> {
    inlay_hint_string_labels(&inlay_hints(session, uri))
}

fn inlay_hints(session: &mut ArcweftLspSession, uri: Uri) -> Vec<InlayHint> {
    let response = session.handle_request(Request {
        id: RequestId::from(4),
        method: InlayHintRequest::METHOD.to_owned(),
        params: serde_json::json!(InlayHintParams {
            text_document: TextDocumentIdentifier { uri },
            range: Range::new(Position::new(0, 0), Position::new(10, 0)),
            work_done_progress_params: WorkDoneProgressParams::default(),
        }),
    });
    serde_json::from_value::<Vec<InlayHint>>(response.result.expect("inlay hint response"))
        .expect("inlay hint response decodes")
}

fn inlay_hint_string_labels(hints: &[InlayHint]) -> Vec<String> {
    hints
        .iter()
        .filter_map(|hint| match &hint.label {
            InlayHintLabel::String(label) => Some(label.clone()),
            InlayHintLabel::LabelParts(_) => None,
        })
        .collect()
}

pub(super) fn position_of(source: &str, needle: &str) -> Position {
    let offset = source.find(needle).expect("needle in source");
    let before = &source[..offset];
    let line = before.bytes().filter(|byte| *byte == b'\n').count();
    let character = before
        .rsplit_once('\n')
        .map_or(before.len(), |(_, tail)| tail.len());
    Position::new(
        u32::try_from(line).expect("fixture line fits"),
        u32::try_from(character).expect("fixture character fits"),
    )
}

pub(super) fn position_after(source: &str, needle: &str) -> Position {
    let start = source.find(needle).expect("needle in source");
    let end = start + needle.len();
    let before = &source[..end];
    let line = before.bytes().filter(|byte| *byte == b'\n').count();
    let character = before
        .rsplit_once('\n')
        .map_or(before.len(), |(_, tail)| tail.len());
    Position::new(
        u32::try_from(line).expect("fixture line fits"),
        u32::try_from(character).expect("fixture character fits"),
    )
}

fn canonical_project_manifest(package: &str, profile_tables: &str) -> String {
    format!(
        "schema = 1\n\n[package]\nid = \"org.arcweft.tests.{package}\"\nversion = \"0.1.0\"\n{profile_tables}"
    )
}

fn base_adapter_metadata() -> AdapterMetadata {
    let mut metadata = serde_json::from_str::<AdapterMetadata>(ADAPTER_METADATA)
        .expect("canonical adapter metadata fixture");
    metadata.requirements.clear();
    metadata.exports.types.clear();
    metadata.exports.functions.clear();
    metadata.exports.activities.clear();
    metadata
}

fn adapter_metadata_with_function(function: &str, parameter: &str, result: &str) -> String {
    let mut metadata = base_adapter_metadata();
    metadata.exports.functions = vec![AdapterFunctionExport {
        name: FunctionName::new(function).expect("function name"),
        visibility: ManifestVisibility::Public,
        params: vec![AdapterParameter {
            name: FieldName::new("value").expect("field name"),
            ty: TypeReference::new(parameter).expect("parameter type"),
        }],
        return_type: TypeReference::new(result).expect("return type"),
        purity: FunctionPurity::Pure,
        effects: Vec::new(),
    }];
    encode_adapter_metadata(metadata)
}

fn encode_adapter_metadata(mut metadata: AdapterMetadata) -> String {
    metadata.abi_hash = metadata.computed_abi_hash().expect("adapter ABI hash");
    metadata.payload_hash = metadata
        .computed_payload_hash()
        .expect("adapter payload hash");
    serde_json::to_string_pretty(&metadata).expect("adapter metadata JSON")
}

fn external_module_project_manifest(
    package: &str,
    import: &str,
    mount: &str,
    metadata_path: &str,
    metadata_source: &str,
) -> String {
    let metadata = serde_json::from_str::<AdapterMetadata>(metadata_source)
        .expect("canonical adapter metadata");
    let family = match &metadata.target {
        AdapterTarget::Rust(_) => "rust",
        AdapterTarget::Wasm(_) => "wasm",
        AdapterTarget::Process(_) => "process",
    };
    let raw_hash = RawDigest::for_bytes(metadata_source.as_bytes());
    format!(
        r#"schema = 1

[package]
id = "org.arcweft.tests.{package}"
version = "0.1.0"

[external-modules.{import}]
mount = "{mount}"
metadata = "{metadata_path}"
metadata-hash = "{raw_hash}"
expected-package = "{}"
expected-version = "{}"
expected-module = "{}"
expected-family = "{family}"
expected-abi-hash = "{}"
visibility = "package"
demand = "required"

[profiles.dev]
kind = "server"
entry = "@entry.server.main"
source = "src/main.arcw"
external-modules = ["{import}"]
"#,
        metadata.package.id, metadata.package.version, metadata.module.id, metadata.abi_hash,
    )
}
