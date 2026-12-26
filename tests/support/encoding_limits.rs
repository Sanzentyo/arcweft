//! The same escaped UTF-8 record exercises every codec's output budget.
use arcweft_data::{
    Codec, DataErrorKind, DecodeOptions, EncodeOptions, FieldShape, TypeShape, Value,
};
use std::collections::BTreeMap;

pub(super) fn record() -> (TypeShape, Value) {
    let shape = TypeShape::record(
        "Bounded",
        [FieldShape::new("text", "text", TypeShape::String)],
    );
    let value = Value::Record(BTreeMap::from([(
        "text".to_owned(),
        Value::String("\0\"\\\n蟹".to_owned()),
    )]));
    (shape, value)
}

pub(super) fn assert_bounded(codec: &dyn Codec, (shape, value): &(TypeShape, Value)) {
    for pretty in [false, true] {
        let options = EncodeOptions {
            pretty,
            ..EncodeOptions::default()
        };
        let bytes = codec.encode_inline(value, shape, &options).unwrap();
        let short_by_one = bytes
            .len()
            .checked_sub(1)
            .expect("record encodes to at least one byte");
        for maximum in [0, short_by_one] {
            let short = EncodeOptions {
                max_output_len: maximum,
                ..options.clone()
            };
            let error = codec.encode_inline(value, shape, &short).unwrap_err();
            assert_eq!(
                error.kind(),
                &DataErrorKind::LimitExceeded,
                "{} limit {maximum}: {error}",
                codec.id().as_str()
            );
        }
        let exact = EncodeOptions {
            max_output_len: bytes.len(),
            ..options
        };
        let accepted = codec.encode_inline(value, shape, &exact).unwrap();
        assert_eq!(accepted, bytes, "{}", codec.id().as_str());
        let decoded = codec
            .decode_inline(&accepted, shape, &DecodeOptions::default())
            .unwrap();
        assert_eq!(&decoded, value);
    }
}
