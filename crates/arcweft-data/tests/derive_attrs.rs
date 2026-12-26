#![cfg(feature = "derive")]

use arcweft_data::{
    ArcweftDecode, ArcweftEncode, ArcweftReflect, Bytes, BytesFormat, DataErrorKind, Decode,
    Encode, EnumRepr, EnumTagStyle, RawValue, Reflect, TypeShape, Value, decode_with_shape,
    encode_with_shape,
};

#[derive(Debug, Default, PartialEq, ArcweftEncode, ArcweftDecode, ArcweftReflect)]
#[arcweft(rename_all = "kebab-case", deny_unknown_fields)]
struct PlayerSave {
    schema_version: u32,
    #[arcweft(rename = "player")]
    player_id: String,
    #[arcweft(default)]
    flags: Vec<String>,
    #[arcweft(skip)]
    cache: String,
    #[arcweft(bytes = "hex")]
    screenshot_hash: Bytes,
}

#[derive(Debug, PartialEq, ArcweftEncode, ArcweftDecode, ArcweftReflect)]
#[arcweft(repr = "u8", rename_all = "snake_case")]
enum SaveKind {
    Full = 1,
    Quick = 2,
}

#[derive(Debug, PartialEq, ArcweftEncode, ArcweftDecode, ArcweftReflect)]
#[arcweft(rename_all = "snake_case", tag = "kind", content = "value")]
enum AdjacentEvent {
    Started,
    LineShown { line_id: String, speaker: String },
    Score(u32),
}

#[derive(Debug, PartialEq, ArcweftEncode, ArcweftDecode, ArcweftReflect)]
#[arcweft(rename_all = "snake_case", tag = "kind")]
enum InternalEvent {
    Started,
    LineShown { line_id: String },
}

#[derive(Debug, PartialEq, ArcweftEncode, ArcweftDecode, ArcweftReflect)]
#[arcweft(rename_all = "snake_case")]
enum ExternalEvent {
    Started,
}

#[test]
fn struct_attrs_drive_wire_names_defaults_skip_bytes_shape_and_unknown_policy() {
    let save = PlayerSave {
        schema_version: 7,
        player_id: "alice".to_owned(),
        flags: vec!["intro".to_owned()],
        cache: "local".to_owned(),
        screenshot_hash: Bytes::from([1_u8, 2, 3].as_slice()),
    };

    let encoded = save.encode().expect("encode");
    let Value::Record(record) = &encoded else {
        panic!("expected record");
    };
    assert!(record.contains_key("schema-version"));
    assert!(record.contains_key("player"));
    assert!(record.contains_key("flags"));
    assert!(record.contains_key("screenshot-hash"));
    assert!(!record.contains_key("cache"));

    let mut missing_default = record.clone();
    missing_default.remove("flags");
    let decoded = PlayerSave::decode(&Value::Record(missing_default)).expect("decode");
    assert_eq!(decoded.flags, Vec::<String>::new());
    assert_eq!(decoded.cache, String::new());

    let mut with_unknown = record.clone();
    with_unknown.insert("extra".to_owned(), Value::Bool(true));
    let error = PlayerSave::decode(&Value::Record(with_unknown)).expect_err("unknown field");
    assert_eq!(error.kind(), &DataErrorKind::UnknownField);

    let TypeShape::Record { fields, policy, .. } = PlayerSave::shape() else {
        panic!("expected record shape");
    };
    assert!(policy.deny_unknown_fields);
    let screenshot = fields
        .iter()
        .find(|field| field.rust_name == "screenshot_hash")
        .expect("screenshot shape");
    assert_eq!(screenshot.wire_name, "screenshot-hash");
    assert_eq!(screenshot.bytes_format, Some(BytesFormat::Hex));
    let cache = fields
        .iter()
        .find(|field| field.rust_name == "cache")
        .expect("cache shape");
    assert!(cache.skip);
}

#[test]
fn repr_enum_preserves_typed_value_and_codec_applies_discriminants() {
    let encoded = SaveKind::Full.encode().expect("encode");
    assert_eq!(
        encoded,
        Value::Enum {
            variant: "full".to_owned(),
            payload: None
        }
    );
    assert_eq!(
        encode_with_shape(&encoded, &SaveKind::shape()).unwrap(),
        RawValue::Unsigned(1)
    );
    assert_eq!(
        SaveKind::decode(&decode_with_shape(&RawValue::Unsigned(2), &SaveKind::shape()).unwrap())
            .expect("decode"),
        SaveKind::Quick
    );

    let TypeShape::Enum { variants, repr, .. } = SaveKind::shape() else {
        panic!("expected enum shape");
    };
    assert_eq!(repr, Some(EnumRepr::U8));
    assert_eq!(variants[0].wire_name, "full");
    assert_eq!(variants[0].discriminant, Some(1));
    assert_eq!(variants[1].discriminant, Some(2));
}

#[test]
fn adjacent_tagged_enum_round_trips_named_unit_and_newtype_variants() {
    let event = AdjacentEvent::LineShown {
        line_id: "l001".to_owned(),
        speaker: "alice".to_owned(),
    };
    let encoded = event.encode().expect("encode");
    assert_eq!(AdjacentEvent::decode(&encoded).expect("decode"), event);

    let Value::Enum { variant, payload } = &encoded else {
        panic!("expected typed enum");
    };
    assert_eq!(variant, "line_shown");
    assert!(matches!(payload.as_deref(), Some(Value::Record(_))));
    let raw = encode_with_shape(&encoded, &AdjacentEvent::shape()).unwrap();
    let RawValue::Map(fields) = &raw else {
        panic!("tagged wire map")
    };
    assert!(
        fields
            .iter()
            .any(|(key, value)| key == &RawValue::String("kind".to_owned())
                && value == &RawValue::String("line_shown".to_owned()))
    );
    assert!(
        fields
            .iter()
            .any(|(key, value)| key == &RawValue::String("value".to_owned())
                && matches!(value, RawValue::Map(_)))
    );
    assert_eq!(
        AdjacentEvent::decode(&decode_with_shape(&raw, &AdjacentEvent::shape()).unwrap()).unwrap(),
        event
    );

    let score = AdjacentEvent::Score(42);
    assert_eq!(
        AdjacentEvent::decode(&score.encode().expect("encode")).expect("decode"),
        score
    );

    let started = AdjacentEvent::Started;
    assert_eq!(
        AdjacentEvent::decode(&started.encode().expect("encode")).expect("decode"),
        started
    );

    let TypeShape::Enum { tag, .. } = AdjacentEvent::shape() else {
        panic!("expected enum shape");
    };
    assert_eq!(
        tag,
        EnumTagStyle::Adjacent {
            tag: "kind".to_owned(),
            content: "value".to_owned()
        }
    );
}

#[test]
fn external_unit_variant_rejects_unexpected_payload() {
    let error = ExternalEvent::decode(&Value::Enum {
        variant: "started".to_owned(),
        payload: Some(Box::new(Value::Bool(true))),
    })
    .expect_err("payload should be rejected");

    assert_eq!(error.kind(), &DataErrorKind::UnknownField);
}

#[test]
fn internal_tagged_enum_keeps_payload_typed_until_codec_projection() {
    let event = InternalEvent::LineShown {
        line_id: "l002".to_owned(),
    };
    let encoded = event.encode().expect("encode");
    assert_eq!(InternalEvent::decode(&encoded).expect("decode"), event);

    let raw = encode_with_shape(&encoded, &InternalEvent::shape()).unwrap();
    let RawValue::Map(record) = &raw else {
        panic!("expected tagged wire record");
    };
    assert!(record.contains(&(
        RawValue::String("kind".to_owned()),
        RawValue::String("line_shown".to_owned())
    )));
    assert!(record.contains(&(
        RawValue::String("line_id".to_owned()),
        RawValue::String("l002".to_owned())
    )));
    assert_eq!(record.len(), 2);
    assert_eq!(
        InternalEvent::decode(&decode_with_shape(&raw, &InternalEvent::shape()).unwrap()).unwrap(),
        event
    );
    let unit = Value::Enum {
        variant: "started".to_owned(),
        payload: None,
    };
    assert_eq!(
        InternalEvent::decode(&unit).expect("unit decode"),
        InternalEvent::Started
    );

    let TypeShape::Enum { tag, .. } = InternalEvent::shape() else {
        panic!("expected enum shape");
    };
    assert_eq!(
        tag,
        EnumTagStyle::Internal {
            tag: "kind".to_owned()
        }
    );
}

#[test]
fn bare_bytes_selects_binary_storage() {
    #[derive(ArcweftReflect, ArcweftEncode)]
    struct Asset {
        #[arcweft(bytes)]
        blob: Bytes,
    }

    let TypeShape::Record { fields, .. } = Asset::shape() else {
        panic!("expected an asset record");
    };
    assert_eq!(fields[0].bytes_format, Some(BytesFormat::Binary));
    let blob = Bytes::from([0_u8, 255].as_slice());
    let encoded = Asset { blob: blob.clone() }.encode().unwrap();
    assert_eq!(
        encoded,
        Value::Record([("blob".to_owned(), Value::Bytes(blob))].into())
    );
}

#[test]
fn a_default_factory_fills_missing_fields_and_preserves_explicit_values() {
    fn default_name() -> String {
        "system".to_owned()
    }

    #[derive(ArcweftDecode)]
    struct Config {
        #[arcweft(default = "default_name")]
        name: String,
    }

    let missing = Config::decode(&Value::Record(std::collections::BTreeMap::new())).unwrap();
    assert_eq!(missing.name, "system");
    let present = Config::decode(&Value::Record(
        [("name".to_owned(), Value::String("player".to_owned()))].into(),
    ))
    .unwrap();
    assert_eq!(present.name, "player");
}

#[test]
fn skipped_type_parameters_need_no_codec_and_reflected_fields_keep_their_type() {
    use arcweft_data::Number;
    use std::marker::PhantomData;

    struct Marker;

    #[derive(ArcweftEncode, ArcweftDecode)]
    struct SkippedMarker<T> {
        id: u32,
        #[arcweft(skip)]
        marker: PhantomData<T>,
    }

    #[derive(ArcweftReflect, ArcweftEncode)]
    struct GenericShape<T> {
        value: T,
    }

    let encoded = SkippedMarker::<Marker> {
        id: 7,
        marker: PhantomData,
    }
    .encode()
    .unwrap();
    assert_eq!(
        encoded,
        Value::Record([("id".to_owned(), Value::Number(Number::U(7)))].into())
    );
    assert_eq!(SkippedMarker::<Marker>::decode(&encoded).unwrap().id, 7);

    let TypeShape::Record { fields, .. } = GenericShape::<u32>::shape() else {
        panic!("expected a generic record");
    };
    assert_eq!(fields[0].rust_name, "value");
    assert_eq!(fields[0].shape, u32::shape());
}
