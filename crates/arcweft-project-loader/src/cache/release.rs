use super::mirror::{MirrorAttempt, MirrorFetch, MirrorFetchStatus, Rejection};
use super::store::{CacheStoreError, FilesystemCacheStore};
use arcweft_bundle::{
    ArcweftBundle, BundleCodecError,
    container::{BundleDigest, BundleKind, ExternalSectionPayload},
    release::{ReleaseFetchPlan, ReleaseManifest, ReleaseManifestError},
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

/// Result of fetching one release-manifest bundle into the local cache.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReleaseCacheFetchReport {
    pub manifest: String,
    pub cache_root: String,
    pub content_root: String,
    pub file_digest: String,
    pub byte_len: u64,
    pub kind: BundleKind,
    pub status: MirrorFetchStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_key: Option<String>,
    pub attempts: Vec<MirrorAttempt>,
}

/// Fetched release bundle bytes plus the cache report that records how they
/// were obtained.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseCacheFetchBytes {
    pub report: ReleaseCacheFetchReport,
    pub bytes: Vec<u8>,
}

/// Product bundle decoded from a fetched release bundle.
#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseProductFetch {
    pub report: ReleaseCacheFetchReport,
    pub bundle: ArcweftBundle,
}

/// Release cache fetch failure.
#[derive(Debug, Error)]
pub enum ReleaseCacheFetchError {
    #[error("failed to read release manifest `{path}`: {source}")]
    ReadManifest {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Manifest(#[from] ReleaseManifestError),
    #[error(transparent)]
    Cache(#[from] CacheStoreError),
    #[error("release manifest has no usable mirror for content root {content_root}")]
    NoUsableMirror {
        content_root: BundleDigest,
        attempts: Vec<MirrorAttempt>,
    },
}

/// Release product fetch/decode failure.
#[derive(Debug, Error)]
pub enum ReleaseProductFetchError {
    #[error(transparent)]
    Fetch(#[from] ReleaseCacheFetchError),
    #[error(transparent)]
    DecodeProduct(#[from] BundleCodecError),
}

/// Fetches a release-manifest bundle through local/cache mirrors and stores it
/// in the filesystem cache with a stable release-bundle record.
pub fn fetch_release_bundle_to_cache(
    manifest_path: &Path,
    content_root: BundleDigest,
    cache_root: &Path,
) -> Result<ReleaseCacheFetchReport, ReleaseCacheFetchError> {
    fetch_release_bundle_bytes_to_cache(manifest_path, content_root, cache_root)
        .map(|fetched| fetched.report)
}

/// Fetches a release-manifest bundle through local/cache mirrors, stores it in
/// the filesystem cache, and returns the verified bytes.
pub fn fetch_release_bundle_bytes_to_cache(
    manifest_path: &Path,
    content_root: BundleDigest,
    cache_root: &Path,
) -> Result<ReleaseCacheFetchBytes, ReleaseCacheFetchError> {
    let manifest_bytes =
        fs::read(manifest_path).map_err(|source| ReleaseCacheFetchError::ReadManifest {
            path: manifest_path.to_path_buf(),
            source,
        })?;
    let manifest = ReleaseManifest::from_json_slice(&manifest_bytes)?;
    let plan = manifest.fetch_plan(content_root)?;
    let manifest_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let store = FilesystemCacheStore::new(cache_root);
    let fetched = MirrorFetch {
        directory: manifest_dir,
        store: &store,
        policy: &plan.fetch_policy,
        digest: BuildDigest::from_bytes(plan.file_digest.as_bytes()),
    }
    .fetch(
        &plan.mirrors,
        |status, bytes| {
            plan.verify_bytes(bytes).map_err(|error| match status {
                MirrorFetchStatus::CacheHit => {
                    Rejection::Fatal(ReleaseCacheFetchError::Manifest(error))
                }
                MirrorFetchStatus::Fetched => Rejection::Retry(error),
            })
        },
        |attempts| ReleaseCacheFetchError::NoUsableMirror {
            content_root,
            attempts,
        },
    )?;
    let key = store_release_bundle_record(&store, &plan, &fetched.bytes)?;
    Ok(ReleaseCacheFetchBytes {
        report: ReleaseCacheFetchReport {
            manifest: manifest_path.display().to_string(),
            cache_root: cache_root.display().to_string(),
            content_root: plan.content_root.to_string(),
            file_digest: plan.file_digest.to_string(),
            byte_len: plan.byte_len,
            kind: plan.kind,
            status: fetched.status,
            source_uri: Some(fetched.uri),
            record_key: Some(key.digest().to_string()),
            attempts: fetched.attempts,
        },
        bytes: fetched.bytes,
    })
}

/// Fetches a release-manifest product bundle and decodes it with optional
/// external AWFB section payloads supplied by the caller.
pub fn fetch_release_product_bundle(
    manifest_path: &Path,
    content_root: BundleDigest,
    cache_root: &Path,
    external_sections: &[ExternalSectionPayload],
    base_resource_types: &arcweft_resource_model::registry::ResourceTypeRegistry,
) -> Result<ReleaseProductFetch, ReleaseProductFetchError> {
    let fetched = fetch_release_bundle_bytes_to_cache(manifest_path, content_root, cache_root)?;
    let bundle = ArcweftBundle::from_awfb_slice_with_external_sections_and_resource_types(
        &fetched.bytes,
        external_sections,
        base_resource_types,
    )?;
    Ok(ReleaseProductFetch {
        report: fetched.report,
        bundle,
    })
}

fn store_release_bundle_record(
    store: &FilesystemCacheStore,
    plan: &ReleaseFetchPlan,
    bytes: &[u8],
) -> Result<ArtifactKey, ReleaseCacheFetchError> {
    let key = release_bundle_artifact_key(plan);
    let logical_item = release_bundle_logical_item(plan);
    store.store_artifact_with_logical_item(
        QueryKind::BundleIndex,
        key,
        ArtifactKind::BundleIndex,
        Some(&logical_item),
        bytes,
    )?;
    Ok(key)
}

fn release_bundle_logical_item(plan: &ReleaseFetchPlan) -> String {
    format!("content-root:{}", plan.content_root)
}

fn release_bundle_artifact_key(plan: &ReleaseFetchPlan) -> ArtifactKey {
    ArtifactKey::derive(&ArtifactKeyInput {
        compiler_build_id: "release-manifest-v1".to_owned(),
        query: QueryKind::BundleIndex,
        artifact_kind: ArtifactKind::BundleIndex,
        target_triple: "external-release".to_owned(),
        target_features: Vec::new(),
        profile: "release-cache".to_owned(),
        package: "external-content".to_owned(),
        logical_item: release_bundle_logical_item(plan),
        source_digest: BuildDigest::from_bytes(plan.file_digest.as_bytes()),
        dependency_interface_digests: Vec::new(),
        dependency_body_digests: Vec::new(),
        adapter_environment_digest: BuildDigest::ZERO,
        launch_profile_digest: BuildDigest::from_bytes(plan.content_root.as_bytes()),
        declared_environment_digest: BuildDigest::ZERO,
        format_options_digest: BuildDigest::ZERO,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::mirror::{MirrorAttemptStatus, MirrorFailure, validate_network_policy};
    use arcweft_bundle::resource_codec::SourceMapSection;
    use arcweft_bundle::{
        ArcweftBundle, BundleFormat, BundleManifest, BundleRuntimeBinding,
        container::{
            BundleKind, BundleSectionKind, BundleView, ContentResidency, ReadBudget, SectionId,
            SectionInput, encode_bundle,
        },
        release::{
            RELEASE_SIGNATURE_ALGORITHM_ED25519_V1, ReleaseBundleRef, ReleaseFetchPolicy,
            ReleaseManifest, ReleaseMirror, ReleaseNetworkFetchPolicy, ReleaseSignatureEnvelope,
            ReleaseSignaturePolicy,
        },
    };
    use arcweft_core::awbc::schema::{
        AwbcBlock, AwbcBlockId, AwbcEffectSetId, AwbcEntry, AwbcEntryKind, AwbcEntryTarget,
        AwbcFlowBinding, AwbcFlowExecutable, AwbcFrameLayout, AwbcFrameLayoutId, AwbcFunction,
        AwbcFunctionFlag, AwbcFunctionFlags, AwbcFunctionId, AwbcFunctionKind, AwbcProgram,
        AwbcSafePointKind, AwbcSignature, AwbcSignatureId, AwbcStringId, AwbcTableRange,
        AwbcTerminator,
    };
    use arcweft_core::entry::{FlowContractHash, RuntimeFlowExecutable};
    use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
    use arcweft_text_model::DialogueContentCatalog;
    use std::{
        io::{Read, Write},
        net::{Shutdown, TcpListener},
        thread,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn fixture_runtime_artifact_fingerprint() -> arcweft_core::effect::RuntimeArtifactFingerprint {
        arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
            .expect("fixture runtime artifact fingerprint is non-zero")
    }

    #[test]
    fn fetch_release_bundle_reads_file_mirror_and_stores_cache_record() {
        let root = temp_root("file-fetch");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        let bundle_path = root.join("content.awfb");
        fs::create_dir_all(&root).expect("root creates");
        fs::write(&bundle_path, &bundle).expect("bundle writes");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [ReleaseMirror::new("file:content.awfb").expect("mirror")],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest::new([bundle_ref.clone()]).expect("manifest");
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let report = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect("fetch succeeds");

        assert_eq!(report.status, MirrorFetchStatus::Fetched);
        assert_eq!(report.attempts[0].status, MirrorAttemptStatus::Fetched);
        let cached = FilesystemCacheStore::new(&cache)
            .read_object(BuildDigest::from_bytes(bundle_ref.file_digest.as_bytes()))
            .expect("cached object reads");
        assert_eq!(cached, bundle);
        assert!(report.record_key.is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_bundle_bytes_returns_verified_cached_bytes() {
        let root = temp_root("file-fetch-bytes");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        let bundle_path = root.join("content.awfb");
        fs::create_dir_all(&root).expect("root creates");
        fs::write(&bundle_path, &bundle).expect("bundle writes");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [ReleaseMirror::new("file:content.awfb").expect("mirror")],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest::new([bundle_ref.clone()]).expect("manifest");
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let fetched =
            fetch_release_bundle_bytes_to_cache(&manifest_path, bundle_ref.content_root, &cache)
                .expect("fetch bytes succeeds");

        assert_eq!(fetched.report.status, MirrorFetchStatus::Fetched);
        assert_eq!(fetched.bytes, bundle);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_product_bundle_decodes_cached_awfb_product() {
        let root = temp_root("product-fetch");
        let cache = root.join("cache");
        let bundle = game_bundle();
        let bytes = bundle
            .to_format_bytes(BundleFormat::Awfb)
            .expect("product bundle encodes");
        fs::create_dir_all(&root).expect("root creates");
        fs::write(root.join("game.awfb"), &bytes).expect("bundle writes");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bytes,
            [ReleaseMirror::new("file:game.awfb").expect("mirror")],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest::new([bundle_ref.clone()]).expect("manifest");
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let fetched = fetch_release_product_bundle(
            &manifest_path,
            bundle_ref.content_root,
            &cache,
            &[],
            &arcweft_resource_model::registry::ResourceTypeRegistry::empty(),
        )
        .expect("product fetch succeeds");

        assert_eq!(fetched.report.status, MirrorFetchStatus::Fetched);
        assert_eq!(fetched.bundle, bundle);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_bundle_uses_cache_mirror_before_file_mirror() {
        let root = temp_root("cache-hit");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        let store = FilesystemCacheStore::new(&cache);
        store.put_object(&bundle).expect("cached object stores");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [
                ReleaseMirror::with_priority("arcweft-cache:content", 0).expect("cache mirror"),
                ReleaseMirror::with_priority("file:missing.awfb", 10).expect("file mirror"),
            ],
        )
        .expect("bundle ref");
        fs::create_dir_all(&root).expect("root creates");
        let manifest = ReleaseManifest::new([bundle_ref.clone()]).expect("manifest");
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let report = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect("fetch succeeds");

        assert_eq!(report.status, MirrorFetchStatus::CacheHit);
        assert_eq!(report.attempts[0].status, MirrorAttemptStatus::Hit);
        assert!(report.record_key.is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_bundle_retries_failed_file_mirror_then_uses_next_mirror() {
        let root = temp_root("file-retry-fallback");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        fs::create_dir_all(&root).expect("root creates");
        fs::write(root.join("content.awfb"), &bundle).expect("bundle writes");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [
                ReleaseMirror::with_priority("file:missing.awfb", 0).expect("missing mirror"),
                ReleaseMirror::with_priority("file:content.awfb", 10).expect("file mirror"),
            ],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy: ReleaseFetchPolicy::new(2, u64::MAX, None).expect("policy"),
            signature_policy: arcweft_bundle::release::ReleaseSignaturePolicy::default(),
            bundles: vec![bundle_ref.clone()],
        };
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let report = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect("fetch succeeds");

        assert_eq!(report.status, MirrorFetchStatus::Fetched);
        assert_eq!(report.attempts.len(), 3);
        let [first, second, last] = report.attempts.as_slice() else {
            panic!("retry and fallback")
        };
        assert_eq!((first.attempt, second.attempt, last.attempt), (1, 2, 1));
        assert_eq!(first.uri, second.uri);
        assert_ne!(first.uri, last.uri);
        for failed in [first, second] {
            assert!(matches!(
                failed.status,
                MirrorAttemptStatus::Failed(MirrorFailure::File { .. })
            ));
        }
        assert_eq!(last.status, MirrorAttemptStatus::Fetched);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_bundle_skips_file_candidate_over_byte_budget() {
        let root = temp_root("file-budget-fallback");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        let mut oversized = bundle.clone();
        oversized.extend_from_slice(b"too-large");
        fs::create_dir_all(&root).expect("root creates");
        fs::write(root.join("oversized.awfb"), &oversized).expect("oversized writes");
        fs::write(root.join("content.awfb"), &bundle).expect("bundle writes");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [
                ReleaseMirror::with_priority("file:oversized.awfb", 0).expect("oversized mirror"),
                ReleaseMirror::with_priority("file:content.awfb", 10).expect("file mirror"),
            ],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy: ReleaseFetchPolicy::new(1, bundle.len() as u64, None).expect("policy"),
            signature_policy: arcweft_bundle::release::ReleaseSignaturePolicy::default(),
            bundles: vec![bundle_ref.clone()],
        };
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let report = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect("fetch succeeds");

        assert_eq!(report.status, MirrorFetchStatus::Fetched);
        assert_eq!(
            report.attempts[0].status,
            MirrorAttemptStatus::Failed(MirrorFailure::CandidateTooLarge {
                limit: bundle.len() as u64,
                observed_at_least: oversized.len() as u64,
            })
        );
        assert_eq!(report.attempts[1].status, MirrorAttemptStatus::Fetched);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_bundle_reads_http_mirror_with_timeout_and_budget() {
        let root = temp_root("http-fetch");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        let (uri, server) = spawn_http_server(bundle.clone(), "HTTP/1.1 200 OK");
        let bundle_ref =
            ReleaseBundleRef::from_awfb_bytes(&bundle, [ReleaseMirror::new(uri).expect("mirror")])
                .expect("bundle ref");
        let manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy: ReleaseFetchPolicy::new(1, bundle.len() as u64, Some(5_000))
                .expect("policy"),
            signature_policy: arcweft_bundle::release::ReleaseSignaturePolicy::default(),
            bundles: vec![bundle_ref.clone()],
        };
        fs::create_dir_all(&root).expect("root creates");
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let report = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect("fetch succeeds");

        assert_eq!(report.status, MirrorFetchStatus::Fetched);
        assert_eq!(report.attempts[0].status, MirrorAttemptStatus::Fetched);
        let cached = FilesystemCacheStore::new(&cache)
            .read_object(BuildDigest::from_bytes(bundle_ref.file_digest.as_bytes()))
            .expect("cached object reads");
        assert_eq!(cached, bundle);
        server.join().expect("http server exits");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_bundle_requires_https_policy_skips_http_then_uses_file_mirror() {
        let root = temp_root("https-policy-fallback");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        fs::create_dir_all(&root).expect("root creates");
        fs::write(root.join("content.awfb"), &bundle).expect("bundle writes");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [
                ReleaseMirror::with_priority("http://127.0.0.1:9/content.awfb", 0)
                    .expect("http mirror"),
                ReleaseMirror::with_priority("file:content.awfb", 10).expect("file mirror"),
            ],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy: ReleaseFetchPolicy::new(1, bundle.len() as u64, Some(5_000))
                .expect("policy")
                .with_network_policy(ReleaseNetworkFetchPolicy::require_https())
                .expect("network policy"),
            signature_policy: arcweft_bundle::release::ReleaseSignaturePolicy::default(),
            bundles: vec![bundle_ref.clone()],
        };
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let report = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect("fetch falls back to file mirror");

        assert_eq!(report.status, MirrorFetchStatus::Fetched);
        assert_eq!(report.attempts.len(), 2);
        assert_eq!(
            report.attempts[0].status,
            MirrorAttemptStatus::Failed(MirrorFailure::HttpsRequired)
        );
        let wire = serde_json::to_value(&report).unwrap();
        assert_eq!(wire["attempts"][0]["status"], "failed");
        assert_eq!(wire["attempts"][0]["failure"]["kind"], "https_required");
        assert_eq!(report.attempts[1].status, MirrorAttemptStatus::Fetched);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn network_policy_rejects_profiles_unavailable_to_default_cache_client() {
        let proxy_plan = fetch_plan_with_network_policy(
            ReleaseNetworkFetchPolicy::default()
                .with_proxy_profile("corp-egress")
                .expect("proxy policy"),
        );
        let auth_plan = fetch_plan_with_network_policy(
            ReleaseNetworkFetchPolicy::default()
                .with_auth_profile("release-token")
                .expect("auth policy"),
        );
        let client_plan = fetch_plan_with_network_policy(
            ReleaseNetworkFetchPolicy::default()
                .with_client_profile("strict-tls")
                .expect("client policy"),
        );

        for (plan, expected) in [
            (
                proxy_plan,
                MirrorFailure::ProxyProfileUnavailable {
                    profile: "corp-egress".into(),
                },
            ),
            (
                auth_plan,
                MirrorFailure::AuthProfileUnavailable {
                    profile: "release-token".into(),
                },
            ),
            (
                client_plan,
                MirrorFailure::ClientProfileUnavailable {
                    profile: "strict-tls".into(),
                },
            ),
        ] {
            assert_eq!(
                validate_network_policy(&plan.fetch_policy, true),
                Err(expected)
            );
        }
    }

    #[test]
    fn fetch_release_bundle_attempts_https_mirror_then_uses_file_mirror() {
        let root = temp_root("https-fallback");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        fs::create_dir_all(&root).expect("root creates");
        fs::write(root.join("content.awfb"), &bundle).expect("bundle writes");
        let (https_uri, server) = spawn_tls_refusing_server();
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [
                ReleaseMirror::with_priority(https_uri.clone(), 0).expect("https mirror"),
                ReleaseMirror::with_priority("file:content.awfb", 10).expect("file mirror"),
            ],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy: ReleaseFetchPolicy::new(1, bundle.len() as u64, Some(2_000))
                .expect("policy"),
            signature_policy: ReleaseSignaturePolicy::default(),
            bundles: vec![bundle_ref.clone()],
        };
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let report = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect("fetch falls back to file mirror");

        assert_eq!(report.status, MirrorFetchStatus::Fetched);
        assert_eq!(report.attempts.len(), 2);
        assert!(
            matches!(
                report.attempts[0].status,
                MirrorAttemptStatus::Failed(MirrorFailure::Transport { .. })
            ),
            "{report:?}"
        );
        assert_eq!(report.attempts[0].uri, https_uri);
        assert_eq!(report.attempts[1].status, MirrorAttemptStatus::Fetched);
        server.join().expect("TLS-refusing server exits");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_bundle_rejects_http_body_over_byte_budget() {
        let root = temp_root("http-budget");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        let mut oversized = bundle.clone();
        oversized.extend_from_slice(b"too-large");
        let (uri, server) = spawn_http_server(oversized, "HTTP/1.1 200 OK");
        let bundle_ref =
            ReleaseBundleRef::from_awfb_bytes(&bundle, [ReleaseMirror::new(uri).expect("mirror")])
                .expect("bundle ref");
        let manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy: ReleaseFetchPolicy::new(1, bundle.len() as u64, Some(5_000))
                .expect("policy"),
            signature_policy: arcweft_bundle::release::ReleaseSignaturePolicy::default(),
            bundles: vec![bundle_ref.clone()],
        };
        fs::create_dir_all(&root).expect("root creates");
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let error = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect_err("oversized HTTP body rejects");

        let ReleaseCacheFetchError::NoUsableMirror {
            content_root,
            attempts,
        } = error
        else {
            panic!("expected mirror rejection: {error:?}")
        };
        assert_eq!(content_root, bundle_ref.content_root);
        assert_eq!(attempts.len(), 1);
        assert_eq!(
            attempts[0].status,
            MirrorAttemptStatus::Failed(MirrorFailure::CandidateTooLarge {
                limit: bundle.len() as u64,
                observed_at_least: bundle.len() as u64 + 1
            })
        );
        assert!(!cache.exists());
        server.join().expect("http server exits");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_bundle_rejects_unsigned_file_when_signature_required() {
        let root = temp_root("file-signature-required");
        let cache = root.join("cache");
        let bundle = content_pack(b"voice");
        fs::create_dir_all(&root).expect("root creates");
        fs::write(root.join("content.awfb"), &bundle).expect("bundle writes");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [ReleaseMirror::new("file:content.awfb").expect("mirror")],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy: ReleaseFetchPolicy::default(),
            signature_policy: ReleaseSignaturePolicy::require_signature(None).expect("policy"),
            bundles: vec![bundle_ref.clone()],
        };
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let error = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect_err("unsigned file mirror rejects");

        let ReleaseCacheFetchError::NoUsableMirror {
            content_root,
            attempts,
        } = error
        else {
            panic!("expected mirror rejection: {error:?}")
        };
        assert_eq!(content_root, bundle_ref.content_root);
        assert!(!attempts.is_empty());
        for attempt in attempts {
            assert!(
                matches!(attempt.status, MirrorAttemptStatus::Failed(MirrorFailure::Verification { ref error })
                    if matches!(error.as_ref(), ReleaseManifestError::MissingAwfbSignature { content_root: root } if root == &content_root)
                ),
                "{attempt:?}"
            );
        }
        assert!(!cache.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetch_release_bundle_rejects_untrusted_signature_envelope() {
        let root = temp_root("file-untrusted-signature");
        let cache = root.join("cache");
        let unsigned = content_pack(b"voice");
        let unsigned_ref = ReleaseBundleRef::from_awfb_bytes(
            &unsigned,
            [ReleaseMirror::new("file:unsigned.awfb").expect("mirror")],
        )
        .expect("unsigned bundle ref");
        let envelope = ReleaseSignatureEnvelope::new(
            "other-key",
            RELEASE_SIGNATURE_ALGORITHM_ED25519_V1,
            unsigned_ref.content_root,
            unsigned_ref.kind,
            BundleView::parse(&unsigned, ReadBudget::default())
                .expect("unsigned bundle parses")
                .signing_digest()
                .expect("unsigned signing digest computes"),
            "sig",
        )
        .expect("signature envelope")
        .to_json_bytes()
        .expect("signature envelope encodes");
        let bundle = append_signature_block(unsigned, &envelope);
        fs::create_dir_all(&root).expect("root creates");
        fs::write(root.join("content.awfb"), &bundle).expect("bundle writes");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [ReleaseMirror::new("file:content.awfb").expect("mirror")],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy: ReleaseFetchPolicy::default(),
            signature_policy: ReleaseSignaturePolicy::require_trusted_signers(
                None,
                ["release-key"],
            )
            .expect("policy"),
            bundles: vec![bundle_ref.clone()],
        };
        let manifest_path = root.join("game.awfr");
        fs::write(
            &manifest_path,
            manifest.to_json_bytes().expect("manifest encodes"),
        )
        .expect("manifest writes");

        let error = fetch_release_bundle_to_cache(&manifest_path, bundle_ref.content_root, &cache)
            .expect_err("untrusted signature rejects");

        let ReleaseCacheFetchError::NoUsableMirror {
            content_root,
            attempts,
        } = error
        else {
            panic!("expected mirror rejection: {error:?}")
        };
        assert_eq!(content_root, bundle_ref.content_root);
        assert!(!attempts.is_empty());
        for attempt in attempts {
            assert!(
                matches!(attempt.status, MirrorAttemptStatus::Failed(MirrorFailure::Verification { ref error })
                    if matches!(error.as_ref(), ReleaseManifestError::UntrustedSigner {content_root: root, signer_id}
                        if root == &content_root && signer_id == "other-key")
                ),
                "{attempt:?}"
            );
        }
        assert!(!cache.exists());
        let _ = fs::remove_dir_all(root);
    }

    fn content_pack(bytes: &'static [u8]) -> Vec<u8> {
        encode_bundle(
            BundleKind::ContentPack,
            br#"{"kind":"content"}"#,
            vec![SectionInput::embedded(
                SectionId::from_bytes([2; 16]),
                BundleSectionKind::AssetBlob,
                1,
                ContentResidency::OnDemand,
                false,
                bytes,
            )],
        )
        .expect("content pack encodes")
    }

    fn fetch_plan_with_network_policy(
        network_policy: ReleaseNetworkFetchPolicy,
    ) -> ReleaseFetchPlan {
        let bundle = content_pack(b"voice");
        let bundle_ref = ReleaseBundleRef::from_awfb_bytes(
            &bundle,
            [ReleaseMirror::new("https://cdn.example.test/content.awfb").expect("mirror")],
        )
        .expect("bundle ref");
        let manifest = ReleaseManifest {
            schema_version: arcweft_bundle::release::RELEASE_MANIFEST_SCHEMA_VERSION,
            fetch_policy: ReleaseFetchPolicy::new(1, bundle.len() as u64, Some(5_000))
                .expect("policy")
                .with_network_policy(network_policy)
                .expect("network policy"),
            signature_policy: ReleaseSignaturePolicy::default(),
            bundles: vec![bundle_ref.clone()],
        };
        manifest
            .fetch_plan(bundle_ref.content_root)
            .expect("fetch plan")
    }

    fn game_bundle() -> ArcweftBundle {
        ArcweftBundle::try_new(
            BundleManifest {
                profile_id: None,
                profile_kind: None,
                entry: Some("main".to_owned()),
                adapter: None,
                locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
                adapter_manifest_ids: Vec::new(),
                required_host_calls: Vec::new(),
                runtime: BundleRuntimeBinding {
                    artifact_fingerprint: fixture_runtime_artifact_fingerprint(),
                    entry_flow: Some("flow.main".to_owned()),
                },
            },
            source_map("main.arcw", "flow main { return \"ok\" }"),
            minimal_awbc_program(),
            DialogueContentCatalog::new(),
        )
        .expect("standard dialogue source joins source map")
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

    fn minimal_awbc_program() -> AwbcProgram {
        let flow = arcweft_core::plan::FlowRuntimeId::from_checked_declaration_digest(
            [0x32; 32],
            "flow.main",
        )
        .expect("test checked Flow identity");
        AwbcProgram {
            strings: vec!["entry.main".to_owned()],
            signatures: vec![AwbcSignature {
                params: Vec::new(),
                result: None,
                effects: AwbcEffectSetId(0),
            }],
            frame_layouts: vec![AwbcFrameLayout {
                scopes: Vec::new(),
                slots: Vec::new(),
                max_scope_depth: 0,
            }],
            functions: vec![AwbcFunction {
                definition: arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(*blake3::hash(b"crates.arcweft-project-loader.src.cache.release.minimal_awbc_program.definition.0.v1\0").as_bytes()),
                semantic_role: arcweft_core::plan::RuntimeFunctionSemanticRole::Ordinary,
                public_id: Some(AwbcStringId(0)),
                kind: AwbcFunctionKind::Flow,
                signature: AwbcSignatureId(0),
                type_context: None,
                input_ownership: Vec::new(),
                frame_layout: AwbcFrameLayoutId(0),
                blocks: AwbcTableRange::new(0, 1),
                entry_block: AwbcBlockId(0),
                flags: AwbcFunctionFlags::empty().with(AwbcFunctionFlag::Deterministic),
            }],
            flow_bindings: vec![AwbcFlowBinding {
                flow: flow.clone(),
                function: AwbcFunctionId(0),
            }],
            flow_executables: vec![AwbcFlowExecutable {
                metadata: RuntimeFlowExecutable {
                    flow,
                    contract: FlowContractHash::from_bytes([0x32; 32]),
                    controller: None,
                },
                function: AwbcFunctionId(0),
            }],
            blocks: vec![AwbcBlock {
                owner: AwbcFunctionId(0),
                instructions: AwbcTableRange::new(0, 0),
                terminator: AwbcTerminator::Return { value: None },
                safe_point: AwbcSafePointKind::FlowEntry,
                source_map: None,
            }],
            entries: vec![AwbcEntry {
                runtime_id: arcweft_core::plan::EntryRuntimeId::from_source_entity_body(
                    "entry.main",
                )
                .expect("test entry ID is valid"),
                binding: arcweft_core::entry::EntryBindingIdentity::from_bytes([1; 32]),
                public_id: AwbcStringId(0),
                kind: AwbcEntryKind::Cli,
                target: AwbcEntryTarget::Function {
                    function: AwbcFunctionId(0),
                },
                roles: arcweft_core::entry::RuntimeEntryRoles::None,
            }],
            ..AwbcProgram::default()
        }
    }

    fn append_signature_block(mut bytes: Vec<u8>, signature: &[u8]) -> Vec<u8> {
        let signature_offset = bytes.len();
        bytes.extend_from_slice(signature);
        write_u64(&mut bytes, 56, signature_offset as u64);
        write_u64(&mut bytes, 64, signature.len() as u64);
        let file_len = bytes.len() as u64;
        write_u64(&mut bytes, 72, file_len);
        bytes
    }

    fn write_u64(bytes: &mut [u8], offset: usize, value: u64) {
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn spawn_http_server(body: Vec<u8>, status: &'static str) -> (String, thread::JoinHandle<()>) {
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
                "{status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .expect("test HTTP headers write");
            stream.write_all(&body).expect("test HTTP body writes");
            stream.flush().expect("test HTTP response flushes");
            stream
                .shutdown(Shutdown::Write)
                .expect("test HTTP response shuts down");
        });
        (format!("http://{addr}/content.awfb"), handle)
    }

    fn spawn_tls_refusing_server() -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("test HTTPS listener binds");
        let addr = listener.local_addr().expect("test HTTPS local addr");
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("test HTTPS accepts request");
            let mut buffer = [0_u8; 256];
            let _ = stream.read(&mut buffer);
            let _ = stream.shutdown(Shutdown::Both);
        });
        (format!("https://{addr}/content.awfb"), handle)
    }

    fn temp_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "arcweft-release-cache-{label}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ))
    }
}
