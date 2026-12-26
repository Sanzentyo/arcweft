# Literals and Primitive Types

Arcweft uses Rust-like primitive spellings and raw-preserving literal syntax so
the parser, HIR, VM, save data, and JIT lowering all see explicit widths and
deterministic unit values.

## Primitive Types

Concrete numeric primitives always spell out their width.

```text
Unit:
  Unit

Boolean:
  bool

Signed integers:
  i8 i16 i32 i64 i128

Unsigned integers:
  u8 u16 u32 u64 u128

Target-sized integers:
  isize usize

Floats:
  f16 bf16 f32 f64 f128

Engine primitives:
  String
  char
  TextCluster
  Duration
  Color
  Ratio
  Length
  Angle
```

`int`, `uint`, `float`, and `Number` are not concrete standard primitive type
names. Use an explicit type such as `i32`, `u64`, or `f32`.

`usize` and `isize` are allowed for indexing and target-sized APIs, but stable
serialized state, public manifests, save schemas, and network protocols should
use fixed-width integer types instead.

## Numeric Literals

Integer literals preserve their raw spelling, radix, and optional suffix.

```arcw fragment flow
let x1 = 0
let x2 = 1_000
let x3 = 0xffu8
let x4 = 0xff_u8
let x5 = 0b1010_0101u8
let x6 = 0o755u32
let x7 = 42usize
let x8 = 10i32
```

A valid radix digit after a prefix takes priority over a suffix.
For example, `0xbf16` and `0xf128` are hexadecimal integers. Their decimal
values are 48918 and 61736.

In `0bf16`, the letter `f` cannot start a binary number. The complete suffix
`bf16` applies to the decimal zero. The same rule recognizes the units in
`0bpm` and `0bars`. An incomplete prefix such as `0b` and a malformed binary
integer such as `0b2` remain invalid.

Float literals preserve their raw spelling and optional suffix.
A float suffix also selects the format on a decimal integer spelling. For example,
`1f16` and `1.0f16` denote the same binary16 value.

```arcw fragment flow
let x1 = 1.0
let x2 = 0.5
let x3 = 1e-3
let x4 = 2.0f32
let x5 = 0.5f64
let x6 = 6.283_185f64
let x7 = 1f16
let x8 = 1bf16
let x9 = 1.0e4000f128
let positive_zero = std.bf16.to_bits(0bf16) == 0u16
let negative_zero = std.bf16.to_bits(-0bf16) == 0x8000u16
```

`-1i32` is unary `-` applied to the positive literal `1i32`; negative numbers
are not separate literal tokens.

Arcweft supports IEEE 754 binary16, binary32, binary64 and binary128,
plus bfloat16. The two 16-bit types have different layouts. `bf16` has the
exponent range of `f32` for normal numbers, while `f16` retains three
more significant bits. A suffix selects exactly one type.

| Type | Stored bits | Exponent bits | Significant bits for normal numbers | Bit conversion |
|---|---:|---:|---:|---|
| `f16` | 16 | 5 | 11 | `std.f16.to_bits` and `std.f16.from_bits` use `u16` |
| `bf16` | 16 | 8 | 8 | `std.bf16.to_bits` and `std.bf16.from_bits` use `u16` |
| `f32` | 32 | 8 | 24 | `std.f32.to_bits` and `std.f32.from_bits` use `u32` |
| `f64` | 64 | 11 | 53 | `std.f64.to_bits` and `std.f64.from_bits` use `u64` |
| `f128` | 128 | 15 | 113 | `std.f128.to_bits` and `std.f128.from_bits` use `u128` |

A decimal literal rounds directly to its selected format, to nearest with
ties to even. For `f16`, the largest finite value is 65504. Values at or
above the overflow midpoint 65520 produce `sema.float.out_of_range`. The
smallest positive subnormal is 2⁻²⁴. Values at or below the midpoint 2⁻²⁵
round to zero. A unary minus preserves the sign of that zero.

```arcw fragment flow
let sample: f16 = 0.1
let bits = std.f16.to_bits(sample)
let restored: f16 = std.f16.from_bits(bits)
let precise: f32 = std.f16.to_f32(restored)
let rounded = std.f64.to_f16(1.0004882812500002f64)
```

The spacing just above 1 is 2⁻⁷ for `bf16` and 2⁻¹¹² for `f128`.
The following example selects adjacent binary128 numbers even though
both round to 1 when explicitly converted to `f64`.

```arcw fragment flow
let weight: bf16 = 1.5bf16
let wide = std.bf16.to_f128(weight)
let next: f128 = 1.0000000000000000000000000000000002
let delta: f128 = next - 1f128
let adjacent = delta == std.f128.epsilon && std.f128.to_f64(next) == 1f64
let sign: u128 = std.f128.to_bits(-0.0f128)
```

```arcw error module sema.float.out_of_range
fn bfloat_overflow() -> bf16 { 4.0e38bf16 }
```

```arcw error module sema.float.out_of_range
fn quad_overflow() -> f128 { 2.0e4932f128 }
```

```arcw error module sema.float.out_of_range
fn overflow() -> f16 { 65520.0f16 }
```

Ordinary equality treats positive and negative zero as equal. A NaN
compares unequal to itself. Bit casts and saved executable values retain
the sign bit and NaN payload. Ordinary decimal literals must be finite.
The standard modules supply infinity and NaN.
For file and wire representations see [floating-point data](../schemas/floating-point-data.md).

```arcw fragment flow
let half_nan = std.f16.nan
let half_negative = std.f16.neg_infinity
let x1 = std.f32.nan
let x2 = std.f32.infinity
let x3 = std.f32.neg_infinity
let x4 = std.f64.nan
let x5 = std.f64.infinity
let x6 = std.f64.neg_infinity
```

The same operations work in each declared format.

```arcw fragment flow
let x: f32 = std.f32.sqrt(4.0f32)
let exact: u32 = std.f32.to_bits(-0.0f32)
let restored: f32 = std.f32.from_bits(exact)
let finite: bool = std.f64.is_finite(1.0f64)
let widened: f64 = std.f32.to_f64(x)
let narrowed: f32 = std.f64.to_f32(widened)
```

`a * b + c` rounds after each operation. The explicit `mul_add` rounds the
fused result once. Reference elementary functions use binary64 working
precision for `f16` and `bf16`. The `f128` implementation uses software
arithmetic and higher precision for elementary functions. Transcendental
functions do not guarantee a correctly rounded last bit.

Arithmetic and comparisons require matching types, including the distinction
between `f16` and `bf16`. Use the source module's `to_f16`, `to_bf16`,
`to_f32`, `to_f64` or `to_f128` to convert directly to a different format.
A finite value too large for a narrower format may convert to infinity.

An unsuffixed integer literal can use an expected integer type, and an
unsuffixed floating-point literal can use an expected floating-point type.
For a whole number in `f16`, write `1f16` or supply an expected `f16` type
for `1.0`. Without an expected type, integer literals default to `i32` and
floating-point literals default to `f64`.

```arcw fragment flow
let a: i32 = 10       // OK
let b: f32 = 2.0      // OK
let c = 10            // OK: defaults to i32
let d = 2.0           // OK: defaults to f64
let e = 10i32         // OK
let f = 2.0f32        // OK
```

Arithmetic passes a numeric result expectation to its operands. A comparison
returns `bool`, so it takes its operand type from the two inputs. When one
side contains only unsuffixed numbers, negation and arithmetic, a typed
operand on the other side supplies the numeric context. Type checking
preserves the left-to-right execution order. A suffix fixes a literal's
type, even when a different type is expected.

```arcw fragment flow
let fraction: f16 = 1.5 - 1.25
let weight = 1bf16
let equal = (1.0 + 0.00390625) == weight
let total: u64 = 1 + 2
```

Here the addition in the comparison rounds to `1bf16`. The expression
evaluates to `true`.

```arcw error module sema.type.mismatch
fn compare_formats() -> bool { 1f16 == 2bf16 }
```

```arcw error module sema.type.mismatch
fn mixed_sum() -> bf16 { 1bf16 + 2f16 }
```

Function signatures also provide expected types.

```arcw error call-arg sema.call.no_viable_signature
add_affection(3)
add_affection(3u32)
```

Arcweft does not perform implicit widening, narrowing, or integer-to-float
conversion.

## char and TextCluster

`char` is the low-level Unicode scalar value type. It is intentionally close to
Rust's `char` and is useful for parser, tokenizer, normalization, and low-level
text processing.

`char` is not a visual character.

`TextCluster` is the Arcweft text unit used for display, reveal, ruby, and text
effects. It can be based on Unicode grapheme clusters, but it is not specified
as exactly UAX #29 grapheme clustering. The engine may group or split text
units for variation selectors, combining marks, emoji sequences, vertical text,
ruby bases, localization, and presentation effects.

```text
char:
  Unicode scalar value

TextCluster:
  display/reveal/ruby/effect text unit
```

Single-character literals use a Rust-like string body with a `c` suffix. The
body must decode to exactly one Unicode scalar value.

```arcw fragment flow
let a: char = "a"c
let newline: char = "\n"c
let light: char = "💡"c
let hiragana: char = "\u{3042}"c
```

Rejected forms:

```arcw error flow hir.project.analysis
let empty: char = ""c
let two_scalars: char = "ab"c
let combining_sequence: char = "e\u{301}"c
let flag_sequence: char = "🇯🇵"c
```

Use `String` or `TextCluster` APIs for display text units. A one-scalar `char`
literal does not imply that the value occupies one player-visible glyph cell.

## Unit-Number Literals

Unit-number literals are syntax-level values that type checking resolves into
semantic primitives.

An unspecialized percentage has type `Ratio`; an expected `Length` makes it a
relative length. A quantity keeps its semantic type and unit across locals,
ordinary calls, return values, and saved execution. A parameter accepting a
choice of representations does not replace the quantity's actual type with
that whole choice. Resolving a length to pixels requires the consuming layout
context; passing it through a call does not remove its unit.

```text
Duration:
  ns us ms s min h

Ratio / percentage:
  %

Length:
  px pt em rem vw vh

Angle:
  deg rad turn

Audio / music:
  db lufs bpm bars
```

Examples:

```arcw fragment flow
let fade: Duration = 300ms
let frame: Duration = 16_666us
let hold: Duration = 1.5s
let font_size: Length = 100pt
let padding: Length = 24px
let width: Length = 50%
let opacity: Ratio = 85%
let quarter: Angle = 0.25turn
let right_angle: Angle = 90deg
let theta: Angle = 1.57079632679rad
let bgm_gain = -6db
let target_loudness = -18lufs
let tempo = 92bpm
```

`%` is a unit suffix only when it is adjacent to the number. With whitespace it
is the remainder operator.

```arcw fragment integer-ops
let half = 50%       // unit-number literal
let rest = a % b    // remainder
```

Integer remainder retains the operand width and uses truncating division. A
negative dividend can yield a negative remainder. `MIN % -1` yields zero,
and a zero integer divisor produces the same typed failure as division by
zero. Remainder on all five floating-point types preserves the operand format.

Formatters should normalize uppercase audio units such as `LUFS` to lowercase
`lufs`.

`Angle` uses signed milli-degrees as its normalized value. Degree and turn
literals must be exactly representable at that precision; turns are scaled
before checking precision. Radians are normalized to the nearest milli-degree,
with ties rounded to even. Nonfinite values and values outside the checked
angle range are rejected.

## Color

Color is not a bare `#fff` token. It is a normal string literal interpreted as
`Color` only when the expected type is `Color`.

```arcw fragment flow
let s: String = "#fff"
let c: Color = "#fff"

```

The following View design supplies the expected property types through its schema.

```arcw design
Text("Settings")
    .color("#fff")
    .background("#101018cc")
```

Accepted color strings in `Color` context:

```text
"#rgb"
"#rgba"
"#rrggbb"
"#rrggbbaa"
```

Short channels expand by repeating the hexadecimal digit, and omitted alpha is
255. MVP `Color` is one sRGB RGBA8 value. A checked RGBA8 color such as
`rgb("#f08c")` is materialized as that typed runtime value when it enters a
runtime expression, so ordinary functions can accept and return `Color`:

```arcw module
fn echo_color(color: Color) -> Color { color }
```

`rgb` validates and reduces its literal at compile time; runtime code receives
the four canonical channel bytes, not a string to parse again. Future
color-space-specific values should use constructors rather than prefix
literals.

```arcw design
let c1: Color = "#7aa2ff"
let c2 = try Color.srgb("#7aa2ff")
let c3 = Color.linear_srgb(r = 0.2f32, g = 0.4f32, b = 0.8f32, a = 1.0f32)
```

## String Literals

Normal strings use Rust-like escapes.

```arcw fragment flow
let x1 = "hello"
let x2 = "line\nbreak"
let x3 = "quote: \""
```

Raw strings use Rust-like raw string syntax.

```arcw fragment flow
let x1 = r"raw string"
let x2 = r#"raw string with " quotes"#
let x3 = r##"raw string with "# inside"##
```

MVP does not include JavaScript-style template literals. Use formatting
functions for interpolation:

```arcw design
format("score={score}", score = score)
```

## Syntax AST Policy

The syntax AST preserves literal raw text instead of eagerly converting
numeric literals to host Rust integers. This is required for `i128`/`u128`,
overflow diagnostics, suffix-aware type checking, unit normalization, and exact
formatting.

The canonical integer syntax node owns its raw spelling, radix, and typed
`IntSuffix`. Its non-negative magnitude is parsed on demand as `u128`; a value
larger than `u128` remains a valid syntax node so semantic analysis can emit a
structured overflow diagnostic. Compact integer bracket sequences retain these
same nodes instead of narrowing their elements to a host integer width.

Canonical syntax shapes:

```rust
pub enum Literal {
    String(StringLiteral),
    Char(CharLiteral),
    Int(IntLiteral),
    Float(FloatLiteral),
    Bool(bool),
    Unit,
    UnitNumber(UnitNumberLiteral),
}

pub struct IntLiteral {
    raw: String,
    radix: IntRadix,
    suffix: Option<IntSuffix>,
}

pub struct FloatLiteral {
    pub raw: String,
    pub suffix: Option<FloatSuffix>,
}

pub struct UnitNumberLiteral {
    pub raw_number: String,
    pub suffix: UnitSuffix,
}

pub struct CharLiteral {
    pub raw: String,
    pub value: char,
}
```

Non-canonical primitive spellings are syntax errors in every type-owning source
position, including binding ascriptions, declaration fields, callable
signatures, and trait/impl members. Parser recovery may omit the invalid typed
node, but it must retain a structured diagnostic; it must not silently turn an
ascribed binding into an inferred one.

`Literal::Color` should not exist in the syntax AST. Color is a typed
interpretation of string literals.

Semantic analysis records the resolved numeric primitive for every integer or
float literal and compact integer sequence after applying suffix, expected-type,
or fallback rules. Checked runtime-plan lowering consumes that evidence; it must
not independently reapply `i32` / `f64` fallback when an expected type exists.
For example, an unsuffixed literal expected as `u128` lowers directly to a
`u128` runtime value. Unary negation admits the one extra positive magnitude
needed to represent each signed minimum, including `-128i8` and the `i128`
minimum, but the same positive literal is out of range outside that negation.
Contract SMT lowering uses arbitrary-precision decimal integer terms, so an
exact `u128` literal is not narrowed through a host `i64` on its way to QF_LIA.

## Integer range and arithmetic

Literal admission happens before evaluation. The sign of an immediate
negation and the unsigned magnitude jointly determine one checked value.
Neither the interpreter nor the proof encoder needs to manufacture positive
`128i8` to read `-128i8`. An out-of-range positive or negative literal
is rejected even in an uncalled function.

| Operation | Runtime | Constant evaluation | Proof obligation |
|---|---|---|---|
| `+`, `-`, `*`, signed negation | Wrap at the declared width | Same width and result | Integer arithmetic must stay within the typed range on reachable paths |
| Integer `/`, `%` | Truncate the quotient toward zero. Zero divisor fails. `MIN / -1` wraps to `MIN` and `MIN % -1` yields zero | Same arithmetic. A taken failure prevents publication | Require defined operands and representable results for supported operations |
| `&&`, `\|\|`, `=>` | Evaluate the right operand only when needed | Same branch selection | Check the right operand under its path condition |

For example, `127i8 + 1i8` evaluates to `-128i8`. A proof of
`x + 1i8 > x` needs a bound such as `x < 127i8`.
A solver backend reports an unsupported operation when it cannot encode the
required arithmetic. It cannot discharge a mandatory claim by skipping it.
