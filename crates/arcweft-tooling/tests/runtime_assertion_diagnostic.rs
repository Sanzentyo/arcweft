use arcweft_core::effect::{
    RuntimeAssertion, RuntimeAssertionFailure, RuntimeAssertionGuardId, RuntimeAssertionProfile,
};
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName, SourceRange};
use arcweft_tooling::runtime_diagnostic::{
    RUNTIME_ASSERTION_FAILED_CODE, RuntimeAssertionDiagnosticIdentity,
    project_persisted_assertion_failure,
};

#[test]
fn persisted_failure_requires_a_source_map_for_labels_and_never_infers_session_identity() {
    let source = SourceDocument::try_new(
        SourceDocumentId::try_new("arcweft-test://runtime-diagnostic").unwrap(),
        SourceName::path("runtime-diagnostic.arcw"),
        "assert.check(ready)",
    )
    .unwrap();
    let span = source.span(SourceRange::new(13, 18)).unwrap();
    let failure = RuntimeAssertionFailure::new(RuntimeAssertion::new(
        RuntimeAssertionGuardId::try_from_bytes([7; 16]).unwrap(),
        "ready".to_owned(),
        "not ready".to_owned(),
        RuntimeAssertionProfile::Always,
    ));

    let unmapped = project_persisted_assertion_failure(&failure, None);
    assert!(unmapped.primary().is_none());
    assert!(unmapped.secondary().is_empty());
    assert_eq!(unmapped.guard(), failure.assertion().guard());
    assert_eq!(
        unmapped.identity(),
        &RuntimeAssertionDiagnosticIdentity::PersistedOnly
    );
    let diagnostic = project_persisted_assertion_failure(&failure, Some(span.clone()));
    assert_eq!(diagnostic.code(), RUNTIME_ASSERTION_FAILED_CODE);
    assert_eq!(diagnostic.message(), failure.assertion().message());
    assert_eq!(diagnostic.primary().unwrap().span(), &span);
    assert_eq!(
        diagnostic.primary().unwrap().message(),
        failure.assertion().condition()
    );
    assert!(diagnostic.secondary().is_empty());
    assert_eq!(
        diagnostic.identity(),
        &RuntimeAssertionDiagnosticIdentity::PersistedOnly
    );
}
