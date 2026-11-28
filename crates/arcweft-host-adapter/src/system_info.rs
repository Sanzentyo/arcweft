use super::{HostAdapter, HostTaskCompletion, HostTaskMetrics, HostTaskOutcome};
use arcweft_adapter_context::{manifest::AdapterManifest, standard};
use arcweft_core::task::{BoundTaskOutcome, HostTaskRequest, SystemInfoKind, TaskSpec};

/// The counts reported by the host's execution environment.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub struct HostSystemInfo {
    pub physical_cores: usize,
    pub logical_threads: usize,
    pub available_parallelism: usize,
}

impl HostSystemInfo {
    #[must_use]
    pub const fn value(self, kind: SystemInfoKind) -> usize {
        match kind {
            SystemInfoKind::CoreCount => self.physical_cores,
            SystemInfoKind::ThreadCount => self.logical_threads,
            SystemInfoKind::AvailableParallelism => self.available_parallelism,
        }
    }
}

/// Standard manifest-backed SystemInfo implementation. The embedding supplies
/// the counts, while manifest admission and the result carrier stay shared.
#[derive(Debug)]
pub struct SystemInfoAdapter {
    manifest: AdapterManifest,
    system: HostSystemInfo,
}

impl SystemInfoAdapter {
    pub fn new(system: HostSystemInfo) -> Self {
        Self {
            manifest: standard::system_info_manifest(),
            system,
        }
    }

    /// Recognizes the selected operation shape. The registry checks the exact
    /// manifest contract on selected extern requests before dispatch.
    pub fn request_kind(request: &HostTaskRequest) -> Option<SystemInfoKind> {
        match request {
            HostTaskRequest::SystemInfo(request) => Some(request.kind),
            HostTaskRequest::Custom {
                capability,
                operation,
                manifest_contract: Some(_),
                args,
                named_args,
            } if capability.0 == "system" && args.is_empty() && named_args.is_empty() => [
                SystemInfoKind::CoreCount,
                SystemInfoKind::ThreadCount,
                SystemInfoKind::AvailableParallelism,
            ]
            .into_iter()
            .find(|kind| kind.as_str() == operation),
            _ => None,
        }
    }
}

impl HostAdapter for SystemInfoAdapter {
    fn manifest(&self) -> &AdapterManifest {
        &self.manifest
    }

    fn complete(&self, task: &TaskSpec, bound: &BoundTaskOutcome) -> Option<HostTaskOutcome> {
        let kind = Self::request_kind(task.request.as_host()?)?;
        let completion = bound
            .try_result_ok_text(self.system.value(kind).to_string())
            .map_or_else(
                |error| HostTaskCompletion::Failed(error.to_string()),
                HostTaskCompletion::Ready,
            );
        Some(HostTaskOutcome {
            completion,
            metrics: HostTaskMetrics {
                system_info_ops: 1,
                ..HostTaskMetrics::default()
            },
        })
    }

    fn can_complete_in_parallel(&self, request: &HostTaskRequest) -> bool {
        Self::request_kind(request).is_some()
    }
}
