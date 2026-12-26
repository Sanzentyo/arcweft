//! Direct conversion between decimal digits and interchange encodings.
//! The retained prefix is bounded by the last possible binary midpoint.
//! Printing compares exact integer distances to both rounding boundaries.

use super::{BF16, F128, FloatFormat};
use num_bigint::BigUint;
use std::cmp::Ordering;

impl FloatFormat {
    /// Every halfway value is an integer multiple of 2^-(bias+fraction_bits),
    /// hence has at most that many fractional decimal digits. A nonzero tail
    /// beyond that point can only break an exact tie.
    fn encode_digits(self, mut digits: impl Iterator<Item = u8>, mut point: i64) -> Option<u128> {
        let Some((leading, first)) = digits.by_ref().enumerate().find(|(_, d)| *d != 0) else {
            return Some(0);
        };
        point = point.saturating_sub(i64::try_from(leading).ok()?);
        let fraction = self.fraction_bits();
        let bias = self.bias();
        let places = i64::from(bias) + i64::from(fraction);
        if point > i64::from(bias) + 1 {
            return None;
        }
        let mut digits = std::iter::once(first).chain(digits);
        if point <= -places {
            return digits.all(|digit| digit < 10).then_some(0);
        }
        let keep = usize::try_from(point + places).ok()?;
        let mut prefix: Vec<_> = digits.by_ref().take(keep).collect();
        let mut sticky = false;
        for digit in digits {
            if digit > 9 {
                return None;
            }
            sticky |= digit != 0;
        }
        while prefix.last() == Some(&0) {
            prefix.pop();
        }
        let mut numerator = BigUint::from_radix_be(&prefix, 10)?;
        let power = i32::try_from(point - i64::try_from(prefix.len()).ok()?).ok()?;
        let mut denominator = BigUint::from(1u8);
        if power > 0 {
            numerator *= BigUint::from(10u8).pow(power.unsigned_abs());
        } else if power < 0 {
            denominator = BigUint::from(10u8).pow(power.unsigned_abs());
        }

        self.round_ratio(numerator, denominator, sticky)
    }

    /// Round a nonnegative exact ratio, optionally with a nonzero tail
    /// immediately above a midpoint. Overflow has no finite encoding.
    pub(super) fn round_ratio(
        self,
        mut numerator: BigUint,
        mut denominator: BigUint,
        sticky: bool,
    ) -> Option<u128> {
        let bias = self.bias();
        let fraction = self.fraction_bits();
        // Choose the binade by comparing integers. Subnormals share one
        // fixed step with the least normal value.
        let mut exponent =
            i32::try_from(numerator.bits()).ok()? - i32::try_from(denominator.bits()).ok()?;
        let too_high = if exponent >= 0 {
            numerator < (&denominator << exponent.unsigned_abs())
        } else {
            (&numerator << exponent.unsigned_abs()) < denominator
        };
        exponent -= i32::from(too_high);
        if exponent > bias {
            return None;
        }
        exponent = exponent.max(1 - bias);
        let shift = i32::try_from(fraction).ok()? - exponent;
        if shift >= 0 {
            numerator <<= shift.unsigned_abs();
        } else {
            denominator <<= shift.unsigned_abs();
        }

        let quotient = u128::try_from(&numerator / &denominator).ok()?;
        let twice_remainder = (numerator - &denominator * quotient) << 1u32;
        let increment = match twice_remainder.cmp(&denominator) {
            Ordering::Greater => true,
            Ordering::Equal => sticky || quotient & 1 != 0,
            Ordering::Less => false,
        };
        let base = u128::try_from(exponent + bias - 1).ok()? << fraction;
        let encoding = base + quotient + u128::from(increment);
        let infinity = ((1_u128 << self.exponent_bits()) - 1) << fraction;
        (encoding < infinity).then_some(encoding)
    }

    fn decimal_string(self, bits: u128) -> String {
        let fraction = self.fraction_bits();
        let hidden = 1u128 << fraction;
        let sign = if bits >> (self.exponent_bits() + fraction) == 0 {
            ""
        } else {
            "-"
        };
        let field = (bits >> fraction) & ((1 << self.exponent_bits()) - 1);
        let trailing = bits & (hidden - 1);
        if field == (1 << self.exponent_bits()) - 1 {
            return if trailing == 0 {
                format!("{sign}inf")
            } else {
                "NaN".into()
            };
        }
        if field == 0 && trailing == 0 {
            return format!("{sign}0");
        }
        let (significand, exponent) = self.finite_magnitude(bits);
        let binade = exponent + i32::try_from(significand.ilog2()).expect("significand width");
        // floor(log10(2) * binade), within one digit over all supported encodings.
        let mut decimal_exponent = (binade * 78913).div_euclid(1 << 18);
        let mut unit = BigUint::from(1u8) << (exponent - 2).max(0).unsigned_abs();
        let mut divisor = BigUint::from(1u8) << (2 - exponent).max(0).unsigned_abs();
        if decimal_exponent > 0 {
            divisor *= BigUint::from(10u8).pow(decimal_exponent.unsigned_abs());
        } else if decimal_exponent < 0 {
            unit *= BigUint::from(10u8).pow(decimal_exponent.unsigned_abs());
        }

        let mut numerator = &unit * (significand << 2);
        let mut upper = &unit << 1u32;
        // At a power of two the previous representable may be in a narrower binade.
        let mut lower = if field > 1 && trailing == 0 {
            unit
        } else {
            upper.clone()
        };
        while numerator < divisor {
            numerator *= 10u8;
            upper *= 10u8;
            lower *= 10u8;
            decimal_exponent -= 1;
        }
        while numerator >= &divisor * 10u8 {
            divisor *= 10u8;
            decimal_exponent += 1;
        }

        let inclusive = bits & 1 == 0;
        let mut coefficient = 0u128;
        let mut places = decimal_exponent;
        loop {
            let digit = u8::try_from(&numerator / &divisor).expect("normalized decimal digit");
            numerator -= &divisor * digit;
            coefficient = coefficient * 10 + u128::from(digit);
            let gap = &divisor - &numerator;
            let down = numerator < lower || (inclusive && numerator == lower);
            let up = gap < upper || (inclusive && gap == upper);
            if down || up {
                if up && (!down || numerator > gap || (numerator == gap && coefficient & 1 != 0)) {
                    coefficient += 1;
                }
                break;
            }
            numerator *= 10u8;
            upper *= 10u8;
            lower *= 10u8;
            places -= 1;
        }
        while coefficient.is_multiple_of(10) {
            coefficient /= 10;
            places += 1;
        }
        render_decimal(sign, coefficient, places)
    }
}

fn render_decimal(sign: &str, coefficient: u128, places: i32) -> String {
    let digits = coefficient.to_string();
    let point = i32::try_from(digits.len()).expect("bounded coefficient") + places;
    if point <= -8 || places > 8 {
        let (lead, rest) = digits.split_at(1);
        let separator = if rest.is_empty() { "" } else { "." };
        format!("{sign}{lead}{separator}{rest}e{}", point - 1)
    } else if point <= 0 {
        format!(
            "{sign}0.{}{digits}",
            "0".repeat(point.unsigned_abs() as usize)
        )
    } else if places >= 0 {
        format!(
            "{sign}{digits}{}",
            "0".repeat(places.unsigned_abs() as usize)
        )
    } else {
        let (whole, rest) = digits.split_at(point.unsigned_abs() as usize);
        format!("{sign}{whole}.{rest}")
    }
}

/// Rounds a nonnegative decimal directly to bfloat16.
pub fn decimal_bf16(digits: impl Iterator<Item = u8>, point: i64) -> Option<BF16> {
    FloatFormat::BF16
        .encode_digits(digits, point)
        .and_then(|bits| u16::try_from(bits).ok())
        .map(BF16::from_bits)
}

/// Rounds a nonnegative decimal directly to binary128.
pub fn decimal_f128(digits: impl Iterator<Item = u8>, point: i64) -> Option<F128> {
    FloatFormat::F128
        .encode_digits(digits, point)
        .map(F128::from_bits)
}

#[must_use]
pub fn format_bf16(value: BF16) -> String {
    FloatFormat::BF16.decimal_string(u128::from(value.to_bits()))
}

#[must_use]
pub fn format_f128(value: F128) -> String {
    FloatFormat::F128.decimal_string(value.to_bits())
}
