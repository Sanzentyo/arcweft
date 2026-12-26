use arcweft_data::Codec;
use std::collections::BTreeMap;
use std::io::Cursor;

use arcweft_codec_msgpack::MessagePackCodec;
use arcweft_data::{
    Bytes, BytesFormat, DataErrorKind, DecodeLimits, DecodeOptions, EncodeOptions, FieldShape,
    MapKind, Number, RecordPolicy, TypeShape, Value,
};
use rmpv::Value as MessagePackValue;

fn asset_shape() -> TypeShape {
    TypeShape::Record {
        name: "Asset".to_owned(),
        fields: vec![
            FieldShape::new(
                "blob",
                "blob",
                TypeShape::Bytes {
                    format: BytesFormat::Binary,
                },
            ),
            FieldShape::new("name", "name", TypeShape::String),
        ],
        policy: RecordPolicy {
            deny_unknown_fields: true,
        },
    }
}

#[test]
fn msgpack_codec_preserves_native_binary_bytes() {
    let value = Value::Record(BTreeMap::from([
        (
            "blob".to_owned(),
            Value::Bytes(Bytes::from([0_u8, 1, 2, 255].as_slice())),
        ),
        ("name".to_owned(), Value::String("hero".to_owned())),
    ]));

    let encoded = MessagePackCodec
        .encode_inline(&value, &asset_shape(), &EncodeOptions::default())
        .expect("encode");
    let native = rmpv::decode::read_value(&mut Cursor::new(&encoded)).expect("native decode");
    let MessagePackValue::Map(entries) = native else {
        panic!("expected map");
    };
    assert!(entries.iter().any(|(key, value)| {
        matches!(key.as_str(), Some("blob"))
            && matches!(value, MessagePackValue::Binary(bytes) if bytes == &[0, 1, 2, 255])
    }));

    let decoded = MessagePackCodec
        .decode_inline(&encoded, &asset_shape(), &DecodeOptions::default())
        .expect("decode");
    assert_eq!(decoded, value);
}

#[test]
fn msgpack_codec_roundtrips_typed_options_tuples_and_ordered_nonstring_maps() {
    let option_shape = TypeShape::option(TypeShape::Unit);
    for value in [
        Value::Option(None),
        Value::Option(Some(Box::new(Value::Unit))),
    ] {
        let encoded = MessagePackCodec
            .encode_inline(&value, &option_shape, &EncodeOptions::default())
            .expect("encode option");
        assert_eq!(
            MessagePackCodec
                .decode_inline(&encoded, &option_shape, &DecodeOptions::default())
                .expect("decode option"),
            value
        );
    }

    for (shape, value) in [
        (TypeShape::Tuple(vec![]), Value::Tuple(vec![])),
        (
            TypeShape::Tuple(vec![TypeShape::Bool]),
            Value::Tuple(vec![Value::Bool(true)]),
        ),
    ] {
        let encoded = MessagePackCodec
            .encode_inline(&value, &shape, &EncodeOptions::default())
            .expect("encode tuple");
        assert_eq!(
            MessagePackCodec
                .decode_inline(&encoded, &shape, &DecodeOptions::default())
                .expect("decode tuple"),
            value
        );
    }

    let shape = TypeShape::map(TypeShape::U8, TypeShape::String, MapKind::Ordered);
    let value = Value::map(
        MapKind::Ordered,
        [
            (Value::Number(Number::U(2)), Value::String("two".to_owned())),
            (Value::Number(Number::U(1)), Value::String("one".to_owned())),
        ],
    );
    let encoded = MessagePackCodec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .expect("encode map");
    let MessagePackValue::Map(entries) =
        rmpv::decode::read_value(&mut Cursor::new(&encoded)).expect("native")
    else {
        panic!("expected native map");
    };
    assert_eq!(entries[0].0.as_u64(), Some(2));
    assert_eq!(entries[1].0.as_u64(), Some(1));
    assert_eq!(
        MessagePackCodec
            .decode_inline(&encoded, &shape, &DecodeOptions::default())
            .expect("decode map"),
        value
    );
}

#[test]
fn msgpack_codec_rejects_trailing_bytes() {
    let mut encoded = MessagePackCodec
        .encode_inline(
            &Value::Bool(true),
            &TypeShape::Bool,
            &EncodeOptions::default(),
        )
        .expect("encode");
    encoded.push(0xc0);

    let error = MessagePackCodec
        .decode_inline(&encoded, &TypeShape::Bool, &DecodeOptions::default())
        .expect_err("trailing bytes");
    assert_eq!(error.kind(), &DataErrorKind::TrailingData);
}

#[test]
fn msgpack_codec_enforces_numeric_edge_policy() {
    let error = MessagePackCodec
        .encode_inline(
            &Value::Number(Number::F64(f64::INFINITY)),
            &TypeShape::Float(arcweft_data::FloatFormat::F64),
            &EncodeOptions::default(),
        )
        .expect_err("infinity rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);

    let mut encoded = Vec::new();
    rmpv::encode::write_value(&mut encoded, &MessagePackValue::F64(1.5)).expect("encode float");
    let error = MessagePackCodec
        .decode_inline(&encoded, &TypeShape::U8, &DecodeOptions::default())
        .expect_err("float to integer rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidType);

    let mut encoded = Vec::new();
    rmpv::encode::write_value(&mut encoded, &MessagePackValue::from(-1)).expect("encode signed");
    let error = MessagePackCodec
        .decode_inline(&encoded, &TypeShape::U8, &DecodeOptions::default())
        .expect_err("negative unsigned rejected");
    assert_eq!(error.kind(), &DataErrorKind::NumberOutOfRange);
}

#[test]
fn msgpack_decode_checks_declared_string_len_before_reading_payload() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_string_len: 4,
            ..DecodeLimits::default()
        },
    };
    let input = [0xdb, 0x00, 0x00, 0x00, 0x05];

    let error = MessagePackCodec
        .decode_inline(&input, &TypeShape::String, &options)
        .expect_err("string budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn msgpack_decode_checks_declared_array_len_before_allocating_items() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_sequence_len: 2,
            ..DecodeLimits::default()
        },
    };
    let input = [0xdd, 0x00, 0x00, 0x00, 0x03];

    let error = MessagePackCodec
        .decode_inline(&input, &TypeShape::Seq(Box::new(TypeShape::Unit)), &options)
        .expect_err("array budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn msgpack_decode_consumes_node_budget_during_parse() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_nodes: 2,
            ..DecodeLimits::default()
        },
    };
    let input = [0x92, 0xc0, 0xc0];

    let error = MessagePackCodec
        .decode_inline(&input, &TypeShape::Seq(Box::new(TypeShape::Unit)), &options)
        .expect_err("node budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[path = "../../../tests/support/encoding_limits.rs"]
mod encoding_limits;

#[test]
fn encoded_output_limits_reject_truncation_and_accept_the_exact_boundary() {
    encoding_limits::assert_bounded(&MessagePackCodec, &encoding_limits::record());
}

#[test]
fn binary128_requires_a_known_tag_exact_size_finite_bits_and_a_byte_budget() {
    let shape = TypeShape::Float(arcweft_data::FloatFormat::F128);
    let bytes = arcweft_data::F128::MAX.to_le_bytes();
    let header = &[0xd8, 1];
    let input = [header.as_slice(), &bytes].concat();
    let options = DecodeOptions::default();
    let codec = MessagePackCodec;
    let value = Value::Number(Number::F128(arcweft_data::F128::MAX));
    assert_eq!(
        codec
            .encode_inline(&value, &shape, &EncodeOptions::default())
            .unwrap(),
        input
    );
    assert_eq!(
        codec.decode_inline(&input, &shape, &options).unwrap(),
        value
    );
    for invalid in [
        [&[0xc4, 16][..], &bytes].concat(),
        [&[0xd8, 2][..], &bytes].concat(),
        [&[0xd7, 1][..], &bytes[..15]].concat(),
        input[..input.len() - 1].to_vec(),
        [
            header.as_slice(),
            &arcweft_data::F128::INFINITY.to_le_bytes(),
        ]
        .concat(),
    ] {
        assert!(
            codec.decode_inline(&invalid, &shape, &options).is_err(),
            "{invalid:?}"
        );
    }
    let limit = DecodeOptions {
        limits: DecodeLimits {
            max_bytes_len: 15,
            ..DecodeLimits::default()
        },
    };
    let err = codec
        .decode_inline(header, &shape, &limit)
        .expect_err("budget checked before reading the payload");
    assert_eq!(err.kind(), &DataErrorKind::LimitExceeded);
}
