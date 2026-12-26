//! Deterministic execution state for bundle-authored View programs.
//!
//! A View definition may be mounted by more than one presentation handle and
//! may recursively mount child definitions. This module owns those occurrence
//! identities, persistent typed value slots, activation-relative logical time,
//! exact save state, and renderer-neutral frame output.

mod axis_seed;
mod catalog;
mod evaluator;
mod handler;
mod owner;
#[cfg(test)]
mod owner_tests;
mod part;
mod replacement;
mod roots;
pub use roots::BundleViewRootInput;
mod snapshot;
pub(crate) use snapshot::BundleViewRuntimeSaveSnapshot;
mod retained_publication;
mod style_scope;
mod value;

use crate::dialogue::{BundlePresentationInput, DialogueViewInput, DialogueViewState};
use crate::presentation_handles::PresentationHandleRecord;
use arcweft_bundle::container::BundleDigest;
use arcweft_bundle::resource_codec::view::{
    DialogueViewContractError, ValidatedViewProduct, ViewObserveClassification,
    ViewProductValidationLimits, ViewProgramAdmissionError, ViewProgramInstruction,
    ViewScrollPolicy, ViewTextSelectionPolicy, ViewTextSourceKind,
};
use arcweft_bundle::resource_codec::{
    ViewDefinitionResource, ViewRuntimeControlVisualStyle, ViewTextBlockBounds, ViewTextResource,
};
use arcweft_core::{
    awbc::product_step::AwbcProductProgram,
    awbc::schema::AwbcProgram,
    value::{
        AwbcRuntimeValueSnapshot, RuntimeBinding, RuntimeDialogueActionValue,
        RuntimeDialogueAdvanceAction, RuntimeValue,
    },
};
use arcweft_id::PublicId;
use arcweft_id::presentation::PresentationHandleId;
use arcweft_id::view::ViewId;
use arcweft_presentation::fx::{
    FiniteF32Error, FxGraphChildPath, FxInstanceIdentity, FxLogicalTime, FxRuntimeType,
};
use arcweft_presentation::input::InteractionTarget;
use arcweft_text_model::{LineDisplayFrame, RichTextDocument};
use arcweft_view::{
    EventKind, ViewHandlerProgramId, ViewHandlerRouteId, ViewMountAllocationError,
    ViewMountAllocator, ViewMountId, ViewMountSnapshot, ViewMountState, ViewPartName,
    ViewProgramId, ViewRegistry, ViewRegistryError, ViewRegistryId, ViewStyleProgram,
    ViewValueEvaluationError, ViewValueInventoryError, ViewValueProgramInventory,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use thiserror::Error;

pub use axis_seed::{
    BundleViewAxisSeedError, BundleViewAxisSeedRegistrySnapshot, BundleViewAxisSeedUpdate,
    BundleViewAxisSeedUpdateOutcome, BundleViewMountedAxisSeedSnapshot,
    BundleViewPendingAxisSeedSnapshot,
};
pub use catalog::{ViewProgramCatalog, ViewProgramCatalogError};
pub use owner::{AcceptedViewProgramGeneration, SavedViewOwner, ViewOwnerEvidence, ViewSaveError};
pub use replacement::{
    PreparedViewProgramReplacement, ViewMountReconcileError, ViewProgramInvalidation,
    ViewProgramReplacementError, ViewProgramReplacementOutcome,
};

pub use style_scope::{
    BundleViewStyleNode, BundleViewStyleNodeId, BundleViewStyleNodeKind, ViewStyleScopeError,
};
pub use value::BundleViewValueConversionError;

const MAX_VIEW_INSTANCE_PATH_DEPTH: usize = 63;

/// Stable structural path of one mounted definition below a presentation handle.
#[derive(Clone, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct BundleViewInstancePath(Vec<BundleViewInstancePathSegment>);

/// One authored structural identity component in a mounted View graph.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BundleViewInstancePathSegment {
    Call {
        site: arcweft_view::ViewEvaluationSiteId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        authored_key: Option<u64>,
    },
    Repeat {
        site: arcweft_view::ViewEvaluationSiteId,
        key: arcweft_view::ViewRepeatKey,
    },
}

/// Machine-readable category for one non-fatal View frame failure.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BundleViewDiagnosticCode {
    MissingDefinition,
    MissingInput,
    InputType,
    InvalidValueProgram,
    EvaluationBudgetExceeded,
    InvalidControlFlow,
    RepeatLimitExceeded,
    DuplicateRepeatKey,
    RecursionLimitExceeded,
    MissingTextSource,
    UnsupportedTextValue,
    InvalidFxApplication,
    MissingLocalizedText,
    MissingRichTextDocument,
    MissingDisplayFrame,
    InvalidDisplayStage,
    MissingDialogueInput,
    InvalidDialogueViewOwner,
    InvalidHandler,
}

impl BundleViewDiagnosticCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingDefinition => "VIEW001_MISSING_DEFINITION",
            Self::MissingInput => "VIEW002_MISSING_INPUT",
            Self::InputType => "VIEW003_INPUT_TYPE",
            Self::InvalidValueProgram => "VIEW004_INVALID_VALUE_PROGRAM",
            Self::EvaluationBudgetExceeded => "VIEW005_EVALUATION_BUDGET_EXCEEDED",
            Self::InvalidControlFlow => "VIEW006_INVALID_CONTROL_FLOW",
            Self::RepeatLimitExceeded => "VIEW007_REPEAT_LIMIT_EXCEEDED",
            Self::DuplicateRepeatKey => "VIEW008_DUPLICATE_REPEAT_KEY",
            Self::RecursionLimitExceeded => "VIEW009_RECURSION_LIMIT_EXCEEDED",
            Self::MissingTextSource => "VIEW010_MISSING_TEXT_SOURCE",
            Self::UnsupportedTextValue => "VIEW011_UNSUPPORTED_TEXT_VALUE",
            Self::InvalidFxApplication => "VIEW013_INVALID_FX_APPLICATION",
            Self::MissingLocalizedText => "VIEW014_MISSING_LOCALIZED_TEXT",
            Self::MissingRichTextDocument => "VIEW015_MISSING_RICH_TEXT_DOCUMENT",
            Self::MissingDisplayFrame => "VIEW016_MISSING_DISPLAY_FRAME",
            Self::InvalidDisplayStage => "VIEW017_INVALID_DISPLAY_STAGE",
            Self::MissingDialogueInput => "VIEW018_MISSING_DIALOGUE_INPUT",
            Self::InvalidDialogueViewOwner => "VIEW019_INVALID_DIALOGUE_VIEW_OWNER",
            Self::InvalidHandler => "VIEW020_INVALID_HANDLER",
        }
    }
}

/// Structured cause of a failed View evaluation when available.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BundleViewDiagnosticCause {
    Expression {
        program: arcweft_id::runtime_program::RuntimePureProgramId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trap: Option<arcweft_core::awbc::schema::AwbcTrapCode>,
    },
    InputBudget {
        budget: String,
    },
    StyleScope {
        reason: ViewStyleScopeError,
    },
}

/// Typed diagnostic shared by native, Web, headless, and observation adapters.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BundleViewDiagnostic {
    pub code: BundleViewDiagnosticCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<PresentationHandleId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount: Option<ViewMountId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction: Option<u32>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<BundleViewDiagnosticCause>,
}

impl BundleViewDiagnostic {
    fn invalid_dialogue_view_owner(error: &BundleViewRuntimeError) -> Self {
        Self {
            code: BundleViewDiagnosticCode::InvalidDialogueViewOwner,
            handle: None,
            mount: None,
            view: error
                .dialogue_view_definition()
                .map(|definition| definition.as_str().to_owned()),
            instruction: None,
            message: error.to_string(),
            cause: None,
        }
    }
}

impl fmt::Display for BundleViewDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

/// Typed text payload retained until the shared text-preparation boundary.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BundleViewTextValue<F = LineDisplayFrame> {
    Plain {
        value: String,
    },
    Localized {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        locale: Option<String>,
        document: Box<RichTextDocument>,
    },
    RichTextDocument {
        document: Box<RichTextDocument>,
    },
    /// Character display name retaining the same resolved frame provenance as content.
    CharacterDisplayName {
        frame: Box<F>,
    },
    DisplayFrame {
        frame: Box<F>,
        stage_index: u32,
    },
}

impl<F> BundleViewTextValue<F> {
    /// Style target issued from the actual resolved text payload, without reading source labels.
    pub const fn style_target_kind(&self) -> arcweft_view::ViewStyleTargetKind {
        match self {
            Self::Plain { .. } | Self::CharacterDisplayName { .. } => {
                arcweft_view::ViewStyleTargetKind::Text
            }
            Self::Localized { .. } | Self::RichTextDocument { .. } | Self::DisplayFrame { .. } => {
                arcweft_view::ViewStyleTargetKind::RichText
            }
        }
    }
}

/// One authored text target retained with its typed layout and style contract.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BundleViewTextTarget {
    pub public_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub containing_scroll_region: Option<String>,
    pub bounds: ViewTextBlockBounds,
    #[serde(default)]
    pub selection_policy: ViewTextSelectionPolicy,
    #[serde(
        default,
        skip_serializing_if = "ViewRuntimeControlVisualStyle::is_default"
    )]
    pub style: ViewRuntimeControlVisualStyle,
}

/// Frame-local address of one evaluated text output within its owning mount.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct BundleViewTextOutputIndex(u32);

impl BundleViewTextOutputIndex {
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Binding from an evaluated text value to its exact producing instruction.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BundleViewTextOrigin {
    Block {
        node: BundleViewStyleNodeId,
        target: BundleViewTextTarget,
    },
    SemanticLabel {
        instruction: BundleViewStyleNodeId,
    },
}

/// One active text value in a concrete mounted occurrence.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleViewTextOutput<F = LineDisplayFrame> {
    pub source_id: String,
    pub origin: BundleViewTextOrigin,
    pub value: BundleViewTextValue<F>,
    #[serde(default)]
    pub classification: ViewObserveClassification,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

impl<F> BundleViewTextOutput<F> {
    /// Provides the block only to its exact evaluated node.
    pub fn block_for(&self, node: &BundleViewStyleNode) -> Option<&BundleViewTextTarget> {
        match &self.origin {
            BundleViewTextOrigin::Block {
                node: owner,
                target,
            } if owner.matches_node(node) => Some(target),
            _ => None,
        }
    }
}

/// One evaluated named Fx argument.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BundleViewFxArgument {
    pub parameter: arcweft_presentation::fx::FxDefinitionParameterIndex,
    pub value: arcweft_presentation::fx::FxDefinitionArgumentValue,
}

/// One active View-side Fx application ready for shared Fx reconciliation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BundleViewFxApplication {
    pub identity: FxInstanceIdentity,
    pub parameter_layout: arcweft_presentation::fx::FxDefinitionParameterLayoutDigest,
    pub target: String,
    pub arguments: Vec<BundleViewFxArgument>,
    pub child_path: FxGraphChildPath,
}

/// One per-mount View paint operation in exact evaluator order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BundleViewPaintItem {
    Surface { node: BundleViewStyleNodeId },
    Text { output: BundleViewTextOutputIndex },
    Image { target: String },
    Mount { mount: ViewMountId },
}

/// Renderer-neutral output of one concrete View definition occurrence.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BundleViewMountOutput<F = LineDisplayFrame> {
    pub handle: PresentationHandleId,
    pub mount: ViewMountId,
    pub view: ViewId,
    pub path: BundleViewInstancePath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_axis_seed: Option<arcweft_view::ViewInheritedBoxAxes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<DialogueViewState>,
    pub active_targets: Vec<String>,
    pub active_images: Vec<String>,
    pub action_buttons: Vec<BundleViewActionButtonOutput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_inputs: Vec<arcweft_bundle::resource_codec::ViewRuntimeTextControl>,
    pub paint: Vec<BundleViewPaintItem>,
    pub text: Vec<BundleViewTextOutput<F>>,
    pub fx: Vec<BundleViewFxApplication>,
    /// Typed event routes published only after all mount handlers seal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<BundleViewEventBinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub style_nodes: Vec<BundleViewStyleNode>,
}

/// Evaluated button value and its retained node. Event leases live in the mount's event bindings.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleViewActionButtonOutput {
    pub node: BundleViewStyleNodeId,
    pub value: arcweft_bundle::resource_codec::ViewRuntimeActionButton,
}

impl BundleViewActionButtonOutput {
    fn new(
        node: BundleViewStyleNodeId,
        mut value: arcweft_bundle::resource_codec::ViewRuntimeActionButton,
        target: &str,
    ) -> Self {
        value.public_id = target.to_owned();
        value.target = target.to_owned();
        Self { node, value }
    }
}

/// Exact retained node/event route for one sealed mount-time handler token.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub struct BundleViewEventBinding {
    route: ViewHandlerRouteId,
    target: InteractionTarget,
    mount: ViewMountId,
    path: BundleViewInstancePath,
    instruction: u32,
    event: EventKind,
    program: ViewHandlerProgramId,
}

impl BundleViewEventBinding {
    #[must_use]
    pub const fn route(&self) -> ViewHandlerRouteId {
        self.route
    }

    #[must_use]
    pub const fn target(&self) -> &InteractionTarget {
        &self.target
    }

    #[must_use]
    pub const fn mount(&self) -> ViewMountId {
        self.mount
    }

    #[must_use]
    pub const fn path(&self) -> &BundleViewInstancePath {
        &self.path
    }

    #[must_use]
    pub const fn instruction(&self) -> u32 {
        self.instruction
    }

    #[must_use]
    pub const fn event(&self) -> EventKind {
        self.event
    }

    #[must_use]
    pub const fn program(&self) -> ViewHandlerProgramId {
        self.program
    }

    /// Projects this accepted route into the retained fragment event algebra.
    #[must_use]
    pub const fn retained_binding(&self) -> arcweft_view::EventBinding {
        arcweft_view::EventBinding::new(self.event, self.route)
    }
}

/// Fail-closed event-token routing error.
#[derive(Clone, Debug, Error, PartialEq)]
pub enum BundleViewEventDispatchError {
    #[error("View event binding is not active in the latest successful frame")]
    UnknownBinding,
    #[error("routed View handler invocation does not match the active binding")]
    InvocationMismatch,
    #[error("sealed DialogueAction token is invalid: {message}")]
    InvalidDialogueAction { message: String },
    #[error("View handler execution failed: {source}")]
    ProgramExecution {
        source: arcweft_core::pure::RuntimeProgramExecutionError,
    },
    #[error("View handler state input {input} violates type {expected:?}")]
    InvalidStateInput {
        input: usize,
        expected: arcweft_id::RuntimeSemanticTypeId,
    },
    #[error("View handler result violates type {expected:?}")]
    InvalidStateResult {
        expected: arcweft_id::RuntimeSemanticTypeId,
    },
    #[error("View handler state field {field:?} at {path:?} is no longer live")]
    MissingStateField {
        path: BundleViewInstancePath,
        field: arcweft_view::ViewStateFieldId,
    },
    #[error("View handler seal revision cursor is exhausted")]
    HandlerRevisionExhausted,
    #[error("text-control write-back does not match its active retained input seal")]
    InvalidTextInput,
    #[error("a named Action handler requires its live execution session")]
    ActionContextRequired,
    #[error("View Action publication failed: {source}")]
    ActionEmission {
        source: arcweft_core::executor::RuntimeActionEmissionError,
    },
}

/// Public owner and part identity projected from an accepted exported-part boundary.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BundleViewExportedPartEvidence {
    /// Stable public owner of the exported part.
    pub owner: ViewOwnerEvidence,
    /// Public part capability name; the owner-local implementation name is omitted.
    pub part: ViewPartName,
}

impl<F> BundleViewMountOutput<F> {
    /// Retained surface producers in evaluator order.
    pub fn surface_nodes(&self) -> impl Iterator<Item = &BundleViewStyleNode> {
        self.style_nodes
            .iter()
            .filter(|node| node.kind.paints_surface())
    }

    /// The live activation lease for this exact retained node.
    pub fn activation_binding(
        &self,
        node: &BundleViewStyleNodeId,
    ) -> Option<&BundleViewEventBinding> {
        self.events.iter().find(|binding| {
            binding.mount() == self.mount
                && binding.event() == EventKind::Activate
                && binding.path() == &node.path
                && binding.instruction() == node.instruction
        })
    }

    pub fn text_output(
        &self,
        output: BundleViewTextOutputIndex,
    ) -> Option<&BundleViewTextOutput<F>> {
        self.text.get(output.index())
    }

    /// Qualifies one authored resource identity for this concrete mount occurrence.
    #[must_use]
    pub fn scoped_id(&self, authored: &str) -> String {
        mount_scoped_id(self.mount, authored)
    }

    /// Projects exported-part evidence without exposing local or dense identities.
    pub fn exported_part_evidence(
        &self,
    ) -> impl Iterator<Item = BundleViewExportedPartEvidence> + '_ {
        self.style_nodes.iter().filter_map(|node| {
            node.exported_part
                .as_ref()
                .map(|part| BundleViewExportedPartEvidence {
                    owner: ViewOwnerEvidence::Public {
                        view: self.view.clone(),
                    },
                    part: part.clone(),
                })
        })
    }
}

fn mount_scoped_id(mount: ViewMountId, authored: &str) -> String {
    format!("view_mount_{}.{}", mount.get(), authored)
}

fn mount_scoped_interaction_target(
    mount: ViewMountId,
    authored: &str,
) -> Result<InteractionTarget, arcweft_id::IdError> {
    PublicId::try_new_engine_owned(mount_scoped_id(mount, authored)).map(InteractionTarget::new)
}

/// Complete result of one deterministic View evaluation frame.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BundleViewFrame<F = LineDisplayFrame> {
    pub mounts: Vec<BundleViewMountOutput<F>>,
    pub diagnostics: Vec<BundleViewDiagnostic>,
}

impl<F> Default for BundleViewFrame<F> {
    fn default() -> Self {
        Self {
            mounts: Vec::new(),
            diagnostics: Vec::new(),
        }
    }
}

impl<F> BundleViewFrame<F> {
    /// Traverses the live Scroll occurrences in deterministic mount and node order.
    pub fn scroll_occurrences(&self) -> impl Iterator<Item = BundleViewScrollOccurrence<'_>> {
        self.mounts.iter().flat_map(|mount| {
            mount
                .style_nodes
                .iter()
                .filter_map(|node| match &node.kind {
                    BundleViewStyleNodeKind::Scroll { target, policy } => {
                        Some(BundleViewScrollOccurrence {
                            node,
                            mount: mount.mount,
                            target,
                            policy: *policy,
                        })
                    }
                    _ => None,
                })
        })
    }

    pub(crate) fn try_map_frames<T, E>(
        self,
        map: &mut impl FnMut(F) -> Result<T, E>,
    ) -> Result<BundleViewFrame<T>, E> {
        Ok(BundleViewFrame {
            mounts: self
                .mounts
                .into_iter()
                .map(|mount| {
                    Ok(BundleViewMountOutput {
                        handle: mount.handle,
                        mount: mount.mount,
                        view: mount.view,
                        path: mount.path,
                        host_axis_seed: mount.host_axis_seed,
                        dialogue: mount.dialogue,
                        active_targets: mount.active_targets,
                        active_images: mount.active_images,
                        action_buttons: mount.action_buttons,
                        text_inputs: mount.text_inputs,
                        paint: mount.paint,
                        fx: mount.fx,
                        events: mount.events,
                        style_nodes: mount.style_nodes,
                        text: mount
                            .text
                            .into_iter()
                            .map(|text| {
                                let value = match text.value {
                                    BundleViewTextValue::Plain { value } => {
                                        BundleViewTextValue::Plain { value }
                                    }
                                    BundleViewTextValue::Localized {
                                        key,
                                        locale,
                                        document,
                                    } => BundleViewTextValue::Localized {
                                        key,
                                        locale,
                                        document,
                                    },
                                    BundleViewTextValue::RichTextDocument { document } => {
                                        BundleViewTextValue::RichTextDocument { document }
                                    }
                                    BundleViewTextValue::CharacterDisplayName { frame } => {
                                        BundleViewTextValue::CharacterDisplayName {
                                            frame: Box::new(map(*frame)?),
                                        }
                                    }
                                    BundleViewTextValue::DisplayFrame { frame, stage_index } => {
                                        BundleViewTextValue::DisplayFrame {
                                            frame: Box::new(map(*frame)?),
                                            stage_index,
                                        }
                                    }
                                };
                                Ok(BundleViewTextOutput {
                                    source_id: text.source_id,
                                    origin: text.origin,
                                    value,
                                    classification: text.classification,
                                    replacement: text.replacement,
                                })
                            })
                            .collect::<Result<_, E>>()?,
                    })
                })
                .collect::<Result<_, E>>()?,
            diagnostics: self.diagnostics,
        })
    }
}

/// Borrowed routing and layout identity for one evaluated Scroll node.
pub struct BundleViewScrollOccurrence<'a> {
    node: &'a BundleViewStyleNode,
    mount: ViewMountId,
    pub target: &'a InteractionTarget,
    pub policy: ViewScrollPolicy,
}

impl BundleViewScrollOccurrence<'_> {
    pub fn style_node_key(&self) -> arcweft_view::style::ViewStyleNodeKey {
        self.node.style_node_key(self.mount)
    }
}

impl<F: Clone> BundleViewFrame<F> {
    /// Removes masked and secret text while preserving structural observation data.
    #[must_use]
    pub fn redacted_for_observation(&self) -> Self {
        let mut redacted = self.clone();
        for mount in &mut redacted.mounts {
            for text in &mut mount.text {
                let replacement = match text.classification {
                    ViewObserveClassification::Public => continue,
                    ViewObserveClassification::AgentMasked => text
                        .replacement
                        .clone()
                        .unwrap_or_else(|| "••••".to_owned()),
                    ViewObserveClassification::Secret => {
                        text.replacement.clone().unwrap_or_default()
                    }
                };
                text.value = BundleViewTextValue::Plain { value: replacement };
            }
        }
        redacted
    }
}

/// In-memory state for the View runtime owned by one bundle session.
/// Session saves project its values through the selected runtime program.
#[derive(Clone, Debug, PartialEq)]
pub struct BundleViewRuntimeSnapshot {
    pub program_id: Option<ViewProgramId>,
    pub logical_time: FxLogicalTime,
    pub next_mount_id: u64,
    pub view_root_bindings: Vec<RuntimeBinding>,
    pub mounts: Vec<BundleViewMountRuntimeSnapshot>,
    pub axis_seeds: BundleViewAxisSeedRegistrySnapshot,
}

/// In-memory state for one root or nested mounted View occurrence.
#[derive(Clone, Debug, PartialEq)]
pub struct BundleViewMountRuntimeSnapshot {
    pub handle: PresentationHandleId,
    pub path: BundleViewInstancePath,
    pub owner: SavedViewOwner,
    pub activation_logical_time: FxLogicalTime,
    pub deterministic_seed: u64,
    pub state: ViewMountSnapshot,
    pub initialized_parameters: Vec<u16>,
    pub initialized_state: Vec<u16>,
    pub runtime_parameters: Vec<RuntimeBinding>,
    pub local_state: Vec<BundleViewStateFieldSnapshot>,
    pub next_handler_seal_revision: u64,
}

/// Exact typed retained value at one structural occurrence of a declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct BundleViewStateFieldSnapshot {
    pub path: BundleViewInstancePath,
    pub field: arcweft_view::ViewStateFieldId,
    pub value_type: arcweft_id::RuntimeSemanticTypeId,
    pub value: RuntimeValue,
}

/// Fatal construction or snapshot restoration failure.
#[derive(Clone, Debug, Error, PartialEq)]
pub enum BundleViewRuntimeError {
    #[error(transparent)]
    Admission(#[from] ViewProgramAdmissionError),
    #[error(transparent)]
    AxisSeed(BundleViewAxisSeedError),
    #[error(transparent)]
    Program(#[from] arcweft_bundle::resource_codec::SectionCodecError),
    #[error(transparent)]
    Catalog(#[from] ViewProgramCatalogError),
    #[error(transparent)]
    ProductValidation(#[from] arcweft_bundle::resource_codec::ViewProductValidationError),
    #[error(transparent)]
    Registry(#[from] ViewRegistryError),
    #[error(transparent)]
    Save(#[from] ViewSaveError),
    #[error(transparent)]
    DialogueContract(#[from] DialogueViewContractError),
    #[error(transparent)]
    Inventory(#[from] ViewValueInventoryError),
    #[error(transparent)]
    MountAllocation(#[from] ViewMountAllocationError),
    #[error(transparent)]
    MountState(#[from] ViewValueEvaluationError),
    #[error(transparent)]
    LogicalTime(#[from] FiniteF32Error),
    #[error("View program repeats definition `{definition}`")]
    DuplicateDefinition { definition: ViewId },
    #[error("View definition `{definition}` has an invalid instruction span")]
    InvalidDefinitionSpan { definition: ViewId },
    #[error("View snapshot belongs to program {saved:?}, expected {expected:?}")]
    ProgramMismatch {
        saved: Option<ViewProgramId>,
        expected: Option<ViewProgramId>,
    },
    #[error("View snapshot repeats occurrence `{handle}` at path {path:?}")]
    DuplicateOccurrence {
        handle: PresentationHandleId,
        path: BundleViewInstancePath,
    },
    #[error("View snapshot repeats mount id {mount:?}")]
    DuplicateMount { mount: ViewMountId },
    #[error("View mount {mount:?} was not issued below shared allocator cursor {next}")]
    UnallocatedMount { mount: ViewMountId, next: u64 },
    #[error("View snapshot references unknown definition `{definition}`")]
    UnknownDefinition { definition: ViewId },
    #[error("dialogue presentation selects unknown View definition `{definition}`")]
    UnknownDialogueViewDefinition { definition: ViewId },
    #[error("dialogue presentation selects View `{definition}` without a dialogue input parameter")]
    DialogueViewDefinitionMissingRole { definition: ViewId },
    #[error("dialogue presentation selects unauthorized View definition `{definition}`")]
    UnauthorizedDialogueViewDefinition { definition: ViewId },
    #[error("View snapshot path exceeds the maximum depth of {limit}")]
    InstancePathTooDeep { limit: usize },
    #[error("saved View `{handle}` has no accepted occurrence at path {path:?}")]
    InvalidOccurrencePath {
        handle: PresentationHandleId,
        path: BundleViewInstancePath,
    },
    #[error("View snapshot mount activates after the saved logical time")]
    ActivationAfterRuntime,
    #[error("View snapshot has invalid initialized {kind} slot {slot}")]
    InvalidInitializedSlot { kind: &'static str, slot: u16 },
    #[error("View snapshot repeats runtime parameter `{parameter}`")]
    DuplicateRuntimeParameter { parameter: String },
    #[error("saved View `{definition}` violates its parameter contract")]
    InvalidRuntimeParameterContract { definition: ViewId },
    #[error("View snapshot repeats root binding `{binding}`")]
    DuplicateRootBinding { binding: String },
    #[error("saved View presentation frame does not match the retained mount table: {message}")]
    PresentationFrameMismatch { message: String },
    #[error("View snapshot has an invalid handler seal revision cursor")]
    InvalidHandlerSealRevision,
    #[error("saved View local state does not match an admitted declaration")]
    InvalidLocalState,
    #[error("CharacterDialogue schema belongs to another View executable")]
    ForeignDialogueSchema,
}

impl BundleViewRuntimeError {
    fn dialogue_view_definition(&self) -> Option<&ViewId> {
        match self {
            Self::UnknownDialogueViewDefinition { definition }
            | Self::DialogueViewDefinitionMissingRole { definition }
            | Self::UnauthorizedDialogueViewDefinition { definition } => Some(definition),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct ViewOccurrenceKey {
    handle: PresentationHandleId,
    path: BundleViewInstancePath,
}

#[derive(Clone, Debug, PartialEq)]
struct MountedView {
    owner: owner::ResolvedMountedViewOwner,
    activation_logical_time: FxLogicalTime,
    deterministic_seed: u64,
    state: ViewMountState,
    initialized_parameters: BTreeSet<u16>,
    initialized_state: BTreeSet<u16>,
    runtime_parameters: BTreeMap<String, RuntimeValue>,
    local_state: BTreeMap<
        (BundleViewInstancePath, arcweft_view::ViewStateFieldId),
        BundleViewStateFieldSnapshot,
    >,
    /// Frame-derived lexical values; cleared before publication and never persisted.
    execution_locals: Vec<BTreeMap<arcweft_view::ViewLocalCoordinate, MountedViewExecutionLocal>>,
    expression_evaluations: BTreeMap<
        arcweft_id::runtime_program::RuntimePureProgramId,
        MountedViewExpressionEvaluation,
    >,
    handler_seals: BTreeMap<MountedViewHandlerKey, MountedViewHandlerSeal>,
    text_input_seals: BTreeMap<(BundleViewInstancePath, u32), MountedViewTextInputSeal>,
    next_handler_seal_revision: u64,
}

/// Frame-derived authority for a text adapter to update one retained field.
#[derive(Clone, Debug, PartialEq)]
struct MountedViewTextInputSeal {
    target: String,
    session: u64,
    address: (BundleViewInstancePath, arcweft_view::ViewStateFieldId),
    value_type: arcweft_id::RuntimeSemanticTypeId,
    secure: bool,
    selection: arcweft_bundle::resource_codec::view::ViewRuntimeTextSelection,
    revision: u64,
}

/// Derived inert memo evidence; no executable resource value is duplicated.
#[derive(Clone, Debug, PartialEq)]
struct MountedViewExpressionEvaluation {
    owner: Arc<AwbcProgram>,
    program: arcweft_id::runtime_program::RuntimePureProgramId,
    inputs: Box<[AwbcRuntimeValueSnapshot]>,
    format_context: arcweft_core::value::RuntimeFormatContext,
    /// Exact immutable binding retained by this expression's original Core frame.
    type_instantiation:
        Option<Arc<arcweft_core::program_types::RuntimeFunctionEffectInstantiation>>,
    result: AwbcRuntimeValueSnapshot,
    operations: u32,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct MountedViewHandlerKey {
    path: BundleViewInstancePath,
    instruction: u32,
    event: EventKind,
    program: ViewHandlerProgramId,
}

#[derive(Clone, Debug, PartialEq)]
struct MountedViewExecutionLocal {
    value: RuntimeValue,
    retained: Option<(BundleViewInstancePath, arcweft_view::ViewStateFieldId)>,
}

impl MountedViewExecutionLocal {
    fn derived(value: RuntimeValue) -> Self {
        Self {
            value,
            retained: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct MountedViewHandlerInput {
    snapshot: AwbcRuntimeValueSnapshot,
    retained: Option<(BundleViewInstancePath, arcweft_view::ViewStateFieldId)>,
}

#[derive(Clone, Debug, PartialEq)]
enum MountedViewHandlerPublication {
    DialogueAction(RuntimeDialogueActionToken),
    StateTransition,
}

#[derive(Clone, Debug, PartialEq)]
struct MountedViewHandlerSeal {
    captures: Box<[MountedViewHandlerInput]>,
    format_context: arcweft_core::value::RuntimeFormatContext,
    publication: MountedViewHandlerPublication,
    revision: u64,
}

impl MountedView {
    fn view(&self) -> &ViewId {
        self.owner
            .view()
            .expect("the bundle evaluator stores only public Arcweft View owners")
    }
}

/// Sans I/O evaluator and persistent mount table for one active View program.
#[derive(Clone, Debug)]
pub struct BundleViewRuntime {
    product: ValidatedViewProduct,
    catalog: Option<ViewProgramCatalog>,
    registry: ViewRegistry,
    generation: AcceptedViewProgramGeneration,
    frame_revision: u64,
    last_invalidation: Option<ViewProgramInvalidation>,
    style_program: Option<ViewStyleProgram>,
    text: Option<ViewTextResource>,
    inventory: ViewValueProgramInventory,
    logical_time: FxLogicalTime,
    allocator: ViewMountAllocator,
    view_root_bindings: BTreeMap<String, RuntimeValue>,
    mounts: BTreeMap<ViewOccurrenceKey, MountedView>,
    axis_seeds: axis_seed::BundleViewAxisSeedRegistry,
    required_dialogue_views: BTreeSet<ViewId>,
    program_runtime: ViewProgramRuntimeAuthority,
    dialogue_schema: Option<Arc<arcweft_dialogue::CharacterDialogueRuntimeSchema>>,
    event_tokens: BTreeMap<ViewHandlerRouteId, PublishedViewEventToken>,
}

#[derive(Clone, Debug, PartialEq)]
struct PublishedViewEventToken {
    event: EventKind,
    target: InteractionTarget,
    owner: ViewOccurrenceKey,
    seal: MountedViewHandlerKey,
    revision: u64,
}

#[derive(Clone, Debug)]
enum ViewProgramRuntimeAuthority {
    CoreProgramFree,
    Awbc(AwbcProductProgram),
}

impl Default for BundleViewRuntime {
    fn default() -> Self {
        let product =
            ValidatedViewProduct::try_new(None, None, None, ViewProductValidationLimits::default())
                .expect("an empty View product is valid");
        Self::try_new(product, None).expect("an empty View runtime is valid")
    }
}

impl BundleViewInstancePath {
    /// The mount already distinguishes nested View calls. A repeat inside
    /// that mount additionally qualifies targets authored in its body.
    fn qualify_repeated_target(&self, authored: &str) -> String {
        match self.0.last() {
            Some(BundleViewInstancePathSegment::Repeat { .. }) => self.qualify_target(authored),
            _ => authored.to_owned(),
        }
    }

    /// Qualifies a node's interaction identity by its accepted structural
    /// occurrence. A repeated declaration must not reuse another item's target.
    fn qualify_target(&self, authored: &str) -> String {
        if self.0.is_empty() {
            return authored.to_owned();
        }
        let mut digest = blake3::Hasher::new();
        digest.update(b"arcweft.view.occurrence-target.v1\0");
        let words = self.style_path_words();
        digest.update(&(words.len() as u64).to_le_bytes());
        for word in words {
            digest.update(&word.to_le_bytes());
        }
        digest.update(&(authored.len() as u64).to_le_bytes());
        digest.update(authored.as_bytes());
        format!("node.occurrence.{}", digest.finalize().to_hex())
    }

    #[must_use]
    pub fn segments(&self) -> &[BundleViewInstancePathSegment] {
        &self.0
    }

    /// Total platform-independent physical Style path encoding.
    #[must_use]
    pub fn style_path_words(&self) -> Vec<u64> {
        let mut words = Vec::with_capacity(self.0.len() * 4);
        for segment in &self.0 {
            segment.append_style_path_words(&mut words);
        }
        words
    }

    fn validate(&self) -> Result<(), BundleViewRuntimeError> {
        if self.0.len() > MAX_VIEW_INSTANCE_PATH_DEPTH {
            Err(BundleViewRuntimeError::InstancePathTooDeep {
                limit: MAX_VIEW_INSTANCE_PATH_DEPTH,
            })
        } else {
            Ok(())
        }
    }

    fn with_segment(
        &self,
        segment: BundleViewInstancePathSegment,
    ) -> Result<Self, BundleViewRuntimeError> {
        if self.0.len() >= MAX_VIEW_INSTANCE_PATH_DEPTH {
            return Err(BundleViewRuntimeError::InstancePathTooDeep {
                limit: MAX_VIEW_INSTANCE_PATH_DEPTH,
            });
        }
        let mut segments = self.0.clone();
        segments.push(segment);
        Ok(Self(segments))
    }
}

impl BundleViewInstancePathSegment {
    pub const fn evaluation_site(&self) -> arcweft_view::ViewEvaluationSiteId {
        match self {
            Self::Call { site, .. } | Self::Repeat { site, .. } => *site,
        }
    }

    /// Appends this closed path segment's little-endian Style identity.
    pub fn append_style_path_words(&self, output: &mut Vec<u64>) {
        output.push(u64::from(matches!(self, Self::Repeat { .. })));
        output.extend(
            self.evaluation_site()
                .as_bytes()
                .as_chunks::<8>()
                .0
                .iter()
                .map(|bytes| u64::from_le_bytes(*bytes)),
        );
        match self {
            Self::Call { authored_key, .. } => {
                output.extend([u64::from(authored_key.is_some()), authored_key.unwrap_or(0)])
            }
            Self::Repeat { key, .. } => {
                output.extend(
                    key.identity_bytes()
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .map(|bytes| u64::from_le_bytes(*bytes)),
                );
            }
        }
    }
}

impl BundleViewRuntime {
    /// Spawns a clean evaluator from an admitted product definition. Live
    /// root bindings, mounts, and event tokens are never copied into a new
    /// entry, even if the source evaluator has since run.
    pub(crate) fn fresh_for_entry(&self) -> Self {
        let product = self.product.clone();
        let text = self.text.clone();
        match &self.program_runtime {
            ViewProgramRuntimeAuthority::CoreProgramFree => Self::try_new(product, text),
            ViewProgramRuntimeAuthority::Awbc(program) => Self::try_new_with_admitted_program(
                product,
                text,
                ViewRegistry::default(),
                program.clone(),
            ),
        }
        .map(|mut runtime| {
            runtime.dialogue_schema.clone_from(&self.dialogue_schema);
            runtime
        })
        .expect("an admitted View product reconstructs its fresh evaluator")
    }
    /// Binds display-frame role restoration to the exact executable schema.
    pub fn with_character_dialogue_schema(
        mut self,
        schema: Arc<arcweft_dialogue::CharacterDialogueRuntimeSchema>,
    ) -> Result<Self, BundleViewRuntimeError> {
        let ViewProgramRuntimeAuthority::Awbc(program) = &self.program_runtime else {
            return Err(BundleViewRuntimeError::ForeignDialogueSchema);
        };
        if !schema
            .program_owner()
            .same_program(&arcweft_core::task::RuntimeProgramOwner::Awbc(
                program.program_arc(),
            ))
        {
            return Err(BundleViewRuntimeError::ForeignDialogueSchema);
        }
        self.dialogue_schema = Some(schema);
        Ok(self)
    }

    /// Builds an evaluator only from a complete validated View product.
    pub fn try_new(
        product: ValidatedViewProduct,
        text: Option<ViewTextResource>,
    ) -> Result<Self, BundleViewRuntimeError> {
        Self::try_new_with_registry(product, text, ViewRegistry::default())
    }

    /// Builds a handler-capable evaluator from the exact bundle AWBC authority.
    pub fn try_new_with_awbc(
        product: ValidatedViewProduct,
        text: Option<ViewTextResource>,
        awbc: Arc<AwbcProgram>,
    ) -> Result<Self, BundleViewRuntimeError> {
        Self::try_new_with_registry_and_awbc(product, text, ViewRegistry::default(), awbc)
    }

    /// Builds an evaluator while preserving already registered host Views.
    ///
    /// The supplied registry is consumed as a candidate. Arcweft definitions
    /// are inserted only into that candidate, so a public-owner collision
    /// fails without mutating any previously published registry.
    pub fn try_new_with_registry(
        product: ValidatedViewProduct,
        text: Option<ViewTextResource>,
        registry: ViewRegistry,
    ) -> Result<Self, BundleViewRuntimeError> {
        match product.program() {
            Some(program) => program
                .resource()
                .validate_dialogue_contract(text.as_ref())?,
            None => {
                if let Some(source) = text.as_ref().and_then(|text| {
                    text.sources
                        .iter()
                        .find(|source| matches!(source.kind, ViewTextSourceKind::Dialogue { .. }))
                }) {
                    return Err(DialogueViewContractError::MissingProgram {
                        text_source: source.public_id.clone(),
                    }
                    .into());
                }
            }
        }
        let catalog = ViewProgramCatalog::try_from_validated(&product, text.as_ref())?;
        Self::finish_construction(
            product,
            text,
            registry,
            catalog,
            ViewProgramRuntimeAuthority::CoreProgramFree,
        )
    }

    pub fn try_new_with_registry_and_awbc(
        product: ValidatedViewProduct,
        text: Option<ViewTextResource>,
        registry: ViewRegistry,
        awbc: Arc<AwbcProgram>,
    ) -> Result<Self, BundleViewRuntimeError> {
        let admitted = product.admit_awbc_program(awbc)?;
        Self::try_new_with_admitted_program(product, text, registry, admitted)
    }

    pub(crate) fn try_new_with_admitted_program(
        product: ValidatedViewProduct,
        text: Option<ViewTextResource>,
        registry: ViewRegistry,
        awbc: AwbcProductProgram,
    ) -> Result<Self, BundleViewRuntimeError> {
        match product.program() {
            Some(program) => program
                .resource()
                .validate_dialogue_contract(text.as_ref())?,
            None => {
                if let Some(source) = text.as_ref().and_then(|text| {
                    text.sources
                        .iter()
                        .find(|source| matches!(source.kind, ViewTextSourceKind::Dialogue { .. }))
                }) {
                    return Err(DialogueViewContractError::MissingProgram {
                        text_source: source.public_id.clone(),
                    }
                    .into());
                }
            }
        }
        let catalog =
            ViewProgramCatalog::try_from_validated_with_awbc(&product, &awbc, text.as_ref())?;
        Self::finish_construction(
            product,
            text,
            registry,
            catalog,
            ViewProgramRuntimeAuthority::Awbc(awbc),
        )
    }

    fn finish_construction(
        product: ValidatedViewProduct,
        text: Option<ViewTextResource>,
        mut registry: ViewRegistry,
        catalog: Option<ViewProgramCatalog>,
        program_runtime: ViewProgramRuntimeAuthority,
    ) -> Result<Self, BundleViewRuntimeError> {
        if let Some(program) = product.program() {
            program.register_runtime_views(&mut registry)?;
        }
        let inventory = ViewValueProgramInventory::from_programs(
            catalog.as_ref().map_or_else(Vec::new, |catalog| {
                catalog.resource().value_programs.clone()
            }),
        )?;
        let style_program = product.style().map(|style| style.program().clone());
        Ok(Self {
            product,
            catalog,
            registry,
            generation: AcceptedViewProgramGeneration::INITIAL,
            frame_revision: 0,
            last_invalidation: None,
            style_program,
            text,
            inventory,
            logical_time: FxLogicalTime::zero(),
            allocator: ViewMountAllocator::default(),
            view_root_bindings: BTreeMap::new(),
            mounts: BTreeMap::new(),
            axis_seeds: axis_seed::BundleViewAxisSeedRegistry::default(),
            required_dialogue_views: BTreeSet::new(),
            program_runtime,
            dialogue_schema: None,
            event_tokens: BTreeMap::new(),
        })
    }

    /// Returns the immutable registry accepted with the current View product.
    #[must_use]
    pub const fn registry(&self) -> &ViewRegistry {
        &self.registry
    }

    /// Projects a live registry entry into stable public owner evidence.
    #[must_use]
    pub fn registry_owner_evidence(&self, id: ViewRegistryId) -> Option<ViewOwnerEvidence> {
        owner::ResolvedMountedViewOwner::resolve_registry(
            id,
            &self.registry,
            self.catalog.as_ref(),
            self.generation,
        )
        .ok()
        .map(|owner| owner.evidence())
    }

    /// Returns the immutable accepted Arcweft catalog, when the product has one.
    #[must_use]
    pub const fn catalog(&self) -> Option<&ViewProgramCatalog> {
        self.catalog.as_ref()
    }

    /// Returns the complete validated product owned by this runtime generation.
    #[must_use]
    pub const fn product(&self) -> &ValidatedViewProduct {
        &self.product
    }

    pub(crate) fn validate_dialogue_inputs(
        &mut self,
        dialogue: &[DialogueViewInput<'_>],
    ) -> Result<(), BundleViewRuntimeError> {
        self.validate_dialogue_input_owners(dialogue)?;
        self.required_dialogue_views
            .extend(dialogue.iter().map(|input| input.view.clone()));
        Ok(())
    }

    fn validate_dialogue_input_owners(
        &self,
        dialogue: &[DialogueViewInput<'_>],
    ) -> Result<(), BundleViewRuntimeError> {
        let catalog = self.catalog.as_ref();
        for input in dialogue {
            let Some(catalog) = catalog else {
                return Err(BundleViewRuntimeError::UnknownDialogueViewDefinition {
                    definition: input.view.clone(),
                });
            };
            if catalog.definition_index(input.view).is_none() {
                return Err(BundleViewRuntimeError::UnknownDialogueViewDefinition {
                    definition: input.view.clone(),
                });
            }
            if !catalog.accepts_dialogue_input(input.view) {
                return Err(BundleViewRuntimeError::DialogueViewDefinitionMissingRole {
                    definition: input.view.clone(),
                });
            }
        }
        Ok(())
    }

    fn validate_authorized_dialogue_inputs(
        &self,
        dialogue: &[DialogueViewInput<'_>],
    ) -> Result<(), BundleViewRuntimeError> {
        self.validate_dialogue_input_owners(dialogue)?;
        for input in dialogue {
            if !self.required_dialogue_views.contains(input.view) {
                return Err(BundleViewRuntimeError::UnauthorizedDialogueViewDefinition {
                    definition: input.view.clone(),
                });
            }
        }
        Ok(())
    }

    fn accepted_program_id(&self) -> Option<&ViewProgramId> {
        self.catalog.as_ref().map(ViewProgramCatalog::program_id)
    }

    #[must_use]
    pub const fn logical_time(&self) -> FxLogicalTime {
        self.logical_time
    }

    /// Validates store, retained mount, and serialized frame identity as one
    /// atomic dialogue View save-point contract.
    pub(crate) fn validate_dialogue_snapshot(
        &self,
        frame: &BundleViewFrame,
        dialogue: &[DialogueViewInput<'_>],
        presentation_handles: &[PresentationHandleRecord],
    ) -> Result<(), BundleViewRuntimeError> {
        self.validate_authorized_dialogue_inputs(dialogue)?;
        let mut expected = BTreeMap::new();
        for input in dialogue {
            if expected
                .insert(input.handle.clone(), (input.view, input.state))
                .is_some()
            {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "dialogue occurrence `{}` appears more than once in the presentation store",
                        input.handle
                    ),
                });
            }
        }

        let output_occurrences = self.validate_dialogue_frame_outputs(frame, &expected)?;
        self.validate_snapshot_mount_owners(&expected, presentation_handles)?;
        let retained_occurrences = self
            .mounts
            .keys()
            .filter(|key| expected.contains_key(&key.handle))
            .cloned()
            .collect::<BTreeSet<_>>();
        if let Some(missing) = retained_occurrences.difference(&output_occurrences).next() {
            return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                message: format!(
                    "dialogue occurrence `{}` at path {:?} has no serialized View output",
                    missing.handle, missing.path
                ),
            });
        }

        for (handle, (view, _)) in &expected {
            let key = ViewOccurrenceKey {
                handle: handle.clone(),
                path: BundleViewInstancePath::default(),
            };
            let mounted = self.mounts.get(&key).ok_or_else(|| {
                BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "dialogue occurrence `{handle}` has no retained root View mount"
                    ),
                }
            })?;
            if mounted.view() != *view {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "dialogue occurrence `{}` retains View `{}`, expected `{}`",
                        handle,
                        mounted.view(),
                        view
                    ),
                });
            }
            if !output_occurrences.contains(&key) {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "dialogue occurrence `{handle}` has no serialized root View output"
                    ),
                });
            }
        }
        Ok(())
    }

    fn validate_snapshot_mount_owners(
        &self,
        dialogue: &BTreeMap<PresentationHandleId, (&ViewId, DialogueViewState)>,
        presentation_handles: &[PresentationHandleRecord],
    ) -> Result<(), BundleViewRuntimeError> {
        let ordinary = presentation_handles
            .iter()
            .filter(|handle| !handle.is_terminal())
            .filter(|handle| {
                ViewId::parse_public(handle.resource_id.clone())
                    .ok()
                    .and_then(|view| self.catalog.as_ref()?.definition_index(&view))
                    .is_some()
            })
            .map(|handle| handle.id.clone())
            .collect::<BTreeSet<_>>();
        if let Some(orphan) = self
            .mounts
            .keys()
            .find(|key| !dialogue.contains_key(&key.handle) && !ordinary.contains(&key.handle))
        {
            return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                message: format!(
                    "retained View occurrence `{}` at path {:?} has no live presentation owner",
                    orphan.handle, orphan.path
                ),
            });
        }
        Ok(())
    }

    fn validate_dialogue_frame_outputs(
        &self,
        frame: &BundleViewFrame,
        expected: &BTreeMap<PresentationHandleId, (&ViewId, DialogueViewState)>,
    ) -> Result<BTreeSet<ViewOccurrenceKey>, BundleViewRuntimeError> {
        let mut occurrences = BTreeSet::new();
        for output in &frame.mounts {
            let expectation = expected.get(&output.handle);
            if output.dialogue.is_some() && expectation.is_none() {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "serialized View output `{}` at path {:?} has dialogue state but no presentation-store occurrence",
                        output.handle, output.path
                    ),
                });
            }
            let Some((_, state)) = expectation else {
                continue;
            };
            if output.dialogue != Some(*state) {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "dialogue occurrence `{}` at path {:?} serialized state does not match its presentation store",
                        output.handle, output.path
                    ),
                });
            }
            let key = ViewOccurrenceKey {
                handle: output.handle.clone(),
                path: output.path.clone(),
            };
            if !occurrences.insert(key.clone()) {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "dialogue occurrence `{}` at path {:?} appears more than once in the serialized frame",
                        output.handle, output.path
                    ),
                });
            }
            let mounted = self.mounts.get(&key).ok_or_else(|| {
                BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "serialized dialogue View output `{}` at path {:?} has no retained mount",
                        output.handle, output.path
                    ),
                }
            })?;
            if mounted.view() != &output.view || mounted.state.mount() != output.mount {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "dialogue occurrence `{}` at path {:?} records view `{}`/mount {:?}, expected `{}`/{:?}",
                        output.handle,
                        output.path,
                        output.view,
                        output.mount,
                        mounted.view(),
                        mounted.state.mount()
                    ),
                });
            }
        }
        Ok(occurrences)
    }

    /// Canonical native Style program retained for live player resolution.
    #[must_use]
    pub const fn style_program(&self) -> Option<&ViewStyleProgram> {
        self.style_program.as_ref()
    }

    pub fn advance_millis(&mut self, milliseconds: u64) -> Result<(), BundleViewRuntimeError> {
        self.logical_time = self.logical_time.try_advance_millis(milliseconds)?;
        Ok(())
    }

    #[must_use]
    pub fn live_mount_count(&self) -> usize {
        self.mounts.len()
    }

    pub(crate) fn has_program(&self) -> bool {
        self.catalog.is_some()
    }

    pub(crate) fn definition_ids(&self) -> BTreeSet<ViewId> {
        self.catalog
            .as_ref()
            .map(|catalog| catalog.view_ids().cloned().collect())
            .unwrap_or_default()
    }

    pub fn snapshot(&self) -> Result<BundleViewRuntimeSnapshot, ViewSaveError> {
        self.ensure_unrestricted_runtime_bindings()?;
        let mounts = self
            .mounts
            .iter()
            .map(|(key, mount)| {
                Ok(BundleViewMountRuntimeSnapshot {
                    handle: key.handle.clone(),
                    path: key.path.clone(),
                    owner: mount.owner.saved(&self.registry)?,
                    activation_logical_time: mount.activation_logical_time,
                    deterministic_seed: mount.deterministic_seed,
                    state: mount.state.snapshot(),
                    initialized_parameters: mount.initialized_parameters.iter().copied().collect(),
                    initialized_state: mount.initialized_state.iter().copied().collect(),
                    runtime_parameters: mount
                        .runtime_parameters
                        .iter()
                        .map(|(name, value)| RuntimeBinding {
                            name: name.clone(),
                            value: value.clone(),
                        })
                        .collect(),
                    local_state: mount.local_state.values().cloned().collect(),
                    next_handler_seal_revision: mount.next_handler_seal_revision,
                })
            })
            .collect::<Result<Vec<_>, ViewSaveError>>()?;
        Ok(BundleViewRuntimeSnapshot {
            program_id: self
                .catalog
                .as_ref()
                .map(|catalog| catalog.program_id().clone()),
            logical_time: self.logical_time,
            next_mount_id: self.allocator.next(),
            view_root_bindings: self
                .view_root_bindings
                .iter()
                .map(|(name, value)| RuntimeBinding {
                    name: name.clone(),
                    value: value.clone(),
                })
                .collect(),
            mounts,
            axis_seeds: self.axis_seeds.snapshot(),
        })
    }

    /// Duplicate View state only after proving every retained runtime value
    /// may be copied. The evaluator reuses root bindings across mounted Views,
    /// so an affine value cannot be admitted to these maps.
    pub(crate) fn try_duplicate_unrestricted(&self) -> Result<Self, ViewSaveError> {
        self.ensure_unrestricted_runtime_bindings()?;
        Ok(self.clone())
    }

    fn ensure_unrestricted_runtime_bindings(&self) -> Result<(), ViewSaveError> {
        let mut admission = self.retained_value_admission();
        self.admit_retained_metadata(&mut admission)
            .map_err(ViewSaveError::from)?;
        for value in self.retained_runtime_values() {
            admission.validate(value).map_err(ViewSaveError::from)?;
        }
        for mount in self.mounts.values() {
            for cached in mount.expression_evaluations.values() {
                if !matches!(&self.program_runtime,
                    ViewProgramRuntimeAuthority::Awbc(program) if Arc::ptr_eq(&program.program_arc(), &cached.owner))
                {
                    return Err(ViewSaveError::ProgramMismatch);
                }
                let binding = cached
                    .owner
                    .pure_program_binding(cached.program)
                    .filter(|binding| binding.input_types.len() == cached.inputs.len())
                    .ok_or(ViewSaveError::ProgramMismatch)?;
                for (value, expected) in cached.inputs.iter().zip(&binding.input_types) {
                    admission
                        .validate_typed_snapshot_in_invocation(
                            value,
                            *expected,
                            cached.type_instantiation.as_deref(),
                        )
                        .map_err(ViewSaveError::from)?;
                }
                admission
                    .validate_typed_snapshot_in_invocation(
                        &cached.result,
                        binding.result_type,
                        cached.type_instantiation.as_deref(),
                    )
                    .map_err(ViewSaveError::from)?;
            }
            for seal in mount.handler_seals.values() {
                for capture in &seal.captures {
                    admission
                        .validate_snapshot(&capture.snapshot)
                        .map_err(ViewSaveError::from)?;
                }
            }
        }
        Ok(())
    }

    fn admit_retained_metadata(
        &self,
        admission: &mut arcweft_core::value::RuntimeRetainedValueAdmission,
    ) -> Result<(), arcweft_core::value::AwbcRuntimeValueSnapshotError> {
        admission.validate_metadata_collection(self.view_root_bindings.len())?;
        admission.validate_metadata_collection(self.mounts.len())?;
        for name in self.view_root_bindings.keys() {
            admission.validate_metadata_string(name)?;
        }
        for (key, mount) in &self.mounts {
            admission.validate_metadata_string(key.handle.as_str())?;
            admission.validate_metadata_collection(key.path.segments().len())?;
            mount.owner.admit_metadata(admission)?;
            admission.validate_metadata_string(mount.state.program().as_str())?;
            for count in [
                mount.state.parameters().len(),
                mount.state.state().len(),
                mount.initialized_parameters.len(),
                mount.initialized_state.len(),
                mount.runtime_parameters.len(),
                mount.local_state.len(),
                mount.execution_locals.len(),
                mount.expression_evaluations.len(),
                mount.handler_seals.len(),
            ] {
                admission.validate_metadata_collection(count)?;
            }
            for name in mount.runtime_parameters.keys() {
                admission.validate_metadata_string(name)?;
            }
            for (path, _) in mount.local_state.keys() {
                admission.validate_metadata_collection(path.segments().len())?;
            }
            for scope in &mount.execution_locals {
                admission.validate_metadata_collection(scope.len())?;
            }
            for cached in mount.expression_evaluations.values() {
                admission.validate_metadata_collection(cached.inputs.len())?;
                admission
                    .validate_metadata_string(cached.format_context.active_locale().as_str())?;
            }
            for (key, seal) in &mount.handler_seals {
                admission.validate_metadata_collection(key.path.segments().len())?;
                admission.validate_metadata_collection(seal.captures.len())?;
                admission.validate_metadata_string(seal.format_context.active_locale().as_str())?;
            }
        }
        self.axis_seeds.admit_resources(admission)
    }

    pub(crate) fn retained_runtime_values(&self) -> impl Iterator<Item = &RuntimeValue> {
        self.view_root_bindings
            .values()
            .chain(self.mounts.values().flat_map(|mount| {
                mount
                    .runtime_parameters
                    .values()
                    .chain(mount.local_state.values().map(|field| &field.value))
                    .chain(
                        mount
                            .execution_locals
                            .iter()
                            .flat_map(|scope| scope.values().map(|local| &local.value)),
                    )
            }))
    }

    fn retained_value_admission(&self) -> arcweft_core::value::RuntimeRetainedValueAdmission {
        self.program_runtime.retained_value_admission()
    }
}

impl ViewProgramRuntimeAuthority {
    fn retained_value_admission(&self) -> arcweft_core::value::RuntimeRetainedValueAdmission {
        let limits = arcweft_core::entry::RuntimeSchemaLimits::engine_default();
        match self {
            Self::Awbc(program) => arcweft_core::value::RuntimeRetainedValueAdmission::for_program(
                arcweft_core::task::RuntimeProgramOwner::Awbc(program.program_arc()),
                limits,
            ),
            Self::CoreProgramFree => {
                arcweft_core::value::RuntimeRetainedValueAdmission::standalone(limits)
            }
        }
    }
}

impl BundleViewRuntime {
    /// Restores an exact mount table atomically after validating every identity and slot.
    #[expect(
        clippy::too_many_lines,
        reason = "snapshot restore preflights the complete mount table, allocator, bindings, and axis registry before one atomic commit"
    )]
    pub fn restore(
        &mut self,
        snapshot: &BundleViewRuntimeSnapshot,
        reconciled_root_handles: &[PresentationHandleRecord],
    ) -> Result<(), BundleViewRuntimeError> {
        snapshot
            .admit_resources(&mut self.retained_value_admission())
            .map_err(ViewSaveError::from)?;
        self.validate_saved_program_id(snapshot.program_id.as_ref())?;
        let saved_owners =
            self.admit_saved_occurrence_paths(&snapshot.mounts, reconciled_root_handles)?;

        let mut view_root_bindings = BTreeMap::new();
        for binding in &snapshot.view_root_bindings {
            let value = match &self.program_runtime {
                ViewProgramRuntimeAuthority::Awbc(program) => binding.value
                    .copy_unrestricted_for_program_with_limits(
                        &arcweft_core::task::RuntimeProgramOwner::Awbc(program.program_arc()),
                        arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                    ).map_err(ViewSaveError::from)?,
                ViewProgramRuntimeAuthority::CoreProgramFree =>
                    arcweft_core::value::AwbcRuntimeValueSnapshot::from_unrestricted_standalone_value(&binding.value)
                        .and_then(arcweft_core::value::AwbcRuntimeValueSnapshot::into_unrestricted_standalone_value)
                        .map_err(ViewSaveError::from)?,
            };
            if view_root_bindings
                .insert(binding.name.clone(), value)
                .is_some()
            {
                return Err(BundleViewRuntimeError::DuplicateRootBinding {
                    binding: binding.name.clone(),
                });
            }
        }

        let mut mounts = BTreeMap::new();
        let mut mount_ids = BTreeSet::new();
        for (saved, owner) in snapshot.mounts.iter().zip(saved_owners) {
            if saved.next_handler_seal_revision == 0 {
                return Err(BundleViewRuntimeError::InvalidHandlerSealRevision);
            }
            if saved.activation_logical_time.seconds().seconds()
                > snapshot.logical_time.seconds().seconds()
            {
                return Err(BundleViewRuntimeError::ActivationAfterRuntime);
            }
            let definition_index = owner
                .definition()
                .ok_or(ViewSaveError::ImplementationKindMismatch)?;
            let saved_view = owner
                .view()
                .ok_or(ViewSaveError::ImplementationKindMismatch)?;
            let definition = self.definition(definition_index);
            let program_id = self.accepted_program_id().ok_or_else(|| {
                BundleViewRuntimeError::UnknownDefinition {
                    definition: saved_view.clone(),
                }
            })?;
            let state = ViewMountState::from_snapshot(
                &saved.state,
                program_id,
                definition.state_schema_hash,
                &self.inventory,
            )?;
            if !mount_ids.insert(state.mount()) {
                return Err(BundleViewRuntimeError::DuplicateMount {
                    mount: state.mount(),
                });
            }
            let initialized_parameters = validated_initialized_slots(
                "parameter",
                &saved.initialized_parameters,
                self.inventory.parameter_types(),
            )?;
            let initialized_state = validated_initialized_slots(
                "state",
                &saved.initialized_state,
                self.inventory.state_types(),
            )?;
            let mut parameter_names = BTreeSet::new();
            for parameter in &saved.runtime_parameters {
                let declared = definition
                    .parameters
                    .iter()
                    .find(|declared| declared.name == parameter.name);
                if declared.is_none() {
                    return Err(BundleViewRuntimeError::InvalidRuntimeParameterContract {
                        definition: saved_view.clone(),
                    });
                }
                if !parameter_names.insert(parameter.name.as_str()) {
                    return Err(BundleViewRuntimeError::DuplicateRuntimeParameter {
                        parameter: parameter.name.clone(),
                    });
                }
            }
            if let Some(contract) = definition.parameter_contract {
                let valid = match &self.program_runtime {
                    ViewProgramRuntimeAuthority::Awbc(program) => {
                        program.semantic_type_id(contract).is_some_and(|contract| {
                            saved.runtime_parameters.iter().all(|input| {
                                definition
                                    .parameters
                                    .iter()
                                    .any(|parameter| parameter.name == input.name)
                            }) && program
                                .program_arc()
                                .validate_parameter_contract_values(
                                    contract,
                                    definition.parameters.iter().filter_map(|parameter| {
                                        saved
                                            .runtime_parameters
                                            .iter()
                                            .find(|input| input.name == parameter.name)
                                            .map(|input| {
                                                (usize::from(parameter.ordinal), &input.value)
                                            })
                                    }),
                                    arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                                )
                                .is_ok()
                        })
                    }
                    ViewProgramRuntimeAuthority::CoreProgramFree => false,
                };
                if !valid {
                    return Err(BundleViewRuntimeError::InvalidRuntimeParameterContract {
                        definition: saved_view.clone(),
                    });
                }
            }
            let mut runtime_parameters = BTreeMap::new();
            for parameter in &saved.runtime_parameters {
                let declared = definition
                    .parameters
                    .iter()
                    .find(|declared| declared.name == parameter.name)
                    .expect("borrowed name preflight admitted the declaration");
                let value = match &self.program_runtime {
                    ViewProgramRuntimeAuthority::Awbc(program) => {
                        let owner = arcweft_core::task::RuntimeProgramOwner::Awbc(program.program_arc());
                        let limits = arcweft_core::entry::RuntimeSchemaLimits::engine_default();
                        if definition.parameter_contract.is_some() {
                            parameter.value.copy_unrestricted_for_program_with_limits(&owner, limits)
                        } else {
                            parameter.value.copy_unrestricted_typed_for_program_with_limits(&owner, declared.semantic_type, limits)
                        }
                    }
                    ViewProgramRuntimeAuthority::CoreProgramFree =>
                        arcweft_core::value::AwbcRuntimeValueSnapshot::from_unrestricted_standalone_value(&parameter.value)
                            .and_then(arcweft_core::value::AwbcRuntimeValueSnapshot::into_unrestricted_standalone_value),
                }.map_err(|_| BundleViewRuntimeError::InvalidRuntimeParameterContract { definition: saved_view.clone() })?;
                runtime_parameters.insert(parameter.name.clone(), value);
            }
            let key = ViewOccurrenceKey {
                handle: saved.handle.clone(),
                path: saved.path.clone(),
            };
            let mut local_state = BTreeMap::new();
            for field in &saved.local_state {
                let ViewProgramRuntimeAuthority::Awbc(program) = &self.program_runtime else {
                    return Err(BundleViewRuntimeError::InvalidLocalState);
                };
                let value = field
                    .value
                    .copy_unrestricted_typed_for_program_with_limits(
                        &arcweft_core::task::RuntimeProgramOwner::Awbc(program.program_arc()),
                        field.value_type,
                        arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                    )
                    .map_err(|_| BundleViewRuntimeError::InvalidLocalState)?;
                local_state.insert(
                    (field.path.clone(), field.field),
                    BundleViewStateFieldSnapshot {
                        path: field.path.clone(),
                        field: field.field,
                        value_type: field.value_type,
                        value,
                    },
                );
            }
            if mounts
                .insert(
                    key.clone(),
                    MountedView {
                        owner,
                        activation_logical_time: saved.activation_logical_time,
                        deterministic_seed: saved.deterministic_seed,
                        state,
                        initialized_parameters,
                        initialized_state,
                        runtime_parameters,
                        local_state,
                        execution_locals: Vec::new(),
                        expression_evaluations: BTreeMap::new(),
                        handler_seals: BTreeMap::new(),
                        text_input_seals: BTreeMap::new(),
                        next_handler_seal_revision: saved.next_handler_seal_revision,
                    },
                )
                .is_some()
            {
                return Err(BundleViewRuntimeError::DuplicateOccurrence {
                    handle: key.handle,
                    path: key.path,
                });
            }
        }

        let greatest_live = mounts.values().map(|mount| mount.state.mount()).max();
        let roots = mounts
            .iter()
            .filter(|(key, _)| key.path.segments().is_empty())
            .map(|(key, mount)| (mount.state.mount(), key.handle.clone()))
            .collect::<BTreeMap<_, _>>();
        let axis_seeds = axis_seed::BundleViewAxisSeedRegistry::restore(
            &snapshot.axis_seeds,
            &roots,
            reconciled_root_handles,
        )?;
        let mut allocator = ViewMountAllocator::default();
        allocator.restore_cursor(snapshot.next_mount_id, greatest_live)?;
        self.logical_time = snapshot.logical_time;
        self.allocator = allocator;
        self.view_root_bindings = view_root_bindings;
        self.mounts = mounts;
        self.axis_seeds = axis_seeds;
        self.event_tokens.clear();
        Ok(())
    }

    fn validate_saved_program_id(
        &self,
        saved: Option<&ViewProgramId>,
    ) -> Result<(), BundleViewRuntimeError> {
        let expected = self.accepted_program_id();
        if saved != expected {
            return Err(BundleViewRuntimeError::ProgramMismatch {
                saved: saved.cloned(),
                expected: expected.cloned(),
            });
        }
        Ok(())
    }

    fn admit_saved_occurrence_paths(
        &self,
        saved_mounts: &[impl snapshot::SavedMountShape],
        handles: &[PresentationHandleRecord],
    ) -> Result<Vec<owner::ResolvedMountedViewOwner>, BundleViewRuntimeError> {
        let live_roots = handles
            .iter()
            .filter(|handle| !handle.is_terminal())
            .map(|handle| (&handle.id, handle.resource_id.as_str()))
            .collect::<BTreeMap<_, _>>();
        let mut roots = BTreeMap::new();
        for (handle, path, owner) in saved_mounts
            .iter()
            .map(snapshot::SavedMountShape::occurrence)
            .filter(|(_, path, _)| path.segments().is_empty())
        {
            if roots.insert(handle, owner.view()).is_some() {
                return Err(BundleViewRuntimeError::DuplicateOccurrence {
                    handle: handle.clone(),
                    path: path.clone(),
                });
            }
        }
        let mut admitted = Vec::with_capacity(saved_mounts.len());
        for saved in saved_mounts {
            let (handle, path, saved_owner) = saved.occurrence();
            path.validate()?;
            let owner = owner::ResolvedMountedViewOwner::resolve_saved(
                saved_owner,
                &self.registry,
                self.catalog.as_ref(),
                self.generation,
            )?;
            let invalid = || BundleViewRuntimeError::InvalidOccurrencePath {
                handle: handle.clone(),
                path: path.clone(),
            };
            let root = *roots.get(handle).ok_or_else(invalid)?;
            if live_roots.get(handle).copied() != Some(root.as_str()) {
                return Err(invalid());
            }
            let catalog = self.catalog.as_ref().ok_or_else(invalid)?;
            let definition = catalog.resolve_occurrence(root, path).ok_or_else(invalid)?;
            if owner.view() != Some(definition.public_id.view_id()) {
                return Err(invalid());
            }
            let mut fields = BTreeSet::new();
            for (field_path, field, value_type) in saved.fields() {
                if !fields.insert((field_path, field))
                    || catalog.state_field_type(definition, path, field_path, field)
                        != Some(value_type)
                {
                    return Err(BundleViewRuntimeError::InvalidLocalState);
                }
            }
            admitted.push(owner);
        }
        Ok(admitted)
    }

    pub(crate) fn configure_next_axis_seed(
        &mut self,
        handle: PresentationHandleId,
        seed: arcweft_view::ViewBoxAxisHostSeed,
        handles: &[PresentationHandleRecord],
    ) -> Result<(), BundleViewAxisSeedError> {
        self.axis_seeds.configure_next(handle, seed, handles)
    }

    pub(crate) fn cancel_next_axis_seed(
        &mut self,
        handle: &PresentationHandleId,
    ) -> Option<arcweft_view::ViewBoxAxisHostSeed> {
        self.axis_seeds.cancel_next(handle)
    }

    pub(crate) fn update_axis_seed(
        &mut self,
        update: BundleViewAxisSeedUpdate,
    ) -> Result<BundleViewAxisSeedUpdateOutcome, BundleViewAxisSeedError> {
        if self.axis_seeds.mounted_seed(update.mount).is_none()
            && self.mounts.iter().any(|(key, mounted)| {
                mounted.state.mount() == update.mount && !key.path.segments().is_empty()
            })
        {
            return Err(BundleViewAxisSeedError::NestedMount {
                mount: update.mount,
            });
        }
        self.axis_seeds.update(update)
    }

    pub(crate) fn validate_frame(
        &self,
        frame: &BundleViewFrame,
    ) -> Result<(), BundleViewRuntimeError> {
        let mut occurrences = BTreeSet::new();
        let mut scroll_targets = BTreeSet::new();
        for output in &frame.mounts {
            let key = ViewOccurrenceKey {
                handle: output.handle.clone(),
                path: output.path.clone(),
            };
            if !occurrences.insert(key.clone()) {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "occurrence `{}` at path {:?} appears more than once",
                        output.handle, output.path
                    ),
                });
            }
            let Some(mounted) = self.mounts.get(&key) else {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "occurrence `{}` at path {:?} is not retained",
                        output.handle, output.path
                    ),
                });
            };
            if mounted.view() != &output.view || mounted.state.mount() != output.mount {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "occurrence `{}` at path {:?} records view `{}`/mount {:?}, expected `{}`/{:?}",
                        output.handle,
                        output.path,
                        output.view,
                        output.mount,
                        mounted.view(),
                        mounted.state.mount()
                    ),
                });
            }
            if output.path.segments().is_empty() {
                let expected = self.axis_seeds.mounted_seed(output.mount).ok_or_else(|| {
                    BundleViewRuntimeError::PresentationFrameMismatch {
                        message: format!(
                            "root occurrence `{}` at mount {:?} has no retained host axis seed",
                            output.handle, output.mount
                        ),
                    }
                })?;
                if output.host_axis_seed != Some(expected) {
                    return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                        message: format!(
                            "root occurrence `{}` at mount {:?} records host axis seed {:?}, expected {:?}",
                            output.handle, output.mount, output.host_axis_seed, expected
                        ),
                    });
                }
            } else if output.host_axis_seed.is_some() {
                return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                    message: format!(
                        "nested occurrence `{}` at path {:?} unexpectedly records a host axis seed",
                        output.handle, output.path
                    ),
                });
            }
            let span = self
                .catalog
                .as_ref()
                .and_then(|catalog| catalog.definition_index(&output.view))
                .map(|index| self.definition(index).body);
            let program = self.product.program().map(|program| program.resource());
            if let Some((span, program)) = span.zip(program) {
                retained_publication::validate(output, span, program)?;
            }
            for node in &output.style_nodes {
                let valid_instruction = span
                    .zip(program)
                    .filter(|(span, _)| {
                        (span.start_instruction..span.end_instruction).contains(&node.instruction)
                    })
                    .and_then(|(_, program)| program.instructions.get(node.instruction as usize));
                let valid = match (&node.kind, valid_instruction) {
                    (
                        BundleViewStyleNodeKind::Scroll { target, policy },
                        Some(ViewProgramInstruction::OpenScroll {
                            target: declaration,
                            policy: accepted,
                            ..
                        }),
                    ) => {
                        node.path.validate().is_ok()
                            && node.path.segments().starts_with(output.path.segments())
                            && policy == accepted
                            && mount_scoped_interaction_target(
                                output.mount,
                                &node.path.qualify_target(declaration),
                            )
                            .is_ok_and(|expected| &expected == target)
                            && scroll_targets.insert(target)
                    }
                    (
                        BundleViewStyleNodeKind::Scroll { .. }
                        | BundleViewStyleNodeKind::Element {
                            element: arcweft_view::ViewElementKind::Scroll,
                            ..
                        },
                        _,
                    )
                    | (_, Some(ViewProgramInstruction::OpenScroll { .. })) => false,
                    _ => true,
                };
                if !valid {
                    return Err(BundleViewRuntimeError::PresentationFrameMismatch {
                        message: format!(
                            "Scroll node {} on mount {:?} differs from its accepted View instruction",
                            node.instruction, output.mount
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    fn definition(&self, index: catalog::ViewDefinitionIndex) -> &ViewDefinitionResource {
        self.catalog
            .as_ref()
            .expect("a definition index requires a View program")
            .execution_definition(index)
    }
}

/// Runtime-driver owner of the closed DialogueAction payload and snapshot ABI.
#[derive(Clone, Debug, PartialEq)]
struct RuntimeDialogueActionToken {
    value: RuntimeDialogueActionValue,
}

impl RuntimeDialogueActionToken {
    fn from_target(target: Option<arcweft_view::DialogueAdvanceTarget>) -> Self {
        let value = match target {
            None => RuntimeDialogueActionValue::None,
            Some(target) => RuntimeDialogueActionValue::Advance(RuntimeDialogueAdvanceAction {
                dialogue: target.dialogue.get(),
                entry: target.entry.get(),
                instance: target.instance.get(),
                stage: target.stage.get(),
                revision: target.revision.get(),
            }),
        };
        Self { value }
    }

    fn try_from_runtime_value(value: RuntimeValue) -> Result<Self, BundleViewEventDispatchError> {
        let value =
            RuntimeDialogueActionValue::try_from_runtime_value(&value).map_err(|error| {
                BundleViewEventDispatchError::InvalidDialogueAction {
                    message: error.to_string(),
                }
            })?;
        Ok(Self { value })
    }

    fn runtime_value(&self) -> RuntimeValue {
        self.value.into_runtime_value()
    }

    fn presentation_input(
        &self,
    ) -> Result<Option<BundlePresentationInput>, BundleViewEventDispatchError> {
        match self.value {
            RuntimeDialogueActionValue::None => Ok(None),
            RuntimeDialogueActionValue::Advance(target) => {
                let target = arcweft_view::DialogueAdvanceTarget::new(
                    arcweft_view::DialoguePresentationId::new(target.dialogue),
                    arcweft_view::DialogueEntryId::new(target.entry),
                    arcweft_view::DialogueInstanceId::new(target.instance),
                    arcweft_view::DialogueStageIndex::new(target.stage),
                    arcweft_view::DialogueRevision::new(target.revision),
                );
                Ok(Some(BundlePresentationInput::advance_dialogue(target)))
            }
        }
    }
}

pub(crate) fn reconciled_root_handles_for_restore<'a>(
    handles: &[PresentationHandleRecord],
    dialogue: impl IntoIterator<Item = (PresentationHandleId, &'a ViewId)>,
) -> Result<Vec<PresentationHandleRecord>, BundleViewAxisSeedError> {
    let mut reconciled = handles
        .iter()
        .cloned()
        .map(|record| (record.id.clone(), record))
        .collect::<BTreeMap<_, _>>();
    for (handle, view) in dialogue {
        let record = PresentationHandleRecord::new(
            handle.clone(),
            arcweft_interaction_model::presentation::PresentationResourceKind::View,
            view.as_str().to_owned(),
            Some("dialogue".to_owned()),
            crate::presentation_handles::PresentationResourceState::Mounted,
            None,
            0,
        );
        if reconciled.insert(handle.clone(), record).is_some() {
            return Err(BundleViewAxisSeedError::SnapshotRootHandleCollision { handle });
        }
    }
    Ok(reconciled.into_values().collect())
}

fn validated_initialized_slots(
    kind: &'static str,
    slots: &[u16],
    types: &[FxRuntimeType],
) -> Result<BTreeSet<u16>, BundleViewRuntimeError> {
    let mut validated = BTreeSet::new();
    for slot in slots {
        if usize::from(*slot) >= types.len() || !validated.insert(*slot) {
            return Err(BundleViewRuntimeError::InvalidInitializedSlot { kind, slot: *slot });
        }
    }
    Ok(validated)
}

fn deterministic_mount_seed(
    handle: &PresentationHandleId,
    path: &BundleViewInstancePath,
    definition: &ViewId,
) -> u64 {
    let mut transcript = b"arcweft.view-mount.v1".to_vec();
    append_seed_part(&mut transcript, handle.as_str().as_bytes());
    append_seed_part(&mut transcript, definition.as_str().as_bytes());
    for segment in path.segments() {
        match segment {
            BundleViewInstancePathSegment::Call { site, authored_key } => {
                transcript.push(0);
                transcript.extend_from_slice(site.as_bytes());
                match authored_key {
                    Some(key) => {
                        transcript.push(1);
                        transcript.extend_from_slice(&key.to_le_bytes());
                    }
                    None => transcript.push(0),
                }
            }
            BundleViewInstancePathSegment::Repeat { site, key } => {
                transcript.push(1);
                transcript.extend_from_slice(site.as_bytes());
                transcript.extend_from_slice(&key.identity_bytes());
            }
        }
    }
    let bytes = BundleDigest::of(&transcript).as_bytes();
    u64::from_le_bytes(
        bytes[..8]
            .try_into()
            .expect("digest prefix has eight bytes"),
    )
}

fn append_seed_part(transcript: &mut Vec<u8>, bytes: &[u8]) {
    transcript.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    transcript.extend_from_slice(bytes);
}
