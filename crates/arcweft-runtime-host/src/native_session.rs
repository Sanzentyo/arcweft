//! Durable source-execution state shared by the executor and native host.

use crate::native_task::{
    NativeTaskBridge, NativeTaskBridgeSaveError, NativeTaskBridgeSaveSnapshot,
};
use arcweft_core::engine::NativeEngineSaveSnapshot;
use arcweft_core::executor::{
    ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshot, ArcweftRuntimeExecutorSnapshotError,
};
use arcweft_core::value::{RuntimeBorrowedValue, RuntimeBundleAssetContext};
use arcweft_save::{SaveDecodeOptions, SaveEnvelopeLimits, SaveSchemaId};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use thiserror::Error;

const SCHEMA: &str = "arcweft.native_source_session";
const VERSION: u32 = 1;

/// Reads a native restore input within its existing codec envelope allowance.
///
/// # Errors
///
/// Returns the I/O error or reports an input greater than `limit`.
pub fn read_session_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let oversized = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "restore file exceeds its byte limit",
        )
    };
    if file.metadata()?.len() > limit {
        return Err(oversized());
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(oversized());
    }
    Ok(bytes)
}

/// Publishes an encoded save by replacing the target after the complete bytes
/// have been written and synchronized in the target directory.
///
/// # Errors
///
/// Returns the I/O error while preserving the previous target on failure.
pub fn write_session_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSourceSessionSave {
    asset_context: RuntimeBundleAssetContext,
    next_step_index: u64,
    executor: Box<NativeEngineSaveSnapshot>,
    dispatches: NativeTaskBridgeSaveSnapshot,
}

#[derive(Debug, Error)]
pub enum NativeSourceSessionSaveError {
    #[error("source session save requires a Native executor, received {tier}")]
    ExecutorTier { tier: &'static str },
    #[error(
        "source session bundle asset context does not match the selected generation and artifact"
    )]
    BundleAssetContext,
    #[error(
        "source session has {tasks} task events and {calls} host results to deliver before saving"
    )]
    PendingIngress { tasks: usize, calls: usize },
    #[error("saved dispatch epoch does not precede the next source session step")]
    DispatchEpoch,
    #[error(transparent)]
    Executor(#[from] ArcweftRuntimeExecutorSnapshotError),
    #[error(transparent)]
    Dispatches(#[from] NativeTaskBridgeSaveError),
    #[error("source session save codec error: {message}")]
    Codec { message: String },
}

impl NativeSourceSessionSave {
    pub fn capture(
        executor: &ArcweftRuntimeExecutor,
        host: &NativeTaskBridge,
        asset_context: RuntimeBundleAssetContext,
        next_step_index: u64,
        task_events: &[arcweft_core::task::RuntimeTaskIngress],
        host_results: &[arcweft_core::step::RuntimeHostCallResult],
    ) -> Result<Self, NativeSourceSessionSaveError> {
        if !task_events.is_empty() || !host_results.is_empty() {
            return Err(NativeSourceSessionSaveError::PendingIngress {
                tasks: task_events.len(),
                calls: host_results.len(),
            });
        }
        if asset_context.generation() != executor.generation() {
            return Err(NativeSourceSessionSaveError::BundleAssetContext);
        }
        let ArcweftRuntimeExecutorSnapshot::Native(snapshot) = executor.snapshot()? else {
            return Err(NativeSourceSessionSaveError::ExecutorTier {
                tier: executor.tier().as_str(),
            });
        };
        let save = Self {
            asset_context,
            next_step_index,
            dispatches: host.snapshot_dispatch_journal(&executor.recoverable_dispatches())?,
            executor: snapshot,
        };
        save.validate_epoch()?;
        Ok(save)
    }

    pub fn max_file_bytes() -> u64 {
        SaveEnvelopeLimits::default().max_envelope_bytes
    }

    pub fn encode(&self) -> Result<Vec<u8>, NativeSourceSessionSaveError> {
        arcweft_save::encode_typed_json_save(self, SaveSchemaId::new(SCHEMA), VERSION).map_err(
            |error| NativeSourceSessionSaveError::Codec {
                message: error.to_string(),
            },
        )
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, NativeSourceSessionSaveError> {
        arcweft_save::decode_strict_typed_json_save(
            bytes,
            &SaveSchemaId::new(SCHEMA),
            VERSION,
            &SaveDecodeOptions::default(),
        )
        .map_err(|error| NativeSourceSessionSaveError::Codec {
            message: error.to_string(),
        })
    }

    pub fn restore(
        self,
        executor: &mut ArcweftRuntimeExecutor,
        host: &mut NativeTaskBridge,
        asset_context: RuntimeBundleAssetContext,
        validate_value: impl for<'a> Fn(RuntimeBorrowedValue<'a>) -> Result<(), String>
        + Send
        + Sync
        + 'static,
    ) -> Result<u64, NativeSourceSessionSaveError> {
        if self.asset_context != asset_context
            || asset_context.generation() != executor.generation()
        {
            return Err(NativeSourceSessionSaveError::BundleAssetContext);
        }
        self.validate_epoch()?;
        executor.restore_native_session(*self.executor, validate_value, |launches| {
            host.restore_dispatch_journal(self.dispatches, launches)
                .map_err(|error| error.to_string())
        })?;
        Ok(self.next_step_index)
    }

    fn validate_epoch(&self) -> Result<(), NativeSourceSessionSaveError> {
        if self.dispatches.precedes_epoch(self.next_step_index) {
            Ok(())
        } else {
            Err(NativeSourceSessionSaveError::DispatchEpoch)
        }
    }
}
