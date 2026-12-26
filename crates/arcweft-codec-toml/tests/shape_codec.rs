use arcweft_data::Codec;
use std::collections::BTreeMap;

use arcweft_codec_toml::TomlCodec;
use arcweft_data::{
    DataErrorKind, DecodeLimits, DecodeOptions, EncodeOptions, FieldShape, Number, TypeShape, Value,
};

#[path = "../../../tests/support/codec_documents.rs"]
mod documents;
use documents::asset_shape;

fn document(encoded: &[u8]) -> toml::Table {
    toml::from_str(std::str::from_utf8(encoded).unwrap()).unwrap()
}

#[test]
fn toml_enum_payloads_follow_graph_bytes_formats_and_field_overrides() {
    let [direct, named] = documents::adjacent_payloads(&TomlCodec);
    assert_eq!(
        document(&direct),
        toml::toml! {kind = "one-value" body = "CAk="}
    );
    assert_eq!(
        document(&named),
        toml::toml! {kind = "named-value" [body] byte-value = "0809"}
    );
}

#[test]
fn toml_enum_external_and_internal_payload_tags_roundtrip() {
    assert_eq!(
        document(&documents::external_payload(&TomlCodec)),
        toml::toml! {variant = "renamed-payload" payload = "0809"}
    );
    assert_eq!(
        document(&documents::internal_payload(&TomlCodec)),
        toml::toml! {kind = "named-value" byte-value = "0809"}
    );
}

#[test]
fn toml_codec_roundtrips_repr_enum_as_number() {
    let (mode, case) = documents::repr_case();
    let shape = TypeShape::record("Envelope", [FieldShape::new("mode", "mode", mode)]);
    let value = Value::Record(BTreeMap::from([("mode".to_owned(), case)]));
    let encoded = documents::roundtrip(&TomlCodec, &shape, &value);
    assert_eq!(document(&encoded), toml::toml! {mode = 2});
}

#[test]
fn toml_codec_uses_shape_bytes_policy_for_records() {
    let encoded = documents::asset(&TomlCodec, &[1, 2, 255], Some("npc"));
    assert_eq!(
        document(&encoded),
        toml::toml! {
            hash = "0102ff"
            name = "hero"
            [tag]
            "$arcweft" = "option"
            present = true
            value = "npc"
        }
    );
}

#[test]
fn toml_codec_tags_record_option_none_and_decodes_it_without_unit_aliasing() {
    let encoded = documents::asset(&TomlCodec, &[0, 255], None);
    assert_eq!(
        document(&encoded),
        toml::toml! {
            hash = "00ff"
            name = "hero"
            [tag]
            "$arcweft" = "option"
            present = false
        }
    );
}

#[test]
fn toml_codec_preserves_ordered_string_map_entries() {
    let entries = document(&documents::ordered_string_map(&TomlCodec));
    let pairs: Vec<_> = entries
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str().unwrap()))
        .collect();
    assert_eq!(pairs, [("b", "bee"), ("a", "aye")]);
}

#[test]
fn toml_codec_preserves_nested_option_tuple_map_and_marker_values() {
    documents::nested_values(&TomlCodec);
}

#[test]
fn toml_codec_roundtrips_top_level_option_none() {
    let shape = TypeShape::option(TypeShape::String);
    let value = Value::Option(None);
    let encoded = TomlCodec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .expect("encode top-level none as a tagged table");
    assert_eq!(
        TomlCodec
            .decode_inline(&encoded, &shape, &DecodeOptions::default())
            .expect("decode top-level none"),
        value
    );
}

#[test]
fn toml_codec_rejects_unknown_record_fields_through_shape() {
    let error = TomlCodec
        .decode_inline(
            b"hash = \"00\"\nname = \"hero\"\nextra = true\n",
            &asset_shape(),
            &DecodeOptions::default(),
        )
        .expect_err("unknown field");
    assert_eq!(error.kind(), &DataErrorKind::UnknownField);
}

#[test]
fn toml_codec_checks_input_limit_before_parse() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_input_len: 2,
            ..DecodeLimits::default()
        },
    };
    let error = TomlCodec
        .decode_inline(b"name = \"hero\"\n", &asset_shape(), &options)
        .expect_err("input cap");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn toml_codec_enforces_numeric_edge_policy() {
    let error = TomlCodec
        .encode_inline(
            &Value::Number(Number::F64(f64::INFINITY)),
            &TypeShape::Float(arcweft_data::FloatFormat::F64),
            &EncodeOptions::default(),
        )
        .expect_err("infinity rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);

    let shape = TypeShape::record(
        "Numeric",
        [FieldShape::new("count", "count", TypeShape::U8)],
    );
    let error = TomlCodec
        .decode_inline(b"count = 1.5\n", &shape, &DecodeOptions::default())
        .expect_err("float to integer rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidType);

    let error = TomlCodec
        .decode_inline(b"count = -1\n", &shape, &DecodeOptions::default())
        .expect_err("negative unsigned rejected");
    assert_eq!(error.kind(), &DataErrorKind::NumberOutOfRange);
}

#[test]
fn toml_decode_consumes_string_budget_before_value_projection() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 3,
            ..DecodeLimits::default()
        },
    };

    let error = TomlCodec
        .decode_inline(
            b"hash = \"00\"\nname = \"hero\"\n",
            &asset_shape(),
            &options,
        )
        .expect_err("string budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn toml_decode_preflights_string_budget_before_detable_parse() {
    let mut input = b"hash = \"00\"\nname = \"".to_vec();
    input.extend(std::iter::repeat_n(b'a', 16 * 1024));
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 8,
            ..DecodeLimits::default()
        },
    };

    let error = TomlCodec
        .decode_inline(&input, &asset_shape(), &options)
        .expect_err("source string budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn toml_decode_preflights_bare_key_budget_before_detable_parse() {
    let mut input = Vec::new();
    input.extend(std::iter::repeat_n(b'a', 16 * 1024));
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 8,
            ..DecodeLimits::default()
        },
    };

    let error = TomlCodec
        .decode_inline(&input, &asset_shape(), &options)
        .expect_err("source bare key budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn toml_decode_consumes_array_budget_before_value_projection() {
    let shape = TypeShape::record(
        "Tags",
        [FieldShape::new(
            "tags",
            "tags",
            TypeShape::seq(TypeShape::String),
        )],
    );
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_sequence_len: 2,
            ..DecodeLimits::default()
        },
    };

    let error = TomlCodec
        .decode_inline(b"tags = [\"a\", \"b\", \"c\"]\n", &shape, &options)
        .expect_err("array budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn toml_decode_preflights_array_budget_before_detable_parse() {
    let shape = TypeShape::record(
        "Tags",
        [FieldShape::new(
            "tags",
            "tags",
            TypeShape::seq(TypeShape::String),
        )],
    );
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_sequence_len: 2,
            ..DecodeLimits::default()
        },
    };

    let error = TomlCodec
        .decode_inline(b"tags = [\"a\", \"b\", \"c\"\n", &shape, &options)
        .expect_err("source array budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn toml_decode_consumes_node_budget_before_value_projection() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_nodes: 2,
            ..DecodeLimits::default()
        },
    };

    let error = TomlCodec
        .decode_inline(
            b"hash = \"00\"\nname = \"hero\"\n",
            &asset_shape(),
            &options,
        )
        .expect_err("node budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[path = "../../../tests/support/encoding_limits.rs"]
mod encoding_limits;

#[test]
fn encoded_output_limits_reject_truncation_and_accept_the_exact_boundary() {
    encoding_limits::assert_bounded(&TomlCodec, &encoding_limits::record());
}
