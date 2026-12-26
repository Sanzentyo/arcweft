//! Local player commands and focus custody for the dialogue backlog.

use super::{InputController, InputOutcome, PreparedFrame};
use arcweft_id::PublicId;
use arcweft_presentation::input::{Action, ActionTarget, InteractionTarget};
use arcweft_runtime_driver::dialogue::{DialogueInstanceId, DialoguePresentationStore};
use std::num::NonZeroUsize;

pub(crate) const PAGE_LIMIT: NonZeroUsize = NonZeroUsize::new(6).unwrap();
pub(crate) const SCROLL_REGION: &str = "std.player.dialogue_backlog.scroll";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BacklogCommand {
    Open,
    Close,
    Older,
    Newer,
}

impl BacklogCommand {
    const fn id(self) -> &'static str {
        match self {
            Self::Open => "std.player.dialogue_backlog.open",
            Self::Close => "std.player.dialogue_backlog.close",
            Self::Older => "std.player.dialogue_backlog.older",
            Self::Newer => "std.player.dialogue_backlog.newer",
        }
    }

    pub(crate) fn public_id(self) -> PublicId {
        PublicId::try_new_engine_owned(self.id()).expect("standard backlog command identity")
    }

    pub(crate) fn target(self) -> InteractionTarget {
        InteractionTarget::new(self.public_id())
    }

    pub(super) fn owns_target(self, target: &InteractionTarget) -> bool {
        self.id() == target.id().as_str()
    }

    fn from_id(id: &PublicId) -> Option<Self> {
        [Self::Open, Self::Close, Self::Older, Self::Newer]
            .into_iter()
            .find(|command| command.id() == id.as_str())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct BacklogState {
    enabled: bool,
    open: bool,
    before: Option<DialogueInstanceId>,
    more_recent: Vec<Option<DialogueInstanceId>>,
    focus_to_restore: Option<InteractionTarget>,
}

impl InputController {
    /// Controls for the live player, including its dialogue backlog.
    /// Replays and full-frame comparisons start with the same controls.
    /// Use the default controller for authored content in isolation.
    #[must_use]
    pub fn for_player() -> Self {
        Self {
            backlog: BacklogState {
                enabled: true,
                ..BacklogState::default()
            },
            ..Self::default()
        }
    }

    pub fn dialogue_backlog_open(&self) -> bool {
        self.backlog.open
    }

    pub(crate) fn dialogue_backlog_enabled(&self) -> bool {
        self.backlog.enabled
    }

    pub(crate) fn backlog_before(&self) -> Option<DialogueInstanceId> {
        self.backlog.before
    }

    pub(crate) fn backlog_has_newer(&self) -> bool {
        !self.backlog.more_recent.is_empty()
    }

    pub(crate) fn accepts_backlog_frame(&self, frame: &PreparedFrame) -> bool {
        !self.backlog.enabled
            || self.backlog.open
                == frame
                    .action_buttons
                    .iter()
                    .any(|button| BacklogCommand::Close.owns_target(&button.target))
    }

    pub(super) fn backlog_shortcut(&self, key: &str) -> Option<InputOutcome> {
        if !self.backlog.enabled {
            return None;
        }
        let command = match (self.backlog.open, key) {
            (false, "F2") => BacklogCommand::Open,
            (true, "F2" | "Escape") => BacklogCommand::Close,
            _ => return None,
        };
        Some(InputOutcome {
            actions: vec![Action::new(ActionTarget::Runtime, command.public_id())],
            redraw: true,
            ..InputOutcome::default()
        })
    }

    /// Consumes player-owned actions before the executable receives the outcome.
    pub fn apply_dialogue_backlog_actions(
        &mut self,
        outcome: &mut InputOutcome,
        dialogue: &DialoguePresentationStore,
    ) {
        if !self.backlog.enabled {
            return;
        }
        let command = outcome
            .actions
            .iter()
            .find_map(|action| BacklogCommand::from_id(action.kind()));
        if let Some(command) = command {
            match command {
                BacklogCommand::Open if !self.backlog.open => {
                    self.backlog.focus_to_restore = self.interaction.focus().target().cloned();
                    self.backlog.open = true;
                }
                BacklogCommand::Close if self.backlog.open => {
                    self.backlog.open = false;
                    self.backlog.before = None;
                    self.backlog.more_recent.clear();
                }
                BacklogCommand::Older if self.backlog.open => {
                    let page = dialogue.backlog_page(self.backlog.before, PAGE_LIMIT);
                    if let (true, Some(row)) = (page.has_older, page.rows.first()) {
                        self.backlog.more_recent.push(self.backlog.before);
                        self.backlog.before = Some(row.occurrence);
                    }
                }
                BacklogCommand::Newer if self.backlog.open => {
                    if let Some(before) = self.backlog.more_recent.pop() {
                        self.backlog.before = before;
                    }
                }
                _ => {}
            }
            self.deactivate_focused_text_editor();
            self.interaction.clear_focus();
            self.interaction.clear_pointer_state();
            self.pressed.clear();
            self.blank_presses.clear();
            self.drags.clear();
            self.scroll_states.remove(SCROLL_REGION);
            *outcome = InputOutcome::redraw(true);
        } else if self.backlog.open {
            // A modal result can redraw and navigate the player, without dispatching into a game.
            *outcome = InputOutcome::redraw(outcome.redraw);
        }
    }

    pub(crate) fn reconcile_backlog_focus(&mut self, frame: &PreparedFrame) -> bool {
        if self.backlog.open {
            if self.interaction.focus().target().is_none() {
                self.set_focus(frame, BacklogCommand::Close.target(), true);
                return true;
            }
        } else if let Some(target) = self.backlog.focus_to_restore.take() {
            self.set_focus(frame, target, true);
            return true;
        }
        false
    }
}
