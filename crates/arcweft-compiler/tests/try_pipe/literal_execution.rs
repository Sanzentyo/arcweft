//! Typed literals and closed constant expressions share the executable value boundary.

use arcweft_compiler::project::ProjectCompileDiagnostic;

use super::{RuntimeValue, assert_case, compile_source, execution};

#[test]
fn const_blocks_fold_before_the_runtime_partition_is_published() {
    use arcweft_core::awbc::schema::{AwbcInstruction, AwbcTerminator};
    use arcweft_runtime_plan::awbc_lower::AwbcLowerer;

    for term in [
        "const { 42i32 }",
        "const { let base = 40i32; base + 2i32 }",
        "const { if true { 42i32 } else { 1i32 / 0i32 } }",
        "const { const { 21i32 } * 2i32 }",
        "const { twice(21i32) }",
        "constant()",
    ] {
        let source = format!(
            "fn twice(x: i32) -> i32 {{ x * 2i32 }}\n\
             fn constant() -> i32 {{ const {{ 42i32 }} }}\n\
             entry cli @entry.main {{ goto @flow.main }}\n\
             flow main() -> i32 {{ return {term} }}"
        );
        let compiled = compile_source(&source).unwrap_or_else(|error| panic!("{term}: {error:?}"));
        let program = AwbcLowerer::new(&compiled.plan, &compiled.dialogue_content, "const.arcw")
            .lower()
            .unwrap()
            .program;
        assert!(
            program
                .instructions
                .iter()
                .any(|op| matches!(op, AwbcInstruction::LoadConst { .. }))
        );
        assert!(
            !program
                .instructions
                .iter()
                .any(|op| matches!(op, AwbcInstruction::Binary { .. }))
        );
        if term != "constant()" {
            assert!(
                !program
                    .blocks
                    .iter()
                    .any(|block| matches!(block.terminator, AwbcTerminator::ProjectCall { .. }))
            );
        }
        execution::assert_native_return(&source, "42");
        execution::assert_awbc_return(&source, RuntimeValue::i32(42));
    }
}

#[test]
fn const_dependencies_retain_their_type_across_blocks() {
    assert_case(
        "",
        "flow main() -> i32 {\n    let base = const { 40i32 }\n    let answer = const { base + 2i32 }\n    return answer\n}",
        RuntimeValue::i32(42),
        "42",
    );
    assert_case(
        "",
        "flow main() -> i32 { return const { let empty = const {}; 42i32 } }",
        RuntimeValue::i32(42),
        "42",
    );
}

#[test]
fn const_float_results_preserve_nan_payloads_infinities_and_both_zeros() {
    assert_case(
        "",
        r"flow main() -> bool {
            let wide = const { std.f128.from_bits(0x7fff_8000_0000_0000_0000_0000_0000_00bdu128) }
            let weight = const { std.bf16.from_bits(0x7fc4u16) }
            let half = const { std.f16.from_bits(0x7e01u16) }
            let positive = const { 0f32 }
            let negative = const { -0f32 }
            let infinity = const { std.f64.neg_infinity }
            let payload = std.f128.to_bits(wide) == 0x7fff_8000_0000_0000_0000_0000_0000_00bdu128
            let narrow = std.bf16.to_bits(weight) == 0x7fc4u16 && std.f16.to_bits(half) == 0x7e01u16
            let unordered = wide != wide && !(wide <= wide) && weight != weight && half != half
            let signs = std.f32.is_sign_positive(positive) && std.f32.is_sign_negative(negative)
            let unbounded = std.f64.is_infinite(infinity) && std.f64.is_sign_negative(infinity)
            return payload && narrow && unordered && signs && unbounded
        }",
        RuntimeValue::Bool(true),
        "true",
    );
}

#[test]
fn float_sum_rounds_each_item_in_source_order_and_preserves_the_empty_type() {
    assert_case(
        "",
        r"flow main() -> bool {
            let weights: Vec<bf16> = [1.25bf16, 2bf16]
            let precise: Vec<f128> = [1f128, std.f128.epsilon]
            let half: Array<f16, 3> = [2048f16, 1f16, -2048f16]
            let empty: Vec<f32> = []
            let folded = const { let xs: Vec<f64> = [0.25f64, 0.75f64]; xs.sum() }
            let wide = weights.sum() == 3.25bf16 && precise.sum() > 1f128
            let unit = std.f32.to_bits(empty.sum()) == 0u32
            return wide && unit && half.sum() == 0f16 && folded == 1f64
        }",
        RuntimeValue::Bool(true),
        "true",
    );
}

#[test]
fn float_like_hex_digits_remain_part_of_the_integer() {
    assert_case(
        "",
        "flow main() -> bool { return 0xbf16 == 48918i32 && 0xf16 == 3862i32 && 0xf128 == 61736i32 }",
        RuntimeValue::Bool(true),
        "true",
    );
}

#[test]
fn const_rejections_include_the_phase_boundary_even_in_unused_functions() {
    for (term, expected) in [
        ("const { x + 2i32 }", "sema.const.runtime_capture"),
        ("const { 1i32 / 0i32 }", "compiler.const.fault"),
        (
            "const { assert.check(false); 42i32 }",
            "compiler.const.fault",
        ),
        ("const { return 41i32; 42i32 }", "sema.const.control_escape"),
        (
            "const { log.info(\"oops\"); 42i32 }",
            "sema.const.operation",
        ),
    ] {
        let source = format!("fn unused(x: i32) -> i32 {{ {term} }}");
        let error = compile_source(&source).expect_err("const admission must fail before emission");
        let issue = error
            .project()
            .diagnostics()
            .iter()
            .find(|issue| {
                issue
                    .diagnostic()
                    .code()
                    .is_some_and(|code| code.as_str() == expected)
            })
            .unwrap_or_else(|| panic!("{term}: {error:?}"));
        let span = issue
            .diagnostic()
            .span()
            .expect("positioned const diagnostic");
        assert_eq!(&source[span.range().as_range()], term);
    }
}

#[test]
fn signed_literal_admission_precedes_any_backend_or_call_reachability() {
    use arcweft_core::value::RuntimeInt;
    for (suffix, minimum) in [
        ("i8", RuntimeInt::I8(i8::MIN)),
        ("i16", RuntimeInt::I16(i16::MIN)),
        ("i32", RuntimeInt::I32(i32::MIN)),
        ("i64", RuntimeInt::I64(i64::MIN)),
        ("i128", RuntimeInt::I128(i128::MIN)),
        ("isize", RuntimeInt::ISize(i64::MIN)),
    ] {
        let value = minimum.as_i128().to_string();
        for term in [format!("{value}{suffix}"), "val()".to_owned()] {
            assert_case(
                &format!("fn val() -> {suffix} {{ {value}{suffix} }}"),
                &format!("flow main() -> {suffix} {{ return {term} }}"),
                RuntimeValue::Int(minimum),
                &value,
            );
        }
        let magnitude = minimum.as_i128().unsigned_abs();
        for term in [magnitude.to_string(), format!("-{}", magnitude + 1)] {
            let source = format!("fn unused() -> {suffix} {{ {term}{suffix} }}");
            let error = compile_source(&source).expect_err("out-of-range literal");
            let diagnostic = error
                .project()
                .diagnostics()
                .iter()
                .map(ProjectCompileDiagnostic::diagnostic)
                .find(|diagnostic| {
                    diagnostic
                        .code()
                        .is_some_and(|code| code.as_str() == "sema.integer.out_of_range")
                })
                .unwrap_or_else(|| panic!("{source}: {error:?}"));
            let span = diagnostic.span().expect("literal span");
            assert_eq!(&source[span.range().as_range()], format!("{term}{suffix}"));
        }
    }
}

#[test]
fn numeric_context_flows_through_both_operands_without_widening() {
    assert_case(
        r"fn quarter() -> f16 { 1.5 - 1.25 }
fn negative() -> bf16 { -0.125 + 0.25 }
fn whole() -> u64 { 1 + 2 }
fn scale(n: f128) -> f128 { n * 2.0 }",
        r"flow main() -> bool {
            let half: f16 = 1.5 + 0.25
            let rounded = 2048.0 + 1.0 + 0f16
            let weight = 1bf16
            let right = (1.0 + 0.00390625) == weight
            let left = weight == (1.0 + 0.00390625)
            let signed = -1.0 < weight && (1.0 - 0.75) == quarter()
            let input = scale(1.0 + 0.25) == 2.5f128
            let constants = const { -0.5 + 0.25bf16 }
            let ok = constants == -0.25bf16 && negative() == 0.125bf16 && whole() == 3u64
            return half == 1.75f16 && rounded == 2048f16 && right && left && signed && input && ok
        }",
        RuntimeValue::Bool(true),
        "true",
    );
}

#[test]
fn incompatible_operands_are_rejected_before_reachability_and_offer_typed_edits() {
    for (body, offending, original, replacement) in [
        ("let value: f16 = 1", "1", "", "f16"),
        ("let value: bf16 = 1f16", "1f16", "f16", "bf16"),
        ("let value = 1bf16 + 2f16", "2f16", "f16", "bf16"),
        ("let value = 1f16 == 2bf16", "2bf16", "bf16", "f16"),
        ("let value = 1f128 <= 2f32", "2f32", "f32", "f128"),
        ("let value = 1u64 < 2i32", "2i32", "i32", "u64"),
    ] {
        let source = format!("fn unused() {{ {body} }}");
        let failure = compile_source(&source).expect_err("mismatched operands");
        let diagnostic = failure
            .project()
            .diagnostics()
            .iter()
            .map(ProjectCompileDiagnostic::diagnostic)
            .find(|d| {
                d.code()
                    .is_some_and(|code| code.as_str() == "sema.type.mismatch")
            })
            .unwrap_or_else(|| panic!("{source}: {failure:?}"));
        assert_eq!(
            &source[diagnostic.span().unwrap().range().as_range()],
            offending
        );
        let [suggestion] = diagnostic.suggestions() else {
            panic!("{diagnostic:?}")
        };
        let [edit] = suggestion.edits() else {
            panic!("{suggestion:?}")
        };
        let range = edit.span().range().as_range();
        assert_eq!(&source[range.clone()], original);
        assert_eq!(edit.replacement(), replacement);
        let mut corrected = source;
        corrected.replace_range(range, replacement);
        compile_source(&corrected).unwrap_or_else(|error| panic!("{corrected}: {error:?}"));
    }
}
