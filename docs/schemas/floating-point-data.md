# Floating-point data

The declared [format](../01-language/literals-and-primitives.md) is part of
the type. `f16` and `bf16` each occupy two bytes and have different
interpretations. A reflected value must match its declared type before
encoding. Data exchange admits finite numbers, including signed zeros.
Executables and saves preserve all bit patterns, including NaN payloads.

## Data codecs

| Format | `f16` and `bf16` | `f128` |
|---|---|---|
| JSON and TOML | A number widened exactly to binary64 | A decimal string |
| YAML | A decimal real | A decimal string |
| CSV | Decimal text in a typed column | Decimal text in a typed column |
| MessagePack | A binary32 number | A 16-byte fixed extension of type 1 |
| CBOR | A floating-point number | Arcweft tag 60000 on a definite 16-byte string |
| Avro with an explicit schema | A `float` field | A `fixed` field of size 16 |
| Arrow IPC and Parquet | Native `Float16` for `f16`, `FixedSizeBinary(2)` for `bf16` | `FixedSizeBinary(16)` |
| Arcweft binary | Distinct numeric tags 16 and 17 | Numeric tag 18 |
| Bincode 2 (optional `bincode-interop`) | Fixed `[u8; 2]` in the declared format | Fixed `[u8; 16]` |

Binary payloads for the fixed-width extensions use little-endian bytes.
The field metadata key `arcweft.float` identifies the fixed-size Arrow
extensions as `bf16` or `f128`. Readers verify both the metadata and
the physical width. The schema-free runtime Avro envelope contains typed
JSON, so its `f128` values use decimal strings.

A wider binary field can carry a narrower value when conversion back to
the transport format recovers the original bits. For example, a binary32
Avro field containing 0.1 rounded to binary32 is inexact as `bf16` and
fails decoding. A text decoder rounds a decimal to its declared format.
For `f128`, JSON and TOML require a string for fractional or exponential
input to avoid loss during binary64 parsing. Ordinary integer tokens within
the codec's integer range can be converted directly.

```json
{"weight":1.5,"next":"1.0000000000000000000000000000000002"}
```

With `weight: bf16` and `next: f128` the two stored bit patterns are
`0x3fc0` and `0x3fff0000000000000000000000000001`.
A string field in the same document remains a string. The type of each
field comes from the declared shape.
