use super::*;
use crate::test_support::TestProject;
use arcweft_adapter_context::capabilities::RuntimeHostRunnerKind;
use arcweft_manifest_model::RawDigest;
use std::sync::Arc;

const TRUCK_METADATA: &str =
    include_str!("../../../arcweft-adapter-metadata/tests/fixtures/truck-rust.adapter.json");

#[test]
fn resolves_project_profile_and_external_module_metadata() {
    let project = TestProject::new("lsp-profile-resolve");
    project.write(
        "arcw.toml",
        &external_module_manifest(TRUCK_METADATA, "generated/truck.adapter.json"),
    );
    project.write("src/main.arcw", "flow @flow.main main {}\n");
    project.write("generated/truck.adapter.json", TRUCK_METADATA);

    let mut resolver = LspProfileTestHarness::new(LspProfileResolver::new(
        RuntimeHostRunnerKind::Native,
        Some("dev".into()),
    ));
    let profile = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect("profile construction")
        .publish_for_test();

    assert!(
        profile.diagnostics().is_empty(),
        "unexpected diagnostics: {:?}",
        profile.diagnostics()
    );
    assert_eq!(profile.adapter().id().as_str(), "sans-io");
    assert!(profile.adapter().symbols().iter().any(|symbol| {
        symbol
            .path()
            .segments()
            .iter()
            .map(arcweft_adapter_context::manifest::AdapterSymbolSegment::as_str)
            .eq(["mini_games", "truck", "TruckResult"])
    }));
}

#[test]
fn failed_rebuild_preserves_generation_and_cache() {
    let project = TestProject::new("lsp-profile-failed-rebuild");
    project.write(
        "arcw.toml",
        &minimal_manifest("lsp-profile-failed-rebuild", "server", ""),
    );
    project.write("src/main.arcw", "fn main() -> Unit { () }\n");
    let mut resolver = LspProfileTestHarness::new(LspProfileResolver::new(
        RuntimeHostRunnerKind::Native,
        Some("dev".into()),
    ));
    let first = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect("first profile construction")
        .publish_for_test();
    assert!(first.diagnostics().is_empty(), "{:?}", first.diagnostics());
    let accepted = first.state().current().expect("first accepted environment");
    accepted.seed_signature_cache_for_test(0);
    let generation = accepted.generation();
    let cache = accepted.signature_cache_snapshot_for_test();

    project.write("src/main.arcw", "fn main( {\n");
    let failed = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect_err("invalid source rejects construction");

    assert_eq!(failed.kind(), LspProfileDiagnosticKind::ProjectSourceParse);
    assert_eq!(failed.resource(), Some("src/main.arcw"));
    // A recoverable grammar error carries its original revision and exact range.
    let invalid = "fn value() -> i32 { 10%3 }";
    project.write("src/main.arcw", invalid);
    let grammar = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect_err("invalid expression cannot replace the accepted profile");
    assert_eq!(grammar.kind(), LspProfileDiagnosticKind::ProjectSourceParse);
    let span = grammar.source().expect("recoverable syntax error");
    assert_eq!(&invalid[span.range().as_range()], "%");
    let retained = first
        .state()
        .current()
        .expect("accepted environment is retained");
    assert!(Arc::ptr_eq(&retained, &accepted));
    assert_eq!(retained.generation(), generation);
    assert_eq!(retained.signature_cache_snapshot_for_test(), cache);
}

#[test]
fn profile_construction_does_not_publish_accepted_state() {
    let project = TestProject::new("lsp-profile-construction-only");
    project.write(
        "arcw.toml",
        &minimal_manifest("lsp-profile-construction-only", "server", ""),
    );
    project.write("src/main.arcw", "fn main() -> Unit { () }\n");
    let mut resolver = LspProfileTestHarness::new(LspProfileResolver::new(
        RuntimeHostRunnerKind::Native,
        Some("dev".into()),
    ));

    let build = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect("profile construction");

    assert!(build.profile().state().current().is_none());
    assert_eq!(build.candidate().overlays().iter().count(), 0);
}

#[test]
fn invalid_external_metadata_preserves_the_real_accepted_profile_state() {
    let project = TestProject::new("lsp-profile-malformed-adapter-path");
    project.write(
        "arcw.toml",
        &external_module_manifest(TRUCK_METADATA, "generated/truck.adapter.json"),
    );
    project.write("src/main.arcw", "fn main() -> Unit { () }\n");
    project.write("generated/truck.adapter.json", TRUCK_METADATA);
    let mut resolver = LspProfileTestHarness::new(LspProfileResolver::new(
        RuntimeHostRunnerKind::Native,
        Some("dev".into()),
    ));
    let first = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect("first profile construction")
        .publish_for_test();
    assert!(first.diagnostics().is_empty(), "{:?}", first.diagnostics());
    let accepted = first.state().current().expect("first accepted environment");
    accepted.seed_signature_cache_for_test(0);
    let generation = accepted.generation();
    let cache = accepted.signature_cache_snapshot_for_test();

    project.write("generated/truck.adapter.json", "{ not valid metadata");
    let failed = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect_err("invalid adapter metadata rejects construction");

    assert_eq!(
        failed.kind(),
        LspProfileDiagnosticKind::ExternalModuleMetadataParse
    );
    let retained = first
        .state()
        .current()
        .expect("accepted environment is retained");
    assert!(Arc::ptr_eq(&retained, &accepted));
    assert!(Arc::ptr_eq(
        retained.executable().expect("retained executable"),
        accepted.executable().expect("accepted executable")
    ));
    assert_eq!(retained.generation(), generation);
    assert_eq!(retained.signature_cache_snapshot_for_test(), cache);
}

#[test]
fn missing_manifest_is_reported_without_absolute_path() {
    let project = TestProject::new("lsp-profile-missing");
    project.write("src/main.arcw", "flow @flow.main main {}\n");
    let mut resolver =
        LspProfileTestHarness::new(LspProfileResolver::new(RuntimeHostRunnerKind::Native, None));

    let diagnostic = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect_err("missing manifest rejects construction");

    assert_eq!(
        diagnostic.kind(),
        LspProfileDiagnosticKind::WorkspaceManifestNotFound
    );
    assert!(
        !diagnostic
            .message()
            .contains(project.root().to_string_lossy().as_ref())
    );
}

#[test]
fn failed_topology_resource_uses_owner_relative_identity() {
    let project = TestProject::new("lsp-profile-token-map-range");
    let manifest = r#"schema = 1

[package]
id = "org.arcweft.lsp-profile-token-map-range"
version = "0.1.0"

[content-units.characters]
roots = ["@character.missing"]
visibility = "package"
demand = "required"

[profiles.other]
kind = "game"
entry = "@entry.game.main"
source = "src/main.arcw"

[profiles.other.content.characters]
residency = "startup"
placement = "embedded"
compression = "none"

[profiles.dev]
kind = "game"
entry = "@entry.game.main"
source = "src/main.arcw"

[profiles.dev.content.characters]
residency = "startup"
placement = "embedded"
compression = "none"
"#;
    project.write("arcw.toml", manifest);
    project.write("src/main.arcw", "fn main() -> Unit { () }\n");
    let mut resolver = LspProfileTestHarness::new(LspProfileResolver::new(
        RuntimeHostRunnerKind::Native,
        Some("dev".into()),
    ));

    let diagnostic = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect_err("missing character manifest rejects construction");
    assert_eq!(
        diagnostic.kind(),
        LspProfileDiagnosticKind::CharacterManifestRead
    );
    assert_eq!(diagnostic.profile_id(), Some("dev"));
    assert_eq!(
        diagnostic.resource(),
        Some("assets/missing.awchar/character.awchar.json")
    );
    assert!(diagnostic.source().is_none());
}

#[test]
fn missing_external_module_metadata_diagnostic_keeps_profile_relative_resource() {
    let project = TestProject::new("lsp-profile-rust-missing");
    project.write(
        "arcw.toml",
        &external_module_manifest(TRUCK_METADATA, "generated/missing.adapter.json"),
    );
    project.write("src/main.arcw", "flow @flow.main main {}\n");
    let mut resolver = LspProfileTestHarness::new(LspProfileResolver::new(
        RuntimeHostRunnerKind::Native,
        Some("dev".into()),
    ));

    let diagnostic = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect_err("missing adapter metadata rejects construction");
    assert_eq!(
        diagnostic.kind(),
        LspProfileDiagnosticKind::ExternalModuleMetadataRead
    );

    assert_eq!(diagnostic.profile_id(), Some("dev"));
    assert_eq!(
        diagnostic.resource(),
        Some("generated/missing.adapter.json")
    );
    assert!(
        !diagnostic
            .message()
            .contains(project.root().to_string_lossy().as_ref())
    );
}

#[test]
fn invalid_external_module_metadata_diagnostic_keeps_profile_relative_resource() {
    let project = TestProject::new("lsp-profile-rust-invalid");
    let invalid = "{ not json";
    project.write(
        "arcw.toml",
        &external_module_manifest(invalid, "generated/bad.adapter.json"),
    );
    project.write("src/main.arcw", "flow @flow.main main {}\n");
    project.write("generated/bad.adapter.json", invalid);
    let mut resolver = LspProfileTestHarness::new(LspProfileResolver::new(
        RuntimeHostRunnerKind::Native,
        Some("dev".into()),
    ));

    let diagnostic = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect_err("invalid adapter metadata rejects construction");
    assert_eq!(
        diagnostic.kind(),
        LspProfileDiagnosticKind::ExternalModuleMetadataParse
    );

    assert_eq!(diagnostic.profile_id(), Some("dev"));
    assert_eq!(diagnostic.resource(), Some("generated/bad.adapter.json"));
    assert!(
        !diagnostic
            .message()
            .contains(project.root().to_string_lossy().as_ref())
    );
}

fn minimal_manifest(project: &str, kind: &str, profile_extra: &str) -> String {
    format!(
        r#"schema = 1

[package]
id = "org.arcweft.{project}"
version = "0.1.0"

[profiles.dev]
kind = "{kind}"
entry = "@entry.server.main"
source = "src/main.arcw"
{profile_extra}
"#
    )
}

fn external_module_manifest(metadata: &str, path: &str) -> String {
    let decoded = serde_json::from_str::<serde_json::Value>(metadata).ok();
    let package = decoded
        .as_ref()
        .and_then(|value| value["package"]["id"].as_str())
        .unwrap_or("com.example.truck");
    let version = decoded
        .as_ref()
        .and_then(|value| value["package"]["version"].as_str())
        .unwrap_or("1.2.3");
    let module = decoded
        .as_ref()
        .and_then(|value| value["module"]["id"].as_str())
        .unwrap_or("truck");
    let family = decoded
        .as_ref()
        .and_then(|value| value["target"]["family"].as_str())
        .unwrap_or("rust");
    let abi_hash = decoded
        .as_ref()
        .and_then(|value| value["abi_hash"].as_str())
        .unwrap_or("blake3:0000000000000000000000000000000000000000000000000000000000000000");
    let raw_hash = RawDigest::for_bytes(metadata.as_bytes());
    format!(
        r#"schema = 1

[package]
id = "org.arcweft.lsp-profile-external"
version = "0.1.0"

[external-modules.truck]
mount = "mini_games.truck"
metadata = "{path}"
metadata-hash = "{raw_hash}"
expected-package = "{package}"
expected-version = "{version}"
expected-module = "{module}"
expected-family = "{family}"
expected-abi-hash = "{abi_hash}"
visibility = "package"
demand = "required"

[profiles.dev]
kind = "server"
entry = "@entry.server.main"
source = "src/main.arcw"
external-modules = ["truck"]
"#
    )
}
