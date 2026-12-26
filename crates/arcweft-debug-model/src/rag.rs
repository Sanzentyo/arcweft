use crate::chunk::{ChunkId, ChunkSourceKind, PrivacyClass, SourceAnchor};
use arcweft_agent_protocol::ids::{PublicId, StableHash};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Retrieval channel contributing a ranked candidate list.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchChannel {
    ExactEntity,
    Lexical,
    Vector,
    Graph,
    History,
    Diagnostics,
    Trace,
    Summary,
}

impl SearchChannel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExactEntity => "exact_entity",
            Self::Lexical => "lexical",
            Self::Vector => "vector",
            Self::Graph => "graph",
            Self::History => "history",
            Self::Diagnostics => "diagnostics",
            Self::Trace => "trace",
            Self::Summary => "summary",
        }
    }
}

/// One channel-local search hit.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SearchHit {
    pub chunk_id: ChunkId,
    pub channel: SearchChannel,
    pub rank: usize,
    pub score: Option<f64>,
}

/// Query supplied by Agent Script, REPL, CLI, or MCP.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RagQuery {
    pub query_id: String,
    pub text: String,
    pub program_hash: StableHash,
    pub roots: Vec<PublicId>,
    pub graph_depth: u32,
    pub limit: usize,
    pub max_context_bytes: usize,
}

/// Result after deterministic multi-channel fusion.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FusedSearchHit {
    pub chunk_id: ChunkId,
    pub fused_score: f64,
    pub channels: BTreeSet<SearchChannel>,
}

/// Context item selected for an LLM/debugger request.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RagContextItem {
    pub chunk_id: ChunkId,
    pub kind: ChunkSourceKind,
    pub privacy: PrivacyClass,
    pub title: String,
    pub body: String,
    pub fused_score: f64,
    pub channels: BTreeSet<SearchChannel>,
    pub entity_ids: Vec<PublicId>,
    pub source_anchor: Option<SourceAnchor>,
}

/// Metadata that may be returned for an admitted item without disclosing its body.
#[derive(Debug, Serialize)]
pub struct RagItemSummary<'a> {
    pub chunk_id: &'a ChunkId,
    pub kind: ChunkSourceKind,
    pub privacy: PrivacyClass,
    pub title: &'a str,
    pub body_bytes: usize,
    pub fused_score: f64,
    pub channels: &'a BTreeSet<SearchChannel>,
    pub entity_ids: &'a [PublicId],
    pub source_anchor: Option<&'a SourceAnchor>,
}

impl RagContextItem {
    /// Describe the selected UTF-8 prefix, including its original access classification.
    #[must_use]
    pub fn summary(&self) -> RagItemSummary<'_> {
        RagItemSummary {
            chunk_id: &self.chunk_id,
            kind: self.kind,
            privacy: self.privacy,
            title: &self.title,
            body_bytes: self.body.len(),
            fused_score: self.fused_score,
            channels: &self.channels,
            entity_ids: &self.entity_ids,
            source_anchor: self.source_anchor.as_ref(),
        }
    }

    /// Returns at most the given number of bytes without splitting UTF-8.
    pub fn body_prefix(&self, max_bytes: usize) -> &str {
        &self.body[..self.body.floor_char_boundary(max_bytes)]
    }

    /// Returns whether this read limited the body.
    pub fn truncate_body(&mut self, max_bytes: usize) -> bool {
        let was_truncated = self.body.len() > max_bytes;
        self.body.truncate(self.body.floor_char_boundary(max_bytes));
        was_truncated
    }
}

/// Explainable context package; never a raw untracked text concatenation.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RagContextPack {
    pub schema_version: u32,
    pub query: RagQuery,
    pub items: Vec<RagContextItem>,
    pub truncated: bool,
}

impl RagContextPack {
    /// A read can request a lower clearance than the query that populated the cache.
    pub fn visible_items(
        &self,
        max_privacy: PrivacyClass,
    ) -> impl Iterator<Item = &RagContextItem> {
        self.items
            .iter()
            .filter(move |item| item.privacy.is_allowed_by(max_privacy))
    }
}
