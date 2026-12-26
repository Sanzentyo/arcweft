use crate::ids::{AgentRunId, SessionId, StableHash};
use serde::{Deserialize, Serialize};

/// Logical Agent execution trace record stored in `.arcwx`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AgentTraceRecord {
    pub schema_version: u32,
    pub run_id: AgentRunId,
    pub session_id: Option<SessionId>,
    pub sequence: u64,
    pub tick: Option<u64>,
    pub kind: AgentTraceKind,
    pub payload_hash: StableHash,
    pub payload: serde_json::Value,
    pub blob_refs: Vec<StableHash>,
}

/// Stable trace event family.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTraceKind {
    RunStarted,
    VmStep,
    HostCallRequested,
    ObservationReceived,
    ActionCompleted,
    CaptureStored,
    ResourceReadCompleted,
    AssertionEvaluated,
    RagQueryCompleted,
    DiagnosticEmitted,
    RunFinished,
}

/// A completed script run whose record identities and capture references agree.
/// Byte-backed hosts validate the referenced blobs separately.
#[derive(Debug)]
pub struct AgentTraceSummary<'a> {
    pub run_id: &'a AgentRunId,
    pub first_sequence: u64,
    pub last_sequence: u64,
    pub captures: Vec<AgentTraceCapture<'a>>,
}

/// Immutable capture reference for host-side blob verification.
#[derive(Clone, Copy, Debug)]
pub struct AgentTraceCapture<'a> {
    pub sequence: u64,
    pub content_hash: &'a StableHash,
    pub byte_len: Option<u64>,
}

/// Failure of the logical trace contract, independent of file or resource I/O.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentTraceError {
    #[error("trace must contain at least one record")]
    Empty,
    #[error("trace first record must be run_started")]
    MissingStart { sequence: u64 },
    #[error("trace last record must be run_finished")]
    MissingFinish { sequence: u64 },
    #[error("trace record at index {index} belongs to run {actual}, expected {expected}")]
    MixedRun {
        index: usize,
        expected: AgentRunId,
        actual: AgentRunId,
    },
    #[error("trace record {sequence} has unsupported schema version {version}")]
    UnsupportedSchema { sequence: u64, version: u32 },
    #[error("trace record sequence {sequence} does not follow {previous}")]
    SequenceOrder { previous: u64, sequence: u64 },
    #[error("trace record {sequence} payload hash differs from its payload")]
    PayloadHash {
        sequence: u64,
        expected: StableHash,
        actual: StableHash,
    },
    #[error("trace record {sequence} has a missing or invalid capture content hash")]
    InvalidCaptureHash { sequence: u64 },
    #[error("trace record {sequence} does not reference its capture content hash")]
    MissingBlobReference {
        sequence: u64,
        content_hash: StableHash,
    },
}

impl AgentTraceRecord {
    /// Constructs a record with the digest and references derived from its payload.
    pub fn try_new(
        run_id: AgentRunId,
        session_id: Option<SessionId>,
        sequence: u64,
        tick: Option<u64>,
        kind: AgentTraceKind,
        payload: serde_json::Value,
    ) -> Result<Self, AgentTraceError> {
        let mut record = Self {
            schema_version: 1,
            run_id,
            session_id,
            sequence,
            tick,
            kind,
            payload_hash: Self::hash_payload(&payload),
            payload,
            blob_refs: Vec::new(),
        };
        if let Some(hash) = record.capture_hash()? {
            record.blob_refs.push(hash);
        }
        Ok(record)
    }

    fn hash_payload(payload: &serde_json::Value) -> StableHash {
        let bytes = serde_json::to_vec(payload).expect("JSON values serialize to JSON bytes");
        StableHash::from_blake3_bytes(*blake3::hash(&bytes).as_bytes())
    }

    fn capture_hash(&self) -> Result<Option<StableHash>, AgentTraceError> {
        if self.kind != AgentTraceKind::CaptureStored {
            return Ok(None);
        }
        let hash = self
            .payload
            .get("content_hash")
            .and_then(serde_json::Value::as_str)
            .and_then(|hash| StableHash::new(hash).ok())
            .ok_or(AgentTraceError::InvalidCaptureHash {
                sequence: self.sequence,
            })?;
        Ok(Some(hash))
    }

    /// Resources can represent an empty or partial run. Every record must still
    /// belong to the same run before the URI can be sealed.
    pub(crate) fn single_run(records: &[Self]) -> Result<Option<&AgentRunId>, AgentTraceError> {
        let Some(first) = records.first() else {
            return Ok(None);
        };
        if let Some((index, record)) = records
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, record)| record.run_id != first.run_id)
        {
            return Err(AgentTraceError::MixedRun {
                index,
                expected: first.run_id.clone(),
                actual: record.run_id.clone(),
            });
        }
        Ok(Some(&first.run_id))
    }

    /// Validates the logical boundaries, sequence, payloads and capture links of
    /// an entire saved run before any external blob is opened.
    pub fn validate_complete(records: &[Self]) -> Result<AgentTraceSummary<'_>, AgentTraceError> {
        let (Some(first), Some(last)) = (records.first(), records.last()) else {
            return Err(AgentTraceError::Empty);
        };
        if first.kind != AgentTraceKind::RunStarted {
            return Err(AgentTraceError::MissingStart {
                sequence: first.sequence,
            });
        }
        if last.kind != AgentTraceKind::RunFinished {
            return Err(AgentTraceError::MissingFinish {
                sequence: last.sequence,
            });
        }
        Self::single_run(records)?;
        let mut previous = None;
        let mut captures = Vec::new();
        for record in records {
            let sequence = record.sequence;
            if record.schema_version != 1 {
                return Err(AgentTraceError::UnsupportedSchema {
                    sequence,
                    version: record.schema_version,
                });
            }
            if let Some(previous) = previous
                && sequence <= previous
            {
                return Err(AgentTraceError::SequenceOrder { previous, sequence });
            }
            previous = Some(sequence);
            let expected = Self::hash_payload(&record.payload);
            if record.payload_hash != expected {
                return Err(AgentTraceError::PayloadHash {
                    sequence,
                    expected,
                    actual: record.payload_hash.clone(),
                });
            }
            if let Some(hash) = record.capture_hash()? {
                let Some(content_hash) = record.blob_refs.iter().find(|item| **item == hash) else {
                    return Err(AgentTraceError::MissingBlobReference {
                        sequence,
                        content_hash: hash,
                    });
                };
                captures.push(AgentTraceCapture {
                    sequence,
                    content_hash,
                    byte_len: record
                        .payload
                        .get("byte_len")
                        .and_then(serde_json::Value::as_u64),
                });
            }
        }
        Ok(AgentTraceSummary {
            run_id: &first.run_id,
            first_sequence: first.sequence,
            last_sequence: last.sequence,
            captures,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentRunId, AgentTraceError, AgentTraceKind, AgentTraceRecord};
    use serde_json::json;

    fn trace() -> Vec<AgentTraceRecord> {
        let run = AgentRunId::new("run.one").unwrap();
        [
            (1, AgentTraceKind::RunStarted, json!({})),
            (
                4,
                AgentTraceKind::CaptureStored,
                json!({"content_hash": "blake3:example", "byte_len": 3}),
            ),
            (5, AgentTraceKind::RunFinished, json!({})),
        ]
        .into_iter()
        .map(|(sequence, kind, payload)| {
            AgentTraceRecord::try_new(run.clone(), None, sequence, None, kind, payload).unwrap()
        })
        .collect()
    }

    #[test]
    fn complete_run_requires_both_boundaries_and_a_single_run_in_order() {
        let records = trace();
        let validate = AgentTraceRecord::validate_complete;
        let summary = validate(&records).unwrap();
        assert_eq!(summary.run_id, &records[0].run_id);
        assert_eq!((summary.first_sequence, summary.last_sequence), (1, 5));
        assert_eq!(summary.captures.len(), 1);
        assert_eq!(summary.captures[0].content_hash, &records[1].blob_refs[0]);
        assert_eq!(summary.captures[0].byte_len, Some(3));
        assert_eq!(validate(&[]).unwrap_err(), AgentTraceError::Empty);
        assert_eq!(
            validate(&records[1..]).unwrap_err(),
            AgentTraceError::MissingStart { sequence: 4 }
        );
        assert_eq!(
            validate(&records[..2]).unwrap_err(),
            AgentTraceError::MissingFinish { sequence: 4 }
        );
        let mut mixed = records.clone();
        mixed[1].run_id = AgentRunId::new("run.other").unwrap();
        assert_eq!(
            validate(&mixed).unwrap_err(),
            AgentTraceError::MixedRun {
                index: 1,
                expected: records[0].run_id.clone(),
                actual: mixed[1].run_id.clone(),
            }
        );
        for sequence in [0, 1] {
            let mut reversed = records.clone();
            reversed[1].sequence = sequence;
            assert_eq!(
                validate(&reversed).unwrap_err(),
                AgentTraceError::SequenceOrder {
                    previous: 1,
                    sequence
                }
            );
        }
    }

    #[test]
    fn capture_digest_protects_payload_and_requires_the_declared_reference() {
        let mut records = trace();
        let valid = serde_json::to_vec(&records).unwrap();
        let decoded: Vec<AgentTraceRecord> = serde_json::from_slice(&valid).unwrap();
        AgentTraceRecord::validate_complete(&decoded).unwrap();
        records[1].payload["byte_len"] = json!(4);
        assert!(matches!(AgentTraceRecord::validate_complete(&records),
            Err(AgentTraceError::PayloadHash { sequence: 4, expected, actual }) if expected != actual
        ));
        records[1] = decoded[1].clone();
        records[1].blob_refs.clear();
        assert_eq!(
            AgentTraceRecord::validate_complete(&records).unwrap_err(),
            AgentTraceError::MissingBlobReference {
                sequence: 4,
                content_hash: decoded[1].blob_refs[0].clone()
            }
        );
        assert_eq!(
            AgentTraceRecord::try_new(
                decoded[0].run_id.clone(),
                None,
                2,
                None,
                AgentTraceKind::CaptureStored,
                json!({})
            )
            .unwrap_err(),
            AgentTraceError::InvalidCaptureHash { sequence: 2 }
        );
    }
}
