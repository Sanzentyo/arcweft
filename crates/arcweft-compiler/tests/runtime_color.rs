use arcweft_compiler::project::ProjectCompileDiagnostic;
use arcweft_compiler::source::compile_source;
use arcweft_core::{
    awbc::{codec::AwbcDecodeBudget, schema::AwbcProgram},
    value::RuntimeValue,
};
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;

#[path = "support/execution.rs"]
mod execution;

const COLOR_ROUNDTRIP: &str = r##"
entry cli @entry.main { goto @flow.main }

fn echo(color: Color) -> Color { color }

fn classify(color: Color) -> String {
    if echo(color) == rgb("#ff2a70") { "preserved" } else { "changed" }
}

flow main() -> String { return classify(rgb("#ff2a70")) }
"##;

#[test]
fn rgba8_color_survives_ordinary_function_parameter_and_return_in_both_backends() {
    execution::assert_native_return(COLOR_ROUNDTRIP, "preserved");
    execution::assert_awbc_return(
        COLOR_ROUNDTRIP,
        RuntimeValue::String("preserved".to_owned()),
    );
}

#[test]
fn rgb_residualizes_to_a_canonical_awbc_color_constant() {
    let compiled = compile_source(COLOR_ROUNDTRIP).expect("Color function compiles");
    let report = AwbcLowerer::new(
        &compiled.plan,
        &compiled.dialogue_content,
        "runtime_color.arcw",
    )
    .lower()
    .expect("Color arguments lower to verified AWBC");
    let bytes = report
        .program
        .encode_canonical()
        .expect("Color AWBC encodes canonically");
    let decoded = AwbcProgram::decode_canonical(&bytes, AwbcDecodeBudget::default())
        .expect("Color AWBC decodes canonically");

    assert_eq!(decoded, report.program);
    assert!(decoded.runtime_types.iter().any(|ty| matches!(
        ty.shape(),
        arcweft_core::awbc::schema::AwbcRuntimeTypeShape::Color
    )));
    assert!(decoded.constants.iter().any(|constant| matches!(
        constant,
        arcweft_core::awbc::schema::AwbcConstant::Color(color)
            if color.rgba8() == [255, 42, 112, 255]
    )));
}

#[test]
fn contextual_colors_use_the_same_rgba8_value_in_every_position() {
    let source = r##"
entry cli @entry.main { goto @flow.main }
fn accent() -> Color { "#f08c" }
fn accept(value: Color) -> bool { value == accent() }
flow main() -> bool {
    let text = "#f08c"
    let color: Color = "#ff0088cc"
    return text == "#f08c" && color == rgb("#f08c") && accept("#ff0088cc")
}
"##;
    execution::assert_native_return(source, "true");
    execution::assert_awbc_return(source, RuntimeValue::Bool(true));
    for invalid in [
        "#ggg",
        "#ff",
        "#12345",
        "#fff!",
        "",
        "blue",
        "@color.primary",
    ] {
        let source = format!(r#"fn accent() -> Color {{ "{invalid}" }}"#);
        compile_source(&source).expect_err("invalid hex color");
    }
}

#[test]
fn standard_float_members_retain_width_and_ieee_bits() {
    let source = r"
entry cli @entry.main { goto @flow.main }
fn read_pi() -> f64 { std.f64.pi }
flow main() -> bool {
    let pi = std.f64.to_bits(read_pi()) == 4614256656552045848u64 && std.f32.to_bits(std.f32.pi) == 1078530011u32
    let nan = std.f32.to_bits(std.f32.nan) == 2143289344u32 && std.f64.to_bits(std.f64.nan) == 9221120237041090560u64
    let infinite = std.f32.is_infinite(-std.f32.infinity) && std.f64.is_infinite(std.f64.infinity)
    let negative = std.f32.to_bits(std.f32.neg_infinity) == 0xff80_0000u32 && std.f64.to_bits(std.f64.neg_infinity) == 0xfff0_0000_0000_0000u64
    let epsilon = std.f32.epsilon > 0.0f32 && std.f64.epsilon > 0.0f64
    return pi && nan && infinite && negative && epsilon && std.f64.sqrt(4.0f64) == 2.0f64
}
";
    execution::assert_native_return(source, "true");
    execution::assert_awbc_return(source, RuntimeValue::Bool(true));
    compile_source("fn invalid() -> f64 { std.f32.pi }").expect_err("no implicit widening");
    compile_source("fn invalid(std: i32) -> f64 { std.f64.pi }")
        .expect_err("local shadows namespace");
}

#[test]
fn binary16_literals_operations_and_conversions_keep_the_selected_width() {
    let source = r"
entry cli @entry.main { goto @flow.main }
fn half(x: f16) -> f16 { x / 2.0f16 }
fn from_context() -> f16 { 1.000488281250000000000000001 }
flow main() -> bool {
    let tie = std.f16.to_bits(1.00048828125f16) == 0x3c00u16
    let precise = std.f16.to_bits(from_context()) == 0x3c01u16
    let tiny = std.f16.to_bits(0.000000059604644775390625f16) == 1u16
    let maximum = std.f16.to_bits(65504f16) == 0x7bffu16
    let suffixes = 1f16 == 1.0f16 && 1f32 == 1.0f32 && 1f64 == 1.0f64
    let zero = std.f16.to_bits(-0.0f16) == 0x8000u16
    let nan = std.f16.to_bits(std.f16.from_bits(0x7e55u16)) == 0x7e55u16
    let infinity = std.f16.is_infinite(std.f16.infinity) && std.f16.is_sign_negative(std.f16.neg_infinity)
    let arithmetic = half(3.0f16) + std.f16.sqrt(4.0f16) == 3.5f16
    let rounded = 2048.0f16 + 1.0f16 == 2048.0f16
    let constants = std.f16.to_bits(std.f16.pi) == 0x4248u16 && std.f16.is_nan(std.f16.nan) && std.f16.epsilon > 0.0f16
    let wider = std.f16.to_f32(1.5f16) == 1.5f32 && std.f16.to_f64(0.5f16) == 0.5f64
    let narrower = std.f32.to_f16(1.5f32) == 1.5f16 && std.f64.to_f16(1.0004882812500002f64) == from_context()
    return tie && precise && tiny && maximum && suffixes && zero && nan && infinity && arithmetic && rounded && constants && wider && narrower
}
";
    execution::assert_native_return(source, "true");
    execution::assert_awbc_return(source, RuntimeValue::Bool(true));
}

#[test]
fn bfloat16_is_distinct_from_binary16_even_with_the_same_bit_width() {
    let source = r"
entry cli @entry.main { goto @flow.main }
fn bfloat_value() -> bf16 { 1.003906250000000000000000001 }
flow main() -> bool {
    let tie = std.bf16.to_bits(1.00390625bf16) == 0x3f80u16
    let exact = std.bf16.to_bits(bfloat_value()) == 0x3f81u16
    let zero = std.bf16.to_bits(-0.0bf16) == 0x8000u16 && std.bf16.to_bits(0bf16) == 0u16
    let sign = std.bf16.to_bits(-0bf16) == 0x8000u16
    let nan = std.bf16.to_bits(std.bf16.from_bits(0x7fc5u16)) == 0x7fc5u16
    let fused = std.bf16.to_bits(std.bf16.mul_add(1.5bf16, 1.0078125bf16, std.bf16.from_bits(0x8001u16))) == 0x3fc1u16
    let large = std.bf16.is_finite(1.0e30bf16) && std.bf16.is_infinite(std.bf16.infinity)
    let rounded = 256bf16 + 1bf16 == 256.0bf16
    let constants = std.bf16.to_bits(std.bf16.pi) == 0x4049u16 && std.bf16.epsilon == 0.0078125bf16
    let convert = std.bf16.to_f16(1.5bf16) == 1.5f16 && std.f16.to_bf16(1.5f16) == 1.5bf16
    let expanded = std.bf16.to_f128(std.bf16.sqrt(4bf16)) == 2f128
    return tie && exact && zero && sign && nan && fused && large && rounded && constants && convert && expanded
}
";
    execution::assert_native_return(source, "true");
    execution::assert_awbc_return(source, RuntimeValue::Bool(true));
}

#[test]
fn binary128_retains_its_exponent_low_bits_and_fused_operation() {
    let source = r"
entry cli @entry.main { goto @flow.main }
fn next_quad() -> f128 { 1.0000000000000000000000000000000002 }
flow main() -> bool {
    let next = next_quad()
    let exact = std.f128.to_bits(next) == 0x3fff_0000_0000_0000_0000_0000_0000_0001u128
    let epsilon = next - 1f128 == std.f128.epsilon
    let fused = std.f128.mul_add(next, 1f128 - std.f128.epsilon, -1f128) == -(std.f128.epsilon * std.f128.epsilon)
    let large = std.f128.is_finite(1.0e4000f128) && std.f64.is_infinite(std.f128.to_f64(1.0e4000f128))
    let zero = std.f128.to_bits(-0.0f128) == 0x8000_0000_0000_0000_0000_0000_0000_0000u128
    let nan = std.f128.to_bits(std.f128.from_bits(0x7fff_8000_0000_0000_0000_0000_0000_1234u128)) == 0x7fff_8000_0000_0000_0000_0000_0000_1234u128
    let pi = std.f128.to_bits(std.f128.pi) == 0x4000_921f_b544_42d1_8469_898c_c517_01b8u128
    let roots = std.f128.sqrt(4.0f128) == 2.0f128 && std.f64.to_f128(0.5f64) == 0.5f128
    let once = std.f128.to_bf16(1.0039062500000000000000000000000002f128) == 1.0078125bf16
    return exact && epsilon && fused && large && zero && nan && pi && roots && once
}
";
    execution::assert_native_return(source, "true");
    execution::assert_awbc_return(source, RuntimeValue::Bool(true));
}

#[test]
fn float_literals_reject_mixed_types_and_point_to_overflow_before_lowering() {
    for source in [
        "fn invalid() -> bf16 { 1f16 }",
        "fn invalid() -> f16 { 1bf16 }",
        "fn invalid() -> f128 { std.bf16.pi }",
        "fn invalid() -> f128 { 1f128 + 2f64 }",
        "fn invalid() -> bf16 { std.bf16.from_bits(123u32) }",
        "fn invalid() -> f128 { std.f128.from_bits(123u64) }",
        "fn invalid() -> u64 { std.f128.to_bits(1f128) }",
        "fn invalid() -> bf16 { std.bf16.to_bf16(1bf16) }",
        "fn invalid() -> f128 { std.f128.to_f128(1f128) }",
        "fn invalid() -> f16 { std.f32.pi }",
        "fn invalid() -> f32 { 0.5f16 }",
        "fn invalid() -> f16 { std.f16.from_bits(123u32) }",
        "fn invalid() -> u32 { std.f16.to_bits(0.5f16) }",
        "fn invalid() -> f16 { 1.0f16 + 2.0f32 }",
        "fn invalid() -> f16 { std.f16.to_f16(0.5f16) }",
    ] {
        compile_source(source).expect_err(source);
    }
    for (width, term) in [
        ("f16", "65520.0f16"),
        ("f16", "65520.0"),
        ("bf16", "4.0e38bf16"),
        ("bf16", "4.0e38"),
        ("f128", "2.0e4932f128"),
        ("f128", "2.0e4932"),
        ("f32", "1.0e50f32"),
        ("f64", "1.0e500f64"),
    ] {
        let source = format!("fn unused() -> {width} {{ {term} }}");
        let error = compile_source(&source).expect_err(&source);
        let diagnostic = error
            .project()
            .diagnostics()
            .iter()
            .map(ProjectCompileDiagnostic::diagnostic)
            .find(|d| {
                d.code()
                    .is_some_and(|c| c.as_str() == "sema.float.out_of_range")
            })
            .unwrap_or_else(|| panic!("{source} {error:?}"));
        let span = diagnostic.span().expect("literal span");
        assert_eq!(&source[span.range().as_range()], term);
    }
}

#[test]
fn binary16_const_preserves_rounded_results_and_bits() {
    let source = r"
entry cli @entry.main { goto @flow.main }
flow main() -> bool {
    let rounded = const { 2048.0f16 + 1.0f16 }
    let bits = const { std.f16.to_bits(std.f16.from_bits(0x7e11u16)) }
    return rounded == 2048.0f16 && bits == 0x7e11u16
}
";
    execution::assert_native_return(source, "true");
    execution::assert_awbc_return(source, RuntimeValue::Bool(true));
}
