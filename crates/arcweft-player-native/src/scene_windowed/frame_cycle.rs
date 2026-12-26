//! Window-owned frame preparation, rendering, and boundary update order.

use super::{
    Arc, ArcweftBundle, BundleStepInput, FrameBoundary, Instant, ModifiersState,
    NativeAudioRuntime, NativeClipboardAdapter, NativeDesktopBackend, NativePlayerOptions,
    NativeSceneState, NativeSceneWindowError, NativeTextInputBridge, NativeTextInputFocusReason,
    PhysicalSize, PlayerFontSet, PlayerFramePlannerState, PlayerFrameRequest, PlayerPreparedFrame,
    PlayerPreparedFrameCandidate, PreparedSurfaceRenderSubmission, RenderPreferences,
    RenderViewport, RuntimeClockStep, SharedRenderer, Size, VecDeque, ViewGeometryConsumer,
    ViewGeometryConversionError, ViewGeometryConversionField, ViewGeometryPlatform, Window,
    WindowCloseSignal, WindowedEnvironmentIngressCommand, WindowedEnvironmentIngressCompletion,
    WindowedEnvironmentUpdateError, WindowedPatchIngressCompletion, WindowedPatchIngressMessage,
    WindowedRuntimeOutcome, WinitOwnedWindowDriver, restored_windowed_runtime_and_input,
    save_native_player_session, scene_aspect_size, surface_texture,
};
use arcweft_profile::{Phase, Recorder};
use arcweft_render_wgpu::geometry::view_final::PreparedViewRenderCandidate;

fn elapsed_cpu_millis(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

struct NativeFramePublicationCandidate {
    view_render: PreparedViewRenderCandidate,
    surface_frame: wgpu::SurfaceTexture,
    submission: PreparedSurfaceRenderSubmission,
}

impl NativeFramePublicationCandidate {
    fn commit(
        self,
        renderer: &mut SharedRenderer,
        queue: &wgpu::Queue,
        frame: &PlayerPreparedFrame,
    ) {
        debug_assert_eq!(
            self.view_render.generation(),
            frame.view_geometry().generation().value()
        );
        self.submission.submit(renderer, queue);
        self.surface_frame.present();
    }
}

impl NativeSceneState {
    #[expect(
        clippy::too_many_lines,
        reason = "native initialization acquires and validates one mutually dependent window, surface, device, renderer, session, and publication state"
    )]
    pub(super) async fn new(
        window: Arc<dyn Window>,
        title: String,
        bundle: ArcweftBundle,
        ingress_completion: WindowedPatchIngressCompletion,
        environment_completion: WindowedEnvironmentIngressCompletion,
        options: NativePlayerOptions,
    ) -> Result<Self, NativeSceneWindowError> {
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(|error| NativeSceneWindowError::SurfaceCreation(error.to_string()))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
            })
            .await
            .map_err(|_| NativeSceneWindowError::AdapterUnavailable)?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("arcweft-native-scene-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            })
            .await
            .map_err(|error| NativeSceneWindowError::DeviceRequest(error.to_string()))?;
        let capabilities = surface.get_capabilities(&adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| capabilities.formats.first().copied())
            .ok_or(NativeSceneWindowError::NoSurfaceFormat)?;
        let size = scene_aspect_size(window.surface_size(), options.frame_fit)?;
        let surface_configured = size.width != 0 && size.height != 0;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width,
            height: size.height,
            present_mode: capabilities
                .present_modes
                .iter()
                .copied()
                .find(|mode| *mode == wgpu::PresentMode::Fifo)
                .unwrap_or(wgpu::PresentMode::AutoVsync),
            desired_maximum_frame_latency: 2,
            alpha_mode: capabilities
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: Vec::new(),
        };
        if surface_configured {
            surface.configure(&device, &config);
        }
        let mut renderer = SharedRenderer::new(&device, &queue, format);
        if options.full_frame_reference {
            renderer.use_full_frame_reference();
        }
        let mut frame_planner = PlayerFramePlannerState::new();
        PlayerFontSet::bundled_default()
            .register_with_renderer_and_planner(&mut renderer, &mut frame_planner)
            .map_err(|error| NativeSceneWindowError::Font(error.to_string()))?;
        let close_signal = WindowCloseSignal::default();
        let owned_window = Arc::new(
            WinitOwnedWindowDriver::try_new(Arc::clone(&window), title, close_signal.clone())
                .map_err(NativeSceneWindowError::Window)?,
        );
        let backend = NativeDesktopBackend::builder()
            .with_owned_window_driver(owned_window)
            .build();
        let (runtime, input, next_tick) =
            restored_windowed_runtime_and_input(&bundle, backend, &options)?;
        let audio = NativeAudioRuntime::from_bundle(&bundle)?
            .map(|audio| {
                (
                    runtime.session().active_generation().bundle_asset_context(),
                    audio,
                )
            })
            .into_iter()
            .collect();
        let text_input = NativeTextInputBridge::new(options.text_input.clone());
        let mut state = Self {
            window,
            close_signal,
            surface,
            surface_configured,
            device,
            queue,
            config,
            renderer,
            frame_planner,
            runtime,
            audio,
            line_voice: Default::default(),
            line_voice_outcomes: Vec::new(),
            ingress_completion,
            environment_completion,
            input,
            clipboard: NativeClipboardAdapter::default(),
            keyboard_modifiers: ModifiersState::default(),
            text_input,
            window_ime_supported: true,
            window_ime_enabled: false,
            next_window_ime_serial: 1,
            frame_fit: options.frame_fit,
            session_save_out: options.session_save_out.clone(),
            session_save_on_exit_completed: false,
            frame_profile: options.render_stats.then(Default::default),
            prepared: None,
            pending_environment: VecDeque::new(),
            started_at: Instant::now(),
            next_tick,
        };
        if options.session_load.is_some() {
            let pending_voice = state.runtime.session().pending_voice_commands();
            state.submit_audio_commands(pending_voice, Vec::new());
        }
        Ok(state)
    }

    pub(super) fn take_close_requested(&self) -> bool {
        self.close_signal.take()
    }

    pub(super) fn finish_on_exit(&mut self) -> Result<(), NativeSceneWindowError> {
        if self.session_save_on_exit_completed {
            return Ok(());
        }
        if let Some(path) = &self.session_save_out {
            save_native_player_session(path, &self.runtime, &self.input, self.next_tick)?;
        }
        if let Some(profile) = &self.frame_profile {
            let surface = self.renderer.surface_render_stats();
            let images = self.renderer.image_upload_stats();
            println!(
                "{}",
                serde_json::json!({
                    "logical_tick": self.next_tick,
                    "full_frames": surface.full_frames,
                    "partial_frames": surface.partial_frames,
                    "cpu": profile,
                    "damage_pixels": surface.damage_pixels,
                    "image_uploads": images.count,
                    "image_bytes": images.bytes,
                })
            );
        }
        self.session_save_on_exit_completed = true;
        Ok(())
    }

    pub(super) fn resize(
        &mut self,
        requested: PhysicalSize<u32>,
    ) -> Result<(), NativeSceneWindowError> {
        let size = scene_aspect_size(requested, self.frame_fit)?;
        if size != requested {
            let _ = self.window.request_surface_size(Size::Physical(size));
        }
        if self.config.width == size.width && self.config.height == size.height {
            return Ok(());
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.renderer.invalidate_surface_frame();
        self.surface_configured = size.width != 0 && size.height != 0;
        if self.surface_configured {
            self.surface.configure(&self.device, &self.config);
        }
        Ok(())
    }

    pub(super) fn redraw(&mut self) -> Result<(), NativeSceneWindowError> {
        let start_runtime = self.frame_profile.as_ref().map(|_| Instant::now());
        self.runtime.pump_main_thread()?;
        self.step_runtime()?;
        if let Some((profile, start)) = self.frame_profile.as_mut().zip(start_runtime) {
            profile
                .pipeline
                .phases
                .record(Phase::RuntimeUpdate, elapsed_cpu_millis(start));
        }
        let start_preparation = self.frame_profile.as_ref().map(|_| Instant::now());
        let candidate = self.prepare_frame_candidate()?;
        self.sync_text_input_bridge(
            candidate.prepared(),
            NativeTextInputFocusReason::RedrawRefresh,
        )?;
        self.sync_window_ime(candidate.prepared());
        let view_render = self
            .surface_configured
            .then(|| candidate.prepare_view_render())
            .transpose()?;
        if let Some((profile, start)) = self.frame_profile.as_mut().zip(start_preparation) {
            profile
                .pipeline
                .phases
                .record(Phase::PrepareFrame, elapsed_cpu_millis(start));
        }
        let native_candidate = if let Some(view_render) = view_render
            && self.renderer.needs_surface_frame(candidate.prepared())
        {
            let start_encode = self.frame_profile.as_ref().map(|_| Instant::now());
            match self.prepare_native_publication(&candidate, view_render) {
                Ok(candidate) => {
                    if let Some((profile, start)) = self.frame_profile.as_mut().zip(start_encode) {
                        profile
                            .pipeline
                            .phases
                            .record(Phase::AcquireAndEncode, elapsed_cpu_millis(start));
                    }
                    Some(candidate)
                }
                Err(
                    NativeSceneWindowError::SurfaceLost | NativeSceneWindowError::SurfaceOutdated,
                ) => {
                    self.renderer.invalidate_surface_frame();
                    self.surface.configure(&self.device, &self.config);
                    self.window.request_redraw();
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        } else {
            if self.surface_configured
                && let Some(profile) = &mut self.frame_profile
            {
                profile.unchanged_frames = profile.unchanged_frames.saturating_add(1);
            }
            None
        };
        let start_publish = self.frame_profile.as_ref().map(|_| Instant::now());
        let (prepared, ()) = self.frame_planner.publication_guard().publish_with(
            candidate,
            &mut self.input,
            |frame| {
                if let Some(native_candidate) = native_candidate {
                    native_candidate.commit(&mut self.renderer, &self.queue, frame);
                }
            },
        )?;
        if let Some((profile, start)) = self.frame_profile.as_mut().zip(start_publish) {
            profile.record_publication(&prepared.frame, elapsed_cpu_millis(start));
        }
        let patch_outcomes = self.drain_patch_events_after_render_submitted()?;
        let environment_invalidated = self.drain_environment_boundary();
        if environment_invalidated
            || patch_outcomes
                .iter()
                .any(WindowedRuntimeOutcome::invalidates_prepared_frame)
        {
            self.prepared = None;
        } else {
            self.prepared = Some(prepared.frame);
        }
        Ok(())
    }

    fn drain_environment_boundary(&mut self) -> bool {
        let mut invalidated = false;
        while let Some(envelope) = self.pending_environment.pop_front() {
            let sequence = envelope.sequence();
            let command = envelope.command();
            let result = match command {
                WindowedEnvironmentIngressCommand::ReplaceProvider(values) => self
                    .runtime
                    .session_mut()
                    .update_presentation_environment_provider(values),
                WindowedEnvironmentIngressCommand::ClearProvider => self
                    .runtime
                    .session_mut()
                    .clear_presentation_environment_provider(),
            }
            .map_err(WindowedEnvironmentUpdateError::from)
            .and_then(|update| {
                let player = self
                    .frame_planner
                    .apply_environment_update(update)
                    .map_err(WindowedEnvironmentUpdateError::from)?;
                if player.prepared_work_discarded() {
                    self.prepared = None;
                }
                invalidated |= player.prepared_work_discarded() || player.redraw_requested();
                Ok(update)
            });
            self.environment_completion
                .completed_at_frame_boundary(sequence, command, &result);
            envelope.complete(result);
        }
        if invalidated {
            self.window.request_redraw();
        }
        invalidated
    }

    fn step_runtime(&mut self) -> Result<(), NativeSceneWindowError> {
        if self.input.dialogue_backlog_open() || self.runtime.session().is_finished() {
            return Ok(());
        }
        let mut events = Vec::new();
        for audio in self.audio.values_mut() {
            audio.drain_events(&mut events);
        }
        self.line_voice
            .observe(&events, &mut self.line_voice_outcomes);
        self.runtime.push_audio_events(events);
        let clock = RuntimeClockStep::from_millis(self.next_tick, 16)?;
        self.next_tick = self.next_tick.saturating_add(1);
        let origin = self.frame_profile.as_ref().map(|_| Instant::now());
        let wall_clock = || origin.map_or(0.0, elapsed_cpu_millis);
        let mut recorder = self
            .frame_profile
            .as_mut()
            .map(|profile| Recorder::new(&wall_clock, &mut profile.pipeline));
        let step = self.runtime.step_with_clock_profiled(
            clock,
            BundleStepInput {
                line_outcomes: std::mem::take(&mut self.line_voice_outcomes),
                ..BundleStepInput::default()
            },
            recorder.as_mut(),
        )?;
        self.submit_audio_commands(step.line_commands, step.audio_commands);
        Ok(())
    }

    fn submit_audio_commands(
        &mut self,
        line: Vec<arcweft_core::presentation::RuntimeLineHostCommand>,
        mut commands: Vec<arcweft_interaction_model::audio::AudioCommandEnvelope>,
    ) {
        use arcweft_interaction_model::audio::{AudioEvent, AudioFailure};
        let active = self
            .runtime
            .session()
            .active_generation()
            .bundle_asset_context();
        self.line_voice.prepare(
            line,
            |context| {
                if let Some(output) = self.audio.get(&context) {
                    return Some(output.master_bus().clone());
                }
                self.runtime
                    .audio_artifact(context)?
                    .bundle()
                    .audio
                    .as_ref()
                    .map(|graph| graph.master_bus.clone())
            },
            &mut commands,
            &mut self.line_voice_outcomes,
        );
        let mut events = Vec::new();
        for command in commands {
            let dispatch = command.dispatch;
            let context = self.line_voice.output_context(dispatch).unwrap_or(active);
            if let std::collections::btree_map::Entry::Vacant(slot) = self.audio.entry(context) {
                let result = self
                    .runtime
                    .audio_artifact(context)
                    .map_or(Ok(None), |artifact| {
                        NativeAudioRuntime::from_bundle(artifact.bundle())
                    });
                match result {
                    Ok(Some(output)) => {
                        slot.insert(output);
                    }
                    Ok(None) => {
                        events.push(AudioEvent::CommandFailed {
                            dispatch,
                            failure: AudioFailure::Backend {
                                message: "audio output is unavailable".to_owned(),
                            },
                        });
                        continue;
                    }
                    Err(error) => {
                        events.push(AudioEvent::CommandFailed {
                            dispatch,
                            failure: AudioFailure::Backend {
                                message: error.to_string(),
                            },
                        });
                        continue;
                    }
                }
            }
            self.audio
                .get_mut(&context)
                .expect("prepared native output")
                .submit_commands([command], &mut events);
        }
        self.line_voice
            .observe(&events, &mut self.line_voice_outcomes);
        self.runtime.push_audio_events(events);
        self.audio
            .retain(|context, _| *context == active || self.line_voice.uses_output(*context));
    }

    pub(super) fn apply_ingress_message(&mut self, message: WindowedPatchIngressMessage) {
        match message {
            WindowedPatchIngressMessage::Enqueue(envelope) => {
                let source = envelope.event.source();
                self.ingress_completion
                    .accepted_by_event_loop(envelope.sequence, source);
                self.runtime.push_patch_event(envelope.event);
            }
            WindowedPatchIngressMessage::RetainRejected(error) => {
                let (source, message) = error.rejection();
                self.runtime.retain_patch_ingress_rejection(source, message);
            }
        }
        self.window.request_redraw();
    }

    fn prepare_frame_candidate(
        &mut self,
    ) -> Result<PlayerPreparedFrameCandidate, NativeSceneWindowError> {
        let viewport = self.viewport()?;
        let elapsed = self.elapsed_millis();
        let session = self.runtime.session();
        let presentation = session.presentation();
        let fx_definitions = session.fx_definitions();
        let style_environment = session.presentation_environment();
        let origin = self.frame_profile.as_ref().map(|_| Instant::now());
        let clock = || origin.map_or(0.0, elapsed_cpu_millis);
        let mut recorder = self
            .frame_profile
            .as_mut()
            .map(|profile| Recorder::new(&clock, &mut profile.pipeline));
        Ok(self.frame_planner.prepare_candidate_recording_profile(
            &self.input,
            PlayerFrameRequest {
                presentation,
                fx_definitions,
                images: self.runtime.images()?,
                style_program: session.view_style_program(),
                style_environment: &style_environment,
                style_palettes: session.view_style_palettes(),
                viewport,
                fit: self.frame_fit,
                time: arcweft_player_scene::frame::PlayerFrameTime::runtime(elapsed),
                preferences: RenderPreferences::default(),
            },
            recorder.as_mut(),
        )?)
    }

    pub(super) fn prepare_frame(
        &mut self,
    ) -> Result<arcweft_player_scene::frame::PlayerPreparedFrame, NativeSceneWindowError> {
        let candidate = self.prepare_frame_candidate()?;
        self.frame_planner
            .publication_guard()
            .publish_with(candidate, &mut self.input, |_| ())
            .map(|(frame, ())| frame)
            .map_err(Into::into)
    }

    fn prepare_native_publication(
        &mut self,
        candidate: &PlayerPreparedFrameCandidate,
        view_render: PreparedViewRenderCandidate,
    ) -> Result<NativeFramePublicationCandidate, NativeSceneWindowError> {
        if !self.surface_configured {
            return Err(NativeSceneWindowError::InvalidSurfaceExtent {
                width: self.config.width,
                height: self.config.height,
            });
        }
        let surface_frame = surface_texture(self.surface.get_current_texture())?;
        let view = surface_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let submission = self.renderer.prepare_surface_to_view(
            &self.device,
            &self.queue,
            &view,
            candidate.prepared(),
        )?;
        Ok(NativeFramePublicationCandidate {
            view_render,
            surface_frame,
            submission,
        })
    }

    fn drain_patch_events_after_render_submitted(
        &mut self,
    ) -> Result<Vec<WindowedRuntimeOutcome>, NativeSceneWindowError> {
        let outcomes = self
            .runtime
            .drain_patch_boundary(FrameBoundary::AfterRenderSubmitted)?;
        self.ingress_completion
            .completed_at_frame_boundary(outcomes.len());
        if outcomes
            .iter()
            .any(|outcome| matches!(outcome, WindowedRuntimeOutcome::Restarted { .. }))
        {
            self.audio.clear();
            self.line_voice = Default::default();
            self.line_voice_outcomes.clear();
        }
        if !outcomes.is_empty() {
            self.window.request_redraw();
        }
        Ok(outcomes)
    }

    fn viewport(&self) -> Result<RenderViewport, NativeSceneWindowError> {
        let size = PhysicalSize::new(self.config.width, self.config.height);
        let scale_factor = self.window.scale_factor();
        ViewGeometryConversionError::scale_factor(ViewGeometryPlatform::Native, scale_factor)?;
        ViewGeometryConversionError::exact_f32(
            None,
            ViewGeometryPlatform::Native,
            ViewGeometryConsumer::Layout,
            ViewGeometryConversionField::ViewportWidth,
            i64::from(size.width) * 1_000,
        )?;
        ViewGeometryConversionError::exact_f32(
            None,
            ViewGeometryPlatform::Native,
            ViewGeometryConsumer::Layout,
            ViewGeometryConversionField::ViewportHeight,
            i64::from(size.height) * 1_000,
        )?;
        let logical = ViewGeometryConversionError::viewport_input(
            ViewGeometryPlatform::Native,
            f64::from(size.width) / scale_factor,
            f64::from(size.height) / scale_factor,
        )?;
        Ok(RenderViewport {
            logical_width: ViewGeometryConversionError::exact_f32(
                None,
                ViewGeometryPlatform::Native,
                ViewGeometryConsumer::Layout,
                ViewGeometryConversionField::ViewportWidth,
                i64::from(logical.rect.right_milli),
            )?,
            logical_height: ViewGeometryConversionError::exact_f32(
                None,
                ViewGeometryPlatform::Native,
                ViewGeometryConsumer::Layout,
                ViewGeometryConversionField::ViewportHeight,
                i64::from(logical.rect.bottom_milli),
            )?,
            physical_width: size.width,
            physical_height: size.height,
            scale_factor,
        })
    }

    pub(super) fn elapsed_millis(&self) -> u64 {
        u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}
