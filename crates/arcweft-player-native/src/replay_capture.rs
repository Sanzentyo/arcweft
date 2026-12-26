//! Deterministic headless input and color capture for the Native player.

use crate::dev_capture::{NativePlayerCaptureError, NativePlayerCaptureRequest, capture_viewport};
use arcweft_bundle::ArcweftBundle;
use arcweft_layout::ScalePolicy;
use arcweft_player_scene::{
    fonts::PlayerFontSet,
    frame::{
        FrameCpuProfile, PlayerFrameFit, PlayerFramePlannerState, PlayerFrameRequest,
        PlayerFrameTime,
    },
    images::BundleImageCatalog,
    input::{DialogueProgress, InputController, InputOutcome, InputPointerModifiers},
};
use arcweft_presentation::input::{KeyPhase, PointerId, ViewportPoint};
use arcweft_profile::{Clock, Phase, Recorder};
use arcweft_render_wgpu::{
    geometry::{PreparedFrame, RenderPreferences, RenderViewport},
    offscreen::SharedOffscreenCapture,
};
use arcweft_runtime_driver::{
    clock::RuntimeClockStep,
    session::{BundleSession, BundleSessionOptions, BundleStepInput},
};
use serde::{Deserialize, Serialize};
use std::time::Instant;
use thiserror::Error;

const REPLAY_SCHEMA_VERSION: u32 = 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReplay {
    schema: u32,
    width: u32,
    height: u32,
    commands: Vec<ReplayCommand>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ReplayCommand {
    Tick { count: u32 },
    Move { x: f32, y: f32 },
    Press { x: f32, y: f32 },
    Release { x: f32, y: f32 },
    Key { key: String },
    Resize { width: u32, height: u32 },
    Mark { name: String },
    Capture,
}

/// Selects the render path and detailed CPU instrumentation for a headless replay.
pub struct NativeReplayOptions {
    pub full_frame_reference: bool,
    pub cpu_profile: bool,
}

#[derive(Serialize)]
pub struct NativeReplayReport {
    logical_tick: u64,
    full_frames: u64,
    partial_frames: u64,
    damage_pixels: u64,
    image_uploads: u64,
    image_bytes: u64,
    captures: usize,
    first_frame_submitted_ms: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    marks: Vec<ReplayMark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu: Option<FrameCpuProfile>,
}

#[derive(Serialize)]
struct ReplayMark {
    name: String,
    logical_tick: u64,
    elapsed_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu: Option<FrameCpuProfile>,
}

#[derive(Debug, Error)]
pub enum NativeReplayError {
    #[error(transparent)]
    Capture(#[from] NativePlayerCaptureError),
    #[error(transparent)]
    ViewEvent(#[from] arcweft_runtime_driver::view_runtime::BundleViewEventDispatchError),
    #[error("unsupported Native replay schema {0}")]
    Schema(u32),
    #[error("this headless capture requires an external host adapter for {0}")]
    ExternalHost(&'static str),
    #[error("could not write Native replay frame: {0}")]
    Write(#[from] std::io::Error),
}

struct ReplayPlayer<'a> {
    session: BundleSession,
    images: BundleImageCatalog,
    planner: PlayerFramePlannerState,
    input: InputController,
    capture: SharedOffscreenCapture,
    frame: Option<PreparedFrame>,
    viewport: RenderViewport,
    profile: Option<(&'a dyn Clock, FrameCpuProfile)>,
    tick: u64,
}

/// Replays player input and writes each requested capture before advancing.
pub fn capture_native_replay(
    bundle: &ArcweftBundle,
    replay: NativeReplay,
    options: NativeReplayOptions,
    mut save: impl FnMut(usize, u32, u32, &[u8]) -> std::io::Result<()>,
) -> Result<NativeReplayReport, NativeReplayError> {
    if replay.schema != REPLAY_SCHEMA_VERSION {
        return Err(NativeReplayError::Schema(replay.schema));
    }
    let origin = Instant::now();
    let clock = || origin.elapsed().as_secs_f64() * 1000.0;
    let mut player = ReplayPlayer::new(
        bundle,
        replay.width,
        replay.height,
        options.cpu_profile.then_some(&clock as &dyn Clock),
        options.full_frame_reference,
    )?;
    player.tick()?;
    let first_frame_submitted_ms = clock();
    let mut captures = 0;
    let mut marks = Vec::new();
    for command in replay.commands {
        match command {
            ReplayCommand::Capture => {
                let frame = player.frame.as_ref().expect("initial frame was prepared");
                let rgba = player
                    .capture
                    .update_surface(frame, true)
                    .map_err(NativePlayerCaptureError::from)?
                    .expect("capture requested RGBA pixels");
                save(
                    captures,
                    player.viewport.physical_width,
                    player.viewport.physical_height,
                    &rgba,
                )?;
                captures += 1;
            }
            ReplayCommand::Mark { name } => marks.push(ReplayMark {
                name,
                logical_tick: player.tick,
                elapsed_ms: clock(),
                cpu: player.profile.as_ref().map(|(_, profile)| profile.clone()),
            }),
            command => player.apply(command)?,
        }
    }
    let (surface, images) = player.capture.surface_stats();
    Ok(NativeReplayReport {
        logical_tick: player.tick,
        full_frames: surface.full_frames,
        partial_frames: surface.partial_frames,
        damage_pixels: surface.damage_pixels,
        image_uploads: images.count,
        image_bytes: images.bytes,
        captures,
        first_frame_submitted_ms,
        marks,
        cpu: player.profile.map(|(_, profile)| profile),
    })
}

impl<'a> ReplayPlayer<'a> {
    fn new(
        bundle: &ArcweftBundle,
        width: u32,
        height: u32,
        clock: Option<&'a dyn Clock>,
        full_frame_reference: bool,
    ) -> Result<Self, NativePlayerCaptureError> {
        let fonts = PlayerFontSet::bundled_default();
        let mut planner = PlayerFramePlannerState::new();
        fonts.register_with_planner(&mut planner)?;
        let mut capture = pollster::block_on(SharedOffscreenCapture::new(
            wgpu::TextureFormat::Rgba8UnormSrgb,
        ))?;
        fonts.register_with_offscreen_capture(&mut capture)?;
        if full_frame_reference {
            capture.set_full_frame_reference();
        }
        Ok(Self {
            session: BundleSession::new(bundle, BundleSessionOptions::for_player())?,
            images: BundleImageCatalog::from_bundle(bundle)?,
            planner,
            input: InputController::for_player(),
            capture,
            frame: None,
            viewport: capture_viewport(NativePlayerCaptureRequest::new(width, height, 1))?,
            profile: clock.map(|clock| (clock, FrameCpuProfile::default())),
            tick: 0,
        })
    }

    fn tick(&mut self) -> Result<(), NativeReplayError> {
        if !self.input.dialogue_backlog_open() && !self.session.is_finished() {
            self.tick = self.tick.saturating_add(1);
            let clock = RuntimeClockStep::from_millis(self.tick, 16)
                .map_err(NativePlayerCaptureError::from)?;
            let mut recorder = self
                .profile
                .as_mut()
                .map(|(clock, profile)| Recorder::new(*clock, &mut profile.pipeline));
            let step = self.session.step_with_clock_recording_profile(
                clock,
                BundleStepInput::default(),
                recorder.as_mut(),
            );
            if !step.requested_tasks.is_empty() || !step.requested_host_calls.is_empty() {
                return Err(NativeReplayError::ExternalHost("task or HostCall"));
            }
        }
        self.paint()
    }

    fn paint(&mut self) -> Result<(), NativeReplayError> {
        let start = self.profile.as_ref().map(|(clock, _)| clock.now_millis());
        let mut recorder = self
            .profile
            .as_mut()
            .map(|(clock, profile)| Recorder::new(*clock, &mut profile.pipeline));
        let candidate = self
            .planner
            .prepare_candidate_recording_profile(
                &self.input,
                PlayerFrameRequest {
                    presentation: self.session.presentation(),
                    fx_definitions: self.session.fx_definitions(),
                    images: (&self.images).into(),
                    style_program: self.session.view_style_program(),
                    style_environment: &self.session.presentation_environment(),
                    style_palettes: self.session.view_style_palettes(),
                    viewport: self.viewport,
                    fit: PlayerFrameFit::design_1280x720(ScalePolicy::Contain),
                    time: PlayerFrameTime::runtime(self.tick.saturating_mul(16)),
                    preferences: RenderPreferences::default(),
                },
                recorder.as_mut(),
            )
            .map_err(NativePlayerCaptureError::from)?;
        candidate
            .prepare_view_render()
            .map_err(NativePlayerCaptureError::from)?;
        let publication = self
            .planner
            .publication_guard()
            .preflight_candidate(&candidate)
            .map_err(NativePlayerCaptureError::from)?;
        if let Some(((clock, profile), start)) = self.profile.as_mut().zip(start) {
            profile
                .pipeline
                .phases
                .record(Phase::PrepareFrame, clock.now_millis() - start);
        }
        let before = self
            .profile
            .as_ref()
            .map(|(clock, _)| (self.capture.surface_stats().0, clock.now_millis()));
        self.capture
            .update_surface(candidate.prepared(), false)
            .map_err(NativePlayerCaptureError::from)?;
        if let Some(((clock, profile), (previous, start))) = self.profile.as_mut().zip(before) {
            if self.capture.surface_stats().0 == previous {
                profile.unchanged_frames = profile.unchanged_frames.saturating_add(1);
            } else {
                profile
                    .pipeline
                    .phases
                    .record(Phase::AcquireAndEncode, clock.now_millis() - start);
            }
        }
        let start = self.profile.as_ref().map(|(clock, _)| clock.now_millis());
        let (frame, ()) = publication
            .publish_with(candidate, &mut self.input, |_| ())
            .map_err(NativePlayerCaptureError::from)?;
        if let Some(((clock, profile), start)) = self.profile.as_mut().zip(start) {
            profile.record_publication(&frame.frame, clock.now_millis() - start);
        }
        self.frame = Some(frame.frame);
        Ok(())
    }

    fn apply(&mut self, command: ReplayCommand) -> Result<(), NativeReplayError> {
        let frame = self.frame.as_ref().expect("initial frame was prepared");
        let pointer = PointerId(0);
        let mods = InputPointerModifiers::new(false);
        let outcome = match command {
            ReplayCommand::Tick { count } => {
                for _ in 0..count {
                    self.tick()?;
                }
                return Ok(());
            }
            ReplayCommand::Move { x, y } => {
                self.input
                    .pointer_move(frame, pointer, ViewportPoint::new(x, y))
            }
            ReplayCommand::Press { x, y } => {
                self.input
                    .pointer_down(frame, pointer, ViewportPoint::new(x, y), mods)
            }
            ReplayCommand::Release { x, y } => {
                self.input
                    .pointer_up(frame, pointer, ViewportPoint::new(x, y), mods)
            }
            ReplayCommand::Key { key } => self.input.keyboard(frame, &key, KeyPhase::Down),
            ReplayCommand::Resize { width, height } => {
                self.viewport =
                    capture_viewport(NativePlayerCaptureRequest::new(width, height, 1))?;
                return self.paint();
            }
            ReplayCommand::Capture => unreachable!("capture handled by replay writer"),
            ReplayCommand::Mark { .. } => unreachable!("marks are handled by the replay loop"),
        };
        self.deliver(outcome)?;
        self.paint()
    }

    fn deliver(&mut self, mut outcome: InputOutcome) -> Result<(), NativeReplayError> {
        self.input
            .apply_dialogue_backlog_actions(&mut outcome, &self.session.presentation().dialogue);
        if !outcome.clipboard_requests.is_empty() {
            return Err(NativeReplayError::ExternalHost("clipboard input"));
        }
        match outcome.dialogue_progress {
            DialogueProgress::None => {}
            DialogueProgress::Reveal { target } => {
                self.session.queue_dialogue_reveal_completion(target)
            }
            DialogueProgress::Advance { target } => self.session.queue_dialogue_advance(target),
        }
        for action in outcome.dialogue_input_actions {
            self.session
                .queue_dialogue_input_action(action.observed, action.action)
                .map_err(NativePlayerCaptureError::from)?;
        }
        for action in outcome.actions {
            self.session
                .queue_semantic_action(&action)
                .map_err(NativePlayerCaptureError::from)?;
        }
        for invocation in outcome.view_handler_invocations {
            self.session.queue_view_handler_invocation(&invocation)?;
        }
        self.session
            .queue_text_control_write_backs(outcome.text_control_write_backs)
            .map_err(NativePlayerCaptureError::from)?;
        Ok(())
    }
}
