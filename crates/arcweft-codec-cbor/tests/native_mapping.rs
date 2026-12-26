use arcweft_data::Codec;
use std::collections::BTreeMap;
use std::io::Cursor;

use arcweft_codec_cbor::CborCodec;
use arcweft_data::{
    Bytes, BytesFormat, DataErrorKind, DecodeLimits, DecodeOptions, EncodeOptions, FieldShape,
    MapKind, Number, RecordPolicy, TypeShape, Value,
};
use ciborium::Value as CborValue;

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
fn cbor_codec_preserves_native_bytes() {
    let value = Value::Record(BTreeMap::from([
        (
            "blob".to_owned(),
            Value::Bytes(Bytes::from([0_u8, 1, 2, 255].as_slice())),
        ),
        ("name".to_owned(), Value::String("hero".to_owned())),
    ]));

    let encoded = CborCodec
        .encode_inline(&value, &asset_shape(), &EncodeOptions::default())
        .expect("encode");
    let native =
        ciborium::from_reader::<CborValue, _>(Cursor::new(&encoded)).expect("native decode");
    let CborValue::Map(entries) = native else {
        panic!("expected map");
    };
    assert!(entries.iter().any(|(key, value)| {
        matches!(key, CborValue::Text(key) if key == "blob")
            && matches!(value, CborValue::Bytes(bytes) if bytes == &[0, 1, 2, 255])
    }));

    let decoded = CborCodec
        .decode_inline(&encoded, &asset_shape(), &DecodeOptions::default())
        .expect("decode");
    assert_eq!(decoded, value);
}

#[test]
fn cbor_codec_roundtrips_typed_options_tuples_and_ordered_nonstring_maps() {
    let option_shape = TypeShape::option(TypeShape::Unit);
    for value in [
        Value::Option(None),
        Value::Option(Some(Box::new(Value::Unit))),
    ] {
        let encoded = CborCodec
            .encode_inline(&value, &option_shape, &EncodeOptions::default())
            .expect("encode option");
        assert_eq!(
            CborCodec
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
        let encoded = CborCodec
            .encode_inline(&value, &shape, &EncodeOptions::default())
            .expect("encode tuple");
        assert_eq!(
            CborCodec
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
    let encoded = CborCodec
        .encode_inline(&value, &shape, &EncodeOptions::default())
        .expect("encode map");
    let CborValue::Map(entries) = ciborium::from_reader(Cursor::new(&encoded)).expect("native")
    else {
        panic!("expected native map");
    };
    assert_eq!(&entries[0].0, &CborValue::Integer(2.into()));
    assert_eq!(&entries[1].0, &CborValue::Integer(1.into()));
    assert_eq!(
        CborCodec
            .decode_inline(&encoded, &shape, &DecodeOptions::default())
            .expect("decode map"),
        value
    );
}

#[test]
fn cbor_codec_rejects_trailing_bytes() {
    let mut encoded = CborCodec
        .encode_inline(
            &Value::Bool(true),
            &TypeShape::Bool,
            &EncodeOptions::default(),
        )
        .expect("encode");
    encoded.push(0xf6);

    let error = CborCodec
        .decode_inline(&encoded, &TypeShape::Bool, &DecodeOptions::default())
        .expect_err("trailing bytes");
    assert_eq!(error.kind(), &DataErrorKind::TrailingData);
}

#[test]
fn cbor_codec_enforces_numeric_edge_policy() {
    let error = CborCodec
        .encode_inline(
            &Value::Number(Number::F64(f64::INFINITY)),
            &TypeShape::Float(arcweft_data::FloatFormat::F64),
            &EncodeOptions::default(),
        )
        .expect_err("infinity rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);

    let mut encoded = Vec::new();
    ciborium::into_writer(&CborValue::Float(1.5), &mut encoded).expect("encode float");
    let error = CborCodec
        .decode_inline(&encoded, &TypeShape::U8, &DecodeOptions::default())
        .expect_err("float to integer rejected");
    assert_eq!(error.kind(), &DataErrorKind::InvalidType);

    let mut encoded = Vec::new();
    ciborium::into_writer(&CborValue::Integer((-1).into()), &mut encoded).expect("encode signed");
    let error = CborCodec
        .decode_inline(&encoded, &TypeShape::U8, &DecodeOptions::default())
        .expect_err("negative unsigned rejected");
    assert_eq!(error.kind(), &DataErrorKind::NumberOutOfRange);
}

#[test]
fn cbor_decode_checks_declared_bytes_len_before_reading_payload() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_bytes_len: 4,
            ..DecodeLimits::default()
        },
    };
    let input = [0x45];

    let error = CborCodec
        .decode_inline(
            &input,
            &TypeShape::Bytes {
                format: BytesFormat::Binary,
            },
            &options,
        )
        .expect_err("bytes budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn cbor_decode_checks_declared_array_len_before_allocating_items() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_sequence_len: 2,
            ..DecodeLimits::default()
        },
    };
    let input = [0x83];

    let error = CborCodec
        .decode_inline(&input, &TypeShape::Seq(Box::new(TypeShape::Unit)), &options)
        .expect_err("array budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn cbor_decode_consumes_indefinite_array_budget_during_parse() {
    let options = DecodeOptions {
        limits: DecodeLimits {
            max_sequence_len: 2,
            ..DecodeLimits::default()
        },
    };
    let input = [0x9f, 0xf6, 0xf6, 0xf6, 0xff];

    let error = CborCodec
        .decode_inline(&input, &TypeShape::Seq(Box::new(TypeShape::Unit)), &options)
        .expect_err("indefinite array budget");
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[path = "../../../tests/support/encoding_limits.rs"]
mod encoding_limits;

#[test]
fn encoded_output_limits_reject_truncation_and_accept_the_exact_boundary() {
    encoding_limits::assert_bounded(&CborCodec, &encoding_limits::record());
}

#[test]
fn binary128_requires_a_known_tag_exact_size_finite_bits_and_a_byte_budget() {
    let shape = TypeShape::Float(arcweft_data::FloatFormat::F128);
    let bytes = arcweft_data::F128::MAX.to_le_bytes();
    let header = &[0xd9, 0xea, 0x60, 0x50];
    let input = [header.as_slice(), &bytes].concat();
    let options = DecodeOptions::default();
    let codec = CborCodec;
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
        [&[0x50][..], &bytes].concat(),
        [&[0xd9, 0xea, 0x61, 0x50][..], &bytes].concat(),
        [&[0xd9, 0xea, 0x60, 0x4f][..], &bytes[..15]].concat(),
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
