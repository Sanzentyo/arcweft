//! Portable, input-gated dialogue playback through authored View mounts.

mod backlog;
mod store;

use arcweft_core::plan::RuntimeLineId;
use arcweft_core::runtime_id::{DialogueActivationId, RuntimePersistentFiberId};
use arcweft_core::step::RuntimeDialogueContentEventKind;
use arcweft_core::time::LogicalDuration;
use arcweft_id::presentation::PresentationHandleId;
use arcweft_id::view::ViewId;
use arcweft_presentation::fx::{FxApplication, FxInstanceIdentity, FxInstanceOwnerKey};
use arcweft_text_model::{LineDisplayFrame, LineDisplayStage, RichTextRange};
use serde::{Deserialize, Serialize};

pub use arcweft_view::{
    DialogueAdvanceTarget, DialogueEntryId, DialogueInstanceId, DialoguePresentationId,
    DialogueRevision, DialogueStageIndex,
};
pub use backlog::{DialogueBacklogPage, DialogueBacklogRow, DialogueBacklogRuby};
pub use store::{DialoguePresentationStore, DialoguePresentationStoreError};

/// Authored View definition selected for a dialogue presentation.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct DialogueViewDefinition(ViewId);

impl DialogueViewDefinition {
    #[must_use]
    pub const fn new(value: ViewId) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn view_id(&self) -> &ViewId {
        &self.0
    }
}

/// Zero-based logical page within one dialogue occurrence.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(transparent)]
pub struct DialoguePageIndex(u32);

impl DialoguePageIndex {
    #[must_use]
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    pub(super) fn from_usize(value: usize) -> Option<Self> {
        u32::try_from(value).ok().map(Self)
    }
}

/// Stable identity record exposed to the authored `DialogueView` parameter.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DialogueViewOccurrence {
    pub presentation: DialoguePresentationId,
    pub entry: DialogueEntryId,
    pub instance: DialogueInstanceId,
}

/// Current input-gated page/stage record exposed to an authored dialogue View.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DialogueViewStage {
    pub index: DialogueStageIndex,
    pub page: DialoguePageIndex,
    pub stage_count: u64,
    pub page_count: u64,
}

/// Deterministic logical reveal state exposed independently from renderer pixels.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DialogueViewReveal {
    /// Logical progress in thousandths, in the inclusive range `0..=1000`.
    pub progress_milli: u16,
    pub complete: bool,
}

impl DialogueViewReveal {
    #[must_use]
    pub const fn pending() -> Self {
        Self {
            progress_milli: 0,
            complete: false,
        }
    }

    #[must_use]
    pub const fn complete() -> Self {
        Self {
            progress_milli: 1_000,
            complete: true,
        }
    }

    #[must_use]
    pub const fn from_progress(progress_milli: u16, complete: bool) -> Self {
        Self {
            progress_milli,
            complete,
        }
    }
}

/// Stale-safe primary action carried by the authored dialogue View parameter.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DialogueViewPrimaryAction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<DialogueAdvanceTarget>,
}

/// Complete typed non-text state supplied to one authored dialogue View mount.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DialogueViewState {
    /// True after an earlier accepted advance of this stable line.
    pub read: bool,
    pub occurrence: DialogueViewOccurrence,
    pub stage: DialogueViewStage,
    pub reveal: DialogueViewReveal,
    pub primary_action: DialogueViewPrimaryAction,
}

/// Presentation-level input consumed before runtime input routing.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BundlePresentationInput {
    CompleteDialogueReveal { target: DialogueAdvanceTarget },
    AdvanceDialogue { target: DialogueAdvanceTarget },
}

impl BundlePresentationInput {
    #[must_use]
    pub const fn complete_dialogue_reveal(target: DialogueAdvanceTarget) -> Self {
        Self::CompleteDialogueReveal { target }
    }

    #[must_use]
    pub const fn advance_dialogue(target: DialogueAdvanceTarget) -> Self {
        Self::AdvanceDialogue { target }
    }
}

/// How an internal dialogue stage transition changes the visible page.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DialogueStageAdvanceKind {
    ContinuePage,
    NextPage,
}

/// Reason a targeted dialogue advance was not accepted.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DialogueAdvanceRejection {
    NoDialogue,
    UnknownPresentation,
    StaleEntry,
    StaleRevision,
    NotWaiting,
    StaleInstance,
    StaleStage,
    InvalidStage,
    RevealAlreadyComplete,
    RevisionExhausted,
}

/// Deterministic result of routing one dialogue progression request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BundlePresentationTransition {
    DialogueRevealCompleted {
        target: DialogueAdvanceTarget,
        revision: DialogueRevision,
    },
    StageAdvanced {
        target: DialogueAdvanceTarget,
        revision: DialogueRevision,
        from: DialogueStageIndex,
        to: DialogueStageIndex,
        page: DialoguePageIndex,
        advance: DialogueStageAdvanceKind,
    },
    RuntimeLineAdvanceQueued {
        target: DialogueAdvanceTarget,
        revision: DialogueRevision,
        line: RuntimeLineId,
    },
    DialogueAdvanceRejected {
        target: Option<DialogueAdvanceTarget>,
        reason: DialogueAdvanceRejection,
    },
}

/// Ordered update to a dialogue target owned by one persistent runtime fiber.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DialoguePresentationOperation<F = LineDisplayFrame> {
    Append {
        activation: DialogueActivationId,
        frame: F,
    },
    Replace {
        activation: DialogueActivationId,
        frame: F,
    },
    Clear {
        owner: RuntimePersistentFiberId,
    },
    Abandon {
        activation: DialogueActivationId,
    },
}

impl DialoguePresentationOperation {
    #[must_use]
    pub fn append(activation: DialogueActivationId, frame: LineDisplayFrame) -> Self {
        Self::Append { activation, frame }
    }

    #[must_use]
    pub fn replace(activation: DialogueActivationId, frame: LineDisplayFrame) -> Self {
        Self::Replace { activation, frame }
    }

    #[must_use]
    pub const fn clear(owner: RuntimePersistentFiberId) -> Self {
        Self::Clear { owner }
    }
}

/// One retained dialogue occurrence evaluated as its own authored View mount.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct DialogueEntryState<F = LineDisplayFrame> {
    pub(super) activation: DialogueActivationId,
    pub(super) id: DialogueEntryId,
    pub(super) instance: DialogueInstanceId,
    pub(super) stage: DialogueStageIndex,
    pub(super) waiting_for_advance: bool,
    pub(super) reveal_elapsed: LogicalDuration,
    pub(super) reveal_complete: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) skipped_backlog_text: Vec<RichTextRange>,
    pub(super) revealed_content_events: std::collections::BTreeSet<RuntimeDialogueContentEventKind>,
    pub(super) frame: F,
}

impl<F> DialogueEntryState<F> {
    #[must_use]
    pub const fn frame(&self) -> &F {
        &self.frame
    }

    /// Stable root handle used by the shared authored View runtime.
    ///
    /// # Panics
    ///
    /// Panics only if the decimal representation of a `u64` ceases to satisfy
    /// the presentation-handle token grammar.
    #[must_use]
    pub fn view_handle_id(&self) -> PresentationHandleId {
        PresentationHandleId::try_new(format!("dialogue.{}", self.instance.get()))
            .expect("numeric dialogue occurrence ids form valid presentation handle ids")
    }
}

impl DialogueEntryState {
    #[must_use]
    pub const fn activation(&self) -> &DialogueActivationId {
        &self.activation
    }

    #[must_use]
    pub const fn reveal_elapsed(&self) -> LogicalDuration {
        self.reveal_elapsed
    }

    #[must_use]
    pub fn reveal_is_complete(&self) -> bool {
        self.reveal_evaluation()
            .is_some_and(|reveal| reveal.is_complete())
    }

    /// Semantic completion retained independently of an elapsed-time sample.
    #[must_use]
    pub const fn reveal_policy(&self) -> arcweft_text_model::DialogueRevealPolicy {
        arcweft_text_model::DialogueRevealPolicy {
            complete_stage: self.reveal_complete,
            instant_characters: false,
        }
    }
    #[must_use]
    pub const fn id(&self) -> DialogueEntryId {
        self.id
    }

    #[must_use]
    pub const fn instance(&self) -> DialogueInstanceId {
        self.instance
    }

    #[must_use]
    pub const fn stage_index(&self) -> DialogueStageIndex {
        self.stage
    }

    #[must_use]
    pub fn current_stage(&self) -> Option<LineDisplayStage<'_>> {
        self.stage
            .as_usize()
            .and_then(|index| self.frame.stage(index))
    }

    #[must_use]
    pub fn reveal_evaluation(&self) -> Option<arcweft_text_model::DialogueRevealEvaluation> {
        let stage = self.current_stage()?;
        Some(arcweft_text_model::evaluate_dialogue_reveal(
            stage.text(),
            &stage.text_runs(),
            &stage.controls(),
            stage.reveal_start(),
            self.reveal_policy(),
            self.reveal_elapsed.into(),
        ))
    }

    /// Derives stage-independent identity for one Fx application in this occurrence.
    #[must_use]
    pub fn fx_instance_identity(
        &self,
        dialogue: DialoguePresentationId,
        application: &FxApplication,
    ) -> FxInstanceIdentity {
        let mut canonical = Vec::new();
        canonical.push(1);
        canonical.extend_from_slice(&dialogue.get().to_le_bytes());
        canonical.extend_from_slice(&self.id.get().to_le_bytes());
        canonical.extend_from_slice(&self.instance.get().to_le_bytes());
        let path_len = u64::try_from(self.frame.line.path().segments().len())
            .expect("a runtime line path length fits the canonical owner key");
        canonical.extend_from_slice(&path_len.to_le_bytes());
        for segment in self.frame.line.path().segments() {
            let bytes = segment.as_str().as_bytes();
            let length = u64::try_from(bytes.len())
                .expect("a runtime line path segment length fits the canonical owner key");
            canonical.extend_from_slice(&length.to_le_bytes());
            canonical.extend_from_slice(bytes);
        }
        application.instance_identity(FxInstanceOwnerKey::from_dialogue_canonical_bytes(
            &canonical,
        ))
    }

    #[must_use]
    pub fn page_index(&self) -> Option<DialoguePageIndex> {
        self.current_stage()
            .and_then(|stage| DialoguePageIndex::from_usize(stage.page_index()))
    }

    #[must_use]
    pub fn page_count(&self) -> usize {
        self.frame.page_count()
    }

    #[must_use]
    pub const fn is_waiting_for_advance(&self) -> bool {
        self.waiting_for_advance
    }

    pub(super) fn advance_stage(
        &mut self,
    ) -> Option<(
        DialogueStageIndex,
        DialogueStageIndex,
        DialoguePageIndex,
        DialogueStageAdvanceKind,
    )> {
        let from = self.stage;
        let from_page = self.page_index()?;
        let to = from.next()?;
        let next_stage = to.as_usize().and_then(|index| self.frame.stage(index))?;
        let page = DialoguePageIndex::from_usize(next_stage.page_index())?;
        let start = next_stage.text_range().start;
        let previous = self.current_stage()?.text_range();
        if start > previous.start {
            let visible_end = previous.start + self.reveal_evaluation()?.visible_end();
            if visible_end < start {
                self.skipped_backlog_text
                    .push(RichTextRange::new(visible_end, start));
            }
        }
        self.stage = to;
        self.reveal_elapsed = LogicalDuration::from_nanos(0);
        self.reveal_complete = false;
        let advance = if page == from_page {
            DialogueStageAdvanceKind::ContinuePage
        } else {
            DialogueStageAdvanceKind::NextPage
        };
        Some((from, to, page, advance))
    }
}

/// Persistent dialogue history for a runtime target, with the current View definition.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct DialoguePresentation<F = LineDisplayFrame> {
    pub(super) id: DialoguePresentationId,
    pub(super) view: DialogueViewDefinition,
    pub(super) revision: DialogueRevision,
    pub(super) entries: Vec<DialogueEntryState<F>>,
    pub(super) active: Option<DialogueEntryId>,
}

impl<F> DialoguePresentation<F> {
    #[must_use]
    pub fn entries(&self) -> &[DialogueEntryState<F>] {
        &self.entries
    }

    #[must_use]
    pub const fn view(&self) -> &DialogueViewDefinition {
        &self.view
    }

    #[must_use]
    pub fn active_entry(&self) -> Option<&DialogueEntryState<F>> {
        let active = self.active?;
        self.entries.iter().find(|entry| entry.id == active)
    }
}

impl DialoguePresentation {
    #[must_use]
    pub const fn id(&self) -> DialoguePresentationId {
        self.id
    }

    #[must_use]
    pub const fn revision(&self) -> DialogueRevision {
        self.revision
    }

    #[must_use]
    pub const fn active_entry_id(&self) -> Option<DialogueEntryId> {
        self.active
    }

    #[must_use]
    pub fn advance_target(&self) -> Option<DialogueAdvanceTarget> {
        let entry = self.active_entry()?;
        entry.waiting_for_advance.then(|| {
            DialogueAdvanceTarget::new(
                self.id,
                entry.id,
                entry.instance,
                entry.stage,
                self.revision,
            )
        })
    }

    pub(super) fn bump_revision(&mut self) -> Result<(), DialoguePresentationStoreError> {
        self.revision = self
            .revision
            .next()
            .ok_or(DialoguePresentationStoreError::RevisionExhausted { dialogue: self.id })?;
        Ok(())
    }
}

/// Borrowed typed input supplied to one authored dialogue View occurrence.
#[derive(Clone, Debug)]
pub struct DialogueViewInput<'a> {
    pub handle: PresentationHandleId,
    pub view: &'a ViewId,
    pub frame: &'a LineDisplayFrame,
    pub state: DialogueViewState,
}
