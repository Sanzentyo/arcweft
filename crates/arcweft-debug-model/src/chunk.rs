use arcweft_agent_protocol::ids::{PublicId, StableHash};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Stable debug chunk identifier.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ChunkId(String);

/// Privacy policy applied before persistence and embedding.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyClass {
    Public,
    Project,
    Sensitive,
    Secret,
}

/// Semantic source of one retrieval chunk.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChunkSourceKind {
    Source,
    Symbol,
    GraphSummary,
    Diagnostic,
    TestResult,
    AgentTrace,
    History,
    Documentation,
}

/// Optional source range retained for explainable retrieval.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SourceAnchor {
    pub path: String,
    pub start_byte: u64,
    pub end_byte: u64,
}

impl SourceAnchor {
    /// Adjacent byte intervals do not overlap. Identical empty anchors at the
    /// same position still describe the same retrieval site.
    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        self == other
            || (self.path == other.path
                && self.start_byte < other.end_byte
                && other.start_byte < self.end_byte)
    }
}

/// Rebuildable semantic retrieval unit.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DebugChunk {
    pub id: ChunkId,
    pub program_hash: Option<StableHash>,
    pub source_kind: ChunkSourceKind,
    pub source_key: String,
    pub title: String,
    pub body: String,
    pub content_hash: StableHash,
    pub semantic_hash: Option<StableHash>,
    pub source_anchor: Option<SourceAnchor>,
    pub entity_ids: Vec<PublicId>,
    pub privacy: PrivacyClass,
    pub metadata: BTreeMap<String, serde_json::Value>,
    pub created_unix_ms: i64,
}

impl DebugChunk {
    /// Match an identity without interpreting display text as a declaration.
    #[must_use]
    pub fn matches_entity(&self, identifier: &str) -> bool {
        self.source_key == identifier || self.entity_ids.iter().any(|id| id.as_str() == identifier)
    }
}

impl ChunkId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl PrivacyClass {
    /// Resolve event, trace and resource envelopes with the same access rule.
    /// Unclassified records are project-local. Malformed labels cannot grant access.
    #[must_use]
    pub fn for_payload(payload: &serde_json::Value) -> Self {
        Self::declared_privacy(payload).unwrap_or(Self::Project)
    }

    fn declared_privacy(value: &serde_json::Value) -> Option<Self> {
        if let Some(records) = value.as_array() {
            return records.iter().map(Self::for_payload).reduce(Self::join);
        }
        ["privacy_class", "privacy"]
            .into_iter()
            .filter_map(|key| value.get(key))
            .map(|label| label.as_str().and_then(Self::parse).unwrap_or(Self::Secret))
            .chain(value.get("payload").and_then(Self::declared_privacy))
            .reduce(Self::join)
    }

    pub const fn rank(self) -> u8 {
        match self {
            Self::Public => 0,
            Self::Project => 1,
            Self::Sensitive => 2,
            Self::Secret => 3,
        }
    }

    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        if self.rank() >= other.rank() {
            self
        } else {
            other
        }
    }

    /// Returns true when an explicit, audited declassification may lower
    /// `self` to `target`. This method expresses direction, not authorization.
    pub const fn can_declassify_to(self, target: Self) -> bool {
        target.rank() <= self.rank()
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Project => "project",
            Self::Sensitive => "sensitive",
            Self::Secret => "secret",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "public" => Some(Self::Public),
            "project" => Some(Self::Project),
            "sensitive" => Some(Self::Sensitive),
            "secret" => Some(Self::Secret),
            _ => None,
        }
    }

    pub const fn is_allowed_by(self, max: Self) -> bool {
        self.rank() <= max.rank()
    }
}

impl ChunkSourceKind {
    pub fn parse(value: &str) -> Option<Self> {
        Self::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(value))
            .ok()
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Symbol => "symbol",
            Self::GraphSummary => "graph_summary",
            Self::Diagnostic => "diagnostic",
            Self::TestResult => "test_result",
            Self::AgentTrace => "agent_trace",
            Self::History => "history",
            Self::Documentation => "documentation",
        }
    }
}
