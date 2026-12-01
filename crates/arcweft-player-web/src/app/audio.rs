use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use arcweft_audio_codec::{AudioDecodeLimits, decode_audio};
use arcweft_bundle::BundleArtifact;
use arcweft_interaction_model::audio::{
    AudioCommand, AudioCommandEnvelope, AudioDispatchId, AudioEvent, AudioFailure, AudioLoopMode,
    AudioPlaybackEndReason, AudioResourceId, AudioVoiceId,
};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState, AudioScheduledSourceNode,
    GainNode, StereoPannerNode,
};

pub(super) struct BrowserAudio {
    context: Option<AudioContext>,
    waiting: Vec<(AudioCommandEnvelope, Option<BundleArtifact>)>,
    playing: BTreeMap<AudioVoiceId, BrowserPlayback>,
    ended: Rc<RefCell<Vec<(AudioVoiceId, AudioDispatchId)>>>,
    events: Vec<AudioEvent>,
    resume_failure: Rc<RefCell<Option<AudioFailure>>>,
}

struct BrowserPlayback {
    dispatch: AudioDispatchId,
    source: AudioBufferSourceNode,
    gain: GainNode,
    pan: StereoPannerNode,
    ended_reason: AudioPlaybackEndReason,
    _ended: Closure<dyn FnMut()>,
}

impl BrowserAudio {
    pub(super) fn new() -> Self {
        Self {
            context: None,
            waiting: Vec::new(),
            playing: BTreeMap::new(),
            ended: Rc::default(),
            events: Vec::new(),
            resume_failure: Rc::default(),
        }
    }

    pub(super) fn needs_activation(&self) -> bool {
        !self.waiting.is_empty()
            && self
                .context
                .as_ref()
                .is_some_and(|context| context.state() == AudioContextState::Suspended)
    }

    pub(super) fn resume(&mut self) -> Result<(), JsValue> {
        if self.waiting.is_empty() && self.context.is_none() {
            return Ok(());
        }
        if let Some(context) = &self.context {
            if context.state() == AudioContextState::Running {
                return Ok(());
            }
        } else {
            self.context = Some(AudioContext::new()?);
        }
        let resumed = self
            .context
            .as_ref()
            .expect("created an audio context")
            .resume()?;
        let failure = Rc::clone(&self.resume_failure);
        spawn_local(async move {
            if let Err(error) = JsFuture::from(resumed).await {
                *failure.borrow_mut() = Some(js_failure(error));
            }
        });
        Ok(())
    }

    pub(super) fn submit(
        &mut self,
        commands: Vec<AudioCommandEnvelope>,
        mut original_artifact: impl FnMut(AudioDispatchId) -> Option<BundleArtifact>,
    ) {
        for envelope in commands {
            if envelope.dispatch.line.is_none() {
                self.events.push(AudioEvent::CommandFailed {
                    dispatch: envelope.dispatch,
                    failure: backend("browser output supports recorded line voice playback"),
                });
                continue;
            }
            if self.context.is_none() {
                match AudioContext::new() {
                    Ok(context) => self.context = Some(context),
                    Err(error) => {
                        self.events.push(AudioEvent::CommandFailed {
                            dispatch: envelope.dispatch,
                            failure: js_failure(error),
                        });
                        continue;
                    }
                }
            }
            let artifact = if matches!(envelope.command, AudioCommand::Play { .. }) {
                let Some(artifact) = original_artifact(envelope.dispatch) else {
                    self.events.push(AudioEvent::CommandFailed {
                        dispatch: envelope.dispatch,
                        failure: backend("recording's original audio artifact is unavailable"),
                    });
                    continue;
                };
                Some(artifact)
            } else {
                None
            };
            self.waiting.push((envelope, artifact));
        }
    }

    pub(super) fn drain(&mut self) -> Vec<AudioEvent> {
        if let Some(failure) = self.resume_failure.take() {
            self.events
                .extend(
                    self.waiting
                        .drain(..)
                        .map(|(envelope, _)| AudioEvent::CommandFailed {
                            dispatch: envelope.dispatch,
                            failure: failure.clone(),
                        }),
                );
        }
        for (voice, dispatch) in self.ended.take() {
            if self
                .playing
                .get(&voice)
                .is_some_and(|playback| playback.dispatch == dispatch)
            {
                let playback = self
                    .playing
                    .remove(&voice)
                    .expect("audio end identity was checked");
                self.events.push(AudioEvent::PlaybackEnded {
                    playback: dispatch,
                    voice,
                    reason: playback.ended_reason,
                });
            }
        }
        if let Some(context) = self.context.clone()
            && context.state() == AudioContextState::Running
        {
            for (envelope, artifact) in std::mem::take(&mut self.waiting) {
                let dispatch = envelope.dispatch;
                if let Err(failure) = self.dispatch(&context, envelope, artifact.as_ref()) {
                    self.events
                        .push(AudioEvent::CommandFailed { dispatch, failure });
                }
            }
        }
        std::mem::take(&mut self.events)
    }

    fn dispatch(
        &mut self,
        context: &AudioContext,
        envelope: AudioCommandEnvelope,
        artifact: Option<&BundleArtifact>,
    ) -> Result<(), AudioFailure> {
        match envelope.command {
            AudioCommand::Play {
                voice,
                resource,
                bus,
                gain,
                pan,
                loop_mode: AudioLoopMode::None,
                start_frame: 0,
                fade_in,
            } => {
                let artifact = artifact.expect("the audio command retains its exact bundle");
                let graph = artifact
                    .bundle()
                    .audio
                    .as_ref()
                    .ok_or_else(|| backend("audio graph is unavailable"))?;
                let master = graph
                    .buses
                    .iter()
                    .find(|candidate| candidate.id == bus && candidate.id == graph.master_bus)
                    .ok_or(AudioFailure::UnknownBus { bus })?;
                let amplitude = if master.muted {
                    0.0
                } else {
                    gain.linear_amplitude() * master.gain.linear_amplitude()
                };
                if self.playing.contains_key(&voice) {
                    return Err(backend("dialogue voice is already playing"));
                }
                let buffer = recording_buffer(context, artifact, &resource)?;
                let source = context.create_buffer_source().map_err(js_failure)?;
                let volume = context.create_gain().map_err(js_failure)?;
                let panner = context.create_stereo_panner().map_err(js_failure)?;
                source.set_buffer(Some(&buffer));
                panner.pan().set_value(pan.normalized());
                let now = context.current_time();
                if fade_in == arcweft_interaction_model::audio::AudioMillis::ZERO {
                    volume.gain().set_value(amplitude);
                } else {
                    volume
                        .gain()
                        .set_value_at_time(0.0, now)
                        .map_err(js_failure)?;
                    volume
                        .gain()
                        .linear_ramp_to_value_at_time(
                            amplitude,
                            now + f64::from(fade_in.get()) / 1_000.0,
                        )
                        .map_err(js_failure)?;
                }
                source
                    .connect_with_audio_node(&volume)
                    .map_err(js_failure)?;
                volume
                    .connect_with_audio_node(&panner)
                    .map_err(js_failure)?;
                panner
                    .connect_with_audio_node(&context.destination())
                    .map_err(js_failure)?;
                let ended = Rc::clone(&self.ended);
                let ending_voice = voice.clone();
                let dispatch = envelope.dispatch;
                let end_callback = Closure::wrap(Box::new(move || {
                    ended.borrow_mut().push((ending_voice.clone(), dispatch))
                }) as Box<dyn FnMut()>);
                let scheduled: &AudioScheduledSourceNode = source.as_ref();
                scheduled.set_onended(Some(end_callback.as_ref().unchecked_ref()));
                let playback = BrowserPlayback {
                    dispatch,
                    source,
                    gain: volume,
                    pan: panner,
                    ended_reason: AudioPlaybackEndReason::Finished,
                    _ended: end_callback,
                };
                playback.source.start().map_err(js_failure)?;
                self.playing.insert(voice.clone(), playback);
                self.events.push(AudioEvent::PlaybackStarted {
                    playback: dispatch,
                    voice,
                    resource,
                });
                Ok(())
            }
            AudioCommand::Stop { voice, fade_out } => {
                let playback = self
                    .playing
                    .get_mut(&voice)
                    .ok_or(AudioFailure::UnknownVoice { voice })?;
                let scheduled: &AudioScheduledSourceNode = playback.source.as_ref();
                if fade_out == arcweft_interaction_model::audio::AudioMillis::ZERO {
                    scheduled.stop().map_err(js_failure)?;
                } else {
                    let now = context.current_time();
                    let stop = now + f64::from(fade_out.get()) / 1_000.0;
                    let gain = playback.gain.gain();
                    gain.cancel_scheduled_values(now).map_err(js_failure)?;
                    gain.set_value_at_time(gain.value(), now)
                        .map_err(js_failure)?;
                    gain.linear_ramp_to_value_at_time(0.0, stop)
                        .map_err(js_failure)?;
                    scheduled.stop_with_when(stop).map_err(js_failure)?;
                }
                playback.ended_reason = AudioPlaybackEndReason::Stopped;
                Ok(())
            }
            _ => Err(backend("unsupported recorded dialogue audio command")),
        }
    }
}

impl Drop for BrowserPlayback {
    fn drop(&mut self) {
        let scheduled: &AudioScheduledSourceNode = self.source.as_ref();
        scheduled.set_onended(None);
        let _ = self.source.disconnect();
        let _ = self.gain.disconnect();
        let _ = self.pan.disconnect();
    }
}

impl Drop for BrowserAudio {
    fn drop(&mut self) {
        self.playing.clear();
        if let Some(context) = &self.context {
            let _ = context.close();
        }
    }
}

fn recording_buffer(
    context: &AudioContext,
    artifact: &BundleArtifact,
    resource: &AudioResourceId,
) -> Result<AudioBuffer, AudioFailure> {
    let bundle = artifact.bundle();
    let asset = bundle
        .audio
        .as_ref()
        .and_then(|graph| graph.assets.iter().find(|asset| &asset.id == resource))
        .ok_or_else(|| AudioFailure::UnknownResource {
            resource: resource.clone(),
        })?;
    let encoded = bundle
        .audio_asset_bytes(resource.as_str())
        .map_err(|error| backend(&error.to_string()))?
        .ok_or_else(|| AudioFailure::UnknownResource {
            resource: resource.clone(),
        })?;
    let pcm = decode_audio(encoded, asset.format, AudioDecodeLimits::default())
        .map_err(|error| backend(&error.to_string()))?;
    let frames = u32::try_from(pcm.frame_count())
        .map_err(|_| backend("recording frame count exceeds Web Audio's supported range"))?;
    let buffer = context
        .create_buffer(
            u32::from(pcm.channels()),
            frames,
            pcm.sample_rate_hz() as f32,
        )
        .map_err(js_failure)?;
    for channel in 0..pcm.channels() {
        let samples = pcm
            .samples()
            .iter()
            .skip(usize::from(channel))
            .step_by(usize::from(pcm.channels()))
            .copied()
            .collect::<Vec<_>>();
        buffer
            .copy_to_channel(&samples, i32::from(channel))
            .map_err(js_failure)?;
    }
    Ok(buffer)
}

fn backend(message: &str) -> AudioFailure {
    AudioFailure::Backend {
        message: message.to_owned(),
    }
}

fn js_failure(error: JsValue) -> AudioFailure {
    backend(&format!("Web Audio: {error:?}"))
}
