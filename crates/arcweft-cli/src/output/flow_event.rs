//! Public flow observations for the source runner. The CLI never exports
//! dialogue targets, bound payloads or resumable continuations.

use arcweft_core::{
    plan::FlowEvent,
    runtime_id::{DialogueActivationId, RuntimePublicLabel},
    task::{NeedId, TaskId},
};
use arcweft_interaction_model::choice::ChoiceInstanceId;
use std::fmt;

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum FlowEventReport {
    DialogueLine {
        activation: DialogueActivationId,
        line: RuntimePublicLabel,
    },
    DialogueAbandoned {
        activation: DialogueActivationId,
    },
    LineCancelled {
        trigger: String,
    },
    ChoicePresented {
        id: Option<String>,
        instances: Vec<ChoiceInstanceId>,
    },
    ChoiceSelected {
        id: Option<String>,
        instance: ChoiceInstanceId,
        option: String,
    },
    AwaitStarted {
        need: NeedId,
        task: Option<TaskId>,
    },
    AwaitReady {
        need: NeedId,
        value_label: Option<String>,
    },
    AwaitProgress {
        need: NeedId,
        ratio: f32,
        label: Option<String>,
    },
    Goto {
        target: RuntimePublicLabel,
    },
    Return {
        value: String,
    },
    Done,
}

impl From<FlowEvent> for FlowEventReport {
    fn from(event: FlowEvent) -> Self {
        match event {
            FlowEvent::DialogueLine {
                activation, line, ..
            } => Self::DialogueLine {
                activation,
                line: line.public_label(),
            },
            FlowEvent::DialogueAbandoned { activation } => Self::DialogueAbandoned { activation },
            FlowEvent::LineCancelled { trigger } => Self::LineCancelled { trigger },
            FlowEvent::ChoicePresented { id, options } => Self::ChoicePresented {
                id,
                instances: options.into_iter().map(|option| option.instance).collect(),
            },
            FlowEvent::ChoiceSelected {
                id,
                instance,
                option,
            } => Self::ChoiceSelected {
                id,
                instance,
                option,
            },
            FlowEvent::AwaitStarted { need, task } => Self::AwaitStarted { need, task },
            FlowEvent::AwaitReady { need, value } => Self::AwaitReady {
                need,
                value_label: value.map(|payload| payload.label()),
            },
            FlowEvent::AwaitProgress { need, progress } => Self::AwaitProgress {
                need,
                ratio: progress.ratio(),
                label: progress.label().map(str::to_owned),
            },
            FlowEvent::Goto { target } => Self::Goto {
                target: target.public_label(),
            },
            FlowEvent::Return { value } => Self::Return { value },
            FlowEvent::Done => Self::Done,
        }
    }
}

impl fmt::Display for FlowEventReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DialogueLine { line, .. } => write!(f, "dialogue {line}"),
            Self::DialogueAbandoned { .. } => f.write_str("dialogue_abandoned"),
            Self::LineCancelled { trigger } => write!(f, "line_cancelled {trigger}"),
            Self::ChoicePresented { id, .. } => {
                write!(f, "choice_presented {}", id.as_deref().unwrap_or("-"))
            }
            Self::ChoiceSelected { id, option, .. } => write!(
                f,
                "choice_selected {} {option}",
                id.as_deref().unwrap_or("-")
            ),
            Self::AwaitStarted { need, task } => {
                write!(f, "await_started {need} ")?;
                match task {
                    Some(task) => write!(f, "{task}"),
                    None => f.write_str("-"),
                }
            }
            Self::AwaitReady { need, value_label } => write!(
                f,
                "await_ready {need} {}",
                value_label.as_deref().unwrap_or("-")
            ),
            Self::AwaitProgress { need, ratio, label } => {
                write!(f, "await_progress {need} ")?;
                match label {
                    Some(label) => f.write_str(label),
                    None => write!(f, "{ratio}"),
                }
            }
            Self::Goto { target } => write!(f, "goto {target}"),
            Self::Return { value } => write!(f, "return {value}"),
            Self::Done => f.write_str("done"),
        }
    }
}
