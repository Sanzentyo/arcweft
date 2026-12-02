//! Deterministic retained Character stage for the standard players.
//!
//! Core owns the actor and cue leases. This stage consumes only published
//! commands from those leases and owns the corresponding visual transitions.

use std::collections::{BTreeMap, BTreeSet};

use arcweft_character::{
    catalog::CharacterCatalog,
    id::{CharacterId, CharacterLookId},
};
use arcweft_core::{
    entry::RuntimeSchemaLimits,
    presentation::{
        RuntimeLineCommandId, RuntimeLineHostOutcome, RuntimeStageCommand,
        RuntimeStageCommandOutcome, RuntimeStageRejectCode,
    },
    runtime_id::RuntimeLineHandleToken,
    task::GenerationId,
    time::LogicalDuration,
    value::RuntimeBundleAssetContext,
};
use serde::{Deserialize, Serialize};

/// Selects which host owns dialogue Stage commands for a bundle session.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BundleLineStagePolicy {
    #[default]
    External,
    Retained,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleLineStage {
    actors: Vec<BundleLineStageActor>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleLineStageActor {
    token: RuntimeLineHandleToken,
    character: CharacterId,
    origin: RuntimeBundleAssetContext,
    look: CharacterLookId,
    transition: Option<BundleLineStageTransition>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleLineStageTransition {
    command: RuntimeLineCommandId,
    cue: RuntimeLineHandleToken,
    target: CharacterLookId,
    duration: LogicalDuration,
    elapsed: LogicalDuration,
}

impl BundleLineStage {
    pub fn is_empty(&self) -> bool {
        self.actors.is_empty()
    }

    pub fn actors(&self) -> &[BundleLineStageActor] {
        &self.actors
    }

    pub(crate) fn validate<'catalog>(
        &self,
        executor: &arcweft_core::executor::ArcweftRuntimeExecutor,
        mut lookup: impl FnMut(&BundleLineStageActor) -> Option<&'catalog CharacterCatalog>,
    ) -> Result<(), &'static str> {
        if self.actors.len() > RuntimeSchemaLimits::engine_default().max_sequence_items as usize {
            return Err("retained Character stage and original actor custody differ");
        }
        let pending = executor.pending_stage_commands();
        let mut by_token: BTreeMap<_, _> = executor
            .stage_actor_leases()
            .into_iter()
            .filter_map(|lease| match lease.resource() {
                arcweft_core::line_task::RuntimeHandleResource::StageActor(actor) => {
                    Some((lease.token(), actor.character()))
                }
                _ => None,
            })
            .collect();
        let issued: BTreeMap<_, _> = pending
            .iter()
            .map(|command| (command.command(), command))
            .collect();
        // The Stage applied these commands when their receipts entered Core's
        // inbox. A small operation budget can defer their lease transition.
        for outcome in executor.queued_stage_outcomes() {
            match (issued.get(outcome.command()), outcome) {
                (
                    Some(RuntimeStageCommand::AcquireActor {
                        actor, character, ..
                    }),
                    RuntimeStageCommandOutcome::Acquired { actor: echoed, .. },
                ) if actor == echoed => {
                    by_token.insert(actor, character);
                }
                (
                    Some(RuntimeStageCommand::ReleaseActor { actor, .. }),
                    RuntimeStageCommandOutcome::ReleasedActor { actor: echoed, .. },
                ) if actor == echoed => {
                    by_token.remove(actor);
                }
                _ => {}
            }
        }
        if self.actors.len() != by_token.len() {
            return Err("retained Character stage and original actor custody differ");
        }
        let mut seen_actors = BTreeSet::new();
        let mut seen_cues = BTreeSet::new();
        for actor in &self.actors {
            if !seen_actors.insert(actor.token())
                || by_token.get(actor.token()).copied() != Some(actor.character())
            {
                return Err("retained Character actor differs from its original lease");
            }
            let manifest = lookup(actor)
                .and_then(|catalog| catalog.visual_manifest(actor.character()))
                .ok_or("retained Character actor has no original visual manifest")?;
            if manifest.look(actor.look()).is_none() {
                return Err("retained Character actor references an unknown look");
            }
            let Some(transition) = &actor.transition else {
                continue;
            };
            if !seen_cues.insert(&transition.cue)
                || transition.elapsed > transition.duration
                || manifest.look(&transition.target).is_none()
            {
                return Err("invalid retained Character look transition");
            }
            let pending_origin = pending.iter().any(|command| match command {
                RuntimeStageCommand::SetCharacterLook {
                    command,
                    cue,
                    actor: owner,
                    character,
                    look,
                    crossfade,
                } => {
                    command == &transition.command
                        && cue == &transition.cue
                        && owner == actor.token()
                        && character == actor.character()
                        && look == &transition.target
                        && *crossfade == transition.duration
                }
                RuntimeStageCommand::CancelCue { cue, .. } => cue == &transition.cue,
                RuntimeStageCommand::ReleaseActor { actor: owner, .. } => owner == actor.token(),
                RuntimeStageCommand::AcquireActor { .. } => false,
            });
            if !pending_origin {
                return Err("retained Character look transition has no outstanding command");
            }
        }
        Ok(())
    }

    pub(crate) fn step<'catalog>(
        &mut self,
        commands: &[RuntimeStageCommand],
        delta: LogicalDuration,
        mut acquisition_catalog: impl FnMut(
            &RuntimeLineCommandId,
        ) -> Option<(
            RuntimeBundleAssetContext,
            &'catalog CharacterCatalog,
        )>,
        mut actor_catalog: impl FnMut(GenerationId) -> Option<&'catalog CharacterCatalog>,
    ) -> Vec<RuntimeLineHostOutcome> {
        let mut outcomes = Vec::new();
        for command in commands {
            let applied = match command {
                RuntimeStageCommand::AcquireActor {
                    command,
                    actor,
                    character,
                    ..
                } => Some(self.acquire(command, actor, character, acquisition_catalog(command))),
                RuntimeStageCommand::SetCharacterLook {
                    command,
                    cue,
                    actor,
                    character,
                    look,
                    crossfade,
                } => {
                    let Some(actor) = self
                        .actors
                        .iter_mut()
                        .find(|current| &current.token == actor && &current.character == character)
                    else {
                        outcomes.push(RuntimeLineHostOutcome::Stage(rejected(
                            command,
                            RuntimeStageRejectCode::InvalidCharacter,
                        )));
                        continue;
                    };
                    actor.set_look(
                        command,
                        cue,
                        look,
                        *crossfade,
                        delta,
                        actor_catalog(actor.generation()),
                    )
                }
                RuntimeStageCommand::ReleaseActor { command, actor } => {
                    Some(self.release(command, actor))
                }
                RuntimeStageCommand::CancelCue { command, cue } => {
                    for actor in &mut self.actors {
                        if actor
                            .transition
                            .as_ref()
                            .is_some_and(|transition| &transition.cue == cue)
                        {
                            actor.transition = None;
                        }
                    }
                    Some(RuntimeStageCommandOutcome::Cancelled {
                        command: command.clone(),
                        cue: cue.clone(),
                    })
                }
            };
            outcomes.extend(applied.map(RuntimeLineHostOutcome::Stage));
        }
        outcomes
    }

    fn acquire(
        &mut self,
        command: &RuntimeLineCommandId,
        token: &RuntimeLineHandleToken,
        character: &CharacterId,
        catalog: Option<(RuntimeBundleAssetContext, &CharacterCatalog)>,
    ) -> RuntimeStageCommandOutcome {
        let Some((origin, manifest)) = catalog
            .and_then(|(origin, catalog)| Some((origin, catalog.visual_manifest(character)?)))
        else {
            return rejected(command, RuntimeStageRejectCode::InvalidCharacter);
        };
        if self.actors.iter().any(|actor| &actor.token == token)
            || self.actors.len()
                >= RuntimeSchemaLimits::engine_default().max_sequence_items as usize
        {
            return rejected(command, RuntimeStageRejectCode::Busy);
        }
        self.actors.push(BundleLineStageActor {
            token: token.clone(),
            character: character.clone(),
            origin,
            look: manifest.default_look().clone(),
            transition: None,
        });
        RuntimeStageCommandOutcome::Acquired {
            command: command.clone(),
            actor: token.clone(),
        }
    }

    fn release(
        &mut self,
        command: &RuntimeLineCommandId,
        token: &RuntimeLineHandleToken,
    ) -> RuntimeStageCommandOutcome {
        let Some(index) = self.actors.iter().position(|actor| &actor.token == token) else {
            return rejected(command, RuntimeStageRejectCode::InvalidCharacter);
        };
        self.actors.remove(index);
        RuntimeStageCommandOutcome::ReleasedActor {
            command: command.clone(),
            actor: token.clone(),
        }
    }
}

impl BundleLineStageActor {
    pub const fn token(&self) -> &RuntimeLineHandleToken {
        &self.token
    }

    pub const fn character(&self) -> &CharacterId {
        &self.character
    }

    pub const fn generation(&self) -> GenerationId {
        self.origin.generation()
    }

    pub const fn origin(&self) -> RuntimeBundleAssetContext {
        self.origin
    }

    pub const fn look(&self) -> &CharacterLookId {
        &self.look
    }

    pub const fn transition(&self) -> Option<&BundleLineStageTransition> {
        self.transition.as_ref()
    }

    fn set_look(
        &mut self,
        command: &RuntimeLineCommandId,
        cue: &RuntimeLineHandleToken,
        target: &CharacterLookId,
        duration: LogicalDuration,
        delta: LogicalDuration,
        catalog: Option<&CharacterCatalog>,
    ) -> Option<RuntimeStageCommandOutcome> {
        if let Some(transition) = self.transition.as_mut() {
            if &transition.command != command {
                return Some(rejected(command, RuntimeStageRejectCode::Busy));
            }
            transition.elapsed = transition.elapsed.saturating_add(delta).min(duration);
            if transition.elapsed < duration {
                return None;
            }
            self.look = self.transition.take().expect("active transition").target;
            return Some(RuntimeStageCommandOutcome::Completed {
                command: command.clone(),
                cue: cue.clone(),
            });
        }
        if !catalog
            .and_then(|catalog| catalog.visual_manifest(&self.character))
            .is_some_and(|manifest| manifest.look(target).is_some())
        {
            return Some(rejected(command, RuntimeStageRejectCode::InvalidLook));
        }
        if duration.as_nanos() == 0 {
            self.look = target.clone();
        }
        self.transition = Some(BundleLineStageTransition {
            command: command.clone(),
            cue: cue.clone(),
            target: target.clone(),
            duration,
            elapsed: LogicalDuration::default(),
        });
        Some(RuntimeStageCommandOutcome::Accepted {
            command: command.clone(),
            cue: cue.clone(),
        })
    }
}

impl BundleLineStageTransition {
    pub const fn target(&self) -> &CharacterLookId {
        &self.target
    }

    pub fn progress_milli(&self) -> u16 {
        if self.duration.as_nanos() == 0 {
            return 1000;
        }
        let ratio =
            1000 * u128::from(self.elapsed.as_nanos()) / u128::from(self.duration.as_nanos());
        u16::try_from(ratio).expect("elapsed time is bounded by the transition duration")
    }
}

fn rejected(
    command: &RuntimeLineCommandId,
    code: RuntimeStageRejectCode,
) -> RuntimeStageCommandOutcome {
    RuntimeStageCommandOutcome::Rejected {
        command: command.clone(),
        code,
    }
}
