use lsp_server::{ErrorCode, Notification, Request};
use lsp_types::{
    DidChangeTextDocumentParams, SignatureHelp, TextDocumentContentChangeEvent,
    VersionedTextDocumentIdentifier,
    notification::{DidChangeTextDocument, Notification as LspNotification},
    request::{HoverRequest, InlayHintRequest, Request as LspRequest},
};

use super::{SOURCE, SignatureCacheFixture, position_after};

const REJECTED: &str = "fn sum(lhs: i64, rhs: i64) -> i64 { lhs + rhs }\nfn evaluate(value: i64) { sum(value, value, value); }\nentry server @entry.server.main { goto @flow.main }\nflow @flow.main main { let count = 42 }\n";

fn replace_source(fixture: &SignatureCacheFixture, version: i32, source: &str) {
    let requests = fixture.runtime.as_ref().unwrap().registry();
    fixture
        .session
        .write()
        .unwrap()
        .handle_notification_with_requests(
            Notification::new(
                DidChangeTextDocument::METHOD.to_owned(),
                DidChangeTextDocumentParams {
                    text_document: VersionedTextDocumentIdentifier {
                        uri: fixture.uri.clone(),
                        version,
                    },
                    content_changes: vec![TextDocumentContentChangeEvent {
                        range: None,
                        range_length: None,
                        text: source.to_owned(),
                    }],
                },
            ),
            requests,
        )
        .unwrap();
}

#[test]
fn semantic_lease_serves_signature_help_for_rejected_source() {
    let fixture =
        SignatureCacheFixture::new_with_source_tree("lsp-rejected-semantic-lease", REJECTED, &[]);
    let accepted = fixture.accepted();
    assert!(accepted.executable().is_none());
    let analysis = accepted
        .analysis()
        .expect("complete rejected-call semantics are retained");
    assert_eq!(analysis.final_analysis().call_diagnostics().count(), 1);
    let prepared = fixture.prepare(401, position_after(REJECTED, "sum(value,"));
    assert!(std::ptr::eq(
        prepared.lease().final_analysis(),
        analysis.final_analysis().as_ref()
    ));
    let response = fixture.publish(&prepared, fixture.execute(&prepared));
    assert!(response.error.is_none(), "{:?}", response.error);
    let help: SignatureHelp = serde_json::from_value(response.result.unwrap()).unwrap();
    let control =
        SignatureCacheFixture::new_with_source_tree("lsp-valid-semantic-lease", SOURCE, &[]);
    assert!(control.accepted().executable().is_some());
    let valid = control.prepare(400, position_after(SOURCE, "sum(value,"));
    let response = control.publish(&valid, control.execute(&valid));
    let expected: SignatureHelp = serde_json::from_value(response.result.unwrap()).unwrap();
    assert_eq!(
        help, expected,
        "a rejected argument list preserves the checked declaration"
    );
    let [signature] = help.signatures.as_slice() else {
        panic!("one declaration expected")
    };
    assert_eq!(help.active_signature, Some(0));
    assert_eq!(help.active_parameter, Some(1));
    assert_eq!(signature.active_parameter, help.active_parameter);
    let parameters = signature.parameters.as_deref().unwrap();
    assert_eq!(parameters.len(), 2);
    let utf16 = signature.label.encode_utf16().collect::<Vec<_>>();
    for (parameter, name) in parameters.iter().zip(["lhs", "rhs"]) {
        let lsp_types::ParameterLabel::LabelOffsets([start, end]) = parameter.label else {
            panic!("expected UTF-16 argument ranges")
        };
        let range = usize::try_from(start).unwrap()..usize::try_from(end).unwrap();
        let label = String::from_utf16(&utf16[range]).unwrap();
        assert!(label.contains(name), "{label}");
    }
    assert_eq!(accepted.signature_cache_snapshot_for_test().entries, 1);
}

fn sum_hover(fixture: &SignatureCacheFixture, source: &str) -> lsp_types::Hover {
    let response = fixture.session.write().unwrap().handle_request(Request {
        id: 405.into(),
        method: HoverRequest::METHOD.to_owned(),
        params: serde_json::json!({
            "textDocument": { "uri": fixture.uri },
            "position": position_after(source, "fn su"),
        }),
    });
    assert!(response.error.is_none(), "{:?}", response.error);
    serde_json::from_value(response.result.unwrap()).unwrap()
}

#[test]
fn semantic_lease_serves_hover_and_inlays_for_rejected_source() {
    let fixture = SignatureCacheFixture::new_with_source_tree(
        "lsp-rejected-semantic-features",
        REJECTED,
        &[],
    );
    assert!(fixture.accepted().executable().is_none());
    assert!(fixture.accepted().analysis().is_some());
    let control =
        SignatureCacheFixture::new_with_source_tree("lsp-valid-semantic-features", SOURCE, &[]);
    let hover = sum_hover(&fixture, REJECTED);
    assert_eq!(hover, sum_hover(&control, SOURCE));
    assert_eq!(
        hover.range,
        Some(lsp_types::Range::new(
            position_after(REJECTED, "fn "),
            position_after(REJECTED, "fn sum"),
        ))
    );
    let mut session = fixture.session.write().unwrap();
    let response = session.handle_request(Request {
        id: 406.into(),
        method: InlayHintRequest::METHOD.to_owned(),
        params: serde_json::json!({
            "textDocument": { "uri": fixture.uri },
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 4, "character": 0 } },
        }),
    });
    assert!(response.error.is_none(), "{:?}", response.error);
    let hints: Vec<lsp_types::InlayHint> =
        serde_json::from_value(response.result.unwrap()).unwrap();
    assert!(
        hints.iter().any(|hint| {
            hint.kind==Some(lsp_types::InlayHintKind::TYPE) && hint.position==position_after(REJECTED,"let count") &&
            matches!(&hint.label, lsp_types::InlayHintLabel::String(label) if label == ": i32")
        }),
        "{hints:?}"
    );
}

#[test]
fn semantic_lease_edit_cycle_rejects_stale_results_and_restores_execution() {
    let fixture = SignatureCacheFixture::new("lsp-semantic-lease-edit-cycle");
    assert!(fixture.accepted().executable().is_some());
    let old = fixture.prepare(402, position_after(SOURCE, "sum(value,"));
    let old_result = fixture.execute(&old).unwrap();
    replace_source(&fixture, 2, REJECTED);
    let rejected = fixture.accepted();
    assert!(rejected.executable().is_none());
    assert!(rejected.analysis().is_some());
    assert_eq!(rejected.signature_cache_snapshot_for_test().entries, 0);
    let response = fixture.publish(&old, Ok(old_result));
    assert_eq!(
        response.error.unwrap().code,
        ErrorCode::ContentModified as i32
    );
    assert_eq!(rejected.signature_cache_snapshot_for_test().entries, 0);
    let request = fixture.prepare(403, position_after(REJECTED, "sum(value,"));
    let response = fixture.publish(&request, fixture.execute(&request));
    assert!(response.error.is_none(), "{:?}", response.error);
    assert!(response.result.is_some_and(|value| !value.is_null()));
    replace_source(&fixture, 3, SOURCE);
    let repaired = fixture.accepted();
    assert!(repaired.executable().is_some());
    assert_eq!(repaired.signature_cache_snapshot_for_test().entries, 0);
    let request = fixture.prepare(404, position_after(SOURCE, "sum(value,"));
    let response = fixture.publish(&request, fixture.execute(&request));
    assert!(response.error.is_none(), "{:?}", response.error);
    assert!(response.result.is_some_and(|value| !value.is_null()));
}
