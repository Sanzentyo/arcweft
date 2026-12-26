use super::backlog::DialogueBacklogArchive;
use super::{
    BundlePresentationTransition, DialogueAdvanceRejection, DialogueAdvanceTarget, DialogueEntryId,
    DialogueEntryState, DialogueInstanceId, DialoguePageIndex, DialoguePresentation,
    DialoguePresentationId, DialoguePresentationOperation, DialogueRevision,
    DialogueStageAdvanceKind, DialogueStageIndex, DialogueViewDefinition, DialogueViewInput,
    DialogueViewOccurrence, DialogueViewPrimaryAction, DialogueViewReveal, DialogueViewStage,
    DialogueViewState,
};
use arcweft_character::id::CharacterId;
use arcweft_core::plan::RuntimeLineId;
use arcweft_core::runtime_id::{DialogueActivationId, RuntimePersistentFiberId};
use arcweft_core::step::RuntimeDialogueContentEvent;
use arcweft_text_model::DialogueContentCatalog;
use arcweft_text_model::{LineDisplayFrame, LineDisplayStage, RichTextControl};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use thiserror::Error;

/// Runtime-driver-owned dialogue histories indexed by their persistent fiber owners.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DialoguePresentationStore<F = LineDisplayFrame> {
    read_lines: Arc<BTreeSet<RuntimeLineId>>,
    presentations: BTreeMap<DialoguePresentationId, DialoguePresentation<F>>,
    owners: BTreeMap<RuntimePersistentFiberId, DialoguePresentationId>,
    next_presentation_id: u64,
    next_entry_id: u64,
    next_dialogue_instance_id: u64,
    #[serde(default, skip_serializing_if = "DialogueBacklogArchive::is_empty")]
    pub(super) backlog: DialogueBacklogArchive,
}

impl<F> Default for DialoguePresentationStore<F> {
    fn default() -> Self {
        Self {
            read_lines: Arc::default(),
            presentations: BTreeMap::new(),
            owners: BTreeMap::new(),
            next_presentation_id: 0,
            next_entry_id: 0,
            next_dialogue_instance_id: 0,
            backlog: DialogueBacklogArchive::default(),
        }
    }
}

impl DialoguePresentation {
    fn select_entry(
        &mut self,
        selected: Option<DialogueEntryId>,
    ) -> Result<(), DialoguePresentationStoreError> {
        if self.active == selected {
            return Ok(());
        }
        if let Some(id) = selected {
            let entry = self
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .ok_or_else(|| DialoguePresentationStoreError::InvalidSnapshot {
                    message: format!(
                        "dialogue presentation {:?} cannot select unknown entry {id:?}",
                        self.id
                    ),
                })?;
            self.view = DialogueViewDefinition::new(entry.frame.effective.view().clone());
        }
        if let Some(previous) = self.active
            && let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == previous)
        {
            entry.waiting_for_advance = false;
        }
        self.active = selected;
        Ok(())
    }
}

impl<F> DialoguePresentationStore<F> {
    /// Only accepted final-page advances of explicitly identified lines contribute.
    pub fn has_read(&self, line: &RuntimeLineId) -> bool {
        self.read_lines.contains(line)
    }

    pub fn read_lines(&self) -> impl ExactSizeIterator<Item = &RuntimeLineId> {
        self.read_lines.iter()
    }

    pub(crate) fn inherit_read_lines(&mut self, previous: &Self, catalog: &DialogueContentCatalog) {
        self.read_lines = Arc::clone(&previous.read_lines);
        if !self
            .read_lines
            .iter()
            .all(|line| catalog.accepts_read_key(line))
        {
            Arc::make_mut(&mut self.read_lines).retain(|line| catalog.accepts_read_key(line));
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &DialoguePresentation<F>> {
        self.presentations.values()
    }

    pub(crate) fn view_root_handles(
        &self,
    ) -> impl Iterator<
        Item = (
            arcweft_id::presentation::PresentationHandleId,
            &arcweft_id::view::ViewId,
        ),
    > {
        self.iter().filter_map(|dialogue| {
            Some((
                dialogue.active_entry()?.view_handle_id(),
                dialogue.view().view_id(),
            ))
        })
    }

    pub(crate) fn try_map_frames<T, E>(
        self,
        map: &mut impl FnMut(F) -> Result<T, E>,
    ) -> Result<DialoguePresentationStore<T>, E> {
        Ok(DialoguePresentationStore {
            presentations: self
                .presentations
                .into_iter()
                .map(|(id, presentation)| {
                    Ok((
                        id,
                        DialoguePresentation {
                            id: presentation.id,
                            view: presentation.view,
                            revision: presentation.revision,
                            active: presentation.active,
                            entries: presentation
                                .entries
                                .into_iter()
                                .map(|entry| {
                                    Ok(DialogueEntryState {
                                        activation: entry.activation,
                                        id: entry.id,
                                        instance: entry.instance,
                                        stage: entry.stage,
                                        waiting_for_advance: entry.waiting_for_advance,
                                        reveal_elapsed: entry.reveal_elapsed,
                                        reveal_complete: entry.reveal_complete,
                                        skipped_backlog_text: entry.skipped_backlog_text,
                                        revealed_content_events: entry.revealed_content_events,
                                        frame: map(entry.frame)?,
                                    })
                                })
                                .collect::<Result<_, E>>()?,
                        },
                    ))
                })
                .collect::<Result<_, E>>()?,
            read_lines: self.read_lines,
            owners: self.owners,
            next_presentation_id: self.next_presentation_id,
            next_entry_id: self.next_entry_id,
            next_dialogue_instance_id: self.next_dialogue_instance_id,
            backlog: self.backlog,
        })
    }
}

impl DialoguePresentationStore<arcweft_text_model::LineDisplayFrameSnapshot> {
    /// Captures complete occurrence state with inert frame values.
    pub fn from_live(
        store: &DialoguePresentationStore,
        owner: Option<&arcweft_core::task::RuntimeProgramOwner>,
        schema: Option<&arcweft_dialogue::CharacterDialogueRuntimeSchema>,
    ) -> Result<Self, String> {
        let mut admission = match owner {
            Some(owner) => arcweft_core::value::RuntimeRetainedValueAdmission::for_program(
                owner.clone(),
                arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
            ),
            None => arcweft_core::value::RuntimeRetainedValueAdmission::standalone(
                arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
            ),
        };
        for dialogue in store.iter() {
            for entry in dialogue.entries() {
                entry.frame().admit_retained_metadata(&mut admission)?;
            }
        }
        for dialogue in store.iter() {
            for entry in dialogue.entries() {
                entry
                    .frame()
                    .admit_retained_values(&mut admission, schema)?;
            }
        }
        store.validate().map_err(|error| error.to_string())?;
        store.clone().try_map_frames(&mut |frame| {
            arcweft_text_model::LineDisplayFrameSnapshot::from_live(&frame, owner, schema)
        })
    }

    /// Restores frames under the original program before publishing a store.
    pub fn into_live(
        self,
        owner: Option<&arcweft_core::task::RuntimeProgramOwner>,
        schema: Option<&arcweft_dialogue::CharacterDialogueRuntimeSchema>,
    ) -> Result<DialoguePresentationStore, String> {
        let mut admission = match owner {
            Some(owner) => arcweft_core::value::RuntimeRetainedValueAdmission::for_program(
                owner.clone(),
                arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
            ),
            None => arcweft_core::value::RuntimeRetainedValueAdmission::standalone(
                arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
            ),
        };
        for dialogue in self.iter() {
            for entry in dialogue.entries() {
                entry.frame().admit_retained_metadata(&mut admission)?;
            }
        }
        for dialogue in self.iter() {
            for entry in dialogue.entries() {
                entry
                    .frame()
                    .admit_retained_values(&mut admission, schema)?;
            }
        }
        let store = self.try_map_frames(&mut |frame| frame.into_live(owner, schema))?;
        store.validate().map_err(|error| error.to_string())?;
        Ok(store)
    }
}

fn dialogue_reveal_view(
    entry: &DialogueEntryState,
    stage: LineDisplayStage<'_>,
) -> DialogueViewReveal {
    let Some(reveal) = entry.reveal_evaluation() else {
        return DialogueViewReveal::pending();
    };
    let start = stage.reveal_start().min(stage.text().len());
    let total = stage.text().len().saturating_sub(start);
    let visible = reveal.visible_end().saturating_sub(start).min(total);
    let progress = if total == 0 {
        1_000
    } else {
        let value = (visible as u128 * 1_000) / total as u128;
        u16::try_from(value).unwrap_or(1_000)
    };
    DialogueViewReveal::from_progress(progress, reveal.is_complete())
}

/// Failure to apply or restore persistent dialogue View state.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum DialoguePresentationStoreError {
    #[error("dialogue {identity} identity allocator is exhausted")]
    IdentityExhausted { identity: &'static str },
    #[error("dialogue presentation {dialogue:?} revision is exhausted")]
    RevisionExhausted { dialogue: DialoguePresentationId },
    #[error("dialogue reveal logical clock overflowed for entry {entry:?}")]
    RevealClockOverflow { entry: DialogueEntryId },
    #[error("dialogue activation {activation:?} is not retained")]
    UnknownActivation { activation: DialogueActivationId },
    #[error("invalid dialogue presentation snapshot: {message}")]
    InvalidSnapshot { message: String },
}

enum DialogueAdvanceOutcome {
    Stage {
        revision: DialogueRevision,
        from: DialogueStageIndex,
        to: DialogueStageIndex,
        page: DialoguePageIndex,
        advance: DialogueStageAdvanceKind,
    },
    Line {
        revision: DialogueRevision,
        line: RuntimeLineId,
        activation: DialogueActivationId,
    },
}

impl DialoguePresentationStore {
    #[must_use]
    pub fn len(&self) -> usize {
        self.presentations.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.presentations.is_empty()
    }

    #[must_use]
    pub fn get(&self, id: DialoguePresentationId) -> Option<&DialoguePresentation> {
        self.presentations.get(&id)
    }

    #[must_use]
    pub fn get_by_owner(&self, owner: RuntimePersistentFiberId) -> Option<&DialoguePresentation> {
        self.owners
            .get(&owner)
            .and_then(|id| self.presentations.get(id))
    }

    /// Returns the newest active dialogue occurrence across all authored Views.
    #[must_use]
    pub fn latest_active(&self) -> Option<(&DialoguePresentation, &DialogueEntryState)> {
        self.presentations
            .values()
            .filter_map(|dialogue| dialogue.active_entry().map(|entry| (dialogue, entry)))
            .max_by_key(|(_, entry)| entry.instance)
    }

    pub fn waiting_entries(
        &self,
    ) -> impl Iterator<Item = (&DialoguePresentation, &DialogueEntryState)> {
        self.presentations.values().filter_map(|dialogue| {
            dialogue
                .active_entry()
                .filter(|entry| entry.waiting_for_advance)
                .map(|entry| (dialogue, entry))
        })
    }

    /// Resolves the exact dialogue occurrence observed with an input action.
    /// Unlike an advance, cancellation remains valid while content is revealing.
    pub(crate) fn resolve_input_action_activation(
        &self,
        target: DialogueAdvanceTarget,
    ) -> Result<DialogueActivationId, DialogueAdvanceRejection> {
        let dialogue = self
            .presentations
            .get(&target.dialogue)
            .ok_or(DialogueAdvanceRejection::UnknownPresentation)?;
        if dialogue.revision != target.revision {
            return Err(DialogueAdvanceRejection::StaleRevision);
        }
        if dialogue.active != Some(target.entry) {
            return Err(DialogueAdvanceRejection::StaleEntry);
        }
        let entry = dialogue
            .entries
            .iter()
            .find(|entry| entry.id == target.entry)
            .ok_or(DialogueAdvanceRejection::StaleEntry)?;
        if entry.instance != target.instance {
            return Err(DialogueAdvanceRejection::StaleInstance);
        }
        if entry.stage != target.stage {
            return Err(DialogueAdvanceRejection::StaleStage);
        }
        if entry.current_stage().is_none() {
            return Err(DialogueAdvanceRejection::InvalidStage);
        }
        Ok(entry.activation)
    }

    /// Emits each typed mark/effect coordinate exactly once when its authored
    /// stage first becomes current. Semantic reveal is stage-based and
    /// independent from renderer-local typewriter timing, so an instant visual
    /// reveal follows the same deterministic event path.
    pub(crate) fn take_reached_content_events(&mut self) -> Vec<RuntimeDialogueContentEvent> {
        let mut events = Vec::new();
        for dialogue in self.presentations.values_mut() {
            let Some(active) = dialogue.active else {
                continue;
            };
            let Some(entry) = dialogue.entries.iter_mut().find(|entry| entry.id == active) else {
                continue;
            };
            let Some(reveal) = entry.reveal_evaluation() else {
                continue;
            };
            for &kind in reveal.reached_content_events() {
                if entry.revealed_content_events.insert(kind) {
                    events.push(RuntimeDialogueContentEvent::new(entry.activation, kind));
                }
            }
        }
        events
    }

    pub(crate) fn advance_reveal(
        &mut self,
        dt: arcweft_core::time::LogicalDuration,
    ) -> Result<(), DialoguePresentationStoreError> {
        let mut next = self.clone();
        for dialogue in next.presentations.values_mut() {
            let Some(active) = dialogue.active else {
                continue;
            };
            let Some(entry) = dialogue.entries.iter_mut().find(|entry| entry.id == active) else {
                continue;
            };
            if entry.reveal_complete {
                continue;
            }
            entry.reveal_elapsed = entry
                .reveal_elapsed
                .checked_add(dt)
                .ok_or(DialoguePresentationStoreError::RevealClockOverflow { entry: entry.id })?;
        }
        *self = next;
        Ok(())
    }

    pub(crate) fn complete_reveal(
        &mut self,
        target: DialogueAdvanceTarget,
    ) -> BundlePresentationTransition {
        match self.complete_reveal_target(target) {
            Ok(revision) => {
                BundlePresentationTransition::DialogueRevealCompleted { target, revision }
            }
            Err(reason) => BundlePresentationTransition::DialogueAdvanceRejected {
                target: Some(target),
                reason,
            },
        }
    }

    /// Re-resolves every retained frame's presentation name in one atomic store update.
    ///
    /// The resolver receives only the typed Character identity retained by the
    /// frame. Any lookup or revision failure leaves the live store unchanged.
    pub(crate) fn reproject_character_display_names(
        &mut self,
        mut resolve: impl FnMut(&CharacterId) -> Result<String, String>,
    ) -> Result<bool, DialoguePresentationStoreError> {
        let mut next = self.clone();
        let mut changed = false;
        for dialogue in next.presentations.values_mut() {
            let mut dialogue_changed = false;
            for entry in &mut dialogue.entries {
                let display_name = resolve(&entry.frame.character.id).map_err(|message| {
                    DialoguePresentationStoreError::InvalidSnapshot {
                        message: format!(
                            "dialogue entry {:?} Character presentation reprojection failed: {message}",
                            entry.id
                        ),
                    }
                })?;
                if entry.frame.character.display_name != display_name {
                    entry.frame.character.display_name = display_name;
                    dialogue_changed = true;
                }
            }
            if dialogue_changed {
                dialogue.bump_revision()?;
                changed = true;
            }
        }
        if changed {
            next.validate()?;
            *self = next;
        }
        Ok(changed)
    }

    /// Supplies the current occurrence of each runtime target to the View evaluator.
    ///
    /// # Panics
    ///
    /// Panics only on a Rust target whose addressable `usize` range exceeds
    /// the serialized `u64` count contract.
    pub fn view_inputs(&self) -> Vec<DialogueViewInput<'_>> {
        self.presentations
            .values()
            .filter_map(|dialogue| {
                let entry = dialogue.active_entry()?;
                let stage = entry.current_stage()?;
                Some(DialogueViewInput {
                    handle: entry.view_handle_id(),
                    view: dialogue.view.view_id(),
                    frame: &entry.frame,
                    state: DialogueViewState {
                        read: self.has_read(&entry.frame.line),
                        occurrence: DialogueViewOccurrence {
                            presentation: dialogue.id,
                            entry: entry.id,
                            instance: entry.instance,
                        },
                        stage: DialogueViewStage {
                            index: entry.stage,
                            page: DialoguePageIndex::from_usize(stage.page_index())?,
                            stage_count: u64::try_from(entry.frame.stage_count())
                                .expect("View runtime targets have at most u64 addressable stages"),
                            page_count: u64::try_from(entry.frame.page_count())
                                .expect("View runtime targets have at most u64 addressable pages"),
                        },
                        reveal: dialogue_reveal_view(entry, stage),
                        primary_action: DialogueViewPrimaryAction {
                            target: dialogue.advance_target(),
                        },
                    },
                })
            })
            .collect()
    }

    /// Applies append, replace, and clear operations in authored order.
    ///
    /// Identity or revision failure leaves the live store unchanged.
    pub fn apply_operations(
        &mut self,
        operations: &[DialoguePresentationOperation],
    ) -> Result<(), DialoguePresentationStoreError> {
        let mut next = self.clone();
        for operation in operations {
            next.apply_operation(operation)?;
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Selects the exact occurrence of its runtime target and clears actionable
    /// state in every other target.
    pub fn synchronize_waiting_activation(
        &mut self,
        activation: Option<&DialogueActivationId>,
    ) -> Result<(), DialoguePresentationStoreError> {
        let selected = activation.and_then(|activation| {
            let dialogue = self.get_by_owner(activation.owner_fiber())?;
            let entry = dialogue
                .entries
                .iter()
                .find(|entry| &entry.activation == activation)?;
            Some((dialogue.id, entry.id))
        });
        if selected.is_none()
            && let Some(activation) = activation
        {
            return Err(DialoguePresentationStoreError::UnknownActivation {
                activation: *activation,
            });
        }
        let mut next = self.clone();
        for dialogue in next.presentations.values_mut() {
            let selected_entry = selected
                .filter(|(selected_dialogue, _)| *selected_dialogue == dialogue.id)
                .map(|(_, entry)| entry);
            let mut changed = false;
            if let Some(entry) = selected_entry
                && dialogue.active != Some(entry)
            {
                dialogue.select_entry(Some(entry))?;
                changed = true;
            }
            for entry in &mut dialogue.entries {
                let waiting = selected_entry == Some(entry.id);
                if entry.waiting_for_advance != waiting {
                    entry.waiting_for_advance = waiting;
                    changed = true;
                }
            }
            if changed {
                dialogue.bump_revision()?;
            }
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    pub(crate) fn advance_dialogue(
        &mut self,
        target: DialogueAdvanceTarget,
        catalog: &DialogueContentCatalog,
    ) -> (BundlePresentationTransition, Option<DialogueActivationId>) {
        match self.advance_target(target) {
            Ok(DialogueAdvanceOutcome::Stage {
                revision,
                from,
                to,
                page,
                advance,
            }) => (
                BundlePresentationTransition::StageAdvanced {
                    target,
                    revision,
                    from,
                    to,
                    page,
                    advance,
                },
                None,
            ),
            Ok(DialogueAdvanceOutcome::Line {
                revision,
                line,
                activation,
            }) => {
                if !self.has_read(&line) && catalog.accepts_read_key(&line) {
                    Arc::make_mut(&mut self.read_lines).insert(line.clone());
                }
                (
                    BundlePresentationTransition::RuntimeLineAdvanceQueued {
                        target,
                        revision,
                        line,
                    },
                    Some(activation),
                )
            }
            Err(reason) => (
                BundlePresentationTransition::DialogueAdvanceRejected {
                    target: Some(target),
                    reason,
                },
                None,
            ),
        }
    }

    /// Validates persisted indexes, allocator cursors, frames, and active entries.
    pub fn validate(&self) -> Result<(), DialoguePresentationStoreError> {
        if self.owners.len() != self.presentations.len() {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: "dialogue owner index and presentation table have different lengths"
                    .to_owned(),
            });
        }
        let mut presentations = BTreeSet::new();
        let mut entry_ids = BTreeSet::new();
        let mut instances = BTreeSet::new();
        let mut activations = BTreeSet::new();
        for (&owner, &id) in &self.owners {
            if !presentations.insert(id) {
                return Err(DialoguePresentationStoreError::InvalidSnapshot {
                    message: format!("dialogue presentation {id:?} has more than one fiber owner"),
                });
            }
            let dialogue =
                self.get(id)
                    .ok_or_else(|| DialoguePresentationStoreError::InvalidSnapshot {
                        message: format!(
                            "dialogue owner {owner:?} has an unknown presentation {id:?}"
                        ),
                    })?;
            Self::validate_presentation_record(
                owner,
                id,
                dialogue,
                &mut entry_ids,
                &mut instances,
                &mut activations,
            )?;
        }
        Self::validate_cursor(
            "presentation",
            self.next_presentation_id,
            self.presentations.keys().map(|id| id.get()).max(),
        )?;
        Self::validate_cursor(
            "entry",
            self.next_entry_id,
            entry_ids.iter().map(|id| id.get()).max(),
        )?;
        if !self
            .backlog
            .validate(&instances, self.next_dialogue_instance_id)
        {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: "retired dialogue backlog has invalid text, identities, or capacity"
                    .to_owned(),
            });
        }
        Self::validate_cursor(
            "occurrence",
            self.next_dialogue_instance_id,
            instances.iter().map(|id| id.get()).max(),
        )
    }

    fn validate_presentation_record(
        owner: RuntimePersistentFiberId,
        id: DialoguePresentationId,
        dialogue: &DialoguePresentation,
        entry_ids: &mut BTreeSet<DialogueEntryId>,
        instances: &mut BTreeSet<DialogueInstanceId>,
        activations: &mut BTreeSet<DialogueActivationId>,
    ) -> Result<(), DialoguePresentationStoreError> {
        if id != dialogue.id {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: format!(
                    "dialogue table key {id:?} does not match its stored presentation id"
                ),
            });
        }
        if dialogue.entries.is_empty() != dialogue.active.is_none() {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: format!(
                    "dialogue presentation {id:?} must have exactly one active entry when non-empty"
                ),
            });
        }
        if dialogue.active.is_some() {
            let active = dialogue.active_entry().ok_or_else(|| {
                DialoguePresentationStoreError::InvalidSnapshot {
                    message: format!("dialogue presentation {id:?} has an unknown active entry"),
                }
            })?;
            if active.frame.effective.view() != dialogue.view.view_id() {
                return Err(DialoguePresentationStoreError::InvalidSnapshot {
                    message: format!(
                        "dialogue presentation {id:?} View differs from its active entry"
                    ),
                });
            }
        }
        for entry in &dialogue.entries {
            if entry.activation.owner_fiber() != owner {
                return Err(DialoguePresentationStoreError::InvalidSnapshot {
                    message: format!("dialogue entry {:?} belongs to a different fiber", entry.id),
                });
            }
            Self::validate_entry_record(dialogue, entry, entry_ids, instances, activations)?;
        }
        Ok(())
    }

    fn validate_entry_record(
        dialogue: &DialoguePresentation,
        entry: &DialogueEntryState,
        entry_ids: &mut BTreeSet<DialogueEntryId>,
        instances: &mut BTreeSet<DialogueInstanceId>,
        activations: &mut BTreeSet<DialogueActivationId>,
    ) -> Result<(), DialoguePresentationStoreError> {
        if !entry_ids.insert(entry.id) {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: format!("dialogue entry {:?} appears more than once", entry.id),
            });
        }
        if !instances.insert(entry.instance) {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: format!(
                    "dialogue occurrence {:?} appears more than once",
                    entry.instance
                ),
            });
        }
        if !activations.insert(entry.activation) {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: format!(
                    "dialogue activation {:?} appears more than once",
                    entry.activation
                ),
            });
        }
        entry.frame.validate().map_err(|error| {
            DialoguePresentationStoreError::InvalidSnapshot {
                message: format!(
                    "dialogue entry {:?} has an invalid frame: {error}",
                    entry.id
                ),
            }
        })?;
        let Some(stage) = entry.current_stage() else {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: format!(
                    "dialogue entry {:?} has out-of-range stage {} for {} stage(s)",
                    entry.id,
                    entry.stage.get(),
                    entry.frame.stage_count(),
                ),
            });
        };
        let mut previous_end = 0;
        for range in &entry.skipped_backlog_text {
            if range.start < previous_end
                || range.start >= range.end
                || range.end > stage.text_range().start
                || entry.frame.text.get(range.start..range.end).is_none()
            {
                return Err(DialoguePresentationStoreError::InvalidSnapshot {
                    message: format!(
                        "dialogue entry {:?} has an invalid skipped text range",
                        entry.id
                    ),
                });
            }
            previous_end = range.end;
        }
        if entry.waiting_for_advance && dialogue.active != Some(entry.id) {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: format!(
                    "inactive dialogue entry {:?} is marked actionable",
                    entry.id
                ),
            });
        }
        let mut available_content_events = BTreeSet::new();
        for marker in &entry.frame.display_map.controls {
            let event = match marker.control {
                RichTextControl::Mark { mark, .. } => Some(
                    arcweft_core::step::RuntimeDialogueContentEventKind::Mark(mark),
                ),
                RichTextControl::Effect { site } => Some(
                    arcweft_core::step::RuntimeDialogueContentEventKind::Effect(site),
                ),
                _ => None,
            };
            if let Some(event) = event
                && !available_content_events.insert(event)
            {
                return Err(DialoguePresentationStoreError::InvalidSnapshot {
                    message: format!(
                        "dialogue entry {:?} repeats content event {event:?}",
                        entry.id
                    ),
                });
            }
        }
        if !entry
            .revealed_content_events
            .is_subset(&available_content_events)
        {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: format!(
                    "dialogue entry {:?} records an unknown revealed content event",
                    entry.id
                ),
            });
        }
        Ok(())
    }

    fn apply_operation(
        &mut self,
        operation: &DialoguePresentationOperation,
    ) -> Result<(), DialoguePresentationStoreError> {
        match operation {
            DialoguePresentationOperation::Append { activation, frame } => {
                self.insert_entry(activation, frame, false)
            }
            DialoguePresentationOperation::Replace { activation, frame } => {
                self.insert_entry(activation, frame, true)
            }
            DialoguePresentationOperation::Clear { owner } => self.clear_target(*owner),
            DialoguePresentationOperation::Abandon { activation } => self.abandon_entry(activation),
        }
    }

    fn abandon_entry(
        &mut self,
        activation: &DialogueActivationId,
    ) -> Result<(), DialoguePresentationStoreError> {
        let Some(dialogue) = self.target_mut(activation.owner_fiber()) else {
            return Ok(());
        };
        let Some(index) = dialogue
            .entries
            .iter()
            .position(|entry| &entry.activation == activation)
        else {
            return Ok(());
        };
        let removed = dialogue.entries.remove(index);
        if dialogue.active == Some(removed.id) {
            dialogue.select_entry(dialogue.entries.last().map(|entry| entry.id))?;
        }
        dialogue.bump_revision()?;
        self.backlog.retire([removed]);
        Ok(())
    }

    fn insert_entry(
        &mut self,
        activation: &DialogueActivationId,
        frame: &LineDisplayFrame,
        replace: bool,
    ) -> Result<(), DialoguePresentationStoreError> {
        let presentation_id = self.ensure_presentation(activation.owner_fiber(), frame)?;
        let entry_id =
            DialogueEntryId::new(Self::allocate_identity(&mut self.next_entry_id, "entry")?);
        let instance = DialogueInstanceId::new(Self::allocate_identity(
            &mut self.next_dialogue_instance_id,
            "occurrence",
        )?);
        let entry = DialogueEntryState {
            activation: *activation,
            id: entry_id,
            instance,
            stage: DialogueStageIndex::default(),
            waiting_for_advance: false,
            reveal_elapsed: arcweft_core::time::LogicalDuration::from_nanos(0),
            reveal_complete: false,
            skipped_backlog_text: Vec::new(),
            revealed_content_events: BTreeSet::new(),
            frame: frame.clone(),
        };
        let presentation = self
            .presentations
            .get_mut(&presentation_id)
            .expect("fiber owner index was created with its dialogue presentation");
        if replace {
            self.backlog.retire(presentation.entries.drain(..));
        }
        presentation.entries.push(entry);
        presentation.select_entry(Some(entry_id))?;
        presentation.bump_revision()
    }

    fn clear_target(
        &mut self,
        owner: RuntimePersistentFiberId,
    ) -> Result<(), DialoguePresentationStoreError> {
        let Some(dialogue) = self.target_mut(owner) else {
            return Ok(());
        };
        let retired = std::mem::take(&mut dialogue.entries);
        dialogue.select_entry(None)?;
        dialogue.bump_revision()?;
        self.backlog.retire(retired);
        Ok(())
    }

    fn target_mut(&mut self, owner: RuntimePersistentFiberId) -> Option<&mut DialoguePresentation> {
        self.owners
            .get(&owner)
            .and_then(|id| self.presentations.get_mut(id))
    }

    fn ensure_presentation(
        &mut self,
        owner: RuntimePersistentFiberId,
        first_frame: &LineDisplayFrame,
    ) -> Result<DialoguePresentationId, DialoguePresentationStoreError> {
        if let Some(id) = self.owners.get(&owner) {
            return Ok(*id);
        }
        let id = DialoguePresentationId::new(Self::allocate_identity(
            &mut self.next_presentation_id,
            "presentation",
        )?);
        let presentation = DialoguePresentation {
            id,
            view: DialogueViewDefinition::new(first_frame.effective.view().clone()),
            revision: DialogueRevision::default(),
            entries: Vec::new(),
            active: None,
        };
        self.owners.insert(owner, id);
        self.presentations.insert(id, presentation);
        Ok(id)
    }

    fn advance_target(
        &mut self,
        target: DialogueAdvanceTarget,
    ) -> Result<DialogueAdvanceOutcome, DialogueAdvanceRejection> {
        if self.presentations.is_empty() {
            return Err(DialogueAdvanceRejection::NoDialogue);
        }
        let dialogue = self
            .presentations
            .get_mut(&target.dialogue)
            .ok_or(DialogueAdvanceRejection::UnknownPresentation)?;
        if target.revision != dialogue.revision {
            return Err(DialogueAdvanceRejection::StaleRevision);
        }
        if dialogue.revision.next().is_none() {
            return Err(DialogueAdvanceRejection::RevisionExhausted);
        }
        if dialogue.active != Some(target.entry) {
            return Err(DialogueAdvanceRejection::StaleEntry);
        }
        let entry = dialogue
            .entries
            .iter_mut()
            .find(|entry| entry.id == target.entry)
            .ok_or(DialogueAdvanceRejection::StaleEntry)?;
        if !entry.waiting_for_advance {
            return Err(DialogueAdvanceRejection::NotWaiting);
        }
        if target.instance != entry.instance {
            return Err(DialogueAdvanceRejection::StaleInstance);
        }
        if target.stage != entry.stage {
            return Err(DialogueAdvanceRejection::StaleStage);
        }
        if entry.current_stage().is_none() {
            return Err(DialogueAdvanceRejection::InvalidStage);
        }
        if let Some((from, to, page, advance)) = entry.advance_stage() {
            dialogue
                .bump_revision()
                .map_err(|_| DialogueAdvanceRejection::RevisionExhausted)?;
            return Ok(DialogueAdvanceOutcome::Stage {
                revision: dialogue.revision,
                from,
                to,
                page,
                advance,
            });
        }
        let line = entry.frame.line.clone();
        let activation = entry.activation;
        entry.waiting_for_advance = false;
        dialogue
            .bump_revision()
            .map_err(|_| DialogueAdvanceRejection::RevisionExhausted)?;
        Ok(DialogueAdvanceOutcome::Line {
            revision: dialogue.revision,
            line,
            activation,
        })
    }

    fn complete_reveal_target(
        &mut self,
        target: DialogueAdvanceTarget,
    ) -> Result<DialogueRevision, DialogueAdvanceRejection> {
        let dialogue = self
            .presentations
            .get_mut(&target.dialogue)
            .ok_or(DialogueAdvanceRejection::UnknownPresentation)?;
        if target.revision != dialogue.revision {
            return Err(DialogueAdvanceRejection::StaleRevision);
        }
        if dialogue.active != Some(target.entry) {
            return Err(DialogueAdvanceRejection::StaleEntry);
        }
        let entry = dialogue
            .entries
            .iter_mut()
            .find(|entry| entry.id == target.entry)
            .ok_or(DialogueAdvanceRejection::StaleEntry)?;
        if target.instance != entry.instance {
            return Err(DialogueAdvanceRejection::StaleInstance);
        }
        if target.stage != entry.stage {
            return Err(DialogueAdvanceRejection::StaleStage);
        }
        if entry.reveal_complete {
            return Err(DialogueAdvanceRejection::RevealAlreadyComplete);
        }
        entry.reveal_complete = true;
        dialogue
            .bump_revision()
            .map_err(|_| DialogueAdvanceRejection::RevisionExhausted)?;
        Ok(dialogue.revision)
    }

    fn allocate_identity(
        cursor: &mut u64,
        identity: &'static str,
    ) -> Result<u64, DialoguePresentationStoreError> {
        let allocated = *cursor;
        *cursor = cursor
            .checked_add(1)
            .ok_or(DialoguePresentationStoreError::IdentityExhausted { identity })?;
        Ok(allocated)
    }

    fn validate_cursor(
        identity: &'static str,
        cursor: u64,
        greatest_live: Option<u64>,
    ) -> Result<(), DialoguePresentationStoreError> {
        if greatest_live.is_some_and(|greatest| cursor <= greatest) {
            return Err(DialoguePresentationStoreError::InvalidSnapshot {
                message: format!(
                    "dialogue {identity} cursor {cursor} is not newer than live identity {}",
                    greatest_live.expect("checked as present")
                ),
            });
        }
        Ok(())
    }
}
