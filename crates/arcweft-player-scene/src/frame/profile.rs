//! Opt-in CPU wall-time aggregates for the native and browser frame pipelines.

use arcweft_profile::Profile;
use serde::Serialize;

/// Counts and durations for the current player's frame updates.
#[derive(Clone, Default, Serialize)]
pub struct FrameCpuProfile {
    #[serde(flatten)]
    pub pipeline: Profile,
    pub unchanged_frames: u64,
    /// Published frames with a dialogue line still revealing glyphs.
    pub revealing_frames: u64,
}

impl FrameCpuProfile {
    pub fn record_publication(
        &mut self,
        frame: &arcweft_render_wgpu::geometry::PreparedFrame,
        elapsed: f64,
    ) {
        self.pipeline
            .phases
            .record(arcweft_profile::Phase::PublishFrame, elapsed);
        if frame.has_revealing_dialogue() {
            self.revealing_frames = self.revealing_frames.saturating_add(1);
        }
    }
}
