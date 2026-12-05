//! Read-only pages of dialogue already exposed by the reveal lifecycle.

use super::{DialogueEntryState, DialogueInstanceId, DialoguePresentationStore};
use arcweft_text_model::{
    RichTextNodeIndex, RichTextNodeRange, RichTextRange, RichTextRubyAnnotation, RichTextTextRun,
    RichTextTextRunRange,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::sync::Arc;

const RETIRED_OCCURRENCES: usize = 256;
const RETIRED_BYTES: usize = 4 * 1024 * 1024;
// Account for the same metadata on 32-bit Web and 64-bit Native.
const RANGE_BYTES: usize = 16;
const RUBY_METADATA_BYTES: usize = 64;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueBacklogRuby<T> {
    pub owner_node: RichTextNodeIndex,
    pub body_nodes: RichTextNodeRange,
    pub base_runs: RichTextTextRunRange,
    pub base_range: RichTextRange,
    pub text: T,
}

impl<'a> From<&'a RichTextRubyAnnotation> for DialogueBacklogRuby<&'a str> {
    fn from(annotation: &'a RichTextRubyAnnotation) -> Self {
        Self {
            owner_node: annotation.owner_node,
            body_nodes: annotation.body_nodes,
            base_runs: annotation.base_runs,
            base_range: annotation.base_range,
            text: &annotation.ruby,
        }
    }
}

impl<T> DialogueBacklogRuby<T> {
    fn map_text<'a, U>(&'a self, map: impl FnOnce(&'a T) -> U) -> DialogueBacklogRuby<U> {
        DialogueBacklogRuby {
            owner_node: self.owner_node,
            body_nodes: self.body_nodes,
            base_runs: self.base_runs,
            base_range: self.base_range,
            text: map(&self.text),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetiredOccurrence {
    speaker: String,
    text: String,
    runs: Vec<RichTextRange>,
    ruby: Vec<DialogueBacklogRuby<String>>,
}

impl RetiredOccurrence {
    fn retained_bytes(&self) -> usize {
        self.speaker.len()
            + self.text.len()
            + self.runs.len() * RANGE_BYTES
            + self
                .ruby
                .iter()
                .map(|ruby| RUBY_METADATA_BYTES + ruby.text.len())
                .sum::<usize>()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct DialogueBacklogArchive(Arc<BTreeMap<DialogueInstanceId, RetiredOccurrence>>);

impl Serialize for DialogueBacklogArchive {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for DialogueBacklogArchive {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        BTreeMap::deserialize(deserializer).map(|rows| Self(Arc::new(rows)))
    }
}

impl DialogueBacklogArchive {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn retire(&mut self, entries: impl IntoIterator<Item = DialogueEntryState>) {
        for entry in entries {
            let Some(row) = entry.backlog_row() else {
                continue;
            };
            let bytes = row.speaker.len()
                + row.text().len()
                + row.runs().count() * RANGE_BYTES
                + row
                    .ruby()
                    .map(|ruby| RUBY_METADATA_BYTES + ruby.text.len())
                    .sum::<usize>();
            if bytes > RETIRED_BYTES {
                continue;
            }
            let retained = RetiredOccurrence {
                speaker: row.speaker.to_owned(),
                text: row.text().to_owned(),
                runs: row.runs().collect(),
                ruby: row
                    .ruby()
                    .map(|ruby| ruby.map_text(|text| (*text).to_owned()))
                    .collect(),
            };
            let rows = Arc::make_mut(&mut self.0);
            rows.insert(row.occurrence, retained);
            let mut bytes = 0;
            let retained_count = rows
                .iter()
                .rev()
                .take(RETIRED_OCCURRENCES)
                .take_while(|(_, row)| {
                    bytes += row.retained_bytes();
                    bytes <= RETIRED_BYTES
                })
                .count();
            while rows.len() > retained_count {
                rows.pop_first();
            }
        }
    }

    pub(super) fn validate(
        &self,
        live: &std::collections::BTreeSet<DialogueInstanceId>,
        next: u64,
    ) -> bool {
        self.0.len() <= RETIRED_OCCURRENCES
            && self
                .0
                .values()
                .map(RetiredOccurrence::retained_bytes)
                .sum::<usize>()
                <= RETIRED_BYTES
            && self.0.iter().all(|(id, row)| {
                let mut end = 0;
                id.get() < next
                    && !live.contains(id)
                    && !row.text.trim().is_empty()
                    && row.runs.iter().all(|range| {
                        let valid = range.start == end
                            && range.start < range.end
                            && row.text.get(range.start..range.end).is_some();
                        end = range.end;
                        valid
                    })
                    && end == row.text.len()
                    && row.ruby.iter().all(|ruby| {
                        let Some(runs) = row.runs.get(ruby.base_runs.as_usize_range()) else {
                            return false;
                        };
                        !ruby.text.is_empty()
                            && ruby.owner_node.get().checked_add(1)
                                == Some(ruby.body_nodes.start.get())
                            && ruby.body_nodes.start < ruby.body_nodes.end
                            && runs
                                .first()
                                .is_some_and(|run| run.start == ruby.base_range.start)
                            && runs
                                .last()
                                .is_some_and(|run| run.end == ruby.base_range.end)
                    })
                    && row
                        .ruby
                        .windows(2)
                        .all(|pair| pair[0].owner_node < pair[1].owner_node)
            })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum RowSource<'a> {
    Live(&'a str, &'a [RichTextTextRun], &'a [RichTextRubyAnnotation]),
    Retired(&'a RetiredOccurrence),
    Projected(RetiredOccurrence),
}

/// One visible occurrence, including any exposed text cleared from the live page.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DialogueBacklogRow<'a> {
    pub occurrence: DialogueInstanceId,
    pub speaker: &'a str,
    source: RowSource<'a>,
}

impl DialogueBacklogRow<'_> {
    pub fn text(&self) -> &str {
        match &self.source {
            RowSource::Live(text, ..) => text,
            RowSource::Retired(row) => &row.text,
            RowSource::Projected(row) => &row.text,
        }
    }

    pub fn runs(&self) -> impl Iterator<Item = RichTextRange> + '_ {
        let (live, retired) = match &self.source {
            RowSource::Live(_, runs, _) => (*runs, &[][..]),
            RowSource::Retired(row) => (&[][..], row.runs.as_slice()),
            RowSource::Projected(row) => (&[][..], row.runs.as_slice()),
        };
        let end = self.text().len();
        live.iter()
            .take_while(move |run| run.range.start < end)
            .map(move |run| RichTextRange::new(run.range.start, run.range.end.min(end)))
            .chain(retired.iter().copied())
    }

    pub fn ruby(&self) -> impl Iterator<Item = DialogueBacklogRuby<&str>> + '_ {
        let (live, retired) = match &self.source {
            RowSource::Live(_, _, annotations) => (*annotations, &[][..]),
            RowSource::Retired(row) => (&[][..], row.ruby.as_slice()),
            RowSource::Projected(row) => (&[][..], row.ruby.as_slice()),
        };
        let end = self.text().len();
        live.iter()
            .filter(move |ruby| ruby.base_range.end <= end)
            .map(DialogueBacklogRuby::from)
            .chain(retired.iter().map(|ruby| ruby.map_text(String::as_str)))
    }
}

/// The newest matching rows in chronological occurrence order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DialogueBacklogPage<'a> {
    pub rows: Vec<DialogueBacklogRow<'a>>,
    pub has_older: bool,
}

impl DialoguePresentationStore {
    /// Returns up to `limit` exposed occurrences strictly before the given occurrence.
    /// The page borrows retained text and never issues an advance or playback route.
    pub fn backlog_page(
        &self,
        before: Option<DialogueInstanceId>,
        limit: std::num::NonZeroUsize,
    ) -> DialogueBacklogPage<'_> {
        let mut candidates = BTreeMap::new();
        let mut has_older = false;
        let archive = self
            .backlog
            .0
            .range(..before.unwrap_or(DialogueInstanceId::new(u64::MAX)));
        for (&id, row) in archive.rev().take(limit.get().saturating_add(1)) {
            candidates.insert(
                id,
                DialogueBacklogRow {
                    occurrence: id,
                    speaker: &row.speaker,
                    source: RowSource::Retired(row),
                },
            );
        }
        if candidates.len() > limit.get() {
            candidates.pop_first();
            has_older = true;
        }
        for entry in self
            .iter()
            .flat_map(|dialogue| dialogue.entries().iter().rev())
        {
            let occurrence = entry.instance();
            if before.is_some_and(|before| occurrence >= before) {
                continue;
            }
            if has_older
                && candidates
                    .first_key_value()
                    .is_some_and(|(&id, _)| occurrence < id)
            {
                continue;
            }
            let Some(row) = entry.backlog_row() else {
                continue;
            };
            candidates.insert(occurrence, row);
            if candidates.len() > limit.get() {
                candidates.pop_first();
                has_older = true;
            }
        }
        DialogueBacklogPage {
            rows: candidates.into_values().collect(),
            has_older,
        }
    }
}

impl DialogueEntryState {
    fn backlog_row(&self) -> Option<DialogueBacklogRow<'_>> {
        let stage = self.current_stage()?;
        let end = stage
            .text_range()
            .start
            .checked_add(self.reveal_evaluation()?.visible_end())?;
        let frame = self.frame();
        let speaker = &frame.character.display_name;
        let runs = &frame.display_map.text_runs;
        let annotations = &frame.display_map.ruby_annotations;
        let text = frame.text.get(..end)?;
        let source = if self.skipped_backlog_text.is_empty() {
            RowSource::Live(text, runs, annotations)
        } else {
            RowSource::Projected(project_unskipped_text(
                text,
                runs,
                annotations,
                &self.skipped_backlog_text,
            )?)
        };
        let row = DialogueBacklogRow {
            occurrence: self.instance(),
            speaker,
            source,
        };
        (!row.text().trim().is_empty()).then_some(row)
    }
}

fn project_unskipped_text(
    text: &str,
    runs: &[RichTextTextRun],
    annotations: &[RichTextRubyAnnotation],
    skipped: &[RichTextRange],
) -> Option<RetiredOccurrence> {
    let mut projected = RetiredOccurrence {
        speaker: String::new(),
        text: String::new(),
        runs: Vec::new(),
        ruby: Vec::new(),
    };
    let mut source_start = 0;
    for gap in skipped
        .iter()
        .copied()
        .chain([RichTextRange::new(text.len(), text.len())])
    {
        let start = source_start;
        source_start = gap.end;
        if start == gap.start {
            continue;
        }
        let destination = projected.text.len();
        let rebase = |offset| destination + (offset - start);
        projected.text.push_str(text.get(start..gap.start)?);
        let first_run = runs.partition_point(|run| run.range.end <= start);
        let last_run = runs.partition_point(|run| run.range.start < gap.start);
        let new_first = projected.runs.len();
        projected
            .runs
            .extend(runs.get(first_run..last_run)?.iter().map(|run| {
                RichTextRange::new(
                    rebase(run.range.start.max(start)),
                    rebase(run.range.end.min(gap.start)),
                )
            }));
        for annotation in annotations
            .iter()
            .filter(|ruby| start <= ruby.base_range.start && ruby.base_range.end <= gap.start)
        {
            let mut ruby =
                DialogueBacklogRuby::from(annotation).map_text(|text| (*text).to_owned());
            let new_run_index = |index: u32| {
                u32::try_from(new_first + (index as usize).checked_sub(first_run)?).ok()
            };
            ruby.base_runs = RichTextTextRunRange::new(
                new_run_index(ruby.base_runs.start)?,
                new_run_index(ruby.base_runs.end)?,
            );
            ruby.base_range =
                RichTextRange::new(rebase(ruby.base_range.start), rebase(ruby.base_range.end));
            projected.ruby.push(ruby);
        }
    }
    Some(projected)
}
