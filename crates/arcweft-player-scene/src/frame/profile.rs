//! Opt-in CPU wall-time aggregates for the native and browser frame pipelines.

use arcweft_profile::Profile;
use serde::Serialize;

/// Counts and durations for the current player's frame updates.
#[derive(Default, Serialize)]
pub struct FrameCpuProfile {
    #[serde(flatten)]
    pub pipeline: Profile,
    pub unchanged_frames: u64,
}
