use std::{collections::BTreeMap, fmt::Debug};

use arcweft_codec_binary::BincodeInteropCodec;
use arcweft_data::{
    BF16, Bytes, Codec, DataErrorKind, DataPath, DecodeLimits, DecodeOptions, DecodeShapeAccess,
    Encode, EncodeOptions, EnumRepr, EnumTagStyle, F16, F128, FieldDefaultProvider,
    FieldDefaultRequest, FieldShape, FloatFormat, MapKind, Number, Reflect, ShapeGraphBuilder,
    ShapeId, ShapeRef, TypeShape, Value, VariantShape,
};
use bincode::config::standard;

fn interoperate<T: bincode::Encode + bincode::Decode<()> + PartialEq + Debug>(
    external: &T,
    shape: &TypeShape,
    value: &Value,
) {
    let bytes = bincode::encode_to_vec(external, standard()).unwrap();
    let decoded = BincodeInteropCodec
        .decode_inline(&bytes, shape, &DecodeOptions::default())
        .unwrap();
    assert_eq!(&decoded, value);
    let encoded = BincodeInteropCodec
        .encode_inline(value, shape, &EncodeOptions::default())
        .unwrap();
    let (restored, consumed) = bincode::decode_from_slice::<T, _>(&encoded, standard()).unwrap();
    assert_eq!(consumed, encoded.len());
    assert_eq!(&restored, external);
    assert_eq!(encoded, bytes);
}

fn reflected<T: Encode + Reflect + bincode::Encode + bincode::Decode<()> + PartialEq + Debug>(
    value: &T,
) {
    interoperate(value, &T::shape(), &Encode::encode(value).unwrap());
}

#[test]
fn bincode_string_roundtrips_at_its_exact_encoded_size() {
    let text = "\n".repeat(8);
    let expected = bincode::encode_to_vec(&text, standard()).unwrap();
    let value = Value::String(text);
    let mut options = EncodeOptions {
        max_output_len: expected.len(),
        ..EncodeOptions::default()
    };
    let actual = BincodeInteropCodec
        .encode_inline(&value, &TypeShape::String, &options)
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(
        BincodeInteropCodec
            .decode_inline(&actual, &TypeShape::String, &DecodeOptions::default())
            .unwrap(),
        value
    );
    options.max_output_len -= 1;
    let error = BincodeInteropCodec
        .encode_inline(&value, &TypeShape::String, &options)
        .unwrap_err();
    assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
}

#[test]
fn standard_integer_widths_scalars_and_collections_match_external_rust() {
    reflected(&(i8::MIN, i16::MIN, i32::MIN, i64::MIN, i128::MIN, isize::MIN));
    reflected(&(u8::MAX, u16::MAX, u32::MAX, u64::MAX, u128::MAX, usize::MAX));
    reflected(&(true, '蟹', -0.0f32, f64::from_bits(1), ()));
    reflected(&vec![None, Some(()), None]);
    reflected(&BTreeMap::from([
        (253u16, Some("a\0b".to_owned())),
        (42, None),
    ]));
    interoperate(
        &vec![255_u8, 0, 1],
        &Bytes::shape(),
        &Value::Bytes(Bytes::new([255, 0, 1])),
    );
}

#[test]
fn fixed_float_bytes_retain_negative_zero_subnormals_and_quad_precision() {
    type Fields = (F16, BF16, F128);
    let half = 0x8000u16;
    let bfloat = 1u16;
    let quad = (0x3fff_u128 << 112) | 1;
    let external = (half.to_le_bytes(), bfloat.to_le_bytes(), quad.to_le_bytes());
    let values = (
        F16::from_bits(half),
        BF16::from_bits(bfloat),
        F128::from_bits(quad),
    );
    let shape = Fields::shape();
    interoperate(&external, &shape, &values.encode().unwrap());
    let bytes = bincode::encode_to_vec(external, standard()).unwrap();
    let decoded = BincodeInteropCodec
        .decode_inline(&bytes, &shape, &DecodeOptions::default())
        .unwrap();
    let restored = <Fields as arcweft_data::Decode>::decode(&decoded).unwrap();
    assert_eq!(
        (
            restored.0.to_bits(),
            restored.1.to_bits(),
            restored.2.to_bits()
        ),
        (half, bfloat, quad)
    );
}

#[derive(Debug, PartialEq, bincode::Encode, bincode::Decode)]
enum Event {
    End,
    Score { points: i32, actor: String },
}

#[test]
fn records_follow_declaration_order_and_variants_use_their_index() {
    let shape = TypeShape::enumeration(
        "Event",
        [
            VariantShape::unit("End", "end"),
            VariantShape::unit("Score", "score").with_payload(TypeShape::record(
                "Score",
                [
                    FieldShape::new("points", "total", TypeShape::I32),
                    FieldShape::new("actor", "actor", TypeShape::String),
                ],
            )),
        ],
    );
    let end = Value::Enum {
        variant: "end".into(),
        payload: None,
    };
    interoperate(&Event::End, &shape, &end);
    let external = Event::Score {
        points: -301,
        actor: "葵".into(),
    };
    let score = Value::Enum {
        variant: "score".into(),
        payload: Some(Box::new(Value::Record(BTreeMap::from([
            ("actor".into(), Value::String("葵".into())),
            ("total".into(), Value::Number(Number::I(-301))),
        ])))),
    };
    interoperate(&external, &shape, &score);
    let invalid = BincodeInteropCodec
        .decode_inline(&[2], &shape, &DecodeOptions::default())
        .unwrap_err();
    assert_eq!(invalid.kind(), &DataErrorKind::InvalidEnumTag);
    let mut truncated = bincode::encode_to_vec(external, standard()).unwrap();
    truncated.pop();
    let failure = BincodeInteropCodec
        .decode_inline(&truncated, &shape, &DecodeOptions::default())
        .unwrap_err();
    assert_eq!(failure.kind(), &DataErrorKind::InvalidEncoding);
    assert_eq!(
        failure.path(),
        &DataPath::root().variant("score").field("actor")
    );
}

#[test]
fn numeric_enum_uses_its_declared_discriminant() {
    let shape = TypeShape::Enum {
        name: "Mode".into(),
        variants: vec![VariantShape::unit("Off", "off").with_discriminant(-258)],
        tag: EnumTagStyle::External,
        repr: Some(EnumRepr::I16),
    };
    interoperate(
        &-258_i16,
        &shape,
        &Value::Enum {
            variant: "off".into(),
            payload: None,
        },
    );
    let failure = BincodeInteropCodec
        .decode_inline(&[0], &shape, &DecodeOptions::default())
        .unwrap_err();
    assert_eq!(failure.kind(), &DataErrorKind::InvalidEnumTag);
}

#[test]
fn skipped_fields_use_the_graph_owner_and_consume_no_bytes() {
    struct Defaults(ShapeId);
    impl FieldDefaultProvider for Defaults {
        fn default_value(&self, request: FieldDefaultRequest<'_>) -> arcweft_data::Result<Value> {
            assert_eq!(request.record_id(), Some(self.0));
            assert_eq!(request.field_ordinal(), 1);
            Ok(Value::Bool(true))
        }
    }

    let mut builder = ShapeGraphBuilder::new();
    let root = builder.reserve();
    let nested = builder.reserve();
    builder
        .define(root, TypeShape::seq(TypeShape::Ref(nested)))
        .unwrap();
    builder
        .define(
            nested,
            TypeShape::record(
                "Row",
                [
                    FieldShape::new("index", "index", TypeShape::U8),
                    FieldShape::new("flag", "flag", TypeShape::Bool).skipped(),
                ],
            ),
        )
        .unwrap();
    let graph = builder.finish().unwrap();
    let shape = ShapeRef::Id(root);
    let input = bincode::encode_to_vec(vec![17u8], standard()).unwrap();
    let missing = BincodeInteropCodec
        .decode_value(&input, shape, &graph, &DecodeOptions::default())
        .unwrap_err();
    assert_eq!(missing.kind(), &DataErrorKind::MissingField);
    assert_eq!(missing.path(), &DataPath::root().index(0).field("flag"));
    let defaults = Defaults(nested);
    let access = DecodeShapeAccess::new(&graph, &defaults);
    let value = BincodeInteropCodec
        .decode_value(&input, shape, &access, &DecodeOptions::default())
        .unwrap();
    let row = Value::Record(BTreeMap::from([
        ("index".into(), Value::Number(Number::U(17))),
        ("flag".into(), Value::Bool(true)),
    ]));
    assert_eq!(value, Value::Seq(vec![row]));
    let encoded = EncodeOptions::default()
        .encode_value(&BincodeInteropCodec, &value, shape, &access)
        .unwrap();
    assert_eq!(encoded, input);
}

#[test]
fn lengths_are_bounded_before_admitting_missing_payloads() {
    let len = bincode::encode_to_vec(usize::MAX, standard()).unwrap();
    for shape in [
        TypeShape::String,
        Bytes::shape(),
        TypeShape::seq(TypeShape::Unit),
        TypeShape::map(TypeShape::Bool, TypeShape::String, MapKind::Ordered),
    ] {
        let error = BincodeInteropCodec
            .decode_inline(&len, &shape, &DecodeOptions::default())
            .unwrap_err();
        assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
    }
}

#[test]
fn node_and_collection_budgets_apply_across_siblings() {
    let input = bincode::encode_to_vec(vec![vec![1u8, 2], vec![3]], standard()).unwrap();
    let shape = Vec::<Vec<u8>>::shape();
    let limits = DecodeLimits {
        max_input_len: input.len(),
        max_depth: 2,
        max_nodes: 6,
        max_sequence_len: 2,
        max_collection_items: 5,
        ..DecodeLimits::default()
    };
    let valid = BincodeInteropCodec
        .decode_inline(&input, &shape, &DecodeOptions { limits })
        .unwrap();
    assert_eq!(valid, vec![vec![1u8, 2], vec![3]].encode().unwrap());
    for (limits, path) in [
        (
            DecodeLimits {
                max_input_len: input.len() - 1,
                ..limits
            },
            DataPath::root(),
        ),
        (
            DecodeLimits {
                max_sequence_len: 1,
                ..limits
            },
            DataPath::root(),
        ),
        (
            DecodeLimits {
                max_depth: 1,
                ..limits
            },
            DataPath::root().index(0).index(0),
        ),
        (
            DecodeLimits {
                max_nodes: 5,
                ..limits
            },
            DataPath::root().index(1).index(0),
        ),
        (
            DecodeLimits {
                max_collection_items: 4,
                ..limits
            },
            DataPath::root().index(1),
        ),
    ] {
        let error = BincodeInteropCodec
            .decode_inline(&input, &shape, &DecodeOptions { limits })
            .unwrap_err();
        assert_eq!(error.kind(), &DataErrorKind::LimitExceeded);
        assert_eq!(error.path(), &path);
    }
}

#[test]
fn invalid_data_is_rejected_at_the_typed_boundary() {
    let duplicate = bincode::encode_to_vec(vec![(1u8, true), (1u8, false)], standard()).unwrap();
    let shape = TypeShape::map(TypeShape::U8, TypeShape::Bool, MapKind::Ordered);
    let error = BincodeInteropCodec
        .decode_inline(&duplicate, &shape, &DecodeOptions::default())
        .unwrap_err();
    assert_eq!(error.kind(), &DataErrorKind::DuplicateField);
    assert_eq!(error.path(), &DataPath::root().index(1));

    for (input, shape) in [
        (vec![2], TypeShape::option(TypeShape::Unit)),
        (vec![1, 0xff], TypeShape::String),
        (vec![251], TypeShape::I16),
        (
            0x7c00u16.to_le_bytes().to_vec(),
            TypeShape::Float(FloatFormat::F16),
        ),
        (
            0x7fc0u16.to_le_bytes().to_vec(),
            TypeShape::Float(FloatFormat::BF16),
        ),
        (
            (0x7fff_u128 << 112).to_le_bytes().to_vec(),
            TypeShape::Float(FloatFormat::F128),
        ),
    ] {
        let error = BincodeInteropCodec
            .decode_inline(&input, &shape, &DecodeOptions::default())
            .unwrap_err();
        assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);
    }

    let input = [1u8, 2];
    let error = BincodeInteropCodec
        .decode_inline(&input, &TypeShape::Bool, &DecodeOptions::default())
        .unwrap_err();
    assert_eq!(error.kind(), &DataErrorKind::TrailingData);
    let options = DecodeOptions {
        limits: DecodeLimits {
            allow_trailing_data: true,
            ..DecodeLimits::default()
        },
    };
    assert_eq!(
        BincodeInteropCodec
            .decode_inline(&input, &TypeShape::Bool, &options)
            .unwrap(),
        Value::Bool(true)
    );
}
