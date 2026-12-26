//! Revisions of resolved source mappings used by the shared text layout.

use super::{ResolvedTextRuby, ResolvedTextRun, ResolvedTextRunSource};
use serde::{Deserialize, Serialize};

/// A source-owner revision, retained when projecting a subrange.
///
/// Static documents and dialogue stages derive one from the resolved text and
/// its source mapping. Shaping styles have a separate place in the layout hash.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct TextDocumentRevision(u64);

impl TextDocumentRevision {
    /// Builds a revision from a source-owner revision value.
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the source-owner revision value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    pub(super) fn for_source(
        text: &str,
        origin: usize,
        runs: &[ResolvedTextRun],
        ruby: &[ResolvedTextRuby],
    ) -> Self {
        let mut hash = blake3::Hasher::new();
        hash.update(b"arcweft.text-document-revision.v1\0");
        hash.update(&(origin as u64).to_le_bytes());
        put_text(&mut hash, text);
        hash.update(&(runs.len() as u64).to_le_bytes());
        for run in runs {
            // Runs cover the text contiguously from the source origin.
            hash.update(&(run.source_range().end as u64).to_le_bytes());
            match run.source() {
                ResolvedTextRunSource::Plain => hash.update(&[0]),
                ResolvedTextRunSource::Localized => hash.update(&[1]),
                ResolvedTextRunSource::Dialogue { node_index } => {
                    hash.update(&[2]).update(&(node_index as u64).to_le_bytes())
                }
                ResolvedTextRunSource::Editable => hash.update(&[3]),
                ResolvedTextRunSource::Generated => hash.update(&[4]),
            };
        }
        hash.update(&(ruby.len() as u64).to_le_bytes());
        for annotation in ruby {
            // The body begins immediately after its owner. The base runs
            // determine the exact source byte range.
            hash.update(&annotation.owner_node().get().to_le_bytes());
            hash.update(&annotation.body_nodes().end.get().to_le_bytes());
            hash.update(&annotation.base_runs().start.to_le_bytes());
            hash.update(&annotation.base_runs().end.to_le_bytes());
            put_text(&mut hash, annotation.text());
        }
        let mut revision = [0; 8];
        hash.finalize_xof().fill(&mut revision);
        Self(u64::from_le_bytes(revision))
    }
}

fn put_text(hash: &mut blake3::Hasher, text: &str) {
    hash.update(&(text.len() as u64).to_le_bytes());
    hash.update(text.as_bytes());
}
