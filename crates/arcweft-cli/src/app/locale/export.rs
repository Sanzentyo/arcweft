//! Extract translation inputs from every accepted line, including unused flows.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

use arcweft_compiler::project::ProjectAnalysisLease;
use arcweft_id::dialogue::{
    DialogueLineId, DialogueLineIdOrigin, DialogueTextKey, DialogueTextKeyOrigin,
};
use arcweft_lang_sema::final_analysis::{CheckedExpression, CheckedExpressionResolution};
use arcweft_tooling::dialogue::content_text;
use serde::{Deserialize, Serialize};

use super::{Format, failure};
use crate::app::shared::print_json;

// The export owns its text encoding. Domain identities themselves deliberately
// have no blanket Serde representation.
mod identity {
    use std::{fmt::Display, str::FromStr};

    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer, T: Display>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>, T: FromStr>(
        deserializer: D,
    ) -> Result<T, D::Error>
    where
        T::Err: Display,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    #[serde(with = "identity")]
    line_id: DialogueLineId,
    id_origin: DialogueLineIdOrigin,
    #[serde(with = "identity")]
    text_key: DialogueTextKey,
    text_key_origin: DialogueTextKeyOrigin,
    speaker: Option<String>,
    voice_location: Option<String>,
    automatic_voice: Option<String>,
    source: String,
    start: usize,
    end: usize,
    text: String,
    text_hash: String,
    text_changed: bool,
    voice_review: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Issue {
    code: String,
    line_id: String,
    related: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    schema: u32,
    status: String,
    lines: Vec<Line>,
    issues: Vec<Issue>,
}

impl Export {
    fn load(path: &Path) -> Result<Self, ExitCode> {
        let input = fs::File::open(path).map_err(failure)?;
        let previous: Self = serde_json::from_reader(io::BufReader::new(input)).map_err(failure)?;
        let mut ids = BTreeSet::new();
        let mut keys = BTreeSet::new();
        if previous.schema != 1
            || previous.status != "ok"
            || !previous.issues.is_empty()
            || previous.lines.iter().any(|row| {
                !row.id_origin.is_stable()
                    || !ids.insert(&row.line_id)
                    || !keys.insert(&row.text_key)
                    || row.text_hash != text_hash(&row.text)
                    || (row.text_key_origin == DialogueTextKeyOrigin::Derived
                        && row.line_id.generated_text_key().as_ref() != Ok(&row.text_key))
            })
        {
            return Err(failure(
                "expected a successful, unmodified schema 1 dialogue export",
            ));
        }
        Ok(previous)
    }

    fn compare(mut lines: Vec<Line>, previous: Option<&Self>) -> Self {
        let mut issues = Vec::new();
        let mut seen = BTreeMap::new();
        let mut owners = BTreeMap::new();
        let mut prior = BTreeMap::new();
        if let Some(previous) = previous {
            for line in &previous.lines {
                owners.insert(&line.text_key, &line.line_id);
                prior.insert(&line.line_id, line);
            }
        }
        for line in &mut lines {
            let mut report = |code: &str, related: Option<&DialogueLineId>| {
                issues.push(Issue {
                    code: code.to_owned(),
                    line_id: line.line_id.to_string(),
                    related: related.map(ToString::to_string),
                });
            };
            if !line.id_origin.is_stable() {
                report("locale.provisional_id", None);
            }
            if let Some(first) = seen.get(&line.text_key) {
                report("locale.duplicate_key", Some(first));
            } else {
                seen.insert(line.text_key.clone(), line.line_id.clone());
            }
            if let Some(owner) = owners.get(&line.text_key)
                && **owner != line.line_id
            {
                report("locale.reassigned_key", Some(owner));
            }
            if let Some(before) = prior.get(&line.line_id) {
                line.text_changed = before.text_hash != line.text_hash;
                line.voice_review = line.text_changed
                    || before.speaker != line.speaker
                    || before.voice_location != line.voice_location;
            }
        }
        Self {
            schema: 1,
            status: if issues.is_empty() { "ok" } else { "rejected" }.to_owned(),
            lines,
            issues,
        }
    }

    fn write(&self, writer: impl Write, format: Format) -> Result<(), ExitCode> {
        match format {
            Format::Json => serde_json::to_writer_pretty(writer, self).map_err(failure),
            Format::Csv => {
                let mut csv = csv::Writer::from_writer(writer);
                for line in &self.lines {
                    csv.serialize(line).map_err(failure)?;
                }
                csv.flush().map_err(failure)
            }
        }
    }
}

fn text_hash(body: &str) -> String {
    blake3::hash(body.as_bytes()).to_hex().to_string()
}

fn extract(analysis: &ProjectAnalysisLease) -> Result<Vec<Line>, ExitCode> {
    let facts = analysis.final_analysis();
    let sources = analysis
        .modules()
        .iter()
        .map(|module| (module.source(), module.parsed().document()))
        .collect::<BTreeMap<_, _>>();
    facts
        .dialogue_lines()
        .source_ordered()
        .map(|line| {
            let application = line.source().semantic_application();
            let Some(CheckedExpressionResolution::DialogueApplication { target, .. }) = facts
                .expression(application)
                .map(CheckedExpression::resolution)
            else {
                return Err(failure(format!(
                    "no checked dialogue target for {}",
                    line.id()
                )));
            };
            let identity = line.source().application_span().source();
            let (range, text) = sources
                .get(identity)
                .and_then(|source| content_text(analysis.hir_project(), line, source))
                .ok_or_else(|| failure(format!("no matching content source for {}", line.id())))?;
            let speaker = target.character().exact().map(ToString::to_string);
            let location = line.voice_location().map_err(failure)?;
            let automatic_voice = location
                .as_ref()
                .zip(speaker.as_deref())
                .and_then(|(location, speaker)| location.recording_for_character(speaker))
                .map(|recording| recording.as_str().to_owned());
            Ok(Line {
                line_id: line.id().clone(),
                id_origin: line.id_origin(),
                text_key: line.text_key().clone(),
                text_key_origin: line.text_key_origin(),
                speaker,
                voice_location: location.map(|location| location.as_str().to_owned()),
                automatic_voice,
                source: identity.id().as_str().to_owned(),
                start: range.start(),
                end: range.end(),
                text_hash: text_hash(&text),
                text,
                text_changed: false,
                voice_review: false,
            })
        })
        .collect()
}

pub(super) fn run(
    analysis: &ProjectAnalysisLease,
    baseline: Option<&Path>,
    out: Option<&Path>,
    format: Format,
    json: bool,
) -> Result<(), ExitCode> {
    let previous = baseline.map(Export::load).transpose()?;
    let export = Export::compare(extract(analysis)?, previous.as_ref());
    if !export.issues.is_empty() {
        if json {
            print_json(&export)?;
        } else {
            for issue in &export.issues {
                eprintln!(
                    "{}: {}{}",
                    issue.code,
                    issue.line_id,
                    issue
                        .related
                        .as_ref()
                        .map(|id| format!(" (previous owner {id})"))
                        .unwrap_or_default()
                );
            }
        }
        return Err(ExitCode::FAILURE);
    }
    if let Some(path) = out {
        let dir = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(failure)?;
        export.write(&mut staged, format)?;
        staged.as_file().sync_all().map_err(failure)?;
        staged.persist_noclobber(path).map_err(failure)?;
        if json {
            print_json(&export)?;
        } else {
            println!(
                "wrote {} dialogue lines to {}",
                export.lines.len(),
                path.display()
            );
        }
    } else {
        export.write(io::stdout().lock(), format)?;
    }
    Ok(())
}
