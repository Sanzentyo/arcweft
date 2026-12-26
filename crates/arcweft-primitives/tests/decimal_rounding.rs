//! Independent decimal midpoint oracle for formats without a stable Rust
//! primitive. A midpoint is an odd integer times a power of two. Multiplying
//! by powers of five gives its exact decimal expansion, even for subnormals.
use arcweft_primitives::float::{BF16, F16, F128, parse_bf16, parse_f16, parse_f128};
use num_bigint::BigUint;

fn check_midpoint(
    lower: u128,
    fraction_bits: u32,
    bias: i32,
    infinity: u128,
    parse: impl Fn(&str) -> Option<u128>,
) {
    let field = i32::try_from(lower >> fraction_bits).unwrap();
    let hidden = 1u128 << fraction_bits;
    let fraction = lower & (hidden - 1);
    let significand = if field == 0 {
        fraction
    } else {
        hidden | fraction
    };
    let exponent = field.max(1) - bias - i32::try_from(fraction_bits).unwrap() - 1;
    let mut midpoint = BigUint::from(2 * significand + 1);
    let places = if exponent < 0 {
        midpoint *= BigUint::from(5u8).pow(exponent.unsigned_abs());
        exponent.unsigned_abs()
    } else {
        midpoint <<= exponent.unsigned_abs();
        0
    };

    // The trailing unit probes the discarded tail of very long literals.
    midpoint *= 1_000_000_000_000u64;
    let negative = lower & 4 != 0;
    let sign = if negative { "-" } else { "" };
    let sign_bit = if negative { infinity + hidden } else { 0 };
    for (coefficient, round_up) in [
        (&midpoint - 1u8, false),
        (midpoint.clone(), lower & 1 == 1),
        (midpoint + 1u8, true),
    ] {
        let decimal = format!("{sign}{coefficient}e-{}", places + 12);
        let nearest = lower + u128::from(round_up);
        let expected = (nearest < infinity).then_some(nearest | sign_bit);
        assert_eq!(
            parse(&decimal),
            expected,
            "lower {lower:#x}, exponent {exponent}, round up {round_up}"
        );
    }
}

#[test]
fn binary16_and_bfloat16_choose_the_right_neighbor_at_every_boundary() {
    let half = u128::from(F16::INFINITY.to_bits());
    for lower in 0..half {
        check_midpoint(lower, 10, 15, half, |s| {
            parse_f16(s).map(|v| u128::from(v.to_bits()))
        });
    }
    let bfloat = u128::from(BF16::INFINITY.to_bits());
    for lower in 0..bfloat {
        check_midpoint(lower, 7, 127, bfloat, |s| {
            parse_bf16(s).map(|v| u128::from(v.to_bits()))
        });
    }
}

#[test]
fn binary128_checks_underflow_normal_transitions_and_overflow() {
    let infinity = F128::INFINITY.to_bits();
    let first = F128::MIN_POSITIVE.to_bits();
    let one = F128::ONE.to_bits();
    let mut state = 0x486d_b714_8099_c376_b15f_a8a5_4d64_b93cu128;
    let samples = std::iter::from_fn(|| {
        state ^= state << 21;
        state ^= state >> 35;
        state ^= state << 4;
        Some(state % infinity)
    })
    .take(512);
    for lower in samples.chain([
        0,
        1,
        2,
        3,
        first - 1,
        first,
        first + 1,
        one - 1,
        one,
        infinity - 3,
        infinity - 2,
        infinity - 1,
    ]) {
        check_midpoint(lower, 112, 16383, infinity, |s| {
            parse_f128(s).map(F128::to_bits)
        });
    }
}
