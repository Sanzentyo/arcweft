use super::trust::{ReleaseTrustEvidence, ReleaseTrustEvidenceKind, inspect_release_trust};
use crate::cache::external_payload::{
    ExternalPayloadCacheFetchError, ExternalPayloadCacheFetchReport, fetch_carrier,
};
use arcweft_bundle::release::{
    archive::{
        AwfrArchiveError, AwfrArchiveManifest, ExternalPayloadCarrier,
        ExternalPayloadMaterializationMode,
    },
    signing_policy::{
        SigningDigestTranscript, SigningInspectionResult, SigningInspectionState, SigningPolicy,
        SigningPolicyError, SigningPolicyMode, SigningSubjectKind,
    },
};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReleaseConsumeVerificationReport {
    pub archive: String,
    pub channel: String,
    pub policy_mode: SigningPolicyMode,
    pub payload_mode: ExternalPayloadMaterializationMode,
    pub success: bool,
    pub signing: Vec<SigningInspectionResult>,
    pub payloads: Vec<ReleasePayloadInspectionResult>,
    pub trust: Vec<ReleaseTrustEvidence>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReleasePayloadInspectionResult {
    pub bundle_content_root: String,
    pub descriptor_id: String,
    pub required: bool,
    pub residency: String,
    #[serde(flatten)]
    pub state: ReleasePayloadInspectionState,
}

/// An inspection result carries evidence only for the state that produced it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ReleasePayloadInspectionState {
    MetadataOnly,
    Verified {
        fetch_report: Box<ExternalPayloadCacheFetchReport>,
    },
    MissingBytes {
        message: String,
    },
    Invalid {
        reason: ReleasePayloadRejection,
        message: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReleasePayloadRejection {
    ByteLengthMismatch {
        expected: u64,
        actual: u64,
    },
    DigestMismatch {
        expected: arcweft_bundle::container::BundleDigest,
        actual: arcweft_bundle::container::BundleDigest,
    },
    DecodeCompressedPayload,
    InvalidCarrier,
}

impl ReleasePayloadRejection {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ByteLengthMismatch { .. } => "external_payload_size_mismatch",
            Self::DigestMismatch { .. } => "external_payload_digest_mismatch",
            Self::DecodeCompressedPayload | Self::InvalidCarrier => "external_payload_invalid",
        }
    }
}

impl From<ExternalPayloadCacheFetchError> for ReleasePayloadInspectionState {
    fn from(error: ExternalPayloadCacheFetchError) -> Self {
        let message = error.to_string();
        let ExternalPayloadCacheFetchError::Archive(source) = error else {
            return Self::MissingBytes { message };
        };
        let reason = match source {
            AwfrArchiveError::ByteLengthMismatch {
                expected, actual, ..
            } => ReleasePayloadRejection::ByteLengthMismatch { expected, actual },
            AwfrArchiveError::DigestMismatch {
                expected, actual, ..
            } => ReleasePayloadRejection::DigestMismatch { expected, actual },
            AwfrArchiveError::DecodeCompressedPayload { .. } => {
                ReleasePayloadRejection::DecodeCompressedPayload
            }
            _ => ReleasePayloadRejection::InvalidCarrier,
        };
        Self::Invalid { reason, message }
    }
}

#[derive(Debug, Error)]
pub enum ReleaseConsumeVerificationError {
    #[error("failed to read AWFR archive `{path}`: {source}")]
    ReadArchive {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Archive(#[from] AwfrArchiveError),
    #[error(transparent)]
    SigningPolicy(#[from] SigningPolicyError),
}

pub fn verify_release_archive(
    archive_path: &Path,
    policy: &SigningPolicy,
    cache_root: &Path,
    payload_mode: ExternalPayloadMaterializationMode,
) -> Result<ReleaseConsumeVerificationReport, ReleaseConsumeVerificationError> {
    policy.validate()?;
    let archive_bytes =
        fs::read(archive_path).map_err(|source| ReleaseConsumeVerificationError::ReadArchive {
            path: archive_path.to_path_buf(),
            source,
        })?;
    let archive = AwfrArchiveManifest::from_json_slice(&archive_bytes)?;
    let signing = inspect_archive_signatures(policy, &archive)?;
    let payloads = archive
        .external_payloads
        .iter()
        .map(|carrier| {
            inspect_payload(
                archive_path,
                cache_root,
                carrier,
                &archive.release_manifest.fetch_policy,
                payload_mode,
            )
        })
        .collect::<Vec<_>>();
    let mut trust = inspect_release_trust(archive_path, &archive, policy);
    trust.extend(signing.iter().map(|result| signing_trust_evidence(*result)));
    trust.extend(payloads.iter().map(payload_trust_evidence));
    let success = report_success(&signing, &payloads, &trust);

    Ok(ReleaseConsumeVerificationReport {
        archive: archive_path.display().to_string(),
        channel: archive.channel.to_string(),
        policy_mode: policy.mode,
        payload_mode,
        success,
        signing,
        payloads,
        trust,
    })
}

fn inspect_archive_signatures(
    policy: &SigningPolicy,
    archive: &AwfrArchiveManifest,
) -> Result<Vec<SigningInspectionResult>, ReleaseConsumeVerificationError> {
    if archive.signatures.is_empty() {
        return Ok(vec![policy.inspect_signature_presence(
            SigningSubjectKind::AwfrReleaseArchive,
            false,
            &archive.channel,
            policy.key_epoch.min,
        )]);
    }

    let whole_file_digest = archive.unsigned_whole_file_digest()?;
    archive
        .signatures
        .iter()
        .map(|signature| {
            let mut result = policy.inspect_signature_presence(
                SigningSubjectKind::AwfrReleaseArchive,
                true,
                &archive.channel,
                signature.key_epoch,
            );
            let transcript = SigningDigestTranscript::awfr_release_archive(
                archive,
                whole_file_digest,
                &signature.signer_id,
                signature.key_epoch,
            )?;
            if signature.signing_digest != transcript.digest()? {
                result.state = SigningInspectionState::Invalid;
            }
            Ok(result)
        })
        .collect()
}

fn inspect_payload(
    archive_path: &Path,
    cache_root: &Path,
    carrier: &ExternalPayloadCarrier,
    policy: &arcweft_bundle::release::ReleaseFetchPolicy,
    payload_mode: ExternalPayloadMaterializationMode,
) -> ReleasePayloadInspectionResult {
    let state = if carrier.requires_payload_bytes(payload_mode) {
        match fetch_carrier(archive_path, carrier, policy, cache_root) {
            Ok(fetched) => ReleasePayloadInspectionState::Verified {
                fetch_report: Box::new(fetched.report),
            },
            Err(error) => error.into(),
        }
    } else {
        ReleasePayloadInspectionState::MetadataOnly
    };
    ReleasePayloadInspectionResult {
        bundle_content_root: carrier.bundle_content_root.to_string(),
        descriptor_id: carrier.descriptor_id.to_string(),
        required: carrier.required,
        residency: format!("{:?}", carrier.residency),
        state,
    }
}

fn report_success(
    signing: &[SigningInspectionResult],
    payloads: &[ReleasePayloadInspectionResult],
    trust: &[ReleaseTrustEvidence],
) -> bool {
    signing
        .iter()
        .all(|result| signing_state_is_success(*result))
        && payloads.iter().all(payload_state_is_success)
        && trust.iter().all(ReleaseTrustEvidence::succeeds)
}

fn signing_state_is_success(result: SigningInspectionResult) -> bool {
    matches!(
        result.state,
        SigningInspectionState::Valid
            | SigningInspectionState::UnsignedAllowed
            | SigningInspectionState::MetadataOnlyExternalPayloads
    )
}

fn payload_state_is_success(result: &ReleasePayloadInspectionResult) -> bool {
    matches!(
        result.state,
        ReleasePayloadInspectionState::MetadataOnly
            | ReleasePayloadInspectionState::Verified { .. }
    )
}

fn signing_trust_evidence(result: SigningInspectionResult) -> ReleaseTrustEvidence {
    match result.state {
        SigningInspectionState::Valid | SigningInspectionState::UnsignedAllowed => {
            ReleaseTrustEvidence::passed(
                ReleaseTrustEvidenceKind::ArchiveSignature,
                "awfr_signature_valid",
                format!("{:?}", result.subject),
            )
        }
        SigningInspectionState::WrongChannel | SigningInspectionState::WrongEpoch => {
            ReleaseTrustEvidence::hard_failure(
                ReleaseTrustEvidenceKind::SigningPolicy,
                "wrong_signing_policy",
                format!("{:?}", result.subject),
                format!("signing state {:?}", result.state),
            )
        }
        SigningInspectionState::Invalid => ReleaseTrustEvidence::hard_failure(
            ReleaseTrustEvidenceKind::ArchiveSignature,
            "detached_signature_transcript_mismatch",
            format!("{:?}", result.subject),
            "detached AWFR signature transcript did not match the unsigned archive transcript",
        ),
        _ => ReleaseTrustEvidence::hard_failure(
            ReleaseTrustEvidenceKind::ArchiveSignature,
            "required_signature_missing",
            format!("{:?}", result.subject),
            format!("signing state {:?}", result.state),
        ),
    }
}

fn payload_trust_evidence(result: &ReleasePayloadInspectionResult) -> ReleaseTrustEvidence {
    let subject = format!("{}:{}", result.bundle_content_root, result.descriptor_id);
    let kind = ReleaseTrustEvidenceKind::ExternalPayload;
    match &result.state {
        ReleasePayloadInspectionState::MetadataOnly => {
            ReleaseTrustEvidence::passed(kind, "external_payload_metadata_only", subject)
        }
        ReleasePayloadInspectionState::Verified { .. } => {
            ReleaseTrustEvidence::passed(kind, "external_payload_verified", subject)
        }
        ReleasePayloadInspectionState::MissingBytes { message } => {
            ReleaseTrustEvidence::recoverable_miss(
                kind,
                "external_payload_missing",
                subject,
                message,
            )
        }
        ReleasePayloadInspectionState::Invalid { reason, message } => {
            ReleaseTrustEvidence::hard_failure(kind, reason.code(), subject, message)
        }
    }
}
