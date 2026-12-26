//! Mirror selection, admission and attempt history for bundles and external payloads.

use super::store::FilesystemCacheStore;
use arcweft_bundle::release::{
    ReleaseFetchPolicy, ReleaseManifestError, ReleaseMirror, ReleaseMirrorLocation,
};
use arcweft_project::fingerprint::BuildDigest;
use serde::Serialize;

use std::{fs::File, io::Read, path::Path, time::Duration};

/// Source of a verified release object.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorFetchStatus {
    CacheHit,
    Fetched,
}

/// One attempt within a mirror, numbered from one in actual fetch order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MirrorAttempt {
    pub uri: String,
    pub attempt: u8,
    #[serde(flatten)]
    pub status: MirrorAttemptStatus,
}

/// Terminal outcome for a single attempt, including skipped and rejected candidates.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", content = "failure", rename_all = "snake_case")]
pub enum MirrorAttemptStatus {
    CacheMiss { message: String },
    Fetched,
    Hit,
    SkippedUnsupportedScheme,
    Failed(MirrorFailure),
}

/// Content, transport or policy rejection retained in the fetch report.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MirrorFailure {
    HttpsRequired,
    ProxyProfileUnavailable { profile: String },
    AuthProfileUnavailable { profile: String },
    ClientProfileUnavailable { profile: String },
    File { message: String },
    Transport { message: String },
    HttpStatus { status: u16 },
    Body { message: String },
    CandidateTooLarge { limit: u64, observed_at_least: u64 },
    Verification { error: Box<ReleaseManifestError> },
}

impl MirrorFailure {
    fn retryable(&self) -> bool {
        matches!(
            self,
            Self::File { .. }
                | Self::Transport { .. }
                | Self::HttpStatus { .. }
                | Self::Body { .. }
                | Self::Verification { .. }
        )
    }
}

pub(super) struct MirrorFetch<'a> {
    pub store: &'a FilesystemCacheStore,
    pub directory: &'a Path,
    pub policy: &'a ReleaseFetchPolicy,
    pub digest: BuildDigest,
}

pub(super) struct VerifiedMirror<T> {
    pub status: MirrorFetchStatus,
    pub uri: String,
    pub bytes: Vec<u8>,
    pub verified: T,
    pub attempts: Vec<MirrorAttempt>,
}

pub(super) enum Rejection<E> {
    Retry(ReleaseManifestError),
    Fatal(E),
}

impl MirrorFetch<'_> {
    /// Verification runs before any cache object or reference is published.
    /// Each owner decides whether a rejected candidate permits another mirror.
    pub(super) fn fetch<T, E>(
        &self,
        mirrors: &[ReleaseMirror],
        verify: impl Fn(MirrorFetchStatus, &[u8]) -> Result<T, Rejection<E>>,
        exhausted: impl FnOnce(Vec<MirrorAttempt>) -> E,
    ) -> Result<VerifiedMirror<T>, E> {
        let mut attempts = Vec::new();
        for mirror in mirrors {
            let record = |attempt, status| MirrorAttempt {
                uri: mirror.uri.clone(),
                attempt,
                status,
            };
            let Some(location) = mirror.location() else {
                attempts.push(record(1, MirrorAttemptStatus::SkippedUnsupportedScheme));
                continue;
            };
            let status = if location == ReleaseMirrorLocation::Cache {
                MirrorFetchStatus::CacheHit
            } else {
                MirrorFetchStatus::Fetched
            };
            for attempt in 1..=self.policy.max_attempts_per_mirror {
                let bytes = match self.read(mirror, location) {
                    Ok(bytes) => bytes,
                    Err(failure) => {
                        let retry = matches!(&failure, MirrorAttemptStatus::Failed(error) if error.retryable());
                        attempts.push(record(attempt, failure));
                        if retry {
                            continue;
                        }
                        break;
                    }
                };
                let verified = match verify(status, &bytes) {
                    Ok(result) => result,
                    Err(Rejection::Fatal(error)) => return Err(error),
                    Err(Rejection::Retry(error)) => {
                        attempts.push(record(
                            attempt,
                            MirrorAttemptStatus::Failed(MirrorFailure::Verification {
                                error: Box::new(error),
                            }),
                        ));
                        continue;
                    }
                };
                attempts.push(record(
                    attempt,
                    match status {
                        MirrorFetchStatus::CacheHit => MirrorAttemptStatus::Hit,
                        MirrorFetchStatus::Fetched => MirrorAttemptStatus::Fetched,
                    },
                ));
                return Ok(VerifiedMirror {
                    status,
                    uri: mirror.uri.clone(),
                    bytes,
                    verified,
                    attempts,
                });
            }
        }
        Err(exhausted(attempts))
    }

    fn read(
        &self,
        mirror: &ReleaseMirror,
        location: ReleaseMirrorLocation<'_>,
    ) -> Result<Vec<u8>, MirrorAttemptStatus> {
        match location {
            ReleaseMirrorLocation::Cache => {
                return self.store.read_object(self.digest).map_err(|error| {
                    MirrorAttemptStatus::CacheMiss {
                        message: error.to_string(),
                    }
                });
            }
            ReleaseMirrorLocation::File(path) => read_file(
                &self.directory.join(path),
                self.policy.candidate_byte_budget,
            ),
            ReleaseMirrorLocation::Http | ReleaseMirrorLocation::Https => read_network(
                &mirror.uri,
                self.policy,
                location == ReleaseMirrorLocation::Https,
            ),
        }
        .map_err(MirrorAttemptStatus::Failed)
    }
}

fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, MirrorFailure> {
    let failure = |error: std::io::Error| MirrorFailure::File {
        message: error.to_string(),
    };
    let file = File::open(path).map_err(failure)?;
    let length = file.metadata().map_err(failure)?.len();
    if length > limit {
        return Err(MirrorFailure::CandidateTooLarge {
            limit,
            observed_at_least: length,
        });
    }
    read_limited(file, limit)
}

/// Bound the actual read even if a file grows after the metadata check or a
/// server sends a streamed response with no Content-Length.
fn read_limited(reader: impl Read, limit: u64) -> Result<Vec<u8>, MirrorFailure> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| MirrorFailure::Body {
            message: error.to_string(),
        })?;
    let observed_at_least = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if observed_at_least > limit {
        return Err(MirrorFailure::CandidateTooLarge {
            limit,
            observed_at_least,
        });
    }
    Ok(bytes)
}

pub(super) fn validate_network_policy(
    policy: &ReleaseFetchPolicy,
    https: bool,
) -> Result<(), MirrorFailure> {
    let policy = &policy.network_policy;
    if policy.require_https && !https {
        return Err(MirrorFailure::HttpsRequired);
    }
    if let Some(profile) = &policy.proxy_profile {
        return Err(MirrorFailure::ProxyProfileUnavailable {
            profile: profile.clone(),
        });
    }
    if let Some(profile) = &policy.auth_profile {
        return Err(MirrorFailure::AuthProfileUnavailable {
            profile: profile.clone(),
        });
    }
    if let Some(profile) = &policy.client_profile {
        return Err(MirrorFailure::ClientProfileUnavailable {
            profile: profile.clone(),
        });
    }
    Ok(())
}

fn read_network(
    uri: &str,
    policy: &ReleaseFetchPolicy,
    https: bool,
) -> Result<Vec<u8>, MirrorFailure> {
    validate_network_policy(policy, https)?;
    let mut config = ureq::Agent::config_builder()
        .https_only(https)
        .http_status_as_error(false)
        .max_response_header_size(16 * 1024);
    if !https {
        config = config.max_redirects(0).proxy(None);
    }
    if let Some(limit) = policy.cancel_after_millis {
        let timeout = Duration::from_millis(limit);
        config = config
            .timeout_global(Some(timeout))
            .timeout_connect(Some(timeout));
    }
    let agent = ureq::Agent::new_with_config(config.build());
    let mut response = agent
        .get(uri)
        .header("User-Agent", &policy.network_policy.user_agent)
        .header("Accept", "application/octet-stream")
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|error| MirrorFailure::Transport {
            message: error.to_string(),
        })?;
    if response.status().as_u16() != 200 {
        return Err(MirrorFailure::HttpStatus {
            status: response.status().as_u16(),
        });
    }
    read_limited(
        response.body_mut().as_reader(),
        policy.candidate_byte_budget,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_without_a_length_reads_at_most_one_byte_past_the_limit() {
        let mut stream = std::io::Cursor::new(b"payload");
        assert_eq!(
            read_limited(&mut stream, 3),
            Err(MirrorFailure::CandidateTooLarge {
                limit: 3,
                observed_at_least: 4
            })
        );
        assert_eq!(stream.position(), 4);
        assert_eq!(read_limited(&mut stream, 3).unwrap(), b"oad");
        assert_eq!(read_limited(&mut stream, 0).unwrap(), b"");
    }
}
