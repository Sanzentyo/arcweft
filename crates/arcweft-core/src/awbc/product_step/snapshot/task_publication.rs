use crate::task::{TaskEvent, TaskEventKind};
use crate::value::{AwbcRuntimeValueSnapshot, AwbcRuntimeValueSnapshotError};

pub type AwbcProductTaskEventSaveSnapshot = TaskEvent<AwbcRuntimeValueSnapshot>;
pub type AwbcProductTaskEventKindSaveSnapshot = TaskEventKind<AwbcRuntimeValueSnapshot>;

impl AwbcProductTaskEventSaveSnapshot {
    pub(super) fn from_admitted_live(
        event: &TaskEvent,
        owner: &crate::task::RuntimeProgramOwner,
    ) -> Result<Self, AwbcRuntimeValueSnapshotError> {
        Ok(Self {
            correlation: event.correlation,
            cursor: event.cursor,
            kind: match &event.kind {
                TaskEventKind::ProgramTerminal(_) => {
                    return Err(AwbcRuntimeValueSnapshotError::QueuedProgramRetirement {
                        task: Box::new(event.correlation),
                    });
                }
                TaskEventKind::Ready(value) => AwbcProductTaskEventKindSaveSnapshot::Ready(
                    AwbcRuntimeValueSnapshot::from_admitted_runtime_value(value.value(), owner)?,
                ),
                TaskEventKind::InfrastructureFailure(error) => {
                    AwbcProductTaskEventKindSaveSnapshot::InfrastructureFailure(error.clone())
                }
                TaskEventKind::Cancelled => AwbcProductTaskEventKindSaveSnapshot::Cancelled,
                TaskEventKind::Progress(progress) => {
                    AwbcProductTaskEventKindSaveSnapshot::Progress(progress.clone())
                }
            },
        })
    }

    pub(super) fn into_admitted_live<'a>(
        self,
        owner: impl Into<crate::value::RuntimeValueRestoreContext<'a>>,
    ) -> Result<TaskEvent, AwbcRuntimeValueSnapshotError> {
        let owner = owner.into();
        Ok(TaskEvent {
            correlation: self.correlation,
            cursor: self.cursor,
            kind: match self.kind {
                AwbcProductTaskEventKindSaveSnapshot::ProgramTerminal(_) => {
                    return Err(AwbcRuntimeValueSnapshotError::QueuedProgramRetirement {
                        task: Box::new(self.correlation),
                    });
                }
                AwbcProductTaskEventKindSaveSnapshot::Ready(value) => {
                    let value = value.into_admitted_runtime_value(owner)?;
                    TaskEventKind::Ready(value.into())
                }
                AwbcProductTaskEventKindSaveSnapshot::InfrastructureFailure(error) => {
                    TaskEventKind::InfrastructureFailure(error)
                }
                AwbcProductTaskEventKindSaveSnapshot::Cancelled => TaskEventKind::Cancelled,
                AwbcProductTaskEventKindSaveSnapshot::Progress(progress) => {
                    TaskEventKind::Progress(progress)
                }
            },
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn queued_task_codec_rejects_bare_program_retirement() {
        use super::{AwbcProductTaskEventKindSaveSnapshot, TaskEventKind};
        use crate::task::ProgramTaskTerminal;

        let wire = r#"{"ProgramTerminal":"Cancelled"}"#;
        assert!(serde_json::from_str::<AwbcProductTaskEventKindSaveSnapshot>(wire).is_err());
        let forged =
            AwbcProductTaskEventKindSaveSnapshot::ProgramTerminal(ProgramTaskTerminal::Cancelled);
        assert!(serde_json::to_vec(&forged).is_err());
        assert_eq!(
            serde_json::to_vec(&TaskEventKind::<crate::value::AwbcRuntimeValueSnapshot>::Cancelled)
                .unwrap(),
            br#""Cancelled""#
        );
    }
}

/// Fixed `TaskId` atoms cannot be JSON object keys. Version-one persistence uses
/// defining task order and rejects duplicate or reordered rows at decode.
pub(super) mod rows {
    use crate::task::{TaskId, TaskPublicationCursor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    pub(in crate::awbc::product_step::snapshot) fn serialize<S: Serializer>(
        values: &BTreeMap<TaskId, TaskPublicationCursor>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        values.iter().collect::<Vec<_>>().serialize(serializer)
    }

    pub(in crate::awbc::product_step::snapshot) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<TaskId, TaskPublicationCursor>, D::Error> {
        let rows = Vec::<(TaskId, TaskPublicationCursor)>::deserialize(deserializer)?;
        let mut values = BTreeMap::new();
        let mut previous = None;
        for (task, cursor) in rows {
            if previous.is_some_and(|previous| previous >= task) {
                return Err(serde::de::Error::custom(
                    "task publication rows must have unique increasing task identities",
                ));
            }
            previous = Some(task);
            values.insert(task, cursor);
        }
        Ok(values)
    }
}
