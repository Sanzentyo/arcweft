//! Runtime format selection. The same codec owns both directions.
use arcweft_codec_avro::{
    codec::AvroCodec,
    container::{AvroDatum, DatumWriter, ObjectContainer},
};
use arcweft_data::{
    BytesFormat, Codec, DataError, DataErrorKind, DataFormat, DecodeOptions, EncodeBuffer,
    EncodeOptions, FieldShape, FormatId, RecordPolicy, ShapeAccess, ShapeRef, TypeShape, Value,
};

pub(crate) fn codec(format: DataFormat) -> &'static dyn Codec {
    match format {
        DataFormat::Json => &arcweft_codec_json::JsonCodec,
        DataFormat::Toml => &arcweft_codec_toml::TomlCodec,
        DataFormat::Yaml => &arcweft_codec_yaml::YamlCodec,
        DataFormat::MessagePack => &arcweft_codec_msgpack::MessagePackCodec,
        DataFormat::Cbor => &arcweft_codec_cbor::CborCodec,
        DataFormat::Avro => &AvroEnvelope,
        DataFormat::Csv => &arcweft_codec_csv::CsvCodec,
        DataFormat::ArrowIpc => &arcweft_codec_arrow::ArrowIpcCodec,
        DataFormat::Parquet => &arcweft_codec_arrow::ParquetCodec,
        DataFormat::ArcweftBinary => &arcweft_codec_binary::ArcweftBinaryCodec,
    }
}

// The runtime's schema-free Avro entry point carries the typed JSON bytes in
// a fixed record. Schema-directed clients use AvroCodec directly.
struct AvroEnvelope;

const AVRO_ENVELOPE_SCHEMA: &str =
    r#"{"type":"record","name":"ArcweftDataEnvelope","fields":[{"name":"json","type":"bytes"}]}"#;

struct JsonEnvelope<'a>(&'a [u8]);
impl AvroDatum for JsonEnvelope<'_> {
    fn write_avro(&self, writer: DatumWriter<'_>) -> arcweft_data::Result<()> {
        writer.record(|record| record.field("json", |writer| writer.bytes(self.0)))
    }
}

impl Codec for AvroEnvelope {
    fn id(&self) -> FormatId {
        FormatId::new(DataFormat::Avro.id())
    }
    fn media_types(&self) -> &'static [&'static str] {
        DataFormat::Avro.media_types()
    }

    fn encode_to(
        &self,
        value: &Value,
        shape: ShapeRef<'_>,
        access: &dyn ShapeAccess,
        options: &EncodeOptions,
        output: &mut EncodeBuffer,
    ) -> arcweft_data::Result<()> {
        let json = options.encode_value(&arcweft_codec_json::JsonCodec, value, shape, access)?;
        let container = ObjectContainer::new(AVRO_ENVELOPE_SCHEMA)?;
        container.encode_to(|| std::iter::once(JsonEnvelope(&json)), output)
    }

    fn decode_value(
        &self,
        input: &[u8],
        shape: ShapeRef<'_>,
        access: &dyn ShapeAccess,
        options: &DecodeOptions,
    ) -> arcweft_data::Result<Value> {
        let envelope_shape = TypeShape::Record {
            name: "ArcweftDataEnvelope".to_owned(),
            fields: vec![FieldShape::new(
                "json",
                "json",
                TypeShape::Bytes {
                    format: BytesFormat::Binary,
                },
            )],
            policy: RecordPolicy::default(),
        };
        let codec = AvroCodec::new(AVRO_ENVELOPE_SCHEMA)?;
        let envelope =
            codec.decode_value(input, ShapeRef::Inline(&envelope_shape), access, options)?;
        let Value::Record(mut fields) = envelope else {
            return Err(DataError::invalid_type(
                "Avro data envelope record",
                envelope.type_name(),
            ));
        };
        let Some(Value::Bytes(json)) = fields.remove("json") else {
            return Err(DataError::new(
                DataErrorKind::MissingField,
                "Avro data envelope is missing json bytes",
            ));
        };
        arcweft_codec_json::JsonCodec.decode_value(json.as_slice(), shape, access, options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_data::{FloatBits, Number};
    use std::collections::BTreeMap;

    #[test]
    fn untyped_text_exports_also_reject_non_finite_floats() {
        for format in arcweft_data::FloatFormat::ALL {
            for name in ["nan", "infinity", "neg_infinity"] {
                let bits = FloatBits::constant(format, name).unwrap();
                let value = Value::Number(Number::from(bits));
                let encoding = BytesFormat::Base64;
                for error in [
                    arcweft_codec_json::to_json_value(&value, encoding).unwrap_err(),
                    arcweft_codec_toml::to_toml(&value, encoding).unwrap_err(),
                    arcweft_codec_yaml::to_yaml(&value, encoding).unwrap_err(),
                ] {
                    assert_eq!(
                        error.kind(),
                        &DataErrorKind::InvalidEncoding,
                        "{format}.{name}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_data_format_preserves_float_bits_including_subnormals_and_signed_zero() {
        // Adjacent values at 1 and the widest finite exponents expose
        // accidental conversions to a narrower or same-size float format.
        let cases = [
            [0x8000, 1, 0x03ff, 0x0400, 0x2e66, 0x3c01, 0x7bff, 0xfbff].map(FloatBits::F16),
            [0x8000, 1, 0x007f, 0x0080, 0x3dcd, 0x3f81, 0x7f7f, 0xff7f].map(FloatBits::BF16),
            [
                0x8000_0000,
                1,
                0x7f_ffff,
                0x80_0000,
                0.1_f32.to_bits(),
                0x3f80_0001,
                f32::MAX.to_bits(),
                f32::MIN.to_bits(),
            ]
            .map(FloatBits::F32),
            [
                1 << 63,
                1,
                (1 << 52) - 1,
                1 << 52,
                0.1_f64.to_bits(),
                1.0_f64.to_bits() + 1,
                f64::MAX.to_bits(),
                f64::MIN.to_bits(),
            ]
            .map(FloatBits::F64),
            [
                1 << 127,
                1,
                (1 << 112) - 1,
                1 << 112,
                arcweft_data::parse_f128("0.1").unwrap().to_bits(),
                (0x3fff << 112) | 1,
                (0x7fff << 112) - 1,
                (0xffff << 112) - 1,
            ]
            .map(FloatBits::F128),
        ];
        let fields = cases
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, bits)| (format!("{}_{}", bits.format(), i), bits))
            .collect::<BTreeMap<_, _>>();
        let row = TypeShape::record(
            "Numbers",
            fields
                .iter()
                .map(|(name, bits)| FieldShape::new(name, name, TypeShape::Float(bits.format()))),
        );
        for format in DataFormat::ALL {
            let codec = codec(format);
            assert_eq!(codec.id().as_str(), format.id());
            assert_eq!(codec.media_types(), format.media_types());
            let rows = matches!(
                format,
                DataFormat::Csv | DataFormat::ArrowIpc | DataFormat::Parquet
            );
            let record = Value::Record(
                fields
                    .iter()
                    .map(|(name, bits)| (name.clone(), Value::Number(Number::from(*bits))))
                    .collect(),
            );
            let (shape, value) = if rows {
                (TypeShape::seq(row.clone()), Value::Seq(vec![record]))
            } else {
                (row.clone(), record)
            };
            let encoded = codec
                .encode_inline(&value, &shape, &EncodeOptions::default())
                .unwrap_or_else(|e| panic!("{format:?} encode {e}"));
            let decoded = codec
                .decode_inline(&encoded, &shape, &DecodeOptions::default())
                .unwrap_or_else(|e| panic!("{format:?} decode {e}"));
            let restored = match &decoded {
                Value::Seq(values) if rows && values.len() == 1 => &values[0],
                row => row,
            };
            let Value::Record(values) = restored else {
                panic!("{format:?} expected record")
            };
            for (name, bits) in &fields {
                let Some(Value::Number(value)) = values.get(name) else {
                    panic!("{format:?} {name} lost its width")
                };
                assert_eq!(value.float_bits(), Some(*bits), "{format:?} {name}");
            }
        }
    }
}
