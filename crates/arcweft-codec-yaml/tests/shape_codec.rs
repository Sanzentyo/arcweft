use arcweft_data::Codec;
use std::collections::BTreeMap;

use arcweft_codec_yaml::YamlCodec;
use arcweft_data::{
    BytesFormat, DataErrorKind, DecodeLimits, DecodeOptions, EncodeOptions, FieldShape, Number,
    TypeShape, Value,
};

#[path = "../../../tests/support/codec_documents.rs"]
mod documents;
use documents::asset_shape;
use yaml_rust2::{Yaml, YamlLoader};

fn document(encoded: &[u8]) -> Yaml {
    let docs = YamlLoader::load_from_str(std::str::from_utf8(encoded).unwrap()).unwrap();
    let [only] = <[_; 1]>::try_from(docs).expect("one YAML document");
    only
}

#[test]
fn yaml_enum_payloads_follow_graph_bytes_formats_and_field_overrides() {
    let [direct, named] = documents::adjacent_payloads(&YamlCodec);
    assert_eq!(document(&direct), document(b"kind: one-value\nbody: CAk="));
    assert_eq!(
        document(&named),
        document(b"kind: named-value\nbody:\n  byte-value: '0809'")
    );
}

#[test]
fn yaml_enum_external_and_internal_payload_tags_roundtrip() {
    assert_eq!(
        document(&documents::external_payload(&YamlCodec)),
        document(b"variant: renamed-payload\npayload: '0809'")
    );
    assert_eq!(
        document(&documents::internal_payload(&YamlCodec)),
        document(b"kind: named-value\nbyte-value: '0809'")
    );
}

#[test]
fn yaml_codec_roundtrips_repr_enum_as_number() {
    let (shape, value) = documents::repr_case();
    let encoded = documents::roundtrip(&YamlCodec, &shape, &value);
    assert_eq!(document(&encoded), Yaml::Integer(2));
}

#[test]
fn yaml_codec_uses_shape_bytes_policy_for_records() {
    let encoded = documents::asset(&YamlCodec, &[1, 2, 255], Some("npc"));
    assert_eq!(
        document(&encoded),
        document(b"hash: '0102ff'\nname: hero\ntag: {$arcweft: option, present: true, value: npc}")
    );
}

#[test]
fn yaml_codec_tags_record_option_none_without_a_payload() {
    let encoded = documents::asset(&YamlCodec, &[0, 255], None);
    assert_eq!(
        document(&encoded),
        document(b"hash: '00ff'\nname: hero\ntag: {$arcweft: option, present: false}")
    );
}

#[test]
fn yaml_codec_preserves_ordered_string_map_entries() {
    let entries = document(&documents::ordered_string_map(&YamlCodec));
    let pairs: Vec<_> = entries
        .as_hash()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.as_str().unwrap(), value.as_str().unwrap()))
        .collect();
    assert_eq!(pairs, [("b", "bee"), ("a", "aye")]);
}

#[test]
fn yaml_codec_preserves_nested_option_tuple_map_and_marker_values() {
    documents::nested_values(&YamlCodec);
}

#[test]
fn yaml_codec_rejects_unknown_record_fields_through_shape() {
    let error = YamlCodec
        .decode_inline(
            b"hash: '00'\nname: hero\nextra: true\n",
            &asset_shape(),
            &DecodeOptions::default(),
        )
        .expect_err("unknown field");
    assert_eq!(error.kind(), &DataErrorKind::UnknownField);
}

#[test]
fn yaml_codec_checks_input_limit_before_parse() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_input_len: 2,
            ..DecodeLimits::default()
        },
    };
    let error = YamlCodec
        .decode_inline(b"name: hero\n", &asset_shape(), &options)
        .expect_err("input cap");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn yaml_codec_rejects_multiple_documents() {
    let error = YamlCodec
        .decode_inline(
            b"hash: '00'\nname: hero\n---\nhash: '01'\nname: villain\n",
            &asset_shape(),
            &DecodeOptions::default(),
        )
        .expect_err("second document");
    assert_eq!(error.kind(), &DataErrorKind::TrailingData);
}

#[test]
fn yaml_codec_enforces_numeric_edge_policy() {
    let error = YamlCodec
        .encode_inline(
            &Value::Number(Number::F32(f32::NAN)),
            &TypeShape::Float(arcweft_data::FloatFormat::F32),
            &EncodeOptions::default(),
        )
        .expect_err("nan rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);

    let shape = TypeShape::record(
        "Numeric",
        [FieldShape::new("count", "count", TypeShape::U8)],
    );
    let error = YamlCodec
        .decode_inline(b"count: 1.5\n", &shape, &DecodeOptions::default())
        .expect_err("float to integer rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidType);

    let error = YamlCodec
        .decode_inline(b"count: -1\n", &shape, &DecodeOptions::default())
        .expect_err("negative unsigned rejected");
    assert_eq!(error.kind(), &DataErrorKind::NumberOutOfRange);
}

#[test]
fn yaml_decode_consumes_string_budget_before_loader_tree() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 3,
            ..DecodeLimits::default()
        },
    };

    let error = YamlCodec
        .decode_inline(b"hash: '00'\nname: hero\n", &asset_shape(), &options)
        .expect_err("string budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn yaml_decode_preflights_quoted_scalar_budget_before_event_allocation() {
    let mut input = b"'".to_vec();
    input.extend(std::iter::repeat_n(b'a', 16 * 1024));
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 8,
            ..DecodeLimits::default()
        },
    };

    let error = YamlCodec
        .decode_inline(&input, &TypeShape::String, &options)
        .expect_err("source quoted scalar budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn yaml_decode_preflights_plain_scalar_budget_before_event_allocation() {
    let mut input = Vec::new();
    input.extend(std::iter::repeat_n(b'a', 16 * 1024));
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 8,
            ..DecodeLimits::default()
        },
    };

    let error = YamlCodec
        .decode_inline(&input, &TypeShape::String, &options)
        .expect_err("source plain scalar budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn yaml_decode_preflights_block_scalar_budget_before_event_allocation() {
    let mut input = b"|\n  ".to_vec();
    input.extend(std::iter::repeat_n(b'a', 16 * 1024));
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 8,
            ..DecodeLimits::default()
        },
    };

    let error = YamlCodec
        .decode_inline(&input, &TypeShape::String, &options)
        .expect_err("source block scalar budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn yaml_decode_consumes_sequence_budget_before_loader_tree() {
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

    let error = YamlCodec
        .decode_inline(b"tags: [a, b, c]\n", &shape, &options)
        .expect_err("sequence budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn yaml_decode_consumes_node_budget_before_loader_tree() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_nodes: 2,
            ..DecodeLimits::default()
        },
    };

    let error = YamlCodec
        .decode_inline(b"hash: '00'\nname: hero\n", &asset_shape(), &options)
        .expect_err("node budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[path = "../../../tests/support/encoding_limits.rs"]
mod encoding_limits;

#[test]
fn encoded_output_limits_reject_truncation_and_accept_the_exact_boundary() {
    encoding_limits::assert_bounded(&YamlCodec, &encoding_limits::record());
}

#[test]
fn dynamic_yaml_preserves_record_fields_without_a_declared_option_shape() {
    for tag in ["option", "tuple"] {
        let record = Value::Record(BTreeMap::from([
            ("$arcweft".to_owned(), Value::String(tag.to_owned())),
            ("present".to_owned(), Value::Bool(false)),
        ]));
        let yaml = arcweft_codec_yaml::to_yaml(&record, BytesFormat::Array).unwrap();
        assert_eq!(arcweft_codec_yaml::from_yaml(&yaml).unwrap(), record);
    }
}

#[test]
fn invalid_dynamic_yaml_scalars_retain_their_path() {
    for scalar in [
        Yaml::BadValue,
        Yaml::Real("1e999".to_owned()),
        Yaml::Real("NaN".to_owned()),
    ] {
        let yaml = Yaml::Array(vec![Yaml::Null, scalar]);
        let error = arcweft_codec_yaml::from_yaml(&yaml).unwrap_err();
        assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);
        assert_eq!(error.path(), &arcweft_data::DataPath::root().index(1));
    }
}
