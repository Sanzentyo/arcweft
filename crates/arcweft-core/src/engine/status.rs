//! Host-visible observations of a suspended or terminal flow. A continuation
//! can contain affine values and host leases. Only the public state crosses
//! the reporting boundary.

use super::{AwaitManyProgress, FlowFiberStatus, FlowStatusLabelStyle, WaitingManyStatus};
use crate::step::RuntimeHostCallId;
use crate::task::{NeedId, TaskId};

/// One step's public state. Return values, runtime diagnostics and dialogue
/// activations belong to their respective report fields and events.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FlowStepState {
    Running,
    ActionWaiting,
    DurationWaiting { remaining_ns: u64 },
    Dialogue,
    NeedWaiting { need: NeedId },
    WaitingMany(AwaitManyProgress),
    HostCall { id: RuntimeHostCallId },
    Choice { id: Option<String> },
    Done,
    Failed,
}

impl From<&FlowFiberStatus> for FlowStepState {
    fn from(status: &FlowFiberStatus) -> Self {
        match status {
            FlowFiberStatus::Running => Self::Running,
            FlowFiberStatus::ActionWaiting(_) => Self::ActionWaiting,
            FlowFiberStatus::DurationWaiting(wait) => Self::DurationWaiting {
                remaining_ns: wait.remaining().as_nanos(),
            },
            FlowFiberStatus::Dialogue(_) => Self::Dialogue,
            FlowFiberStatus::NeedWaiting(state) => Self::NeedWaiting {
                need: state.handle.need_id(),
            },
            FlowFiberStatus::WaitingMany(state) => Self::WaitingMany(state.progress()),
            FlowFiberStatus::HostCall(state) => Self::HostCall {
                id: state.id.clone(),
            },
            FlowFiberStatus::Choice(state) => Self::Choice {
                id: state.id().map(str::to_owned),
            },
            FlowFiberStatus::Done(_) => Self::Done,
            FlowFiberStatus::Failed(_) => Self::Failed,
        }
    }
}

impl AwaitManyProgress {
    fn from_results<T>(task: TaskId, results: &[Option<T>]) -> Self {
        Self {
            task,
            completed: results.iter().flatten().count(),
            total: results.len(),
        }
    }
}

impl WaitingManyStatus {
    fn progress(&self) -> AwaitManyProgress {
        match self {
            Self::Native(state) => {
                AwaitManyProgress::from_results(state.base.correlation().task_id, &state.results)
            }
            Self::Program(state) => {
                AwaitManyProgress::from_results(state.base.correlation().task_id, &state.results)
            }
            Self::Observed(progress) => progress.clone(),
        }
    }
}

impl FlowFiberStatus {
    /// Human-readable label. Use [`FlowStepState`] for structured step data.
    #[must_use]
    pub fn status_label(&self, style: FlowStatusLabelStyle) -> String {
        let compact = style == FlowStatusLabelStyle::Compact;
        match self {
            Self::Running => "running".to_owned(),
            Self::ActionWaiting(_) => "action_waiting".to_owned(),
            Self::DurationWaiting(_) if compact => "duration_waiting".to_owned(),
            Self::DurationWaiting(wait) => {
                format!("duration_waiting {}ns", wait.remaining().as_nanos())
            }
            Self::Dialogue(_) => "dialogue".to_owned(),
            Self::NeedWaiting(_) if compact => "need_waiting".to_owned(),
            Self::NeedWaiting(state) => format!("need_waiting {}", state.handle.need_id()),
            Self::WaitingMany(_) if compact => "waiting_many".to_owned(),
            Self::WaitingMany(state) => {
                let progress = state.progress();
                format!(
                    "waiting_many {} {}/{}",
                    progress.task, progress.completed, progress.total
                )
            }
            Self::HostCall(_) if compact => "host_call".to_owned(),
            Self::HostCall(state) => format!("host_call {}", state.id.0),
            Self::Choice(_) if compact => "choice".to_owned(),
            Self::Choice(state) => format!("choice {}", state.id().unwrap_or("-")),
            Self::Done(exit) if style == FlowStatusLabelStyle::Debug => format!("done {exit:?}"),
            Self::Done(exit) => exit.status_label(),
            Self::Failed(message) if compact => format!("failed:{message}"),
            Self::Failed(message) => format!("failed {message}"),
        }
    }
}
