use arcweft_agent_protocol::protocol::{AgentSessionInfo, ObservationEnvelope};
use arcweft_agent_runner::session::{AgentObservationSource, AgentSession};
use arcweft_runtime_driver::task::RuntimeTaskOwner;
use thiserror::Error;

use crate::ReplBaseSnapshot;

use super::runtime_task::{cancel_task, list_tasks};
use super::types::{
    CancelCommand, LoadCommand, ObserveCommand, ReloadCommand, ReplCancelOutcome,
    ReplCommandDiagnostic, ReplCommandDiagnosticCode, ReplTaskList, StepCommand, TasksCommand,
};

/// Host/session integration boundary for user-visible REPL commands.
pub trait ReplCommandHost {
    /// Live observation may drive the target. Only a replay host can serve
    /// observations during a read-only trace session.
    fn observation_source(&self) -> AgentObservationSource {
        AgentObservationSource::Live
    }

    fn session_info(&mut self) -> ReplCommandHostResult<AgentSessionInfo>;

    fn observe(&mut self, command: &ObserveCommand) -> ReplCommandHostResult<ObservationEnvelope>;

    fn step(&mut self, command: &StepCommand) -> ReplCommandHostResult<ObservationEnvelope>;

    fn tasks(&mut self, _command: &TasksCommand) -> ReplCommandHostResult<ReplTaskList> {
        Err(task_host_unavailable("inspection"))
    }

    fn cancel(&mut self, _command: &CancelCommand) -> ReplCommandHostResult<ReplCancelOutcome> {
        Err(task_host_unavailable("cancellation"))
    }
}

/// Project-loading adapter. Implementations live in CLI/MCP/LSP hosts because
/// file IO and project compilation are not command-state ownership.
pub trait ReplProjectLoader {
    fn load(&mut self, command: &LoadCommand) -> ReplCommandHostResult<ReplBaseSnapshot>;

    fn reload(&mut self, command: &ReloadCommand) -> ReplCommandHostResult<ReplBaseSnapshot>;
}

/// Adapter from the existing `AgentSession` trait to the command host boundary.
pub struct AgentSessionReplCommandHost<'a, S>
where
    S: AgentSession,
{
    session: &'a mut S,
    task_owner: Option<RuntimeTaskOwnerProjection<S>>,
}

type RuntimeTaskOwnerProjection<S> = fn(&mut S) -> &mut dyn RuntimeTaskOwner;

fn task_host_unavailable(operation: &str) -> ReplCommandHostError {
    ReplCommandHostError::unsupported(format!(
        "task {operation} is not available for this host adapter"
    ))
}

/// Error returned by a host adapter.
pub type ReplCommandHostResult<T> = Result<T, ReplCommandHostError>;

/// Stable host/loader error shape.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("{message}")]
pub struct ReplCommandHostError {
    pub code: ReplCommandDiagnosticCode,
    pub message: String,
}

impl<'a, S> AgentSessionReplCommandHost<'a, S>
where
    S: AgentSession,
{
    #[must_use]
    pub fn new(session: &'a mut S) -> Self {
        Self {
            session,
            task_owner: None,
        }
    }

    /// Uses the runtime task owner inside the same session that observes and steps.
    #[must_use]
    pub fn with_runtime_task_owner(
        session: &'a mut S,
        task_owner: RuntimeTaskOwnerProjection<S>,
    ) -> Self {
        Self {
            session,
            task_owner: Some(task_owner),
        }
    }
}

impl<S> ReplCommandHost for AgentSessionReplCommandHost<'_, S>
where
    S: AgentSession,
{
    fn observation_source(&self) -> AgentObservationSource {
        self.session.observation_source()
    }

    fn session_info(&mut self) -> ReplCommandHostResult<AgentSessionInfo> {
        self.session
            .info()
            .map_err(ReplCommandHostError::from_error)
    }

    fn observe(&mut self, command: &ObserveCommand) -> ReplCommandHostResult<ObservationEnvelope> {
        self.session
            .observe(command.request.clone())
            .map_err(ReplCommandHostError::from_error)
    }

    fn step(&mut self, command: &StepCommand) -> ReplCommandHostResult<ObservationEnvelope> {
        self.session
            .step_frames(command.frames)
            .map_err(ReplCommandHostError::from_error)
    }

    fn tasks(&mut self, command: &TasksCommand) -> ReplCommandHostResult<ReplTaskList> {
        let task_owner = self
            .task_owner
            .ok_or_else(|| task_host_unavailable("inspection"))?;
        Ok(list_tasks(task_owner(self.session), command))
    }

    fn cancel(&mut self, command: &CancelCommand) -> ReplCommandHostResult<ReplCancelOutcome> {
        let task_owner = self
            .task_owner
            .ok_or_else(|| task_host_unavailable("cancellation"))?;
        cancel_task(task_owner(self.session), command)
    }
}

impl ReplCommandHostError {
    #[must_use]
    pub fn new(code: ReplCommandDiagnosticCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ReplCommandDiagnosticCode::HostUnavailable, message)
    }

    #[must_use]
    pub fn from_error(error: impl std::error::Error) -> Self {
        Self::new(ReplCommandDiagnosticCode::HostError, error.to_string())
    }

    #[must_use]
    pub fn into_diagnostic(self) -> ReplCommandDiagnostic {
        ReplCommandDiagnostic::error(self.code, self.message)
    }
}
