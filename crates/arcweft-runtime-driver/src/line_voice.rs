//! Correlates the runtime's line command identities with physical audio events.

use std::collections::BTreeMap;

use arcweft_core::{
    effect::RuntimeDropPolicy,
    presentation::{
        RuntimeLineCommandId, RuntimeLineHostCommand, RuntimeLineHostOutcome, RuntimeVoiceCommand,
        RuntimeVoiceCommandOutcome, RuntimeVoiceFailure, RuntimeVoiceSessionId,
    },
    runtime_id::RuntimeLineHandleToken,
    value::RuntimeBundleAssetContext,
};
use arcweft_interaction_model::audio::{
    AudioBusId, AudioCommand, AudioCommandEnvelope, AudioDispatchId, AudioEvent, AudioFailure,
    AudioLoopMode, AudioMillis, AudioResourceId, AudioVoiceId, GainDbMilli, PanMilli,
};

#[derive(Debug, Default)]
pub struct LineVoiceAudio {
    starts: BTreeMap<AudioDispatchId, PendingStart>,
    playing: BTreeMap<AudioVoiceId, PlayingVoice>,
    releases: BTreeMap<AudioDispatchId, PendingRelease>,
}

#[derive(Debug)]
struct PendingStart {
    command: RuntimeLineCommandId,
    resource: AudioResourceId,
    voice: AudioVoiceId,
    session: RuntimeVoiceSessionId,
    output: RuntimeBundleAssetContext,
}

#[derive(Debug)]
struct PlayingVoice {
    dispatch: AudioDispatchId,
    output: RuntimeBundleAssetContext,
}

#[derive(Debug)]
struct PendingRelease {
    command: RuntimeLineCommandId,
    owner: ReleaseOwner,
    voice: AudioVoiceId,
    output: RuntimeBundleAssetContext,
}

#[derive(Clone, Debug)]
enum ReleaseOwner {
    Handle(RuntimeLineHandleToken),
    Automatic(RuntimeVoiceSessionId),
}

impl ReleaseOwner {
    fn complete(self, command: RuntimeLineCommandId) -> RuntimeLineHostOutcome {
        RuntimeLineHostOutcome::Voice(match self {
            Self::Handle(handle) => RuntimeVoiceCommandOutcome::Released { command, handle },
            Self::Automatic(session) => RuntimeVoiceCommandOutcome::Stopped { command, session },
        })
    }
}

impl LineVoiceAudio {
    pub fn prepare(
        &mut self,
        commands: Vec<RuntimeLineHostCommand>,
        mut output_bus: impl FnMut(RuntimeBundleAssetContext) -> Option<AudioBusId>,
        audio: &mut Vec<AudioCommandEnvelope>,
        outcomes: &mut Vec<RuntimeLineHostOutcome>,
    ) {
        for command in commands {
            let RuntimeLineHostCommand::Voice(command) = command else {
                continue;
            };
            let dispatch = command.command().audio_dispatch();
            match command {
                RuntimeVoiceCommand::StartDialogueVoice { command, ticket } => {
                    if self.starts.contains_key(&dispatch) {
                        continue;
                    }
                    let output = ticket.bundle();
                    let Some(bus) = output_bus(output) else {
                        outcomes.push(rejected(
                            command,
                            "audio_unavailable",
                            "audio output is unavailable".to_owned(),
                        ));
                        continue;
                    };
                    let session = RuntimeVoiceSessionId::for_activation(command.activation());
                    let voice = AudioVoiceId::new(session.as_str())
                        .expect("line voice session ID is valid");
                    if self.playing.contains_key(&voice) {
                        outcomes.push(rejected(
                            command,
                            "audio_duplicate_start",
                            "this dialogue occurrence already owns playback".to_owned(),
                        ));
                        continue;
                    }
                    let recording = ticket.resource().bundle_asset_id();
                    let resource = AudioResourceId::new(recording.as_str())
                        .expect("catalog voice audio resource ID is valid");
                    self.starts.insert(
                        dispatch,
                        PendingStart {
                            command,
                            resource: resource.clone(),
                            voice: voice.clone(),
                            session,
                            output,
                        },
                    );
                    audio.push(AudioCommandEnvelope::new(
                        dispatch,
                        AudioCommand::Play {
                            voice,
                            resource,
                            bus,
                            gain: GainDbMilli::UNITY,
                            pan: PanMilli::CENTER,
                            loop_mode: AudioLoopMode::None,
                            start_frame: 0,
                            fade_in: AudioMillis::ZERO,
                        },
                    ));
                }
                RuntimeVoiceCommand::ReleaseDialogueVoice {
                    command,
                    handle,
                    policy,
                } => {
                    let session = RuntimeVoiceSessionId::for_activation(handle.activation());
                    let owner = ReleaseOwner::Handle(handle);
                    let fade_out = match policy {
                        RuntimeDropPolicy::Stop { fade } => AudioMillis::new(
                            u32::try_from(fade.as_nanos().div_ceil(1_000_000)).unwrap_or(u32::MAX),
                        ),
                        RuntimeDropPolicy::Default | RuntimeDropPolicy::Cancel => AudioMillis::ZERO,
                        RuntimeDropPolicy::Finish
                        | RuntimeDropPolicy::Release
                        | RuntimeDropPolicy::Detach => {
                            outcomes.push(owner.complete(command));
                            continue;
                        }
                    };
                    self.prepare_release(command, owner, &session, fade_out, audio, outcomes);
                }
                RuntimeVoiceCommand::StopDialogueVoice { command, session } => {
                    self.prepare_release(
                        command,
                        ReleaseOwner::Automatic(session.clone()),
                        &session,
                        AudioMillis::ZERO,
                        audio,
                        outcomes,
                    );
                }
            }
        }
    }

    /// Exact physical bundle for an issued line playback command.
    #[must_use]
    pub fn output_context(&self, dispatch: AudioDispatchId) -> Option<RuntimeBundleAssetContext> {
        self.starts
            .get(&dispatch)
            .map(|start| start.output)
            .or_else(|| self.releases.get(&dispatch).map(|release| release.output))
    }

    /// Whether this output is still needed by an admitted physical voice.
    #[must_use]
    pub fn uses_output(&self, output: RuntimeBundleAssetContext) -> bool {
        self.starts.values().any(|start| start.output == output)
            || self
                .playing
                .values()
                .any(|playback| playback.output == output)
            || self
                .releases
                .values()
                .any(|release| release.output == output)
    }

    fn prepare_release(
        &mut self,
        command: RuntimeLineCommandId,
        owner: ReleaseOwner,
        session: &RuntimeVoiceSessionId,
        fade_out: AudioMillis,
        audio: &mut Vec<AudioCommandEnvelope>,
        outcomes: &mut Vec<RuntimeLineHostOutcome>,
    ) {
        let voice = AudioVoiceId::new(session.as_str()).expect("line voice session ID is valid");
        let Some(playing) = self.playing.get(&voice) else {
            outcomes.push(owner.complete(command));
            return;
        };
        let dispatch = command.audio_dispatch();
        if self.releases.contains_key(&dispatch) {
            return;
        }
        self.releases.insert(
            dispatch,
            PendingRelease {
                command,
                owner,
                voice: voice.clone(),
                output: playing.output,
            },
        );
        audio.push(AudioCommandEnvelope::new(
            dispatch,
            AudioCommand::Stop { voice, fade_out },
        ));
    }

    pub fn observe(&mut self, events: &[AudioEvent], outcomes: &mut Vec<RuntimeLineHostOutcome>) {
        for event in events {
            match event {
                AudioEvent::PlaybackStarted {
                    playback,
                    voice,
                    resource,
                } => {
                    if self
                        .starts
                        .get(playback)
                        .is_some_and(|start| &start.voice == voice && &start.resource == resource)
                    {
                        let start = self
                            .starts
                            .remove(playback)
                            .expect("matching start is pending");
                        self.playing.insert(
                            start.voice,
                            PlayingVoice {
                                dispatch: *playback,
                                output: start.output,
                            },
                        );
                        outcomes.push(RuntimeLineHostOutcome::Voice(
                            RuntimeVoiceCommandOutcome::Started {
                                command: start.command,
                                session: start.session,
                            },
                        ));
                    }
                }
                AudioEvent::PlaybackEnded {
                    playback, voice, ..
                } => {
                    if self
                        .playing
                        .get(voice)
                        .is_some_and(|playing| playing.dispatch == *playback)
                    {
                        self.playing.remove(voice);
                        self.releases.retain(|_, release| {
                            if &release.voice != voice {
                                return true;
                            }
                            outcomes.push(release.owner.clone().complete(release.command.clone()));
                            false
                        });
                    }
                }
                AudioEvent::CommandFailed { dispatch, failure } => {
                    if let Some(start) = self.starts.remove(dispatch) {
                        outcomes.push(rejected(
                            start.command,
                            "audio_start_rejected",
                            format!("{failure:?}"),
                        ));
                    }
                    if let Some(release) = self.releases.remove(dispatch) {
                        if matches!(failure, AudioFailure::UnknownVoice { voice } if *voice == release.voice)
                        {
                            self.playing.remove(&release.voice);
                            outcomes.push(release.owner.complete(release.command));
                        } else {
                            outcomes.push(rejected(
                                release.command,
                                "audio_release_rejected",
                                format!("{failure:?}"),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn rejected(command: RuntimeLineCommandId, code: &str, message: String) -> RuntimeLineHostOutcome {
    RuntimeLineHostOutcome::Voice(RuntimeVoiceCommandOutcome::Rejected {
        command,
        failure: RuntimeVoiceFailure {
            code: code.to_owned(),
            message,
        },
    })
}
