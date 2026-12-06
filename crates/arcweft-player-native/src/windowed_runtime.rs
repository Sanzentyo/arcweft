//! Windowed runtime ownership and patch event handling.
//!
//! The owner is the single mutation boundary for a windowed scene's runtime
//! session and image catalog. Transport adapters enqueue typed events; the
//! event loop calls `drain_patch_boundary` only after render submission.

use crate::patch_endpoint::{NativePatchEndpoint, NativePatchEndpointError, NativePatchOutcome};
use crate::windowed_patch::{
    FrameBoundary, PatchEventSource, WindowedPatchError, WindowedPatchEvent, WindowedPatchQueue,
    WindowedPatchReport,
};
use arcweft_adapter_desktop::DesktopAdapterSet;
use arcweft_bundle::container::BundleDigest;
use arcweft_bundle::patch::PatchCompatibility;
use arcweft_bundle::{
    ArcweftBundle, BundleAdapterManifest, BundleArtifact, BundleFormat, BundleVirtualFile,
    BundleVirtualFileSpace,
};
use arcweft_core::step::RuntimeHostCallResult;
use arcweft_core::task::{GenerationId, LogicalEpoch, RuntimeTaskIngress};
use arcweft_desktop_native::NativeDesktopBackend;
use arcweft_host_adapter::{HostAdapterError, HostAdapterRegistryBuilder, HostCallPolicy};
use arcweft_interaction_model::audio::AudioEvent;
use arcweft_player_scene::images::{
    BundleFrameImages, BundleImageCatalogError, BundleImageCatalogs, PreparedBundleImageCatalog,
};
use arcweft_runtime_driver::clock::RuntimeClockStep;
use arcweft_runtime_driver::session::{
    BundleSession, BundleSessionError, BundleSessionOptions, BundleSessionStep, BundleStepInput,
};
use arcweft_runtime_driver::session_save::BundleSessionSaveError;
use arcweft_runtime_driver::swap::ProgramGeneration;
use arcweft_runtime_driver::task::HostTaskDispatch;
use arcweft_runtime_host::native_task::{
    native_cli_platform_registry_builder, register_native_bundle_adapters,
};
use arcweft_runtime_host::{
    BundleAssetAdapter, BundleAssetAdapterError, NativeFileRoots, NativeTaskBridge,
    NativeTaskBridgeError, NativeTaskDispatch,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

/// Windowed patch processing result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WindowedRuntimeOutcome {
    Noop {
        generation: GenerationId,
        content_root: BundleDigest,
    },
    Applied {
        generation: GenerationId,
        compatibility: PatchCompatibility,
        content_root: BundleDigest,
    },
    Restarted {
        generation: GenerationId,
        compatibility: PatchCompatibility,
        content_root: BundleDigest,
    },
    Rejected {
        source: PatchEventSource,
        message: String,
    },
}

impl WindowedRuntimeOutcome {
    /// Stable label used by deterministic smoke reports and regeneration
    /// manifests.
    pub const fn kind_label(&self) -> &'static str {
        match self {
            Self::Noop { .. } => "noop",
            Self::Applied { .. } => "applied",
            Self::Restarted { .. } => "restarted",
            Self::Rejected { .. } => "rejected",
        }
    }

    /// Returns the generation touched by the outcome, when one exists.
    pub const fn generation(&self) -> Option<GenerationId> {
        match self {
            Self::Noop { generation, .. }
            | Self::Applied { generation, .. }
            | Self::Restarted { generation, .. } => Some(*generation),
            Self::Rejected { .. } => None,
        }
    }

    /// Returns the patch compatibility class represented by the outcome, when
    /// the outcome reached a valid patch artifact.
    pub const fn compatibility(&self) -> Option<PatchCompatibility> {
        match self {
            Self::Noop { .. } => Some(PatchCompatibility::ContentOnly),
            Self::Applied { compatibility, .. } | Self::Restarted { compatibility, .. } => {
                Some(*compatibility)
            }
            Self::Rejected { .. } => None,
        }
    }

    /// Returns the active content root after a successful outcome.
    pub const fn content_root(&self) -> Option<BundleDigest> {
        match self {
            Self::Noop { content_root, .. }
            | Self::Applied { content_root, .. }
            | Self::Restarted { content_root, .. } => Some(*content_root),
            Self::Rejected { .. } => None,
        }
    }

    /// Returns the event source that produced a rejection.
    pub const fn rejection_source(&self) -> Option<&PatchEventSource> {
        match self {
            Self::Rejected { source, .. } => Some(source),
            Self::Noop { .. } | Self::Applied { .. } | Self::Restarted { .. } => None,
        }
    }

    /// Returns the rejection message.
    pub fn rejection_message(&self) -> Option<&str> {
        match self {
            Self::Rejected { message, .. } => Some(message.as_str()),
            Self::Noop { .. } | Self::Applied { .. } | Self::Restarted { .. } => None,
        }
    }

    /// Returns whether the prepared frame/input hit data from before this outcome
    /// must be discarded before accepting more interaction.
    pub fn invalidates_prepared_frame(&self) -> bool {
        matches!(self, Self::Applied { .. } | Self::Restarted { .. })
    }

    /// Returns whether this outcome replaced bundle-backed scene resources.
    pub fn refreshes_image_catalog(&self) -> bool {
        matches!(self, Self::Applied { .. } | Self::Restarted { .. })
    }
}

/// Windowed runtime owner error.
#[derive(Debug, Error)]
pub enum WindowedRuntimeOwnerError {
    #[error(transparent)]
    NativeTaskBridge(#[from] NativeTaskBridgeError),
    #[error(transparent)]
    HostCallSave(#[from] arcweft_runtime_host::native_task::NativeTaskBridgeSaveError),
    #[error(transparent)]
    HostCallReply(#[from] arcweft_core::awbc::product_step::AwbcProductStepBuildError),
    #[error(transparent)]
    BundleAssets(#[from] BundleAssetAdapterError),
    #[error(transparent)]
    BundleAssetContext(#[from] arcweft_core::value::RuntimeBundleAssetValueError),
    #[error(transparent)]
    PatchEndpoint(NativePatchEndpointError),
    #[error(transparent)]
    ImageCatalog(#[from] BundleImageCatalogError),
    #[error(transparent)]
    RestoreSession(#[from] BundleSessionSaveError),
    #[error(transparent)]
    PatchQueue(#[from] WindowedPatchError),
    #[error("failed to encode windowed runtime bundle: {message}")]
    EncodeBundle { message: String },
    #[error("failed to decode windowed runtime bundle: {message}")]
    DecodeBundle { message: String },
    #[error("native adapter registration failed: {0}")]
    NativeAdapter(#[from] HostAdapterError),
    #[error("failed to create windowed runtime workspace: {0}")]
    CreateWorkspace(std::io::Error),
    #[error("failed to create windowed runtime source directory: {0}")]
    CreateSourceDirectory(std::io::Error),
    #[error("failed to materialize windowed runtime source: {0}")]
    MaterializeSource(std::io::Error),
    #[error("failed to create windowed runtime virtual file directory: {0}")]
    CreateVirtualFileDirectory(std::io::Error),
    #[error("failed to materialize windowed runtime virtual file: {0}")]
    MaterializeVirtualFile(std::io::Error),
    #[error("bundle virtual file path must be relative and normalized")]
    InvalidVirtualFilePath,
}

/// Shared owner for windowed runtime session, active AWFB bytes, image catalog,
/// and queued patch reports.
#[derive(Debug)]
pub struct WindowedRuntimeOwner {
    endpoint: NativePatchEndpoint,
    images: BundleImageCatalogs,
    patch_queue: WindowedPatchQueue,
    _workspace: WindowedRuntimeWorkspace,
    base_registry: HostAdapterRegistryBuilder,
    bundle_assets: BundleAssetAdapter,
    host: NativeTaskBridge,
    pending_task_events: Vec<RuntimeTaskIngress>,
    pending_host_call_results: Vec<RuntimeHostCallResult>,
    pending_audio_events: Vec<AudioEvent>,
}

impl From<NativePatchEndpointError> for WindowedRuntimeOwnerError {
    fn from(error: NativePatchEndpointError) -> Self {
        match error {
            NativePatchEndpointError::Session(BundleSessionError::DecodeBundle { message }) => {
                Self::DecodeBundle { message }
            }
            other => Self::PatchEndpoint(other),
        }
    }
}

impl WindowedRuntimeOwner {
    pub(super) fn audio_artifact(
        &self,
        context: arcweft_core::value::RuntimeBundleAssetContext,
    ) -> Option<BundleArtifact> {
        self.bundle_assets
            .resolver()
            .artifact_for_context(context)
            .ok()
    }

    /// Creates an owner from a decoded bundle.
    pub fn from_bundle(
        bundle: &ArcweftBundle,
        options: BundleSessionOptions,
    ) -> Result<Self, WindowedRuntimeOwnerError> {
        Self::from_bundle_with_adapter_installer(bundle, options, |_source_path, builder| {
            Ok(builder)
        })
    }

    /// Creates an owner from a decoded bundle and installs a native desktop backend
    /// before the runtime session is started.
    pub fn from_bundle_with_desktop_backend(
        bundle: &ArcweftBundle,
        options: BundleSessionOptions,
        backend: NativeDesktopBackend,
    ) -> Result<Self, WindowedRuntimeOwnerError> {
        Self::from_bundle_with_adapter_installer(bundle, options, move |_source_path, builder| {
            let (builder, _coordinator) =
                DesktopAdapterSet::bind_current_thread(backend).register(builder)?;
            Ok(builder)
        })
    }

    /// Creates an owner from a decoded bundle and lets the embedding native host
    /// install event-loop-owned adapters before the AWFB-backed session starts.
    pub fn from_bundle_with_adapter_installer<F>(
        bundle: &ArcweftBundle,
        options: BundleSessionOptions,
        install: F,
    ) -> Result<Self, WindowedRuntimeOwnerError>
    where
        F: FnOnce(
            &Path,
            HostAdapterRegistryBuilder,
        ) -> Result<HostAdapterRegistryBuilder, HostAdapterError>,
    {
        let awfb_bytes = bundle
            .to_format_bytes(BundleFormat::Awfb)
            .map_err(|error| WindowedRuntimeOwnerError::EncodeBundle {
                message: error.to_string(),
            })?;
        Self::from_awfb_bytes_with_adapter_installer(awfb_bytes, options, install)
    }

    fn from_awfb_bytes_with_adapter_installer<F>(
        awfb_bytes: Vec<u8>,
        options: BundleSessionOptions,
        install: F,
    ) -> Result<Self, WindowedRuntimeOwnerError>
    where
        F: FnOnce(
            &Path,
            HostAdapterRegistryBuilder,
        ) -> Result<HostAdapterRegistryBuilder, HostAdapterError>,
    {
        let (endpoint, artifact) =
            NativePatchEndpoint::from_awfb_bytes_with_bundle(awfb_bytes, options)?;
        let generation = endpoint.session().active_generation();
        let bundle_assets =
            BundleAssetAdapter::try_new(generation.bundle_asset_context(), artifact.clone())?;
        Self::assemble(endpoint, &artifact, &artifact, bundle_assets, install)
    }

    fn assemble<F>(
        endpoint: NativePatchEndpoint,
        artifact: &BundleArtifact,
        presentation_artifact: &BundleArtifact,
        bundle_assets: BundleAssetAdapter,
        install: F,
    ) -> Result<Self, WindowedRuntimeOwnerError>
    where
        F: FnOnce(
            &Path,
            HostAdapterRegistryBuilder,
        ) -> Result<HostAdapterRegistryBuilder, HostAdapterError>,
    {
        let bundle = artifact.bundle();
        let mut images = BundleImageCatalogs::default();
        images.install(PreparedBundleImageCatalog::from_artifact(artifact)?);
        if presentation_artifact.artifact_identity() != artifact.artifact_identity() {
            images.install(PreparedBundleImageCatalog::from_artifact(
                presentation_artifact,
            )?);
        }
        let workspace = WindowedRuntimeWorkspace::create(bundle)?;
        let builder = native_cli_platform_registry_builder(&[])?;
        let base_registry = install(workspace.source_path(), builder)?;
        let host = windowed_native_task_bridge(
            bundle,
            base_registry.clone(),
            NativeFileRoots::for_bundle_workspace(workspace.source_path()),
            bundle_assets.clone(),
        )?;
        Ok(Self {
            endpoint,
            images,
            patch_queue: WindowedPatchQueue::default(),
            _workspace: workspace,
            base_registry,
            bundle_assets,
            host,
            pending_task_events: Vec::new(),
            pending_host_call_results: Vec::new(),
            pending_audio_events: Vec::new(),
        })
    }

    /// Creates an owner from AWFB bytes.
    pub fn from_awfb_bytes(
        awfb_bytes: Vec<u8>,
        options: BundleSessionOptions,
    ) -> Result<Self, WindowedRuntimeOwnerError> {
        Self::from_awfb_bytes_with_adapter_installer(
            awfb_bytes,
            options,
            |_source_path, builder| Ok(builder),
        )
    }

    /// Builds a fresh native player from its exact saved generation artifacts.
    /// Each retained asset catalog is installed before its values are decoded.
    ///
    /// # Errors
    ///
    /// Returns an error if an artifact, retained value, or native adapter is invalid.
    pub fn from_awfb_bytes_with_saved_session(
        active_awfb: Vec<u8>,
        archived_awfb: &[&[u8]],
        options: BundleSessionOptions,
        save_bytes: &[u8],
        decode: &arcweft_save::SaveDecodeOptions,
    ) -> Result<Self, WindowedRuntimeOwnerError> {
        Self::restore_with_adapter_installer(
            active_awfb,
            archived_awfb,
            options,
            save_bytes,
            decode,
            |_path, builder| Ok(builder),
        )
    }

    pub(crate) fn restore_with_adapter_installer<F>(
        active_awfb: Vec<u8>,
        archived_awfb: &[&[u8]],
        options: BundleSessionOptions,
        save_bytes: &[u8],
        decode: &arcweft_save::SaveDecodeOptions,
        install: F,
    ) -> Result<Self, WindowedRuntimeOwnerError>
    where
        F: FnOnce(
            &Path,
            HostAdapterRegistryBuilder,
        ) -> Result<HostAdapterRegistryBuilder, HostAdapterError>,
    {
        let limit =
            arcweft_core::entry::RuntimeSchemaLimits::engine_default().max_sequence_items as usize;
        if archived_awfb.len() > limit {
            return Err(WindowedRuntimeOwnerError::DecodeBundle {
                message: "native restore archive exceeds the generation collection limit".into(),
            });
        }
        let archived = archived_awfb
            .iter()
            .map(|bytes| Self::decode_restore_artifact(bytes, &options))
            .collect::<Result<Vec<_>, _>>()?;
        let archive = archived.iter().collect::<Vec<_>>();
        Self::restore_from_decoded_archives(
            active_awfb,
            &archive,
            options,
            save_bytes,
            decode,
            install,
        )
    }

    pub(crate) fn decode_restore_artifact(
        bytes: &[u8],
        options: &BundleSessionOptions,
    ) -> Result<BundleArtifact, WindowedRuntimeOwnerError> {
        BundleArtifact::from_awfb(bytes, &options.engine_resource_types).map_err(|error| {
            WindowedRuntimeOwnerError::DecodeBundle {
                message: error.to_string(),
            }
        })
    }

    pub(crate) fn restore_from_decoded_archives<F>(
        active_awfb: Vec<u8>,
        archived: &[&BundleArtifact],
        options: BundleSessionOptions,
        save_bytes: &[u8],
        decode: &arcweft_save::SaveDecodeOptions,
        install: F,
    ) -> Result<Self, WindowedRuntimeOwnerError>
    where
        F: FnOnce(
            &Path,
            HostAdapterRegistryBuilder,
        ) -> Result<HostAdapterRegistryBuilder, HostAdapterError>,
    {
        let active = Self::decode_restore_artifact(&active_awfb, &options)?;
        let prepared =
            BundleSession::prepare_session_save_artifacts(&active, archived, save_bytes, decode)?;
        let presentation_artifact = prepared.presentation_artifact();
        let bundle_assets = BundleAssetAdapter::new();
        for (generation, artifact) in prepared.artifacts() {
            bundle_assets.bind_generation(
                artifact
                    .artifact_identity()
                    .bundle_asset_context(generation)?,
                artifact.clone(),
            )?;
        }
        let assets = bundle_assets.resolver();
        let session =
            prepared.restore_hosted_with_value_validator(options.clone(), move |value| {
                assets
                    .validate_owned_value(value)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            })?;
        let endpoint = NativePatchEndpoint::with_restored_session(active_awfb, options, session);
        let mut owner = Self::assemble(
            endpoint,
            &active,
            presentation_artifact,
            bundle_assets,
            install,
        )?;
        let mut installed = vec![
            active.artifact_identity(),
            presentation_artifact.artifact_identity(),
        ];
        for actor in owner.endpoint.session().presentation().line_stage_actors() {
            let artifact = owner
                .bundle_assets
                .resolver()
                .artifact_for_context(actor.origin())
                .map_err(|error| BundleImageCatalogError::Character(error.to_string()))?;
            if !installed.contains(&artifact.artifact_identity()) {
                owner
                    .images
                    .install(PreparedBundleImageCatalog::from_artifact(&artifact)?);
                installed.push(artifact.artifact_identity());
            }
        }
        Ok(owner)
    }

    /// Returns the active runtime session.
    pub const fn session(&self) -> &BundleSession {
        self.endpoint.session()
    }

    /// Returns the mutable active runtime session. The windowed event loop owns
    /// this owner, so callers must only borrow mutably inside frame boundaries.
    pub fn session_mut(&mut self) -> &mut BundleSession {
        self.endpoint.session_mut()
    }

    /// Restores a session only after every saved bundle asset value has been
    /// checked against the retained generation catalog and its encoded bytes.
    pub fn import_session_save_bytes(
        &mut self,
        bytes: &[u8],
        options: &arcweft_save::SaveDecodeOptions,
    ) -> Result<(), arcweft_runtime_driver::session_save::BundleSessionSaveError> {
        let host = self
            .host
            .prepare_session_restore()
            .map_err(|_| BundleSessionSaveError::UnansweredHostCalls)?;
        let assets = self.bundle_assets.resolver();
        self.endpoint
            .session_mut()
            .import_hosted_session_save_bytes(bytes, options, move |value| {
                assets
                    .validate_owned_value(value)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            })?;
        host.commit();
        self.pending_task_events.clear();
        self.pending_host_call_results.clear();
        self.pending_audio_events.clear();
        Ok(())
    }

    /// Saves a hosted session after direct adapter attempts have handed off
    /// their results. Replies accepted by the Product executor survive restore.
    pub fn export_session_save_bytes(&self) -> Result<Vec<u8>, WindowedRuntimeOwnerError> {
        self.host.admit_direct_call_save_boundary()?;
        if self.session().has_unanswered_product_host_calls() {
            return Err(
                arcweft_runtime_host::native_task::NativeTaskBridgeSaveError::HostCalls.into(),
            );
        }
        self.session()
            .export_session_save_bytes()
            .map_err(Into::into)
    }

    /// Runs queued host-main-thread adapter work and stores deterministic task
    /// events for the next runtime step.
    pub fn pump_main_thread(&mut self) -> Result<usize, WindowedRuntimeOwnerError> {
        self.retire_cancelled_host_tasks()?;
        self.host.pump_main_thread()?;
        let completions = self.host.poll_completions()?;
        let results = self.host.take_host_call_results();
        let completion_count = completions.len().saturating_add(results.len());
        self.pending_task_events
            .extend(completions.into_iter().map(RuntimeTaskIngress::from));
        self.stage_host_call_results(results)?;
        Ok(completion_count)
    }

    /// Pushes native audio events into the scene-safe owner boundary.
    pub fn push_audio_events(&mut self, events: impl IntoIterator<Item = AudioEvent>) {
        self.pending_audio_events.extend(events);
    }

    /// Steps the runtime with queued host-task and audio events, then dispatches
    /// new host task requests through the owner-held native task bridge.
    pub fn step_with_clock(
        &mut self,
        clock: RuntimeClockStep,
        input: BundleStepInput,
    ) -> Result<BundleSessionStep, WindowedRuntimeOwnerError> {
        self.step_with_clock_profiled(clock, input, None)
    }

    pub(crate) fn step_with_clock_profiled(
        &mut self,
        clock: RuntimeClockStep,
        mut input: BundleStepInput,
        mut profile: Option<&mut arcweft_profile::Recorder<'_>>,
    ) -> Result<BundleSessionStep, WindowedRuntimeOwnerError> {
        self.retire_cancelled_host_tasks()?;
        input.task_events.append(&mut self.pending_task_events);
        input
            .host_call_results
            .append(&mut self.pending_host_call_results);
        input.audio_events.append(&mut self.pending_audio_events);
        let mut step = self
            .endpoint
            .session_mut()
            .step_with_clock_recording_profile(clock, input, profile.as_deref_mut());
        let dispatch_start = profile
            .as_deref()
            .map(arcweft_profile::Recorder::now_millis);
        self.complete_requested_tasks(step.requested_tasks.clone())?;
        let results = self.host.complete_host_calls(
            self.endpoint.session().program_owner(),
            LogicalEpoch(clock.tick().0),
            step.requested_host_calls.clone(),
        );
        self.stage_host_call_results(results)?;
        self.pending_task_events.extend(
            self.host
                .complete_program_tasks(&mut step.program_task_completions)?,
        );
        if let Some((profile, start)) = profile.zip(dispatch_start) {
            profile.record_since(arcweft_profile::Phase::HostDispatch, start);
        }
        Ok(step)
    }

    fn retire_cancelled_host_tasks(&mut self) -> Result<(), WindowedRuntimeOwnerError> {
        let cancelled = self.endpoint.session().pending_host_task_cancellations();
        self.host.retire_cancelled_tasks(cancelled.dispatches())?;
        cancelled.remove_retired_publications(&mut self.pending_task_events);
        Ok(())
    }

    fn stage_host_call_results(
        &mut self,
        results: Vec<RuntimeHostCallResult>,
    ) -> Result<(), WindowedRuntimeOwnerError> {
        let (root, mut direct): (Vec<_>, Vec<_>) = results.into_iter().partition(|result| {
            self.endpoint
                .session()
                .owns_pending_root_command_result(&result.id)
        });
        self.endpoint
            .session_mut()
            .queue_product_host_call_results(&mut direct)?;
        self.pending_host_call_results.extend(root);
        Ok(())
    }

    fn complete_requested_tasks(
        &mut self,
        dispatches: Vec<HostTaskDispatch>,
    ) -> Result<(), WindowedRuntimeOwnerError> {
        if dispatches.is_empty() {
            return Ok(());
        }
        let session = self.endpoint.session();
        let mut owners = BTreeMap::new();
        let tasks = dispatches
            .into_iter()
            .map(|dispatch| {
                if let Some(owner) = session.product_program_owner_for_dispatch(&dispatch) {
                    owners.insert(dispatch.task.task_id(), owner);
                }
                let context = dispatch.bundle_asset_context();
                NativeTaskDispatch::new(dispatch.dispatch_start(), dispatch.task, context)
            })
            .collect::<Vec<_>>();
        let events = self
            .host
            .complete_tasks_with_dispatch_owners(tasks, |task| owners.remove(&task.task_id()))?;
        self.pending_task_events
            .extend(events.into_iter().map(RuntimeTaskIngress::from));
        Ok(())
    }

    /// Returns the exact image catalog used by the installed presentation.
    pub fn images(&self) -> Result<BundleFrameImages<'_>, WindowedRuntimeOwnerError> {
        self.images
            .for_presentation(self.endpoint.session())
            .map_err(Into::into)
    }

    /// Returns the active patch queue/report model.
    pub const fn patch_queue(&self) -> &WindowedPatchQueue {
        &self.patch_queue
    }

    /// Returns the retained patch report for future debug overlays and logging.
    pub const fn last_patch_report(&self) -> &WindowedPatchReport {
        self.patch_queue.last_report()
    }

    /// Returns the number of queued patch events awaiting a safe frame boundary.
    pub fn queued_patch_count(&self) -> usize {
        self.patch_queue.len()
    }

    /// Enqueues one typed patch event for safe-boundary processing.
    pub fn push_patch_event(&mut self, event: WindowedPatchEvent) {
        self.patch_queue.push(event);
    }

    /// Retains an adapter-side ingress rejection without mutating the active session/catalog.
    pub fn retain_patch_ingress_rejection(
        &mut self,
        source: PatchEventSource,
        message: impl Into<String>,
    ) {
        self.patch_queue.reject(source, message);
    }

    /// Processes all queued patch events at `boundary`.
    ///
    /// No session or catalog mutation occurs unless `boundary` is
    /// `AfterRenderSubmitted`. Invalid patches update the retained patch report
    /// and leave the old session and catalog intact.
    pub fn drain_patch_boundary(
        &mut self,
        boundary: FrameBoundary,
    ) -> Result<Vec<WindowedRuntimeOutcome>, WindowedRuntimeOwnerError> {
        let mut outcomes = Vec::new();
        while let Some(outcome) = self.process_patch_boundary(boundary)? {
            outcomes.push(outcome);
        }
        Ok(outcomes)
    }

    /// Processes at most one queued patch event at `boundary`.
    ///
    /// No session or catalog mutation occurs unless `boundary` is
    /// `AfterRenderSubmitted`. Invalid patches update the retained patch report
    /// and leave the old session and catalog intact.
    pub fn process_patch_boundary(
        &mut self,
        boundary: FrameBoundary,
    ) -> Result<Option<WindowedRuntimeOutcome>, WindowedRuntimeOwnerError> {
        let event = match self.patch_queue.pop_ready(boundary) {
            Ok(event) => event,
            Err(WindowedPatchError::NoQueuedPatch) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let source = event.source();
        self.patch_queue
            .preparing(source.clone(), "preparing windowed patch");
        let outcome = match event {
            WindowedPatchEvent::ApplyBundle { bytes, .. } => {
                self.apply_patch_bundle_bytes(source.clone(), &bytes)
            }
            WindowedPatchEvent::ApplyTransportSidecar {
                bytes, base_dir, ..
            } => self.apply_transport_sidecar(source.clone(), &bytes, base_dir.as_path()),
            WindowedPatchEvent::RestartWithBundle { bytes, .. } => {
                self.restart_from_bundle_bytes(source.clone(), bytes)
            }
        };
        match outcome {
            Ok(outcome) => {
                self.record_success(source, &outcome);
                Ok(Some(outcome))
            }
            Err(error) => {
                let message = error.to_string();
                self.patch_queue.reject(source.clone(), message.clone());
                Ok(Some(WindowedRuntimeOutcome::Rejected { source, message }))
            }
        }
    }

    fn apply_patch_bundle_bytes(
        &mut self,
        source: PatchEventSource,
        bytes: &[u8],
    ) -> Result<WindowedRuntimeOutcome, WindowedRuntimeOwnerError> {
        let prepared = self.endpoint.prepare_patch_bytes(bytes)?;
        if prepared.is_noop() {
            let outcome = self.endpoint.apply_prepared_patch(prepared)?;
            return Ok(windowed_outcome_from_native(outcome, source));
        }
        let restart_candidate = self
            .endpoint
            .session()
            .prepare_patch_restart(&prepared)
            .map_err(NativePatchEndpointError::LiveApply)?;
        let target_artifact = prepared.target_artifact();
        let target_bundle = target_artifact.bundle();
        let target_images = PreparedBundleImageCatalog::from_artifact(target_artifact)?;
        let (restart_assets, restart_host) =
            self.restarted_host_for(restart_candidate.generation(), target_artifact)?;
        let target_policy = windowed_host_policy(target_bundle);
        self.host.validate_policy_extension(target_policy.clone())?;
        let candidate_generation = self.endpoint.session().next_generation_id();
        let target_identity = prepared.target_artifact_identity();
        let candidate_context =
            ProgramGeneration::bundle_asset_context_for(candidate_generation, target_identity)?;
        self.bundle_assets
            .bind_generation(candidate_context, target_artifact.clone())?;
        let outcome = match self
            .endpoint
            .apply_prepared_patch_with_restart(prepared, Some(restart_candidate))
        {
            Ok(outcome) => outcome,
            Err(error) => {
                self.bundle_assets.retire_generation(candidate_generation)?;
                return Err(error.into());
            }
        };
        let outcome = windowed_outcome_from_native(outcome, source);
        match &outcome {
            WindowedRuntimeOutcome::Applied { .. } => {
                self.host
                    .try_allow_policy(target_policy)
                    .expect("immutable registry accepted the target policy before patch commit");
                let generation = self.endpoint.session().active_generation();
                debug_assert_eq!(generation.id, candidate_generation);
                debug_assert_eq!(generation.bundle_asset_context(), candidate_context);
            }
            WindowedRuntimeOutcome::Restarted { .. } => {
                debug_assert_eq!(
                    self.endpoint
                        .session()
                        .active_generation()
                        .artifact_identity,
                    target_identity
                );
                self.install_restarted_host(restart_assets, restart_host);
            }
            WindowedRuntimeOutcome::Noop { .. } => {}
            WindowedRuntimeOutcome::Rejected { .. } => {
                unreachable!("native patch commits no rejection outcome")
            }
        }
        if outcome.refreshes_image_catalog() {
            self.images.install(target_images);
            self.images.retain_for_session(self.endpoint.session());
        }
        Ok(outcome)
    }

    fn apply_transport_sidecar(
        &mut self,
        source: PatchEventSource,
        bytes: &[u8],
        base_dir: &Path,
    ) -> Result<WindowedRuntimeOutcome, WindowedRuntimeOwnerError> {
        let patch_bytes =
            NativePatchEndpoint::patch_bytes_from_transport_json_bytes(bytes, base_dir)?;
        self.apply_patch_bundle_bytes(source, &patch_bytes)
    }

    fn restart_from_bundle_bytes(
        &mut self,
        _source: PatchEventSource,
        bytes: Vec<u8>,
    ) -> Result<WindowedRuntimeOutcome, WindowedRuntimeOwnerError> {
        let (endpoint, artifact) = NativePatchEndpoint::from_awfb_bytes_with_bundle(
            bytes,
            self.endpoint.options().clone(),
        )?;
        let images = PreparedBundleImageCatalog::from_artifact(&artifact)?;
        let generation = endpoint.session().active_generation().id;
        let content_root = endpoint
            .active_content_root()
            .unwrap_or_else(|| endpoint.session().active_generation().content_root);
        let (bundle_assets, host) =
            self.restarted_host_for(endpoint.session().active_generation(), &artifact)?;
        self.endpoint = endpoint;
        self.install_restarted_host(bundle_assets, host);
        self.images = BundleImageCatalogs::default();
        self.images.install(images);
        Ok(WindowedRuntimeOutcome::Restarted {
            generation,
            compatibility: PatchCompatibility::RestartRequired,
            content_root,
        })
    }

    fn restarted_host_for(
        &self,
        generation: &ProgramGeneration,
        artifact: &BundleArtifact,
    ) -> Result<(BundleAssetAdapter, NativeTaskBridge), WindowedRuntimeOwnerError> {
        let bundle_assets =
            BundleAssetAdapter::try_new(generation.bundle_asset_context(), artifact.clone())?;
        let host = windowed_native_task_bridge(
            artifact.bundle(),
            self.base_registry.clone(),
            NativeFileRoots::for_bundle_workspace(self._workspace.source_path()),
            bundle_assets.clone(),
        )?;
        Ok((bundle_assets, host))
    }

    fn install_restarted_host(
        &mut self,
        bundle_assets: BundleAssetAdapter,
        host: NativeTaskBridge,
    ) {
        self.pending_task_events.clear();
        self.pending_host_call_results.clear();
        self.pending_audio_events.clear();
        self.host = host;
        self.bundle_assets = bundle_assets;
    }

    fn record_success(&mut self, source: PatchEventSource, outcome: &WindowedRuntimeOutcome) {
        match outcome {
            WindowedRuntimeOutcome::Noop { .. } => {
                self.patch_queue.applied(
                    source,
                    PatchCompatibility::ContentOnly,
                    "patch was a noop",
                );
            }
            WindowedRuntimeOutcome::Applied { compatibility, .. } => {
                self.patch_queue
                    .applied(source, *compatibility, "patch applied at frame boundary");
            }
            WindowedRuntimeOutcome::Restarted { compatibility, .. } => {
                self.patch_queue.restarting(
                    source,
                    *compatibility,
                    "session restarted at frame boundary",
                );
            }
            WindowedRuntimeOutcome::Rejected { .. } => {}
        }
    }
}

fn windowed_outcome_from_native(
    outcome: NativePatchOutcome,
    _source: PatchEventSource,
) -> WindowedRuntimeOutcome {
    match outcome {
        NativePatchOutcome::Noop {
            generation,
            content_root,
        } => WindowedRuntimeOutcome::Noop {
            generation,
            content_root,
        },
        NativePatchOutcome::Applied {
            report,
            content_root,
        } => WindowedRuntimeOutcome::Applied {
            generation: report.generation,
            compatibility: patch_compatibility_from_swap(report.compatibility),
            content_root,
        },
        NativePatchOutcome::Restarted {
            generation,
            compatibility,
            content_root,
        } => WindowedRuntimeOutcome::Restarted {
            generation,
            compatibility,
            content_root,
        },
    }
}

const fn patch_compatibility_from_swap(
    compatibility: arcweft_runtime_driver::swap::SwapCompatibility,
) -> PatchCompatibility {
    match compatibility {
        arcweft_runtime_driver::swap::SwapCompatibility::ContentOnly => {
            PatchCompatibility::ContentOnly
        }
        arcweft_runtime_driver::swap::SwapCompatibility::CodeCompatible => {
            PatchCompatibility::CodeCompatible
        }
        arcweft_runtime_driver::swap::SwapCompatibility::CodeGenerational => {
            PatchCompatibility::CodeGenerational
        }
        arcweft_runtime_driver::swap::SwapCompatibility::RestartRequired => {
            PatchCompatibility::RestartRequired
        }
    }
}

#[derive(Debug)]
struct WindowedRuntimeWorkspace {
    root: PathBuf,
    source_path: PathBuf,
}

impl WindowedRuntimeWorkspace {
    fn create(bundle: &ArcweftBundle) -> Result<Self, WindowedRuntimeOwnerError> {
        let root = std::env::temp_dir().join(format!(
            "arcweft-windowed-runtime-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        fs::create_dir_all(&root).map_err(WindowedRuntimeOwnerError::CreateWorkspace)?;
        let source = bundle.primary_source_document();
        let source_name = bundle_source_file_name(
            source.map_or("bundle.arcw", |source| source.display_name().display_name()),
        );
        let source_path = root.join(source_name);
        if let Some(parent) = source_path.parent() {
            fs::create_dir_all(parent).map_err(WindowedRuntimeOwnerError::CreateSourceDirectory)?;
        }
        fs::write(&source_path, source.map_or("", |source| source.text()))
            .map_err(WindowedRuntimeOwnerError::MaterializeSource)?;
        materialize_bundle_virtual_files(&root, &bundle.virtual_files)?;
        Ok(Self { root, source_path })
    }

    fn source_path(&self) -> &Path {
        &self.source_path
    }
}

impl Drop for WindowedRuntimeWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn windowed_native_task_bridge(
    bundle: &ArcweftBundle,
    base_registry: HostAdapterRegistryBuilder,
    file_roots: NativeFileRoots,
    bundle_assets: BundleAssetAdapter,
) -> Result<NativeTaskBridge, WindowedRuntimeOwnerError> {
    let registry =
        register_native_bundle_adapters(base_registry, file_roots, bundle_assets)?.build();
    NativeTaskBridge::try_with_registry(windowed_host_policy(bundle), registry)
        .map_err(WindowedRuntimeOwnerError::NativeAdapter)
}

fn windowed_host_policy(bundle: &ArcweftBundle) -> HostCallPolicy {
    HostCallPolicy::from_host_call_ids(
        bundle
            .adapter_manifests
            .iter()
            .flat_map(BundleAdapterManifest::host_call_ids),
    )
}

fn bundle_source_file_name(label: &str) -> String {
    let path = Path::new(label);
    path.file_name()
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("arcw"))
        })
        .map_or_else(
            || "bundle.arcw".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        )
}

fn materialize_bundle_virtual_files(
    root: &Path,
    files: &[BundleVirtualFile],
) -> Result<(), WindowedRuntimeOwnerError> {
    for file in files {
        let relative = Path::new(&file.path);
        validate_relative_virtual_path(relative)?;
        if file.space == BundleVirtualFileSpace::Asset {
            continue;
        }
        let path = root
            .join(".arcweft")
            .join(file.space.as_str())
            .join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(WindowedRuntimeOwnerError::CreateVirtualFileDirectory)?;
        }
        fs::write(&path, &file.bytes).map_err(WindowedRuntimeOwnerError::MaterializeVirtualFile)?;
    }
    Ok(())
}

fn validate_relative_virtual_path(path: &Path) -> Result<(), WindowedRuntimeOwnerError> {
    path.components()
        .all(|component| matches!(component, Component::Normal(_)))
        .then_some(())
        .ok_or(WindowedRuntimeOwnerError::InvalidVirtualFilePath)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windowed_patch::{RestartReason, WindowedPatchEvent, WindowedPatchState};
    use arcweft_bundle::container::{BundleView, ReadBudget};
    use arcweft_bundle::patch::{BundlePatchArtifact, encode_patch_bundle};
    use arcweft_bundle::resource_codec::SourceMapSection;
    use arcweft_bundle::{
        BundleImageAnimation, BundleImageAsset, BundleImageDimensions, BundleImageFormat,
        BundleManifest, BundleRuntimeSummary, BundleVirtualFile, BundleVirtualFileRef,
        BundleVirtualFileSpace,
    };
    use arcweft_core::entry::{FlowContractHash, RuntimeFlowExecutable, RuntimeFlowSchema};
    use arcweft_core::plan::{
        FlowRuntimeId, RuntimeDialogueContentPlanSeed, RuntimeFlowOpSeed, RuntimeFlowSeed,
        RuntimeLineId, RuntimePlanBuilder,
    };
    use arcweft_id::TextKey;
    use arcweft_interaction_model::presentation::{
        ImageObjectAlignment, ImageObjectFit, ImageObjectPlayback, ImageObjectTransform,
    };
    use arcweft_interaction_model::presentation::{PresentationImage, PresentationImageBounds};
    use arcweft_render_wgpu::geometry::RenderViewport;
    use arcweft_runtime_plan::awbc_lower::AwbcLowerer;
    use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
    use arcweft_text_model::{
        DialogueContentCatalog, DialogueContentFragmentTemplate, DialogueContentSpec,
        RichTextDocument, RichTextNode,
    };

    fn fixture_runtime_artifact_fingerprint() -> arcweft_core::effect::RuntimeArtifactFingerprint {
        arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
            .expect("fixture runtime artifact fingerprint is non-zero")
    }

    const RED_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    const BLUE_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60,
        0x60, 0xf8, 0xff, 0x1f, 0x00, 0x03, 0x02, 0x01, 0xff, 0xe6, 0x77, 0x0b, 0xae, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn unsafe_boundaries_do_not_pop_queued_owner_events() {
        let bundle = fixture_bundle_with("Old text", RED_PNG);
        let mut owner = WindowedRuntimeOwner::from_bundle(&bundle, BundleSessionOptions::default())
            .expect("owner starts");
        owner.push_patch_event(WindowedPatchEvent::ApplyBundle {
            bytes: b"not a patch".to_vec(),
            source: PatchEventSource::EmbeddingApi,
        });

        let error = owner
            .drain_patch_boundary(FrameBoundary::BeforeRender)
            .expect_err("unsafe boundary rejects processing");

        assert!(matches!(
            error,
            WindowedRuntimeOwnerError::PatchQueue(WindowedPatchError::UnsafeBoundary(
                FrameBoundary::BeforeRender
            ))
        ));
        assert_eq!(owner.queued_patch_count(), 1);
        assert_eq!(owner.last_patch_report().state, WindowedPatchState::Queued);
    }

    #[test]
    fn invalid_patch_report_leaves_previous_session_and_image_catalog_observable() {
        let bundle = fixture_bundle_with("Old text", RED_PNG);
        let old_root = awfb_root(&awfb_bytes(&bundle));
        let mut owner = WindowedRuntimeOwner::from_bundle(&bundle, BundleSessionOptions::default())
            .expect("owner starts");
        owner
            .session_mut()
            .start_foreground_entry_on_current_generation(
                arcweft_runtime_driver::session::BundleEntryStart::session_default(),
            )
            .expect("foreground entry starts");
        let old_rgba = rendered_rgba(&owner);

        owner.push_patch_event(WindowedPatchEvent::ApplyBundle {
            bytes: b"not a patch".to_vec(),
            source: PatchEventSource::EmbeddingApi,
        });
        let outcomes = owner
            .drain_patch_boundary(FrameBoundary::AfterRenderSubmitted)
            .expect("invalid patch is retained as rejected outcome");

        assert!(matches!(
            outcomes.as_slice(),
            [WindowedRuntimeOutcome::Rejected { .. }]
        ));
        assert_eq!(
            owner.last_patch_report().state,
            WindowedPatchState::Rejected
        );
        assert_eq!(
            owner.session().active_container_content_root(),
            Some(old_root)
        );
        let step = crate::test_step_until_dialogue_stage(owner.session_mut(), 16);
        assert_eq!(
            step.presentation
                .dialogue
                .latest_active()
                .and_then(|(_, entry)| entry.current_stage())
                .map(arcweft_text_model::LineDisplayStage::text),
            Some("Old text")
        );
        assert_eq!(rendered_rgba(&owner), old_rgba);
    }

    #[test]
    fn content_only_patch_refreshes_image_catalog_at_safe_boundary() {
        let old = fixture_bundle_with("Old text", RED_PNG);
        let new = fixture_bundle_with("New text", BLUE_PNG);
        let patch_bytes = patch_bytes(&awfb_bytes(&old), &awfb_bytes(&new));
        let mut owner = WindowedRuntimeOwner::from_bundle(&old, BundleSessionOptions::default())
            .expect("owner starts");
        assert_eq!(rendered_rgba(&owner), vec![255, 0, 0, 255]);

        owner.push_patch_event(WindowedPatchEvent::ApplyBundle {
            bytes: patch_bytes,
            source: PatchEventSource::EmbeddingApi,
        });
        let outcomes = owner
            .drain_patch_boundary(FrameBoundary::AfterRenderSubmitted)
            .expect("content patch applies");

        assert!(
            matches!(
                outcomes.as_slice(),
                [WindowedRuntimeOutcome::Applied {
                    compatibility: PatchCompatibility::CodeCompatible,
                    ..
                }]
            ),
            "unexpected content patch outcomes: {outcomes:?}"
        );
        assert_eq!(rendered_rgba(&owner), vec![0, 0, 255, 255]);
        assert_eq!(owner.last_patch_report().state, WindowedPatchState::Applied);
    }

    #[test]
    fn explicit_restart_rebinds_asset_catalog_to_new_awfb_identity() {
        let old = fixture_bundle_with("Old text", RED_PNG);
        let new = fixture_bundle_with("New text", BLUE_PNG);
        let mut owner = WindowedRuntimeOwner::from_bundle(&old, BundleSessionOptions::default())
            .expect("owner starts");
        let old_context = owner.session().active_generation().bundle_asset_context();

        owner.push_patch_event(WindowedPatchEvent::RestartWithBundle {
            bytes: awfb_bytes(&new),
            source: PatchEventSource::EmbeddingApi,
            reason: RestartReason::Manual,
        });
        let outcomes = owner
            .drain_patch_boundary(FrameBoundary::AfterRenderSubmitted)
            .expect("restart is processed");

        assert!(matches!(
            outcomes.as_slice(),
            [WindowedRuntimeOutcome::Restarted { .. }]
        ));
        assert_ne!(
            owner.session().active_generation().bundle_asset_context(),
            old_context
        );
        assert_eq!(rendered_rgba(&owner), vec![0, 0, 255, 255]);
    }

    fn rendered_rgba(owner: &WindowedRuntimeOwner) -> Vec<u8> {
        let rendered = owner
            .images()
            .expect("fixture catalog belongs to the installed artifact")
            .render_images(
                &[fixture_image_object()],
                &[],
                0,
                fixture_image_probe_viewport(),
            )
            .expect("fixture image renders");
        let [image] = rendered.as_slice() else {
            panic!("one fixture image renders");
        };
        assert_eq!(image.frame.width, 1);
        assert_eq!(image.frame.height, 1);
        image.frame.rgba.as_ref().clone()
    }

    fn awfb_bytes(bundle: &ArcweftBundle) -> Vec<u8> {
        bundle
            .to_format_bytes(BundleFormat::Awfb)
            .expect("fixture encodes")
    }

    fn awfb_root(bytes: &[u8]) -> BundleDigest {
        BundleView::parse(bytes, ReadBudget::default())
            .expect("fixture parses")
            .content_root()
    }

    fn patch_bytes(old: &[u8], new: &[u8]) -> Vec<u8> {
        let old_view = BundleView::parse(old, ReadBudget::default()).expect("old parses");
        let new_view = BundleView::parse(new, ReadBudget::default()).expect("new parses");
        let artifact = BundlePatchArtifact::from_views(&old_view, &new_view).expect("patch builds");
        encode_patch_bundle(&artifact).expect("patch encodes")
    }

    fn fixture_bundle_with(display_text: &str, image_bytes: &[u8]) -> ArcweftBundle {
        let line = RuntimeLineId::from_runtime_line_value("line.opening").expect("runtime line id");
        let flow = FlowRuntimeId::from_runtime_target_value("flow.main").expect("flow runtime id");
        let template = DialogueContentFragmentTemplate::try_new_canonical(
            arcweft_core::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
                .expect("template identity"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            RichTextDocument::new(vec![RichTextNode::Text {
                text: display_text.to_owned(),
            }]),
        )
        .expect("dialogue template");
        let mut builder = RuntimePlanBuilder::new();
        let unit_result = arcweft_core::plan::RuntimeDialogueResultTargetSeed::discard(
            arcweft_core::pattern::RuntimeCheckedType::Unit.semantic_identity_digest(),
        );
        let character = arcweft_character::id::CharacterId::try_new("character.fixture")
            .expect("fixture character ID");
        builder
            .admit_type_batch(
                [arcweft_core::plan::RuntimePlanTypeSeed::new(
                    unit_result.ty(),
                    arcweft_core::plan::RuntimePlanTypeProjection::Unit,
                )],
                [],
            )
            .expect("unit result type admits");
        crate::character_dialogue_generation_test_support::admit_generation_types(
            &mut builder,
            &character,
        );
        let content_template_seed =
            arcweft_core::plan::RuntimeDialogueContentTemplateManifestSeed {
                id: template.id(),
                digest: template.digest(),
                slots: Box::default(),
                effects: Box::default(),
            };
        let registered_content_template =
            arcweft_core::plan::RuntimeDialogueContentTemplateKey::new(
                content_template_seed.id,
                content_template_seed.digest,
            );
        builder
            .register_dialogue_content_template_seed(content_template_seed)
            .expect("fixture template declaration admits");
        let content = builder
            .push_dialogue_content_seed(RuntimeDialogueContentPlanSeed {
                line: line.clone(),
                template: registered_content_template,
                values: Box::default(),
                effect_sites: Box::default(),
                marks: Box::default(),
                effect_site_count: Default::default(),
            })
            .expect("dialogue content admits");
        let line_task_group = builder
            .push_line_task_group_seed(arcweft_core::plan::RuntimeLineTaskGroupSeed {
                initial_inputs: Box::new([]),
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                definition:
                    arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                        [71; 32],
                    ),
                activation_ops: vec![RuntimeFlowOpSeed::CommitDialogueResult {
                    value: arcweft_core::plan::RuntimeExprSeed::new(
                        unit_result.ty(),
                        arcweft_core::plan::RuntimeExprSeedKind::Value(
                            arcweft_core::value::RuntimeValue::Unit,
                        ),
                    ),
                }],
                result_type: unit_result.ty(),
                handle_sites: Box::default(),
                root: arcweft_core::plan::RuntimeLineTaskNodeSeed::Action(Vec::new()),
                cancel_rules: Box::default(),
                cleanup_completed: Vec::new(),
                cleanup_cancelled: Vec::new(),
                cleanup_failed: Vec::new(),
                cleanup_policy: Default::default(),
            })
            .expect("line-task group admits");
        builder
            .attach_line_task_group_seed(&content, &line_task_group)
            .expect("line-task group attaches to dialogue content");
        builder
            .admit_type_batch(
                [arcweft_core::plan::RuntimePlanTypeSeed::new(
                    arcweft_core::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
                    arcweft_core::plan::RuntimePlanTypeProjection::String,
                )],
                [],
            )
            .expect("Flow result type admits");
        builder
            .push_flow_seed(RuntimeFlowSeed::new(
                flow.clone(),
                arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                    arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                        [61; 32],
                    ),
                    None,
                    Box::new([]),
                    arcweft_core::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
                    arcweft_core::plan::RuntimeEffectSet::empty(),
                ),
                arcweft_core::plan::RuntimeExecutableBodySeed {
                    effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                    ops: (vec![
                    RuntimeFlowOpSeed::Dialogue {
                        target:
                            crate::character_dialogue_generation_test_support::factory_expression(
                                &character,
                            ),
                        content,
                        result: unit_result,
                    },
                    RuntimeFlowOpSeed::Return("done".to_owned()),
                ])
                    .into_boxed_slice(),
                },
            ))
            .expect("flow admits");
        builder
            .push_flow_schema(RuntimeFlowSchema {
                flow: flow.clone(),
                parameters: Vec::new(),
            })
            .expect("flow schema admits");
        builder
            .push_flow_executable(RuntimeFlowExecutable {
                flow: flow.clone(),
                contract: FlowContractHash::from_bytes([0x74; 32]),
                controller: None,
            })
            .expect("flow executable admits");
        builder
            .push_entry(arcweft_core::plan::RuntimeEntrySpec {
                id: arcweft_core::plan::EntryRuntimeId::from_source_entity_body("entry.main")
                    .expect("test entry ID is valid"),
                kind: arcweft_core::plan::RuntimeEntryKind::Cli,
                binding: arcweft_core::entry::EntryBindingIdentity::from_bytes([1; 32]),
                target: arcweft_core::plan::RuntimeEntryTarget::Flow(flow),
                roles: arcweft_core::entry::RuntimeEntryRoles::None,
            })
            .expect("entry admits");
        let plan = builder.finish().expect("runtime plan is valid");
        let source_map = source_map("windowed-runtime-owner.arcw", "flow main { ... }");
        let spec = DialogueContentSpec::try_new(
            line,
            TextKey::try_new("text.opening").expect("text key"),
            &template,
            crate::test_character_plan(),
            arcweft_text_model::DialoguePresentationSnapshot::new(
                crate::test_dialogue_profile(),
                crate::test_dialogue_profile_revision(),
            ),
            source_map
                .primary_document()
                .expect("fixture source map retains its source")
                .product_source_ref(),
        )
        .expect("dialogue spec");
        let dialogue_content =
            DialogueContentCatalog::try_from_records_and_templates(vec![spec], vec![template])
                .expect("final dialogue content catalog");
        let product_awbc =
            AwbcLowerer::new(&plan, &dialogue_content, "windowed-runtime-owner.arcw")
                .lower()
                .expect("product AWBC lowers")
                .program;
        let bundle = ArcweftBundle::try_new(
            BundleManifest {
                profile_id: None,
                profile_kind: None,
                entry: Some("entry.main".to_owned()),
                adapter: None,
                locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
                adapter_manifest_ids: Vec::new(),
                required_host_calls: Vec::new(),
                runtime: BundleRuntimeSummary {
                    artifact_fingerprint: fixture_runtime_artifact_fingerprint(),
                    entry_flow: Some("flow.main".to_owned()),
                    flows: product_awbc.flow_executables.len(),
                    bytecode_instructions: product_awbc.instructions.len(),
                    line_task_groups: product_awbc.line_task_groups.len(),
                    stream_plans: product_awbc.stream_plans.len(),
                },
            },
            source_map,
            product_awbc,
            dialogue_content,
        )
        .expect("standard dialogue source joins source map")
        .with_character_presentation_catalog(crate::test_character_catalog())
        .with_virtual_files([BundleVirtualFile {
            space: BundleVirtualFileSpace::Asset,
            path: "sprite.png".to_owned(),
            bytes: image_bytes.to_vec(),
        }])
        .with_image_assets([BundleImageAsset {
            id: "sprite".to_owned(),
            file: BundleVirtualFileRef {
                space: BundleVirtualFileSpace::Asset,
                path: "sprite.png".to_owned(),
            },
            format: BundleImageFormat::Png,
            animation: BundleImageAnimation::Static,
            dimensions: Some(BundleImageDimensions {
                width: 1,
                height: 1,
            }),
        }])
        .with_image_objects([fixture_image_object()]);
        crate::character_dialogue_generation_test_support::with_generation(
            bundle,
            character,
            crate::test_dialogue_profile_revision(),
        )
    }

    fn source_map(label: &str, text: &str) -> SourceMapSection {
        let document = SourceDocument::try_new(
            SourceDocumentId::try_new(label).expect("source ID"),
            SourceName::path(label),
            text,
        )
        .expect("source document");
        SourceMapSection::try_from_documents(&[&document]).expect("source map")
    }

    fn fixture_image_object() -> PresentationImage {
        PresentationImage {
            occurrence: None,
            id: "sprite.object".to_owned(),
            asset: "sprite".to_owned(),
            target: None,
            layer: None,
            view: None,
            containing_scroll_region: None,
            bounds: PresentationImageBounds {
                x_milli: 0,
                y_milli: 0,
                width_milli: 1000,
                height_milli: 1000,
            },
            placement: None,
            fit: ImageObjectFit::Stretch,
            alignment: ImageObjectAlignment::try_new(500, 500).expect("valid fixture alignment"),
            playback: ImageObjectPlayback::from_parts(0, 1000, None, None),
            transform: ImageObjectTransform {
                m11_milli: 1000,
                m12_milli: 0,
                m21_milli: 0,
                m22_milli: 1000,
                tx_milli: 0,
                ty_milli: 0,
            },
            depth_milli: 0,
            opacity_milli: 1000,
            actions: Vec::new(),
            params: std::collections::BTreeMap::default(),
            proxies: Vec::new(),
            visible: true,
        }
    }

    fn fixture_image_probe_viewport() -> RenderViewport {
        RenderViewport {
            logical_width: 1.0,
            logical_height: 1.0,
            physical_width: 1,
            physical_height: 1,
            scale_factor: 1.0,
        }
    }
}
