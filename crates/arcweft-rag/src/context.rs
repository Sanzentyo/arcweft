//! Deterministic ranking and context selection shared by Agent clients.

use arcweft_debug_model::{
    chunk::{DebugChunk, PrivacyClass, SourceAnchor},
    graph::{DebugGraphEdge, DebugGraphSymbol},
    rag::{RagContextItem, RagContextPack, RagQuery, SearchChannel, SearchHit},
};
use std::collections::{BTreeMap, BTreeSet};

use crate::fusion::{FusionConfig, reciprocal_rank_fusion};

#[derive(Clone, Debug)]
pub struct RagCandidate {
    pub chunk: DebugChunk,
    pub preferred_channel: SearchChannel,
    scores: BTreeMap<SearchChannel, f64>,
}

impl RagCandidate {
    #[must_use]
    pub fn new(chunk: DebugChunk, preferred_channel: SearchChannel) -> Self {
        Self {
            chunk,
            preferred_channel,
            scores: BTreeMap::new(),
        }
    }

    /// Repeated provider hits count once per channel, with the strongest score.
    pub fn record_score(&mut self, channel: SearchChannel, score: f64) {
        if score.is_finite() {
            self.scores
                .entry(channel)
                .and_modify(|current| *current = current.max(score))
                .or_insert(score);
        }
    }

    /// Stable provider scores in channel order, independent of display metadata.
    pub fn scores(&self) -> impl Iterator<Item = (SearchChannel, f64)> + '_ {
        self.scores
            .iter()
            .map(|(&channel, &score)| (channel, score))
    }
}

/// Merge evidence without counting duplicate rows or lowering clearance.
pub fn unique_candidates(candidates: Vec<RagCandidate>) -> Vec<RagCandidate> {
    let mut unique = BTreeMap::new();
    for candidate in candidates {
        let id = candidate.chunk.id.clone();
        match unique.entry(id) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(candidate);
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                let previous: &mut RagCandidate = slot.get_mut();
                previous.chunk.privacy = previous.chunk.privacy.join(candidate.chunk.privacy);
                if previous.chunk.content_hash == candidate.chunk.content_hash {
                    for (channel, score) in candidate.scores() {
                        previous.record_score(channel, score);
                    }
                }
            }
        }
    }
    unique.into_values().collect()
}

/// Expand exact roots through the admitted source graph in increasing hop order.
/// A symbol's membership in the graph alone contributes no score.
pub fn score_source_graph(
    candidates: &mut [RagCandidate],
    symbols: &[DebugGraphSymbol],
    edges: &[DebugGraphEdge],
    roots: &BTreeSet<&str>,
    depth: u32,
) {
    if roots.is_empty() || depth == 0 {
        return;
    }
    let mut frontier = BTreeSet::new();
    for symbol in symbols {
        if roots.contains(symbol.symbol_id.as_str())
            || symbol
                .public_id
                .as_ref()
                .is_some_and(|id| roots.contains(id.as_str()))
            || symbol
                .qualified_name
                .as_deref()
                .is_some_and(|name| roots.contains(name))
        {
            frontier.insert(symbol.symbol_id.as_str());
        }
    }
    if frontier.is_empty() {
        return;
    }
    let mut neighbours: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for edge in edges {
        let from = edge.from_symbol_id.as_str();
        let to = edge.to_symbol_id.as_str();
        neighbours.entry(from).or_default().push(to);
        neighbours.entry(to).or_default().push(from);
    }
    let mut distance = BTreeMap::new();
    for hop in 0..=depth {
        if frontier.is_empty() {
            break;
        }
        let mut next = BTreeSet::new();
        for symbol in frontier {
            if distance.insert(symbol, hop).is_none()
                && hop < depth
                && let Some(adjacent) = neighbours.get(symbol)
            {
                next.extend(adjacent.iter().copied());
            }
        }
        next.retain(|symbol| !distance.contains_key(symbol));
        frontier = next;
    }
    for candidate in candidates {
        if let Some(&hops) = distance.get(candidate.chunk.source_key.as_str()) {
            candidate.record_score(SearchChannel::Graph, 1.0 / (1.0 + f64::from(hops)));
        }
    }
}

/// Filter before computing any score or contribution to the context budget.
pub fn allowed_candidates(
    candidates: &[RagCandidate],
    privacy: PrivacyClass,
) -> Vec<&RagCandidate> {
    candidates
        .iter()
        .filter(|candidate| candidate.chunk.privacy.is_allowed_by(privacy))
        .collect()
}

/// Rank an admitted candidate set. The query is the sole owner of both limits.
pub fn context_pack(query: RagQuery, candidates: &[&RagCandidate]) -> RagContextPack {
    let ranked = ranked_lists(candidates, &query);
    let fused = reciprocal_rank_fusion(&ranked, &FusionConfig::default(), candidates.len());
    let by_id: BTreeMap<_, _> = candidates
        .iter()
        .map(|candidate| (&candidate.chunk.id, &candidate.chunk))
        .collect();
    let mut items = Vec::new();
    let mut remaining = query.max_context_bytes;
    let mut truncated = false;
    let mut selected_hashes = BTreeSet::<&_>::new();
    let mut selected_anchors: Vec<&SourceAnchor> = Vec::new();

    for hit in fused {
        if items.len() >= query.limit {
            break;
        }
        let chunk = by_id[&hit.chunk_id];
        if chunk
            .semantic_hash
            .as_ref()
            .is_some_and(|hash| selected_hashes.contains(hash))
            || chunk.source_anchor.as_ref().is_some_and(|anchor| {
                selected_anchors
                    .iter()
                    .any(|previous| previous.overlaps(anchor))
            })
        {
            continue;
        }
        if remaining == 0 {
            truncated = true;
            break;
        }
        selected_hashes.extend(chunk.semantic_hash.as_ref());
        selected_anchors.extend(chunk.source_anchor.as_ref());
        let end = chunk.body.floor_char_boundary(remaining);
        remaining -= end;
        items.push(RagContextItem {
            chunk_id: hit.chunk_id,
            kind: chunk.source_kind,
            privacy: chunk.privacy,
            title: chunk.title.clone(),
            body: chunk.body[..end].to_owned(),
            fused_score: hit.fused_score,
            channels: hit.channels,
            entity_ids: chunk.entity_ids.clone(),
            source_anchor: chunk.source_anchor.clone(),
        });
        if end < chunk.body.len() {
            truncated = true;
            break;
        }
    }
    RagContextPack {
        schema_version: 1,
        query,
        items,
        truncated,
    }
}

fn count_score(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

fn ranked_lists(candidates: &[&RagCandidate], query: &RagQuery) -> Vec<Vec<SearchHit>> {
    use SearchChannel as Channel;
    let phrase = query.text.to_lowercase();
    let tokens: BTreeSet<_> = query
        .text
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '_' | '-')))
        .filter(|token| !token.is_empty())
        .map(str::to_lowercase)
        .collect();
    let roots: BTreeSet<_> = query.roots.iter().collect();
    let mut channels = BTreeMap::<_, Vec<(_, f64)>>::new();
    for candidate in candidates {
        let chunk = &candidate.chunk;
        let mut contributions = candidate.scores.clone();
        let mut add = |channel, score: f64| {
            contributions
                .entry(channel)
                .and_modify(|current| *current = current.max(score))
                .or_insert(score);
        };
        let matched_roots = roots
            .iter()
            .filter(|root| chunk.matches_entity(root.as_str()))
            .count();
        if matched_roots > 0 || chunk.matches_entity(&query.text) {
            add(Channel::ExactEntity, 1.0);
        }

        let mut haystack =
            format!("{}\n{}\n{}", chunk.source_key, chunk.title, chunk.body).to_lowercase();
        for entity in &chunk.entity_ids {
            haystack.push('\n');
            haystack.push_str(&entity.as_str().to_lowercase());
        }
        let token_score = count_score(
            tokens
                .iter()
                .filter(|token| haystack.contains(token.as_str()))
                .count(),
        );
        let lexical = token_score + if haystack.contains(&phrase) { 4.0 } else { 0.0 };
        if lexical > 0.0 {
            add(Channel::Lexical, lexical);
        }
        if query.graph_depth > 0 && matched_roots > 0 {
            add(Channel::Graph, count_score(matched_roots));
        }
        if token_score > 0.0
            && matches!(
                candidate.preferred_channel,
                Channel::History | Channel::Diagnostics | Channel::Trace | Channel::Summary
            )
        {
            add(candidate.preferred_channel, token_score);
        }
        for (channel, score) in contributions {
            channels
                .entry(channel)
                .or_default()
                .push((&chunk.id, score));
        }
    }
    channels
        .into_iter()
        .map(|(channel, mut hits)| {
            hits.sort_unstable_by(|left, right| {
                right.1.total_cmp(&left.1).then_with(|| left.0.cmp(right.0))
            });
            hits.into_iter()
                .enumerate()
                .map(|(index, (id, score))| SearchHit {
                    channel,
                    chunk_id: id.clone(),
                    rank: index + 1,
                    score: Some(score),
                })
                .collect()
        })
        .collect()
}
