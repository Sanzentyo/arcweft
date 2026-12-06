use super::{RuntimeExecutorInstance, RuntimeStepRunError};
use arcweft_core::value::RuntimeBundleAssetContext;
use arcweft_runtime_host::native_session::{
    NativeSourceSessionSave, read_session_file, write_session_file,
};
use arcweft_runtime_host::{BundleAssetAdapter, NativeTaskBridge};
use std::path::Path;

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app) struct NativeSessionFiles<'a> {
    pub(in crate::app) load: Option<&'a Path>,
    pub(in crate::app) save: Option<&'a Path>,
}

impl NativeSessionFiles<'_> {
    pub(super) fn restore(
        self,
        executor: &mut RuntimeExecutorInstance,
        host: Option<&mut NativeTaskBridge>,
        asset_context: Option<RuntimeBundleAssetContext>,
        assets: Option<BundleAssetAdapter>,
    ) -> Result<u64, RuntimeStepRunError> {
        let Some(path) = self.load else {
            return Ok(0);
        };
        let host = host.ok_or(RuntimeStepRunError::SessionHostRequired)?;
        let asset_context =
            asset_context.ok_or(RuntimeStepRunError::SessionAssetCatalogRequired)?;
        let assets = assets
            .ok_or(RuntimeStepRunError::SessionAssetCatalogRequired)?
            .resolver();
        let bytes = read_save(path)?;
        let saved = NativeSourceSessionSave::decode(&bytes)?;
        saved
            .restore(
                executor.source_executor_mut(),
                host,
                asset_context,
                move |value| {
                    assets
                        .validate_owned_value(value)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                },
            )
            .map_err(Into::into)
    }

    pub(super) fn capture(
        self,
        executor: &RuntimeExecutorInstance,
        host: Option<&NativeTaskBridge>,
        asset_context: Option<RuntimeBundleAssetContext>,
        next_step_index: u64,
        task_events: &[arcweft_core::task::RuntimeTaskIngress],
        host_results: &[arcweft_core::step::RuntimeHostCallResult],
    ) -> Result<(), RuntimeStepRunError> {
        let Some(path) = self.save else {
            return Ok(());
        };
        let host = host.ok_or(RuntimeStepRunError::SessionHostRequired)?;
        let asset_context =
            asset_context.ok_or(RuntimeStepRunError::SessionAssetCatalogRequired)?;
        let save = NativeSourceSessionSave::capture(
            executor.source_executor(),
            host,
            asset_context,
            next_step_index,
            task_events,
            host_results,
        )?;
        write_session_file(path, &save.encode()?).map_err(|source| {
            RuntimeStepRunError::SessionFile {
                path: path.to_owned(),
                source,
            }
        })
    }
}

fn read_save(path: &Path) -> Result<Vec<u8>, RuntimeStepRunError> {
    let file_error = |source| RuntimeStepRunError::SessionFile {
        path: path.to_owned(),
        source,
    };
    read_session_file(path, NativeSourceSessionSave::max_file_bytes()).map_err(file_error)
}
