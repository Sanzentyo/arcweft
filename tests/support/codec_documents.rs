//! Shared inputs for readable documents. Each adapter inspects its own native
//! representation as well as round-tripping the typed Arcweft value.
use arcweft_data::{
    Bytes, BytesFormat, Codec, DecodeOptions, EncodeOptions, EnumRepr, EnumTagStyle, FieldShape,
    MapKind, Number, ShapeGraphBuilder, ShapeRef, TypeShape, Value, VariantShape,
};
use std::collections::BTreeMap;

pub(super) fn roundtrip(codec: &dyn Codec, shape: &TypeShape, value: &Value) -> Vec<u8> {
    let encoded = codec
        .encode_inline(value, shape, &EncodeOptions::default())
        .unwrap();
    let decoded = codec
        .decode_inline(&encoded, shape, &DecodeOptions::default())
        .unwrap();
    assert_eq!(&decoded, value);
    encoded
}

fn binary() -> TypeShape {
    TypeShape::Bytes {
        format: BytesFormat::Binary,
    }
}

pub(super) fn asset_shape() -> TypeShape {
    TypeShape::record(
        "Asset",
        [
            FieldShape::new("hash", "hash", binary()).with_bytes_format(BytesFormat::Hex),
            FieldShape::new("name", "name", TypeShape::String),
            FieldShape::new("tag", "tag", TypeShape::option(TypeShape::String)),
        ],
    )
}

pub(super) fn asset(codec: &dyn Codec, hash: &[u8], tag: Option<&str>) -> Vec<u8> {
    let value = Value::Record(BTreeMap::from([
        ("hash".to_owned(), Value::Bytes(Bytes::from(hash))),
        ("name".to_owned(), Value::String("hero".to_owned())),
        (
            "tag".to_owned(),
            Value::Option(tag.map(|text| Box::new(Value::String(text.to_owned())))),
        ),
    ]));
    roundtrip(codec, &asset_shape(), &value)
}

fn byte_record(bytes: TypeShape) -> TypeShape {
    TypeShape::record(
        "NamedValue",
        [FieldShape::new("byte_value", "byte-value", bytes).with_bytes_format(BytesFormat::Hex)],
    )
}

fn bytes() -> Value {
    Value::Bytes(Bytes::from([8_u8, 9].as_slice()))
}

fn named_value() -> Value {
    Value::Enum {
        variant: "named-value".to_owned(),
        payload: Some(Box::new(Value::Record(BTreeMap::from([(
            "byte-value".to_owned(),
            bytes(),
        )])))),
    }
}

pub(super) fn adjacent_payloads(codec: &dyn Codec) -> [Vec<u8>; 2] {
    let mut builder = ShapeGraphBuilder::new();
    let binary_bytes = builder.reserve();
    let base64_bytes = builder.reserve();
    let root = builder.reserve();
    builder.define(binary_bytes, binary()).unwrap();
    builder
        .define(
            base64_bytes,
            TypeShape::Bytes {
                format: BytesFormat::Base64,
            },
        )
        .unwrap();
    builder
        .define(
            root,
            TypeShape::Enum {
                name: "Adjacent".to_owned(),
                variants: vec![
                    VariantShape::unit("Payload", "one-value")
                        .with_payload(TypeShape::Ref(base64_bytes)),
                    VariantShape::unit("NamedValue", "named-value")
                        .with_payload(byte_record(TypeShape::Ref(binary_bytes))),
                ],
                tag: EnumTagStyle::Adjacent {
                    tag: "kind".to_owned(),
                    content: "body".to_owned(),
                },
                repr: None,
            },
        )
        .unwrap();
    let graph = builder.finish().unwrap();
    let shape = ShapeRef::Id(root);
    let direct = Value::Enum {
        variant: "one-value".to_owned(),
        payload: Some(Box::new(bytes())),
    };
    [direct, named_value()].map(|value| {
        let encoded = EncodeOptions::default()
            .encode_value(codec, &value, shape, &graph)
            .unwrap();
        let decoded = codec
            .decode_value(&encoded, shape, &graph, &DecodeOptions::default())
            .unwrap();
        assert_eq!(decoded, value);
        encoded
    })
}

pub(super) fn external_payload(codec: &dyn Codec) -> Vec<u8> {
    let shape = TypeShape::enumeration(
        "External",
        [
            VariantShape::unit("Payload", "renamed-payload").with_payload(TypeShape::Bytes {
                format: BytesFormat::Hex,
            }),
        ],
    );
    let value = Value::Enum {
        variant: "renamed-payload".to_owned(),
        payload: Some(Box::new(bytes())),
    };
    roundtrip(codec, &shape, &value)
}

pub(super) fn internal_payload(codec: &dyn Codec) -> Vec<u8> {
    let shape = TypeShape::Enum {
        name: "Internal".to_owned(),
        variants: vec![
            VariantShape::unit("NamedValue", "named-value").with_payload(byte_record(binary())),
        ],
        tag: EnumTagStyle::Internal {
            tag: "kind".to_owned(),
        },
        repr: None,
    };
    roundtrip(codec, &shape, &named_value())
}

pub(super) fn repr_case() -> (TypeShape, Value) {
    let shape = TypeShape::Enum {
        name: "SaveKind".to_owned(),
        variants: vec![
            VariantShape::unit("Full", "full").with_discriminant(1),
            VariantShape::unit("Quick", "quick").with_discriminant(2),
        ],
        tag: EnumTagStyle::External,
        repr: Some(EnumRepr::U8),
    };
    let value = Value::Enum {
        variant: "quick".to_owned(),
        payload: None,
    };
    (shape, value)
}

pub(super) fn ordered_string_map(codec: &dyn Codec) -> Vec<u8> {
    let shape = TypeShape::map(TypeShape::String, TypeShape::String, MapKind::Ordered);
    let value = Value::map(
        MapKind::Ordered,
        [("b", "bee"), ("a", "aye")].map(|(key, value)| {
            (
                Value::String(key.to_owned()),
                Value::String(value.to_owned()),
            )
        }),
    );
    roundtrip(codec, &shape, &value)
}

pub(super) fn nested_values(codec: &dyn Codec) {
    let shape = TypeShape::record(
        "TypedValues",
        [
            FieldShape::new("none", "none", TypeShape::option(TypeShape::Unit)),
            FieldShape::new("some_unit", "some_unit", TypeShape::option(TypeShape::Unit)),
            FieldShape::new("empty_tuple", "empty_tuple", TypeShape::Tuple(vec![])),
            FieldShape::new(
                "one_tuple",
                "one_tuple",
                TypeShape::Tuple(vec![TypeShape::Bool]),
            ),
            FieldShape::new(
                "ordered",
                "ordered",
                TypeShape::map(TypeShape::U8, TypeShape::String, MapKind::Ordered),
            ),
            FieldShape::new(
                "marker",
                "marker",
                TypeShape::record(
                    "MarkerLookingRecord",
                    [
                        FieldShape::new("$arcweft", "$arcweft", TypeShape::String),
                        FieldShape::new("present", "present", TypeShape::Bool),
                        FieldShape::new("value", "value", TypeShape::String),
                    ],
                ),
            ),
        ],
    );
    let value = Value::Record(BTreeMap::from([
        ("none".to_owned(), Value::Option(None)),
        (
            "some_unit".to_owned(),
            Value::Option(Some(Box::new(Value::Unit))),
        ),
        ("empty_tuple".to_owned(), Value::Tuple(vec![])),
        (
            "one_tuple".to_owned(),
            Value::Tuple(vec![Value::Bool(true)]),
        ),
        (
            "ordered".to_owned(),
            Value::map(
                MapKind::Ordered,
                [
                    (Value::Number(Number::U(2)), Value::String("two".to_owned())),
                    (Value::Number(Number::U(1)), Value::String("one".to_owned())),
                ],
            ),
        ),
        (
            "marker".to_owned(),
            Value::Record(BTreeMap::from([
                ("$arcweft".to_owned(), Value::String("option".to_owned())),
                ("present".to_owned(), Value::Bool(true)),
                ("value".to_owned(), Value::String("literal".to_owned())),
            ])),
        ),
    ]));

    roundtrip(codec, &shape, &value);
}
