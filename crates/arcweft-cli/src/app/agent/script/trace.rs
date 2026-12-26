//! File admission for a complete Agent script trace and its optional capture blobs.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use arcweft_agent_protocol::{
    ids::StableHash,
    trace::{AgentTraceCapture, AgentTraceError, AgentTraceRecord},
};
use serde::Serialize;
use thiserror::Error;

use super::{agent_trace_kind_name, is_arcwx_path};

#[derive(Debug, Error, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(in crate::app::agent) enum TraceReadError {
    #[error("expected an .arcwx trace input path")]
    InvalidExtension,
    #[error("failed to read trace: {source}")]
    Read {
        #[serde(skip)]
        source: std::io::Error,
    },
    #[error("failed to decode trace: {source}")]
    Decode {
        #[serde(skip)]
        source: serde_json::Error,
    },
    #[error(transparent)]
    InvalidTrace {
        #[from]
        reason: AgentTraceError,
    },
    #[error("trace record {sequence} has an invalid BLAKE3 capture digest")]
    InvalidBlobDigest { sequence: u64 },
    #[error("trace record {sequence} has no unsigned capture byte length")]
    InvalidBlobLength { sequence: u64 },
    #[error("failed to read capture blob for trace record {sequence}: {source}")]
    BlobRead {
        sequence: u64,
        #[serde(skip)]
        source: std::io::Error,
    },
    #[error("trace record {sequence} capture size is {actual} bytes, expected {expected}")]
    BlobLength {
        sequence: u64,
        expected: u64,
        actual: u64,
    },
    #[error("trace record {sequence} capture digest differs from its content hash")]
    BlobHash {
        sequence: u64,
        expected: StableHash,
        actual: StableHash,
    },
    #[error("validated capture byte count overflowed u64")]
    ByteCountOverflow,
}

/// Host-side blob names have one canonical spelling on both read and write.
pub(super) fn blob_path(root: &Path, content_hash: &str) -> Option<PathBuf> {
    let digest = content_hash.strip_prefix("blake3:")?;
    let hash = blake3::Hash::from_hex(digest).ok()?;
    (digest == hash.to_hex().as_str()).then(|| root.join("blake3").join(digest))
}

fn check_blob(root: &Path, capture: &AgentTraceCapture<'_>) -> Result<u64, TraceReadError> {
    let sequence = capture.sequence;
    let expected = capture
        .byte_len
        .ok_or(TraceReadError::InvalidBlobLength { sequence })?;
    let path = blob_path(root, capture.content_hash.as_str())
        .ok_or(TraceReadError::InvalidBlobDigest { sequence })?;
    let bytes = fs::read(path).map_err(|source| TraceReadError::BlobRead { sequence, source })?;
    let actual = u64::try_from(bytes.len()).map_err(|_| TraceReadError::ByteCountOverflow)?;
    if expected != actual {
        return Err(TraceReadError::BlobLength {
            sequence,
            expected,
            actual,
        });
    }
    let hash = StableHash::from_blake3_bytes(*blake3::hash(&bytes).as_bytes());
    if &hash != capture.content_hash {
        return Err(TraceReadError::BlobHash {
            sequence,
            expected: capture.content_hash.clone(),
            actual: hash,
        });
    }
    Ok(actual)
}

#[derive(Serialize)]
pub(in crate::app::agent) struct AgentScriptTraceReport {
    pub(super) path: String,
    pub(super) ok: bool,
    pub(super) records: usize,
    pub(super) run_id: Option<String>,
    sessions: BTreeSet<String>,
    first_sequence: Option<u64>,
    last_sequence: Option<u64>,
    started: bool,
    finished: bool,
    blob_refs: usize,
    blobs_validated: usize,
    blob_bytes: u64,
    kinds: BTreeMap<&'static str, usize>,
    pub(super) error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<TraceReadError>,
}

impl AgentScriptTraceReport {
    pub(super) fn rejected(path: &Path, error: TraceReadError) -> Self {
        Self {
            path: path.display().to_string(),
            ok: false,
            records: 0,
            run_id: None,
            sessions: BTreeSet::new(),
            first_sequence: None,
            last_sequence: None,
            started: false,
            finished: false,
            blob_refs: 0,
            blobs_validated: 0,
            blob_bytes: 0,
            kinds: BTreeMap::new(),
            error: Some(error.to_string()),
            failure: Some(error),
        }
    }
}

pub(in crate::app::agent) struct ValidatedScriptTrace {
    pub(in crate::app::agent) records: Vec<AgentTraceRecord>,
    pub(in crate::app::agent) report: AgentScriptTraceReport,
}

impl ValidatedScriptTrace {
    pub(in crate::app::agent) fn read(
        path: &Path,
        blob_dir: Option<&Path>,
    ) -> Result<Self, TraceReadError> {
        if !is_arcwx_path(path) {
            return Err(TraceReadError::InvalidExtension);
        }
        let bytes = fs::read(path).map_err(|source| TraceReadError::Read { source })?;
        let records: Vec<AgentTraceRecord> =
            serde_json::from_slice(&bytes).map_err(|source| TraceReadError::Decode { source })?;
        let summary = AgentTraceRecord::validate_complete(&records)?;
        let mut blob_bytes = 0_u64;
        if let Some(root) = blob_dir {
            for capture in &summary.captures {
                blob_bytes = blob_bytes
                    .checked_add(check_blob(root, capture)?)
                    .ok_or(TraceReadError::ByteCountOverflow)?;
            }
        }
        let mut kinds = BTreeMap::new();
        for record in &records {
            *kinds.entry(agent_trace_kind_name(record.kind)).or_default() += 1;
        }
        let report = AgentScriptTraceReport {
            path: path.display().to_string(),
            ok: true,
            records: records.len(),
            run_id: Some(summary.run_id.as_str().to_owned()),
            sessions: records
                .iter()
                .filter_map(|record| record.session_id.as_ref().map(|id| id.as_str().to_owned()))
                .collect(),
            first_sequence: Some(summary.first_sequence),
            last_sequence: Some(summary.last_sequence),
            started: true,
            finished: true,
            blob_refs: records.iter().map(|record| record.blob_refs.len()).sum(),
            blobs_validated: if blob_dir.is_some() {
                summary.captures.len()
            } else {
                0
            },
            blob_bytes,
            kinds,
            error: None,
            failure: None,
        };
        Ok(Self { records, report })
    }
}
