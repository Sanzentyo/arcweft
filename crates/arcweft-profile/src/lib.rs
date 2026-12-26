//! Portable profiling data with monotonic clocks supplied by the host.
//!
//! Profiling is independent of logical time, artifacts, execution budgets, and saves.

use serde::Serialize;
use std::collections::BTreeMap;

pub const PROFILE_SCHEMA_VERSION: u32 = 1;

/// Compiler, runtime, host, and presentation wall-time phases.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    SourceLoad,
    ParseAndLower,
    SemanticAnalysis,
    Verification,
    RuntimePlan,
    ViewLowering,
    ProductBytecode,
    AotLowering,
    ExecutorPrepare,
    HostIngress,
    RuntimeExecution,
    RuntimePresentation,
    ViewEvaluation,
    StyleResolution,
    ViewGeometry,
    ViewLayout,
    SceneGeometry,
    ControlText,
    ViewText,
    ObservationProjection,
    ObservationSerialization,
    HostDispatch,
    RuntimeUpdate,
    SessionRestore,
    SessionCapture,
    PrepareFrame,
    AcquireAndEncode,
    PublishFrame,
}

/// A host-owned stopwatch. Applications may use a monotonic wall clock or a
/// deterministic test clock.
pub trait Clock {
    fn now_millis(&self) -> f64;
}

impl<F: Fn() -> f64> Clock for F {
    fn now_millis(&self) -> f64 {
        self()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Timing {
    pub samples: u64,
    pub total_millis: f64,
    pub max_millis: f64,
}

impl Timing {
    pub fn record_millis(&mut self, millis: f64) {
        if millis.is_finite() && millis >= 0.0 {
            self.samples = self.samples.saturating_add(1);
            self.total_millis = (self.total_millis + millis).min(f64::MAX);
            self.max_millis = self.max_millis.max(millis);
        }
    }
}

/// A bounded rollup of active wall time. The total of nested phases must not
/// be interpreted as end-to-end elapsed time.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PhaseTimings(BTreeMap<Phase, Timing>);

impl PhaseTimings {
    pub fn record(&mut self, phase: Phase, millis: f64) {
        self.0.entry(phase).or_default().record_millis(millis);
    }

    pub fn timing(&self, phase: Phase) -> Option<Timing> {
        self.0.get(&phase).copied()
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeStop {
    OneOp,
    WaitingForHost,
    WaitingForInput,
    WaitingForTime,
    Blocked,
    Output,
    BudgetExhausted,
    Done,
    Failed,
}

/// Deterministic runtime work aggregated separately from the elapsed phases.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RuntimeWork {
    pub steps: u64,
    pub executed_ops: u64,
    pub max_pending_ops: u64,
    pub max_child_fibers: u64,
    pub pure: PureWork,
    pub host_requests: u64,
    pub host_completions: u64,
    pub stops: BTreeMap<RuntimeStop, u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeSample {
    pub executed_ops: usize,
    pub pending_ops: usize,
    pub child_fibers: usize,
    pub pure: PureWork,
    pub host_requests: usize,
    pub host_completions: usize,
    pub stop: RuntimeStop,
}

/// Work already counted by the engine, including the actual callable backend.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PureWork {
    pub calls: u64,
    pub awbc_program_calls: u64,
    pub vm_calls: u64,
    pub jit_calls: u64,
    pub aot_calls: u64,
    pub math_calls: u64,
    pub batch_items: u64,
    pub parallel_work_units: u64,
}

impl PureWork {
    fn accumulate(&mut self, delta: Self) {
        self.calls = self.calls.saturating_add(delta.calls);
        self.awbc_program_calls = self
            .awbc_program_calls
            .saturating_add(delta.awbc_program_calls);
        self.vm_calls = self.vm_calls.saturating_add(delta.vm_calls);
        self.jit_calls = self.jit_calls.saturating_add(delta.jit_calls);
        self.aot_calls = self.aot_calls.saturating_add(delta.aot_calls);
        self.math_calls = self.math_calls.saturating_add(delta.math_calls);
        self.batch_items = self.batch_items.saturating_add(delta.batch_items);
        self.parallel_work_units = self
            .parallel_work_units
            .saturating_add(delta.parallel_work_units);
    }
}

impl RuntimeWork {
    pub fn record(&mut self, sample: RuntimeSample) {
        self.steps = self.steps.saturating_add(1);
        self.executed_ops = self
            .executed_ops
            .saturating_add(as_u64(sample.executed_ops));
        self.max_child_fibers = self.max_child_fibers.max(as_u64(sample.child_fibers));
        self.max_pending_ops = self.max_pending_ops.max(as_u64(sample.pending_ops));
        self.pure.accumulate(sample.pure);
        self.host_requests = self
            .host_requests
            .saturating_add(as_u64(sample.host_requests));
        self.host_completions = self
            .host_completions
            .saturating_add(as_u64(sample.host_completions));
        let stops = self.stops.entry(sample.stop).or_default();
        *stops = stops.saturating_add(1);
    }
}

fn as_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Profile {
    schema: u32,
    pub phases: PhaseTimings,
    pub runtime: RuntimeWork,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            schema: PROFILE_SCHEMA_VERSION,
            phases: PhaseTimings::default(),
            runtime: RuntimeWork::default(),
        }
    }
}

/// Mutable profiling session at a host boundary.
pub struct Recorder<'a> {
    clock: &'a dyn Clock,
    profile: &'a mut Profile,
}

impl<'a> Recorder<'a> {
    pub fn new(clock: &'a dyn Clock, profile: &'a mut Profile) -> Self {
        Self { clock, profile }
    }

    pub fn now_millis(&self) -> f64 {
        self.clock.now_millis()
    }

    pub fn record_since(&mut self, phase: Phase, start_millis: f64) {
        self.profile
            .phases
            .record(phase, self.now_millis() - start_millis);
    }

    pub fn record_runtime(&mut self, sample: RuntimeSample) {
        self.profile.runtime.record(sample);
    }
}

pub fn measure<T>(profile: Option<&mut Recorder<'_>>, phase: Phase, run: impl FnOnce() -> T) -> T {
    let Some(profile) = profile else { return run() };
    let start = profile.now_millis();
    let result = run();
    profile.record_since(phase, start);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn measures_host_time_without_changing_the_result() {
        let millis = Cell::new(100.0);
        let clock = || millis.get();
        let mut profile = Profile::default();
        {
            let mut recorder = Recorder::new(&clock, &mut profile);
            assert_eq!(
                measure(Some(&mut recorder), Phase::Verification, || {
                    millis.set(108.0);
                    42
                }),
                42
            );
            let result = measure(Some(&mut recorder), Phase::Verification, || {
                millis.set(111.0);
                Err::<(), _>("failed")
            });
            assert_eq!(result, Err("failed"));
        }
        assert_eq!(
            profile.phases.timing(Phase::Verification),
            Some(Timing {
                samples: 2,
                total_millis: 11.0,
                max_millis: 8.0,
            })
        );
    }
}
