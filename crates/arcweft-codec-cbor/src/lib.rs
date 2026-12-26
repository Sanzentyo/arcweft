#![forbid(unsafe_code)]

use std::io::Cursor;

use arcweft_data::{
    Codec, DataError, DataErrorKind, DecodeBudget, DecodeOptions, EncodeOptions, FormatId,
    RawValue, Result, ShapeAccess, ShapeRef, Value, decode_with_shape_ref, encode_with_shape_ref,
};
use ciborium::Value as CborValue;
use ciborium::value::Integer as CborInteger;
use ciborium_io::Read as CborRead;
use ciborium_ll::{Decoder as CborDecoder, Header as CborHeader};

#[derive(Clone, Copy, Debug, Default)]
pub struct CborCodec;

impl Codec for CborCodec {
    fn id(&self) -> FormatId {
        FormatId::new(arcweft_data::DataFormat::Cbor.id())
    }

    fn media_types(&self) -> &'static [&'static str] {
        arcweft_data::DataFormat::Cbor.media_types()
    }

    fn file_extensions(&self) -> &'static [&'static str] {
        &["cbor"]
    }

    fn encode_to(
        &self,
        value: &Value,
        shape: ShapeRef<'_>,
        access: &dyn ShapeAccess,
        _options: &EncodeOptions,
        output: &mut arcweft_data::EncodeBuffer,
    ) -> Result<()> {
        let raw = encode_with_shape_ref(value, shape, access)?.into_tagged_options();
        let cbor = raw_to_cbor(raw)?;
        ciborium::into_writer(&cbor, output)
            .map_err(|error| DataError::new(DataErrorKind::InvalidEncoding, error.to_string()))
    }

    fn decode_value(
        &self,
        input: &[u8],
        shape: ShapeRef<'_>,
        access: &dyn ShapeAccess,
        options: &DecodeOptions,
    ) -> Result<Value> {
        let mut budget = DecodeBudget::new(input.len(), &options.limits)?;
        let mut decoder = CborDecoder::from(Cursor::new(input));
        let raw = read_cbor_raw(&mut decoder, &mut budget)?;
        if decoder.offset() != input.len() {
            return Err(DataError::new(
                DataErrorKind::TrailingData,
                "trailing CBOR bytes",
            ));
        }
        let value = decode_with_shape_ref(&raw, shape, access)?;
        options.limits.validate(&value)?;
        Ok(value)
    }
}

// Arcweft data uses a tagged 16-byte little-endian payload. A byte
// string without this tag is always ordinary binary data.
const BINARY128_TAG: u64 = 60000;

fn raw_to_cbor(raw: RawValue) -> Result<CborValue> {
    Ok(match raw {
        RawValue::Null => CborValue::Null,
        RawValue::Bool(value) => CborValue::Bool(value),
        RawValue::Signed(value) => CborValue::Integer(
            CborInteger::try_from(value).map_err(|_| integer_range_error("signed integer"))?,
        ),
        RawValue::Unsigned(value) => CborValue::Integer(
            CborInteger::try_from(value).map_err(|_| integer_range_error("unsigned integer"))?,
        ),
        RawValue::F16(value) => CborValue::Float(f64::from(value)),
        RawValue::BF16(value) => CborValue::Float(value.to_f64()),
        RawValue::F128(value) => CborValue::Tag(
            BINARY128_TAG,
            Box::new(CborValue::Bytes(value.to_le_bytes().to_vec())),
        ),
        RawValue::F32(value) => CborValue::Float(f64::from(value)),
        RawValue::F64(value) => CborValue::Float(value),
        RawValue::String(value) => CborValue::Text(value),
        RawValue::Bytes(value) => CborValue::Bytes(value),
        RawValue::Seq(values) => CborValue::Array(
            values
                .into_iter()
                .enumerate()
                .map(|(index, value)| raw_to_cbor(value).map_err(|error| error.at_index(index)))
                .collect::<Result<Vec<_>>>()?,
        ),
        RawValue::Map(entries) => CborValue::Map(
            entries
                .into_iter()
                .map(|(key, value)| {
                    let key = raw_to_cbor(key)?;
                    let value = raw_to_cbor(value)?;
                    Ok((key, value))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        RawValue::Option(_) => {
            return Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                "CBOR option value was not lowered to its tagged map",
            ));
        }
    })
}

fn read_cbor_raw<R: CborRead>(
    decoder: &mut CborDecoder<R>,
    budget: &mut DecodeBudget<'_>,
) -> Result<RawValue>
where
    R::Error: std::fmt::Debug,
{
    budget.enter_node()?;
    let result = read_cbor_raw_inner(decoder, budget);
    budget.exit_node();
    result
}

fn read_cbor_raw_inner<R: CborRead>(
    decoder: &mut CborDecoder<R>,
    budget: &mut DecodeBudget<'_>,
) -> Result<RawValue>
where
    R::Error: std::fmt::Debug,
{
    Ok(match decoder.pull().map_err(cbor_error)? {
        CborHeader::Positive(value) => RawValue::Unsigned(u128::from(value)),
        CborHeader::Negative(value) => RawValue::Signed(i128::from(value) ^ !0),
        CborHeader::Float(value) => RawValue::F64(value),
        CborHeader::Simple(20) => RawValue::Bool(false),
        CborHeader::Simple(21) => RawValue::Bool(true),
        CborHeader::Simple(22) => RawValue::Null,
        CborHeader::Simple(other) => {
            return Err(DataError::unsupported(format!(
                "CBOR simple value {other} is not supported by Arcweft data"
            )));
        }
        CborHeader::Bytes(len) => read_cbor_bytes(decoder, budget, len)?,
        CborHeader::Text(len) => read_cbor_text(decoder, budget, len)?,
        CborHeader::Array(len) => read_cbor_seq(decoder, budget, len)?,
        CborHeader::Map(len) => read_cbor_map(decoder, budget, len)?,
        CborHeader::Tag(BINARY128_TAG) => {
            if !matches!(
                decoder.pull().map_err(cbor_error)?,
                CborHeader::Bytes(Some(16))
            ) {
                return Err(DataError::new(
                    DataErrorKind::InvalidEncoding,
                    "expected 16 bytes for CBOR f128",
                ));
            }
            budget.bytes_len(16)?;
            let mut bytes = [0; 16];
            CborRead::read_exact(decoder, &mut bytes).map_err(cbor_error)?;
            RawValue::F128(arcweft_data::F128::from_le_bytes(bytes))
        }
        CborHeader::Tag(_) => {
            return Err(DataError::unsupported("unknown Arcweft CBOR tag"));
        }
        CborHeader::Break => {
            return Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                "unexpected CBOR break marker",
            ));
        }
    })
}

fn read_cbor_bytes<R: CborRead>(
    decoder: &mut CborDecoder<R>,
    budget: &DecodeBudget<'_>,
    len: Option<usize>,
) -> Result<RawValue>
where
    R::Error: std::fmt::Debug,
{
    if let Some(len) = len {
        budget.bytes_len(len)?;
        let mut bytes = vec![0; len];
        CborRead::read_exact(decoder, &mut bytes).map_err(cbor_error)?;
        Ok(RawValue::Bytes(bytes))
    } else {
        let mut out = Vec::new();
        let mut segments = decoder.bytes(None);
        let mut buffer = [0_u8; 4096];
        while let Some(mut segment) = segments.pull().map_err(cbor_error)? {
            while let Some(chunk) = segment.pull(&mut buffer).map_err(cbor_error)? {
                budget.bytes_len(out.len().saturating_add(chunk.len()))?;
                out.extend_from_slice(chunk);
            }
        }
        Ok(RawValue::Bytes(out))
    }
}

fn read_cbor_text<R: CborRead>(
    decoder: &mut CborDecoder<R>,
    budget: &DecodeBudget<'_>,
    len: Option<usize>,
) -> Result<RawValue>
where
    R::Error: std::fmt::Debug,
{
    if let Some(len) = len {
        budget.string_len(len)?;
        let mut bytes = vec![0; len];
        CborRead::read_exact(decoder, &mut bytes).map_err(cbor_error)?;
        String::from_utf8(bytes)
            .map(RawValue::String)
            .map_err(|error| DataError::new(DataErrorKind::InvalidEncoding, error.to_string()))
    } else {
        let mut out = String::new();
        let mut segments = decoder.text(None);
        let mut buffer = [0_u8; 4096];
        while let Some(mut segment) = segments.pull().map_err(cbor_error)? {
            while let Some(chunk) = segment.pull(&mut buffer).map_err(cbor_error)? {
                budget.string_len(out.len().saturating_add(chunk.len()))?;
                out.push_str(chunk);
            }
        }
        Ok(RawValue::String(out))
    }
}

fn read_cbor_seq<R: CborRead>(
    decoder: &mut CborDecoder<R>,
    budget: &mut DecodeBudget<'_>,
    len: Option<usize>,
) -> Result<RawValue>
where
    R::Error: std::fmt::Debug,
{
    let values = if let Some(len) = len {
        budget.sequence_len(len)?;
        (0..len)
            .map(|index| read_cbor_raw(decoder, budget).map_err(|error| error.at_index(index)))
            .collect::<Result<Vec<_>>>()?
    } else {
        let mut values = Vec::new();
        loop {
            let header = decoder.pull().map_err(cbor_error)?;
            if matches!(header, CborHeader::Break) {
                break;
            }
            decoder.push(header);
            budget.sequence_item(values.len().saturating_add(1))?;
            let index = values.len();
            values.push(read_cbor_raw(decoder, budget).map_err(|error| error.at_index(index))?);
        }
        values
    };
    Ok(RawValue::Seq(values))
}

fn read_cbor_map<R: CborRead>(
    decoder: &mut CborDecoder<R>,
    budget: &mut DecodeBudget<'_>,
    len: Option<usize>,
) -> Result<RawValue>
where
    R::Error: std::fmt::Debug,
{
    let entries = if let Some(len) = len {
        budget.map_len(len)?;
        (0..len)
            .map(|_| {
                let key = read_cbor_raw(decoder, budget)?;
                let value = read_cbor_raw(decoder, budget)?;
                Ok((key, value))
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        let mut entries = Vec::new();
        loop {
            let header = decoder.pull().map_err(cbor_error)?;
            if matches!(header, CborHeader::Break) {
                break;
            }
            decoder.push(header);
            budget.map_item(entries.len().saturating_add(1))?;
            let key = read_cbor_raw(decoder, budget)?;
            let value = read_cbor_raw(decoder, budget)?;
            entries.push((key, value));
        }
        entries
    };
    Ok(RawValue::Map(entries))
}

fn integer_range_error(label: &str) -> DataError {
    DataError::new(
        DataErrorKind::NumberOutOfRange,
        format!("{label} is outside Arcweft CBOR integer range"),
    )
}

fn cbor_error(error: impl std::fmt::Debug) -> DataError {
    DataError::new(DataErrorKind::InvalidEncoding, format!("{error:?}"))
}
