//! Converts existing step results into platform-independent profiling samples.

use crate::{
    engine::FlowFiberStatus,
    step::{RuntimeStepStats, RuntimeStepStopReason},
};
use arcweft_profile::{PureWork, RuntimeSample, RuntimeStop};

pub fn runtime_sample(
    stats: &RuntimeStepStats,
    stop: RuntimeStepStopReason,
    status: &FlowFiberStatus,
    host_requests: usize,
    host_completions: usize,
) -> RuntimeSample {
    let stop = match stop {
        RuntimeStepStopReason::OneOp => RuntimeStop::OneOp,
        RuntimeStepStopReason::Output => RuntimeStop::Output,
        RuntimeStepStopReason::BudgetExhausted => RuntimeStop::BudgetExhausted,
        RuntimeStepStopReason::Done => RuntimeStop::Done,
        RuntimeStepStopReason::Failed => RuntimeStop::Failed,
        RuntimeStepStopReason::Blocked => match status {
            FlowFiberStatus::NeedWaiting(_)
            | FlowFiberStatus::WaitingMany(_)
            | FlowFiberStatus::HostCall(_) => RuntimeStop::WaitingForHost,
            FlowFiberStatus::ActionWaiting(_)
            | FlowFiberStatus::Dialogue(_)
            | FlowFiberStatus::Choice(_) => RuntimeStop::WaitingForInput,
            FlowFiberStatus::DurationWaiting(_) => RuntimeStop::WaitingForTime,
            _ => RuntimeStop::Blocked,
        },
    };
    let counter = |value| u64::try_from(value).unwrap_or(u64::MAX);
    RuntimeSample {
        executed_ops: stats.executed_ops,
        pending_ops: stats.pending_ops_before.max(stats.pending_ops_after),
        child_fibers: stats.child_fibers,
        pure: PureWork {
            calls: counter(stats.pure.pure_calls),
            awbc_program_calls: counter(stats.pure.awbc_pure_program_calls),
            vm_calls: counter(stats.pure.vm_calls),
            jit_calls: counter(stats.pure.jit_calls),
            aot_calls: counter(stats.pure.aot_calls),
            math_calls: counter(stats.pure.math_calls),
            batch_items: counter(stats.pure.batch_items),
            parallel_work_units: counter(stats.pure.parallel_work_units),
        },
        host_requests,
        host_completions,
        stop,
    }
}
