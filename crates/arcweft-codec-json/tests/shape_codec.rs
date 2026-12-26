use arcweft_data::Codec;
use std::collections::BTreeMap;

use arcweft_codec_json::JsonCodec;
use arcweft_data::{
    Bytes, BytesFormat, DataErrorKind, DecodeLimits, DecodeOptions, EncodeOptions, EnumTagStyle,
    FieldShape, MapKind, Number, ShapeGraphBuilder, ShapeRef, TypeShape, Value, VariantShape,
};

#[path = "../../../tests/support/codec_documents.rs"]
mod documents;
use documents::asset_shape;
use serde_json::json;

#[test]
fn json_preflight_and_decode_share_resource_and_duplicate_admission() {
    let shape = TypeShape::Seq(Box::new(TypeShape::String));
    for input in [
        br#"["captured"]"#.as_slice(),
        br#"["\u0063aptured"]"#.as_slice(),
    ] {
        let limits = DecodeLimits {
            max_nodes: 2,
            max_depth: 1,
            max_sequence_len: 1,
            max_collection_items: 1,
            max_string_len: 8,
            ..DecodeLimits::default()
        };
        JsonCodec::validate_document(input, &limits).unwrap();
        JsonCodec
            .decode_inline(input, &shape, &DecodeOptions { limits })
            .unwrap();
        let short = DecodeLimits {
            max_string_len: 7,
            ..limits
        };
        assert_eq!(
            JsonCodec::validate_document(input, &short)
                .unwrap_err()
                .kind(),
            &DataErrorKind::LimitExceeded
        );
        assert_eq!(
            JsonCodec
                .decode_inline(input, &shape, &DecodeOptions { limits: short })
                .unwrap_err()
                .kind(),
            &DataErrorKind::LimitExceeded
        );
    }
    let duplicate = br#"{"a":1,"\u0061":2}"#;
    let map = TypeShape::Map {
        key: Box::new(TypeShape::String),
        value: Box::new(TypeShape::U64),
        kind: MapKind::BTree,
    };
    assert_eq!(
        JsonCodec::validate_document(duplicate, &DecodeLimits::default())
            .unwrap_err()
            .kind(),
        &DataErrorKind::DuplicateField
    );
    assert_eq!(
        JsonCodec
            .decode_inline(duplicate, &map, &DecodeOptions::default())
            .unwrap_err()
            .kind(),
        &DataErrorKind::DuplicateField
    );
    for invalid in [
        b"[".as_slice(),
        b"[1,]".as_slice(),
        b"true false".as_slice(),
    ] {
        assert!(
            JsonCodec::validate_document(
                invalid,
                &DecodeLimits {
                    allow_trailing_data: true,
                    ..DecodeLimits::default()
                }
            )
            .is_err()
        );
    }
}

fn document(encoded: &[u8]) -> serde_json::Value {
    serde_json::from_slice(encoded).unwrap()
}

#[test]
fn json_enum_payloads_follow_graph_bytes_formats_and_field_overrides() {
    let [direct, named] = documents::adjacent_payloads(&JsonCodec);
    assert_eq!(document(&direct), json!({"kind":"one-value","body":"CAk="}));
    assert_eq!(
        document(&named),
        json!({"kind":"named-value","body":{"byte-value":"0809"}})
    );
}

#[test]
fn json_enum_external_and_internal_payload_tags_roundtrip() {
    assert_eq!(
        document(&documents::external_payload(&JsonCodec)),
        json!({"variant":"renamed-payload","payload":"0809"})
    );
    assert_eq!(
        document(&documents::internal_payload(&JsonCodec)),
        json!({"kind":"named-value","byte-value":"0809"})
    );
}

#[test]
fn json_codec_uses_shape_bytes_policy_for_records() {
    let some = documents::asset(&JsonCodec, &[1, 2, 255], Some("npc"));
    let none = documents::asset(&JsonCodec, &[0, 255], None);
    assert_eq!(
        document(&some),
        json!({"hash":"0102ff","name":"hero","tag":{"$arcweft":"option","present":true,"value":"npc"}})
    );
    assert_eq!(
        document(&none),
        json!({"hash":"00ff","name":"hero","tag":{"$arcweft":"option","present":false}})
    );
}

#[test]
fn json_codec_preserves_ordered_string_map_entries() {
    let entries = document(&documents::ordered_string_map(&JsonCodec));
    let pairs: Vec<_> = entries
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str().unwrap()))
        .collect();
    assert_eq!(pairs, [("b", "bee"), ("a", "aye")]);
}

#[test]
fn json_codec_preserves_nested_option_tuple_map_and_marker_values() {
    documents::nested_values(&JsonCodec);
}

#[test]
fn json_roundtrips_typed_options_tuples_ordered_maps_and_marker_records() {
    let option_shape = TypeShape::option(TypeShape::Unit);
    for (value, expected) in [
        (
            Value::Option(None),
            json!({"$arcweft":"option","present":false}),
        ),
        (
            Value::Option(Some(Box::new(Value::Unit))),
            json!({"$arcweft":"option","present":true,"value":null}),
        ),
    ] {
        let encoded = documents::roundtrip(&JsonCodec, &option_shape, &value);
        assert_eq!(document(&encoded), expected);
    }

    for (shape, value) in [
        (TypeShape::Tuple(vec![]), Value::Tuple(vec![])),
        (
            TypeShape::Tuple(vec![TypeShape::Bool]),
            Value::Tuple(vec![Value::Bool(true)]),
        ),
    ] {
        documents::roundtrip(&JsonCodec, &shape, &value);
    }

    let map_shape = TypeShape::Map {
        key: Box::new(TypeShape::U8),
        value: Box::new(TypeShape::String),
        kind: MapKind::Ordered,
    };
    let map = Value::map(
        MapKind::Ordered,
        [
            (Value::Number(Number::U(2)), Value::String("two".to_owned())),
            (Value::Number(Number::U(1)), Value::String("one".to_owned())),
        ],
    );
    let encoded = documents::roundtrip(&JsonCodec, &map_shape, &map);
    assert_eq!(document(&encoded), json!([[2, "two"], [1, "one"]]));

    let marker_shape = TypeShape::record(
        "MarkerLookingRecord",
        [
            FieldShape::new("$arcweft", "$arcweft", TypeShape::String),
            FieldShape::new("present", "present", TypeShape::Bool),
            FieldShape::new("value", "value", TypeShape::String),
        ],
    );
    let marker_record = Value::Record(BTreeMap::from([
        ("$arcweft".to_owned(), Value::String("option".to_owned())),
        ("present".to_owned(), Value::Bool(true)),
        ("value".to_owned(), Value::String("literal".to_owned())),
    ]));
    let encoded = documents::roundtrip(&JsonCodec, &marker_shape, &marker_record);
    assert_eq!(
        document(&encoded),
        json!({"$arcweft":"option","present":true,"value":"literal"})
    );
}

#[test]
fn json_codec_traverses_shape_graph_references() {
    let mut builder = ShapeGraphBuilder::new();
    let node = builder.reserve();
    builder
        .define(
            node,
            TypeShape::record(
                "Node",
                [
                    FieldShape::new("name", "name", TypeShape::String),
                    FieldShape::new("next", "next", TypeShape::option(TypeShape::Ref(node))),
                ],
            ),
        )
        .expect("define recursive node shape");
    let graph = builder.finish().expect("shape graph");
    let value = Value::Record(BTreeMap::from([
        ("name".to_owned(), Value::String("root".to_owned())),
        ("next".to_owned(), Value::Option(None)),
    ]));
    let encoded = EncodeOptions::default()
        .encode_value(&JsonCodec, &value, ShapeRef::Id(node), &graph)
        .expect("encode graph shape");
    assert_eq!(
        <JsonCodec as arcweft_data::Codec>::decode_value(
            &JsonCodec,
            &encoded,
            ShapeRef::Id(node),
            &graph,
            &DecodeOptions::default(),
        )
        .expect("decode graph shape"),
        value
    );
}

#[test]
fn json_codec_applies_distinct_bytes_formats_to_shared_graph_fields() {
    let mut builder = ShapeGraphBuilder::new();
    let bytes_node = builder.reserve();
    let record_node = builder.reserve();
    builder
        .define(
            bytes_node,
            TypeShape::Bytes {
                format: BytesFormat::Binary,
            },
        )
        .expect("define shared bytes shape");
    builder
        .define(
            record_node,
            TypeShape::record(
                "Payload",
                [
                    FieldShape::new("base64", "base64", TypeShape::Ref(bytes_node))
                        .with_bytes_format(BytesFormat::Base64),
                    FieldShape::new("hex", "hex", TypeShape::Ref(bytes_node))
                        .with_bytes_format(BytesFormat::Hex),
                ],
            ),
        )
        .expect("define graph record");
    let graph = builder.finish().expect("shape graph");
    let payload = Bytes::from([1_u8, 2, 255].as_slice());
    let value = Value::Record(BTreeMap::from([
        ("base64".to_owned(), Value::Bytes(payload.clone())),
        ("hex".to_owned(), Value::Bytes(payload)),
    ]));

    let encoded = EncodeOptions::default()
        .encode_value(&JsonCodec, &value, ShapeRef::Id(record_node), &graph)
        .expect("encode graph fields");
    assert_eq!(document(&encoded), json!({"base64":"AQL/","hex":"0102ff"}));
    assert_eq!(
        <JsonCodec as arcweft_data::Codec>::decode_value(
            &JsonCodec,
            &encoded,
            ShapeRef::Id(record_node),
            &graph,
            &DecodeOptions::default(),
        )
        .expect("decode graph fields"),
        value
    );
}

#[test]
fn json_codec_rejects_unknown_record_fields_through_shape() {
    let error = JsonCodec
        .decode_inline(
            br#"{"hash":"00","name":"hero","extra":true}"#,
            &asset_shape(),
            &DecodeOptions::default(),
        )
        .expect_err("unknown field");
    assert_eq!(error.kind(), &DataErrorKind::UnknownField);
}

#[test]
fn json_codec_checks_input_limit_before_parse() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_input_len: 2,
            ..DecodeLimits::default()
        },
    };
    let error = JsonCodec
        .decode_inline(br"null", &TypeShape::Unit, &options)
        .expect_err("input cap");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn json_codec_rejects_trailing_non_whitespace() {
    let mut relaxed = DecodeOptions::default();
    relaxed.limits.allow_trailing_data = true;
    for input in [br"null true".as_slice(), br"null [", br"null !"] {
        let error = JsonCodec
            .decode_inline(input, &TypeShape::Unit, &DecodeOptions::default())
            .expect_err("a complete value precedes the suffix");
        assert_eq!(error.kind(), &DataErrorKind::TrailingData);
        assert_eq!(
            JsonCodec::validate_document(input, &relaxed.limits)
                .unwrap_err()
                .kind(),
            &DataErrorKind::TrailingData,
        );
        assert_eq!(
            JsonCodec
                .decode_inline(input, &TypeShape::Unit, &relaxed)
                .unwrap(),
            Value::Unit,
        );
    }
    for input in [br"nu".as_slice(), br"[0,", br#"{"a":"#] {
        let error = JsonCodec
            .decode_inline(input, &TypeShape::Unit, &DecodeOptions::default())
            .expect_err("the initial value is incomplete");
        assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);
        assert_eq!(
            JsonCodec::validate_document(input, &relaxed.limits)
                .unwrap_err()
                .kind(),
            &DataErrorKind::InvalidEncoding,
        );
    }
}

#[test]
fn json_codec_uses_adjacent_enum_tag_shape() {
    let shape = TypeShape::Enum {
        name: "Event".to_owned(),
        variants: vec![VariantShape::unit("Score", "score").with_payload(TypeShape::U32)],
        tag: EnumTagStyle::Adjacent {
            tag: "kind".to_owned(),
            content: "value".to_owned(),
        },
        repr: None,
    };
    let value = Value::Enum {
        variant: "score".to_owned(),
        payload: Some(Box::new(Value::Number(Number::U(42)))),
    };

    let json = JsonCodec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .expect("encode");
    assert_eq!(document(&json), json!({"kind":"score","value":42}));
    assert_eq!(
        JsonCodec
            .decode_inline(&json, &shape, &DecodeOptions::default())
            .expect("decode"),
        value
    );
}

#[test]
fn json_codec_roundtrips_repr_enum_as_number() {
    let (shape, value) = documents::repr_case();
    let bytes = documents::roundtrip(&JsonCodec, &shape, &value);
    assert_eq!(document(&bytes), json!(2));
}

#[test]
fn json_preserves_finite_binary64_bits_including_widened_layout_coordinates() {
    let shape = TypeShape::Float(arcweft_data::FloatFormat::F64);
    for input in [
        0.0,
        -0.0,
        f64::from_bits(1),
        f64::MIN_POSITIVE,
        1.0_f64.next_down(),
        1.0_f64.next_up(),
        f64::from(480.8_f32),
        f64::from(13.85_f32),
        f64::MAX,
        f64::MIN,
    ] {
        let bytes = JsonCodec
            .encode_inline(
                &Value::Number(Number::F64(input)),
                &shape,
                &EncodeOptions::default(),
            )
            .unwrap();
        let Value::Number(Number::F64(output)) = JsonCodec
            .decode_inline(&bytes, &shape, &DecodeOptions::default())
            .unwrap()
        else {
            panic!("binary64 value lost its scalar type");
        };
        assert_eq!(output.to_bits(), input.to_bits(), "{input:?}");
    }
}

#[test]
fn json_codec_enforces_numeric_edge_policy() {
    let error = JsonCodec
        .encode_inline(
            &Value::Number(Number::F64(f64::NAN)),
            &TypeShape::Float(arcweft_data::FloatFormat::F64),
            &EncodeOptions::default(),
        )
        .expect_err("nan rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);

    let error = JsonCodec
        .decode_inline(b"1.5", &TypeShape::U8, &DecodeOptions::default())
        .expect_err("float to integer rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);

    let error = JsonCodec
        .decode_inline(b"-1", &TypeShape::U8, &DecodeOptions::default())
        .expect_err("negative unsigned rejected");
    assert_eq!(error.kind(), &DataErrorKind::NumberOutOfRange);

    let error = JsonCodec
        .encode_inline(
            &Value::Number(Number::U(u128::MAX)),
            &TypeShape::U128,
            &EncodeOptions::default(),
        )
        .expect_err("u128 beyond JSON number rejected");
    assert_eq!(error.kind(), &DataErrorKind::NumberOutOfRange);
}

#[test]
fn json_decode_consumes_string_budget_during_parse() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 3,
            ..DecodeLimits::default()
        },
    };

    let error = JsonCodec
        .decode_inline(br#""hero""#, &TypeShape::String, &options)
        .expect_err("string budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn json_decode_consumes_collection_budget_during_parse() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_sequence_len: 2,
            ..DecodeLimits::default()
        },
    };

    let error = JsonCodec
        .decode_inline(
            br"[null,null,null]",
            &TypeShape::Seq(Box::new(TypeShape::Unit)),
            &options,
        )
        .expect_err("array budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn json_decode_consumes_node_budget_during_parse() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_nodes: 2,
            ..DecodeLimits::default()
        },
    };

    let error = JsonCodec
        .decode_inline(
            br"[null,null]",
            &TypeShape::Seq(Box::new(TypeShape::Unit)),
            &options,
        )
        .expect_err("node budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[path = "../../../tests/support/encoding_limits.rs"]
mod encoding_limits;

#[test]
fn encoded_output_limits_reject_truncation_and_accept_the_exact_boundary() {
    encoding_limits::assert_bounded(&JsonCodec, &encoding_limits::record());
}
