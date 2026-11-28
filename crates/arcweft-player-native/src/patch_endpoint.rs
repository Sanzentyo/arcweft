//! In-process dev patch endpoint for native player hosts.

use arcweft_bundle::BundleArtifact;
use arcweft_bundle::container::BundleDigest;
use arcweft_bundle::patch::{PatchBundleError, PatchCompatibility, decode_patch_bundle};
use arcweft_core::task::GenerationId;
use arcweft_runtime_driver::session::{
    BundleHotSwapError, BundleHotSwapReport, BundlePatchReadinessReport, BundleSession,
    BundleSessionError, BundleSessionOptions, PreparedBundlePatchRestart,
};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub use arcweft_runtime_driver::session::PreparedBundlePatch as NativePreparedPatch;

pub const PATCH_TRANSPORT_SCHEMA_VERSION: u32 = 1;

/// In-process patch endpoint for an AWFB-backed native player session.
///
/// The endpoint owns the active base AWFB bytes because patch materialization is
/// defined against the previous container bytes, not only the decoded bundle.
#[derive(Debug)]
pub struct NativePatchEndpoint {
    base_awfb_bytes: Vec<u8>,
    options: BundleSessionOptions,
    session: BundleSession,
}

/// Result of applying a patch through the native player endpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativePatchOutcome {
    Noop {
        generation: GenerationId,
        content_root: BundleDigest,
    },
    Applied {
        report: BundleHotSwapReport,
        content_root: BundleDigest,
    },
    Restarted {
        generation: GenerationId,
        compatibility: PatchCompatibility,
        content_root: BundleDigest,
    },
}

/// Error raised by the native in-process patch endpoint.
#[derive(Debug, Error)]
pub enum NativePatchEndpointError {
    #[error("failed to start native patch endpoint session: {0}")]
    Session(#[from] BundleSessionError),
    #[error("failed to decode AWFB patch bundle: {0}")]
    DecodePatch(#[source] PatchBundleError),
    #[error("patch is not ready for the active native session: {0}")]
    InspectPatch(#[source] BundleHotSwapError),
    #[error("failed to materialize patch target: {0}")]
    MaterializePatch(#[source] PatchBundleError),
    #[error("failed to apply live patch: {0}")]
    LiveApply(#[source] BundleHotSwapError),
    #[error("failed to restart native session from patch target: {0}")]
    Restart(#[source] BundleSessionError),
    #[error("failed to read patch transport file {path}: {message}")]
    ReadTransport { path: PathBuf, message: String },
    #[error("failed to read patch bundle file {path}: {message}")]
    ReadPatch { path: PathBuf, message: String },
    #[error("failed to decode patch transport JSON: {0}")]
    DecodeTransport(#[source] serde_json::Error),
    #[error("unsupported patch transport schema version {actual}; expected {expected}")]
    UnsupportedTransportSchema { actual: u32, expected: u32 },
    #[error("patch transport runner `{0}` is not supported by the native player endpoint")]
    UnsupportedTransportRunner(String),
    #[error("patch transport field `{field}` must not be empty")]
    EmptyTransportField { field: &'static str },
    #[error(
        "patch transport action `{actual:?}` does not match compatibility `{compatibility:?}`; expected `{expected:?}`"
    )]
    TransportActionMismatch {
        actual: NativePatchTransportAction,
        expected: NativePatchTransportAction,
        compatibility: PatchCompatibility,
    },
    #[error("patch transport {field} root mismatch: envelope {envelope}, artifact {artifact}")]
    TransportRootMismatch {
        field: &'static str,
        envelope: BundleDigest,
        artifact: BundleDigest,
    },
    #[error(
        "patch transport compatibility mismatch: envelope `{envelope}`, artifact `{artifact:?}`"
    )]
    TransportCompatibilityMismatch {
        envelope: String,
        artifact: PatchCompatibility,
    },
    #[error("patch transport operation count mismatch: envelope {envelope}, artifact {artifact}")]
    TransportOperationCountMismatch { envelope: usize, artifact: usize },
    #[error("invalid patch transport digest `{value}`")]
    InvalidTransportDigest { value: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct NativePatchTransportEnvelope {
    schema_version: u32,
    runner: String,
    source: String,
    target_bundle: String,
    patch_bundle: String,
    base_content_root: String,
    target_content_root: String,
    compatibility: String,
    operation_count: usize,
    action: NativePatchTransportAction,
}

/// Apply/restart action recorded in a local dev patch transport sidecar.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum NativePatchTransportAction {
    ApplyPatch,
    RestartPlayer,
}

impl NativePatchTransportEnvelope {
    /// Decodes and validates a local development patch transport envelope.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, NativePatchEndpointError> {
        let envelope: Self =
            serde_json::from_slice(bytes).map_err(NativePatchEndpointError::DecodeTransport)?;
        envelope.validate_header()?;
        Ok(envelope)
    }

    /// Returns the requested transport action.
    pub const fn action(&self) -> NativePatchTransportAction {
        self.action
    }

    /// Returns the source label recorded in the transport sidecar.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Returns the referenced target bundle path string.
    pub fn target_bundle(&self) -> &str {
        &self.target_bundle
    }

    /// Returns the referenced patch bundle path string.
    pub fn patch_bundle(&self) -> &str {
        &self.patch_bundle
    }

    /// Parses the envelope's base content root digest.
    pub fn base_content_root(&self) -> Result<BundleDigest, NativePatchEndpointError> {
        parse_transport_digest(&self.base_content_root)
    }

    /// Parses the envelope's target content root digest.
    pub fn target_content_root(&self) -> Result<BundleDigest, NativePatchEndpointError> {
        parse_transport_digest(&self.target_content_root)
    }

    /// Resolves the sidecar's patch bundle path relative to the sidecar directory.
    pub fn resolved_patch_bundle_path(&self, base_dir: &Path) -> PathBuf {
        resolve_transport_path(base_dir, &self.patch_bundle)
    }

    /// Resolves the sidecar's target bundle path relative to the sidecar directory.
    pub fn resolved_target_bundle_path(&self, base_dir: &Path) -> PathBuf {
        resolve_transport_path(base_dir, &self.target_bundle)
    }

    fn validate_header(&self) -> Result<(), NativePatchEndpointError> {
        if self.schema_version != PATCH_TRANSPORT_SCHEMA_VERSION {
            return Err(NativePatchEndpointError::UnsupportedTransportSchema {
                actual: self.schema_version,
                expected: PATCH_TRANSPORT_SCHEMA_VERSION,
            });
        }
        if !matches!(self.runner.as_str(), "native" | "headless" | "auto") {
            return Err(NativePatchEndpointError::UnsupportedTransportRunner(
                self.runner.clone(),
            ));
        }
        for (field, value) in [
            ("source", self.source.as_str()),
            ("target_bundle", self.target_bundle.as_str()),
            ("patch_bundle", self.patch_bundle.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(NativePatchEndpointError::EmptyTransportField { field });
            }
        }
        Ok(())
    }
}

impl NativePatchTransportAction {
    /// Stable transport label used in sidecar JSON.
    pub const fn label(self) -> &'static str {
        match self {
            Self::ApplyPatch => "apply_patch",
            Self::RestartPlayer => "restart_player",
        }
    }

    /// Returns the action expected for a patch compatibility class.
    pub const fn for_compatibility(compatibility: PatchCompatibility) -> Self {
        match compatibility {
            PatchCompatibility::ContentOnly | PatchCompatibility::CodeCompatible => {
                Self::ApplyPatch
            }
            PatchCompatibility::CodeGenerational | PatchCompatibility::RestartRequired => {
                Self::RestartPlayer
            }
        }
    }
}

impl NativePatchEndpoint {
    pub(crate) fn with_restored_session(
        base_awfb_bytes: Vec<u8>,
        options: BundleSessionOptions,
        session: BundleSession,
    ) -> Self {
        Self {
            base_awfb_bytes,
            options,
            session,
        }
    }

    /// Starts an AWFB-backed player session that can receive patch bundles.
    pub fn from_awfb_bytes(
        base_awfb_bytes: Vec<u8>,
        options: BundleSessionOptions,
    ) -> Result<Self, NativePatchEndpointError> {
        Self::from_awfb_bytes_with_bundle(base_awfb_bytes, options).map(|(endpoint, _)| endpoint)
    }

    pub(crate) fn from_awfb_bytes_with_bundle(
        base_awfb_bytes: Vec<u8>,
        options: BundleSessionOptions,
    ) -> Result<(Self, BundleArtifact), NativePatchEndpointError> {
        let (session, artifact) =
            BundleSession::from_awfb_bytes_with_bundle(&base_awfb_bytes, options.clone())?;
        Ok((
            Self {
                base_awfb_bytes,
                options,
                session,
            },
            artifact,
        ))
    }

    pub const fn session(&self) -> &BundleSession {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut BundleSession {
        &mut self.session
    }

    pub const fn options(&self) -> &BundleSessionOptions {
        &self.options
    }

    pub fn active_content_root(&self) -> Option<BundleDigest> {
        self.session.active_container_content_root()
    }

    pub fn active_awfb_bytes(&self) -> &[u8] {
        &self.base_awfb_bytes
    }

    pub fn inspect_patch_bytes(
        &self,
        patch_awfb_bytes: &[u8],
    ) -> Result<BundlePatchReadinessReport, NativePatchEndpointError> {
        self.session
            .inspect_hot_swap_patch_bytes(patch_awfb_bytes)
            .map_err(NativePatchEndpointError::InspectPatch)
    }

    /// Applies a patch live when possible, otherwise restarts the owned session.
    pub fn apply_patch_bytes(
        &mut self,
        patch_awfb_bytes: &[u8],
    ) -> Result<NativePatchOutcome, NativePatchEndpointError> {
        let prepared = self.prepare_patch_bytes(patch_awfb_bytes)?;
        self.apply_prepared_patch(prepared)
    }

    /// Materializes and verifies a patch without mutating the endpoint.
    pub fn prepare_patch_bytes(
        &self,
        patch_awfb_bytes: &[u8],
    ) -> Result<NativePreparedPatch, NativePatchEndpointError> {
        self.session
            .prepare_hot_swap_patch_bytes(&self.base_awfb_bytes, patch_awfb_bytes)
            .map_err(|error| match error {
                BundleHotSwapError::DecodePatch(error) => {
                    NativePatchEndpointError::DecodePatch(error)
                }
                BundleHotSwapError::MaterializePatch(error) => {
                    NativePatchEndpointError::MaterializePatch(error)
                }
                other => NativePatchEndpointError::InspectPatch(other),
            })
    }

    /// Commits a previously materialized target to the owned session.
    pub fn apply_prepared_patch(
        &mut self,
        prepared: NativePreparedPatch,
    ) -> Result<NativePatchOutcome, NativePatchEndpointError> {
        self.apply_prepared_patch_with_restart(prepared, None)
    }

    pub(crate) fn apply_prepared_patch_with_restart(
        &mut self,
        prepared: NativePreparedPatch,
        restart: Option<PreparedBundlePatchRestart>,
    ) -> Result<NativePatchOutcome, NativePatchEndpointError> {
        let content_root = prepared.target_content_root();
        match self.session.hot_swap_prepared_patch(&prepared) {
            Ok(report) if prepared.is_noop() => Ok(NativePatchOutcome::Noop {
                generation: report.generation,
                content_root,
            }),
            Ok(report) => {
                self.base_awfb_bytes = prepared.into_target_awfb_bytes();
                Ok(NativePatchOutcome::Applied {
                    report,
                    content_root,
                })
            }
            Err(BundleHotSwapError::RestartRequired { compatibility }) => {
                let restart = match restart {
                    Some(restart) => restart,
                    None => self
                        .session
                        .prepare_patch_restart(&prepared)
                        .map_err(|error| match error {
                            BundleHotSwapError::Session(error) => {
                                NativePatchEndpointError::Restart(error)
                            }
                            other => NativePatchEndpointError::LiveApply(other),
                        })?,
                };
                let session = restart
                    .into_session(&prepared)
                    .map_err(NativePatchEndpointError::LiveApply)?;
                let generation = session.active_generation().id;
                self.base_awfb_bytes = prepared.into_target_awfb_bytes();
                self.session = session;
                Ok(NativePatchOutcome::Restarted {
                    generation,
                    compatibility: compatibility.patch_compatibility(),
                    content_root,
                })
            }
            Err(error) => Err(NativePatchEndpointError::LiveApply(error)),
        }
    }

    /// Applies a watch-transport sidecar emitted by `arcw run --watch`.
    pub fn apply_patch_transport_path(
        &mut self,
        transport_path: &Path,
    ) -> Result<NativePatchOutcome, NativePatchEndpointError> {
        let bytes =
            fs::read(transport_path).map_err(|error| NativePatchEndpointError::ReadTransport {
                path: transport_path.to_path_buf(),
                message: error.to_string(),
            })?;
        let base_dir = transport_path.parent().unwrap_or_else(|| Path::new("."));
        self.apply_patch_transport_json_bytes(&bytes, base_dir)
    }

    /// Applies a decoded watch-transport JSON payload using `base_dir` for
    /// relative sidecar paths.
    pub fn apply_patch_transport_json_bytes(
        &mut self,
        bytes: &[u8],
        base_dir: &Path,
    ) -> Result<NativePatchOutcome, NativePatchEndpointError> {
        let patch_bytes = Self::patch_bytes_from_transport_json_bytes(bytes, base_dir)?;
        self.apply_patch_bytes(&patch_bytes)
    }

    /// Decodes a watch-transport JSON payload and returns the referenced patch bytes.
    ///
    /// Windowed owners use this to validate the materialized target image catalog
    /// before mutating the live endpoint at the frame-safe commit boundary.
    pub fn patch_bytes_from_transport_json_bytes(
        bytes: &[u8],
        base_dir: &Path,
    ) -> Result<Vec<u8>, NativePatchEndpointError> {
        let envelope = NativePatchTransportEnvelope::from_json_bytes(bytes)?;
        Self::patch_bytes_from_transport_envelope(&envelope, base_dir)
    }

    fn patch_bytes_from_transport_envelope(
        envelope: &NativePatchTransportEnvelope,
        base_dir: &Path,
    ) -> Result<Vec<u8>, NativePatchEndpointError> {
        let patch_path = envelope.resolved_patch_bundle_path(base_dir);
        let patch_bytes =
            fs::read(&patch_path).map_err(|error| NativePatchEndpointError::ReadPatch {
                path: patch_path,
                message: error.to_string(),
            })?;
        validate_transport_patch_metadata(envelope, &patch_bytes)?;
        Ok(patch_bytes)
    }
}

fn validate_transport_patch_metadata(
    envelope: &NativePatchTransportEnvelope,
    patch_bytes: &[u8],
) -> Result<(), NativePatchEndpointError> {
    let artifact =
        decode_patch_bundle(patch_bytes).map_err(NativePatchEndpointError::DecodePatch)?;
    let base = parse_transport_digest(&envelope.base_content_root)?;
    let target = parse_transport_digest(&envelope.target_content_root)?;
    if base != artifact.manifest.base_content_root {
        return Err(NativePatchEndpointError::TransportRootMismatch {
            field: "base_content_root",
            envelope: base,
            artifact: artifact.manifest.base_content_root,
        });
    }
    if target != artifact.manifest.target_content_root {
        return Err(NativePatchEndpointError::TransportRootMismatch {
            field: "target_content_root",
            envelope: target,
            artifact: artifact.manifest.target_content_root,
        });
    }
    if envelope.compatibility != artifact.manifest.compatibility.label() {
        return Err(NativePatchEndpointError::TransportCompatibilityMismatch {
            envelope: envelope.compatibility.clone(),
            artifact: artifact.manifest.compatibility,
        });
    }
    if envelope.operation_count != artifact.plan.operations.len() {
        return Err(NativePatchEndpointError::TransportOperationCountMismatch {
            envelope: envelope.operation_count,
            artifact: artifact.plan.operations.len(),
        });
    }
    let expected_action =
        NativePatchTransportAction::for_compatibility(artifact.manifest.compatibility);
    if envelope.action != expected_action {
        return Err(NativePatchEndpointError::TransportActionMismatch {
            actual: envelope.action,
            expected: expected_action,
            compatibility: artifact.manifest.compatibility,
        });
    }
    Ok(())
}

fn resolve_transport_path(base_dir: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() || path.exists() {
        path
    } else {
        base_dir.join(path)
    }
}

fn parse_transport_digest(value: &str) -> Result<BundleDigest, NativePatchEndpointError> {
    let mut bytes = [0; 32];
    if value.len() != 64 {
        return Err(NativePatchEndpointError::InvalidTransportDigest {
            value: value.to_owned(),
        });
    }
    for (index, byte) in bytes.iter_mut().enumerate() {
        let start = index.saturating_mul(2);
        let hex = &value[start..start + 2];
        *byte = u8::from_str_radix(hex, 16).map_err(|_| {
            NativePatchEndpointError::InvalidTransportDigest {
                value: value.to_owned(),
            }
        })?;
    }
    Ok(BundleDigest::from_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_bundle::container::{BundleView, ReadBudget};
    use arcweft_bundle::patch::{BundlePatchArtifact, encode_patch_bundle};
    use arcweft_bundle::resource_codec::SourceMapSection;
    use arcweft_bundle::{ArcweftBundle, BundleFormat, BundleManifest, BundleRuntimeSummary};
    use arcweft_core::entry::{FlowContractHash, RuntimeFlowExecutable, RuntimeFlowSchema};
    use arcweft_core::plan::{
        FlowRuntimeId, RuntimeDialogueContentPlanSeed, RuntimeFlowOpSeed, RuntimeFlowSeed,
        RuntimeLineId, RuntimePlanBuilder,
    };
    use arcweft_id::TextKey;
    use arcweft_runtime_driver::clock::RuntimeClockStep;
    use arcweft_runtime_driver::session::{BundleEntryStart, BundleStepInput};
    use arcweft_runtime_driver::swap::SwapCompatibility;
    use arcweft_runtime_plan::awbc_lower::AwbcLowerer;
    use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
    use arcweft_text_model::{
        DialogueContentCatalog, DialogueContentFragmentTemplate, DialogueContentSpec,
        RichTextDocument, RichTextNode,
    };
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture_runtime_artifact_fingerprint() -> arcweft_core::effect::RuntimeArtifactFingerprint {
        arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
            .expect("fixture runtime artifact fingerprint is non-zero")
    }

    #[test]
    fn native_patch_endpoint_applies_content_patch_live() {
        let old = fixture_bundle_with("Old text", false);
        let new = fixture_bundle_with("New text", false);
        let old_bytes = awfb_bytes(&old);
        let new_bytes = awfb_bytes(&new);
        let patch_bytes = patch_bytes(&old_bytes, &new_bytes);
        let new_root = awfb_root(&new_bytes);
        let mut endpoint =
            NativePatchEndpoint::from_awfb_bytes(old_bytes, BundleSessionOptions::default())
                .expect("endpoint starts");

        let prepared = endpoint
            .prepare_patch_bytes(&patch_bytes)
            .expect("content patch prepares");
        assert_eq!(prepared.target_awfb_bytes(), new_bytes);
        assert_eq!(prepared.target_content_root(), new_root);
        assert_eq!(prepared.compatibility(), PatchCompatibility::CodeCompatible);
        let outcome = endpoint
            .apply_prepared_patch(prepared)
            .expect("prepared content patch applies");

        assert!(
            matches!(
                &outcome,
                NativePatchOutcome::Applied {
                    report: BundleHotSwapReport {
                        compatibility: SwapCompatibility::CodeCompatible,
                        ..
                    },
                    content_root,
                } if *content_root == new_root
            ),
            "unexpected content patch outcome: {outcome:?}"
        );
        assert_eq!(endpoint.active_content_root(), Some(new_root));
        endpoint
            .session_mut()
            .start_foreground_entry_on_current_generation(BundleEntryStart::session_default())
            .expect("patched content entry starts");
        let step = crate::test_step_until_dialogue_stage(endpoint.session_mut(), 16);
        assert_eq!(
            step.presentation
                .dialogue
                .latest_active()
                .and_then(|(_, entry)| entry.current_stage())
                .map(arcweft_text_model::LineDisplayStage::text),
            Some("New text")
        );
    }

    #[test]
    fn native_prepared_patch_rejects_a_stale_endpoint_generation() {
        let old = fixture_bundle_with("Old text", false);
        let new = fixture_bundle_with("New text", false);
        let old_bytes = awfb_bytes(&old);
        let new_bytes = awfb_bytes(&new);
        let patch_bytes = patch_bytes(&old_bytes, &new_bytes);
        let source_endpoint =
            NativePatchEndpoint::from_awfb_bytes(old_bytes, BundleSessionOptions::default())
                .expect("source endpoint starts");
        let prepared = source_endpoint
            .prepare_patch_bytes(&patch_bytes)
            .expect("patch prepares against source generation");
        let mut stale_endpoint =
            NativePatchEndpoint::from_awfb_bytes(new_bytes, BundleSessionOptions::default())
                .expect("stale endpoint starts");

        let error = stale_endpoint
            .apply_prepared_patch(prepared)
            .expect_err("prepared patch cannot apply to another active root");

        assert!(matches!(
            error,
            NativePatchEndpointError::LiveApply(BundleHotSwapError::WrongPatchBaseArtifact { .. })
        ));
    }

    #[test]
    fn native_prepared_patch_rejects_same_root_from_a_different_artifact() {
        let base = fixture_bundle_with("Old text", false);
        let mut other_base = base.clone();
        other_base.manifest.profile_id = Some("other-base".to_owned());
        let target = fixture_bundle_with("New text", false);
        let base_bytes = awfb_bytes(&base);
        let other_base_bytes = awfb_bytes(&other_base);
        let target_bytes = awfb_bytes(&target);
        let base_view = BundleView::parse(&base_bytes, ReadBudget::default()).expect("base parses");
        let other_base_view =
            BundleView::parse(&other_base_bytes, ReadBudget::default()).expect("other base parses");
        assert_eq!(base_view.content_root(), other_base_view.content_root());
        assert_ne!(
            base_view.artifact_identity(),
            other_base_view.artifact_identity()
        );

        let patch_bytes = patch_bytes(&base_bytes, &target_bytes);
        let source_endpoint =
            NativePatchEndpoint::from_awfb_bytes(base_bytes, BundleSessionOptions::default())
                .expect("source endpoint starts");
        let prepared = source_endpoint
            .prepare_patch_bytes(&patch_bytes)
            .expect("patch prepares against its exact base artifact");
        let mut other_endpoint =
            NativePatchEndpoint::from_awfb_bytes(other_base_bytes, BundleSessionOptions::default())
                .expect("other endpoint starts");

        let error = other_endpoint
            .apply_prepared_patch(prepared)
            .expect_err("equal section roots do not make distinct artifacts interchangeable");

        assert!(matches!(
            error,
            NativePatchEndpointError::LiveApply(BundleHotSwapError::WrongPatchBaseArtifact { .. })
        ));
    }

    #[test]
    fn native_prepared_patch_is_bound_to_the_original_session_generation() {
        let base = awfb_bytes(&fixture_bundle_with("Original", false));
        let target = awfb_bytes(&fixture_bundle_with("Replacement", false));
        let bytes = patch_bytes(&base, &target);
        let options = BundleSessionOptions::default();
        let mut original =
            NativePatchEndpoint::from_awfb_bytes(base.clone(), options.clone()).unwrap();
        let mut independent = NativePatchEndpoint::from_awfb_bytes(base.clone(), options).unwrap();

        let prepared = original.prepare_patch_bytes(&bytes).unwrap();
        assert!(matches!(
            independent.apply_prepared_patch(prepared),
            Err(NativePatchEndpointError::LiveApply(
                BundleHotSwapError::WrongPreparedPatchGeneration { .. }
            ))
        ));
        assert_eq!(independent.active_awfb_bytes(), base);
        assert!(matches!(
            original.apply_patch_bytes(&bytes),
            Ok(NativePatchOutcome::Applied { .. })
        ));
        assert_eq!(original.active_awfb_bytes(), target);
    }

    #[test]
    fn native_noop_patch_validates_without_replacing_active_bytes() {
        let bundle = fixture_bundle_with("Dialogue text", false);
        let bundle_bytes = awfb_bytes(&bundle);
        let patch_bytes = patch_bytes(&bundle_bytes, &bundle_bytes);
        let content_root = awfb_root(&bundle_bytes);
        let mut endpoint = NativePatchEndpoint::from_awfb_bytes(
            bundle_bytes.clone(),
            BundleSessionOptions::default(),
        )
        .expect("endpoint starts");

        let outcome = endpoint
            .apply_patch_bytes(&patch_bytes)
            .expect("verified noop applies");

        assert!(matches!(
            outcome,
            NativePatchOutcome::Noop {
                content_root: actual,
                ..
            } if actual == content_root
        ));
        assert_eq!(endpoint.active_awfb_bytes(), bundle_bytes);
    }

    #[test]
    fn native_manifest_only_patch_replaces_the_active_artifact() {
        let base = fixture_bundle_with("Dialogue text", false);
        let mut target = base.clone();
        target.manifest.profile_id = Some("renamed-source".to_owned());
        let base_bytes = awfb_bytes(&base);
        let target_bytes = awfb_bytes(&target);
        let base_view = BundleView::parse(&base_bytes, ReadBudget::default()).expect("base parses");
        let target_view =
            BundleView::parse(&target_bytes, ReadBudget::default()).expect("target parses");
        assert_eq!(base_view.content_root(), target_view.content_root());
        assert_ne!(
            base_view.artifact_identity(),
            target_view.artifact_identity()
        );
        let target_identity = target_view.artifact_identity();
        let patch_bytes = patch_bytes(&base_bytes, &target_bytes);
        assert_eq!(patch_operation_count(&patch_bytes), 0);
        let mut endpoint = NativePatchEndpoint::from_awfb_bytes(
            base_bytes.clone(),
            BundleSessionOptions::default(),
        )
        .expect("endpoint starts");

        let outcome = endpoint
            .apply_patch_bytes(&patch_bytes)
            .expect("manifest-only patch applies");

        assert!(matches!(
            outcome,
            NativePatchOutcome::Applied {
                report: BundleHotSwapReport {
                    generation,
                    compatibility: SwapCompatibility::ContentOnly,
                },
                content_root,
            } if generation == GenerationId::new(1)
                && content_root == target_identity.content_root
        ));
        assert_eq!(endpoint.active_awfb_bytes(), target_bytes);
        assert_ne!(endpoint.active_awfb_bytes(), base_bytes);
        assert_eq!(
            endpoint.session().source_label(),
            "native-patch.arcw",
            "manifest-only metadata cannot replace SourceMap-owned source identity"
        );
        assert_eq!(
            endpoint.session().active_container_artifact_identity(),
            Some(target_identity)
        );
    }

    #[test]
    fn native_patch_endpoint_applies_code_compatible_patch_target() {
        let old = fixture_bundle_with("done", true);
        let new = fixture_bundle_with("changed", true);
        let old_bytes = awfb_bytes(&old);
        let new_bytes = awfb_bytes(&new);
        let patch_bytes = patch_bytes(&old_bytes, &new_bytes);
        let new_root = awfb_root(&new_bytes);
        let mut endpoint =
            NativePatchEndpoint::from_awfb_bytes(old_bytes, BundleSessionOptions::default())
                .expect("endpoint starts");

        let outcome = endpoint
            .apply_patch_bytes(&patch_bytes)
            .expect("generational patch applies");

        assert!(
            matches!(
                outcome,
                NativePatchOutcome::Applied {
                    report: BundleHotSwapReport {
                        generation,
                        compatibility: SwapCompatibility::CodeCompatible,
                    },
                    content_root,
                } if generation == GenerationId::new(1) && content_root == new_root
            ),
            "unexpected code-compatible patch outcome: {outcome:?}"
        );
        assert_eq!(endpoint.active_content_root(), Some(new_root));

        endpoint
            .session_mut()
            .start_foreground_entry_on_current_generation(BundleEntryStart::session_default())
            .expect("new entry binds to generational patch target");
        let step = endpoint.session_mut().step_with_clock(
            RuntimeClockStep::from_millis(1, 16).expect("clock"),
            BundleStepInput::default(),
        );
        assert!(step.finished);
        assert!(step.status_label.contains("changed"));
    }

    #[test]
    fn native_patch_endpoint_applies_watch_transport_sidecar() {
        let old = fixture_bundle_with("Old text", false);
        let new = fixture_bundle_with("New text", false);
        let old_bytes = awfb_bytes(&old);
        let new_bytes = awfb_bytes(&new);
        let patch_bytes = patch_bytes(&old_bytes, &new_bytes);
        let operation_count = patch_operation_count(&patch_bytes);
        let old_root = awfb_root(&old_bytes);
        let new_root = awfb_root(&new_bytes);
        let temp_dir = temp_dir("watch-transport");
        fs::create_dir_all(&temp_dir).expect("temp dir");
        let patch_path = temp_dir.join("update.awfb");
        fs::write(&patch_path, patch_bytes).expect("patch writes");
        let transport = serde_json::json!({
            "schema_version": 1,
            "runner": "native",
            "source": "src/main.arcw",
            "target_bundle": "target.awfb",
            "patch_bundle": "update.awfb",
            "base_content_root": old_root.to_string(),
            "target_content_root": new_root.to_string(),
            "compatibility": "code-compatible",
            "operation_count": operation_count,
            "action": "apply_patch"
        });
        let mut endpoint =
            NativePatchEndpoint::from_awfb_bytes(old_bytes, BundleSessionOptions::default())
                .expect("endpoint starts");

        let outcome = endpoint
            .apply_patch_transport_json_bytes(
                &serde_json::to_vec(&transport).expect("transport encodes"),
                &temp_dir,
            )
            .expect("transport applies");
        let _ = fs::remove_dir_all(&temp_dir);

        assert!(matches!(
            outcome,
            NativePatchOutcome::Applied {
                content_root,
                ..
            } if content_root == new_root
        ));
    }

    #[test]
    fn native_patch_endpoint_rejects_mismatched_transport_action() {
        let old = fixture_bundle_with("Old text", false);
        let new = fixture_bundle_with("New text", false);
        let old_bytes = awfb_bytes(&old);
        let new_bytes = awfb_bytes(&new);
        let patch_bytes = patch_bytes(&old_bytes, &new_bytes);
        let operation_count = patch_operation_count(&patch_bytes);
        let old_root = awfb_root(&old_bytes);
        let new_root = awfb_root(&new_bytes);
        let temp_dir = temp_dir("watch-transport-action");
        fs::create_dir_all(&temp_dir).expect("temp dir");
        fs::write(temp_dir.join("update.awfb"), patch_bytes).expect("patch writes");
        let transport = serde_json::json!({
            "schema_version": 1,
            "runner": "native",
            "source": "src/main.arcw",
            "target_bundle": "target.awfb",
            "patch_bundle": "update.awfb",
            "base_content_root": old_root.to_string(),
            "target_content_root": new_root.to_string(),
            "compatibility": "code-compatible",
            "operation_count": operation_count,
            "action": "restart_player"
        });
        let mut endpoint =
            NativePatchEndpoint::from_awfb_bytes(old_bytes, BundleSessionOptions::default())
                .expect("endpoint starts");

        let error = endpoint
            .apply_patch_transport_json_bytes(
                &serde_json::to_vec(&transport).expect("transport encodes"),
                &temp_dir,
            )
            .expect_err("wrong action rejects");
        let _ = fs::remove_dir_all(&temp_dir);

        assert!(matches!(
            error,
            NativePatchEndpointError::TransportActionMismatch {
                actual: NativePatchTransportAction::RestartPlayer,
                expected: NativePatchTransportAction::ApplyPatch,
                compatibility: PatchCompatibility::CodeCompatible,
            }
        ));
    }

    #[test]
    fn native_patch_endpoint_accepts_cli_style_cwd_relative_patch_path() {
        let old = fixture_bundle_with("Old text", false);
        let new = fixture_bundle_with("New text", false);
        let old_bytes = awfb_bytes(&old);
        let new_bytes = awfb_bytes(&new);
        let patch_bytes = patch_bytes(&old_bytes, &new_bytes);
        let operation_count = patch_operation_count(&patch_bytes);
        let old_root = awfb_root(&old_bytes);
        let new_root = awfb_root(&new_bytes);
        let root = current_dir_temp_root("watch-transport-cwd");
        let patch_dir = root.join("patches");
        fs::create_dir_all(&patch_dir).expect("patch dir");
        let patch_path = patch_dir.join("update.awfb");
        fs::write(&patch_path, patch_bytes).expect("patch writes");
        let patch_value = patch_path
            .strip_prefix(std::env::current_dir().expect("cwd"))
            .expect("patch is under cwd")
            .to_string_lossy()
            .replace('\\', "/");
        let transport = serde_json::json!({
            "schema_version": 1,
            "runner": "native",
            "source": "src/main.arcw",
            "target_bundle": "target.awfb",
            "patch_bundle": patch_value,
            "base_content_root": old_root.to_string(),
            "target_content_root": new_root.to_string(),
            "compatibility": "code-compatible",
            "operation_count": operation_count,
            "action": "apply_patch"
        });
        let mut endpoint =
            NativePatchEndpoint::from_awfb_bytes(old_bytes, BundleSessionOptions::default())
                .expect("endpoint starts");

        let outcome = endpoint
            .apply_patch_transport_json_bytes(
                &serde_json::to_vec(&transport).expect("transport encodes"),
                &patch_dir,
            )
            .expect("cwd-relative transport applies");
        let _ = fs::remove_dir_all(&root);

        assert!(matches!(
            outcome,
            NativePatchOutcome::Applied {
                content_root,
                ..
            } if content_root == new_root
        ));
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

    fn patch_operation_count(patch_bytes: &[u8]) -> usize {
        decode_patch_bundle(patch_bytes)
            .expect("patch decodes")
            .plan
            .operations
            .len()
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "arcweft-native-patch-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn current_dir_temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after epoch")
            .as_nanos();
        std::env::current_dir()
            .expect("cwd")
            .join("target")
            .join("codex")
            .join(format!(
                "arcweft-native-patch-{label}-{}-{nanos}",
                std::process::id()
            ))
    }

    fn fixture_bundle_with(display_text: &str, changed_main_code: bool) -> ArcweftBundle {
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
        let main_ops = if changed_main_code {
            vec![RuntimeFlowOpSeed::Return(display_text.to_owned())]
        } else {
            vec![
                RuntimeFlowOpSeed::Dialogue {
                    target: crate::character_dialogue_generation_test_support::factory_expression(
                        &character,
                    ),
                    content,
                    result: unit_result,
                },
                RuntimeFlowOpSeed::Return("done".to_owned()),
            ]
        };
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
                    ops: (main_ops).into_boxed_slice(),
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
                contract: FlowContractHash::from_bytes([0x73; 32]),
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
        let source_map = source_map("native-patch.arcw", "flow main { ... }");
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
        let product_awbc = AwbcLowerer::new(&plan, &dialogue_content, "native-patch.arcw")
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
        .with_character_presentation_catalog(crate::test_character_catalog());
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
}
