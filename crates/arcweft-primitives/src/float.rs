//! Floating-point identities shared by the source, checker and runtime.
//! The format is independent of the operation. A single signature drives
//! overload admission, executable verification and argument decoding.
use serde::{Deserialize, Serialize};
use std::fmt;

mod decimal;
mod quad;
#[cfg(feature = "quad-math")]
mod quad_math;

pub use decimal::{decimal_bf16, decimal_f128, format_bf16, format_f128};
pub use half::{bf16 as BF16, f16 as F16};
pub use quad::F128;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum FloatFormat {
    F16,
    F32,
    F64,
    BF16,
    F128,
}

impl FloatFormat {
    pub const ALL: [Self; 5] = [Self::F16, Self::BF16, Self::F32, Self::F64, Self::F128];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::F16 => "f16",
            Self::BF16 => "bf16",
            Self::F128 => "f128",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|format| format.as_str() == text)
    }

    /// Match the longest type suffix. In particular, `bf16` ends in `f16`.
    pub fn split_suffix(literal: &str) -> Option<(&str, Self)> {
        Self::ALL
            .into_iter()
            .filter_map(|format| {
                literal
                    .strip_suffix(format.as_str())
                    .map(|text| (text, format))
            })
            .min_by_key(|(text, _)| text.len())
    }

    pub const fn bytes(self) -> usize {
        match self {
            Self::F16 | Self::BF16 => 2,
            Self::F128 => 16,
            Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    const fn exponent_bits(self) -> u32 {
        match self {
            Self::F16 => 5,
            Self::BF16 | Self::F32 => 8,
            Self::F64 => 11,
            Self::F128 => 15,
        }
    }

    fn fraction_bits(self) -> u32 {
        u32::try_from(self.bytes() * 8).expect("float width fits u32") - self.exponent_bits() - 1
    }

    const fn bias(self) -> i32 {
        (1 << (self.exponent_bits() - 1)) - 1
    }

    /// Split a finite interchange value into the unsigned integer
    /// significand and its power of two. Subnormals have no implicit bit.
    fn finite_magnitude(self, bits: u128) -> (u128, i32) {
        let fraction = self.fraction_bits();
        let hidden = 1u128 << fraction;
        let mask = (1u128 << self.exponent_bits()) - 1;
        let field = (bits >> fraction) & mask;
        debug_assert_ne!(field, mask);
        let trailing = bits & (hidden - 1);
        let significand = if field == 0 {
            trailing
        } else {
            hidden + trailing
        };
        let exponent = i32::try_from(field.max(1)).expect("finite exponent")
            - self.bias()
            - i32::try_from(fraction).expect("fraction width");
        (significand, exponent)
    }

    pub const fn semantic_tag(self) -> u8 {
        match self {
            Self::F32 => 0,
            Self::F64 => 1,
            Self::F16 => 2,
            Self::BF16 => 3,
            Self::F128 => 4,
        }
    }
    pub const fn from_semantic_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::F32),
            1 => Some(Self::F64),
            2 => Some(Self::F16),
            3 => Some(Self::BF16),
            4 => Some(Self::F128),
            _ => None,
        }
    }
}

impl fmt::Display for FloatFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Exact bits keep signed zeros and NaN payloads distinct in storage.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum FloatBits {
    F16(u16),
    BF16(u16),
    F128(u128),
    F32(u32),
    F64(u64),
}
impl FloatBits {
    pub const fn format(self) -> FloatFormat {
        match self {
            Self::F16(_) => FloatFormat::F16,
            Self::BF16(_) => FloatFormat::BF16,
            Self::F128(_) => FloatFormat::F128,
            Self::F32(_) => FloatFormat::F32,
            Self::F64(_) => FloatFormat::F64,
        }
    }

    /// Equality-based keys identify both signs of zero in a given format.
    /// Executable literals and snapshots retain the original bits instead.
    #[must_use]
    pub const fn normalized_zero(self) -> Self {
        match self {
            Self::F16(raw) if raw == F16::NEG_ZERO.to_bits() => Self::F16(0),
            Self::BF16(raw) if raw == BF16::NEG_ZERO.to_bits() => Self::BF16(0),
            Self::F32(raw) if raw == (-0.0f32).to_bits() => Self::F32(0),
            Self::F64(raw) if raw == (-0.0f64).to_bits() => Self::F64(0),
            Self::F128(raw) if raw == F128::NEG_ZERO.to_bits() => Self::F128(0),
            _ => self,
        }
    }

    /// Present exactly the payload bytes at the selected format.
    pub fn with_le_bytes<R>(self, consume: impl FnOnce(&[u8]) -> R) -> R {
        match self {
            Self::F16(bits) | Self::BF16(bits) => consume(&bits.to_le_bytes()),
            Self::F128(bits) => consume(&bits.to_le_bytes()),
            Self::F32(bits) => consume(&bits.to_le_bytes()),
            Self::F64(bits) => consume(&bits.to_le_bytes()),
        }
    }

    pub fn constant(format: FloatFormat, name: &str) -> Option<Self> {
        macro_rules! constant {
            ($ty:ident, $variant:ident, $pi:expr, $nan:expr) => {
                Self::$variant(match name {
                    "pi" => $pi.to_bits(),
                    "epsilon" => $ty::EPSILON.to_bits(),
                    "infinity" => $ty::INFINITY.to_bits(),
                    "neg_infinity" => $ty::NEG_INFINITY.to_bits(),
                    "nan" => $nan,
                    _ => return None,
                })
            };
        }
        Some(match format {
            FloatFormat::F16 => constant!(F16, F16, F16::PI, 0x7e00),
            FloatFormat::BF16 => constant!(BF16, BF16, BF16::PI, 0x7fc0),
            FloatFormat::F32 => constant!(f32, F32, std::f32::consts::PI, 0x7fc0_0000),
            FloatFormat::F64 => constant!(f64, F64, std::f64::consts::PI, 0x7ff8_0000_0000_0000),
            FloatFormat::F128 => constant!(F128, F128, F128::PI, F128::NAN.to_bits()),
        })
    }
}

// All APFloat formats expose raw bits as u128. Reject a mismatched
// destination type at compile time, including for the 16-bit formats.
fn interchange_bits<F: rustc_apfloat::Float, Bits>(value: F) -> Bits
where
    Bits: TryFrom<u128, Error: fmt::Debug>,
{
    const { assert!(F::BITS == size_of::<Bits>() * 8) }
    Bits::try_from(value.to_bits()).expect("APFloat encodes a value in its declared bit width")
}

impl FloatFormat {
    /// Parse a finite token directly at its target precision.
    #[must_use]
    pub fn parse_finite(self, text: &str) -> Option<FloatBits> {
        let bits = match self {
            Self::F16 => FloatBits::F16(parse_f16(text)?.to_bits()),
            Self::BF16 => FloatBits::BF16(parse_bf16(text)?.to_bits()),
            Self::F32 => FloatBits::F32(text.parse::<f32>().ok()?.to_bits()),
            Self::F64 => FloatBits::F64(text.parse::<f64>().ok()?.to_bits()),
            Self::F128 => FloatBits::F128(parse_f128(text)?.to_bits()),
        };
        bits.is_finite().then_some(bits)
    }

    /// Round an integer once, including when it exceeds 113 significant bits.
    #[must_use]
    pub fn round_integer(self, magnitude: u128, negative: bool) -> FloatBits {
        use rustc_apfloat::{
            Float,
            ieee::{BFloat, Double, Half, Quad, Single},
        };
        fn rounded<T: Float>(magnitude: u128, negative: bool) -> T {
            let value = T::from_u128(magnitude).value;
            if negative { -value } else { value }
        }
        match self {
            Self::F16 => FloatBits::F16(interchange_bits(rounded::<Half>(magnitude, negative))),
            Self::BF16 => FloatBits::BF16(interchange_bits(rounded::<BFloat>(magnitude, negative))),
            Self::F32 => FloatBits::F32(interchange_bits(rounded::<Single>(magnitude, negative))),
            Self::F64 => FloatBits::F64(interchange_bits(rounded::<Double>(magnitude, negative))),
            Self::F128 => FloatBits::F128(interchange_bits(rounded::<Quad>(magnitude, negative))),
        }
    }
}

impl fmt::Display for FloatBits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::F16(bits) => f.write_str(&format_f16(F16::from_bits(bits))),
            Self::BF16(bits) => f.write_str(&format_bf16(BF16::from_bits(bits))),
            Self::F32(bits) => f32::from_bits(bits).fmt(f),
            Self::F64(bits) => f64::from_bits(bits).fmt(f),
            Self::F128(bits) => F128::from_bits(bits).fmt(f),
        }
    }
}

impl FloatBits {
    #[must_use]
    pub const fn is_finite(self) -> bool {
        match self {
            Self::F16(raw) => F16::from_bits(raw).is_finite(),
            Self::BF16(raw) => BF16::from_bits(raw).is_finite(),
            Self::F32(raw) => f32::from_bits(raw).is_finite(),
            Self::F64(raw) => f64::from_bits(raw).is_finite(),
            Self::F128(raw) => F128::from_bits(raw).is_finite(),
        }
    }

    /// Widen to binary64 only when it can represent the entire finite source
    /// format. Binary128 always requires a separate wire representation.
    #[must_use]
    pub fn widen_to_f64(self) -> Option<f64> {
        match self {
            Self::F16(bits) => Some(F16::from_bits(bits).to_f64()),
            Self::BF16(bits) => Some(BF16::from_bits(bits).to_f64()),
            Self::F32(bits) => Some(f64::from(f32::from_bits(bits))),
            Self::F64(bits) => Some(f64::from_bits(bits)),
            Self::F128(_) => None,
        }
    }

    /// Widen first to a format capable of representing every finite input
    /// exactly. Narrowing then has one rounding step, even between the
    /// two different 16-bit formats.
    #[must_use]
    pub fn converted(self, target: FloatFormat) -> Self {
        if self.format() == target {
            return self;
        }
        let wide = match self {
            Self::F16(raw) => F128::from(F16::from_bits(raw)),
            Self::BF16(raw) => F128::from(BF16::from_bits(raw)),
            Self::F32(raw) => F128::from(f32::from_bits(raw)),
            Self::F64(raw) => F128::from(f64::from_bits(raw)),
            Self::F128(raw) => F128::from_bits(raw),
        };
        match target {
            FloatFormat::F16 => Self::F16(wide.to_f16().to_bits()),
            FloatFormat::BF16 => Self::BF16(wide.to_bf16().to_bits()),
            FloatFormat::F32 => Self::F32(wide.to_f32().to_bits()),
            FloatFormat::F64 => Self::F64(wide.to_f64().to_bits()),
            FloatFormat::F128 => Self::F128(wide.to_bits()),
        }
    }
}

/// Preserve which side of a binary16 midpoint the original binary64 value
/// occupies. A narrowing binary32 cast can land exactly on the midpoint.
/// Rounding an inexact intermediate to an odd low bit prevents a second tie.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the explicit narrowing is corrected by the discarded-bit test"
)]
pub fn narrow_f64_to_f16(value: f64) -> F16 {
    let rounded = value as f32;
    let wide = f64::from(rounded);
    let odd =
        if rounded.to_bits() & 1 != 0 || !value.is_finite() || wide.to_bits() == value.to_bits() {
            rounded
        } else if wide < value {
            rounded.next_up()
        } else {
            rounded.next_down()
        };
    F16::from_f32_const(odd)
}

// At a product midpoint even the least subnormal addend can decide
// the result. A binary64 accumulator can lose that bit for bfloat16.
fn fused_16<T: rustc_apfloat::Float>(a: u16, b: u16, c: u16) -> u16 {
    let expand = |bits| T::from_bits(u128::from(bits));
    interchange_bits(expand(a).mul_add(expand(b), expand(c)).value)
}

#[must_use]
pub fn mul_add_f16(a: F16, b: F16, c: F16) -> F16 {
    F16::from_bits(fused_16::<rustc_apfloat::ieee::Half>(
        a.to_bits(),
        b.to_bits(),
        c.to_bits(),
    ))
}

#[must_use]
pub fn mul_add_bf16(a: BF16, b: BF16, c: BF16) -> BF16 {
    BF16::from_bits(fused_16::<rustc_apfloat::ieee::BFloat>(
        a.to_bits(),
        b.to_bits(),
        c.to_bits(),
    ))
}

// The smallest binary16 half-step is 2^-25. Its exact decimal expansion
// has this many places. Parsing and rendering share the same unit.
const HALF_SCALE: u32 = 25;
const HALF_FACTOR: u128 = 5_u128.pow(HALF_SCALE);

/// Correctly round a nonnegative decimal to binary16 with ties to even.
/// The iterator supplies numeric digits (0..=9). `point` counts the
/// digits to the left of the decimal point, including any leading zeros.
/// Every midpoint is a multiple of 2^-25, so keeping 25 fractional decimal
/// places plus a sticky bit is sufficient, regardless of the input length.
pub fn decimal_f16(mut digits: impl Iterator<Item = u8>, mut point: i64) -> Option<F16> {
    let (leading, first) = digits
        .by_ref()
        .enumerate()
        .find(|(_, d)| *d != 0)
        .unwrap_or((0, 0));
    if first == 0 {
        return Some(F16::ZERO);
    }
    point = point.saturating_sub(i64::try_from(leading).ok()?);
    if point > 5 {
        return None;
    }
    let mut digits = std::iter::once(first).chain(digits);
    let mut scaled = 0_u128;
    for _ in 0..point + i64::from(HALF_SCALE) {
        let digit = digits.next().unwrap_or(0);
        if digit > 9 {
            return None;
        }
        scaled = scaled * 10 + u128::from(digit);
    }
    let units = scaled / HALF_FACTOR;
    let mut sticky = !scaled.is_multiple_of(HALF_FACTOR);
    for digit in digits {
        if digit > 9 {
            return None;
        }
        sticky |= digit != 0;
    }
    // Subnormals have a fixed 2^-24 step. Normal spacing doubles at
    // each binade and retains ten fraction bits plus the implicit one.
    let shift = units.checked_ilog2().unwrap_or(0).saturating_sub(10).max(1);
    let retained = units >> shift;
    let remainder = units - (retained << shift);
    let halfway = 1_u128 << (shift - 1);
    let round_up = remainder > halfway || (remainder == halfway && (sticky || retained & 1 != 0));
    let raw = (u128::from(shift - 1) << 10) + retained + u128::from(round_up);
    let rounded = F16::from_bits(u16::try_from(raw).ok()?);
    rounded.is_finite().then_some(rounded)
}

fn decimal_parts(text: &str) -> Option<(bool, impl Iterator<Item = u8> + '_, i64)> {
    fn signed(text: &str) -> (bool, &str) {
        match text.as_bytes().first() {
            Some(b'-') => (true, &text[1..]),
            Some(b'+') => (false, &text[1..]),
            _ => (false, text),
        }
    }
    let (negative, text) = signed(text);
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => {
            let (neg, exponent) = signed(exponent);
            if exponent.is_empty() {
                return None;
            }
            let mut power = 0_i64;
            for digit in exponent.bytes() {
                if !digit.is_ascii_digit() {
                    return None;
                }
                power = power
                    .saturating_mul(10)
                    .saturating_add(i64::from(digit - b'0'));
            }
            (mantissa, if neg { -power } else { power })
        }
        None => (text, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let point = i64::try_from(whole.len()).ok()?.saturating_add(exponent);
    let digits = whole
        .bytes()
        .chain(fraction.bytes())
        .map(|c| c.wrapping_sub(b'0'));
    Some((negative, digits, point))
}

/// Parse a finite decimal with optional sign, decimal point and exponent.
#[must_use]
pub fn parse_f16(text: &str) -> Option<F16> {
    let (negative, digits, point) = decimal_parts(text)?;
    let value = decimal_f16(digits, point)?;
    Some(if negative { -value } else { value })
}

/// Parse a decimal without intermediate rounding to binary32.
#[must_use]
pub fn parse_bf16(text: &str) -> Option<BF16> {
    let (negative, digits, point) = decimal_parts(text)?;
    let value = decimal_bf16(digits, point)?;
    Some(if negative { -value } else { value })
}

/// Parse a decimal without limiting the mantissa or exponent to binary64.
#[must_use]
pub fn parse_f128(text: &str) -> Option<F128> {
    let (negative, digits, point) = decimal_parts(text)?;
    let value = decimal_f128(digits, point)?;
    Some(if negative { -value } else { value })
}

/// Print the shortest decimal that rounds back to the same binary16.
/// Widening to f32 before formatting would print 0.099975586 for 0.1f16.
/// Every midpoint is an integer in units of 2^-25, so its decimal expansion
/// fits exactly in a u128 at scale 25, up to the overflow boundary 65520.
pub fn format_f16(value: F16) -> String {
    // Counts of 2^-24. The code after MAX is the virtual successor 65536.
    fn units(bits: u16) -> u128 {
        let exponent = bits >> 10;
        let fraction = u128::from(bits & 0x03ff);
        if exponent == 0 {
            fraction
        } else {
            (1024 + fraction) << (exponent - 1)
        }
    }

    if !value.is_finite() || value == F16::ZERO {
        return value.to_string();
    }
    let bits = value.to_bits() & 0x7fff;
    let center = units(bits);
    let exact = center * 2 * HALF_FACTOR;
    let open = u128::from(bits & 1);
    let lo = (units(bits - 1) + center) * HALF_FACTOR + open;
    let hi = (units(bits + 1) + center) * HALF_FACTOR - open;

    // A value at a power of two can have unequal margins. Consider
    // both candidate decimals even if the nearest falls outside.
    let mut place = 10_u128.pow(exact.ilog10());
    let rounded = loop {
        let lower = exact / place * place;
        let upper = lower + place;
        let ties_down = (lower / place).is_multiple_of(2);
        let nearer_lower =
            exact - lower < upper - exact || (exact - lower == upper - exact && ties_down);
        if lower >= lo && (upper > hi || nearer_lower) {
            break lower;
        }
        if upper <= hi {
            break upper;
        }
        place /= 10;
    };
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let whole = rounded / 10_u128.pow(HALF_SCALE);
    let fraction = rounded % 10_u128.pow(HALF_SCALE);
    if fraction == 0 {
        format!("{sign}{whole}")
    } else {
        format!(
            "{sign}{whole}.{fraction:0width$}",
            width = HALF_SCALE as usize
        )
        .trim_end_matches('0')
        .to_owned()
    }
}

/// Only the unsigned integer type of the matching format can hold a bit cast.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FloatOperand {
    Number(FloatFormat),
    Bits(FloatFormat),
    Bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FloatSignature {
    pub arity: u8,
    pub input: FloatOperand,
    pub output: FloatOperand,
}

const OPERATION_BITS: u32 = 5;
const OPERATION_MASK: u8 = (1 << OPERATION_BITS) - 1;

const fn checked_operation_tag(tag: u8) -> u8 {
    assert!(
        tag <= OPERATION_MASK,
        "a standard float operation needs a five-bit tag"
    );
    tag
}

macro_rules! operations {
    ($($variant:ident = $tag:literal, $name:literal;)+) => {
        /// Explicit discriminants keep duplicate operation tags out of the ABI.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        #[repr(u8)]
        pub enum StdFloatOperation {
            $( $variant = checked_operation_tag($tag), )+
        }

        impl StdFloatOperation {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            pub fn parse(member: &str) -> Option<Self> {
                match member {
                    $( $name => Some(Self::$variant), )+
                    _ => None,
                }
            }

            pub const fn semantic_tag(self) -> u8 {
                self as u8
            }

            pub const fn from_semantic_tag(tag: u8) -> Option<Self> {
                match tag {
                    $( $tag => Some(Self::$variant), )+
                    _ => None,
                }
            }

            const fn qualified_name(self, format: FloatFormat) -> &'static str {
                match self {
                    $(
                        Self::$variant => match format {
                            FloatFormat::F16 => concat!("std.f16.", $name),
                            FloatFormat::BF16 => concat!("std.bf16.", $name),
                            FloatFormat::F32 => concat!("std.f32.", $name),
                            FloatFormat::F64 => concat!("std.f64.", $name),
                            FloatFormat::F128 => concat!("std.f128.", $name),
                        },
                    )+
                }
            }
        }
    };
}

operations! {
    Abs = 0, "abs";
    Floor = 1, "floor";
    Ceil = 2, "ceil";
    Round = 3, "round";
    Trunc = 4, "trunc";
    Fract = 5, "fract";
    Sqrt = 6, "sqrt";
    Sin = 7, "sin";
    Cos = 8, "cos";
    Tan = 9, "tan";
    Exp = 10, "exp";
    Exp2 = 11, "exp2";
    Ln = 12, "ln";
    Log2 = 13, "log2";
    Log10 = 14, "log10";
    Powf = 15, "powf";
    Atan2 = 16, "atan2";
    MulAdd = 17, "mul_add";
    IsNan = 18, "is_nan";
    IsInfinite = 19, "is_infinite";
    IsFinite = 20, "is_finite";
    IsSignPositive = 21, "is_sign_positive";
    IsSignNegative = 22, "is_sign_negative";
    ToBits = 23, "to_bits";
    FromBits = 24, "from_bits";
    ToF32 = 25, "to_f32";
    ToF64 = 26, "to_f64";
    ToF16 = 27, "to_f16";
    ToBF16 = 28, "to_bf16";
    ToF128 = 29, "to_f128";
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "[u8; 2]", into = "[u8; 2]")]
pub struct StdFloatCallableId {
    format: FloatFormat,
    operation: StdFloatOperation,
}

impl StdFloatCallableId {
    pub const fn new(format: FloatFormat, operation: StdFloatOperation) -> Option<Self> {
        use StdFloatOperation as Op;
        match (format, operation) {
            (FloatFormat::F16, Op::ToF16)
            | (FloatFormat::BF16, Op::ToBF16)
            | (FloatFormat::F128, Op::ToF128)
            | (FloatFormat::F32, Op::ToF32)
            | (FloatFormat::F64, Op::ToF64) => None,
            _ => Some(Self { format, operation }),
        }
    }
    pub const fn format(self) -> FloatFormat {
        self.format
    }
    pub const fn operation(self) -> StdFloatOperation {
        self.operation
    }

    pub fn from_label(label: &str) -> Option<Self> {
        let (format, member) = label.strip_prefix("std.")?.split_once('.')?;
        Self::new(
            FloatFormat::parse(format)?,
            StdFloatOperation::parse(member)?,
        )
    }
    pub const fn as_label(self) -> &'static str {
        self.operation.qualified_name(self.format)
    }

    pub const fn signature(self) -> FloatSignature {
        use StdFloatOperation as Op;
        let number = FloatOperand::Number(self.format);
        let bits = FloatOperand::Bits(self.format);
        let (arity, input, output) = match self.operation {
            Op::Abs
            | Op::Floor
            | Op::Ceil
            | Op::Round
            | Op::Trunc
            | Op::Fract
            | Op::Sqrt
            | Op::Sin
            | Op::Cos
            | Op::Tan
            | Op::Exp
            | Op::Exp2
            | Op::Ln
            | Op::Log2
            | Op::Log10 => (1, number, number),
            Op::Powf | Op::Atan2 => (2, number, number),
            Op::MulAdd => (3, number, number),
            Op::IsNan | Op::IsInfinite | Op::IsFinite | Op::IsSignPositive | Op::IsSignNegative => {
                (1, number, FloatOperand::Bool)
            }
            Op::ToBits => (1, number, bits),
            Op::FromBits => (1, bits, number),
            Op::ToF16 => (1, number, FloatOperand::Number(FloatFormat::F16)),
            Op::ToBF16 => (1, number, FloatOperand::Number(FloatFormat::BF16)),
            Op::ToF128 => (1, number, FloatOperand::Number(FloatFormat::F128)),
            Op::ToF32 => (1, number, FloatOperand::Number(FloatFormat::F32)),
            Op::ToF64 => (1, number, FloatOperand::Number(FloatFormat::F64)),
        };
        FloatSignature {
            arity,
            input,
            output,
        }
    }

    // Five low bits identify an operation. Invalid widths, reserved operations
    // and same-format conversions are rejected before an ID can be obtained.
    pub const fn packed(self) -> u8 {
        (self.format.semantic_tag() << OPERATION_BITS) | self.operation.semantic_tag()
    }
    pub const fn from_packed(tag: u8) -> Option<Self> {
        match (
            FloatFormat::from_semantic_tag(tag >> OPERATION_BITS),
            StdFloatOperation::from_semantic_tag(tag & OPERATION_MASK),
        ) {
            (Some(format), Some(operation)) => Self::new(format, operation),
            _ => None,
        }
    }
}

impl From<StdFloatCallableId> for [u8; 2] {
    fn from(id: StdFloatCallableId) -> Self {
        [id.format.semantic_tag(), id.operation.semantic_tag()]
    }
}
impl TryFrom<[u8; 2]> for StdFloatCallableId {
    type Error = &'static str;
    fn try_from([format, operation]: [u8; 2]) -> Result<Self, Self::Error> {
        let format = FloatFormat::from_semantic_tag(format).ok_or("invalid float format")?;
        let operation =
            StdFloatOperation::from_semantic_tag(operation).ok_or("invalid float operation")?;
        Self::new(format, operation).ok_or("redundant float conversion")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bfloat16_fused_midpoint_retains_the_smallest_addend() {
        let a = BF16::from_f32_const(1.5);
        let b = BF16::from_bits(0x3f81);
        assert_eq!(mul_add_bf16(a, b, BF16::ZERO).to_bits(), 0x3fc2);
        assert_eq!(
            mul_add_bf16(a, b, BF16::from_bits(0x8001)).to_bits(),
            0x3fc1
        );
    }

    #[test]
    fn decimal_half_checks_syntax_and_resolves_exact_ties() {
        for invalid in [
            "",
            ".",
            "+",
            "1e",
            "e5",
            "1.2.3",
            "1e--2",
            "NaN",
            "Inf",
            " 1",
            "10z",
            "65520",
            "3e1000000",
        ] {
            assert!(parse_f16(invalid).is_none(), "{invalid}");
        }
        for (text, bits) in [
            ("0", 0),
            ("+0.10e1", 0x3c00),
            ("-0.0", 0x8000),
            ("-2e-99999999999999999999", 0x8000),
            ("0001.000488281250000000000000000000000000000", 0x3c00),
            ("1.000488281250000000000000000000000000001", 0x3c01),
            (".0000000298023223876953125", 0),
            (".00000002980232238769531251", 1),
            ("65519.99999999999999999999999999", 0x7bff),
        ] {
            assert_eq!(parse_f16(text).map(F16::to_bits), Some(bits), "{text}");
        }
    }

    #[test]
    fn every_finite_binary16_has_a_round_trip_decimal() {
        assert_eq!(format_f16(F16::from_f32_const(0.1)), "0.1");
        assert_eq!(format_f16(F16::from_bits(1)), "0.00000006");
        assert_eq!(format_f16(F16::NEG_ZERO), "-0");
        for bits in 0..=u16::MAX {
            let value = F16::from_bits(bits);
            if value.is_finite() {
                let text = format_f16(value);
                let parsed = parse_f16(&text).unwrap();
                assert_eq!(narrow_f64_to_f16(text.parse().unwrap()).to_bits(), bits);
                assert_eq!(parsed.to_bits(), bits, "{text}");
            }
        }
    }

    #[test]
    fn float_signatures_and_labels_round_trip_all_valid_tags() {
        let mut tags = std::collections::BTreeSet::new();
        for format in FloatFormat::ALL {
            assert_eq!(FloatFormat::parse(format.as_str()), Some(format));
            for &op in StdFloatOperation::ALL {
                let Some(id) = StdFloatCallableId::new(format, op) else {
                    continue;
                };
                assert!(tags.insert(id.packed()));
                assert_eq!(StdFloatCallableId::from_label(id.as_label()), Some(id));
                assert_eq!(StdFloatCallableId::try_from(<[u8; 2]>::from(id)), Ok(id));
                assert_eq!(StdFloatCallableId::from_packed(id.packed()), Some(id));
            }
        }
        for tag in 0..=u8::MAX {
            assert_eq!(
                StdFloatCallableId::from_packed(tag).is_some(),
                tags.contains(&tag)
            );
        }
    }
    #[test]
    fn binary64_narrowing_keeps_both_sides_of_every_positive_half_midpoint() {
        for bits in 0..F16::MAX.to_bits() {
            let low = F16::from_bits(bits).to_f64();
            let high = F16::from_bits(bits + 1).to_f64();
            let mid = low.midpoint(high);
            for (value, expected) in [
                (mid.next_down(), bits),
                (mid, bits + (bits & 1)),
                (mid.next_up(), bits + 1),
            ] {
                assert_eq!(narrow_f64_to_f16(value).to_bits(), expected);
                assert_eq!(narrow_f64_to_f16(-value).to_bits(), expected | 0x8000);
            }
        }
        assert_eq!(narrow_f64_to_f16(-0.0).to_bits(), 0x8000);
        assert_eq!(narrow_f64_to_f16(65520.0_f64.next_down()), F16::MAX);
        assert_eq!(narrow_f64_to_f16(65520.0), F16::INFINITY);
    }
}

#[cfg(test)]
mod precision_tests {
    use super::*;

    #[test]
    fn bfloat16_and_binary16_use_different_interchange_bits() {
        assert_eq!(parse_bf16("1").unwrap().to_bits(), 0x3f80);
        assert_eq!(parse_f16("1").unwrap().to_bits(), 0x3c00);
        assert_eq!(parse_bf16("1.00390625").unwrap().to_bits(), 0x3f80);
        assert_eq!(
            parse_bf16("1.00390625000000000000000001")
                .unwrap()
                .to_bits(),
            0x3f81
        );
        assert_eq!(parse_bf16("1.01171875").unwrap().to_bits(), 0x3f82);
        assert!(parse_bf16("3.4e38").is_none());
        assert_eq!(parse_bf16("9.18e-41").unwrap().to_bits(), 1);
        assert_eq!(parse_bf16("-1e-1000").unwrap().to_bits(), 0x8000);
        for raw in 0..=u16::MAX {
            let value = BF16::from_bits(raw);
            if value.is_finite() {
                let printed = format_bf16(value);
                assert_eq!(
                    parse_bf16(&printed).map(BF16::to_bits),
                    Some(raw),
                    "{printed}"
                );
                assert_eq!(F128::from(value).to_bf16().to_bits(), raw);
            }
        }
    }

    #[test]
    fn binary128_rounds_directly_at_exact_halfway_and_range_boundaries() {
        let midpoint = "1.00000000000000000000000000000000009629649721936179265279889712924636592690508241076940976199693977832794189453125";
        assert_eq!(parse_f128(midpoint), Some(F128::ONE));
        assert_eq!(
            parse_f128(&format!("{midpoint}1")),
            Some(F128::ONE + F128::EPSILON)
        );
        let above = F128::ONE + F128::EPSILON;
        assert!(above > F128::ONE);
        assert_eq!(above.to_f64(), 1.0);
        assert_eq!(above - F128::ONE, F128::EPSILON);
        assert_eq!(F128::EPSILON.to_bits(), 0x3f8f_u128 << 112);
        assert_eq!(parse_f128("1e-4966").unwrap().to_bits(), 0);
        assert_eq!(parse_f128("6e-4966").unwrap().to_bits(), 1);
        assert!(parse_f128("1e4933").is_none());
        assert!(parse_f128("1e999999999999999999999999").is_none());
        assert_eq!(
            parse_f128("-1e-999999999999999999999999"),
            Some(F128::NEG_ZERO)
        );
        assert_eq!(
            parse_f128("-0").unwrap().to_bits(),
            F128::NEG_ZERO.to_bits()
        );
        assert_eq!(F128::ZERO, F128::NEG_ZERO);
        assert_ne!(F128::NAN, F128::NAN);
        assert_eq!(F128::NAN.partial_cmp(&F128::ONE), None);
        let x = parse_f128("1e4000").unwrap();
        assert!(x.to_f64().is_infinite());
        assert_eq!(x / x, F128::ONE);
        assert_eq!(x * F128::ZERO, F128::ZERO);
        assert_eq!(F128::ONE / F128::NEG_ZERO, F128::NEG_INFINITY);
        assert_eq!(
            F128::from(9.25_f64) % F128::from(4.0_f64),
            F128::from(1.25_f64)
        );
        let fused = above.mul_add(F128::ONE - F128::EPSILON, -F128::ONE);
        assert_eq!(fused, -(F128::EPSILON * F128::EPSILON));
    }

    #[test]
    fn binary128_remainder_handles_a_maximum_exponent_gap_and_signed_zeros() {
        use rustc_apfloat::{Float, ieee::Quad};
        let subnormal = F128::from_bits(3);
        assert_eq!((F128::MAX % subnormal).to_bits(), 2);
        assert_eq!((-F128::MAX % -subnormal).to_bits(), (1 << 127) | 2);
        assert_eq!((-F128::MAX % F128::MIN_POSITIVE).to_bits(), 1 << 127);
        assert_eq!((F128::NEG_ZERO % F128::ONE).to_bits(), 1 << 127);
        assert_eq!(subnormal % F128::INFINITY, subnormal);
        assert!((F128::INFINITY % subnormal).is_nan());
        assert!((F128::ONE % F128::ZERO).is_nan());
        assert!((F128::NAN % F128::ONE).is_nan());

        // Exercise a spread of exponent differences against the independent
        // floating subtraction algorithm, including subnormal divisors.
        for step in [0, 1, 2, 15, 16, 31, 32, 100, 500, 10_000, 32_765] {
            for tail in [1, 3, 17, (1 << 112) - 3] {
                let lhs = F128::from_bits(((step + 1) << 112) | 0x1234);
                let rhs = F128::from_bits(tail);
                let expected = (Quad::from_bits(lhs.to_bits()) % Quad::from_bits(tail))
                    .value
                    .to_bits();
                assert_eq!((lhs % rhs).to_bits(), expected);
            }
        }
    }

    #[test]
    fn binary128_prints_short_round_trip_decimals_across_binades() {
        assert_eq!(format_f128(parse_f128("0.1").unwrap()), "0.1");
        assert_eq!(
            format_f128(F128::PI),
            "3.1415926535897932384626433832795028"
        );
        let mut bits = 0xd33d_feef_a51e_ba5e_8b8b_7654_dada_9041u128;
        let samples = std::iter::from_fn(|| {
            bits ^= bits << 37;
            bits ^= bits >> 17;
            bits ^= bits << 63;
            Some(bits)
        })
        .take(384);
        for raw in samples.chain([
            0,
            1,
            2,
            3,
            1 << 127,
            (1 << 127) + 1,
            (1 << 112) - 1,
            F128::MIN_POSITIVE.to_bits(),
            F128::MAX.to_bits(),
            (-F128::MAX).to_bits(),
            F128::ONE.to_bits() - 1,
            F128::ONE.to_bits(),
            F128::ONE.to_bits() + 1,
        ]) {
            let value = F128::from_bits(raw);
            if value.is_finite() {
                let text = format_f128(value);
                assert_eq!(parse_f128(&text).map(F128::to_bits), Some(raw), "{text}");
                assert!(text.len() <= 44, "{text}");
            }
        }
    }
}
