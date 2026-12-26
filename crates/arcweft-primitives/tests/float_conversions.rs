//! Check binary conversions and the exponent limits independently of the
//! decimal reader and printer.
use arcweft_primitives::float::{BF16, F16, FloatBits, FloatFormat};

#[test]
fn widening_preserves_every_finite_half_and_bfloat() {
    for raw in 0..=u16::MAX {
        for (narrow, single) in [
            (FloatBits::F16(raw), F16::from_bits(raw).to_f32()),
            (FloatBits::BF16(raw), BF16::from_bits(raw).to_f32()),
        ] {
            if !single.is_finite() {
                continue;
            }
            let wide = narrow.converted(FloatFormat::F128);
            assert_eq!(wide.converted(narrow.format()), narrow);
            assert_eq!(
                wide.converted(FloatFormat::F32),
                FloatBits::F32(single.to_bits())
            );
        }
    }
}

#[cfg(feature = "quad-math")]
mod quad_math {
    use arcweft_primitives::float::F128;

    #[test]
    fn powers_of_two_cross_subnormal_and_overflow_boundaries() {
        for (exponent, bits) in [
            (-16496, 0),
            (-16495, 0), // Exactly half of the smallest subnormal, ties to even.
            (-16494, 1),
            (-16493, 2),
            (-16383, 1 << 111),
            (-16382, 1 << 112),
            (0, 0x3fff << 112),
            (16383, 0x7ffe << 112),
            (16384, 0x7fff << 112),
        ] {
            let power = F128::from(f64::from(exponent));
            let value = power.exp2();
            assert_eq!(value.to_bits(), bits, "exp2({exponent})");
            if value.is_finite() && value != F128::ZERO {
                assert_eq!(value.log2(), power);
            }
        }
    }

    #[test]
    fn trigonometry_reduces_the_largest_finite_argument() {
        // Reference: reduce (2^113 - 1) * 2^16271 modulo 2π with 17,280
        // fractional bits using Machin's formula. Evaluate the Taylor series
        // at 512 bits and round each result once to binary128.
        let x = F128::MAX;
        assert_eq!(x.sin().to_bits(), 0x3ffe_e761_623d_b0b6_ffc8_7a22_04a2_b017);
        assert_eq!(x.cos().to_bits(), 0xbffd_39b7_257e_d4a6_f0d9_7d1c_b93e_f07e);
        assert_eq!(x.tan().to_bits(), 0xc000_8db7_162c_7114_540e_ca80_7fae_7391);
    }
}
