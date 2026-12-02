//! Closed Agent expression and runtime-value algebra.
//!
//! Deterministic Agent constructors use this module as their sole executable
//! representation. Host adapters may project these values into protocol
//! types, but generic records and source labels are not an alternate Agent
//! authority.

use super::ownership::RuntimeValueOwnership;
use super::{RuntimeEntityReferenceField, RuntimeExpr, RuntimeValue};
use crate::entry::RuntimeCommandTargetId;
use crate::pattern::RuntimeBuiltinVariantIdentity;
use crate::plan::RuntimeAgentOperationalType;
use serde::{Deserialize, Serialize};
use thiserror::Error;

mod semantic;
mod signature;

pub(crate) use signature::{
    RuntimeAgentSignatureError, RuntimeAgentTypeContext, RuntimeAgentTypeOperand,
};

/// One deterministic Agent expression retained by the runtime plan.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeAgentExpr {
    ChoiceAction {
        choice: RuntimeCommandTargetId,
    },
    Target(RuntimeAgentTargetExpr),
    Path(RuntimeAgentPathExpr),
    Probe(RuntimeAgentProbeExpr),
    Predicate(RuntimeAgentPredicateExpr),
    ViewportPoint {
        x: Box<RuntimeExpr>,
        y: Box<RuntimeExpr>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeAgentTargetExpr {
    Viewport,
    Layer { target: Box<RuntimeExpr> },
    Object { target: Box<RuntimeExpr> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeAgentPathExpr {
    State { path: Box<RuntimeExpr> },
    Observation { path: Box<RuntimeExpr> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeAgentProbeExpr {
    Signal { target: Box<RuntimeExpr> },
    Metric { target: Box<RuntimeExpr> },
    State { path: Box<RuntimeExpr> },
    Observation { path: Box<RuntimeExpr> },
    Diagnostics,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeAgentPredicateExpr {
    Compare {
        probe: Box<RuntimeExpr>,
        op: RuntimeAgentCompareOp,
        value: Box<RuntimeExpr>,
    },
    Exists {
        probe: Box<RuntimeExpr>,
    },
    ActionEnabled {
        target: Box<RuntimeExpr>,
    },
    DiagnosticsHasError {
        diagnostics: Box<RuntimeExpr>,
    },
    All {
        predicates: AgentPredicateOperands<RuntimeExpr>,
    },
    Any {
        predicates: AgentPredicateOperands<RuntimeExpr>,
    },
    Not {
        predicate: Box<RuntimeExpr>,
    },
}

/// Closed comparison metadata shared by expressions and Agent values.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub enum RuntimeAgentCompareOp {
    Eq,
    NotEq,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

/// Closed field coordinate for Agent-owned runtime values.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeAgentField {
    ObservationTick,
    ObservationFrameId,
    ObservationStateHash,
    ObservationRenderHash,
    ObservationActions,
    ObservationObjects,
    ObservationSignals,
    ObservedObjectId,
    ObservedObjectParentId,
    ObservedObjectEntity,
    ObservedObjectLayer,
    ObservedObjectRole,
    ObservedObjectText,
    ObservedObjectVisible,
    ObservedObjectEnabled,
    ObservedObjectBoundingBox,
    BoundingBoxSpace,
    BoundingBoxX,
    BoundingBoxY,
    BoundingBoxWidth,
    BoundingBoxHeight,
    ActionId,
    ActionTarget,
    ActionName,
    ActionKind,
    ActionEnabled,
    ActionResultAccepted,
    ActionResultBeforeTick,
    ActionResultAfterTick,
    ActionResultBeforeStateHash,
    ActionResultAfterStateHash,
    CaptureReferenceUri,
    CaptureReferenceContentHash,
    CaptureReferenceMediaType,
    CaptureReferenceByteLen,
    ResourceUri,
    ResourceKind,
    ResourceMimeType,
    ResourceHash,
    ResourceBody,
    BinaryBodyEncoding,
    BinaryBodyData,
    EntityMetadataId,
    EntityMetadataKind,
    EntityMetadataSemanticHash,
    EntityMetadataSource,
    SourceAnchorPath,
    SourceAnchorStartByte,
    SourceAnchorEndByte,
    SourceAnchorStart,
    SourceAnchorEnd,
    SourcePositionLine,
    SourcePositionColumn,
    ProjectGraphNeighborhoodRoot,
    ProjectGraphNeighborhoodNodeCount,
    ProjectGraphNeighborhoodEdgeCount,
    ProjectGraphNeighborhoodSymbols,
    ProjectGraphNeighborhoodEdges,
    ProjectGraphSymbolSymbolId,
    ProjectGraphSymbolId,
    ProjectGraphSymbolKind,
    ProjectGraphSymbolSemanticHash,
    ProjectGraphSymbolSummary,
    ProjectGraphSymbolFlowControl,
    ProjectGraphSymbolProjectSummary,
    ProjectFlowControlHasDynamicControl,
    ProjectFlowControlStaticGotoCount,
    ProjectFlowControlDynamicGotoCount,
    ProjectFlowControlBranchCount,
    ProjectFlowControlLoopCount,
    ProjectFlowControlAwaitCount,
    ProjectFlowControlThreadCount,
    ProjectFlowControlSelectBranchCount,
    ProjectGraphSummaryEntityCount,
    ProjectGraphSummaryAgentActionCount,
    ProjectGraphSummaryProjectCallableCount,
    ProjectGraphSummaryRelationCount,
    ProjectGraphSummaryDependencyEdgeCount,
    ProjectGraphSummaryDynamicControlFlowCount,
    ProjectGraphSummaryDebugQueryCount,
    ProjectGraphSummaryEntityKindCounts,
    ProjectGraphSummaryRelationKindCounts,
    ProjectGraphSummaryDependencyEdgeKindCounts,
    ProjectGraphEdgeFromSymbolId,
    ProjectGraphEdgeToSymbolId,
    ProjectGraphEdgeKind,
    ReferenceId,
    ReferenceFamily,
    ReferenceName,
    ViewportX,
    ViewportY,
    RagContextPackSummary,
}

impl From<RuntimeEntityReferenceField> for RuntimeAgentField {
    fn from(field: RuntimeEntityReferenceField) -> Self {
        match field {
            RuntimeEntityReferenceField::Id => Self::ReferenceId,
            RuntimeEntityReferenceField::Family => Self::ReferenceFamily,
            RuntimeEntityReferenceField::Name => Self::ReferenceName,
        }
    }
}

impl TryFrom<RuntimeAgentField> for RuntimeEntityReferenceField {
    type Error = RuntimeAgentField;

    fn try_from(field: RuntimeAgentField) -> Result<Self, Self::Error> {
        match field {
            RuntimeAgentField::ReferenceId => Ok(Self::Id),
            RuntimeAgentField::ReferenceFamily => Ok(Self::Family),
            RuntimeAgentField::ReferenceName => Ok(Self::Name),
            other => Err(other),
        }
    }
}

/// Closed owner family for one Agent protocol field coordinate.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeAgentFieldOwner {
    Agent(RuntimeAgentOperationalType),
    Reference,
}

/// Closed value family for one Agent protocol field coordinate.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeAgentFieldValue {
    Bool,
    String,
    U32,
    U64,
    Agent(RuntimeAgentOperationalType),
    BuiltinVariant(RuntimeBuiltinVariantIdentity),
    VecAgent(RuntimeAgentOperationalType),
    AgentValueMap,
    BTreeStringU32Map,
}

/// Closed cardinality and value family for one Agent protocol field
/// coordinate.
///
/// Optional protocol members retain their `Option<T>` identity through sema,
/// runtime-plan, AWBC, and host payload projection. They are never encoded as
/// a parallel `has_*` field plus a default scalar.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeAgentFieldResult {
    Required(RuntimeAgentFieldValue),
    Optional(RuntimeAgentFieldValue),
}

impl RuntimeAgentFieldResult {
    /// Fixed scalar fields return owned Copy values from a synchronous inspection.
    pub const fn permits_copy_inspection(self) -> bool {
        match self {
            Self::Required(value) | Self::Optional(value) => matches!(
                value,
                RuntimeAgentFieldValue::Bool
                    | RuntimeAgentFieldValue::String
                    | RuntimeAgentFieldValue::U32
                    | RuntimeAgentFieldValue::U64
            ),
        }
    }
}

const fn required(value: RuntimeAgentFieldValue) -> RuntimeAgentFieldResult {
    RuntimeAgentFieldResult::Required(value)
}

const fn optional(value: RuntimeAgentFieldValue) -> RuntimeAgentFieldResult {
    RuntimeAgentFieldResult::Optional(value)
}

impl RuntimeAgentField {
    /// Stored Agent owners expose fixed Copy fields through synchronous inspection.
    pub const fn permits_copy_inspection(self) -> bool {
        matches!(self.owner(), RuntimeAgentFieldOwner::Agent(_))
            && self.result().permits_copy_inspection()
    }

    /// Resolves a wire-level field label against one closed Agent owner.
    ///
    /// AWBC stores record labels in its canonical string table. This method is
    /// the sole boundary that turns that wire spelling back into the semantic
    /// field coordinate; callers must not accept an owner-independent label.
    #[must_use]
    #[allow(
        clippy::too_many_lines,
        reason = "the closed Agent field vocabulary is intentionally resolved at one owner boundary"
    )]
    pub fn from_owner_label(owner: RuntimeAgentOperationalType, label: &str) -> Option<Self> {
        Some(match (owner, label) {
            (RuntimeAgentOperationalType::Observation, "tick") => Self::ObservationTick,
            (RuntimeAgentOperationalType::Observation, "frame_id") => Self::ObservationFrameId,
            (RuntimeAgentOperationalType::Observation, "state_hash") => Self::ObservationStateHash,
            (RuntimeAgentOperationalType::Observation, "render_hash") => {
                Self::ObservationRenderHash
            }
            (RuntimeAgentOperationalType::Observation, "actions") => Self::ObservationActions,
            (RuntimeAgentOperationalType::Observation, "objects") => Self::ObservationObjects,
            (RuntimeAgentOperationalType::Observation, "signals") => Self::ObservationSignals,
            (RuntimeAgentOperationalType::ObservedObject, "id") => Self::ObservedObjectId,
            (RuntimeAgentOperationalType::ObservedObject, "parent_id") => {
                Self::ObservedObjectParentId
            }
            (RuntimeAgentOperationalType::ObservedObject, "entity") => Self::ObservedObjectEntity,
            (RuntimeAgentOperationalType::ObservedObject, "layer") => Self::ObservedObjectLayer,
            (RuntimeAgentOperationalType::ObservedObject, "role") => Self::ObservedObjectRole,
            (RuntimeAgentOperationalType::ObservedObject, "text") => Self::ObservedObjectText,
            (RuntimeAgentOperationalType::ObservedObject, "visible") => Self::ObservedObjectVisible,
            (RuntimeAgentOperationalType::ObservedObject, "enabled") => Self::ObservedObjectEnabled,
            (RuntimeAgentOperationalType::ObservedObject, "bbox") => {
                Self::ObservedObjectBoundingBox
            }
            (RuntimeAgentOperationalType::BoundingBox, "space") => Self::BoundingBoxSpace,
            (RuntimeAgentOperationalType::BoundingBox, "x") => Self::BoundingBoxX,
            (RuntimeAgentOperationalType::BoundingBox, "y") => Self::BoundingBoxY,
            (RuntimeAgentOperationalType::BoundingBox, "width") => Self::BoundingBoxWidth,
            (RuntimeAgentOperationalType::BoundingBox, "height") => Self::BoundingBoxHeight,
            (RuntimeAgentOperationalType::ActionTarget, "id") => Self::ActionId,
            (RuntimeAgentOperationalType::ActionTarget, "target") => Self::ActionTarget,
            (RuntimeAgentOperationalType::ActionTarget, "action") => Self::ActionName,
            (RuntimeAgentOperationalType::ActionTarget, "kind") => Self::ActionKind,
            (RuntimeAgentOperationalType::ActionTarget, "enabled") => Self::ActionEnabled,
            (RuntimeAgentOperationalType::ActionResult, "accepted") => Self::ActionResultAccepted,
            (RuntimeAgentOperationalType::ActionResult, "before_tick") => {
                Self::ActionResultBeforeTick
            }
            (RuntimeAgentOperationalType::ActionResult, "after_tick") => {
                Self::ActionResultAfterTick
            }
            (RuntimeAgentOperationalType::ActionResult, "before_state_hash") => {
                Self::ActionResultBeforeStateHash
            }
            (RuntimeAgentOperationalType::ActionResult, "after_state_hash") => {
                Self::ActionResultAfterStateHash
            }
            (RuntimeAgentOperationalType::CaptureReference, "uri") => Self::CaptureReferenceUri,
            (RuntimeAgentOperationalType::CaptureReference, "content_hash") => {
                Self::CaptureReferenceContentHash
            }
            (RuntimeAgentOperationalType::CaptureReference, "media_type") => {
                Self::CaptureReferenceMediaType
            }
            (RuntimeAgentOperationalType::CaptureReference, "byte_len") => {
                Self::CaptureReferenceByteLen
            }
            (RuntimeAgentOperationalType::Resource, "uri") => Self::ResourceUri,
            (RuntimeAgentOperationalType::Resource, "kind") => Self::ResourceKind,
            (RuntimeAgentOperationalType::Resource, "mime_type") => Self::ResourceMimeType,
            (RuntimeAgentOperationalType::Resource, "hash") => Self::ResourceHash,
            (RuntimeAgentOperationalType::Resource, "body") => Self::ResourceBody,
            (RuntimeAgentOperationalType::BinaryResourceBody, "encoding") => {
                Self::BinaryBodyEncoding
            }
            (RuntimeAgentOperationalType::BinaryResourceBody, "data") => Self::BinaryBodyData,
            (RuntimeAgentOperationalType::EntityMetadata, "id") => Self::EntityMetadataId,
            (RuntimeAgentOperationalType::EntityMetadata, "kind") => Self::EntityMetadataKind,
            (RuntimeAgentOperationalType::EntityMetadata, "semantic_hash") => {
                Self::EntityMetadataSemanticHash
            }
            (RuntimeAgentOperationalType::EntityMetadata, "source") => Self::EntityMetadataSource,
            (RuntimeAgentOperationalType::SourceAnchor, "path") => Self::SourceAnchorPath,
            (RuntimeAgentOperationalType::SourceAnchor, "start_byte") => {
                Self::SourceAnchorStartByte
            }
            (RuntimeAgentOperationalType::SourceAnchor, "end_byte") => Self::SourceAnchorEndByte,
            (RuntimeAgentOperationalType::SourceAnchor, "start") => Self::SourceAnchorStart,
            (RuntimeAgentOperationalType::SourceAnchor, "end") => Self::SourceAnchorEnd,
            (RuntimeAgentOperationalType::SourcePosition, "line") => Self::SourcePositionLine,
            (RuntimeAgentOperationalType::SourcePosition, "column") => Self::SourcePositionColumn,
            (RuntimeAgentOperationalType::ProjectGraphNeighborhood, "root") => {
                Self::ProjectGraphNeighborhoodRoot
            }
            (RuntimeAgentOperationalType::ProjectGraphNeighborhood, "node_count") => {
                Self::ProjectGraphNeighborhoodNodeCount
            }
            (RuntimeAgentOperationalType::ProjectGraphNeighborhood, "edge_count") => {
                Self::ProjectGraphNeighborhoodEdgeCount
            }
            (RuntimeAgentOperationalType::ProjectGraphNeighborhood, "symbols") => {
                Self::ProjectGraphNeighborhoodSymbols
            }
            (RuntimeAgentOperationalType::ProjectGraphNeighborhood, "edges") => {
                Self::ProjectGraphNeighborhoodEdges
            }
            (RuntimeAgentOperationalType::ProjectGraphSymbol, "symbol_id") => {
                Self::ProjectGraphSymbolSymbolId
            }
            (RuntimeAgentOperationalType::ProjectGraphSymbol, "id") => Self::ProjectGraphSymbolId,
            (RuntimeAgentOperationalType::ProjectGraphSymbol, "kind") => {
                Self::ProjectGraphSymbolKind
            }
            (RuntimeAgentOperationalType::ProjectGraphSymbol, "semantic_hash") => {
                Self::ProjectGraphSymbolSemanticHash
            }
            (RuntimeAgentOperationalType::ProjectGraphSymbol, "summary") => {
                Self::ProjectGraphSymbolSummary
            }
            (RuntimeAgentOperationalType::ProjectGraphSymbol, "flow_control") => {
                Self::ProjectGraphSymbolFlowControl
            }
            (RuntimeAgentOperationalType::ProjectGraphSymbol, "project_summary") => {
                Self::ProjectGraphSymbolProjectSummary
            }
            (RuntimeAgentOperationalType::ProjectFlowControlSummary, "has_dynamic_control") => {
                Self::ProjectFlowControlHasDynamicControl
            }
            (RuntimeAgentOperationalType::ProjectFlowControlSummary, "static_goto_count") => {
                Self::ProjectFlowControlStaticGotoCount
            }
            (RuntimeAgentOperationalType::ProjectFlowControlSummary, "dynamic_goto_count") => {
                Self::ProjectFlowControlDynamicGotoCount
            }
            (RuntimeAgentOperationalType::ProjectFlowControlSummary, "branch_count") => {
                Self::ProjectFlowControlBranchCount
            }
            (RuntimeAgentOperationalType::ProjectFlowControlSummary, "loop_count") => {
                Self::ProjectFlowControlLoopCount
            }
            (RuntimeAgentOperationalType::ProjectFlowControlSummary, "await_count") => {
                Self::ProjectFlowControlAwaitCount
            }
            (RuntimeAgentOperationalType::ProjectFlowControlSummary, "thread_count") => {
                Self::ProjectFlowControlThreadCount
            }
            (RuntimeAgentOperationalType::ProjectFlowControlSummary, "select_branch_count") => {
                Self::ProjectFlowControlSelectBranchCount
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "entity_count") => {
                Self::ProjectGraphSummaryEntityCount
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "agent_action_count") => {
                Self::ProjectGraphSummaryAgentActionCount
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "project_callable_count") => {
                Self::ProjectGraphSummaryProjectCallableCount
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "relation_count") => {
                Self::ProjectGraphSummaryRelationCount
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "dependency_edge_count") => {
                Self::ProjectGraphSummaryDependencyEdgeCount
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "dynamic_control_flow_count") => {
                Self::ProjectGraphSummaryDynamicControlFlowCount
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "debug_query_count") => {
                Self::ProjectGraphSummaryDebugQueryCount
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "entity_kind_counts") => {
                Self::ProjectGraphSummaryEntityKindCounts
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "relation_kind_counts") => {
                Self::ProjectGraphSummaryRelationKindCounts
            }
            (RuntimeAgentOperationalType::ProjectGraphSummary, "dependency_edge_kind_counts") => {
                Self::ProjectGraphSummaryDependencyEdgeKindCounts
            }
            (RuntimeAgentOperationalType::ProjectGraphEdge, "from_symbol_id") => {
                Self::ProjectGraphEdgeFromSymbolId
            }
            (RuntimeAgentOperationalType::ProjectGraphEdge, "to_symbol_id") => {
                Self::ProjectGraphEdgeToSymbolId
            }
            (RuntimeAgentOperationalType::ProjectGraphEdge, "kind") => Self::ProjectGraphEdgeKind,
            (RuntimeAgentOperationalType::ViewportPoint, "x") => Self::ViewportX,
            (RuntimeAgentOperationalType::ViewportPoint, "y") => Self::ViewportY,
            (RuntimeAgentOperationalType::RagContextPack, "summary") => Self::RagContextPackSummary,
            _ => return None,
        })
    }

    /// Whether this coordinate is represented by an admitted Agent protocol
    /// record rather than an executable Agent value.
    #[must_use]
    pub const fn permits_protocol_record(self) -> bool {
        !matches!(
            self.owner(),
            RuntimeAgentFieldOwner::Agent(
                RuntimeAgentOperationalType::ActionTarget
                    | RuntimeAgentOperationalType::ViewportPoint
            ) | RuntimeAgentFieldOwner::Reference
        )
    }

    #[must_use]
    pub const fn owner(self) -> RuntimeAgentFieldOwner {
        if let Some(owner) = self.graph_owner() {
            return owner;
        }
        match self {
            Self::ObservationTick
            | Self::ObservationFrameId
            | Self::ObservationStateHash
            | Self::ObservationRenderHash
            | Self::ObservationActions
            | Self::ObservationObjects
            | Self::ObservationSignals => agent_owner(RuntimeAgentOperationalType::Observation),
            Self::ObservedObjectId
            | Self::ObservedObjectParentId
            | Self::ObservedObjectEntity
            | Self::ObservedObjectLayer
            | Self::ObservedObjectRole
            | Self::ObservedObjectText
            | Self::ObservedObjectVisible
            | Self::ObservedObjectEnabled
            | Self::ObservedObjectBoundingBox => {
                agent_owner(RuntimeAgentOperationalType::ObservedObject)
            }
            Self::BoundingBoxSpace
            | Self::BoundingBoxX
            | Self::BoundingBoxY
            | Self::BoundingBoxWidth
            | Self::BoundingBoxHeight => agent_owner(RuntimeAgentOperationalType::BoundingBox),
            Self::ActionId
            | Self::ActionTarget
            | Self::ActionName
            | Self::ActionKind
            | Self::ActionEnabled => agent_owner(RuntimeAgentOperationalType::ActionTarget),
            Self::ActionResultAccepted
            | Self::ActionResultBeforeTick
            | Self::ActionResultAfterTick
            | Self::ActionResultBeforeStateHash
            | Self::ActionResultAfterStateHash => {
                agent_owner(RuntimeAgentOperationalType::ActionResult)
            }
            Self::CaptureReferenceUri
            | Self::CaptureReferenceContentHash
            | Self::CaptureReferenceMediaType
            | Self::CaptureReferenceByteLen => {
                agent_owner(RuntimeAgentOperationalType::CaptureReference)
            }
            Self::ResourceUri
            | Self::ResourceKind
            | Self::ResourceMimeType
            | Self::ResourceHash
            | Self::ResourceBody => agent_owner(RuntimeAgentOperationalType::Resource),
            Self::BinaryBodyEncoding | Self::BinaryBodyData => {
                agent_owner(RuntimeAgentOperationalType::BinaryResourceBody)
            }
            Self::EntityMetadataId
            | Self::EntityMetadataKind
            | Self::EntityMetadataSemanticHash
            | Self::EntityMetadataSource => {
                agent_owner(RuntimeAgentOperationalType::EntityMetadata)
            }
            Self::SourceAnchorPath
            | Self::SourceAnchorStartByte
            | Self::SourceAnchorEndByte
            | Self::SourceAnchorStart
            | Self::SourceAnchorEnd => agent_owner(RuntimeAgentOperationalType::SourceAnchor),
            Self::SourcePositionLine | Self::SourcePositionColumn => {
                agent_owner(RuntimeAgentOperationalType::SourcePosition)
            }
            Self::ViewportX | Self::ViewportY => {
                agent_owner(RuntimeAgentOperationalType::ViewportPoint)
            }
            Self::RagContextPackSummary => agent_owner(RuntimeAgentOperationalType::RagContextPack),
            _ => unreachable!(),
        }
    }

    const fn graph_owner(self) -> Option<RuntimeAgentFieldOwner> {
        match self {
            Self::ProjectGraphNeighborhoodRoot
            | Self::ProjectGraphNeighborhoodNodeCount
            | Self::ProjectGraphNeighborhoodEdgeCount
            | Self::ProjectGraphNeighborhoodSymbols
            | Self::ProjectGraphNeighborhoodEdges => Some(agent_owner(
                RuntimeAgentOperationalType::ProjectGraphNeighborhood,
            )),
            Self::ProjectGraphSymbolSymbolId
            | Self::ProjectGraphSymbolId
            | Self::ProjectGraphSymbolKind
            | Self::ProjectGraphSymbolSemanticHash
            | Self::ProjectGraphSymbolSummary
            | Self::ProjectGraphSymbolFlowControl
            | Self::ProjectGraphSymbolProjectSummary => Some(project_graph_symbol_owner()),
            Self::ProjectFlowControlHasDynamicControl
            | Self::ProjectFlowControlStaticGotoCount
            | Self::ProjectFlowControlDynamicGotoCount
            | Self::ProjectFlowControlBranchCount
            | Self::ProjectFlowControlLoopCount
            | Self::ProjectFlowControlAwaitCount
            | Self::ProjectFlowControlThreadCount
            | Self::ProjectFlowControlSelectBranchCount => Some(agent_owner(
                RuntimeAgentOperationalType::ProjectFlowControlSummary,
            )),
            Self::ProjectGraphSummaryEntityCount
            | Self::ProjectGraphSummaryAgentActionCount
            | Self::ProjectGraphSummaryProjectCallableCount
            | Self::ProjectGraphSummaryRelationCount
            | Self::ProjectGraphSummaryDependencyEdgeCount
            | Self::ProjectGraphSummaryDynamicControlFlowCount
            | Self::ProjectGraphSummaryDebugQueryCount
            | Self::ProjectGraphSummaryEntityKindCounts
            | Self::ProjectGraphSummaryRelationKindCounts
            | Self::ProjectGraphSummaryDependencyEdgeKindCounts => Some(agent_owner(
                RuntimeAgentOperationalType::ProjectGraphSummary,
            )),
            Self::ProjectGraphEdgeFromSymbolId
            | Self::ProjectGraphEdgeToSymbolId
            | Self::ProjectGraphEdgeKind => {
                Some(agent_owner(RuntimeAgentOperationalType::ProjectGraphEdge))
            }
            Self::ReferenceId | Self::ReferenceFamily | Self::ReferenceName => {
                Some(RuntimeAgentFieldOwner::Reference)
            }
            _ => None,
        }
    }

    #[must_use]
    pub const fn result(self) -> RuntimeAgentFieldResult {
        if let Some(result) = self.u32_result() {
            return result;
        }
        match self {
            Self::ObservationTick
            | Self::ActionResultBeforeTick
            | Self::ActionResultAfterTick
            | Self::CaptureReferenceByteLen
            | Self::SourceAnchorStartByte
            | Self::SourceAnchorEndByte => required(RuntimeAgentFieldValue::U64),
            Self::ObservationActions => required(RuntimeAgentFieldValue::VecAgent(
                RuntimeAgentOperationalType::ActionTarget,
            )),
            Self::ObservationObjects => required(RuntimeAgentFieldValue::VecAgent(
                RuntimeAgentOperationalType::ObservedObject,
            )),
            Self::ObservationSignals => required(RuntimeAgentFieldValue::AgentValueMap),
            Self::ProjectGraphSummaryEntityKindCounts
            | Self::ProjectGraphSummaryRelationKindCounts
            | Self::ProjectGraphSummaryDependencyEdgeKindCounts => {
                required(RuntimeAgentFieldValue::BTreeStringU32Map)
            }
            Self::ObservedObjectId => required(RuntimeAgentFieldValue::Agent(
                RuntimeAgentOperationalType::ObservedObjectId,
            )),
            Self::ObservedObjectVisible
            | Self::ObservedObjectEnabled
            | Self::ActionEnabled
            | Self::ActionResultAccepted
            | Self::ProjectFlowControlHasDynamicControl => required(RuntimeAgentFieldValue::Bool),
            Self::ObservedObjectBoundingBox => required(RuntimeAgentFieldValue::Agent(
                RuntimeAgentOperationalType::BoundingBox,
            )),
            Self::ActionName => required(RuntimeAgentFieldValue::Agent(
                RuntimeAgentOperationalType::ActionName,
            )),
            Self::ResourceBody => required(RuntimeAgentFieldValue::BuiltinVariant(
                RuntimeBuiltinVariantIdentity::AgentResourceBody,
            )),
            Self::BinaryBodyEncoding => required(RuntimeAgentFieldValue::BuiltinVariant(
                RuntimeBuiltinVariantIdentity::AgentBinaryEncoding,
            )),
            Self::BinaryBodyData => required(RuntimeAgentFieldValue::Agent(
                RuntimeAgentOperationalType::BinaryData,
            )),
            Self::EntityMetadataSource => optional(RuntimeAgentFieldValue::Agent(
                RuntimeAgentOperationalType::SourceAnchor,
            )),
            Self::SourceAnchorStart | Self::SourceAnchorEnd => optional(
                RuntimeAgentFieldValue::Agent(RuntimeAgentOperationalType::SourcePosition),
            ),
            Self::ProjectGraphSymbolFlowControl => optional(RuntimeAgentFieldValue::Agent(
                RuntimeAgentOperationalType::ProjectFlowControlSummary,
            )),
            Self::ProjectGraphSymbolProjectSummary => optional(RuntimeAgentFieldValue::Agent(
                RuntimeAgentOperationalType::ProjectGraphSummary,
            )),
            Self::ProjectGraphNeighborhoodSymbols => required(RuntimeAgentFieldValue::VecAgent(
                RuntimeAgentOperationalType::ProjectGraphSymbol,
            )),
            Self::ProjectGraphNeighborhoodEdges => required(RuntimeAgentFieldValue::VecAgent(
                RuntimeAgentOperationalType::ProjectGraphEdge,
            )),
            Self::ObservedObjectParentId
            | Self::ObservedObjectEntity
            | Self::ObservedObjectText
            | Self::ProjectGraphSymbolId
            | Self::ProjectGraphSymbolSemanticHash => optional(RuntimeAgentFieldValue::String),
            Self::ObservationFrameId
            | Self::ObservationStateHash
            | Self::ObservationRenderHash
            | Self::ObservedObjectLayer
            | Self::ObservedObjectRole
            | Self::BoundingBoxSpace
            | Self::ActionId
            | Self::ActionTarget
            | Self::ActionKind
            | Self::ActionResultBeforeStateHash
            | Self::ActionResultAfterStateHash
            | Self::CaptureReferenceUri
            | Self::CaptureReferenceContentHash
            | Self::CaptureReferenceMediaType
            | Self::ResourceUri
            | Self::ResourceKind
            | Self::ResourceMimeType
            | Self::ResourceHash
            | Self::EntityMetadataId
            | Self::EntityMetadataKind
            | Self::EntityMetadataSemanticHash
            | Self::SourceAnchorPath
            | Self::ProjectGraphNeighborhoodRoot
            | Self::ProjectGraphSymbolSymbolId
            | Self::ProjectGraphSymbolKind
            | Self::ProjectGraphSymbolSummary
            | Self::ProjectGraphEdgeFromSymbolId
            | Self::ProjectGraphEdgeToSymbolId
            | Self::ProjectGraphEdgeKind
            | Self::ReferenceId
            | Self::ReferenceFamily
            | Self::ReferenceName
            | Self::RagContextPackSummary => required(RuntimeAgentFieldValue::String),
            _ => unreachable!(),
        }
    }

    const fn u32_result(self) -> Option<RuntimeAgentFieldResult> {
        match self {
            Self::ProjectGraphNeighborhoodNodeCount
            | Self::ProjectGraphNeighborhoodEdgeCount
            | Self::SourcePositionLine
            | Self::SourcePositionColumn
            | Self::BoundingBoxX
            | Self::BoundingBoxY
            | Self::BoundingBoxWidth
            | Self::BoundingBoxHeight
            | Self::ViewportX
            | Self::ViewportY
            | Self::ProjectFlowControlStaticGotoCount
            | Self::ProjectFlowControlDynamicGotoCount
            | Self::ProjectFlowControlBranchCount
            | Self::ProjectFlowControlLoopCount
            | Self::ProjectFlowControlAwaitCount
            | Self::ProjectFlowControlThreadCount
            | Self::ProjectFlowControlSelectBranchCount
            | Self::ProjectGraphSummaryEntityCount
            | Self::ProjectGraphSummaryAgentActionCount
            | Self::ProjectGraphSummaryProjectCallableCount
            | Self::ProjectGraphSummaryRelationCount
            | Self::ProjectGraphSummaryDependencyEdgeCount
            | Self::ProjectGraphSummaryDynamicControlFlowCount
            | Self::ProjectGraphSummaryDebugQueryCount => {
                Some(required(RuntimeAgentFieldValue::U32))
            }
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::ObservationTick => "tick",
            Self::ObservationFrameId => "frame_id",
            Self::ObservationStateHash => "state_hash",
            Self::ObservationRenderHash => "render_hash",
            Self::ObservationActions => "actions",
            Self::ObservationObjects => "objects",
            Self::ObservationSignals => "signals",
            Self::ObservedObjectId
            | Self::ActionId
            | Self::EntityMetadataId
            | Self::ProjectGraphSymbolId
            | Self::ReferenceId => "id",
            Self::ObservedObjectParentId => "parent_id",
            Self::ObservedObjectEntity => "entity",
            Self::ObservedObjectLayer => "layer",
            Self::ObservedObjectRole => "role",
            Self::ObservedObjectText => "text",
            Self::ObservedObjectVisible => "visible",
            Self::ObservedObjectEnabled | Self::ActionEnabled => "enabled",
            Self::ObservedObjectBoundingBox => "bbox",
            Self::BoundingBoxSpace => "space",
            Self::BoundingBoxX | Self::ViewportX => "x",
            Self::BoundingBoxY | Self::ViewportY => "y",
            Self::BoundingBoxWidth => "width",
            Self::BoundingBoxHeight => "height",
            Self::ActionTarget => "target",
            Self::ActionName => "action",
            Self::ActionKind
            | Self::ResourceKind
            | Self::EntityMetadataKind
            | Self::ProjectGraphSymbolKind
            | Self::ProjectGraphEdgeKind => "kind",
            Self::ActionResultAccepted => "accepted",
            Self::ActionResultBeforeTick => "before_tick",
            Self::ActionResultAfterTick => "after_tick",
            Self::ActionResultBeforeStateHash => "before_state_hash",
            Self::ActionResultAfterStateHash => "after_state_hash",
            Self::CaptureReferenceUri | Self::ResourceUri => "uri",
            Self::CaptureReferenceContentHash => "content_hash",
            Self::CaptureReferenceMediaType => "media_type",
            Self::CaptureReferenceByteLen => "byte_len",
            Self::ResourceMimeType => "mime_type",
            Self::ResourceHash => "hash",
            Self::ResourceBody => "body",
            Self::BinaryBodyEncoding => "encoding",
            Self::BinaryBodyData => "data",
            Self::EntityMetadataSemanticHash | Self::ProjectGraphSymbolSemanticHash => {
                "semantic_hash"
            }
            Self::EntityMetadataSource => "source",
            Self::SourceAnchorPath => "path",
            Self::SourceAnchorStartByte => "start_byte",
            Self::SourceAnchorEndByte => "end_byte",
            Self::SourceAnchorStart => "start",
            Self::SourceAnchorEnd => "end",
            Self::SourcePositionLine => "line",
            Self::SourcePositionColumn => "column",
            Self::ProjectGraphNeighborhoodRoot => "root",
            Self::ProjectGraphNeighborhoodNodeCount => "node_count",
            Self::ProjectGraphNeighborhoodEdgeCount => "edge_count",
            Self::ProjectGraphNeighborhoodSymbols => "symbols",
            Self::ProjectGraphNeighborhoodEdges => "edges",
            Self::ProjectGraphSymbolSymbolId => "symbol_id",
            Self::ProjectGraphSymbolSummary | Self::RagContextPackSummary => "summary",
            Self::ProjectGraphSymbolFlowControl => "flow_control",
            Self::ProjectGraphSymbolProjectSummary => "project_summary",
            Self::ProjectFlowControlHasDynamicControl => "has_dynamic_control",
            Self::ProjectFlowControlStaticGotoCount => "static_goto_count",
            Self::ProjectFlowControlDynamicGotoCount => "dynamic_goto_count",
            Self::ProjectFlowControlBranchCount => "branch_count",
            Self::ProjectFlowControlLoopCount => "loop_count",
            Self::ProjectFlowControlAwaitCount => "await_count",
            Self::ProjectFlowControlThreadCount => "thread_count",
            Self::ProjectFlowControlSelectBranchCount => "select_branch_count",
            Self::ProjectGraphSummaryEntityCount => "entity_count",
            Self::ProjectGraphSummaryAgentActionCount => "agent_action_count",
            Self::ProjectGraphSummaryProjectCallableCount => "project_callable_count",
            Self::ProjectGraphSummaryRelationCount => "relation_count",
            Self::ProjectGraphSummaryDependencyEdgeCount => "dependency_edge_count",
            Self::ProjectGraphSummaryDynamicControlFlowCount => "dynamic_control_flow_count",
            Self::ProjectGraphSummaryDebugQueryCount => "debug_query_count",
            Self::ProjectGraphSummaryEntityKindCounts => "entity_kind_counts",
            Self::ProjectGraphSummaryRelationKindCounts => "relation_kind_counts",
            Self::ProjectGraphSummaryDependencyEdgeKindCounts => "dependency_edge_kind_counts",
            Self::ProjectGraphEdgeFromSymbolId => "from_symbol_id",
            Self::ProjectGraphEdgeToSymbolId => "to_symbol_id",
            Self::ReferenceFamily => "family",
            Self::ReferenceName => "name",
        }
    }
}

const fn project_graph_symbol_owner() -> RuntimeAgentFieldOwner {
    RuntimeAgentFieldOwner::Agent(RuntimeAgentOperationalType::ProjectGraphSymbol)
}

const fn agent_owner(kind: RuntimeAgentOperationalType) -> RuntimeAgentFieldOwner {
    RuntimeAgentFieldOwner::Agent(kind)
}

impl RuntimeAgentCompareOp {
    #[must_use]
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::NotEq => "not_eq",
            Self::Greater => "greater",
            Self::GreaterOrEqual => "greater_or_equal",
            Self::Less => "less",
            Self::LessOrEqual => "less_or_equal",
        }
    }
}

/// Typed operation encoded by native evaluation and AWBC `MakeAgent`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[repr(u8)]
pub enum RuntimeAgentConstructor {
    ChoiceAction = 0,
    CaptureViewport = 1,
    CaptureLayer = 2,
    CaptureObject = 3,
    StatePath = 4,
    ObservationPath = 5,
    ProbeSignal = 6,
    ProbeMetric = 7,
    ProbeState = 8,
    ProbeObservation = 9,
    Diagnostics = 10,
    PredicateExists = 11,
    PredicateActionEnabled = 12,
    PredicateDiagnosticsHasError = 13,
    PredicateAll = 14,
    PredicateAny = 15,
    PredicateNot = 16,
    PredicateEq = 17,
    PredicateNotEq = 18,
    PredicateGreater = 19,
    PredicateGreaterOrEqual = 20,
    PredicateLess = 21,
    PredicateLessOrEqual = 22,
    ViewportPoint = 23,
}

impl RuntimeAgentConstructor {
    pub const ALL: &'static [Self] = &[
        Self::ChoiceAction,
        Self::CaptureViewport,
        Self::CaptureLayer,
        Self::CaptureObject,
        Self::StatePath,
        Self::ObservationPath,
        Self::ProbeSignal,
        Self::ProbeMetric,
        Self::ProbeState,
        Self::ProbeObservation,
        Self::Diagnostics,
        Self::PredicateExists,
        Self::PredicateActionEnabled,
        Self::PredicateDiagnosticsHasError,
        Self::PredicateAll,
        Self::PredicateAny,
        Self::PredicateNot,
        Self::PredicateEq,
        Self::PredicateNotEq,
        Self::PredicateGreater,
        Self::PredicateGreaterOrEqual,
        Self::PredicateLess,
        Self::PredicateLessOrEqual,
        Self::ViewportPoint,
    ];

    const DECODE: [Option<Self>; 256] = {
        let mut table = [None; 256];
        let mut index = 0;
        while index < Self::ALL.len() {
            let value = Self::ALL[index];
            let encoded = value as u8 as usize;
            assert!(table[encoded].is_none(), "duplicate Agent constructor tag");
            table[encoded] = Some(value);
            index += 1;
        }
        table
    };

    #[must_use]
    pub const fn semantic_tag(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn from_semantic_tag(tag: u8) -> Option<Self> {
        Self::DECODE[tag as usize]
    }

    fn validate_operand_count(self, count: usize) -> Result<(), RuntimeAgentConstructionError> {
        if self.accepts_operand_count(count) {
            Ok(())
        } else {
            Err(RuntimeAgentConstructionError::InvalidOperandCount {
                constructor: self,
                actual: count,
            })
        }
    }
}

impl RuntimeAgentExpr {
    pub(crate) fn try_from_admitted_constructor(
        constructor: RuntimeAgentConstructor,
        choice: Option<RuntimeCommandTargetId>,
        operands: Vec<RuntimeExpr>,
    ) -> Result<Self, RuntimeAgentConstructionError> {
        use RuntimeAgentConstructor as Constructor;

        constructor.validate_operand_count(operands.len() + usize::from(choice.is_some()))?;
        if matches!(constructor, RuntimeAgentConstructor::ChoiceAction) != choice.is_some() {
            return Err(RuntimeAgentConstructionError::InvalidExpressionChoice { constructor });
        }
        let mut operands = operands.into_iter();
        let mut next = || {
            operands.next().map(Box::new).ok_or(
                RuntimeAgentConstructionError::InvalidOperandCount {
                    constructor,
                    actual: 0,
                },
            )
        };
        Ok(match constructor {
            Constructor::ChoiceAction => Self::ChoiceAction {
                choice: choice.ok_or(RuntimeAgentConstructionError::InvalidExpressionChoice {
                    constructor,
                })?,
            },
            Constructor::CaptureViewport => Self::Target(RuntimeAgentTargetExpr::Viewport),
            Constructor::CaptureLayer => {
                Self::Target(RuntimeAgentTargetExpr::Layer { target: next()? })
            }
            Constructor::CaptureObject => {
                Self::Target(RuntimeAgentTargetExpr::Object { target: next()? })
            }
            Constructor::StatePath => Self::Path(RuntimeAgentPathExpr::State { path: next()? }),
            Constructor::ObservationPath => {
                Self::Path(RuntimeAgentPathExpr::Observation { path: next()? })
            }
            Constructor::ProbeSignal => {
                Self::Probe(RuntimeAgentProbeExpr::Signal { target: next()? })
            }
            Constructor::ProbeMetric => {
                Self::Probe(RuntimeAgentProbeExpr::Metric { target: next()? })
            }
            Constructor::ProbeState => Self::Probe(RuntimeAgentProbeExpr::State { path: next()? }),
            Constructor::ProbeObservation => {
                Self::Probe(RuntimeAgentProbeExpr::Observation { path: next()? })
            }
            Constructor::Diagnostics => Self::Probe(RuntimeAgentProbeExpr::Diagnostics),
            Constructor::PredicateExists => {
                Self::Predicate(RuntimeAgentPredicateExpr::Exists { probe: next()? })
            }
            Constructor::PredicateActionEnabled => {
                Self::Predicate(RuntimeAgentPredicateExpr::ActionEnabled { target: next()? })
            }
            Constructor::PredicateDiagnosticsHasError => {
                Self::Predicate(RuntimeAgentPredicateExpr::DiagnosticsHasError {
                    diagnostics: next()?,
                })
            }
            Constructor::PredicateAll | Constructor::PredicateAny => {
                let predicates = AgentPredicateOperands::try_from(operands.collect::<Vec<_>>())
                    .map_err(|error| RuntimeAgentConstructionError::InvalidOperandCount {
                        constructor,
                        actual: error.actual(),
                    })?;
                if constructor == Constructor::PredicateAll {
                    Self::Predicate(RuntimeAgentPredicateExpr::All { predicates })
                } else {
                    Self::Predicate(RuntimeAgentPredicateExpr::Any { predicates })
                }
            }
            Constructor::PredicateNot => {
                Self::Predicate(RuntimeAgentPredicateExpr::Not { predicate: next()? })
            }
            Constructor::PredicateEq
            | Constructor::PredicateNotEq
            | Constructor::PredicateGreater
            | Constructor::PredicateGreaterOrEqual
            | Constructor::PredicateLess
            | Constructor::PredicateLessOrEqual => {
                let probe = next()?;
                let value = next()?;
                let op = match constructor {
                    Constructor::PredicateEq => RuntimeAgentCompareOp::Eq,
                    Constructor::PredicateNotEq => RuntimeAgentCompareOp::NotEq,
                    Constructor::PredicateGreater => RuntimeAgentCompareOp::Greater,
                    Constructor::PredicateGreaterOrEqual => RuntimeAgentCompareOp::GreaterOrEqual,
                    Constructor::PredicateLess => RuntimeAgentCompareOp::Less,
                    Constructor::PredicateLessOrEqual => RuntimeAgentCompareOp::LessOrEqual,
                    _ => {
                        return Err(RuntimeAgentConstructionError::InvalidExpressionChoice {
                            constructor,
                        });
                    }
                };
                Self::Predicate(RuntimeAgentPredicateExpr::Compare { probe, op, value })
            }
            Constructor::ViewportPoint => Self::ViewportPoint {
                x: next()?,
                y: next()?,
            },
        })
    }

    #[must_use]
    pub const fn constructor(&self) -> RuntimeAgentConstructor {
        match self {
            Self::ChoiceAction { .. } => RuntimeAgentConstructor::ChoiceAction,
            Self::Target(RuntimeAgentTargetExpr::Viewport) => {
                RuntimeAgentConstructor::CaptureViewport
            }
            Self::Target(RuntimeAgentTargetExpr::Layer { .. }) => {
                RuntimeAgentConstructor::CaptureLayer
            }
            Self::Target(RuntimeAgentTargetExpr::Object { .. }) => {
                RuntimeAgentConstructor::CaptureObject
            }
            Self::Path(RuntimeAgentPathExpr::State { .. }) => RuntimeAgentConstructor::StatePath,
            Self::Path(RuntimeAgentPathExpr::Observation { .. }) => {
                RuntimeAgentConstructor::ObservationPath
            }
            Self::Probe(RuntimeAgentProbeExpr::Signal { .. }) => {
                RuntimeAgentConstructor::ProbeSignal
            }
            Self::Probe(RuntimeAgentProbeExpr::Metric { .. }) => {
                RuntimeAgentConstructor::ProbeMetric
            }
            Self::Probe(RuntimeAgentProbeExpr::State { .. }) => RuntimeAgentConstructor::ProbeState,
            Self::Probe(RuntimeAgentProbeExpr::Observation { .. }) => {
                RuntimeAgentConstructor::ProbeObservation
            }
            Self::Probe(RuntimeAgentProbeExpr::Diagnostics) => RuntimeAgentConstructor::Diagnostics,
            Self::Predicate(RuntimeAgentPredicateExpr::Compare { op, .. }) => match op {
                RuntimeAgentCompareOp::Eq => RuntimeAgentConstructor::PredicateEq,
                RuntimeAgentCompareOp::NotEq => RuntimeAgentConstructor::PredicateNotEq,
                RuntimeAgentCompareOp::Greater => RuntimeAgentConstructor::PredicateGreater,
                RuntimeAgentCompareOp::GreaterOrEqual => {
                    RuntimeAgentConstructor::PredicateGreaterOrEqual
                }
                RuntimeAgentCompareOp::Less => RuntimeAgentConstructor::PredicateLess,
                RuntimeAgentCompareOp::LessOrEqual => RuntimeAgentConstructor::PredicateLessOrEqual,
            },
            Self::Predicate(RuntimeAgentPredicateExpr::Exists { .. }) => {
                RuntimeAgentConstructor::PredicateExists
            }
            Self::Predicate(RuntimeAgentPredicateExpr::ActionEnabled { .. }) => {
                RuntimeAgentConstructor::PredicateActionEnabled
            }
            Self::Predicate(RuntimeAgentPredicateExpr::DiagnosticsHasError { .. }) => {
                RuntimeAgentConstructor::PredicateDiagnosticsHasError
            }
            Self::Predicate(RuntimeAgentPredicateExpr::All { .. }) => {
                RuntimeAgentConstructor::PredicateAll
            }
            Self::Predicate(RuntimeAgentPredicateExpr::Any { .. }) => {
                RuntimeAgentConstructor::PredicateAny
            }
            Self::Predicate(RuntimeAgentPredicateExpr::Not { .. }) => {
                RuntimeAgentConstructor::PredicateNot
            }
            Self::ViewportPoint { .. } => RuntimeAgentConstructor::ViewportPoint,
        }
    }

    /// Returns runtime-authored operands in semantic order. `ChoiceAction`
    /// carries its accepted identity directly and therefore has no authored
    /// runtime operand.
    #[must_use]
    pub fn operands(&self) -> impl Iterator<Item = &RuntimeExpr> {
        let mut ordinal = 0;
        std::iter::from_fn(move || {
            let operand = self.operand(ordinal);
            if operand.is_some() {
                ordinal += 1;
            }
            operand
        })
    }

    pub(crate) fn operand(&self, ordinal: usize) -> Option<&RuntimeExpr> {
        match self {
            Self::ChoiceAction { .. }
            | Self::Target(RuntimeAgentTargetExpr::Viewport)
            | Self::Probe(RuntimeAgentProbeExpr::Diagnostics) => None,
            Self::Target(
                RuntimeAgentTargetExpr::Layer { target }
                | RuntimeAgentTargetExpr::Object { target },
            )
            | Self::Predicate(RuntimeAgentPredicateExpr::ActionEnabled { target }) => {
                (ordinal == 0).then_some(target.as_ref())
            }
            Self::Path(
                RuntimeAgentPathExpr::State { path } | RuntimeAgentPathExpr::Observation { path },
            )
            | Self::Probe(
                RuntimeAgentProbeExpr::State { path } | RuntimeAgentProbeExpr::Observation { path },
            ) => (ordinal == 0).then_some(path.as_ref()),
            Self::Probe(
                RuntimeAgentProbeExpr::Signal { target } | RuntimeAgentProbeExpr::Metric { target },
            ) => (ordinal == 0).then_some(target.as_ref()),
            Self::Predicate(RuntimeAgentPredicateExpr::Exists { probe }) => {
                (ordinal == 0).then_some(probe.as_ref())
            }
            Self::Predicate(RuntimeAgentPredicateExpr::DiagnosticsHasError { diagnostics }) => {
                (ordinal == 0).then_some(diagnostics.as_ref())
            }
            Self::Predicate(RuntimeAgentPredicateExpr::Not { predicate }) => {
                (ordinal == 0).then_some(predicate.as_ref())
            }
            Self::Predicate(
                RuntimeAgentPredicateExpr::All { predicates }
                | RuntimeAgentPredicateExpr::Any { predicates },
            ) => predicates.as_slice().get(ordinal),
            Self::Predicate(RuntimeAgentPredicateExpr::Compare { probe, value, .. }) => {
                match ordinal {
                    0 => Some(probe),
                    1 => Some(value),
                    _ => None,
                }
            }
            Self::ViewportPoint { x, y } => match ordinal {
                0 => Some(x),
                1 => Some(y),
                _ => None,
            },
        }
    }

    #[must_use]
    pub const fn choice(&self) -> Option<&RuntimeCommandTargetId> {
        match self {
            Self::ChoiceAction { choice } => Some(choice),
            _ => None,
        }
    }
}

/// Core-owned typed Agent runtime value.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum RuntimeAgentValue {
    ActionTarget(RuntimeAgentActionTarget),
    CaptureTarget(RuntimeAgentCaptureTarget),
    DebugStatePath(RuntimeAgentPath),
    ObservationFieldPath(RuntimeAgentPath),
    Probe(RuntimeAgentProbe),
    Diagnostics,
    Predicate(RuntimeAgentPredicate),
    ViewportPoint { x: u32, y: u32 },
    BinaryData(String),
    DataShape(super::RuntimeDataShape),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RuntimeAgentActionTarget {
    id: RuntimeCommandTargetId,
    target: RuntimeCommandTargetId,
    action: RuntimeAgentAction,
    dispatch: RuntimeAgentActionDispatch,
    enabled: bool,
}

impl RuntimeAgentActionTarget {
    pub const fn new(
        id: RuntimeCommandTargetId,
        target: RuntimeCommandTargetId,
        action: RuntimeAgentAction,
        dispatch: RuntimeAgentActionDispatch,
        enabled: bool,
    ) -> Self {
        Self {
            id,
            target,
            action,
            dispatch,
            enabled,
        }
    }

    pub const fn id(&self) -> &RuntimeCommandTargetId {
        &self.id
    }

    pub const fn target(&self) -> &RuntimeCommandTargetId {
        &self.target
    }

    pub const fn action(&self) -> RuntimeAgentAction {
        self.action
    }

    pub const fn dispatch(&self) -> RuntimeAgentActionDispatch {
        self.dispatch
    }

    pub const fn enabled(&self) -> bool {
        self.enabled
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub enum RuntimeAgentAction {
    AdvanceText,
    SelectChoice,
    Invoke,
    Scroll,
    PointerClick,
}

impl RuntimeAgentAction {
    #[must_use]
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::AdvanceText => "advance_text",
            Self::SelectChoice => "select_choice",
            Self::Invoke => "invoke",
            Self::Scroll => "scroll",
            Self::PointerClick => "pointer_click",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub enum RuntimeAgentActionDispatch {
    Semantic,
    Physical,
}

impl RuntimeAgentActionDispatch {
    #[must_use]
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Semantic => "semantic",
            Self::Physical => "physical",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeAgentCaptureTarget {
    Viewport,
    Layer { target: RuntimeCommandTargetId },
    Object { target: RuntimeCommandTargetId },
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[repr(transparent)]
pub struct RuntimeAgentPath(String);

impl RuntimeAgentPath {
    pub(crate) fn validate_source(path: &str) -> Result<(), RuntimeAgentConstructionError> {
        if path.trim().is_empty() {
            return Err(RuntimeAgentConstructionError::InvalidPath);
        }
        if path.chars().any(char::is_control) {
            return Err(RuntimeAgentConstructionError::InvalidPath);
        }
        Ok(())
    }

    pub fn try_new(path: impl Into<String>) -> Result<Self, RuntimeAgentConstructionError> {
        let path = path.into();
        Self::validate_source(&path)?;
        Ok(Self(path))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeAgentProbe {
    Signal { target: RuntimeCommandTargetId },
    Metric { target: RuntimeCommandTargetId },
    StatePath { path: RuntimeAgentPath },
    ObservationField { path: RuntimeAgentPath },
}

/// Non-empty operands owned by an Agent predicate collection.
///
/// The private storage prevents an admitted collection from being emptied or
/// mutated after construction.  Every serde boundary also goes through the
/// same `TryFrom<Vec<T>>` admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentPredicateOperands<T>(Box<[T]>);

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("Agent predicate collections require at least one operand (found {actual})")]
pub struct AgentPredicateOperandsError {
    actual: usize,
}

impl AgentPredicateOperandsError {
    #[must_use]
    pub const fn actual(self) -> usize {
        self.actual
    }
}

impl<T> TryFrom<Vec<T>> for AgentPredicateOperands<T> {
    type Error = AgentPredicateOperandsError;

    fn try_from(values: Vec<T>) -> Result<Self, Self::Error> {
        Self::validate_source_count(values.len())?;
        Ok(Self(values.into_boxed_slice()))
    }
}

impl<T> AgentPredicateOperands<T> {
    pub(crate) fn validate_source_count(actual: usize) -> Result<(), AgentPredicateOperandsError> {
        if actual == 0 {
            return Err(AgentPredicateOperandsError { actual });
        }
        Ok(())
    }
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `false`; successful construction guarantees at least one
    /// predicate operand.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        false
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.0.iter()
    }
}

impl<'a, T> IntoIterator for &'a AgentPredicateOperands<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T> IntoIterator for AgentPredicateOperands<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        Vec::from(self.0).into_iter()
    }
}

impl<T> Serialize for AgentPredicateOperands<T>
where
    T: Serialize,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.0.serialize(serializer)
    }
}

impl<'de, T> Deserialize<'de> for AgentPredicateOperands<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::try_from(Vec::<T>::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum RuntimeAgentPredicate {
    Compare {
        probe: RuntimeAgentProbe,
        op: RuntimeAgentCompareOp,
        value: Box<RuntimeValue>,
    },
    Exists {
        probe: RuntimeAgentProbe,
    },
    ActionEnabled {
        target: RuntimeCommandTargetId,
    },
    DiagnosticsHasError,
    All {
        predicates: AgentPredicateOperands<Self>,
    },
    Any {
        predicates: AgentPredicateOperands<Self>,
    },
    Not {
        predicate: Box<Self>,
    },
}

impl RuntimeAgentPredicate {
    /// Materializes a non-empty conjunction through the owned operand carrier.
    pub fn try_all(predicates: Vec<Self>) -> Result<Self, RuntimeAgentConstructionError> {
        let predicates = AgentPredicateOperands::try_from(predicates).map_err(|error| {
            RuntimeAgentConstructionError::InvalidOperandCount {
                constructor: RuntimeAgentConstructor::PredicateAll,
                actual: error.actual(),
            }
        })?;
        Ok(Self::All { predicates })
    }

    /// Materializes a non-empty disjunction through the owned operand carrier.
    pub fn try_any(predicates: Vec<Self>) -> Result<Self, RuntimeAgentConstructionError> {
        let predicates = AgentPredicateOperands::try_from(predicates).map_err(|error| {
            RuntimeAgentConstructionError::InvalidOperandCount {
                constructor: RuntimeAgentConstructor::PredicateAny,
                actual: error.actual(),
            }
        })?;
        Ok(Self::Any { predicates })
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimeAgentConstructionError {
    #[error("Agent constructor {constructor:?} does not accept {actual} operand(s)")]
    InvalidOperandCount {
        constructor: RuntimeAgentConstructor,
        actual: usize,
    },
    #[error("Agent constructor {constructor:?} expected {expected}, found {actual}")]
    InvalidOperand {
        constructor: RuntimeAgentConstructor,
        expected: &'static str,
        actual: &'static str,
    },
    #[error("Agent expression constructor {constructor:?} has invalid accepted choice metadata")]
    InvalidExpressionChoice {
        constructor: RuntimeAgentConstructor,
    },
    #[error("Agent path must be non-empty and contain no control characters")]
    InvalidPath,
    #[error("Agent target identity is invalid: {0}")]
    InvalidTarget(String),
}

impl RuntimeAgentValue {
    /// Materializes one typed Agent value from an admitted closed constructor.
    pub fn try_construct(
        constructor: RuntimeAgentConstructor,
        operands: Vec<RuntimeValue>,
    ) -> Result<Self, RuntimeAgentConstructionError> {
        use RuntimeAgentConstructor as Constructor;

        constructor.validate_operand_count(operands.len())?;
        let mut operands = operands.into_iter();
        Ok(match constructor {
            Constructor::ChoiceAction => construct_choice_action(constructor, &mut operands)?,
            Constructor::CaptureViewport => {
                Self::CaptureTarget(RuntimeAgentCaptureTarget::Viewport)
            }
            Constructor::CaptureLayer => Self::CaptureTarget(RuntimeAgentCaptureTarget::Layer {
                target: target_operand(constructor, next(&mut operands, constructor)?)?,
            }),
            Constructor::CaptureObject => Self::CaptureTarget(RuntimeAgentCaptureTarget::Object {
                target: target_operand(constructor, next(&mut operands, constructor)?)?,
            }),
            Constructor::StatePath => Self::DebugStatePath(path_operand(
                constructor,
                next(&mut operands, constructor)?,
            )?),
            Constructor::ObservationPath => Self::ObservationFieldPath(path_operand(
                constructor,
                next(&mut operands, constructor)?,
            )?),
            Constructor::ProbeSignal => Self::Probe(RuntimeAgentProbe::Signal {
                target: target_operand(constructor, next(&mut operands, constructor)?)?,
            }),
            Constructor::ProbeMetric => Self::Probe(RuntimeAgentProbe::Metric {
                target: target_operand(constructor, next(&mut operands, constructor)?)?,
            }),
            Constructor::ProbeState => Self::Probe(RuntimeAgentProbe::StatePath {
                path: debug_path_operand(constructor, next(&mut operands, constructor)?)?,
            }),
            Constructor::ProbeObservation => Self::Probe(RuntimeAgentProbe::ObservationField {
                path: observation_path_operand(constructor, next(&mut operands, constructor)?)?,
            }),
            Constructor::Diagnostics => Self::Diagnostics,
            Constructor::PredicateExists => Self::Predicate(RuntimeAgentPredicate::Exists {
                probe: probe_operand(constructor, next(&mut operands, constructor)?)?,
            }),
            Constructor::PredicateActionEnabled => {
                construct_action_enabled_predicate(constructor, &mut operands)?
            }
            Constructor::PredicateDiagnosticsHasError => {
                diagnostics_operand(constructor, next(&mut operands, constructor)?)?;
                Self::Predicate(RuntimeAgentPredicate::DiagnosticsHasError)
            }
            Constructor::PredicateAll | Constructor::PredicateAny => {
                construct_predicate_collection(constructor, operands.collect())?
            }
            Constructor::PredicateNot => Self::Predicate(RuntimeAgentPredicate::Not {
                predicate: Box::new(predicate_operand(
                    constructor,
                    next(&mut operands, constructor)?,
                )?),
            }),
            Constructor::PredicateEq => {
                construct_compare_predicate(constructor, RuntimeAgentCompareOp::Eq, &mut operands)?
            }
            Constructor::PredicateNotEq => construct_compare_predicate(
                constructor,
                RuntimeAgentCompareOp::NotEq,
                &mut operands,
            )?,
            Constructor::PredicateGreater => construct_compare_predicate(
                constructor,
                RuntimeAgentCompareOp::Greater,
                &mut operands,
            )?,
            Constructor::PredicateGreaterOrEqual => construct_compare_predicate(
                constructor,
                RuntimeAgentCompareOp::GreaterOrEqual,
                &mut operands,
            )?,
            Constructor::PredicateLess => construct_compare_predicate(
                constructor,
                RuntimeAgentCompareOp::Less,
                &mut operands,
            )?,
            Constructor::PredicateLessOrEqual => construct_compare_predicate(
                constructor,
                RuntimeAgentCompareOp::LessOrEqual,
                &mut operands,
            )?,
            Constructor::ViewportPoint => construct_viewport_point(constructor, &mut operands)?,
        })
    }

    #[must_use]
    pub const fn operational_type(&self) -> RuntimeAgentOperationalType {
        match self {
            Self::ActionTarget(_) => RuntimeAgentOperationalType::ActionTarget,
            Self::CaptureTarget(_) => RuntimeAgentOperationalType::CaptureTarget,
            Self::DebugStatePath(_) => RuntimeAgentOperationalType::DebugStatePath,
            Self::ObservationFieldPath(_) => RuntimeAgentOperationalType::ObservationFieldPath,
            Self::Probe(_) => RuntimeAgentOperationalType::Probe,
            Self::Diagnostics => RuntimeAgentOperationalType::Diagnostics,
            Self::Predicate(_) => RuntimeAgentOperationalType::Predicate,
            Self::ViewportPoint { .. } => RuntimeAgentOperationalType::ViewportPoint,
            Self::BinaryData(_) => RuntimeAgentOperationalType::BinaryData,
            Self::DataShape(_) => RuntimeAgentOperationalType::DataShape,
        }
    }

    #[must_use]
    pub fn project_typed_field(&self, field: RuntimeAgentField) -> Option<RuntimeValue> {
        match (self, field) {
            (Self::ActionTarget(target), RuntimeAgentField::ActionId) => {
                Some(RuntimeValue::String(target.id().as_str().to_owned()))
            }
            (Self::ActionTarget(target), RuntimeAgentField::ActionTarget) => {
                Some(RuntimeValue::String(target.target().as_str().to_owned()))
            }
            (Self::ActionTarget(target), RuntimeAgentField::ActionName) => {
                Some(RuntimeValue::String(target.action().as_label().to_owned()))
            }
            (Self::ActionTarget(target), RuntimeAgentField::ActionKind) => Some(
                RuntimeValue::String(target.dispatch().as_label().to_owned()),
            ),
            (Self::ActionTarget(target), RuntimeAgentField::ActionEnabled) => {
                Some(RuntimeValue::Bool(target.enabled()))
            }
            (Self::ViewportPoint { x, .. }, RuntimeAgentField::ViewportX) => {
                Some(RuntimeValue::u32(*x))
            }
            (Self::ViewportPoint { y, .. }, RuntimeAgentField::ViewportY) => {
                Some(RuntimeValue::u32(*y))
            }
            _ => None,
        }
    }

    pub(crate) fn project_field_label(&self, field: &str) -> Option<RuntimeValue> {
        let field = match (self.operational_type(), field) {
            (RuntimeAgentOperationalType::ActionTarget, "id") => RuntimeAgentField::ActionId,
            (RuntimeAgentOperationalType::ActionTarget, "target") => {
                RuntimeAgentField::ActionTarget
            }
            (RuntimeAgentOperationalType::ActionTarget, "action") => RuntimeAgentField::ActionName,
            (RuntimeAgentOperationalType::ActionTarget, "kind") => RuntimeAgentField::ActionKind,
            (RuntimeAgentOperationalType::ActionTarget, "enabled") => {
                RuntimeAgentField::ActionEnabled
            }
            (RuntimeAgentOperationalType::ViewportPoint, "x") => RuntimeAgentField::ViewportX,
            (RuntimeAgentOperationalType::ViewportPoint, "y") => RuntimeAgentField::ViewportY,
            _ => return None,
        };
        self.project_typed_field(field)
    }

    #[must_use]
    pub fn label(&self) -> &'static str {
        super::RuntimeAgentView::Live(self).label()
    }

    pub(crate) fn ownership(&self) -> RuntimeValueOwnership {
        match self {
            Self::Predicate(predicate) => predicate_ownership(predicate),
            _ => RuntimeValueOwnership::Unrestricted,
        }
    }

    pub(crate) fn structural_nesting_depth(&self) -> usize {
        match self {
            Self::Predicate(predicate) => predicate_structural_depth(predicate),
            _ => 0,
        }
    }

    /// Returns every general runtime value embedded by this Agent value and
    /// its structural depth relative to the Agent value.
    #[must_use]
    pub fn nested_runtime_values_with_depth(&self) -> Vec<(usize, &RuntimeValue)> {
        let mut values = Vec::new();
        if let Self::Predicate(predicate) = self {
            collect_predicate_values(predicate, 0, &mut values);
        }
        values
    }

    /// Returns every text-bearing identity or path owned by this Agent value.
    #[must_use]
    pub fn text_values(&self) -> Vec<&str> {
        let mut strings = Vec::new();
        match self {
            Self::ActionTarget(target) => {
                strings.push(target.id().as_str());
                strings.push(target.target().as_str());
            }
            Self::CaptureTarget(RuntimeAgentCaptureTarget::Viewport)
            | Self::Diagnostics
            | Self::DataShape(_)
            | Self::ViewportPoint { .. } => {}
            Self::CaptureTarget(
                RuntimeAgentCaptureTarget::Layer { target }
                | RuntimeAgentCaptureTarget::Object { target },
            ) => strings.push(target.as_str()),
            Self::DebugStatePath(path) | Self::ObservationFieldPath(path) => {
                strings.push(path.as_str());
            }
            Self::Probe(probe) => collect_probe_strings(probe, &mut strings),
            Self::Predicate(predicate) => collect_predicate_strings(predicate, &mut strings),
            Self::BinaryData(data) => strings.push(data),
        }
        strings
    }

    pub(crate) fn predicate_collection_lengths(&self) -> Vec<usize> {
        let mut lengths = Vec::new();
        if let Self::Predicate(predicate) = self {
            collect_predicate_collection_lengths(predicate, &mut lengths);
        }
        lengths
    }

    pub(crate) fn additional_structural_node_count(&self) -> usize {
        match self {
            Self::Predicate(predicate) => predicate_node_count(predicate).saturating_sub(1),
            _ => 0,
        }
    }
}

fn predicate_ownership(predicate: &RuntimeAgentPredicate) -> RuntimeValueOwnership {
    match predicate {
        RuntimeAgentPredicate::Compare { value, .. } => value.ownership(),
        RuntimeAgentPredicate::All { predicates } | RuntimeAgentPredicate::Any { predicates } => {
            predicates.iter().fold(
                RuntimeValueOwnership::Unrestricted,
                |ownership, predicate| ownership.join(predicate_ownership(predicate)),
            )
        }
        RuntimeAgentPredicate::Not { predicate } => predicate_ownership(predicate),
        RuntimeAgentPredicate::Exists { .. }
        | RuntimeAgentPredicate::ActionEnabled { .. }
        | RuntimeAgentPredicate::DiagnosticsHasError => RuntimeValueOwnership::Unrestricted,
    }
}

fn predicate_structural_depth(predicate: &RuntimeAgentPredicate) -> usize {
    match predicate {
        RuntimeAgentPredicate::All { predicates } | RuntimeAgentPredicate::Any { predicates } => {
            predicates
                .iter()
                .map(predicate_structural_depth)
                .max()
                .unwrap_or(0)
                .saturating_add(1)
        }
        RuntimeAgentPredicate::Not { predicate } => {
            predicate_structural_depth(predicate).saturating_add(1)
        }
        RuntimeAgentPredicate::Compare { .. }
        | RuntimeAgentPredicate::Exists { .. }
        | RuntimeAgentPredicate::ActionEnabled { .. }
        | RuntimeAgentPredicate::DiagnosticsHasError => 0,
    }
}

fn collect_predicate_values<'a>(
    predicate: &'a RuntimeAgentPredicate,
    predicate_depth: usize,
    values: &mut Vec<(usize, &'a RuntimeValue)>,
) {
    match predicate {
        RuntimeAgentPredicate::Compare { value, .. } => {
            values.push((predicate_depth.saturating_add(1), value));
        }
        RuntimeAgentPredicate::All { predicates } | RuntimeAgentPredicate::Any { predicates } => {
            for predicate in predicates {
                collect_predicate_values(predicate, predicate_depth.saturating_add(1), values);
            }
        }
        RuntimeAgentPredicate::Not { predicate } => {
            collect_predicate_values(predicate, predicate_depth.saturating_add(1), values);
        }
        RuntimeAgentPredicate::Exists { .. }
        | RuntimeAgentPredicate::ActionEnabled { .. }
        | RuntimeAgentPredicate::DiagnosticsHasError => {}
    }
}

fn collect_probe_strings<'a>(probe: &'a RuntimeAgentProbe, strings: &mut Vec<&'a str>) {
    match probe {
        RuntimeAgentProbe::Signal { target } | RuntimeAgentProbe::Metric { target } => {
            strings.push(target.as_str());
        }
        RuntimeAgentProbe::StatePath { path } | RuntimeAgentProbe::ObservationField { path } => {
            strings.push(path.as_str());
        }
    }
}

fn collect_predicate_strings<'a>(predicate: &'a RuntimeAgentPredicate, strings: &mut Vec<&'a str>) {
    match predicate {
        RuntimeAgentPredicate::Compare { probe, .. } | RuntimeAgentPredicate::Exists { probe } => {
            collect_probe_strings(probe, strings);
        }
        RuntimeAgentPredicate::ActionEnabled { target } => strings.push(target.as_str()),
        RuntimeAgentPredicate::All { predicates } | RuntimeAgentPredicate::Any { predicates } => {
            for predicate in predicates {
                collect_predicate_strings(predicate, strings);
            }
        }
        RuntimeAgentPredicate::Not { predicate } => {
            collect_predicate_strings(predicate, strings);
        }
        RuntimeAgentPredicate::DiagnosticsHasError => {}
    }
}

fn collect_predicate_collection_lengths(
    predicate: &RuntimeAgentPredicate,
    lengths: &mut Vec<usize>,
) {
    match predicate {
        RuntimeAgentPredicate::All { predicates } | RuntimeAgentPredicate::Any { predicates } => {
            lengths.push(predicates.len());
            for predicate in predicates {
                collect_predicate_collection_lengths(predicate, lengths);
            }
        }
        RuntimeAgentPredicate::Not { predicate } => {
            collect_predicate_collection_lengths(predicate, lengths);
        }
        RuntimeAgentPredicate::Compare { .. }
        | RuntimeAgentPredicate::Exists { .. }
        | RuntimeAgentPredicate::ActionEnabled { .. }
        | RuntimeAgentPredicate::DiagnosticsHasError => {}
    }
}

fn predicate_node_count(predicate: &RuntimeAgentPredicate) -> usize {
    match predicate {
        RuntimeAgentPredicate::All { predicates } | RuntimeAgentPredicate::Any { predicates } => {
            predicates.iter().fold(1_usize, |nodes, predicate| {
                nodes.saturating_add(predicate_node_count(predicate))
            })
        }
        RuntimeAgentPredicate::Not { predicate } => {
            1_usize.saturating_add(predicate_node_count(predicate))
        }
        RuntimeAgentPredicate::Compare { .. }
        | RuntimeAgentPredicate::Exists { .. }
        | RuntimeAgentPredicate::ActionEnabled { .. }
        | RuntimeAgentPredicate::DiagnosticsHasError => 1,
    }
}

fn next(
    operands: &mut impl Iterator<Item = RuntimeValue>,
    constructor: RuntimeAgentConstructor,
) -> Result<RuntimeValue, RuntimeAgentConstructionError> {
    operands
        .next()
        .ok_or(RuntimeAgentConstructionError::InvalidOperandCount {
            constructor,
            actual: 0,
        })
}

fn target_operand(
    constructor: RuntimeAgentConstructor,
    value: RuntimeValue,
) -> Result<RuntimeCommandTargetId, RuntimeAgentConstructionError> {
    let value = match value {
        RuntimeValue::String(value) => value,
        RuntimeValue::EntityRef(value) => value.runtime_label(),
        value => return invalid_operand(constructor, "string or entity target", &value),
    };
    RuntimeCommandTargetId::try_new(value)
        .map_err(|error| RuntimeAgentConstructionError::InvalidTarget(error.to_string()))
}

fn path_operand(
    constructor: RuntimeAgentConstructor,
    value: RuntimeValue,
) -> Result<RuntimeAgentPath, RuntimeAgentConstructionError> {
    match value {
        RuntimeValue::String(value) => RuntimeAgentPath::try_new(value),
        value => invalid_operand(constructor, "string path", &value),
    }
}

fn debug_path_operand(
    constructor: RuntimeAgentConstructor,
    value: RuntimeValue,
) -> Result<RuntimeAgentPath, RuntimeAgentConstructionError> {
    match value {
        RuntimeValue::Agent(RuntimeAgentValue::DebugStatePath(path)) => Ok(path),
        value => invalid_operand(constructor, "DebugStatePath", &value),
    }
}

fn observation_path_operand(
    constructor: RuntimeAgentConstructor,
    value: RuntimeValue,
) -> Result<RuntimeAgentPath, RuntimeAgentConstructionError> {
    match value {
        RuntimeValue::Agent(RuntimeAgentValue::ObservationFieldPath(path)) => Ok(path),
        value => invalid_operand(constructor, "ObservationFieldPath", &value),
    }
}

fn probe_operand(
    constructor: RuntimeAgentConstructor,
    value: RuntimeValue,
) -> Result<RuntimeAgentProbe, RuntimeAgentConstructionError> {
    match value {
        RuntimeValue::Agent(RuntimeAgentValue::Probe(probe)) => Ok(probe),
        value => invalid_operand(constructor, "Agent probe", &value),
    }
}

fn action_target_operand(
    constructor: RuntimeAgentConstructor,
    value: RuntimeValue,
) -> Result<RuntimeAgentActionTarget, RuntimeAgentConstructionError> {
    match value {
        RuntimeValue::Agent(RuntimeAgentValue::ActionTarget(target)) => Ok(target),
        value => invalid_operand(constructor, "Agent action target", &value),
    }
}

fn diagnostics_operand(
    constructor: RuntimeAgentConstructor,
    value: RuntimeValue,
) -> Result<(), RuntimeAgentConstructionError> {
    match value {
        RuntimeValue::Agent(RuntimeAgentValue::Diagnostics) => Ok(()),
        value => invalid_operand(constructor, "Agent diagnostics", &value),
    }
}

fn predicate_operand(
    constructor: RuntimeAgentConstructor,
    value: RuntimeValue,
) -> Result<RuntimeAgentPredicate, RuntimeAgentConstructionError> {
    match value {
        RuntimeValue::Agent(RuntimeAgentValue::Predicate(predicate)) => Ok(predicate),
        value => invalid_operand(constructor, "Agent predicate", &value),
    }
}

fn predicate_operands(
    constructor: RuntimeAgentConstructor,
    values: Vec<RuntimeValue>,
) -> Result<AgentPredicateOperands<RuntimeAgentPredicate>, RuntimeAgentConstructionError> {
    let mut predicates = Vec::new();
    for value in values {
        match value {
            RuntimeValue::Seq(values) => {
                for value in values.into_values() {
                    predicates.push(predicate_operand(constructor, value)?);
                }
            }
            RuntimeValue::Tuple(values) => {
                for value in values {
                    predicates.push(predicate_operand(constructor, value)?);
                }
            }
            value => predicates.push(predicate_operand(constructor, value)?),
        }
    }
    AgentPredicateOperands::try_from(predicates).map_err(|error| {
        RuntimeAgentConstructionError::InvalidOperandCount {
            constructor,
            actual: error.actual(),
        }
    })
}

fn construct_choice_action(
    constructor: RuntimeAgentConstructor,
    operands: &mut impl Iterator<Item = RuntimeValue>,
) -> Result<RuntimeAgentValue, RuntimeAgentConstructionError> {
    let target = target_operand(constructor, next(operands, constructor)?)?;
    let id = RuntimeCommandTargetId::try_new(format!("action.select_choice.{}", target.as_str()))
        .map_err(|error| RuntimeAgentConstructionError::InvalidTarget(error.to_string()))?;
    Ok(RuntimeAgentValue::ActionTarget(
        RuntimeAgentActionTarget::new(
            id,
            target,
            RuntimeAgentAction::SelectChoice,
            RuntimeAgentActionDispatch::Semantic,
            true,
        ),
    ))
}

fn construct_action_enabled_predicate(
    constructor: RuntimeAgentConstructor,
    operands: &mut impl Iterator<Item = RuntimeValue>,
) -> Result<RuntimeAgentValue, RuntimeAgentConstructionError> {
    let target = action_target_operand(constructor, next(operands, constructor)?)?;
    Ok(RuntimeAgentValue::Predicate(
        RuntimeAgentPredicate::ActionEnabled {
            target: target.target().clone(),
        },
    ))
}

fn construct_predicate_collection(
    constructor: RuntimeAgentConstructor,
    values: Vec<RuntimeValue>,
) -> Result<RuntimeAgentValue, RuntimeAgentConstructionError> {
    let predicates = predicate_operands(constructor, values)?;
    if constructor == RuntimeAgentConstructor::PredicateAll {
        Ok(RuntimeAgentValue::Predicate(RuntimeAgentPredicate::All {
            predicates,
        }))
    } else {
        Ok(RuntimeAgentValue::Predicate(RuntimeAgentPredicate::Any {
            predicates,
        }))
    }
}

fn construct_compare_predicate(
    constructor: RuntimeAgentConstructor,
    op: RuntimeAgentCompareOp,
    operands: &mut impl Iterator<Item = RuntimeValue>,
) -> Result<RuntimeAgentValue, RuntimeAgentConstructionError> {
    let probe = probe_operand(constructor, next(operands, constructor)?)?;
    let value = next(operands, constructor)?;
    Ok(RuntimeAgentValue::Predicate(
        RuntimeAgentPredicate::Compare {
            probe,
            op,
            value: Box::new(value),
        },
    ))
}

fn construct_viewport_point(
    constructor: RuntimeAgentConstructor,
    operands: &mut impl Iterator<Item = RuntimeValue>,
) -> Result<RuntimeAgentValue, RuntimeAgentConstructionError> {
    let x = next(operands, constructor)?;
    let x = u32_operand(constructor, &x)?;
    let y = next(operands, constructor)?;
    let y = u32_operand(constructor, &y)?;
    Ok(RuntimeAgentValue::ViewportPoint { x, y })
}

fn u32_operand(
    constructor: RuntimeAgentConstructor,
    value: &RuntimeValue,
) -> Result<u32, RuntimeAgentConstructionError> {
    value
        .try_u64()
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| RuntimeAgentConstructionError::InvalidOperand {
            constructor,
            expected: "u32",
            actual: value_kind(value),
        })
}

fn invalid_operand<T>(
    constructor: RuntimeAgentConstructor,
    expected: &'static str,
    value: &RuntimeValue,
) -> Result<T, RuntimeAgentConstructionError> {
    Err(RuntimeAgentConstructionError::InvalidOperand {
        constructor,
        expected,
        actual: value_kind(value),
    })
}

const fn value_kind(value: &RuntimeValue) -> &'static str {
    match value {
        RuntimeValue::Unit => "unit",
        RuntimeValue::Bool(_) => "bool",
        RuntimeValue::Int(_) => "signed integer",
        RuntimeValue::UInt(_) => "unsigned integer",
        RuntimeValue::F32(_) => "f32",
        RuntimeValue::F64(_) => "f64",
        RuntimeValue::MatrixF32(_) => "matrix f32",
        RuntimeValue::MatrixF64(_) => "matrix f64",
        RuntimeValue::TensorF32(_) => "tensor f32",
        RuntimeValue::TensorF64(_) => "tensor f64",
        RuntimeValue::String(_) => "string",
        RuntimeValue::Color(_) => "color",
        RuntimeValue::NeedHandle(_) => "need",
        RuntimeValue::Char(_) => "char",
        RuntimeValue::Duration(_) => "duration",
        RuntimeValue::Progress(_) => "progress",
        RuntimeValue::Range(_) => "range",
        RuntimeValue::Iterator(_) => "iterator",
        RuntimeValue::EntityRef(_) => "entity reference",
        RuntimeValue::Tuple(_) => "tuple",
        RuntimeValue::Seq(_) => "sequence",
        RuntimeValue::Record(_) => "record",
        RuntimeValue::NominalRecord(_) => "nominal record",
        RuntimeValue::Opaque(_) => "opaque",
        RuntimeValue::PresentationResource(_) => "presentation resource",
        RuntimeValue::Reduction(_) => "Reduction",
        RuntimeValue::Agent(_) => "Agent value",
        RuntimeValue::Callable(_) => "function",
        RuntimeValue::Variant(_) => "variant",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pattern::RuntimeCheckedType;

    #[test]
    fn choice_action_materializes_one_typed_action_target() {
        let value = RuntimeAgentValue::try_construct(
            RuntimeAgentConstructor::ChoiceAction,
            vec![RuntimeValue::String("choice.opening.listen".to_owned())],
        )
        .expect("accepted choice identity constructs an action target");
        let RuntimeAgentValue::ActionTarget(target) = value else {
            panic!("choice_action must construct ActionTarget");
        };
        assert_eq!(target.target().as_str(), "choice.opening.listen");
        assert_eq!(
            target.id().as_str(),
            "action.select_choice.choice.opening.listen"
        );
        assert_eq!(target.action(), RuntimeAgentAction::SelectChoice);
        assert_eq!(target.dispatch(), RuntimeAgentActionDispatch::Semantic);
        assert!(target.enabled());
    }

    #[test]
    fn agent_constructor_rejects_generic_record_fallback() {
        let raw_probe = RuntimeValue::try_record(vec![(
            "kind".to_owned(),
            RuntimeValue::String("signal".to_owned()),
        )])
        .expect("test record is structurally valid");
        assert!(matches!(
            RuntimeAgentValue::try_construct(
                RuntimeAgentConstructor::PredicateExists,
                vec![raw_probe]
            ),
            Err(RuntimeAgentConstructionError::InvalidOperand { .. })
        ));
    }

    #[test]
    fn predicate_collection_constructors_reject_empty_all_and_any() {
        assert!(matches!(
            RuntimeAgentPredicate::try_all(Vec::new()),
            Err(RuntimeAgentConstructionError::InvalidOperandCount {
                constructor: RuntimeAgentConstructor::PredicateAll,
                actual: 0,
            })
        ));
        assert!(matches!(
            RuntimeAgentPredicate::try_any(Vec::new()),
            Err(RuntimeAgentConstructionError::InvalidOperandCount {
                constructor: RuntimeAgentConstructor::PredicateAny,
                actual: 0,
            })
        ));
    }

    #[test]
    fn predicate_operand_carrier_rejects_empty_vectors() {
        assert!(AgentPredicateOperands::<RuntimeAgentPredicate>::try_from(Vec::new()).is_err());
        assert!(AgentPredicateOperands::<RuntimeAgentPredicateExpr>::try_from(Vec::new()).is_err());
    }

    #[test]
    fn predicate_expression_constructors_reject_empty_all_and_any() {
        for constructor in [
            RuntimeAgentConstructor::PredicateAll,
            RuntimeAgentConstructor::PredicateAny,
        ] {
            assert!(matches!(
                RuntimeAgentExpr::try_from_admitted_constructor(constructor, None, Vec::new()),
                Err(RuntimeAgentConstructionError::InvalidOperandCount {
                    constructor: actual,
                    actual: 0,
                }) if actual == constructor
            ));
        }
    }

    #[test]
    fn runtime_predicate_json_rejects_empty_all_and_any_collections() {
        for value in [
            serde_json::json!({ "All": { "predicates": [] } }),
            serde_json::json!({ "Any": { "predicates": [] } }),
        ] {
            assert!(serde_json::from_value::<RuntimeAgentPredicate>(value).is_err());
        }
        assert!(
            serde_json::from_value::<RuntimeValue>(serde_json::json!({
                "Agent": {
                    "Predicate": {
                        "Any": { "predicates": [] },
                    },
                },
            }))
            .is_err()
        );
    }

    #[test]
    fn runtime_predicate_json_rejects_nested_empty_collections() {
        let value = serde_json::json!({
            "All": {
                "predicates": [{
                    "Any": {
                        "predicates": [],
                    },
                }],
            },
        });
        assert!(serde_json::from_value::<RuntimeAgentPredicate>(value).is_err());
    }

    #[test]
    fn recursive_predicate_depth_participates_in_runtime_value_nesting() {
        let mut predicate = RuntimeAgentPredicate::DiagnosticsHasError;
        for _ in 0..65 {
            predicate = RuntimeAgentPredicate::Not {
                predicate: Box::new(predicate),
            };
        }
        let value = RuntimeValue::Agent(RuntimeAgentValue::Predicate(predicate));
        assert!(value.validate_nesting_depth(64).is_err());
    }

    #[test]
    fn protocol_field_coordinates_own_their_label_and_runtime_family() {
        let field = RuntimeAgentField::ProjectGraphNeighborhoodSymbols;
        assert_eq!(field.as_label(), "symbols");
        assert_eq!(
            field.owner(),
            RuntimeAgentFieldOwner::Agent(RuntimeAgentOperationalType::ProjectGraphNeighborhood)
        );
        assert_eq!(
            field.result(),
            RuntimeAgentFieldResult::Required(RuntimeAgentFieldValue::VecAgent(
                RuntimeAgentOperationalType::ProjectGraphSymbol
            ))
        );
        assert!(field.permits_protocol_record());
        assert!(!RuntimeAgentField::ActionId.permits_protocol_record());
        assert!(!RuntimeAgentField::ViewportX.permits_protocol_record());
        assert_eq!(
            RuntimeAgentField::ObservedObjectParentId.result(),
            RuntimeAgentFieldResult::Optional(RuntimeAgentFieldValue::String)
        );
        assert_eq!(
            RuntimeAgentField::ProjectGraphSymbolFlowControl.result(),
            RuntimeAgentFieldResult::Optional(RuntimeAgentFieldValue::Agent(
                RuntimeAgentOperationalType::ProjectFlowControlSummary
            ))
        );
    }

    #[test]
    fn checked_agent_type_accepts_only_its_owned_runtime_carriers() {
        let protocol_record = RuntimeValue::try_record(vec![(
            "uri".to_owned(),
            RuntimeValue::String("agent://capture/fixture".to_owned()),
        )])
        .expect("fixture protocol record is valid");
        assert!(
            RuntimeCheckedType::Agent(crate::plan::RuntimeAgentTypeProjection::CaptureReference)
                .accepts_value(&protocol_record)
        );
        assert!(
            !RuntimeCheckedType::Agent(crate::plan::RuntimeAgentTypeProjection::ActionTarget)
                .accepts_value(&protocol_record)
        );

        let viewport = RuntimeValue::Agent(RuntimeAgentValue::ViewportPoint { x: 10, y: 20 });
        assert!(
            RuntimeCheckedType::Agent(crate::plan::RuntimeAgentTypeProjection::ViewportPoint)
                .accepts_value(&viewport)
        );
        assert!(
            !RuntimeCheckedType::Agent(crate::plan::RuntimeAgentTypeProjection::Observation)
                .accepts_value(&viewport)
        );
    }

    #[test]
    fn protocol_field_wire_label_requires_the_exact_owner() {
        assert_eq!(
            RuntimeAgentField::from_owner_label(
                RuntimeAgentOperationalType::CaptureReference,
                "uri"
            ),
            Some(RuntimeAgentField::CaptureReferenceUri)
        );
        assert_eq!(
            RuntimeAgentField::from_owner_label(RuntimeAgentOperationalType::Observation, "uri"),
            None
        );
        assert_eq!(
            RuntimeAgentField::from_owner_label(
                RuntimeAgentOperationalType::ProjectGraphSymbol,
                "has_flow_control"
            ),
            None
        );
    }
}
