#[test]
fn runtime_fault_and_session_identity_are_checked_authorities() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/runtime_fault_has_no_public_constructor.rs");
    cases.compile_fail("tests/ui/runtime_session_identity_is_not_serde.rs");
}

#[test]
fn runtime_trigger_admission_has_no_external_constructor() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/runtime_trigger_admission_has_no_public_constructor.rs");
}
