//! Stage a complete source edit and validate it before touching disk.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use arcweft_compiler::project::ProjectAnalysisLease;
use arcweft_source::SourceName;
use arcweft_tooling::{dialogue::DialogueEdits, edit::apply_text_edits};
use tempfile::NamedTempFile;

use super::failure;
use crate::app::{
    project::{ProjectDiagnosticOutput, SourceSelection, analyze_overlays},
    shared::print_json,
};

pub(super) fn run(
    selection: &SourceSelection,
    analysis: &ProjectAnalysisLease,
    write: bool,
    json: bool,
) -> Result<(), ExitCode> {
    let lines = analysis.final_analysis().dialogue_lines();
    let edits = DialogueEdits::stabilize(analysis.hir_project(), lines, analysis.semantic_index())
        .map_err(failure)?;
    let mut replacements = BTreeMap::new();
    let mut originals = BTreeMap::new();
    for module in analysis.modules() {
        let source = module.parsed().document();
        let Some(changes) = edits.documents().get(source.identity()) else {
            continue;
        };
        let SourceName::Path(name) = source.display_name() else {
            return Err(failure("cannot update a generated dialogue source"));
        };
        let path = PathBuf::from(name);
        let revised = apply_text_edits(source.text(), changes).map_err(failure)?;
        originals.insert(path.clone(), source.text());
        replacements.insert(path, revised);
    }
    if replacements.len() != edits.documents().len() {
        return Err(failure(
            "dialogue edits refer to a different project revision",
        ));
    }
    if !replacements.is_empty() {
        let updated = analyze_overlays(
            selection,
            &replacements,
            ProjectDiagnosticOutput::for_json(json),
        )?;
        let revised = updated.final_analysis().dialogue_lines();
        if lines.records().len() != revised.records().len()
            || lines
                .source_ordered()
                .zip(revised.source_ordered())
                .any(|(before, after)| {
                    let expected = edits
                        .replacements()
                        .get(before.id())
                        .unwrap_or_else(|| before.id());
                    after.id() != expected || after.source().id_coordinate_span().is_none()
                })
        {
            return Err(failure(
                "the proposed IDs do not match the rechecked dialogue inventory",
            ));
        }
        if write {
            apply(&originals, &replacements).map_err(failure)?;
        }
    }
    if json {
        let changes = edits
            .replacements()
            .iter()
            .map(|(from, to)| serde_json::json!({"from": from.as_str(), "to": to.as_str()}))
            .collect::<Vec<_>>();
        let documents = edits.documents().iter().map(|(source, changes)| {
            serde_json::json!({"source":source.id().as_str(), "edits":changes})
        }).collect::<Vec<_>>();
        return print_json(&serde_json::json!({
            "schema": 1, "status":"ok", "written": write && !replacements.is_empty(),
            "changes": changes, "documents": documents
        }));
    }
    for (from, to) in edits.replacements() {
        println!("@{from} -> @{to}");
    }
    let action = if write { "updated" } else { "proposed" };
    println!(
        "{action} {} IDs across {} files",
        edits.replacements().len(),
        replacements.len()
    );
    Ok(())
}

fn unchanged(path: &Path, expected: &str) -> io::Result<()> {
    if fs::read_to_string(path)? != expected {
        return Err(io::Error::other(format!(
            "source changed during editing: {}",
            path.display()
        )));
    }
    Ok(())
}

fn stage(path: &Path, contents: &str) -> io::Result<NamedTempFile> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.permissions().readonly() {
        return Err(io::Error::other(format!(
            "expected a writable regular file: {}",
            path.display()
        )));
    }
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = NamedTempFile::new_in(dir)?;
    file.write_all(contents.as_bytes())?;
    file.as_file().set_permissions(metadata.permissions())?;
    file.as_file().sync_all()?;
    Ok(file)
}

/// Prepare every file first. On a later I/O failure, roll back only our own
/// revisions and report conflicts instead of overwriting concurrent edits.
fn apply(
    originals: &BTreeMap<PathBuf, &str>,
    replacements: &BTreeMap<PathBuf, String>,
) -> io::Result<()> {
    let staged = replacements
        .iter()
        .map(|(path, updated)| {
            unchanged(path, originals[path])?;
            Ok((path, stage(path, updated)?))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let mut published: Vec<&PathBuf> = Vec::new();
    for (path, file) in staged {
        let result = unchanged(path, originals[path])
            .and_then(|()| file.persist(path).map(|_| ()).map_err(|e| e.error));
        if let Err(error) = result {
            let mut problems = vec![format!("could not replace {}: {error}", path.display())];
            for previous in published.into_iter().rev() {
                let rollback = unchanged(previous, &replacements[previous])
                    .and_then(|()| stage(previous, originals[previous]))
                    .and_then(|original| original.persist(previous).map_err(|e| e.error));
                if let Err(error) = rollback {
                    problems.push(format!("could not restore {}: {error}", previous.display()));
                }
            }
            return Err(io::Error::other(problems.join("\n")));
        }
        published.push(path);
    }
    Ok(())
}
