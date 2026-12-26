use crate::cell::CommittedReplCell;
use crate::diagnostics::{
    AgentSourceProjectionError, RuntimeAssertionDebugContext,
    project_runtime_assertion_debug_diagnostic,
};
use arcweft_agent_runner::config::AgentControllerRunReport;
use arcweft_core::{
    effect::{RuntimeArtifactFingerprint, RuntimeAssertionFailure},
    engine::FlowExit,
};
use arcweft_debug_model::event::DebugEventKind;
use arcweft_runtime_plan::assertion_identity::RuntimeAssertionProjectionError;
use arcweft_tooling::runtime_diagnostic::{
    RuntimeAssertionDiagnostic, project_runtime_assertion_fault,
};

use crate::binding::ReplBindingRecord;
use crate::cell::ReplCellExecutionStatus;

/// Monotonic generation id visible to tiering and binding projections.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ReplGenerationId(u64);

/// Generation projection for command adapters.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplGenerationEvidence {
    pub active_generation: ReplGenerationId,
    pub base_program_hash: String,
    pub overlay_hash: String,
    pub committed_cells: usize,
    pub invalidation_events: usize,
}

/// Binding projection for command adapters.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplBindingEvidence {
    pub base_program_hash: String,
    pub generation: ReplGenerationId,
    pub bindings: Vec<ReplBindingRecord>,
}

/// Count of one debug event family observed during VM execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplDebugEventCount {
    pub kind: DebugEventKind,
    pub count: usize,
}

/// Host-effect evidence retained when execution succeeds or fails after commit.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReplHostEffectEvidence {
    pub host_calls: usize,
    pub events_emitted: u64,
    pub partially_effectful: bool,
    pub event_kinds: Vec<ReplDebugEventCount>,
}

/// Failure of a committed cell, distinct from a nonfatal language assertion.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ReplExecutionError {
    #[error("{0}")]
    Runner(String),
    #[error(transparent)]
    Controller(#[from] arcweft_core::step::RuntimeDiagnostic),
    #[error("Agent controller exceeded execution step budget of {max_steps}")]
    StepBudget { max_steps: usize },
    #[error("Agent assertion failed ({kind:?}): {message}")]
    AgentAssertion {
        kind: arcweft_agent_protocol::protocol::AgentAssertionKind,
        message: String,
    },
    #[error(transparent)]
    Assertion(#[from] RuntimeAssertionProjectionError),
    #[error(transparent)]
    Source(#[from] AgentSourceProjectionError),
    #[error("REPL local binding(s) cannot cross cells without a supported snapshot: {}", .0.join(", "))]
    UnsupportedBindings(Vec<String>),
}

/// An observed failure and its exact cell-local labels. Only the original
/// failure and its artifact fingerprint are persisted as runtime identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplAssertionDiagnostic {
    failure: RuntimeAssertionFailure,
    artifact: RuntimeArtifactFingerprint,
    diagnostic: RuntimeAssertionDiagnostic,
}

impl ReplAssertionDiagnostic {
    fn project(
        cell: &CommittedReplCell,
        failure: RuntimeAssertionFailure,
    ) -> Result<Self, ReplExecutionError> {
        let fault = cell
            .diagnostics
            .project_assertion_failure(failure.clone())?;
        let diagnostic = project_runtime_assertion_fault(&fault)
            .try_map_spans(|span| cell.source.input_span(span))?;
        Ok(Self {
            failure,
            artifact: cell.diagnostics.artifact(),
            diagnostic,
        })
    }

    pub const fn failure(&self) -> &RuntimeAssertionFailure {
        &self.failure
    }
    pub const fn artifact(&self) -> RuntimeArtifactFingerprint {
        self.artifact
    }
    pub const fn diagnostic(&self) -> &RuntimeAssertionDiagnostic {
        &self.diagnostic
    }

    #[must_use]
    pub fn to_debug_diagnostic(
        &self,
        context: RuntimeAssertionDebugContext,
    ) -> arcweft_debug_model::diagnostic::DebugDiagnostic {
        project_runtime_assertion_debug_diagnostic(
            context,
            self.artifact,
            &self.failure,
            &self.diagnostic,
        )
    }
}

/// Deterministic VM execution record for one committed cell.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplExecutionRecord {
    pub status: ReplCellExecutionStatus,
    pub steps: usize,
    pub host_calls: usize,
    pub responses: Vec<arcweft_agent_protocol::protocol::AgentHostResponse>,
    pub events_emitted: u64,
    pub exit: Option<FlowExit>,
    pub assertion_diagnostics: Vec<ReplAssertionDiagnostic>,
    pub error: Option<ReplExecutionError>,
    pub host_effects: ReplHostEffectEvidence,
}

impl ReplGenerationId {
    #[must_use]
    pub const fn base() -> Self {
        Self(0)
    }

    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

impl ReplExecutionRecord {
    #[must_use]
    pub fn pending() -> Self {
        Self {
            status: ReplCellExecutionStatus::PendingExecution,
            steps: 0,
            host_calls: 0,
            responses: Vec::new(),
            events_emitted: 0,
            exit: None,
            assertion_diagnostics: Vec::new(),
            error: None,
            host_effects: ReplHostEffectEvidence::default(),
        }
    }

    #[must_use]
    pub(crate) fn from_report(
        report: AgentControllerRunReport,
        host_effects: ReplHostEffectEvidence,
        cell: &CommittedReplCell,
    ) -> Self {
        let mut record = Self {
            status: ReplCellExecutionStatus::Executed,
            steps: report.steps,
            host_calls: report.host_calls(),
            responses: report.responses,
            events_emitted: report.events_emitted,
            exit: Some(report.exit),
            assertion_diagnostics: Vec::with_capacity(report.assertion_failures.len()),
            error: None,
            host_effects,
        };
        for failure in report.assertion_failures {
            match ReplAssertionDiagnostic::project(cell, failure) {
                Ok(diagnostic) => record.assertion_diagnostics.push(diagnostic),
                Err(error) => {
                    record.status = ReplCellExecutionStatus::ExecutionFailed;
                    record.error = Some(error);
                    break;
                }
            }
        }
        record
    }

    #[must_use]
    pub(crate) fn from_error(
        error: ReplExecutionError,
        host_effects: ReplHostEffectEvidence,
    ) -> Self {
        Self {
            status: ReplCellExecutionStatus::ExecutionFailed,
            steps: 0,
            host_calls: host_effects.host_calls,
            responses: Vec::new(),
            events_emitted: host_effects.events_emitted,
            exit: None,
            assertion_diagnostics: Vec::new(),
            error: Some(error),
            host_effects,
        }
    }
}
