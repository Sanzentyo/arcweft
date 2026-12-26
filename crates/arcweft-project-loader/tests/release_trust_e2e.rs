#[path = "../../../tests/support/release_trust.rs"]
mod release_trust_fixture;

use arcweft_bundle::{
    container::BundleDigest,
    release::{
        ReleaseMirror,
        archive::{AwfrArchiveManifest, ExternalPayloadMaterializationMode, ReleaseChannel},
        signing_policy::{KeyEpochPolicy, SigningPolicy, VerificationTrustGenerationPolicy},
    },
};
use arcweft_project_loader::cache::mirror::MirrorFetchStatus;
use arcweft_project_loader::release_adapter::{
    consume::{ReleasePayloadInspectionState, ReleasePayloadRejection, verify_release_archive},
    publish::{
        ReleasePublishArtifactBytes, ReleasePublishArtifactKind,
        remote::{
            ReleaseObjectDirectoryBackend, ReleaseRemoteArtifactState,
            ReleaseRemotePublishArtifact, ReleaseRemotePublishOperation, ReleaseRemotePublishPlan,
            ReleaseRemotePublishTarget, ReleaseRemoteSigningRequirements,
            publish_release_to_remote,
        },
    },
};
use release_trust_fixture::{
    BAD_DIGEST_PAYLOAD, CHANNEL, EXTERNAL_PAYLOAD, KEY_EPOCH, REJECTIONS, ReleaseTrustCase,
    SHORT_PAYLOAD, build_release_trust_fixture, sign_awfr_archive,
};
use std::{
    fs,
    io::{Read, Write},
    net::{Shutdown, TcpListener},
    path::Path,
    thread,
};

fn consume_policy(channel: &str) -> SigningPolicy {
    SigningPolicy::release_consume(
        ReleaseChannel::new(channel).expect("fixture channel"),
        KeyEpochPolicy {
            min: KEY_EPOCH,
            max: Some(KEY_EPOCH + 1),
        },
        VerificationTrustGenerationPolicy::default(),
    )
}

#[test]
fn release_trust_success_cache_hit_verifies_full_graph() {
    let fixture = build_release_trust_fixture(ReleaseTrustCase::SuccessCacheHit);
    let report = verify_release_archive(
        &fixture.archive_path,
        &consume_policy(CHANNEL),
        &fixture.cache_root,
        ExternalPayloadMaterializationMode::RequiredResidency,
    )
    .expect("release verifies");

    assert!(report.success, "trust evidence: {:#?}", report.trust);
    assert!(report.payloads.iter().any(|payload| {
        matches!(&payload.state, ReleasePayloadInspectionState::Verified { fetch_report }
            if fetch_report.status == MirrorFetchStatus::CacheHit)
    }));
    assert!(
        report
            .trust
            .iter()
            .any(|evidence| evidence.code == "base_signature_valid")
    );
    assert!(
        report
            .trust
            .iter()
            .any(|evidence| evidence.code == "patch_signature_valid")
    );
    assert!(
        report
            .trust
            .iter()
            .any(|evidence| evidence.code == "materialized_target_digest_match")
    );
}

#[test]
fn release_trust_metadata_only_mode_allows_missing_payload_bytes() {
    let fixture = build_release_trust_fixture(ReleaseTrustCase::ExternalPayloadMissing);
    let report = verify_release_archive(
        &fixture.archive_path,
        &consume_policy(CHANNEL),
        &fixture.cache_root,
        ExternalPayloadMaterializationMode::MetadataOnly,
    )
    .expect("metadata-only verification reports");
    assert!(
        matches!(report.payloads.as_slice(),[result] if matches!(result.state,ReleasePayloadInspectionState::MetadataOnly))
    );
    assert!(!fixture.cache_root.exists());

    assert!(report.success, "trust evidence: {:#?}", report.trust);
    assert!(
        report
            .trust
            .iter()
            .any(|evidence| evidence.code == "external_payload_metadata_only")
    );
}

#[test]
fn release_trust_file_and_http_payload_mirrors_are_test_owned() {
    let fixture = build_release_trust_fixture(ReleaseTrustCase::SuccessFileMirror);
    let report = verify_release_archive(
        &fixture.archive_path,
        &consume_policy(CHANNEL),
        &fixture.cache_root,
        ExternalPayloadMaterializationMode::RequiredResidency,
    )
    .expect("file mirror verification reports");
    assert!(
        report.success,
        "file mirror trust evidence: {:#?}",
        report.trust
    );
    assert!(report.payloads.iter().any(|payload| {
        matches!(&payload.state, ReleasePayloadInspectionState::Verified { fetch_report }
            if fetch_report.status == MirrorFetchStatus::Fetched)
    }));

    let fixture = build_release_trust_fixture(ReleaseTrustCase::SuccessFileMirror);
    let (uri, server) = spawn_http_payload_server(EXTERNAL_PAYLOAD);
    replace_payload_mirror_with_http(&fixture.archive_path, uri);
    let report = verify_release_archive(
        &fixture.archive_path,
        &consume_policy(CHANNEL),
        &fixture.cache_root,
        ExternalPayloadMaterializationMode::RequiredResidency,
    );
    server.join().expect("fixture HTTP server exits");
    let report = report.expect("HTTP mirror verification reports");
    assert!(
        report.success,
        "HTTP mirror trust evidence: {:#?}",
        report.trust
    );
}

#[test]
fn release_trust_failure_matrix_reports_typed_evidence() {
    for &(case, expected) in REJECTIONS {
        let fixture = build_release_trust_fixture(case);
        let report = verify_release_archive(
            &fixture.archive_path,
            &consume_policy(CHANNEL),
            &fixture.cache_root,
            ExternalPayloadMaterializationMode::RequiredResidency,
        )
        .expect("failure is reported, not thrown");

        assert!(!report.success, "{case:?} should fail");
        match case {
            ReleaseTrustCase::ExternalPayloadDigestMismatch => assert!(report.payloads.iter().any(|result|
                matches!(&result.state,ReleasePayloadInspectionState::Invalid {
                    reason: ReleasePayloadRejection::DigestMismatch { expected, actual }, ..
                } if *actual == BundleDigest::of(BAD_DIGEST_PAYLOAD) && *expected == BundleDigest::of(EXTERNAL_PAYLOAD)))),
            ReleaseTrustCase::ExternalPayloadSizeMismatch => assert!(report.payloads.iter().any(|result|
                matches!(&result.state,ReleasePayloadInspectionState::Invalid {
                    reason: ReleasePayloadRejection::ByteLengthMismatch { expected, actual }, ..
                } if usize::try_from(*expected)==Ok(EXTERNAL_PAYLOAD.len()) && usize::try_from(*actual)==Ok(SHORT_PAYLOAD.len())))),
            ReleaseTrustCase::ExternalPayloadMissing => assert!(report.payloads.iter().any(|result|
                matches!(&result.state,ReleasePayloadInspectionState::MissingBytes { .. }))),
            _ => {}
        }

        assert!(
            report
                .trust
                .iter()
                .any(|evidence| evidence.code == expected),
            "{case:?} should contain evidence code {expected}; evidence: {:#?}",
            report.trust,
        );
    }
}

#[test]
fn release_trust_wrong_policy_fails_same_archive() {
    let fixture = build_release_trust_fixture(ReleaseTrustCase::SuccessCacheHit);
    let report = verify_release_archive(
        &fixture.archive_path,
        &consume_policy("other-channel"),
        &fixture.cache_root,
        ExternalPayloadMaterializationMode::RequiredResidency,
    )
    .expect("wrong policy is a typed report");

    assert!(!report.success);
    assert!(
        report
            .trust
            .iter()
            .any(|evidence| evidence.code == "wrong_signing_policy")
    );
}

#[test]
fn release_remote_publish_file_mirror_archive_verifies_after_publication() {
    let fixture = build_release_trust_fixture(ReleaseTrustCase::SuccessFileMirror);
    let remote_root = fixture.root().join("remote-object-directory");
    let artifacts = fixture_artifacts(fixture.root())
        .into_iter()
        .map(ReleaseRemotePublishArtifact::from_local_artifact)
        .collect::<Result<Vec<_>, _>>()
        .expect("remote artifacts build");
    let plan = ReleaseRemotePublishPlan::new(
        ReleaseRemotePublishTarget::new(None).expect("target"),
        artifacts,
    )
    .with_signing_requirements(ReleaseRemoteSigningRequirements {
        require_signature_artifact: true,
        require_awfr_signature_reference: false,
    })
    .with_run_id("release-trust-remote-verify");
    let mut backend = ReleaseObjectDirectoryBackend::new(&remote_root);

    let publish_report = publish_release_to_remote(&mut backend, &plan).expect("remote publish");

    assert!(publish_report.success);
    let committed = publish_report
        .events
        .iter()
        .filter(|event| {
            event.operation == ReleaseRemotePublishOperation::ReadCommitted
                && event.state == ReleaseRemoteArtifactState::Committed
        })
        .collect::<Vec<_>>();
    assert_eq!(committed.len(), publish_report.artifacts.len());
    for (event, artifact) in committed.iter().zip(&publish_report.artifacts) {
        assert_eq!(event.kind, artifact.kind);
        assert_eq!(event.destination_key, artifact.destination_key);
    }
    assert_eq!(
        committed.last().unwrap().kind,
        ReleasePublishArtifactKind::AwfrArchive
    );

    let verify_report = verify_release_archive(
        &remote_root.join("game.awfr"),
        &consume_policy(CHANNEL),
        &fixture.cache_root,
        ExternalPayloadMaterializationMode::RequiredResidency,
    )
    .expect("published archive verifies");

    assert!(
        verify_report.success,
        "remote trust evidence: {:#?}",
        verify_report.trust
    );
}

fn fixture_artifacts(root: &Path) -> Vec<ReleasePublishArtifactBytes> {
    vec![
        fixture_artifact(
            ReleasePublishArtifactKind::AwfbBundle,
            root.join("artifacts/base.awfb"),
            "artifacts/base.awfb",
        ),
        fixture_artifact(
            ReleasePublishArtifactKind::PatchArtifact,
            root.join("artifacts/patch.awfb"),
            "artifacts/patch.awfb",
        ),
        fixture_artifact(
            ReleasePublishArtifactKind::AwfbBundle,
            root.join("artifacts/target.awfb"),
            "artifacts/target.awfb",
        ),
        fixture_artifact(
            ReleasePublishArtifactKind::ExternalPayload,
            root.join("artifacts/payload.bin"),
            "artifacts/payload.bin",
        ),
        fixture_artifact(
            ReleasePublishArtifactKind::Signature,
            root.join("game.awfr.sig"),
            "game.awfr.sig",
        ),
        fixture_artifact(
            ReleasePublishArtifactKind::AwfrArchive,
            root.join("game.awfr"),
            "game.awfr",
        ),
    ]
}

fn fixture_artifact(
    kind: ReleasePublishArtifactKind,
    source_path: impl AsRef<Path>,
    relative_path: impl Into<std::path::PathBuf>,
) -> ReleasePublishArtifactBytes {
    ReleasePublishArtifactBytes {
        kind,
        relative_path: relative_path.into(),
        bytes: fs::read(source_path).expect("fixture artifact reads"),
    }
}

fn spawn_http_payload_server(body: &'static [u8]) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("fixture HTTP listener binds");
    let addr = listener.local_addr().expect("fixture HTTP local addr");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("fixture HTTP accepts request");
        let mut request = Vec::new();
        let mut buffer = [0_u8; 256];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream
                .read(&mut buffer)
                .expect("fixture HTTP request reads");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
        }
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .expect("fixture HTTP headers write");
        stream.write_all(body).expect("fixture HTTP body writes");
        stream.flush().expect("fixture HTTP response flushes");
        stream
            .shutdown(Shutdown::Write)
            .expect("fixture HTTP response shuts down");
    });
    (format!("http://{addr}/payload.bin"), handle)
}

fn replace_payload_mirror_with_http(archive_path: &Path, uri: String) {
    let bytes = fs::read(archive_path).expect("archive reads for HTTP rewrite");
    let mut archive =
        AwfrArchiveManifest::from_json_slice(&bytes).expect("archive decodes for HTTP rewrite");
    archive.external_payloads[0].mirrors = vec![ReleaseMirror::new(uri).expect("HTTP mirror")];
    archive.signatures.clear();
    sign_awfr_archive(&mut archive);
    fs::write(
        archive_path,
        archive.to_json_bytes().expect("archive rewrites"),
    )
    .expect("archive writes for HTTP rewrite");
}
