use crate::test_support::TestProject;
use arcweft_adapter_context::capabilities::RuntimeHostRunnerKind;
use arcweft_character::id::CharacterId;
use arcweft_lang_sema::types::CharacterNominalType;
use arcweft_lsp::profiles::{LspProfileResolver, LspProfileTestHarness};

#[test]
fn profile_loads_character_manifest_into_completion_type_environment() {
    let project = TestProject::new("lsp-character-manifest");
    project.write(
        "arcw.toml",
        r#"schema = 1

[package]
id = "org.arcweft.tests.lsp-character-manifest"
version = "0.1.0"

[content-units.characters]
roots = ["@character.akane"]
visibility = "package"
demand = "required"

[profiles.game]
kind = "game"
entry = "@entry.game.main"
source = "src/main.arcw"

[profiles.game.content.characters]
residency = "startup"
placement = "embedded"
compression = "none"
"#,
    );
    project.write(
        "src/main.arcw",
        "flow @flow.main main() -> String { return \"ok\" }\n",
    );
    project.write(
        "assets/akane.awchar/character.awchar.json",
        r#"{
  "format": "arcweft.character",
  "version": 1,
  "character": "character.akane",
  "canvas": { "width": 96, "height": 128 },
  "anchor": { "x": 48, "y": 128 },
  "default_look": "normal",
  "parts": [{
    "id": "body",
    "z": 0,
    "variants": [{
      "id": "default",
      "asset": "layers/body.png",
      "rect": { "x": 0, "y": 0, "width": 96, "height": 128 },
      "opacity": 255,
      "blend": "normal",
      "clipping": false
    }]
  }],
  "looks": [
    { "id": "normal", "select": [{ "part": "body", "variant": "default" }] },
    { "id": "smile", "select": [{ "part": "body", "variant": "default" }] }
  ]
}"#,
    );
    project.write(
        "assets/akane.awchar/layers/body.png",
        include_bytes!(
            "../../arcweft-character/tests/fixtures/zundamon.awchar/layers/body--default.png"
        ),
    );

    let mut resolver = LspProfileTestHarness::new(LspProfileResolver::new(
        RuntimeHostRunnerKind::Native,
        Some("game".to_owned()),
    ));
    let build = resolver
        .resolve_for_document_path(&project.path("src/main.arcw"))
        .expect("profile construction");
    let profile = build.publish_for_test();

    assert!(
        profile.diagnostics().is_empty(),
        "{:?}",
        profile.diagnostics()
    );
    assert_eq!(profile.characters().len(), 1);
    let character = CharacterId::try_new("character.akane").expect("character");
    assert_eq!(
        profile
            .accepted_environment()
            .expect("published profile environment")
            .registered_world()
            .expect("clean profile executable")
            .environment()
            .character_enum_variants(&CharacterNominalType::Look { character })
            .expect("registered look variants")
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["normal", "smile"]
    );
}
