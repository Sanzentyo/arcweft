#![forbid(unsafe_code)]

use arcweft_data::{
    CodecRegistry, DataError, DataErrorKind, DataPath, DecodeOptions, EmptyShapeAccess,
    PathSegment, Result, ShapeRef, TypeShape, Value, encode_with_shape,
};
use serde::{Serialize, de::DeserializeOwned};

const MAGIC: &[u8; 8] = b"AWFS\0\0\0\x01";
const HEADER_LEN: usize = MAGIC.len() + 4 + 4 + 4 + 32 + 4;
pub const TYPED_JSON_CODEC_ID: &str = "json";

mod encoding;

pub use encoding::SaveEnvelopeLimits;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SaveDecodeOptions {
    pub envelope: SaveEnvelopeLimits,
    pub allow_trailing_data: bool,
    pub codec: DecodeOptions,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SaveSchemaId(String);

impl SaveSchemaId {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SaveEnvelope<Schema = SaveSchemaId, Codec = String, Payload = Vec<u8>> {
    pub schema_id: Schema,
    pub schema_version: u32,
    pub codec_id: Codec,
    pub payload_checksum: [u8; 32],
    pub payload: Payload,
}

impl SaveEnvelope {
    #[must_use]
    pub fn new(
        schema_id: SaveSchemaId,
        schema_version: u32,
        codec_id: impl Into<String>,
        payload: Vec<u8>,
    ) -> Self {
        let payload_checksum = *blake3::hash(&payload).as_bytes();
        Self {
            schema_id,
            schema_version,
            codec_id: codec_id.into(),
            payload_checksum,
            payload,
        }
    }

    pub fn decode_bytes(input: &[u8], options: &SaveDecodeOptions) -> Result<Self> {
        let envelope = SaveEnvelope::decode_borrowed(input, options)?;
        Ok(Self {
            schema_id: SaveSchemaId::new(envelope.schema_id),
            schema_version: envelope.schema_version,
            codec_id: envelope.codec_id.to_owned(),
            payload_checksum: envelope.payload_checksum,
            payload: envelope.payload.to_vec(),
        })
    }
}

impl<'a> SaveEnvelope<&'a str, &'a str, &'a [u8]> {
    /// One envelope grammar validates the complete borrowed input before any
    /// owning header/payload projection or typed payload construction.
    fn decode_borrowed(input: &'a [u8], options: &SaveDecodeOptions) -> Result<Self> {
        if u64::try_from(input.len()).is_ok_and(|len| len > options.envelope.max_envelope_bytes) {
            return Err(DataError::limit(format!(
                "save envelope length {} exceeds {}",
                input.len(),
                options.envelope.max_envelope_bytes
            )));
        }
        let mut cursor = Cursor::new(input);
        cursor.expect(MAGIC)?;
        let schema_len =
            cursor.bounded_len("schema id", u64::from(options.envelope.max_schema_id_bytes))?;
        let codec_len =
            cursor.bounded_len("codec id", u64::from(options.envelope.max_codec_id_bytes))?;
        let payload_len = cursor.bounded_len("payload", options.envelope.max_payload_bytes)?;
        let checksum = cursor.array::<32>()?;
        let schema_version = cursor.u32()?;
        let schema_id = std::str::from_utf8(cursor.bytes(schema_len)?)
            .map_err(|error| DataError::new(DataErrorKind::InvalidEncoding, error.to_string()))?;
        let codec_id = std::str::from_utf8(cursor.bytes(codec_len)?)
            .map_err(|error| DataError::new(DataErrorKind::InvalidEncoding, error.to_string()))?;
        let payload = cursor.bytes(payload_len)?;
        if *blake3::hash(payload).as_bytes() != checksum {
            return Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                "save payload checksum mismatch",
            ));
        }
        cursor.finish(options.allow_trailing_data)?;
        Ok(Self {
            schema_id,
            schema_version,
            codec_id,
            payload_checksum: checksum,
            payload,
        })
    }
}

pub trait SaveMigration {
    fn schema_id(&self) -> &SaveSchemaId;

    fn current_version(&self) -> u32;

    fn migrate(&self, from_version: u32, value: Value) -> Result<Value>;
}

pub trait SaveMigrationStep {
    fn schema_id(&self) -> &SaveSchemaId;

    fn source_version(&self) -> u32;

    fn target_version(&self) -> u32;

    fn migrate(&self, value: Value) -> Result<Value>;
}

pub struct SaveMigrationChain<'a> {
    schema_id: SaveSchemaId,
    current_version: u32,
    steps: Vec<&'a dyn SaveMigrationStep>,
}

impl<'a> SaveMigrationChain<'a> {
    pub fn new(
        schema_id: SaveSchemaId,
        current_version: u32,
        steps: impl IntoIterator<Item = &'a dyn SaveMigrationStep>,
    ) -> Result<Self> {
        let steps = steps.into_iter().collect::<Vec<_>>();
        validate_migration_steps(&schema_id, current_version, &steps)?;
        Ok(Self {
            schema_id,
            current_version,
            steps,
        })
    }

    fn step_from(&self, version: u32) -> Result<&dyn SaveMigrationStep> {
        self.steps
            .iter()
            .copied()
            .find(|step| step.source_version() == version)
            .ok_or_else(|| {
                DataError::new(
                    DataErrorKind::InvalidEncoding,
                    format!(
                        "save migration chain has no step from version {version} to {}",
                        self.current_version
                    ),
                )
            })
    }
}

impl SaveMigration for SaveMigrationChain<'_> {
    fn schema_id(&self) -> &SaveSchemaId {
        &self.schema_id
    }

    fn current_version(&self) -> u32 {
        self.current_version
    }

    fn migrate(&self, from_version: u32, mut value: Value) -> Result<Value> {
        let mut version = from_version;
        while version < self.current_version {
            let step = self.step_from(version)?;
            value = step.migrate(value).map_err(|error| {
                error.at_field(format!(
                    "migration_{}_to_{}",
                    step.source_version(),
                    step.target_version()
                ))
            })?;
            version = step.target_version();
        }
        if version == self.current_version {
            Ok(value)
        } else {
            Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                format!(
                    "save migration chain overshot version {version}; expected {}",
                    self.current_version
                ),
            ))
        }
    }
}

fn validate_migration_steps(
    schema_id: &SaveSchemaId,
    current_version: u32,
    steps: &[&dyn SaveMigrationStep],
) -> Result<()> {
    steps.iter().try_for_each(|step| {
        if step.schema_id() != schema_id {
            return Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                format!(
                    "save migration step schema id `{}` does not match expected `{}`",
                    step.schema_id().as_str(),
                    schema_id.as_str()
                ),
            ));
        }
        if step.source_version() >= step.target_version() {
            return Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                format!(
                    "save migration step must advance versions: {} -> {}",
                    step.source_version(),
                    step.target_version()
                ),
            ));
        }
        if step.target_version() > current_version {
            return Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                format!(
                    "save migration step target {} exceeds current version {}",
                    step.target_version(),
                    current_version
                ),
            ));
        }
        if steps
            .iter()
            .filter(|other| other.source_version() == step.source_version())
            .count()
            > 1
        {
            return Err(DataError::new(
                DataErrorKind::DuplicateField,
                format!(
                    "duplicate save migration step from version {}",
                    step.source_version()
                ),
            ));
        }
        Ok(())
    })
}

/// Encodes under the default envelope limits, admitting the borrowed header
/// before invoking the codec or allocating its bounded output.
pub fn encode_save(
    value: &Value,
    shape: &TypeShape,
    schema_id: &SaveSchemaId,
    schema_version: u32,
    codec_id: &str,
    registry: &CodecRegistry,
) -> Result<Vec<u8>> {
    let codec = registry.by_id(codec_id)?;
    SaveEnvelopeLimits::default().encode_value(
        value,
        shape,
        schema_id,
        schema_version,
        codec.as_ref(),
    )
}

pub fn decode_save(
    input: &[u8],
    shape: &TypeShape,
    expected_schema_id: &SaveSchemaId,
    current_schema_version: u32,
    registry: &CodecRegistry,
    options: &SaveDecodeOptions,
    migration: Option<&dyn SaveMigration>,
) -> Result<Value> {
    let envelope = SaveEnvelope::decode_bytes(input, options)?;
    if &envelope.schema_id != expected_schema_id {
        return Err(DataError::new(
            DataErrorKind::InvalidEncoding,
            format!(
                "save schema id `{}` does not match expected `{}`",
                envelope.schema_id.as_str(),
                expected_schema_id.as_str()
            ),
        ));
    }
    if envelope.schema_version > current_schema_version {
        return Err(DataError::new(
            DataErrorKind::InvalidEncoding,
            format!(
                "save schema version {} is newer than supported {}",
                envelope.schema_version, current_schema_version
            ),
        ));
    }
    let codec = registry.by_id(&envelope.codec_id)?;
    let value = codec.decode_value(
        &envelope.payload,
        ShapeRef::inline(shape),
        &EmptyShapeAccess,
        &options.codec,
    )?;
    // A registered codec may be external; admit its actual result before a
    // migration or shape conversion can traverse and duplicate that value.
    options.codec.limits.validate(&value)?;
    let value = match envelope.schema_version.cmp(&current_schema_version) {
        std::cmp::Ordering::Equal => value,
        std::cmp::Ordering::Less => {
            let Some(migration) = migration else {
                return Err(DataError::new(
                    DataErrorKind::InvalidEncoding,
                    format!(
                        "save schema version {} requires migration to {}",
                        envelope.schema_version, current_schema_version
                    ),
                ));
            };
            if migration.schema_id() != expected_schema_id {
                return Err(DataError::new(
                    DataErrorKind::InvalidEncoding,
                    format!(
                        "save migration schema id `{}` does not match expected `{}`",
                        migration.schema_id().as_str(),
                        expected_schema_id.as_str()
                    ),
                ));
            }
            if migration.current_version() != current_schema_version {
                return Err(DataError::new(
                    DataErrorKind::InvalidEncoding,
                    format!(
                        "save migration current version {} does not match expected {}",
                        migration.current_version(),
                        current_schema_version
                    ),
                ));
            }
            let value = migration.migrate(envelope.schema_version, value)?;
            options.codec.limits.validate(&value)?;
            value
        }
        std::cmp::Ordering::Greater => unreachable!("future version rejected before decode"),
    };
    encode_with_shape(&value, shape)?;
    Ok(value)
}

pub fn encode_typed_json_save<T>(
    value: &T,
    schema_id: SaveSchemaId,
    schema_version: u32,
) -> Result<Vec<u8>>
where
    T: Serialize,
{
    SaveEnvelopeLimits::default().encode_typed_json(value, &schema_id, schema_version)
}

/// Decodes a typed JSON save while rejecting ignored fields anywhere in the
/// payload tree.
///
/// This is intended for fixed, versioned payloads whose current schema must be
/// matched exactly. It does not add a migration or predecessor reader, and it
/// rejects trailing envelope data regardless of the general decode option.
pub fn decode_strict_typed_json_save<T>(
    input: &[u8],
    expected_schema_id: &SaveSchemaId,
    current_schema_version: u32,
    options: &SaveDecodeOptions,
) -> Result<T>
where
    T: DeserializeOwned,
{
    let mut strict_options = options.clone();
    strict_options.allow_trailing_data = false;
    let payload = decode_typed_json_payload(
        input,
        expected_schema_id,
        current_schema_version,
        &strict_options,
    )?;
    arcweft_codec_json::JsonCodec::validate_document(payload, &options.codec.limits)?;
    let mut deserializer = serde_json::Deserializer::from_slice(payload);
    let mut first_unknown = None;
    let value = serde_ignored::deserialize(&mut deserializer, |path| {
        // A map key may itself contain dots or brackets. Preserve the
        // segments supplied by Serde before formatting the diagnostic.
        first_unknown.get_or_insert_with(|| {
            use serde_ignored::Path;
            let mut result = DataPath::root();
            let mut cursor = &path;
            loop {
                cursor = match cursor {
                    Path::Root => return result,
                    Path::Seq { parent, index } => {
                        result.push_front(PathSegment::Index(*index));
                        parent
                    }
                    Path::Map { parent, key } => {
                        result.push_front(PathSegment::Field(key.clone()));
                        parent
                    }
                    Path::Some { parent }
                    | Path::NewtypeStruct { parent }
                    | Path::NewtypeVariant { parent } => parent,
                };
            }
        });
    })
    .map_err(|error| {
        DataError::new(
            DataErrorKind::InvalidEncoding,
            format!("failed to decode typed JSON save payload: {error}"),
        )
    })?;
    deserializer.end().map_err(|error| {
        DataError::new(
            DataErrorKind::InvalidEncoding,
            format!("failed to decode typed JSON save payload: {error}"),
        )
    })?;
    if let Some(path) = first_unknown {
        return Err(DataError::new(
            DataErrorKind::UnknownField,
            "typed JSON save payload contains an unknown field",
        )
        .with_path(path));
    }
    Ok(value)
}

fn decode_typed_json_payload<'a>(
    input: &'a [u8],
    expected_schema_id: &SaveSchemaId,
    current_schema_version: u32,
    options: &SaveDecodeOptions,
) -> Result<&'a [u8]> {
    let mut envelope_options = options.clone();
    envelope_options.envelope.max_payload_bytes = envelope_options
        .envelope
        .max_payload_bytes
        .min(u64::try_from(options.codec.limits.max_input_len).unwrap_or(u64::MAX));
    let envelope = SaveEnvelope::decode_borrowed(input, &envelope_options)?;
    if envelope.schema_id != expected_schema_id.as_str() {
        return Err(DataError::new(
            DataErrorKind::InvalidEncoding,
            format!(
                "save schema id `{}` does not match expected `{}`",
                envelope.schema_id,
                expected_schema_id.as_str()
            ),
        ));
    }
    if envelope.schema_version > current_schema_version {
        return Err(DataError::new(
            DataErrorKind::InvalidEncoding,
            format!(
                "save schema version {} is newer than supported {}",
                envelope.schema_version, current_schema_version
            ),
        ));
    }
    if envelope.schema_version < current_schema_version {
        return Err(DataError::new(
            DataErrorKind::InvalidEncoding,
            format!(
                "typed JSON save schema version {} requires migration to {}; no typed migration supplied",
                envelope.schema_version, current_schema_version
            ),
        ));
    }
    if envelope.codec_id != TYPED_JSON_CODEC_ID {
        return Err(DataError::new(
            DataErrorKind::InvalidEncoding,
            format!(
                "save codec `{}` does not match typed JSON codec",
                envelope.codec_id
            ),
        ));
    }
    Ok(envelope.payload)
}

struct Cursor<'a> {
    input: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    const fn new(input: &'a [u8]) -> Self {
        Self { input, offset: 0 }
    }

    fn expect(&mut self, expected: &[u8]) -> Result<()> {
        let bytes = self.bytes(expected.len())?;
        if bytes == expected {
            Ok(())
        } else {
            Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                "bad save magic",
            ))
        }
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn bounded_len(&mut self, label: &str, max: u64) -> Result<usize> {
        let len = u64::from(self.u32()?);
        if len > max {
            return Err(DataError::limit(format!(
                "save {label} length {len} exceeds {max}"
            )));
        }
        usize::try_from(len).map_err(|_| {
            DataError::new(
                DataErrorKind::NumberOutOfRange,
                format!("save {label} length does not fit usize"),
            )
        })
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let bytes = self.bytes(N)?;
        let mut out = [0; N];
        out.copy_from_slice(bytes);
        Ok(out)
    }

    fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| DataError::new(DataErrorKind::InvalidEncoding, "offset overflow"))?;
        if end > self.input.len() {
            return Err(DataError::new(
                DataErrorKind::InvalidEncoding,
                "unexpected end of save envelope",
            ));
        }
        let bytes = &self.input[self.offset..end];
        self.offset = end;
        Ok(bytes)
    }

    fn finish(&self, allow_trailing_data: bool) -> Result<()> {
        if allow_trailing_data || self.offset == self.input.len() {
            Ok(())
        } else {
            Err(DataError::new(
                DataErrorKind::TrailingData,
                "save envelope has trailing data",
            ))
        }
    }
}

#[cfg(test)]
mod typed_json_tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    struct TypedPayload {
        value: u32,
    }

    fn schema() -> SaveSchemaId {
        SaveSchemaId::new("arcweft.test.typed_json")
    }

    #[test]
    fn typed_json_payload_borrows_the_original_envelope_bytes() {
        let bytes = encode_typed_json_save(&TypedPayload { value: 7 }, schema(), 1).unwrap();
        let options = SaveDecodeOptions::default();
        let borrowed = SaveEnvelope::decode_borrowed(&bytes, &options).unwrap();
        let payload = decode_typed_json_payload(&bytes, &schema(), 1, &options).unwrap();
        let payload_offset = HEADER_LEN + schema().as_str().len() + TYPED_JSON_CODEC_ID.len();
        assert_eq!(payload.as_ptr(), bytes[payload_offset..].as_ptr());
        assert_eq!(borrowed.payload.as_ptr(), payload.as_ptr());
        let owned = SaveEnvelope::decode_bytes(&bytes, &options).unwrap();
        assert_eq!(owned.payload, payload);
        assert_eq!(owned.encode_bytes().unwrap(), bytes);
    }

    #[test]
    fn typed_json_save_round_trips_strict_envelope() {
        let bytes = encode_typed_json_save(&TypedPayload { value: 7 }, schema(), 1).unwrap();
        let decoded = decode_strict_typed_json_save::<TypedPayload>(
            &bytes,
            &schema(),
            1,
            &SaveDecodeOptions::default(),
        )
        .unwrap();

        assert_eq!(decoded, TypedPayload { value: 7 });
    }

    #[test]
    fn typed_payload_requires_the_exact_schema_version_identity_and_codec() {
        let options = SaveDecodeOptions::default();
        let bytes = encode_typed_json_save(&TypedPayload { value: 7 }, schema(), 1).unwrap();
        let other_codec = SaveEnvelope::new(schema(), 1, "msgpack", vec![0x80])
            .encode_bytes()
            .unwrap();

        // Check the envelope before a payload decoder could reject the body.
        decode_typed_json_payload(&bytes, &schema(), 1, &options).unwrap();
        let future = encode_typed_json_save(&TypedPayload { value: 7 }, schema(), 2).unwrap();
        for (input, expected, version) in [
            (&future, schema(), 1),
            (&bytes, schema(), 2),
            (&bytes, SaveSchemaId::new("arcweft.test.other"), 1),
            (&other_codec, schema(), 1),
        ] {
            let error = decode_typed_json_payload(input, &expected, version, &options).unwrap_err();
            assert_eq!(error.kind(), &DataErrorKind::InvalidEncoding);
        }
    }

    #[test]
    fn strict_json_rejects_trailing_envelope_data_even_if_general_decoding_allows_it() {
        let mut bytes = encode_typed_json_save(&TypedPayload { value: 7 }, schema(), 1).unwrap();
        bytes.push(0);
        let permissive = SaveDecodeOptions {
            allow_trailing_data: true,
            ..SaveDecodeOptions::default()
        };
        SaveEnvelope::decode_borrowed(&bytes, &permissive).unwrap();
        for options in [SaveDecodeOptions::default(), permissive] {
            let error =
                decode_strict_typed_json_save::<TypedPayload>(&bytes, &schema(), 1, &options)
                    .unwrap_err();
            assert_eq!(error.kind(), &DataErrorKind::TrailingData);
        }
    }

    #[test]
    fn strict_typed_json_save_rejects_unknown_top_level_fields() {
        let bytes = SaveEnvelope::new(
            schema(),
            1,
            TYPED_JSON_CODEC_ID,
            br#"{"value":7,"predecessor":true}"#.to_vec(),
        )
        .encode_bytes()
        .unwrap();
        let error = decode_strict_typed_json_save::<TypedPayload>(
            &bytes,
            &schema(),
            1,
            &SaveDecodeOptions::default(),
        )
        .unwrap_err();

        assert_eq!(error.kind(), &DataErrorKind::UnknownField);
        assert_eq!(error.path(), &DataPath::root().field("predecessor"));
    }

    #[test]
    fn strict_typed_json_save_rejects_duplicate_fields() {
        let bytes = SaveEnvelope::new(
            schema(),
            1,
            TYPED_JSON_CODEC_ID,
            br#"{"value":7,"value":8}"#.to_vec(),
        )
        .encode_bytes()
        .unwrap();
        let error = decode_strict_typed_json_save::<TypedPayload>(
            &bytes,
            &schema(),
            1,
            &SaveDecodeOptions::default(),
        )
        .unwrap_err();

        assert_eq!(error.kind(), &DataErrorKind::DuplicateField);
        assert_eq!(error.path(), &DataPath::root().field("value"));
    }

    #[test]
    fn strict_typed_json_save_rejects_trailing_payload_values() {
        let bytes = SaveEnvelope::new(
            schema(),
            1,
            TYPED_JSON_CODEC_ID,
            br#"{"value":7} {"value":8}"#.to_vec(),
        )
        .encode_bytes()
        .unwrap();
        let error = decode_strict_typed_json_save::<TypedPayload>(
            &bytes,
            &schema(),
            1,
            &SaveDecodeOptions::default(),
        )
        .unwrap_err();

        assert_eq!(error.kind(), &DataErrorKind::TrailingData);
    }

    #[test]
    fn strict_typed_json_save_rejects_unknown_nested_fields() {
        #[derive(Debug, Deserialize, PartialEq)]
        struct Nested {
            payload: TypedPayload,
        }

        let bytes = SaveEnvelope::new(
            schema(),
            1,
            TYPED_JSON_CODEC_ID,
            br#"{"payload":{"value":7,"predecessor":true}}"#.to_vec(),
        )
        .encode_bytes()
        .unwrap();
        let error = decode_strict_typed_json_save::<Nested>(
            &bytes,
            &schema(),
            1,
            &SaveDecodeOptions::default(),
        )
        .unwrap_err();

        assert_eq!(error.kind(), &DataErrorKind::UnknownField);
        assert_eq!(
            error.path(),
            &DataPath::root().field("payload").field("predecessor")
        );
    }

    #[test]
    fn unknown_fields_keep_literal_keys_and_array_indices() {
        let bytes = SaveEnvelope::new(
            schema(),
            1,
            TYPED_JSON_CODEC_ID,
            br#"[{"value":7},{"value":8,"a.b[2]":false,"extra":0}]"#.to_vec(),
        )
        .encode_bytes()
        .unwrap();
        let error = decode_strict_typed_json_save::<Vec<TypedPayload>>(
            &bytes,
            &schema(),
            1,
            &SaveDecodeOptions::default(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), &DataErrorKind::UnknownField);
        assert_eq!(error.path(), &DataPath::root().index(1).field("a.b[2]"));
    }
}
