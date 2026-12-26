use arcweft_data::Codec;
use std::collections::BTreeMap;

use apache_avro::{
    Codec as ApacheAvroCodec, Schema as ApacheAvroSchema, Writer as ApacheAvroWriter,
};
use arcweft_codec_avro::codec::AvroCodec;
use arcweft_data::{
    Bytes, BytesFormat, DataErrorKind, DecodeLimits, DecodeOptions, EncodeOptions, FieldShape,
    MapKind, Number, RecordPolicy, TypeShape, Value, VariantShape,
};

const ROW_SCHEMA: &str = r#"
{
  "type": "record",
  "name": "AssetRow",
  "fields": [
    {"name": "active", "type": "boolean"},
    {"name": "score", "type": "int"},
    {"name": "ratio", "type": "double"},
    {"name": "name", "type": "string"},
    {"name": "initial", "type": "string"},
    {"name": "blob", "type": "bytes"},
    {"name": "nickname", "type": ["null", "string"], "default": null},
    {"name": "tags", "type": {"type": "array", "items": "string"}},
    {"name": "kind", "type": {"type": "enum", "name": "AssetKind", "symbols": ["full", "empty"]}}
  ]
}
"#;

fn row_shape() -> TypeShape {
    TypeShape::seq(TypeShape::Record {
        name: "AssetRow".to_owned(),
        fields: vec![
            FieldShape::new("active", "active", TypeShape::Bool),
            FieldShape::new("score", "score", TypeShape::U8),
            FieldShape::new(
                "ratio",
                "ratio",
                TypeShape::Float(arcweft_data::FloatFormat::F64),
            ),
            FieldShape::new("name", "name", TypeShape::String),
            FieldShape::new("initial", "initial", TypeShape::Char),
            FieldShape::new(
                "blob",
                "blob",
                TypeShape::Bytes {
                    format: BytesFormat::default(),
                },
            ),
            FieldShape::new("nickname", "nickname", TypeShape::option(TypeShape::String)),
            FieldShape::new("tags", "tags", TypeShape::seq(TypeShape::String)),
            FieldShape::new(
                "kind",
                "kind",
                TypeShape::enumeration(
                    "AssetKind",
                    [
                        VariantShape::unit("Full", "full"),
                        VariantShape::unit("Empty", "empty"),
                    ],
                ),
            ),
        ],
        policy: RecordPolicy {
            deny_unknown_fields: true,
        },
    })
}

fn record(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Record(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn sample_rows() -> Value {
    Value::Seq(vec![
        record([
            ("active", Value::Bool(true)),
            ("score", Value::Number(Number::U(7))),
            ("ratio", Value::Number(Number::F64(0.5))),
            ("name", Value::String("hero".to_owned())),
            ("initial", Value::Char('h')),
            ("blob", Value::Bytes(Bytes::from([1_u8, 2, 3].as_slice()))),
            (
                "nickname",
                Value::Option(Some(Box::new(Value::String("ace".to_owned())))),
            ),
            (
                "tags",
                Value::Seq(vec![
                    Value::String("front".to_owned()),
                    Value::String("rare".to_owned()),
                ]),
            ),
            (
                "kind",
                Value::Enum {
                    variant: "full".to_owned(),
                    payload: None,
                },
            ),
        ]),
        record([
            ("active", Value::Bool(false)),
            ("score", Value::Number(Number::U(8))),
            ("ratio", Value::Number(Number::F64(1.25))),
            ("name", Value::String("sidekick".to_owned())),
            ("initial", Value::Char('s')),
            ("blob", Value::Bytes(Bytes::from([4_u8].as_slice()))),
            ("nickname", Value::Option(None)),
            ("tags", Value::Seq(Vec::new())),
            (
                "kind",
                Value::Enum {
                    variant: "empty".to_owned(),
                    payload: None,
                },
            ),
        ]),
    ])
}

#[test]
fn avro_codec_roundtrips_shape_driven_rows() {
    let codec = AvroCodec::new(ROW_SCHEMA).expect("schema");
    let encoded = codec
        .encode_inline(&sample_rows(), &row_shape(), &EncodeOptions::default())
        .expect("encode");
    let decoded = codec
        .decode_inline(&encoded, &row_shape(), &DecodeOptions::default())
        .expect("decode");
    assert_eq!(decoded, sample_rows());
    assert_eq!(
        encoded,
        codec
            .encode_inline(&sample_rows(), &row_shape(), &EncodeOptions::default())
            .unwrap()
    );
}

#[test]
fn avro_streams_in_schema_order_with_nonfirst_null_and_fixed_bytes() {
    let schema = r#"{"type":"record","name":"Ordered","fields":[{"name":"last","type":"long"},{"name":"maybe","type":["string","null"]},{"name":"first","type":{"type":"fixed","name":"Pair","size":2}}]}"#;
    let shape = TypeShape::record(
        "Ordered",
        [
            FieldShape::new(
                "first",
                "first",
                TypeShape::Bytes {
                    format: BytesFormat::default(),
                },
            ),
            FieldShape::new("maybe", "maybe", TypeShape::option(TypeShape::String)),
            FieldShape::new("last", "last", TypeShape::I64),
        ],
    );
    let codec = AvroCodec::new(schema).unwrap();
    for integer in [i64::MIN, i64::MAX, -1, 0, 1] {
        for option in [
            Value::Option(None),
            Value::Option(Some(Box::new(Value::String("蟹".into())))),
        ] {
            let value = record([
                ("first", Value::Bytes(Bytes::new(vec![0, 255]))),
                ("maybe", option),
                ("last", Value::Number(Number::I(i128::from(integer)))),
            ]);
            let bytes = codec
                .encode_inline(&value, &shape, &EncodeOptions::default())
                .unwrap();
            assert_eq!(
                codec
                    .decode_inline(&bytes, &shape, &DecodeOptions::default())
                    .unwrap(),
                value
            );
        }
    }
}

#[test]
fn avro_rejects_maps_when_the_format_cannot_preserve_entry_order() {
    let schema = r#"{
      "type":"record",
      "name":"MapRow",
      "fields":[{"name":"meta","type":{"type":"map","values":"long"}}]
    }"#;
    let shape = TypeShape::record(
        "MapRow",
        [FieldShape::new(
            "meta",
            "meta",
            TypeShape::map(TypeShape::String, TypeShape::I64, MapKind::Ordered),
        )],
    );
    let value = record([(
        "meta",
        Value::map(
            MapKind::Ordered,
            [(Value::String("hp".to_owned()), Value::Number(Number::I(10)))],
        ),
    )]);
    let codec = AvroCodec::new(schema).expect("schema");
    let error = codec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .expect_err("Avro maps are unordered");
    assert_eq!(error.kind(), &DataErrorKind::UnsupportedFormat);
    assert_eq!(error.path(), &arcweft_data::DataPath::root().field("meta"));
}

#[test]
fn avro_codec_rejects_unknown_and_missing_fields() {
    let codec = AvroCodec::new(ROW_SCHEMA).expect("schema");
    let mut with_extra = sample_rows();
    let Value::Seq(rows) = &mut with_extra else {
        panic!("expected seq");
    };
    let Value::Record(first) = &mut rows[0] else {
        panic!("expected record");
    };
    first.insert("extra".to_owned(), Value::String("ignored".to_owned()));
    let error = codec
        .encode_inline(&with_extra, &row_shape(), &EncodeOptions::default())
        .expect_err("unknown field");
    assert_eq!(error.kind(), &DataErrorKind::UnknownField);

    let value = Value::Seq(vec![Value::Record(BTreeMap::from([(
        "active".to_owned(),
        Value::Bool(true),
    )]))]);
    let error = codec
        .encode_inline(&value, &row_shape(), &EncodeOptions::default())
        .expect_err("missing required field");
    assert_eq!(error.kind(), &DataErrorKind::MissingField);
}

#[test]
fn avro_codec_rejects_schema_mismatch_before_value_conversion() {
    let schema = r#"
    {
      "type": "record",
      "name": "WrongRow",
      "fields": [
        {"name": "active", "type": "boolean"},
        {"name": "score", "type": "string"}
      ]
    }
    "#;
    let shape = TypeShape::seq(TypeShape::record(
        "WrongRow",
        [
            FieldShape::new("active", "active", TypeShape::Bool),
            FieldShape::new("score", "score", TypeShape::U8),
        ],
    ));
    let value = Value::Seq(vec![record([
        ("active", Value::Bool(true)),
        ("score", Value::Number(Number::U(1))),
    ])]);
    let codec = AvroCodec::new(schema).expect("schema");
    let error = codec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .expect_err("schema mismatch");
    assert_eq!(error.kind(), &DataErrorKind::InvalidType);
}

#[test]
fn avro_codec_enforces_numeric_edge_policy() {
    let codec = AvroCodec::new(ROW_SCHEMA).expect("schema");
    let value = Value::Seq(vec![record([
        ("active", Value::Bool(true)),
        ("score", Value::Number(Number::U(1))),
        ("ratio", Value::Number(Number::F64(f64::NAN))),
        ("name", Value::String("bad".to_owned())),
        ("initial", Value::Char('b')),
        ("blob", Value::Bytes(Bytes::from([0_u8].as_slice()))),
        ("nickname", Value::Option(None)),
        ("tags", Value::Seq(Vec::new())),
        (
            "kind",
            Value::Enum {
                variant: "full".to_owned(),
                payload: None,
            },
        ),
    ])]);
    let error = codec
        .encode_inline(&value, &row_shape(), &EncodeOptions::default())
        .expect_err("nan rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);

    let wide_schema =
        r#"{"type":"record","name":"Wide","fields":[{"name":"score","type":"long"}]}"#;
    let wide_shape = TypeShape::seq(TypeShape::record(
        "Wide",
        [FieldShape::new("score", "score", TypeShape::U32)],
    ));
    let narrow_shape = TypeShape::seq(TypeShape::record(
        "Wide",
        [FieldShape::new("score", "score", TypeShape::U8)],
    ));
    let wide_codec = AvroCodec::new(wide_schema).expect("schema");
    let encoded = wide_codec
        .encode_inline(
            &Value::Seq(vec![record([("score", Value::Number(Number::U(300)))])]),
            &wide_shape,
            &EncodeOptions::default(),
        )
        .expect("wide encode");
    let error = wide_codec
        .decode_inline(&encoded, &narrow_shape, &DecodeOptions::default())
        .expect_err("u8 overflow rejected");
    assert_eq!(error.kind(), &DataErrorKind::NumberOutOfRange);

    let error = wide_codec
        .encode_inline(
            &Value::Seq(vec![record([("score", Value::Number(Number::F64(1.5)))])]),
            &wide_shape,
            &EncodeOptions::default(),
        )
        .expect_err("float to integer rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidType);
}

#[test]
fn avro_codec_checks_input_limit_before_parse() {
    let codec = AvroCodec::new(ROW_SCHEMA).expect("schema");
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_input_len: 2,
            ..DecodeLimits::default()
        },
    };
    let error = codec
        .decode_inline(b"not a real file", &row_shape(), &options)
        .expect_err("input limit");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn avro_codec_consumes_row_budget_during_stream_decode() {
    let codec = AvroCodec::new(ROW_SCHEMA).expect("schema");
    let encoded = codec
        .encode_inline(&sample_rows(), &row_shape(), &EncodeOptions::default())
        .expect("encode");
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_sequence_len: 1,
            ..DecodeLimits::default()
        },
    };
    let error = codec
        .decode_inline(&encoded, &row_shape(), &options)
        .expect_err("row budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn avro_codec_consumes_record_field_budget_during_decode() {
    let codec = AvroCodec::new(ROW_SCHEMA).expect("schema");
    let encoded = codec
        .encode_inline(&sample_rows(), &row_shape(), &EncodeOptions::default())
        .expect("encode");
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_map_len: 2,
            ..DecodeLimits::default()
        },
    };
    let error = codec
        .decode_inline(&encoded, &row_shape(), &options)
        .expect_err("record field budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn avro_codec_consumes_string_budget_before_arcweft_string_copy() {
    let codec = AvroCodec::new(ROW_SCHEMA).expect("schema");
    let encoded = codec
        .encode_inline(&sample_rows(), &row_shape(), &EncodeOptions::default())
        .expect("encode");
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 3,
            ..DecodeLimits::default()
        },
    };
    let error = codec
        .decode_inline(&encoded, &row_shape(), &options)
        .expect_err("string budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn avro_codec_consumes_bytes_budget_before_arcweft_bytes_copy() {
    let codec = AvroCodec::new(ROW_SCHEMA).expect("schema");
    let encoded = codec
        .encode_inline(&sample_rows(), &row_shape(), &EncodeOptions::default())
        .expect("encode");
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_bytes_len: 2,
            ..DecodeLimits::default()
        },
    };
    let error = codec
        .decode_inline(&encoded, &row_shape(), &options)
        .expect_err("bytes budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn avro_codec_preflights_nested_array_budget_before_avro_value() {
    let schema = r#"
    {
      "type": "record",
      "name": "TagRow",
      "fields": [
        {"name": "tags", "type": {"type": "array", "items": "string"}}
      ]
    }
    "#;
    let shape = TypeShape::seq(TypeShape::record(
        "TagRow",
        [FieldShape::new(
            "tags",
            "tags",
            TypeShape::seq(TypeShape::String),
        )],
    ));
    let value = Value::Seq(vec![record([(
        "tags",
        Value::Seq(vec![
            Value::String("one".to_owned()),
            Value::String("two".to_owned()),
        ]),
    )])]);
    let codec = AvroCodec::new(schema).expect("schema");
    let encoded = codec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .expect("encode");
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_sequence_len: 1,
            ..DecodeLimits::default()
        },
    };

    let error = codec
        .decode_inline(&encoded, &shape, &options)
        .expect_err("nested array budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn avro_codec_preflights_nested_string_budget_before_avro_value() {
    let schema = r#"
    {
      "type": "record",
      "name": "TagRow",
      "fields": [
        {"name": "tags", "type": {"type": "array", "items": "string"}}
      ]
    }
    "#;
    let shape = TypeShape::seq(TypeShape::record(
        "TagRow",
        [FieldShape::new(
            "tags",
            "tags",
            TypeShape::seq(TypeShape::String),
        )],
    ));
    let value = Value::Seq(vec![record([(
        "tags",
        Value::Seq(vec![Value::String("wide".to_owned())]),
    )])]);
    let codec = AvroCodec::new(schema).expect("schema");
    let encoded = codec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .expect("encode");
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 3,
            ..DecodeLimits::default()
        },
    };

    let error = codec
        .decode_inline(&encoded, &shape, &options)
        .expect_err("nested string budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn avro_codec_preflights_nested_bytes_budget_before_avro_value() {
    let schema = r#"
    {
      "type": "record",
      "name": "BlobRow",
      "fields": [
        {"name": "blob", "type": "bytes"}
      ]
    }
    "#;
    let shape = TypeShape::seq(TypeShape::record(
        "BlobRow",
        [FieldShape::new(
            "blob",
            "blob",
            TypeShape::Bytes {
                format: BytesFormat::default(),
            },
        )],
    ));
    let value = Value::Seq(vec![record([(
        "blob",
        Value::Bytes(Bytes::from(vec![1_u8; 16])),
    )])]);
    let codec = AvroCodec::new(schema).expect("schema");
    let encoded = codec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .expect("encode");
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_bytes_len: 8,
            ..DecodeLimits::default()
        },
    };

    let error = codec
        .decode_inline(&encoded, &shape, &options)
        .expect_err("nested bytes budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn avro_codec_rejects_compressed_blocks_before_reader_materialization() {
    let schema = ApacheAvroSchema::parse_str(r#""boolean""#).expect("schema");
    let mut writer = ApacheAvroWriter::with_codec(&schema, Vec::new(), ApacheAvroCodec::Snappy);
    writer.append(true).expect("append");
    let encoded = writer.into_inner().expect("finish");
    let codec = AvroCodec::new(r#""boolean""#).expect("codec schema");

    let error = codec
        .decode_inline(&encoded, &TypeShape::Bool, &DecodeOptions::default())
        .expect_err("compressed avro rejected");
    assert_eq!(error.kind(), &DataErrorKind::UnsupportedFormat);
}

#[test]
fn avro_codec_rejects_multiple_top_level_scalar_datums_without_collecting_all() {
    let codec = AvroCodec::new(r#""boolean""#).expect("schema");
    let encoded = codec
        .encode_inline(
            &Value::Seq(vec![Value::Bool(true), Value::Bool(false)]),
            &TypeShape::seq(TypeShape::Bool),
            &EncodeOptions::default(),
        )
        .expect("encode scalar stream");
    let error = codec
        .decode_inline(&encoded, &TypeShape::Bool, &DecodeOptions::default())
        .expect_err("multiple scalar datums");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);
}

#[test]
fn avro_codec_roundtrips_payload_enums_as_variant_record_union() {
    let codec = AvroCodec::new(payload_enum_schema()).expect("schema");
    let value = payload_enum_rows();
    let encoded = codec
        .encode_inline(&value, &payload_enum_shape(), &EncodeOptions::default())
        .expect("encode");
    let decoded = codec
        .decode_inline(&encoded, &payload_enum_shape(), &DecodeOptions::default())
        .expect("decode");
    assert_eq!(decoded, value);
}

#[test]
fn avro_codec_rejects_payload_enum_schema_mismatch() {
    let codec = AvroCodec::new(
        r#"
        {
          "type": "record",
          "name": "PayloadRow",
          "fields": [
            {"name": "kind", "type": [
              {"type": "record", "name": "full", "fields": [{"name": "payload", "type": "long"}]},
              {"type": "record", "name": "empty", "fields": []}
            ]}
          ]
        }
        "#,
    )
    .expect("schema");
    let error = codec
        .encode_inline(
            &payload_enum_rows(),
            &payload_enum_shape(),
            &EncodeOptions::default(),
        )
        .expect_err("payload schema mismatch");
    assert_eq!(error.kind(), &DataErrorKind::InvalidType);
}

#[test]
fn avro_codec_rejects_unknown_or_missing_payload_enum_values() {
    let codec = AvroCodec::new(payload_enum_schema()).expect("schema");
    let unknown = Value::Seq(vec![record([(
        "kind",
        Value::Enum {
            variant: "missing".to_owned(),
            payload: Some(Box::new(Value::String("x".to_owned()))),
        },
    )])]);
    let error = codec
        .encode_inline(&unknown, &payload_enum_shape(), &EncodeOptions::default())
        .expect_err("unknown variant");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEnumTag);

    let missing_payload = Value::Seq(vec![record([(
        "kind",
        Value::Enum {
            variant: "full".to_owned(),
            payload: None,
        },
    )])]);
    let error = codec
        .encode_inline(
            &missing_payload,
            &payload_enum_shape(),
            &EncodeOptions::default(),
        )
        .expect_err("missing payload");
    assert_eq!(error.kind(), &DataErrorKind::MissingField);
}

#[test]
fn avro_codec_rejects_native_enum_symbol_mismatch_explicitly() {
    let reversed_schema = r#"
    {
      "type": "record",
      "name": "AssetRow",
      "fields": [
        {"name": "kind", "type": {"type": "enum", "name": "AssetKind", "symbols": ["empty", "full"]}}
      ]
    }
    "#;
    let reversed_shape = TypeShape::seq(TypeShape::record(
        "AssetRow",
        [FieldShape::new(
            "kind",
            "kind",
            TypeShape::enumeration(
                "AssetKind",
                [
                    VariantShape::unit("Full", "full"),
                    VariantShape::unit("Empty", "empty"),
                ],
            ),
        )],
    ));
    let codec = AvroCodec::new(reversed_schema).expect("schema");
    let error = codec
        .encode_inline(
            &Value::Seq(Vec::new()),
            &reversed_shape,
            &EncodeOptions::default(),
        )
        .expect_err("symbol order mismatch");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEnumTag);
}

fn payload_enum_shape() -> TypeShape {
    TypeShape::seq(TypeShape::record(
        "PayloadRow",
        [FieldShape::new(
            "kind",
            "kind",
            TypeShape::enumeration(
                "Kind",
                [
                    VariantShape::unit("Full", "full").with_payload(TypeShape::String),
                    VariantShape::unit("Empty", "empty"),
                ],
            ),
        )],
    ))
}

fn payload_enum_schema() -> &'static str {
    r#"
    {
      "type": "record",
      "name": "PayloadRow",
      "fields": [
        {"name": "kind", "type": [
          {"type": "record", "name": "full", "fields": [{"name": "payload", "type": "string"}]},
          {"type": "record", "name": "empty", "fields": []}
        ]}
      ]
    }
    "#
}

fn payload_enum_rows() -> Value {
    Value::Seq(vec![
        record([(
            "kind",
            Value::Enum {
                variant: "full".to_owned(),
                payload: Some(Box::new(Value::String("ready".to_owned()))),
            },
        )]),
        record([(
            "kind",
            Value::Enum {
                variant: "empty".to_owned(),
                payload: None,
            },
        )]),
    ])
}

#[test]
fn avro_codec_supports_top_level_scalar_policy() {
    let codec = AvroCodec::new(r#""boolean""#).expect("schema");
    let encoded = codec
        .encode_inline(
            &Value::Bool(true),
            &TypeShape::Bool,
            &EncodeOptions::default(),
        )
        .expect("encode");
    let decoded = codec
        .decode_inline(&encoded, &TypeShape::Bool, &DecodeOptions::default())
        .expect("decode");
    assert_eq!(decoded, Value::Bool(true));

    let seq_error = codec
        .decode_inline(
            &encoded,
            &TypeShape::seq(TypeShape::Bool),
            &DecodeOptions::default(),
        )
        .expect("sequence decode uses container datum stream");
    assert_eq!(seq_error, Value::Seq(vec![Value::Bool(true)]));
}

#[path = "../../../tests/support/encoding_limits.rs"]
mod encoding_limits;

#[test]
fn encoded_output_limits_reject_truncation_and_accept_the_exact_boundary() {
    let (row, value) = encoding_limits::record();
    let rows = (TypeShape::seq(row), Value::Seq(vec![value]));
    let codec = AvroCodec::new(
        r#"{"type":"record","name":"Bounded","fields":[{"name":"text","type":"string"}]}"#,
    )
    .unwrap();
    encoding_limits::assert_bounded(&codec, &rows);
}

#[test]
fn avro_float_fields_preserve_exact_half_values_without_accepting_inexact_inputs() {
    let codec = AvroCodec::new(
        r#"{"type":"record","name":"Sample","fields":[{"name":"level","type":"float"}]}"#,
    )
    .unwrap();
    let half = TypeShape::record(
        "Sample",
        [FieldShape::new(
            "level",
            "level",
            TypeShape::Float(arcweft_data::FloatFormat::F16),
        )],
    );
    let single = TypeShape::record(
        "Sample",
        [FieldShape::new(
            "level",
            "level",
            TypeShape::Float(arcweft_data::FloatFormat::F32),
        )],
    );
    let value = record([(
        "level",
        Value::Number(Number::F16(arcweft_data::F16::from_bits(0x3c01))),
    )]);
    let encoded = codec
        .encode_inline(&value, &half, &EncodeOptions::default())
        .unwrap();
    assert_eq!(
        codec
            .decode_inline(&encoded, &half, &DecodeOptions::default())
            .unwrap(),
        value
    );
    let wider = record([("level", Value::Number(Number::F32(0.1)))]);
    let encoded = codec
        .encode_inline(&wider, &single, &EncodeOptions::default())
        .unwrap();
    assert!(
        codec
            .decode_inline(&encoded, &half, &DecodeOptions::default())
            .is_err()
    );
}

#[test]
fn avro_bfloat_and_binary128_are_exact_and_check_the_fixed_width() {
    use arcweft_data::{BF16, F128, FloatFormat};
    let schema = r#"{"type":"record","name":"Sample","fields":[{"name":"small","type":"float"},{"name":"wide","type":{"type":"fixed","name":"Quad","size":16}}]}"#;
    let shape = TypeShape::record(
        "Sample",
        [
            FieldShape::new("small", "small", TypeShape::Float(FloatFormat::BF16)),
            FieldShape::new("wide", "wide", TypeShape::Float(FloatFormat::F128)),
        ],
    );
    let value = record([
        (
            "small",
            Value::Number(Number::BF16(BF16::from_bits(0x7f7f))),
        ),
        (
            "wide",
            Value::Number(Number::F128(F128::from_bits((0x7ffe << 112) | 1))),
        ),
    ]);
    let codec = AvroCodec::new(schema).unwrap();
    let encoded = codec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .unwrap();
    assert_eq!(
        codec
            .decode_inline(&encoded, &shape, &DecodeOptions::default())
            .unwrap(),
        value
    );
    let wrong = AvroCodec::new(&schema.replace("16}", "8}")).unwrap();
    assert!(
        wrong
            .encode_inline(&value, &shape, &EncodeOptions::default())
            .is_err()
    );
}
