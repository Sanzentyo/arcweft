//! Source edits and export history are checked against the shipping catalog.

use std::{fs, path::Path};

use arcweft_bundle::BundleArtifact;
use arcweft_runtime_driver::session::BundleSessionOptions;
use arcweft_text_model::DialogueLineIdOrigin;
use serde_json::Value;

use super::cli::arcw_command;

fn report(root: &Path, args: &[&str], success: bool) -> Value {
    let output = arcw_command()
        .current_dir(root)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.success(), success, "{args:?}: {output:?}");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{args:?}: {output:?}"))
}

#[test]
fn locale_stabilize_previews_all_lines_avoids_reserved_keys_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("story.arcw");
    let source = r#"pub character alice { display = "アリス" }
entry cli @entry.main { goto @flow.main }
flow main() {
    alice: おはよう。[p]
    alice()[おはよう。[p]]
    alice(id=@.line_001): すでに確定。[p]
    alice(id=@.fixed, text_key=@text.flow.main.line_002): 予約済み。[p]
}
"#;
    fs::write(&path, source).unwrap();
    let rejected = report(
        root,
        &["locale", "export", "story.arcw", "--out", "bad.json"],
        false,
    );
    assert!(!root.join("bad.json").exists());
    let issues = rejected["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 2);
    assert!(
        issues
            .iter()
            .all(|issue| issue["code"] == "locale.provisional_id")
    );
    let preview = report(root, &["locale", "stabilize", "story.arcw"], true);
    assert_eq!(preview["written"], false);
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    let applied = report(
        root,
        &["locale", "stabilize", "story.arcw", "--write"],
        true,
    );
    assert_eq!(preview["changes"], applied["changes"]);
    assert_eq!(applied["changes"][0]["to"], "say.flow.main.line_003");
    assert_eq!(applied["changes"][1]["to"], "say.flow.main.line_004");
    let fixed = fs::read_to_string(&path).unwrap();
    assert!(fixed.contains("alice(id = @say.flow.main.line_003): おはよう。"));
    assert!(fixed.contains("alice(id = @say.flow.main.line_004)[おはよう。"));
    let noop = report(
        root,
        &["locale", "stabilize", "story.arcw", "--write"],
        true,
    );
    assert_eq!(noop["changes"], serde_json::json!([]));
    assert_eq!(noop["written"], false);
    assert_eq!(fs::read_to_string(&path).unwrap(), fixed);

    let export = report(root, &["locale", "export", "story.arcw"], true);
    let lines = export["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["text"], "おはよう。[p]");
    assert_eq!(lines[0]["text_hash"], lines[1]["text_hash"]);
    assert_ne!(lines[0]["text_key"], lines[1]["text_key"]);
    assert_eq!(lines[3]["text_key"], "text.flow.main.line_002");
}

#[test]
fn locale_export_detects_speaker_changes_key_collisions_and_reassignment() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("story.arcw");
    let source = r#"pub character alice { display = "アリス" }
pub character bob { display = "ボブ" }
flow opening() {
    alice(id=@.dawn, text_key=@text.opening): 光、"朝"だよ。[p]
    alice(id=@.next, text_key=@text.next): 行こう。[p]
}
"#;
    fs::write(&path, source).unwrap();
    let original = report(
        root,
        &["locale", "export", "story.arcw", "--out", "before.json"],
        true,
    );
    let first = &original["lines"][0];
    assert_eq!(first["line_id"], "say.flow.opening.dawn");
    assert_eq!(first["text_key"], "text.opening");
    assert_eq!(first["speaker"], "character.alice");
    assert_eq!(first["voice_location"], "opening.dawn");
    assert_eq!(first["automatic_voice"], "voice.alice.opening.dawn");
    let modified = source
        .replacen("alice(id=", "bob(id=", 1)
        .replace("行こう。", "帰ろう。");
    fs::write(&path, modified).unwrap();
    let changed = report(
        root,
        &[
            "locale",
            "export",
            "story.arcw",
            "--baseline",
            "before.json",
            "--format",
            "csv",
            "--out",
            "after.csv",
        ],
        true,
    );
    let current = &changed["lines"][0];
    assert_eq!(current["text_changed"], false);
    assert_eq!(current["voice_review"], true);
    assert_eq!(current["speaker"], "character.bob");
    assert_eq!(current["line_id"], first["line_id"]);
    assert_eq!(current["automatic_voice"], "voice.bob.opening.dawn");
    assert_eq!(changed["lines"][1]["text_changed"], true);
    let mut csv = csv::Reader::from_path(root.join("after.csv")).unwrap();
    let text = csv
        .headers()
        .unwrap()
        .iter()
        .position(|field| field == "text")
        .unwrap();
    assert_eq!(
        &csv.records().next().unwrap().unwrap()[text],
        "光、\"朝\"だよ。[p]"
    );

    fs::write(&path, source.replace("@text.next", "@text.opening")).unwrap();
    let repeat = report(root, &["locale", "export", "story.arcw"], false);
    assert_eq!(repeat["issues"][0]["code"], "locale.duplicate_key");
    fs::write(&path, source.replace("@.dawn", "@.other")).unwrap();
    let reassigned = report(
        root,
        &[
            "locale",
            "export",
            "story.arcw",
            "--baseline",
            "before.json",
        ],
        false,
    );
    assert_eq!(reassigned["issues"][0]["code"], "locale.reassigned_key");
    assert_eq!(reassigned["issues"][0]["related"], first["line_id"]);
}

#[test]
fn locale_baseline_rejects_crossed_id_families_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("story.arcw"),
        r#"pub character alice { display = "Alice" }
flow opening() {
    alice(id=@.dawn, text_key=@text.opening): Good morning.[p]
}
"#,
    )
    .unwrap();
    let original = report(root, &["locale", "export", "story.arcw"], true);
    for (key, other) in [("line_id", "text_key"), ("text_key", "line_id")] {
        let mut baseline = original.clone();
        baseline["lines"][0][key] = original["lines"][0][other].clone();
        fs::write(
            root.join("before.json"),
            serde_json::to_vec(&baseline).unwrap(),
        )
        .unwrap();
        let output = arcw_command()
            .current_dir(root)
            .args([
                "locale",
                "export",
                "story.arcw",
                "--baseline",
                "before.json",
                "--out",
                "after.json",
            ])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{key}: {output:?}");
        assert!(!root.join("after.json").exists());
    }
    fs::write(
        root.join("before.json"),
        serde_json::to_vec(&original).unwrap(),
    )
    .unwrap();
    let valid = arcw_command()
        .current_dir(root)
        .args([
            "locale",
            "export",
            "story.arcw",
            "--baseline",
            "before.json",
            "--out",
            "after.json",
        ])
        .output()
        .unwrap();
    assert!(valid.status.success(), "{valid:?}");
    assert!(root.join("after.json").is_file());
}

#[test]
fn locale_profile_ids_survive_bundle_decode_and_unrelated_insertions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("arcw.toml"),
        include_str!("../../../../samples/first-letter/arcw.toml"),
    )
    .unwrap();
    let path = root.join("src/main.arcw");
    let source = include_str!("../../../../samples/first-letter/src/main.arcw")
        .replace("mio(id=@.letter)", "mio");
    fs::write(&path, &source).unwrap();
    let bundle = |file: &str| {
        let output = arcw_command()
            .current_dir(root)
            .args(["bundle", "--profile", "main", "--output", file])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        BundleArtifact::from_awfb(
            &fs::read(root.join(file)).unwrap(),
            &BundleSessionOptions::for_player().engine_resource_types,
        )
        .unwrap()
    };
    let draft = bundle("draft.awfb");
    let [row] = draft.bundle().dialogue_content.records() else {
        panic!("one line")
    };
    assert_eq!(row.id_origin(), DialogueLineIdOrigin::Generated);
    assert!(row.read_key().is_none());
    let applied = report(
        root,
        &["locale", "stabilize", "--profile", "main", "--write"],
        true,
    );
    assert_eq!(applied["changes"][0]["to"], "say.flow.opening.line_001");
    let published = bundle("stable.awfb");
    let [row] = published.bundle().dialogue_content.records() else {
        panic!("one stable line")
    };
    assert_eq!(row.id_origin(), DialogueLineIdOrigin::ExplicitAbsolute);
    let key = row.read_key().unwrap();
    let fixed = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        fixed.replace("    mio(id", "    mio: 先頭です。[p]\n    mio(id"),
    )
    .unwrap();
    let inserted = bundle("inserted.awfb");
    let rows = inserted.bundle().dialogue_content.records();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.iter()
            .filter_map(|line| line.read_key())
            .collect::<Vec<_>>(),
        [key]
    );
}

#[test]
fn locale_only_an_accepted_final_advance_survives_save_as_read() {
    use arcweft_runtime_driver::{
        clock::RuntimeClockStep,
        session::{BundleSession, BundleStepInput},
    };

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("arcw.toml"),
        include_str!("../../../../samples/first-letter/arcw.toml"),
    )
    .unwrap();
    let source = include_str!("../../../../samples/first-letter/src/main.arcw").replace(
        "mio(id=@.letter): #[名前]さん、｜手紙《てがみ》が届いたよ。[p]",
        "mio(id=@.letter): #[名前]さん。[p]届いたよ。[p]\n    mio: 下書き。[p]",
    );
    fs::write(root.join("src/main.arcw"), source).unwrap();
    let output = arcw_command()
        .current_dir(root)
        .args(["bundle", "--profile", "main", "--output", "story.awfb"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let bytes = fs::read(root.join("story.awfb")).unwrap();
    let fresh =
        || BundleSession::from_awfb_bytes(&bytes, BundleSessionOptions::for_player()).unwrap();
    let mut session = fresh();
    let mut tick = 1;
    let mut step = |session: &mut BundleSession| {
        let result = session.step_with_clock(
            RuntimeClockStep::from_millis(tick, 16).unwrap(),
            BundleStepInput::default(),
        );
        tick += 1;
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    };
    for _ in 0..128 {
        step(&mut session);
        if session
            .presentation()
            .dialogue
            .waiting_entries()
            .next()
            .is_some()
        {
            break;
        }
    }
    let target = |session: &BundleSession| {
        session
            .presentation()
            .dialogue
            .waiting_entries()
            .next()
            .and_then(|(view, _)| view.advance_target())
            .expect("a visible page")
    };
    let line = session
        .presentation()
        .dialogue
        .latest_active()
        .unwrap()
        .1
        .frame()
        .line
        .clone();
    assert!(!session.presentation().dialogue.has_read(&line));
    session.queue_dialogue_reveal_completion(target(&session));
    step(&mut session);
    assert!(!session.presentation().dialogue.has_read(&line));
    session.queue_dialogue_advance(target(&session));
    step(&mut session);
    assert!(
        !session.presentation().dialogue.has_read(&line),
        "intermediate page"
    );
    session.queue_dialogue_advance(target(&session));
    step(&mut session);
    assert!(session.presentation().dialogue.has_read(&line));
    let saved = session.export_session_save_bytes().unwrap();
    let mut restored = fresh();
    restored
        .import_session_save_bytes(&saved, &arcweft_save::SaveDecodeOptions::default())
        .unwrap();
    assert!(restored.presentation().dialogue.has_read(&line));
    for _ in 0..128 {
        if restored
            .presentation()
            .dialogue
            .waiting_entries()
            .next()
            .is_some()
        {
            break;
        }
        step(&mut restored);
    }
    let draft = restored
        .presentation()
        .dialogue
        .latest_active()
        .unwrap()
        .1
        .frame()
        .line
        .clone();
    assert_ne!(line, draft);
    restored.queue_dialogue_advance(target(&restored));
    step(&mut restored);
    assert!(!restored.presentation().dialogue.has_read(&draft));
    assert_eq!(restored.presentation().dialogue.read_lines().len(), 1);
}
