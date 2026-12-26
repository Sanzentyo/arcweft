//! Binary128 elementary functions. Evaluate at 256 bits, then round the
//! exact significand and exponent of the intermediate to the target binade.
//! No host native extended-precision format or process-global state is used.

use super::{F128, FloatFormat};
use astro_float_num::{BigFloat, Consts, INF_NEG, INF_POS, NAN, RoundingMode, Sign, Word};
use num_bigint::BigUint;

const PRECISION: usize = 256;
const ROUND: RoundingMode = RoundingMode::ToEven;

impl F128 {
    fn extended(self) -> BigFloat {
        if self.is_nan() {
            return NAN;
        }
        if self.is_infinite() {
            return if self.is_sign_negative() {
                INF_NEG
            } else {
                INF_POS
            };
        }
        let (significand, exponent) = FloatFormat::F128.finite_magnitude(self.to_bits());
        let mut value = BigFloat::from_u128(significand, PRECISION);
        if let Some(leading) = value.exponent()
            && significand != 0
        {
            value.set_exponent(leading + exponent);
        }
        if self.is_sign_negative() {
            value.set_sign(Sign::Neg);
        }
        value
    }

    fn from_extended(value: &BigFloat) -> Self {
        let Some((words, _, sign, exponent, _)) = value.as_raw_parts() else {
            return if value.is_inf_pos() {
                Self::INFINITY
            } else if value.is_inf_neg() {
                Self::NEG_INFINITY
            } else {
                Self::NAN
            };
        };
        let magnitude = if value.is_zero() || exponent < -16494 {
            Self::ZERO
        } else if exponent > 16384 {
            Self::INFINITY
        } else {
            let mut numerator = words
                .iter()
                .rev()
                .fold(BigUint::from(0u8), |n, &word| (n << Word::BITS) + word);
            let mut denominator = BigUint::from(1u8);
            let shift = exponent
                - i32::try_from(words.len() * Word::BITS as usize)
                    .expect("bounded working precision");
            if shift < 0 {
                denominator <<= shift.unsigned_abs();
            } else {
                numerator <<= shift.unsigned_abs();
            }
            FloatFormat::F128
                .round_ratio(numerator, denominator, false)
                .map_or(Self::INFINITY, Self::from_bits)
        };
        if sign == Sign::Neg {
            -magnitude
        } else {
            magnitude
        }
    }

    #[must_use]
    pub fn sqrt(self) -> Self {
        if self == Self::ZERO {
            self
        } else {
            Self::from_extended(&self.extended().sqrt(PRECISION, ROUND))
        }
    }

    fn unary(self, operation: fn(&BigFloat, usize, RoundingMode, &mut Consts) -> BigFloat) -> Self {
        let Ok(mut constants) = Consts::new() else {
            return Self::NAN;
        };
        Self::from_extended(&operation(
            &self.extended(),
            PRECISION,
            ROUND,
            &mut constants,
        ))
    }

    #[must_use]
    pub fn sin(self) -> Self {
        if self == Self::ZERO {
            self
        } else {
            self.unary(BigFloat::sin)
        }
    }
    #[must_use]
    pub fn cos(self) -> Self {
        self.unary(BigFloat::cos)
    }
    #[must_use]
    pub fn tan(self) -> Self {
        if self == Self::ZERO {
            self
        } else {
            self.unary(BigFloat::tan)
        }
    }
    #[must_use]
    pub fn ln(self) -> Self {
        self.unary(BigFloat::ln)
    }
    #[must_use]
    pub fn log2(self) -> Self {
        self.unary(BigFloat::log2)
    }
    #[must_use]
    pub fn log10(self) -> Self {
        self.unary(BigFloat::log10)
    }
    #[must_use]
    pub fn exp(self) -> Self {
        if self > Self::from(16384.0) {
            return Self::INFINITY;
        }
        if self < Self::from(-16384.0) {
            return Self::ZERO;
        }
        self.unary(BigFloat::exp)
    }
    #[must_use]
    pub fn exp2(self) -> Self {
        Self::from(2.0).powf(self)
    }

    #[must_use]
    pub fn powf(self, power: Self) -> Self {
        if power == Self::ZERO || self == Self::ONE {
            return Self::ONE;
        }
        if self.is_nan() || power.is_nan() {
            return Self::NAN;
        }
        if power.is_infinite() {
            return if self.abs() == Self::ONE {
                Self::ONE
            } else if (self.abs() > Self::ONE) == power.is_sign_positive() {
                Self::INFINITY
            } else {
                Self::ZERO
            };
        }
        let odd = self.is_sign_negative() && power.abs() % Self::from(2.0) == Self::ONE;
        let magnitude = if self == Self::ZERO || self.is_infinite() {
            if self.is_infinite() == power.is_sign_positive() {
                Self::INFINITY
            } else {
                Self::ZERO
            }
        } else if self.is_sign_negative() && power.trunc() != power {
            Self::NAN
        } else {
            let Ok(mut constants) = Consts::new() else {
                return Self::NAN;
            };
            Self::from_extended(&self.abs().extended().pow(
                &power.extended(),
                PRECISION,
                ROUND,
                &mut constants,
            ))
        };
        if odd { -magnitude } else { magnitude }
    }

    /// The signs of both arguments select a quadrant even when one or
    /// both values are zeros or infinities.
    #[must_use]
    pub fn atan2(self, x: Self) -> Self {
        if self.is_nan() || x.is_nan() {
            return Self::NAN;
        }
        let Ok(mut constants) = Consts::new() else {
            return Self::NAN;
        };
        let angle = if self == Self::ZERO || (x.is_infinite() && self.is_finite()) {
            if x.is_sign_negative() {
                Self::PI
            } else {
                Self::ZERO
            }
        } else if x == Self::ZERO || (self.is_infinite() && x.is_finite()) {
            Self::PI / Self::from(2.0)
        } else {
            let ratio = if x.is_infinite() {
                Self::ONE.extended()
            } else {
                self.abs()
                    .extended()
                    .div(&x.abs().extended(), PRECISION, ROUND)
            };
            let first = ratio.atan(PRECISION, ROUND, &mut constants);
            if x.is_sign_negative() {
                Self::from_extended(&constants.pi(PRECISION, ROUND).sub(&first, PRECISION, ROUND))
            } else {
                Self::from_extended(&first)
            }
        };
        if self.is_sign_negative() {
            -angle
        } else {
            angle
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::float::parse_f128;

    #[test]
    fn elementary_functions_keep_the_wide_exponent_and_the_low_mantissa_bits() {
        for value in [
            F128::ONE,
            F128::ONE + F128::EPSILON,
            -F128::MAX,
            F128::MIN_POSITIVE,
            F128::from_bits(1),
            F128::from_bits((1 << 112) - 1),
        ] {
            assert_eq!(F128::from_extended(&value.extended()), value);
        }
        let two = F128::from(2.0);
        assert_eq!(
            two.sqrt().to_bits(),
            0x3fff_6a09_e667_f3bc_c908_b2fb_1366_ea95
        );
        assert_eq!(F128::from(4096.0).log2(), F128::from(12.0));
        assert_eq!(F128::from(4096.0).exp2().log2(), F128::from(4096.0));
        assert_eq!(F128::from(100.0).log10(), two);
        assert_eq!(F128::from(-2.0).powf(F128::from(3.0)), F128::from(-8.0));
        assert_eq!(
            F128::ONE.exp(),
            parse_f128("2.7182818284590452353602874713526625").unwrap()
        );
        assert_eq!(
            F128::ONE.sin(),
            parse_f128("0.84147098480789650665250232163029899962").unwrap()
        );
        assert_eq!(
            F128::ONE.cos(),
            parse_f128("0.54030230586813971740093660744297660").unwrap()
        );
        assert_eq!(
            (F128::ONE + F128::EPSILON).ln(),
            F128::EPSILON - (F128::EPSILON * F128::EPSILON) / two
        );
        let huge = parse_f128("1e4000").unwrap();
        assert!(huge.sqrt().is_finite());
        assert!(huge.sqrt() > parse_f128("9.99e1999").unwrap());
        assert_eq!(F128::NEG_ZERO.atan2(-F128::ONE), -F128::PI);
        assert_eq!(
            F128::INFINITY.atan2(F128::INFINITY),
            F128::PI / F128::from(4.0)
        );
        assert_eq!(F128::NEG_ZERO.sin().to_bits(), F128::NEG_ZERO.to_bits());
        assert_eq!(F128::NEG_ZERO.sqrt().to_bits(), F128::NEG_ZERO.to_bits());
        assert_eq!(F128::ZERO.ln(), F128::NEG_INFINITY);
        assert!((-F128::ONE).sqrt().is_nan());
        assert!(F128::INFINITY.sin().is_nan());
    }
}
