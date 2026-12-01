#[test]
fn public_parser_and_syntax_authorities_have_checked_entrypoints() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/parse_error_construction.rs");
    cases.compile_fail("tests/ui/try_expr_construction.rs");
    cases.compile_fail("tests/ui/unbound_fragment_is_not_parsed_source.rs");
    cases.compile_fail("tests/ui/attached_fragment_is_not_source_file.rs");
    cases.compile_fail("tests/ui/syntax_node_id_has_no_raw_constructor.rs");
    cases.compile_fail("tests/ui/syntax_session_ids_are_not_serde.rs");
    cases.compile_fail("tests/ui/typed_node_constructor_is_private.rs");
    cases.compile_fail("tests/ui/attached_flow_fields_private.rs");
}
