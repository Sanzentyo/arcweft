//! Exercise authored fixtures through the same binary and adapter selection as users.

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/arcw")
}

fn arcw_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", dir.display()))
        .map(|entry| entry.expect("fixture dir entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "arcw"))
        .collect::<Vec<_>>();
    assert!(!files.is_empty(), "empty fixture set {}", dir.display());
    files.sort();
    files
}

fn run(command: &mut Command, expected: i32) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{command:?}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn json_output(command: &mut Command, expected: i32) -> Value {
    let output = run(command.arg("--json"), expected);
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{command:?} produced invalid JSON ({error})\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// Each run owns its file state. A write by one backend must never satisfy a
/// subsequent read by a different backend or a repaired negative fixture.
struct Fixture {
    _temp: tempfile::TempDir,
    source: PathBuf,
    manifest: Option<PathBuf>,
}

impl Fixture {
    fn new(path: &Path) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join(path.file_name().unwrap());
        fs::copy(path, &source).unwrap();
        let assets = path.with_extension("assets");
        if assets.is_dir() {
            copy_fixture_tree(&assets, temp.path());
        }
        let profile = path.with_extension("toml");
        let manifest = profile.is_file().then(|| {
            let target = temp.path().join("arcw.toml");
            fs::copy(profile, &target).unwrap();
            target
        });
        Self {
            _temp: temp,
            source,
            manifest,
        }
    }

    fn command(&self, action: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
        command.arg(action);
        if let Some(manifest) = &self.manifest {
            command
                .arg("--manifest-path")
                .arg(manifest)
                .args(["--profile", "fixture"]);
        } else {
            command.arg(&self.source);
            if action == "run" {
                command.args(["--entry", "entry.main"]);
            }
        }
        command
    }
}

fn copy_fixture_tree(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).expect("fixture asset directory is created");
    for entry in fs::read_dir(source).expect("fixture asset directory is readable") {
        let entry = entry.expect("fixture asset entry is readable");
        let target = destination.join(entry.file_name());
        let kind = entry.file_type().expect("fixture asset type is readable");
        if kind.is_dir() {
            copy_fixture_tree(&entry.path(), &target);
        } else if kind.is_file() {
            fs::copy(entry.path(), target).expect("fixture asset is copied");
        } else {
            panic!("fixture assets contain only files and directories");
        }
    }
}

#[test]
fn source_and_benchmark_fixtures_check_with_their_declared_adapters() {
    for dir in [
        "current_pass/check",
        "spec_should_pass/check",
        "spec_should_pass/bench",
    ] {
        for path in arcw_files(&fixture_root().join(dir)) {
            let fixture = Fixture::new(&path);
            let report = json_output(&mut fixture.command("check"), 0);
            assert_eq!(report["status"], "ok", "{}: {report}", path.display());
        }
    }
}

#[test]
fn run_fixtures_agree_on_returns_and_observable_effects() {
    let cases = ["current_pass/run", "spec_should_pass/run"]
        .into_iter()
        .flat_map(|dir| arcw_files(&fixture_root().join(dir)))
        .chain([samples().join("float-formats.arcw")]);
    for path in cases {
        let name = path.file_stem().unwrap().to_str().unwrap();
        let expected = match name {
            "001_cli_stdout_entry" => None,
            "007_match_return" => Some("one"),
            "002_file_read_task" => Some("missing"),
            "003_file_write_task" => Some("ok"),
            "006_entry_second_flow" => Some("right"),
            "008_method_value_runtime" => Some("alice"),
            "012_contracts" | "014_selection_pipeline" | "015_bfloat_quad" => Some("42"),
            "013_binary16" => Some("1.5"),
            "float-formats" => Some("true"),
            "009_index_runtime" => Some("a"),
            "001_return_done"
            | "002_goto_done"
            | "003_log_then_return"
            | "004_signal_metric_event"
            | "005_loop_break_route"
            | "006_if_goto"
            | "008_scope_return"
            | "005_pure_call_runtime"
            | "010_runtime_step_budget_many_ops" => Some("done"),
            _ => panic!("missing expected outcome for {}", path.display()),
        };
        let mut observations = json!({"signals":[], "metrics":[], "logs":[], "events":[]});
        match name {
            "003_log_then_return" => {
                observations["logs"] = json!([{"level":"info","message":"started"}]);
            }
            "008_scope_return" => {
                observations["logs"] = json!([{"level":"info","message":"value"}]);
            }
            "004_signal_metric_event" => {
                observations["signals"] = json!([{"target":"signal.ready","value":"true"}]);
                observations["metrics"] = json!([{"target":"metric.count","value":"1"}]);
                observations["events"] = json!([{"event":"AppStarted"}]);
            }
            _ => {}
        }
        for executor in ["bytecode-vm", "aot", "awbc-product"] {
            let fixture = Fixture::new(&path);
            let mut command = fixture.command("run");
            command.args(["--mode", "drain", "--steps", "256", "--executor", executor]);
            let Some(value) = expected else {
                assert_eq!(run(&mut command, 0).stdout, b"hello", "{name} {executor}");
                continue;
            };
            let report = json_output(&mut command, 0);
            assert_eq!(
                report["outcome"], "completed",
                "{name} {executor}: {report}"
            );
            assert_eq!(report["return_value"], value, "{name} {executor}");
            let last = report["steps"].as_array().unwrap().last().unwrap();
            assert_eq!(last["observations"], observations, "{name} {executor}");
            if name == "003_file_write_task" {
                let output = fixture
                    .source
                    .parent()
                    .unwrap()
                    .join(".arcweft/save/profile.json");
                assert_eq!(fs::read(output).unwrap(), b"{}", "{name} {executor}");
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Rejection {
    Parse(&'static str),
    TypeCheck(&'static str),
    UnsafeAudit {
        has_reason: bool,
        has_safety_doc: bool,
    },
}

impl Rejection {
    #[track_caller]
    fn check(self, check: &Value, verify: &Value) {
        use arcweft_compiler::project::ProjectCompileStage;
        let row = &check["diagnostics"][0];
        let diagnostic = &row["diagnostic"];
        let primary = &verify["diagnostics"][0];
        assert_eq!(check["status"], "denied");
        let (phase, origin, code) = match self {
            Self::Parse(code) => (
                ProjectCompileStage::Readiness,
                ProjectCompileStage::Parse,
                code,
            ),
            Self::TypeCheck(code) => (
                ProjectCompileStage::TypeCheck,
                ProjectCompileStage::TypeCheck,
                code,
            ),
            Self::UnsafeAudit {
                has_reason,
                has_safety_doc,
            } => {
                assert_eq!(check["stage"], "verify");
                assert_eq!(row["stage"], "verify");
                assert_eq!(check["rejected_obligation_kind"], "unsafe_lifetime_audit");
                let [audit] = verify["unsafe_audits"].as_array().unwrap().as_slice() else {
                    panic!("one unsafe lifetime audit required")
                };
                assert_eq!(audit["has_reason"], has_reason);
                assert_eq!(audit["has_safety_doc"], has_safety_doc);
                assert_eq!(audit["source"], diagnostic["span"]);
                assert_eq!(primary["source"], audit["source"]);
                assert_eq!(primary["severity"], "error");
                assert_eq!(primary["id"], diagnostic["code"]);
                return;
            }
        };
        for report in [check, verify] {
            assert_eq!(report["stage"], phase.as_str());
            let first = &report["diagnostics"][0];
            assert_eq!(first["stage"], origin.as_str());
            assert_eq!(first["diagnostic"]["code"], code);
        }
        assert_eq!(primary["diagnostic"]["span"], diagnostic["span"]);
    }
}

#[test]
fn rejection_fixtures_identify_the_cause_and_pass_after_one_correction() {
    let cases = [
        (
            "001_absolute_unix_path",
            Rejection::TypeCheck("sema.path.invalid_relative_path"),
            "\"/Users/me/profile.json\"",
            "/Users/me/profile.json",
            "profile.json",
        ),
        (
            "002_absolute_windows_path",
            Rejection::TypeCheck("sema.path.invalid_relative_path"),
            "\"C:\\\\Users\\\\me\\\\profile.json\"",
            "C:\\\\Users\\\\me\\\\profile.json",
            "profile.json",
        ),
        (
            "005_bare_relative_goto",
            Rejection::TypeCheck("sema.value.unresolved"),
            "@.next",
            "@.next",
            "@flow.next",
        ),
        (
            "006_missing_capability_effect",
            Rejection::TypeCheck("AWF-EFX-001"),
            "effects {}",
            "effects {}",
            "effects { stdio.write }",
        ),
        (
            "007_direct_network_without_capability",
            Rejection::TypeCheck("sema.call.unknown_target"),
            "fetch",
            "flow main",
            "fn fetch(url: String) -> String { url }\nflow main",
        ),
        (
            "009_ambiguous_bare_dot_id",
            Rejection::TypeCheck("sema.type.unavailable"),
            ".next",
            ".next",
            "@flow.next",
        ),
        (
            "013_continue_expr_position_rejected",
            Rejection::Parse("syntax.expression.statement"),
            "continue",
            "= continue",
            "= 1i32",
        ),
        (
            "014_let_else_non_diverging_rejected",
            Rejection::TypeCheck("sema.let_else.continues"),
            "let .Some(value)",
            "log.info(\"missing\")",
            "return \"missing\"",
        ),
        (
            "015_break_value_in_while_rejected",
            Rejection::TypeCheck("sema.break.value_target"),
            "1i32",
            "break 1i32",
            "break",
        ),
        (
            "016_yield_in_flow_rejected",
            Rejection::TypeCheck("sema.yield.context"),
            "yield 1i32",
            "yield 1i32",
            "let value = 1i32",
        ),
        (
            "017_out_in_flow_rejected",
            Rejection::TypeCheck("sema.control.target"),
            "out 1i32",
            "out 1i32",
            "let value = 1i32",
        ),
        (
            "019_unsafe_lifetime_missing_reason_rejected",
            Rejection::UnsafeAudit {
                has_reason: false,
                has_safety_doc: true,
            },
            "unsafe lifetime @unsafe.cache",
            "@unsafe.cache {",
            "@unsafe.cache reason = \"only owned values escape\" {",
        ),
        (
            "020_unsafe_block_missing_safety_doc_rejected",
            Rejection::UnsafeAudit {
                has_reason: true,
                has_safety_doc: false,
            },
            "unsafe lifetime @unsafe.cache",
            "let summary",
            "/// SAFETY: only owned values escape.\n        let summary",
        ),
        (
            "021_await_question_with_context_rejected",
            Rejection::Parse("syntax.expression.invalid_postfix"),
            "?",
            "(await asset.image(background) with:\n        pending p:\n            log.info(\"loading\", progress = p.ratio)\n    ).context(\"opening background failed\")?",
            "try (await asset.image(background) with:\n        pending p:\n            log.info(\"loading\", progress = p.ratio)\n    ).context(\"opening background failed\")",
        ),
        (
            "022_binary16_overflow",
            Rejection::TypeCheck("sema.float.out_of_range"),
            "65520f16",
            "65520f16",
            "65504f16",
        ),
        (
            "023_bfloat_overflow",
            Rejection::TypeCheck("sema.float.out_of_range"),
            "4.0e38bf16",
            "4.0e38bf16",
            "3.0e38bf16",
        ),
        (
            "024_quad_overflow",
            Rejection::TypeCheck("sema.float.out_of_range"),
            "2.0e4932f128",
            "2.0e4932f128",
            "1.0e4932f128",
        ),
    ];
    let root = fixture_root().join("spec_should_fail");
    let mut inputs = arcw_files(&root)
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    for (name, expected, focus, invalid, valid) in cases {
        let path = root.join(format!("{name}.arcw"));
        assert!(inputs.remove(&path), "missing or repeated fixture {name}");
        let fixture = Fixture::new(&path);
        let source = fs::read_to_string(&fixture.source)
            .unwrap()
            .replace("\r\n", "\n");
        fs::write(&fixture.source, &source).unwrap();
        let rejected = json_output(&mut fixture.command("check"), 1);
        let verification = json_output(&mut fixture.command("verify"), 1);
        expected.check(&rejected, &verification);
        let row = &rejected["diagnostics"][0];
        let diagnostic = &row["diagnostic"];
        let span = &diagnostic["span"];
        let start = usize::try_from(span["start"].as_u64().unwrap()).unwrap();
        let end = usize::try_from(span["end"].as_u64().unwrap()).unwrap();
        assert!(
            source[start..end].contains(focus),
            "{name} {}: {row}",
            &source[start..end]
        );
        assert_eq!(
            source.matches(invalid).count(),
            1,
            "ambiguous repair for {name}"
        );
        fs::write(&fixture.source, source.replacen(invalid, valid, 1)).unwrap();
        let accepted = json_output(&mut fixture.command("check"), 0);
        assert_eq!(accepted["status"], "ok", "{name} repaired: {accepted}");
    }
    assert!(
        inputs.is_empty(),
        "negative fixtures missing a positive control: {inputs:?}"
    );
}

fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

fn check_profiles(project: &Path) {
    use arcweft_launch::accepted::SourceBackedManifest;
    use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};

    let manifest = project.join("arcw.toml");
    let source = SourceDocument::try_new(
        SourceDocumentId::try_new("sample-manifest").unwrap(),
        SourceName::Memory,
        fs::read_to_string(&manifest).unwrap(),
    )
    .unwrap();
    let accepted = SourceBackedManifest::decode_primary(source.into())
        .unwrap_or_else(|error| panic!("{}: {error:?}", manifest.display()));
    assert!(accepted.profile_ids().len() > 0, "{}", manifest.display());
    for profile in accepted.profile_ids() {
        let report = json_output(
            Command::new(env!("CARGO_BIN_EXE_arcw"))
                .args(["check", "--manifest-path"])
                .arg(&manifest)
                .args(["--profile", profile.as_str()]),
            0,
        );
        assert_eq!(
            report["status"],
            "ok",
            "{} ({profile}): {report}",
            manifest.display()
        );
        assert_eq!(report["selected_profile"], profile.as_str());
    }
}

const GENERATED_PROJECT: &str = "zundamon-stand-switch";

#[test]
fn public_sample_profiles_and_single_sources_check() {
    let root = samples();
    let mut projects: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.join("arcw.toml").is_file() && path.file_name().unwrap() != GENERATED_PROJECT
        })
        .collect();
    projects.sort();
    assert!(!projects.is_empty());
    for project in projects {
        check_profiles(&project);
    }
    for path in arcw_files(&root) {
        json_output(
            Command::new(env!("CARGO_BIN_EXE_arcw"))
                .arg("check")
                .arg(&path),
            0,
        );
    }
}

#[test]
fn shipped_web_bundles_admit_their_entry_before_the_first_tick() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web");
    for artifact in [
        "demo.awfb",
        "ime-player-rendered.awfb",
        "modern-feedback-view.awfb",
        "tests/fixtures/style-environment-player.awfb",
    ] {
        let report = json_output(
            Command::new(env!("CARGO_BIN_EXE_arcw"))
                .arg("run-bundle")
                .arg(root.join(artifact))
                .args(["--steps", "0"]),
            0,
        );
        assert_eq!(report["outcome"], "pending", "{artifact}: {report}");
        assert!(report.get("return_value").is_none());
        assert!(report["steps"].as_array().unwrap().is_empty());
        assert!(
            report["bytecode_instructions"]
                .as_u64()
                .is_some_and(|count| count > 0),
            "{artifact}: {report}"
        );
    }
}

#[test]
#[ignore = "requires locally generated PSD assets from tools/prepare-zundamon-sample.rs"]
fn generated_character_sample_checks_and_bundles() {
    let project = samples().join(GENERATED_PROJECT);
    check_profiles(&project);
    let temp = tempfile::tempdir().unwrap();
    run(
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .args(["bundle", "--manifest-path"])
            .arg(project.join("arcw.toml"))
            .args(["--profile", "game.main", "--output"])
            .arg(temp.path().join("character.awfb")),
        0,
    );
}

#[test]
fn starter_separates_directory_from_persistent_identity_and_preserves_existing_work() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("手紙");
    let mut create = Command::new(env!("CARGO_BIN_EXE_arcw"));
    create
        .args(["new", "--package-id", "org.example.letter"])
        .arg(&folder);
    run(&mut create, 0);
    let manifest = folder.join("arcw.toml");
    let report = json_output(
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .args(["check", "--manifest-path"])
            .arg(&manifest),
        0,
    );
    assert_eq!(report["package"], "org.example.letter");
    let edited = folder.join("src/main.arcw");
    fs::write(&edited, "// local changes").unwrap();
    run(&mut create, 1);
    assert_eq!(fs::read_to_string(edited).unwrap(), "// local changes");
    let automatic = temp.path().join("my-game");
    run(
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("new")
            .arg(&automatic),
        0,
    );
    check_profiles(&automatic);
    let invalid = temp.path().join("No Package");
    run(
        Command::new(env!("CARGO_BIN_EXE_arcw"))
            .arg("new")
            .arg(&invalid),
        2,
    );
    assert!(!invalid.exists());
}
