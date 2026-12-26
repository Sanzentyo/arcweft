use super::mirror::{MirrorAttempt, MirrorFetch, MirrorFetchStatus, Rejection};
use super::store::{CacheStoreError, FilesystemCacheStore};
use arcweft_bundle::{
    container::{BundleDigest, SectionId},
    release::archive::{
        AwfrArchiveError, AwfrArchiveManifest, ExternalPayloadCarrier, ExternalPayloadDescriptorKey,
    },
};
use arcweft_project::{
    artifact::{ArtifactKey, ArtifactKeyInput, ArtifactKind},
    fingerprint::BuildDigest,
    incremental::QueryKind,
};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};
use thiserror::Error;

/// Result of fetching one AWFR external payload into the local cache.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ExternalPayloadCacheFetchReport {
    pub archive: String,
    pub cache_root: String,
    pub bundle_content_root: String,
    pub descriptor_id: String,
    pub compressed_digest: String,
    pub decoded_digest: String,
    pub decoded_size: u64,
    pub compressed_size: u64,
    pub status: MirrorFetchStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_key: Option<String>,
    pub attempts: Vec<MirrorAttempt>,
}

/// Fetched external payload bytes plus cache report.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalPayloadCacheFetchBytes {
    pub report: ExternalPayloadCacheFetchReport,
    pub compressed_bytes: Vec<u8>,
    pub decoded_bytes: Vec<u8>,
}

#[derive(Debug, Error)]
pub enum ExternalPayloadCacheFetchError {
    #[error("failed to read AWFR archive `{path}`: {source}")]
    ReadArchive {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Archive(#[from] AwfrArchiveError),
    #[error(transparent)]
    Cache(#[from] CacheStoreError),
    #[error("AWFR archive has no external payload carrier for {0:?}")]
    MissingCarrier(ExternalPayloadDescriptorKey),
    #[error("external payload carrier has no usable mirror for {key:?}")]
    NoUsableMirror {
        key: ExternalPayloadDescriptorKey,
        attempts: Vec<MirrorAttempt>,
    },
}

/// Fetches an AWFR external payload through cache, local, HTTP, or HTTPS mirrors
/// and stores validated compressed bytes in the filesystem cache.
pub fn fetch_external_payload_to_cache(
    archive_path: &Path,
    bundle_content_root: BundleDigest,
    descriptor_id: SectionId,
    cache_root: &Path,
) -> Result<ExternalPayloadCacheFetchReport, ExternalPayloadCacheFetchError> {
    fetch_external_payload_bytes_to_cache(
        archive_path,
        bundle_content_root,
        descriptor_id,
        cache_root,
    )
    .map(|fetched| fetched.report)
}

/// Fetches an AWFR external payload and returns both compressed and decoded bytes.
pub fn fetch_external_payload_bytes_to_cache(
    archive_path: &Path,
    bundle_content_root: BundleDigest,
    descriptor_id: SectionId,
    cache_root: &Path,
) -> Result<ExternalPayloadCacheFetchBytes, ExternalPayloadCacheFetchError> {
    let archive_bytes =
        fs::read(archive_path).map_err(|source| ExternalPayloadCacheFetchError::ReadArchive {
            path: archive_path.to_path_buf(),
            source,
        })?;
    let archive = AwfrArchiveManifest::from_json_slice(&archive_bytes)?;
    let key = ExternalPayloadDescriptorKey::new(bundle_content_root, descriptor_id);
    let carrier = archive
        .external_payload(key)
        .ok_or(ExternalPayloadCacheFetchError::MissingCarrier(key))?;
    fetch_carrier(
        archive_path,
        carrier,
        &archive.release_manifest.fetch_policy,
        cache_root,
    )
}

/// A verification pass uses exactly the descriptors and policy from its
/// inspected manifest, even if the archive path changes during a mirror fetch.
pub(crate) fn fetch_carrier(
    archive_path: &Path,
    carrier: &ExternalPayloadCarrier,
    policy: &arcweft_bundle::release::ReleaseFetchPolicy,
    cache_root: &Path,
) -> Result<ExternalPayloadCacheFetchBytes, ExternalPayloadCacheFetchError> {
    let key = carrier.descriptor_key();
    let archive_dir = archive_path.parent().unwrap_or_else(|| Path::new("."));
    let store = FilesystemCacheStore::new(cache_root);
    let fetched = MirrorFetch {
        directory: archive_dir,
        store: &store,
        policy,
        digest: BuildDigest::from_bytes(carrier.compressed_digest.as_bytes()),
    }
    .fetch(
        &carrier.mirrors,
        |_, bytes| {
            carrier
                .verify_stored_bytes(bytes)
                .map_err(|error| Rejection::Fatal(ExternalPayloadCacheFetchError::Archive(error)))
        },
        |attempts| ExternalPayloadCacheFetchError::NoUsableMirror { key, attempts },
    )?;
    let record = store_external_payload_record(&store, carrier, &fetched.bytes)?;
    Ok(ExternalPayloadCacheFetchBytes {
        report: ExternalPayloadCacheFetchReport {
            archive: archive_path.display().to_string(),
            cache_root: cache_root.display().to_string(),
            bundle_content_root: carrier.bundle_content_root.to_string(),
            descriptor_id: carrier.descriptor_id.to_string(),
            compressed_digest: carrier.compressed_digest.to_string(),
            decoded_digest: carrier.decoded_digest.to_string(),
            decoded_size: carrier.decoded_size,
            compressed_size: carrier.compressed_size,
            status: fetched.status,
            source_uri: Some(fetched.uri),
            record_key: Some(record.digest().to_string()),
            attempts: fetched.attempts,
        },
        compressed_bytes: fetched.bytes,
        decoded_bytes: fetched.verified,
    })
}

fn store_external_payload_record(
    store: &FilesystemCacheStore,
    carrier: &ExternalPayloadCarrier,
    bytes: &[u8],
) -> Result<ArtifactKey, ExternalPayloadCacheFetchError> {
    let key = external_payload_artifact_key(carrier);
    let logical_item = carrier.cache_key.logical_item();
    store.store_artifact_with_logical_item(
        QueryKind::AssetPayload,
        key,
        ArtifactKind::AssetPayload,
        Some(&logical_item),
        bytes,
    )?;
    Ok(key)
}

fn external_payload_artifact_key(carrier: &ExternalPayloadCarrier) -> ArtifactKey {
    ArtifactKey::derive(&ArtifactKeyInput {
        compiler_build_id: format!("awfr-external-payload-v{}", carrier.cache_key.epoch),
        query: QueryKind::AssetPayload,
        artifact_kind: ArtifactKind::AssetPayload,
        target_triple: "external-release".to_owned(),
        target_features: Vec::new(),
        profile: "release-cache".to_owned(),
        package: "external-payload".to_owned(),
        logical_item: carrier.cache_key.logical_item(),
        source_digest: BuildDigest::from_bytes(carrier.compressed_digest.as_bytes()),
        dependency_interface_digests: Vec::new(),
        dependency_body_digests: Vec::new(),
        adapter_environment_digest: BuildDigest::from_bytes(carrier.bundle_content_root.as_bytes()),
        launch_profile_digest: BuildDigest::from_bytes(carrier.cache_key.digest().as_bytes()),
        declared_environment_digest: BuildDigest::from_bytes(carrier.decoded_digest.as_bytes()),
        format_options_digest: BuildDigest::of(carrier.media_type.as_str().as_bytes()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::mirror::{MirrorAttemptStatus, MirrorFailure};
    use arcweft_bundle::release::ReleaseMirror;
    use arcweft_bundle::{
        container::{
            BundleKind, BundleSectionKind, BundleView, ContentResidency, ReadBudget, SectionInput,
            encode_bundle,
        },
        release::{
            ReleaseBundleRef, ReleaseFetchPolicy, ReleaseManifest, ReleaseNetworkFetchPolicy,
            archive::{ExternalPayloadMediaType, ReleaseChannel},
        },
    };
    use std::{
        io::{Read, Write},
        net::{Shutdown, TcpListener},
        thread,
    };

    #[test]
    fn fetch_external_payload_from_file_mirror_populates_cache() {
        let dir = tempfile::tempdir().expect("fresh mirror root");
        let root = dir.path();
        let cache = root.join("cache");
        let payload = b"voice-external";
        let section_id = SectionId::from_bytes([7; 16]);
        let fixture = external_archive_fixture(
            payload,
            section_id,
            [ReleaseMirror::new("file:payload.bin").expect("payload mirror")],
            ReleaseFetchPolicy::default(),
        );
        fs::write(root.join("payload.bin"), payload).expect("payload writes");
        let archive_path = write_archive(root, &fixture.archive);

        let fetched = fetch_external_payload_bytes_to_cache(
            &archive_path,
            fixture.carrier.bundle_content_root,
            fixture.carrier.descriptor_id,
            &cache,
        )
        .expect("payload fetches");

        assert_eq!(fetched.report.status, MirrorFetchStatus::Fetched);
        assert_eq!(fetched.decoded_bytes, payload);
        assert_eq!(
            fetched.report.bundle_content_root,
            fixture.carrier.bundle_content_root.to_string()
        );
    }

    #[test]
    fn inspected_carrier_and_a_fresh_lookup_observe_their_own_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let publish = |name: &str, bytes: &[u8]| {
            fs::write(root.join(name), bytes).unwrap();
            let fixture = external_archive_fixture(
                bytes,
                SectionId::from_bytes([10; 16]),
                [ReleaseMirror::new(format!("file:{name}")).unwrap()],
                ReleaseFetchPolicy::default(),
            );
            write_archive(root, &fixture.archive)
        };
        let cache = root.join("cache");
        let archive_path = publish("first.bin", b"original");
        let inspected =
            AwfrArchiveManifest::from_json_slice(&fs::read(&archive_path).unwrap()).unwrap();
        let carrier = &inspected.external_payloads[0];

        let replacement_path = publish("second.bin", b"replacement");
        assert_eq!(archive_path, replacement_path);
        let fresh =
            AwfrArchiveManifest::from_json_slice(&fs::read(&replacement_path).unwrap()).unwrap();
        let replaced = &fresh.external_payloads[0];
        assert_ne!(carrier.bundle_content_root, replaced.bundle_content_root);

        let pinned = fetch_carrier(
            &archive_path,
            carrier,
            &inspected.release_manifest.fetch_policy,
            &cache,
        )
        .unwrap();
        assert_eq!(pinned.decoded_bytes, b"original");
        let latest = fetch_external_payload_bytes_to_cache(
            &archive_path,
            replaced.bundle_content_root,
            replaced.descriptor_id,
            &cache,
        )
        .unwrap();
        assert_eq!(latest.decoded_bytes, b"replacement");
    }

    #[test]
    fn fetch_external_payload_from_cache_mirror_populates_record() {
        let dir = tempfile::tempdir().expect("fresh mirror root");
        let root = dir.path();
        let cache = root.join("cache");
        let payload = b"voice-external-cache";
        let section_id = SectionId::from_bytes([8; 16]);
        let fixture = external_archive_fixture(
            payload,
            section_id,
            [ReleaseMirror::new("arcweft-cache:payload").expect("cache mirror")],
            ReleaseFetchPolicy::default(),
        );
        FilesystemCacheStore::new(&cache)
            .put_object(payload)
            .expect("payload object stores");
        let archive_path = write_archive(root, &fixture.archive);

        let fetched = fetch_external_payload_bytes_to_cache(
            &archive_path,
            fixture.carrier.bundle_content_root,
            fixture.carrier.descriptor_id,
            &cache,
        )
        .expect("payload fetches from cache");

        assert_eq!(fetched.report.status, MirrorFetchStatus::CacheHit);
        assert_eq!(fetched.report.attempts[0].status, MirrorAttemptStatus::Hit);
        assert!(fetched.report.record_key.is_some());
    }

    #[test]
    fn fetch_external_payload_from_http_mirror_uses_release_network_policy() {
        let dir = tempfile::tempdir().expect("fresh mirror root");
        let root = dir.path();
        let cache = root.join("cache");
        let payload = b"voice-external-http";
        let (uri, server) = spawn_http_payload_server(payload.to_vec());
        let section_id = SectionId::from_bytes([9; 16]);
        let fixture = external_archive_fixture(
            payload,
            section_id,
            [ReleaseMirror::new(uri).expect("http mirror")],
            ReleaseFetchPolicy::default(),
        );
        let archive_path = write_archive(root, &fixture.archive);

        let fetched = fetch_external_payload_bytes_to_cache(
            &archive_path,
            fixture.carrier.bundle_content_root,
            fixture.carrier.descriptor_id,
            &cache,
        );

        server.join().expect("server exits");
        let fetched = fetched.expect("payload fetches over http");
        assert_eq!(fetched.decoded_bytes, payload);
        assert_eq!(
            fetched.report.attempts.last().expect("attempt").status,
            MirrorAttemptStatus::Fetched
        );
    }

    #[test]
    fn http_external_payload_rejects_plain_http_when_https_is_required() {
        let dir = tempfile::tempdir().expect("fresh mirror root");
        let root = dir.path();
        let cache = root.join("cache");
        let payload = b"voice-external-http-policy";
        let section_id = SectionId::from_bytes([10; 16]);
        let fetch_policy = ReleaseFetchPolicy::new(1, u64::MAX, None)
            .expect("fetch policy")
            .with_network_policy(ReleaseNetworkFetchPolicy::require_https())
            .expect("network policy");
        let fixture = external_archive_fixture(
            payload,
            section_id,
            [ReleaseMirror::new("http://127.0.0.1:9/payload.bin").expect("http mirror")],
            fetch_policy,
        );
        let archive_path = write_archive(root, &fixture.archive);

        let error = fetch_external_payload_bytes_to_cache(
            &archive_path,
            fixture.carrier.bundle_content_root,
            fixture.carrier.descriptor_id,
            &cache,
        )
        .expect_err("plain HTTP is rejected before network fetch");

        let ExternalPayloadCacheFetchError::NoUsableMirror { key, attempts } = error else {
            panic!("expected mirror rejection: {error:?}")
        };
        assert_eq!(
            key,
            ExternalPayloadDescriptorKey::new(
                fixture.carrier.bundle_content_root,
                fixture.carrier.descriptor_id
            )
        );
        let [attempt] = attempts.as_slice() else {
            panic!("one policy rejection")
        };
        assert_eq!(
            attempt.status,
            MirrorAttemptStatus::Failed(MirrorFailure::HttpsRequired)
        );
        assert!(!cache.exists());
    }

    #[test]
    fn digest_mismatch_fails_before_cache_record_publication() {
        let dir = tempfile::tempdir().expect("fresh mirror root");
        let root = dir.path();
        let cache = root.join("cache");
        let payload = b"voice-external-good";
        let section_id = SectionId::from_bytes([11; 16]);
        let fixture = external_archive_fixture(
            payload,
            section_id,
            [ReleaseMirror::new("file:payload.bin").expect("payload mirror")],
            ReleaseFetchPolicy::default(),
        );
        fs::write(root.join("payload.bin"), b"voice-external-evil").expect("payload writes");
        let archive_path = write_archive(root, &fixture.archive);

        let error = fetch_external_payload_bytes_to_cache(
            &archive_path,
            fixture.carrier.bundle_content_root,
            fixture.carrier.descriptor_id,
            &cache,
        )
        .expect_err("digest mismatch rejects");

        assert!(matches!(
            error,
            ExternalPayloadCacheFetchError::Archive(AwfrArchiveError::DigestMismatch { .. })
        ));
        assert!(!cache.exists());
    }

    #[test]
    fn size_mismatch_fails_before_cache_record_publication() {
        let dir = tempfile::tempdir().expect("fresh mirror root");
        let root = dir.path();
        let cache = root.join("cache");
        let payload = b"voice-external-good-size";
        let section_id = SectionId::from_bytes([12; 16]);
        let fixture = external_archive_fixture(
            payload,
            section_id,
            [ReleaseMirror::new("file:payload.bin").expect("payload mirror")],
            ReleaseFetchPolicy::default(),
        );
        fs::write(root.join("payload.bin"), b"wrong-size").expect("payload writes");
        let archive_path = write_archive(root, &fixture.archive);

        let error = fetch_external_payload_bytes_to_cache(
            &archive_path,
            fixture.carrier.bundle_content_root,
            fixture.carrier.descriptor_id,
            &cache,
        )
        .expect_err("size mismatch rejects");

        assert!(matches!(
            error,
            ExternalPayloadCacheFetchError::Archive(AwfrArchiveError::ByteLengthMismatch { .. })
        ));
        assert!(!cache.exists());
    }

    struct ExternalArchiveFixture {
        archive: AwfrArchiveManifest,
        carrier: ExternalPayloadCarrier,
    }

    fn external_archive_fixture(
        payload: &[u8],
        section_id: SectionId,
        mirrors: impl IntoIterator<Item = ReleaseMirror>,
        fetch_policy: ReleaseFetchPolicy,
    ) -> ExternalArchiveFixture {
        let bundle = encode_bundle(
            BundleKind::ContentPack,
            br#"{"kind":"content"}"#,
            vec![SectionInput::external_ref(
                section_id,
                BundleSectionKind::AssetBlob,
                1,
                ContentResidency::OnDemand,
                false,
                payload.len() as u64,
                BundleDigest::of(payload),
            )],
        )
        .expect("bundle encodes");
        let view = BundleView::parse(&bundle, ReadBudget::default()).expect("bundle parses");
        let carrier = ExternalPayloadCarrier::from_descriptor(
            &view.sections()[0],
            view.artifact_identity(),
            ExternalPayloadMediaType::default(),
            payload.len() as u64,
            BundleDigest::of(payload),
            mirrors,
        )
        .expect("carrier");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [ReleaseMirror::new("file:content.awfb").expect("bundle mirror")],
        )
        .expect("bundle ref");
        let release_manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy,
            signature_policy: arcweft_bundle::release::ReleaseSignaturePolicy::default(),
            bundles: vec![bundle_ref],
        };
        let archive = AwfrArchiveManifest::new(
            ReleaseChannel::new("dev").expect("channel"),
            release_manifest,
            [carrier.clone()],
        )
        .expect("archive");
        ExternalArchiveFixture { archive, carrier }
    }

    fn write_archive(root: &Path, archive: &AwfrArchiveManifest) -> PathBuf {
        let archive_path = root.join("game.awfr");
        fs::write(
            &archive_path,
            archive.to_json_bytes().expect("archive json"),
        )
        .expect("archive writes");
        archive_path
    }

    fn spawn_http_payload_server(body: Vec<u8>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("test HTTP listener binds");
        let addr = listener.local_addr().expect("test HTTP local addr");
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("test HTTP accepts request");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 256];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).expect("test HTTP request reads");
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
            .expect("test HTTP headers write");
            stream.write_all(&body).expect("test HTTP body writes");
            stream.flush().expect("test HTTP response flushes");
            stream
                .shutdown(Shutdown::Write)
                .expect("test HTTP response shuts down");
        });
        (format!("http://{addr}/payload.bin"), handle)
    }
}
