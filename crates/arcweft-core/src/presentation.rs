//! Typed Sans-I/O presentation ownership and dialogue stage/voice commands.

mod factory;
#[cfg(test)]
pub(crate) mod factory_test_support;
mod resource_layout;
mod resource_value;
mod selectors;
pub(crate) use selectors::RuntimePresentationSlotSelectors;
pub(crate) mod resources;
mod slot_reference;
mod view_value;

pub use factory::{RuntimePresentationFactoryCall, RuntimePresentationFactoryCallError};
pub(crate) use resource_layout::RuntimePresentationResourceLayoutRef;
pub use resource_layout::{
    RuntimePresentationResourceLayout, RuntimePresentationResourceLayoutError,
};
pub(crate) use resource_value::RuntimePresentationResourceView;
pub use resource_value::{RuntimePresentationResourceSnapshot, RuntimePresentationResourceValue};
pub use slot_reference::{
    RuntimePresentationSlotCall, RuntimePresentationSlotInput, RuntimePresentationSlotOperation,
};
pub use view_value::{
    RuntimePresentationViewCall, RuntimePresentationViewCallError, RuntimePresentationViewIdentity,
};

pub use resources::{
    RuntimePresentationFrame, RuntimePresentationFrameError, RuntimePresentationResourceRef,
    RuntimePresentationScopeBinding, RuntimePresentationScopeSnapshot,
};

use crate::effect::RuntimeDropPolicy;
use crate::line_task::{LineRuntimeError, RuntimeLineHandleScope};
use crate::runtime_id::{DialogueActivationId, RuntimeLineHandleToken};
use crate::time::LogicalDuration;
use arcweft_character::id::{CharacterId, CharacterLookId};
use arcweft_interaction_model::audio::{AudioDialoguePlaybackOrigin, AudioDispatchId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

/// Globally exact identity of one dialogue-owned presentation command.
///
/// The activation is part of the identity, rather than a sibling command
/// field, so a stale outcome cannot match a reused per-activation sequence.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub struct RuntimeLineCommandId {
    activation: DialogueActivationId,
    sequence: u64,
}

impl RuntimeLineCommandId {
    #[must_use]
    pub const fn new(activation: DialogueActivationId, sequence: u64) -> Self {
        Self {
            activation,
            sequence,
        }
    }

    #[must_use]
    pub const fn activation(&self) -> &DialogueActivationId {
        &self.activation
    }

    #[must_use]
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    #[must_use]
    pub const fn audio_dispatch(&self) -> AudioDispatchId {
        AudioDispatchId::for_dialogue(
            AudioDialoguePlaybackOrigin {
                artifact: *self.activation.artifact().as_bytes(),
                owner_fiber: self.activation.owner_fiber().get(),
                content: self.activation.content().get().get(),
                occurrence: self.activation.occurrence(),
            },
            self.sequence,
        )
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuntimeStageCommand {
    AcquireActor {
        command: RuntimeLineCommandId,
        actor: RuntimeLineHandleToken,
        character: CharacterId,
        scope: RuntimeLineHandleScope,
    },
    SetCharacterLook {
        command: RuntimeLineCommandId,
        cue: RuntimeLineHandleToken,
        actor: RuntimeLineHandleToken,
        character: CharacterId,
        look: CharacterLookId,
        crossfade: LogicalDuration,
    },
    ReleaseActor {
        command: RuntimeLineCommandId,
        actor: RuntimeLineHandleToken,
    },
    CancelCue {
        command: RuntimeLineCommandId,
        cue: RuntimeLineHandleToken,
    },
}

impl RuntimeStageCommand {
    #[must_use]
    pub const fn command(&self) -> &RuntimeLineCommandId {
        match self {
            Self::AcquireActor { command, .. }
            | Self::SetCharacterLook { command, .. }
            | Self::ReleaseActor { command, .. }
            | Self::CancelCue { command, .. } => command,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeStageRejectCode {
    Unsupported,
    InvalidCharacter,
    InvalidLook,
    Busy,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RuntimeStageCommandOutcome {
    Acquired {
        command: RuntimeLineCommandId,
        actor: RuntimeLineHandleToken,
    },
    Accepted {
        command: RuntimeLineCommandId,
        cue: RuntimeLineHandleToken,
    },
    Completed {
        command: RuntimeLineCommandId,
        cue: RuntimeLineHandleToken,
    },
    Cancelled {
        command: RuntimeLineCommandId,
        cue: RuntimeLineHandleToken,
    },
    ReleasedActor {
        command: RuntimeLineCommandId,
        actor: RuntimeLineHandleToken,
    },
    Rejected {
        command: RuntimeLineCommandId,
        code: RuntimeStageRejectCode,
    },
}

impl RuntimeStageCommandOutcome {
    #[must_use]
    pub const fn command(&self) -> &RuntimeLineCommandId {
        match self {
            Self::Acquired { command, .. }
            | Self::Accepted { command, .. }
            | Self::Completed { command, .. }
            | Self::Cancelled { command, .. }
            | Self::ReleasedActor { command, .. }
            | Self::Rejected { command, .. } => command,
        }
    }
}

/// Admitted catalog recording selected for this dialogue activation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeVoiceStartTicket {
    bundle: crate::value::RuntimeBundleAssetContext,
    resource: arcweft_id::VoiceResourceId,
}

impl RuntimeVoiceStartTicket {
    pub const fn new(
        bundle: crate::value::RuntimeBundleAssetContext,
        resource: arcweft_id::VoiceResourceId,
    ) -> Self {
        Self { bundle, resource }
    }

    pub const fn bundle(&self) -> crate::value::RuntimeBundleAssetContext {
        self.bundle
    }

    pub const fn resource(&self) -> &arcweft_id::VoiceResourceId {
        &self.resource
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct RuntimeVoiceSessionId(String);

impl RuntimeVoiceSessionId {
    /// One physical playback identity per exact dialogue occurrence.
    #[must_use]
    pub fn for_activation(activation: &DialogueActivationId) -> Self {
        use std::fmt::Write;
        let mut label = String::from("dialogue_voice.");
        for byte in activation.artifact().as_bytes() {
            write!(label, "{byte:02x}").expect("formatting into String succeeds");
        }
        write!(
            label,
            ".{}.{}.{}",
            activation.owner_fiber().get(),
            activation.content().get(),
            activation.occurrence()
        )
        .expect("formatting into String succeeds");
        Self(label)
    }
    pub fn try_new(value: impl Into<String>) -> Option<Self> {
        let value = value.into();
        (!value.is_empty()).then_some(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RuntimeVoiceFailure {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeDialogueVoiceState {
    Absent,
    Lazy(RuntimeVoiceStartTicket),
    AutomaticStarting {
        ticket: RuntimeVoiceStartTicket,
        command: RuntimeLineCommandId,
    },
    AutomaticPlaying(RuntimeVoiceSessionId),
    AutomaticStopping {
        session: RuntimeVoiceSessionId,
        command: RuntimeLineCommandId,
    },
    Ready(RuntimeVoiceSessionId),
    Failed(RuntimeVoiceFailure),
    Completed(RuntimeVoiceSessionId),
}

impl RuntimeDialogueVoiceState {
    pub(crate) const fn pending_ticket(&self) -> Option<&RuntimeVoiceStartTicket> {
        match self {
            Self::Lazy(ticket) | Self::AutomaticStarting { ticket, .. } => Some(ticket),
            _ => None,
        }
    }

    pub(crate) const fn automatic_command(&self) -> Option<&RuntimeLineCommandId> {
        match self {
            Self::AutomaticStarting { command, .. } | Self::AutomaticStopping { command, .. } => {
                Some(command)
            }
            _ => None,
        }
    }

    pub(crate) fn matches_automatic_command(&self, command: &RuntimeLineHostCommand) -> bool {
        match (self, command) {
            (
                Self::AutomaticStarting { command, ticket },
                RuntimeLineHostCommand::Voice(RuntimeVoiceCommand::StartDialogueVoice {
                    command: issued,
                    ticket: value,
                }),
            ) => command == issued && ticket == value,
            (
                Self::AutomaticStopping { command, session },
                RuntimeLineHostCommand::Voice(RuntimeVoiceCommand::StopDialogueVoice {
                    command: issued,
                    session: value,
                }),
            ) => command == issued && session == value,
            _ => false,
        }
    }

    pub(crate) fn accept_automatic_outcome(
        &self,
        issued: &RuntimeLineHostCommand,
        outcome: &RuntimeLineHostOutcome,
    ) -> Result<
        (Self, Option<crate::line_task::LineRuntimeError>),
        crate::line_task::LineRuntimeError,
    > {
        use crate::line_task::LineRuntimeError;
        if !self.matches_automatic_command(issued) || issued.command() != outcome.command() {
            return Err(LineRuntimeError::StageOutcomeMismatch);
        }
        match (self, outcome) {
            (
                Self::AutomaticStarting { command, .. },
                RuntimeLineHostOutcome::Voice(RuntimeVoiceCommandOutcome::Started {
                    session, ..
                }),
            ) if *session == RuntimeVoiceSessionId::for_activation(command.activation()) => {
                Ok((Self::AutomaticPlaying(session.clone()), None))
            }
            (
                Self::AutomaticStopping { session, .. },
                RuntimeLineHostOutcome::Voice(RuntimeVoiceCommandOutcome::Stopped {
                    session: echoed,
                    ..
                }),
            ) if session == echoed => Ok((Self::Absent, None)),
            (
                _,
                RuntimeLineHostOutcome::Voice(RuntimeVoiceCommandOutcome::Rejected {
                    failure, ..
                }),
            ) => Ok((
                Self::Failed(failure.clone()),
                Some(LineRuntimeError::VoiceStartRejected {
                    failure: failure.clone(),
                }),
            )),
            _ => Err(LineRuntimeError::StageOutcomeMismatch),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuntimeVoiceCommand {
    StartDialogueVoice {
        command: RuntimeLineCommandId,
        ticket: RuntimeVoiceStartTicket,
    },
    ReleaseDialogueVoice {
        command: RuntimeLineCommandId,
        handle: RuntimeLineHandleToken,
        policy: RuntimeDropPolicy,
    },
    StopDialogueVoice {
        command: RuntimeLineCommandId,
        session: RuntimeVoiceSessionId,
    },
}

impl RuntimeVoiceCommand {
    #[must_use]
    pub const fn command(&self) -> &RuntimeLineCommandId {
        match self {
            Self::StartDialogueVoice { command, .. }
            | Self::ReleaseDialogueVoice { command, .. }
            | Self::StopDialogueVoice { command, .. } => command,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RuntimeVoiceCommandOutcome {
    Started {
        command: RuntimeLineCommandId,
        session: RuntimeVoiceSessionId,
    },
    Released {
        command: RuntimeLineCommandId,
        handle: RuntimeLineHandleToken,
    },
    Stopped {
        command: RuntimeLineCommandId,
        session: RuntimeVoiceSessionId,
    },
    Rejected {
        command: RuntimeLineCommandId,
        failure: RuntimeVoiceFailure,
    },
}

impl RuntimeVoiceCommandOutcome {
    #[must_use]
    pub const fn command(&self) -> &RuntimeLineCommandId {
        match self {
            Self::Started { command, .. }
            | Self::Released { command, .. }
            | Self::Stopped { command, .. }
            | Self::Rejected { command, .. } => command,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "family", content = "command", rename_all = "snake_case")]
pub enum RuntimeLineHostCommand {
    Stage(RuntimeStageCommand),
    Voice(RuntimeVoiceCommand),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "family", content = "outcome", rename_all = "snake_case")]
pub enum RuntimeLineHostOutcome {
    Stage(RuntimeStageCommandOutcome),
    Voice(RuntimeVoiceCommandOutcome),
}

impl RuntimeLineHostCommand {
    #[must_use]
    pub const fn command(&self) -> &RuntimeLineCommandId {
        match self {
            Self::Stage(command) => command.command(),
            Self::Voice(command) => command.command(),
        }
    }
}

impl RuntimeLineHostOutcome {
    #[must_use]
    pub const fn command(&self) -> &RuntimeLineCommandId {
        match self {
            Self::Stage(outcome) => outcome.command(),
            Self::Voice(outcome) => outcome.command(),
        }
    }

    pub(crate) const fn as_stage(&self) -> Option<&RuntimeStageCommandOutcome> {
        match self {
            Self::Stage(outcome) => Some(outcome),
            Self::Voice(_) => None,
        }
    }

    pub(crate) fn admit_after_queued<'a>(
        &'a self,
        queued: &'a [Self],
        latest: &mut BTreeMap<&'a RuntimeLineCommandId, &'a Self>,
    ) -> Result<(), LineRuntimeError> {
        let command = self.command();
        let previous = latest.get(command).copied().or_else(|| {
            queued
                .iter()
                .rev()
                .find(|outcome| outcome.command() == command)
        });
        if let Some(previous) = previous {
            let follows_acceptance = match (previous, self) {
                (
                    Self::Stage(RuntimeStageCommandOutcome::Accepted { cue: accepted, .. }),
                    Self::Stage(RuntimeStageCommandOutcome::Completed { cue, .. }),
                ) => accepted == cue,
                (
                    Self::Stage(RuntimeStageCommandOutcome::Accepted { .. }),
                    Self::Stage(RuntimeStageCommandOutcome::Rejected { .. }),
                ) => true,
                _ => false,
            };
            if !follows_acceptance {
                return Err(LineRuntimeError::DuplicateCommandOutcome);
            }
        }
        latest.insert(command, self);
        Ok(())
    }

    pub(crate) fn admit_queue(
        queued: &[Self],
        activation: &DialogueActivationId,
    ) -> Result<(), LineRuntimeError> {
        let mut latest = BTreeMap::new();
        for outcome in queued {
            if outcome.command().activation() != activation {
                return Err(LineRuntimeError::StaleCommandOutcome);
            }
            outcome.admit_after_queued(&[], &mut latest)?;
        }
        Ok(())
    }
}

/// Activation-scoped deterministic command queue. The dialogue state copies
/// its next sequence back after each transactional operation.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeCommandQueue {
    activation: DialogueActivationId,
    start_sequence: u64,
    next_sequence: u64,
    commands: Vec<RuntimeLineHostCommand>,
}

impl RuntimeCommandQueue {
    #[must_use]
    pub const fn new(activation: DialogueActivationId, next_sequence: u64) -> Self {
        Self {
            activation,
            start_sequence: next_sequence,
            next_sequence,
            commands: Vec::new(),
        }
    }

    fn allocate_sequence(&mut self) -> Result<u64, RuntimeCommandQueueError> {
        let sequence = self.next_sequence;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(RuntimeCommandQueueError::SequenceOverflow)?;
        Ok(sequence)
    }

    pub fn push_acquire_actor(
        &mut self,
        actor: RuntimeLineHandleToken,
        character: CharacterId,
        scope: RuntimeLineHandleScope,
    ) -> Result<RuntimeLineCommandId, RuntimeCommandQueueError> {
        let command = RuntimeLineCommandId::new(self.activation, self.allocate_sequence()?);
        self.commands.push(RuntimeLineHostCommand::Stage(
            RuntimeStageCommand::AcquireActor {
                command: command.clone(),
                actor,
                character,
                scope,
            },
        ));
        Ok(command)
    }

    pub fn push_set_character_look(
        &mut self,
        cue: RuntimeLineHandleToken,
        actor: RuntimeLineHandleToken,
        character: CharacterId,
        look: CharacterLookId,
        crossfade: LogicalDuration,
    ) -> Result<RuntimeLineCommandId, RuntimeCommandQueueError> {
        let command = RuntimeLineCommandId::new(self.activation, self.allocate_sequence()?);
        self.commands.push(RuntimeLineHostCommand::Stage(
            RuntimeStageCommand::SetCharacterLook {
                command: command.clone(),
                cue,
                actor,
                character,
                look,
                crossfade,
            },
        ));
        Ok(command)
    }

    pub fn push_start_voice(
        &mut self,
        ticket: RuntimeVoiceStartTicket,
    ) -> Result<RuntimeLineCommandId, RuntimeCommandQueueError> {
        let command = RuntimeLineCommandId::new(self.activation, self.allocate_sequence()?);
        self.commands.push(RuntimeLineHostCommand::Voice(
            RuntimeVoiceCommand::StartDialogueVoice {
                command: command.clone(),
                ticket,
            },
        ));
        Ok(command)
    }

    pub fn push_release_actor(
        &mut self,
        actor: RuntimeLineHandleToken,
    ) -> Result<RuntimeLineCommandId, RuntimeCommandQueueError> {
        let command = RuntimeLineCommandId::new(self.activation, self.allocate_sequence()?);
        self.commands.push(RuntimeLineHostCommand::Stage(
            RuntimeStageCommand::ReleaseActor {
                command: command.clone(),
                actor,
            },
        ));
        Ok(command)
    }

    pub fn push_cancel_cue(
        &mut self,
        cue: RuntimeLineHandleToken,
    ) -> Result<RuntimeLineCommandId, RuntimeCommandQueueError> {
        let command = RuntimeLineCommandId::new(self.activation, self.allocate_sequence()?);
        self.commands.push(RuntimeLineHostCommand::Stage(
            RuntimeStageCommand::CancelCue {
                command: command.clone(),
                cue,
            },
        ));
        Ok(command)
    }

    pub fn push_release_voice(
        &mut self,
        handle: RuntimeLineHandleToken,
        policy: RuntimeDropPolicy,
    ) -> Result<RuntimeLineCommandId, RuntimeCommandQueueError> {
        let command = RuntimeLineCommandId::new(self.activation, self.allocate_sequence()?);
        self.commands.push(RuntimeLineHostCommand::Voice(
            RuntimeVoiceCommand::ReleaseDialogueVoice {
                command: command.clone(),
                handle,
                policy,
            },
        ));
        Ok(command)
    }

    pub fn push_stop_automatic_voice(
        &mut self,
        session: RuntimeVoiceSessionId,
    ) -> Result<RuntimeLineCommandId, RuntimeCommandQueueError> {
        let command = RuntimeLineCommandId::new(self.activation, self.allocate_sequence()?);
        self.commands.push(RuntimeLineHostCommand::Voice(
            RuntimeVoiceCommand::StopDialogueVoice {
                command: command.clone(),
                session,
            },
        ));
        Ok(command)
    }

    #[must_use]
    pub const fn next_sequence(&self) -> u64 {
        self.next_sequence
    }

    #[must_use]
    pub const fn activation(&self) -> &DialogueActivationId {
        &self.activation
    }

    #[must_use]
    pub const fn start_sequence(&self) -> u64 {
        self.start_sequence
    }

    #[must_use]
    pub fn into_commands(self) -> Vec<RuntimeLineHostCommand> {
        self.commands
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum RuntimeCommandQueueError {
    #[error("dialogue command sequence overflowed")]
    SequenceOverflow,
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimePresentationError {
    #[error("an explicit presentation scope requires its actual lexical capability")]
    ScopeCapabilityRequired,
    #[error("slot reference call has invalid or duplicate argument roles")]
    SlotReferenceArguments,
    #[error("slot reference call received an invalid {role:?} value")]
    SlotReferenceInput { role: RuntimePresentationSlotInput },
    #[error("presentation argument {role:?} is not a slot reference input")]
    SlotReferenceRole {
        role: arcweft_interaction_model::presentation::PresentationArgumentRole,
    },
    #[error("presentation operation belongs to another executable lease")]
    Program,
    #[error("presentation handle belongs to another execution or artifact")]
    Execution,
    #[error("presentation handle has no exact live issuing record")]
    UnknownHandle,
    #[error("presentation handle is not owned by the selected dynamic scope")]
    Owner,
    #[error("presentation operation has no active lexical frame")]
    MissingScope,
    #[error(transparent)]
    Address(#[from] arcweft_interaction_model::presentation::PresentationSlotAddressError),
    #[error("presentation live handle limit is exhausted")]
    Capacity,
    #[error("presentation active scope grant limit is exhausted")]
    ScopeCapacity,
    #[error(transparent)]
    Identity(#[from] crate::runtime_id::RuntimeIdExhausted),
    #[error("presentation execution requires the original artifact binding")]
    MissingArtifact,
    #[error("presentation scope retirement requires its original execution ledger")]
    MissingLedger,
    #[error("pending presentation retirements exceed the selected limit")]
    RetirementCapacity,
    #[error("presentation resource state violates its issuing ledger")]
    InvalidState,
}
