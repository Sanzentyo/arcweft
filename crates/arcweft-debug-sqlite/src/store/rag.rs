use arcweft_agent_protocol::ids::{PublicId, StableHash};
use arcweft_debug_model::{
    chunk::{ChunkId, ChunkSourceKind, PrivacyClass},
    rag::{RagContextItem, RagContextPack, RagQuery},
};
use serde::{Deserialize, Serialize};

use super::{DebugStoreError, convert::source_anchor_from_row};

#[derive(Debug)]
pub(crate) struct RagQueryRow {
    pub(crate) query_text: String,
    pub(crate) program_hash: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) run_id: Option<String>,
    pub(crate) policy_json: String,
    pub(crate) status: String,
    pub(crate) created_unix_ms: i64,
}

// Program and query identities are foreign keys in the audit. Only retrieval
// settings and selection state belong to the policy column.
#[derive(Deserialize, Serialize)]
pub(crate) struct RagPolicy {
    schema_version: u32,
    roots: Vec<PublicId>,
    graph_depth: u32,
    limit: usize,
    max_context_bytes: usize,
    truncated: bool,
}

impl TryFrom<&RagContextPack> for RagPolicy {
    type Error = DebugStoreError;

    fn try_from(pack: &RagContextPack) -> Result<Self, Self::Error> {
        if pack.schema_version != 1 {
            return Err(DebugStoreError::InvalidRagSchemaVersion(
                pack.schema_version,
            ));
        }
        Ok(Self {
            schema_version: pack.schema_version,
            roots: pack.query.roots.clone(),
            graph_depth: pack.query.graph_depth,
            limit: pack.query.limit,
            max_context_bytes: pack.query.max_context_bytes,
            truncated: pack.truncated,
        })
    }
}

impl RagQueryRow {
    pub(crate) fn context_pack(&self, query_id: &str) -> Result<RagContextPack, DebugStoreError> {
        let policy: RagPolicy = serde_json::from_str(&self.policy_json)?;
        if policy.schema_version != 1 {
            return Err(DebugStoreError::InvalidRagSchemaVersion(
                policy.schema_version,
            ));
        }
        let hash = self
            .program_hash
            .as_deref()
            .ok_or_else(|| DebugStoreError::RagQueryNotIndexed(query_id.to_owned()))?;
        Ok(RagContextPack {
            schema_version: policy.schema_version,
            query: RagQuery {
                query_id: query_id.to_owned(),
                text: self.query_text.clone(),
                program_hash: StableHash::new(hash)?,
                roots: policy.roots,
                graph_depth: policy.graph_depth,
                limit: policy.limit,
                max_context_bytes: policy.max_context_bytes,
            },
            items: Vec::new(),
            truncated: policy.truncated,
        })
    }
}

/// One selected chunk, with all of its contributing channels grouped by SQLite.
pub(crate) struct RagHitRow {
    pub(crate) chunk_id: String,
    pub(crate) source_kind: String,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) fused_score: f64,
    pub(crate) entity_ids_json: String,
    pub(crate) source_path: Option<String>,
    pub(crate) start_byte: Option<i64>,
    pub(crate) end_byte: Option<i64>,
    pub(crate) channels_json: String,
    pub(crate) privacy_class: String,
    pub(crate) explanation_json: String,
}

#[derive(Deserialize)]
struct Selection {
    privacy: PrivacyClass,
    body_bytes: usize,
}

impl RagHitRow {
    pub(crate) fn selected_item(
        self,
        max_privacy: PrivacyClass,
    ) -> Result<Option<RagContextItem>, DebugStoreError> {
        let selected: Selection = serde_json::from_str(&self.explanation_json)?;
        let current = PrivacyClass::parse(&self.privacy_class)
            .ok_or(DebugStoreError::InvalidPrivacyClass(self.privacy_class))?;
        // A later edit to the chunk cannot downgrade the recorded selection.
        let privacy = current.join(selected.privacy);
        if !privacy.is_allowed_by(max_privacy) {
            return Ok(None);
        }
        let kind = ChunkSourceKind::parse(&self.source_kind)
            .ok_or(DebugStoreError::InvalidChunkSourceKind(self.source_kind))?;
        let mut item = RagContextItem {
            chunk_id: ChunkId::new(self.chunk_id),
            kind,
            privacy,
            title: self.title,
            body: self.body,
            fused_score: self.fused_score,
            channels: serde_json::from_str(&self.channels_json)?,
            entity_ids: serde_json::from_str(&self.entity_ids_json)?,
            source_anchor: source_anchor_from_row(
                self.source_path,
                self.start_byte,
                self.end_byte,
            )?,
        };
        item.truncate_body(selected.body_bytes);
        Ok(Some(item))
    }
}
