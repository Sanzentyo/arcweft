#[test]
fn hir_public_api_preserves_checked_construction_and_session_identity() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/hir_module_fields_private.rs");
    cases.compile_fail("tests/ui/raw_hir_id_view_slot_private.rs");
    cases.compile_fail("tests/ui/hir_ids_have_no_raw_constructors.rs");
    cases.compile_fail("tests/ui/hir_session_ids_are_not_serde.rs");
    cases.compile_fail("tests/ui/synthetic_key_construction_private.rs");
    cases.compile_fail("tests/ui/synthetic_identity_serde_absent.rs");
    cases.compile_fail("tests/ui/synthetic_identity_raw_projection_absent.rs");
    cases.compile_fail("tests/ui/final_select_fields_private.rs");
    cases.compile_fail("tests/ui/final_select_not_serde.rs");
    cases.compile_fail("tests/ui/final_call_fields_private.rs");
    cases.compile_fail("tests/ui/final_call_not_serde.rs");
    cases.compile_fail("tests/ui/final_thread_body_fields_private.rs");
    cases.compile_fail("tests/ui/final_flow_not_serde.rs");
}

#[test]
fn trigger_and_unsafe_audit_require_typed_identities() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/statement_identities_require_typed_ids.rs");
}
