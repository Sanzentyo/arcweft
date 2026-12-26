//! IEEE binary128 stored as its interchange bits. All finite arithmetic,
//! including fused multiply-add and narrowing, rounds directly to the
//! destination with ties to even. Bit operations never quiet a NaN.

use super::{BF16, F16, FloatFormat, interchange_bits};
use rustc_apfloat::ieee::{BFloat, Double, Half, Quad, Single};
use rustc_apfloat::{Float, FloatConvert, Round};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;
use std::ops::{Add, Div, Mul, Neg, Rem, Sub};

/// A binary128 value with 113 significant bits and a 15-bit exponent.
/// Serialization uses 16 little-endian bytes, including for NaNs and signed zeros.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(from = "[u8; 16]", into = "[u8; 16]")]
#[repr(transparent)]
pub struct F128(u128);

impl F128 {
    const SIGN: u128 = 1 << 127;
    const EXPONENT: u128 = 0x7fff << 112;
    pub const ZERO: Self = Self(0);
    pub const NEG_ZERO: Self = Self(Self::SIGN);
    pub const ONE: Self = Self(0x3fff << 112);
    pub const EPSILON: Self = Self((0x3fff - 112) << 112);
    pub const PI: Self = Self(0x4000_921f_b544_42d1_8469_898c_c517_01b8);
    pub const INFINITY: Self = Self(Self::EXPONENT);
    pub const NEG_INFINITY: Self = Self(Self::SIGN | Self::EXPONENT);
    pub const NAN: Self = Self(Self::EXPONENT | (1 << 111));
    pub const MAX: Self = Self(Self::EXPONENT - 1);
    pub const MIN_POSITIVE: Self = Self(1 << 112);

    #[must_use]
    pub const fn from_bits(bits: u128) -> Self {
        Self(bits)
    }
    #[must_use]
    pub const fn to_bits(self) -> u128 {
        self.0
    }
    #[must_use]
    pub const fn from_le_bytes(bytes: [u8; 16]) -> Self {
        Self(u128::from_le_bytes(bytes))
    }
    #[must_use]
    pub const fn to_le_bytes(self) -> [u8; 16] {
        self.0.to_le_bytes()
    }
    #[must_use]
    pub const fn abs(self) -> Self {
        Self(self.0 & !Self::SIGN)
    }
    #[must_use]
    pub const fn is_sign_negative(self) -> bool {
        self.0 & Self::SIGN != 0
    }
    #[must_use]
    pub const fn is_sign_positive(self) -> bool {
        !self.is_sign_negative()
    }
    #[must_use]
    pub const fn is_finite(self) -> bool {
        self.abs().0 < Self::EXPONENT
    }
    #[must_use]
    pub const fn is_infinite(self) -> bool {
        self.abs().0 == Self::EXPONENT
    }
    #[must_use]
    pub const fn is_nan(self) -> bool {
        self.abs().0 > Self::EXPONENT
    }

    fn quad(self) -> Quad {
        Quad::from_bits(self.0)
    }

    fn from_ieee<T: Float + FloatConvert<Quad>>(value: T) -> Self {
        let converted: Quad = value.convert(&mut false).value;
        Self(converted.to_bits())
    }

    fn rounded<T: Float>(self) -> T
    where
        Quad: FloatConvert<T>,
    {
        self.quad().convert(&mut false).value
    }

    #[must_use]
    pub fn to_f16(self) -> F16 {
        F16::from_bits(interchange_bits(self.rounded::<Half>()))
    }
    #[must_use]
    pub fn to_bf16(self) -> BF16 {
        BF16::from_bits(interchange_bits(self.rounded::<BFloat>()))
    }
    #[must_use]
    pub fn to_f32(self) -> f32 {
        f32::from_bits(interchange_bits(self.rounded::<Single>()))
    }
    #[must_use]
    pub fn to_f64(self) -> f64 {
        f64::from_bits(interchange_bits(self.rounded::<Double>()))
    }

    #[must_use]
    pub fn mul_add(self, multiplier: Self, addend: Self) -> Self {
        Self(
            self.quad()
                .mul_add(multiplier.quad(), addend.quad())
                .value
                .to_bits(),
        )
    }
    fn integral(self, round: Round) -> Self {
        Self(self.quad().round_to_integral(round).value.to_bits())
    }
    #[must_use]
    pub fn floor(self) -> Self {
        self.integral(Round::TowardNegative)
    }
    #[must_use]
    pub fn ceil(self) -> Self {
        self.integral(Round::TowardPositive)
    }
    #[must_use]
    pub fn round(self) -> Self {
        self.integral(Round::NearestTiesToAway)
    }
    #[must_use]
    pub fn trunc(self) -> Self {
        self.integral(Round::TowardZero)
    }
    #[must_use]
    pub fn fract(self) -> Self {
        self - self.trunc()
    }
}

impl From<[u8; 16]> for F128 {
    fn from(bytes: [u8; 16]) -> Self {
        Self::from_le_bytes(bytes)
    }
}
impl From<F128> for [u8; 16] {
    fn from(value: F128) -> Self {
        value.to_le_bytes()
    }
}
macro_rules! widen {
    ($src:ty, $ieee:ty) => {
        impl From<$src> for F128 {
            fn from(value: $src) -> Self {
                Self::from_ieee(<$ieee>::from_bits(u128::from(value.to_bits())))
            }
        }
    };
}
widen!(F16, Half);
widen!(BF16, BFloat);
widen!(f32, Single);
widen!(f64, Double);

impl PartialEq for F128 {
    fn eq(&self, other: &Self) -> bool {
        !self.is_nan() && (self.0 == other.0 || (self.abs().0 == 0 && other.abs().0 == 0))
    }
}
impl PartialOrd for F128 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.quad().partial_cmp(&other.quad())
    }
}
impl Neg for F128 {
    type Output = Self;
    fn neg(self) -> Self {
        Self(self.0 ^ Self::SIGN)
    }
}
macro_rules! arithmetic {
    ($trait:ident, $method:ident, $op:tt) => {
        impl $trait for F128 {
            type Output = Self;
            fn $method(self, rhs: Self) -> Self {
                Self((self.quad() $op rhs.quad()).value.to_bits())
            }
        }
    };
}
arithmetic!(Add, add, +);
arithmetic!(Sub, sub, -);
arithmetic!(Mul, mul, *);
arithmetic!(Div, div, /);

impl Rem for F128 {
    type Output = Self;

    fn rem(self, rhs: Self) -> Self {
        if !self.is_finite() || !rhs.is_finite() || rhs == Self::ZERO {
            return Self((self.quad() % rhs.quad()).value.to_bits());
        }
        if self.abs().to_bits() < rhs.abs().to_bits() {
            return self;
        }

        // In units of the divisor's least significant bit the magnitude
        // is exactly (a * 2^(p-q)) mod b. Reduce after each shift so no
        // intermediate exceeds 128 bits, even for the largest exponent gap.
        let (a, p) = FloatFormat::F128.finite_magnitude(self.to_bits());
        let (b, q) = FloatFormat::F128.finite_magnitude(rhs.to_bits());
        debug_assert!(p >= q);
        let mut remaining = p.abs_diff(q);
        let mut remainder = a % b;
        while remaining > 0 && remainder != 0 {
            // A nonzero remainder is below b, which has at most 113 bits.
            let shift = remaining.min(remainder.leading_zeros());
            remainder = (remainder << shift) % b;
            remaining -= shift;
        }
        let magnitude = Self(Quad::from_u128(remainder).value.scalbn(q).to_bits());
        if self.is_sign_negative() {
            -magnitude
        } else {
            magnitude
        }
    }
}

impl fmt::Display for F128 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&super::format_f128(*self))
    }
}
impl fmt::Debug for F128 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::ops::AddAssign for F128 {
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}
