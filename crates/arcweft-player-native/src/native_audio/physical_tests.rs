use std::time::{Duration, Instant};

use arcweft_core::engine::{FlowExit, FlowFiberStatus};
use arcweft_runtime_driver::{
    clock::RuntimeClockStep,
    line_voice::LineVoiceAudio,
    session::{BundleSession, BundleStepInput},
};

use super::*;

#[test]
#[ignore = "requires a Windows output device and an authored voice acceptance AWFB"]
fn awfb_line_audio_reaches_the_native_output_callback() {
    let path = std::env::var_os("ARW_ACCEPTANCE_LINE_VOICE_AWFB").expect("voice AWFB path");
    let bytes = std::fs::read(path).expect("authored voice AWFB bytes");
    let (mut session, bundle) =
        BundleSession::from_awfb_bytes_with_bundle(&bytes, Default::default())
            .expect("accepted voice product session");
    let mut native = NativeAudioRuntime::from_bundle(bundle.bundle())
        .expect("native output device opens")
        .expect("bundle has an AudioGraph");
    let mut bridge = LineVoiceAudio::default();
    let bundle_context = session.active_generation().bundle_asset_context();
    let mut line_outcomes = Vec::new();
    let mut trace = Vec::new();
    let mut tick = 1;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(15) {
        let mut audio_events = Vec::new();
        native.drain_events(&mut audio_events);
        bridge.observe(&audio_events, &mut line_outcomes);
        trace.extend(audio_events.iter().cloned());
        let mut step = session.step_with_clock(
            RuntimeClockStep::from_millis(tick, 16).unwrap(),
            BundleStepInput {
                audio_events,
                line_outcomes: std::mem::take(&mut line_outcomes),
                ..Default::default()
            },
        );
        assert!(step.diagnostics.is_empty(), "{:?}", step.diagnostics);
        bridge.prepare(
            step.line_commands,
            |expected| {
                assert_eq!(expected, bundle_context);
                Some(native.master_bus().clone())
            },
            &mut step.audio_commands,
            &mut line_outcomes,
        );
        let mut command_failures = Vec::new();
        native.submit_commands(step.audio_commands, &mut command_failures);
        assert!(command_failures.is_empty(), "{command_failures:?}");
        if let Some((dialogue, _)) = step.presentation.dialogue.waiting_entries().next() {
            session.queue_dialogue_advance(dialogue.advance_target().unwrap());
        }
        if let FlowFiberStatus::Done(exit) = step.fiber_status {
            assert_eq!(exit, FlowExit::Return("voice_verified".to_owned()));
            let starts = trace
                .iter()
                .filter_map(|event| match event {
                    AudioEvent::PlaybackStarted {
                        playback, resource, ..
                    } => Some((*playback, resource.as_str())),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                starts
                    .iter()
                    .map(|(_, resource)| *resource)
                    .collect::<Vec<_>>(),
                [
                    "asset.voice.alice.voicecheck.greeting",
                    "asset.voice.alice.voicecheck.explicit",
                ]
            );
            assert_ne!(starts[0].0.line, starts[1].0.line);
            assert!(
                starts
                    .iter()
                    .all(|(dispatch, _)| trace.iter().any(|event| matches!(event,
                AudioEvent::PlaybackEnded { playback, .. } if playback == dispatch)))
            );
            assert!(!trace.iter().any(|event| matches!(
                event,
                AudioEvent::CommandFailed { .. } | AudioEvent::Xrun { .. }
            )));
            assert_eq!(native.output.dropped_event_count(), 0);
            println!(
                "{}",
                serde_json::json!({
                    "schema": "arcweft.native_line_audio_observation.v1",
                    "events": trace,
                    "sample_rate": native.output.sample_rate_hz(),
                    "channels": native.output.channels(),
                    "elapsed_millis": started.elapsed().as_millis(),
                })
            );
            return;
        }
        assert!(
            !matches!(step.fiber_status, FlowFiberStatus::Failed(_)),
            "{:?}",
            step.fiber_status
        );
        tick += 1;
        std::thread::sleep(Duration::from_millis(16));
    }
    panic!("physical playback did not reach the final dialogue continuation: {trace:?}");
}
