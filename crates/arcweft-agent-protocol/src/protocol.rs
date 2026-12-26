use crate::action::AgentActionTarget;
use crate::artifact::RequiredEntity;
use crate::ids::{AgentProjectGraphSymbolId, AgentResourceUri, PublicId};
use crate::predicate::Predicate;
use crate::value::AgentValue;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroU64};

/// Stable session metadata exposed to Agent controllers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentSessionInfo {
    pub session_id: String,
    pub program_hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_entities: Vec<RequiredEntity>,
    #[serde(default, skip_serializing_if = "AgentProjectGraph::is_empty")]
    pub project_graph: AgentProjectGraph,
    pub profile: Option<String>,
    pub capabilities: Vec<String>,
}

/// Agent-readable project graph snapshot for typed debug/readback queries.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentProjectGraph {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<AgentProjectGraphSymbol>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<AgentProjectGraphEdge>,
}

impl AgentProjectGraph {
    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty() && self.edges.is_empty()
    }
}

/// One graph symbol known to the Agent runtime.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentProjectGraphSymbol {
    pub symbol_id: AgentProjectGraphSymbolId,
    pub public_id: Option<PublicId>,
    pub qualified_name: Option<String>,
    pub kind: String,
    pub semantic_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_control: Option<AgentProjectFlowControlSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_summary: Option<AgentProjectGraphSummary>,
    pub summary: String,
}

/// Project-level graph counters attached to the project summary graph symbol.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentProjectGraphSummary {
    pub entity_count: u32,
    pub agent_action_count: u32,
    pub project_callable_count: u32,
    pub relation_count: u32,
    pub dependency_edge_count: u32,
    pub dynamic_control_flow_count: u32,
    pub debug_query_count: u32,
    pub entity_kind_counts: BTreeMap<String, u32>,
    pub relation_kind_counts: BTreeMap<String, u32>,
    pub dependency_edge_kind_counts: BTreeMap<String, u32>,
}

/// Static and dynamic control-flow counters attached to a flow graph symbol.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentProjectFlowControlSummary {
    pub has_dynamic_control: bool,
    pub static_goto_count: u32,
    pub dynamic_goto_count: u32,
    pub branch_count: u32,
    pub loop_count: u32,
    pub await_count: u32,
    pub thread_count: u32,
    pub select_branch_count: u32,
}

/// One directed graph edge known to the Agent runtime.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentProjectGraphEdge {
    pub from_symbol_id: AgentProjectGraphSymbolId,
    pub to_symbol_id: AgentProjectGraphSymbolId,
    pub edge_kind: String,
}

/// Typed Agent response containing graph symbols and edges near one root.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentProjectGraphNeighborhood {
    pub root: AgentProjectGraphSymbolId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<AgentProjectGraphSymbol>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<AgentProjectGraphEdge>,
}

/// Minimal observation request used by the controller host boundary.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ObserveRequest {
    pub include_images: bool,
    pub include_objects: bool,
    pub include_logs: bool,
}

impl Default for ObserveRequest {
    fn default() -> Self {
        Self {
            include_images: false,
            include_objects: true,
            include_logs: false,
        }
    }
}

/// Physical or semantic action requested by a compiled Agent program.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentAction {
    AdvanceText,
    SelectChoice {
        choice: PublicId,
    },
    Invoke(Box<AgentInvokeAction>),
    Scroll(AgentScrollAction),
    PointerClick {
        x: u32,
        y: u32,
        button: PointerButton,
    },
}

/// Region-addressed semantic scroll input in milli logical pixels.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentScrollAction {
    pub region: String,
    pub delta_x_milli: i32,
    pub delta_y_milli: i32,
}

/// Semantic invocation action payload.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AgentInvokeAction {
    pub target: PublicId,
    pub action: String,
    pub args: Box<BTreeMap<String, AgentValue>>,
}

/// Pointer button for explicit physical input.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
}

/// Result returned after dispatching one action.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ActionResult {
    pub accepted: bool,
    pub before_tick: u64,
    pub after_tick: u64,
    pub before_state_hash: String,
    pub after_state_hash: String,
}

/// Capture target visible to an Agent script.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureTarget {
    Viewport,
    View { id: PublicId },
    Layer { id: PublicId },
    Object { id: String },
}

/// Capture encoding and semantic attachment kind.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureFormat {
    Png,
    RawRgba,
}

/// Capture request emitted by a compiled controller.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CaptureRequest {
    pub target: CaptureTarget,
    pub format: CaptureFormat,
    pub capture_kind: String,
    pub name: String,
}

/// Stored capture reference returned to the script.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CaptureResult {
    pub uri: AgentResourceUri,
    pub content_hash: String,
    pub media_type: String,
    pub byte_len: u64,
}

/// A positive logical time budget and polling cadence shared by all Agent hosts.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WaitRequest {
    pub predicate: Predicate,
    pub timeout_millis: NonZeroU64,
    #[serde(default = "WaitRequest::default_frames")]
    pub stable_frames: NonZeroU32,
    #[serde(default = "WaitRequest::default_frames")]
    pub poll_frames: NonZeroU32,
}

/// Invalid wait arguments are rejected before an Agent session is advanced.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WaitRequestError {
    #[error("wait requires a positive timeout")]
    ZeroTimeout,
    #[error("stable_frames must be positive")]
    ZeroStableFrames,
    #[error("poll_frames must be positive")]
    ZeroPollFrames,
}

impl WaitRequest {
    /// One observation is sufficient by default, with one frame per poll.
    pub const fn default_frames() -> NonZeroU32 {
        NonZeroU32::MIN
    }

    pub fn try_new(
        predicate: Predicate,
        timeout_millis: u64,
        stable_frames: u32,
        poll_frames: u32,
    ) -> Result<Self, WaitRequestError> {
        Ok(Self {
            predicate,
            timeout_millis: NonZeroU64::new(timeout_millis).ok_or(WaitRequestError::ZeroTimeout)?,
            stable_frames: NonZeroU32::new(stable_frames)
                .ok_or(WaitRequestError::ZeroStableFrames)?,
            poll_frames: NonZeroU32::new(poll_frames).ok_or(WaitRequestError::ZeroPollFrames)?,
        })
    }
}

/// RAG request kept separate from pass/fail assertion semantics.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RagRequest {
    pub query: String,
    pub roots: Vec<PublicId>,
    pub graph_depth: u32,
    pub limit: usize,
}

/// Assertion polarity requested by an Agent controller.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAssertionKind {
    Expect,
    Deny,
}

/// Runtime-evaluated Agent assertion emitted by controller bytecode.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentAssertionRequest {
    pub kind: AgentAssertionKind,
    pub condition: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// Debug-record attachment emitted by an Agent controller.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AgentAttachment {
    pub resource: Box<serde_json::Value>,
}

/// Generic host request emitted by Agent controller bytecode.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", content = "request", rename_all = "snake_case")]
pub enum AgentHostRequest {
    Observe(Box<ObserveRequest>),
    Act(Box<AgentAction>),
    Wait(Box<WaitRequest>),
    Capture(Box<CaptureRequest>),
    ReadResource {
        uri: AgentResourceUri,
    },
    EntityMetadata {
        entity: PublicId,
    },
    ProjectGraphNeighborhood {
        root: AgentProjectGraphSymbolId,
        depth: u32,
    },
    RagQuery(Box<RagRequest>),
    Assert(Box<AgentAssertionRequest>),
    Attach(Box<AgentAttachment>),
    Checkpoint {
        name: String,
    },
}

/// Response envelope returned across the Agent controller host boundary.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", content = "response", rename_all = "snake_case")]
pub enum AgentHostResponse {
    Observation(Box<ObservationEnvelope>),
    Action(Box<ActionResult>),
    Capture(Box<CaptureResult>),
    Resource(Box<serde_json::Value>),
    EntityMetadata(Box<RequiredEntity>),
    ProjectGraphNeighborhood(Box<AgentProjectGraphNeighborhood>),
    RagContext(Box<serde_json::Value>),
    Unit,
}

/// Observation envelope used when a controller needs a compact host response.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ObservationEnvelope {
    pub tick: u64,
    pub frame_id: String,
    pub state_hash: String,
    pub render_hash: String,
    #[serde(default)]
    pub actions: Vec<AgentActionTarget>,
    pub signals: BTreeMap<String, AgentValue>,
    pub payload: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn invoke_action_keeps_flat_wire_args() {
        let action = AgentAction::Invoke(Box::new(AgentInvokeAction {
            target: PublicId::new("@object.dialogue").expect("valid public id"),
            action: "highlight".to_owned(),
            args: Box::new(BTreeMap::from([(
                "intensity".to_owned(),
                AgentValue::I64(7),
            )])),
        }));

        let value = serde_json::to_value(&action).expect("serializes invoke action");

        assert_eq!(
            value,
            json!({
                "kind": "invoke",
                "target": "@object.dialogue",
                "action": "highlight",
                "args": {
                    "intensity": {
                        "kind": "i64",
                        "value": 7
                    }
                }
            })
        );
    }

    #[test]
    fn scroll_action_uses_region_addressed_milli_pixel_wire_shape() {
        let action = AgentAction::Scroll(AgentScrollAction {
            region: "scroll.Inventory.0".to_owned(),
            delta_x_milli: 0,
            delta_y_milli: -90_000,
        });

        let value = serde_json::to_value(&action).expect("serializes scroll action");

        assert_eq!(
            value,
            json!({
                "kind": "scroll",
                "region": "scroll.Inventory.0",
                "delta_x_milli": 0,
                "delta_y_milli": -90000
            })
        );
        assert_eq!(
            serde_json::from_value::<AgentAction>(value).expect("deserializes scroll action"),
            action
        );
    }
}
