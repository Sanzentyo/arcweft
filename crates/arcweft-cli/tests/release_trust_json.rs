#[path = "support/cli.rs"]
mod cli;
#[path = "../../../tests/support/release_trust.rs"]
mod release_trust_fixture;

use arcweft_bundle::container::BundleDigest;
use cli::CommandOutput;
use release_trust_fixture::{
    BAD_DIGEST_PAYLOAD, CHANNEL, EXTERNAL_PAYLOAD, KEY_EPOCH, REJECTIONS, ReleaseTrustCase,
    SHORT_PAYLOAD, build_release_trust_fixture,
};
use serde_json::Value;
use std::path::Path;

#[test]
fn release_verify_json_success_reports_machine_readable_evidence() {
    let fixture = build_release_trust_fixture(ReleaseTrustCase::SuccessCacheHit);
    let output = run_verify(&fixture.archive_path, &fixture.cache_root, CHANNEL);
    output.assert_success();
    let json = output.json();

    assert_eq!(json["success"], Value::Bool(true));
    assert!(contains_code(&json, "base_signature_valid"));
    assert!(contains_code(&json, "patch_signature_valid"));
    assert!(contains_code(&json, "external_payload_verified"));
    let payload = &json["payloads"][0];
    assert_eq!(payload["state"], "verified");
    assert_eq!(
        payload["fetch_report"]["decoded_size"],
        EXTERNAL_PAYLOAD.len()
    );
    assert!(payload.get("reason").is_none());
}

#[test]
fn release_verify_json_failure_still_prints_typed_evidence() {
    for &(case, expected_code) in REJECTIONS {
        let fixture = build_release_trust_fixture(case);
        let output = run_verify(&fixture.archive_path, &fixture.cache_root, CHANNEL);
        output.assert_exit(1);
        let json = output.json();
        assert_eq!(json["success"], Value::Bool(false));
        let payload = &json["payloads"][0];
        match case {
            ReleaseTrustCase::ExternalPayloadDigestMismatch => {
                assert_eq!(payload["state"], "invalid");
                let digest = |bytes: &[u8]| serde_json::to_value(BundleDigest::of(bytes)).unwrap();
                assert_eq!(
                    payload["reason"],
                    serde_json::json!({
                        "kind":"digest_mismatch",
                        "expected": digest(EXTERNAL_PAYLOAD),
                        "actual": digest(BAD_DIGEST_PAYLOAD),
                    })
                );
            }
            ReleaseTrustCase::ExternalPayloadSizeMismatch => {
                assert_eq!(payload["state"], "invalid");
                assert_eq!(
                    payload["reason"],
                    serde_json::json!({
                        "kind":"byte_length_mismatch", "expected":EXTERNAL_PAYLOAD.len(), "actual":SHORT_PAYLOAD.len(),
                    })
                );
            }
            ReleaseTrustCase::ExternalPayloadMissing => {
                assert_eq!(payload["state"], "missing_bytes");
                assert!(payload.get("fetch_report").is_none());
            }
            _ => {}
        }
        assert!(
            contains_code(&json, expected_code),
            "missing {expected_code} in {json:#}"
        );
    }
}

#[test]
fn release_verify_json_wrong_policy_is_failure_for_same_archive() {
    let fixture = build_release_trust_fixture(ReleaseTrustCase::SuccessCacheHit);
    let output = run_verify(&fixture.archive_path, &fixture.cache_root, "other-channel");
    output.assert_exit(1);
    let json = output.json();
    assert_eq!(json["success"], Value::Bool(false));
    assert!(contains_code(&json, "wrong_signing_policy"));
}

#[test]
fn release_publish_remote_dry_run_json_does_not_write_objects() {
    let fixture = build_release_trust_fixture(ReleaseTrustCase::SuccessFileMirror);
    let remote_root = fixture.root().join("remote-dry-run");
    let output = CommandOutput::run(publish_args(fixture.root(), &remote_root, true))
        .expect("arcw release publish dry-run runs");
    output.assert_success();
    let json = output.json();

    assert_eq!(json["mode"], Value::String("dry_run".to_owned()));
    assert_eq!(json["success"], Value::Bool(true));
    assert_eq!(
        json["artifacts"]
            .as_array()
            .and_then(|artifacts| artifacts.last())
            .and_then(|artifact| artifact["kind"].as_str()),
        Some("awfr_archive")
    );
    assert!(
        !remote_root.exists(),
        "dry-run should not create the object-directory root"
    );
}

#[test]
fn release_publish_remote_json_then_release_verify_json_succeeds() {
    let fixture = build_release_trust_fixture(ReleaseTrustCase::SuccessFileMirror);
    let remote_root = fixture.root().join("remote-publish");
    let output = CommandOutput::run(publish_args(fixture.root(), &remote_root, false))
        .expect("arcw release publish runs");
    output.assert_success();
    let publish_json = output.json();
    assert_eq!(publish_json["success"], Value::Bool(true));

    let verify_output = run_verify(&remote_root.join("game.awfr"), &fixture.cache_root, CHANNEL);
    verify_output.assert_success();
    let verify_json = verify_output.json();
    assert_eq!(verify_json["success"], Value::Bool(true));
}

fn run_verify(archive: &Path, cache: &Path, channel: &str) -> CommandOutput {
    CommandOutput::run([
        "release".to_owned(),
        "verify".to_owned(),
        "--archive".to_owned(),
        archive.display().to_string(),
        "--cache-root".to_owned(),
        cache.display().to_string(),
        "--policy".to_owned(),
        "release-consume".to_owned(),
        "--channel".to_owned(),
        channel.to_owned(),
        "--key-epoch-min".to_owned(),
        KEY_EPOCH.to_string(),
        "--key-epoch-max".to_owned(),
        (KEY_EPOCH + 1).to_string(),
        "--payload-mode".to_owned(),
        "required-residency".to_owned(),
        "--json".to_owned(),
    ])
    .expect("arcw release verify runs")
}

fn contains_code(json: &Value, expected_code: &str) -> bool {
    json["trust"].as_array().is_some_and(|evidence| {
        evidence
            .iter()
            .any(|entry| entry["code"].as_str() == Some(expected_code))
    })
}

fn publish_args(root: &Path, remote_root: &Path, dry_run: bool) -> Vec<String> {
    let mut args = vec![
        "release".to_owned(),
        "publish".to_owned(),
        "--backend".to_owned(),
        "object-directory".to_owned(),
        "--destination-root".to_owned(),
        remote_root.display().to_string(),
        "--require-signature-artifact".to_owned(),
        "--artifact".to_owned(),
        artifact_arg("awfb", root, "artifacts/base.awfb"),
        "--artifact".to_owned(),
        artifact_arg("patch", root, "artifacts/patch.awfb"),
        "--artifact".to_owned(),
        artifact_arg("awfb", root, "artifacts/target.awfb"),
        "--artifact".to_owned(),
        artifact_arg("external_payload", root, "artifacts/payload.bin"),
        "--artifact".to_owned(),
        artifact_arg("signature", root, "game.awfr.sig"),
        "--artifact".to_owned(),
        artifact_arg("awfr", root, "game.awfr"),
    ];
    if dry_run {
        args.push("--dry-run".to_owned());
    }
    args.push("--json".to_owned());
    args
}

fn artifact_arg(kind: &str, root: &Path, relative: &str) -> String {
    format!("{kind}:{}:{relative}", root.join(relative).display())
}
