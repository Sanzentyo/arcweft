//! Structured JSON projection for typed REPL command results.
//!
//! This module intentionally does not format human terminal text. MCP, LSP,
//! CLI JSON mode, and tests can share this projection without reparsing the
//! CLI's human output.

use serde_json::{Value, json};
use std::num::NonZeroUsize;

use crate::{
    ReplBaseChangeOutcome, ReplBindingEvidence, ReplBindingRecord, ReplBindingStatus,
    ReplCapabilityReport, ReplCellId, ReplCellList, ReplCellRecord, ReplCodegenStatus,
    ReplDebugEventCount, ReplExecutionRecord, ReplGenerationEvidence, ReplGenerationId,
    ReplHostEffectEvidence, ReplProgramStats, ReplTierDiagnostic, ReplTierDiagnosticSeverity,
    ReplTierInvalidationReason, ReplTierInvalidationToken, ReplTierStatusProjection,
    ReplTierStatusRecord, ReplTransactionError, ReplWarmOutcome, ReplWarmUnsupportedReason,
};

use super::types::{
    ReplBackgroundQueuedEvidence, ReplBackgroundRequest, ReplCancelEvidence, ReplCancelOutcome,
    ReplCancelTarget, ReplCellSubmissionEvidence, ReplCommandDiagnostic, ReplCommandEvidence,
    ReplCommandId, ReplCommandResult, ReplCommandStatus, ReplCommandTarget,
    ReplGenerationCommandEvidence, ReplHelpEvidence, ReplLoadEvidence, ReplObservationEvidence,
    ReplReloadEvidence, ReplResetEvidence, ReplStepEvidence, ReplTaskRecord, ReplTasksEvidence,
    ReplUndoEvidence,
};

/// Projection controls for protocol-facing REPL command JSON.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ReplCommandJsonOptions {
    pub max_items: NonZeroUsize,
    pub max_string_bytes: NonZeroUsize,
    pub include_diagnostics: bool,
}

impl Default for ReplCommandJsonOptions {
    fn default() -> Self {
        Self {
            max_items: const { NonZeroUsize::new(32).unwrap() },
            max_string_bytes: const { NonZeroUsize::new(240).unwrap() },
            include_diagnostics: true,
        }
    }
}

impl ReplCommandJsonOptions {
    /// The same visibility decision applies to a result and any protocol mirror.
    #[must_use]
    pub fn diagnostics<'a>(
        &self,
        diagnostics: &'a [ReplCommandDiagnostic],
    ) -> &'a [ReplCommandDiagnostic] {
        if self.include_diagnostics {
            diagnostics
        } else {
            &[]
        }
    }

    /// The command envelope is shared by the session and host-specific extensions.
    #[must_use]
    pub fn command(
        &self,
        id: ReplCommandId,
        status: ReplCommandStatus,
        evidence: Value,
        diagnostics: &[ReplCommandDiagnostic],
    ) -> Value {
        let mut result = json!({
            "command_id": id,
            "status": status.as_str(),
            "diagnostics": self.diagnostics(diagnostics),
        });
        result["evidence"] = evidence;
        result
    }
}

/// Converts one typed command result into structured JSON evidence.
#[must_use]
pub fn repl_command_result_json(
    result: &ReplCommandResult,
    options: &ReplCommandJsonOptions,
) -> Value {
    options.command(
        result.command_id,
        result.status,
        evidence_json(&result.evidence, options),
        &result.diagnostics,
    )
}

/// Preserve the transaction boundary and the typed cause on every rejection.
/// Compiler spans move together. A diagnostic that touches generated code
/// keeps the entire project report in the synthetic document.
#[must_use]
pub fn repl_transaction_error_json(error: &ReplTransactionError) -> Value {
    use crate::error::{ReplParseCoordinateSpace, ReplTransactionError as Failure};
    use arcweft_compiler::project::ProjectCompileFailureReport;

    let phase = error.phase().as_str();
    let kind = match error {
        Failure::CommandInputDelegated { command } => {
            return json!({
                "phase": phase, "kind": "command_input", "command": command,
            });
        }
        Failure::Incomplete {
            expected,
            diagnostics,
        } => {
            let diagnostics = crate::AgentSyntaxDiagnosticProjection::attached(
                diagnostics,
                ReplParseCoordinateSpace::SourceUtf8Bytes,
            );
            return json!({
                "phase": phase,
                "kind": "incomplete",
                "expected": expected.iter().map(arcweft_lang_syntax::parser::ExpectedToken::text).collect::<Vec<_>>(),
                "diagnostics": diagnostics.map(|projection| projection.json()).collect::<Vec<_>>(),
            });
        }
        Failure::InvalidInput => "invalid_input",
        Failure::AttachedParse {
            diagnostics,
            coordinate_space,
        } => {
            let diagnostics =
                crate::AgentSyntaxDiagnosticProjection::attached(diagnostics, *coordinate_space);
            return json!({
                "phase": phase,
                "kind": "parse",
                "diagnostics": diagnostics.map(|projection| projection.json()).collect::<Vec<_>>(),
            });
        }
        Failure::Project { error, mapping } => {
            let report = || ProjectCompileFailureReport::from(error.as_ref());
            let (space, failure) = match report().try_map_spans(|span| mapping.input_span(span)) {
                Ok(local) => (ReplParseCoordinateSpace::SourceUtf8Bytes, local),
                Err(_) => (ReplParseCoordinateSpace::SyntheticSourceUtf8Bytes, report()),
            };
            return json!({
                "phase": phase, "kind": "project", "coordinate_space": space.as_str(), "failure": failure,
            });
        }
        Failure::Compile { .. } => "compile",
        Failure::EffectPolicy { .. } => "effect_policy",
        Failure::Verifier { .. } => "verifier",
        Failure::ProjectBinding { .. } => "project_binding",
        Failure::SourceProjection(_) => "source_projection",
        Failure::Commit { .. } => "commit",
    };
    json!({"phase": phase, "kind": kind, "message": error.to_string()})
}

fn evidence_json(evidence: &ReplCommandEvidence, options: &ReplCommandJsonOptions) -> Value {
    match evidence {
        ReplCommandEvidence::Empty => json!({ "kind": "empty" }),
        ReplCommandEvidence::Observation(value) => observation_json(value),
        ReplCommandEvidence::Step(value) => step_json(value),
        ReplCommandEvidence::Tasks(value) => tasks_json(value, options),
        ReplCommandEvidence::Cancel(value) => cancel_json(value),
        ReplCommandEvidence::Load(value) => load_json(value),
        ReplCommandEvidence::Reload(value) => reload_json(value),
        ReplCommandEvidence::Cells(value) => cells_json(value, options),
        ReplCommandEvidence::Undo(value) => undo_json(value, options),
        ReplCommandEvidence::Reset(value) => reset_json(value, options),
        ReplCommandEvidence::Capabilities(value) => capabilities_json(value),
        ReplCommandEvidence::Generations(value) => generations_json(value, options),
        ReplCommandEvidence::Warm(value) => warm_json(value, options),
        ReplCommandEvidence::Codegen(value) => codegen_json(value, options),
        ReplCommandEvidence::BackgroundQueued(value) => background_queued_json(value),
        ReplCommandEvidence::Help(value) => help_json(value),
        ReplCommandEvidence::Quit => json!({ "kind": "quit" }),
        ReplCommandEvidence::CellSubmissionRejected(value) => cell_submission_rejected_json(value),
    }
}

fn observation_json(value: &ReplObservationEvidence) -> Value {
    json!({
        "kind": "observation",
        "request": {
            "include_images": value.request.include_images,
            "include_objects": value.request.include_objects,
            "include_logs": value.request.include_logs,
        },
        "tick": value.tick,
        "frame_id": &value.frame_id,
        "state_hash": &value.state_hash,
        "render_hash": &value.render_hash,
        "action_count": value.action_count,
        "signal_count": value.signal_count,
    })
}

fn step_json(value: &ReplStepEvidence) -> Value {
    json!({
        "kind": "step",
        "frames": value.frames,
        "observation": observation_json(&value.observation),
    })
}

fn tasks_json(value: &ReplTasksEvidence, options: &ReplCommandJsonOptions) -> Value {
    json!({
        "kind": "tasks",
        "include_completed": value.include_completed,
        "tasks": value.tasks.tasks.iter().take(options.max_items.get()).map(task_json).collect::<Vec<_>>(),
        "truncated": value.tasks.tasks.len() > options.max_items.get(),
        "total_tasks": value.tasks.tasks.len(),
    })
}

fn task_json(value: &ReplTaskRecord) -> Value {
    json!({
        "correlation": &value.dispatch.correlation,
        "status": value.status.as_str(),
        "dispatch_epoch": value.dispatch.logical_epoch,
        "dispatch_sequence": value.dispatch.sequence,
        "cursor": value.cursor,
        "cancel_scope": &value.cancel_scope,
    })
}

fn cancel_json(value: &ReplCancelEvidence) -> Value {
    json!({
        "kind": "cancel",
        "outcome": cancel_outcome_json(&value.outcome),
    })
}

fn cancel_outcome_json(value: &ReplCancelOutcome) -> Value {
    json!({
        "target": cancel_target_json(&value.target),
        "cancelled": value.cancelled,
        "pending_after": value.pending_after,
    })
}

fn load_json(value: &ReplLoadEvidence) -> Value {
    json!({
        "kind": "load",
        "path": &value.path,
        "base_label": &value.base_label,
        "outcome": base_change_outcome_json(&value.outcome),
    })
}

fn reload_json(value: &ReplReloadEvidence) -> Value {
    json!({
        "kind": "reload",
        "path": &value.path,
        "base_label": &value.base_label,
        "outcome": base_change_outcome_json(&value.outcome),
    })
}

fn cells_json(value: &ReplCellList, options: &ReplCommandJsonOptions) -> Value {
    json!({
        "kind": "cells",
        "cells": value.cells.iter().take(options.max_items.get()).map(|cell| cell_json(cell, options)).collect::<Vec<_>>(),
        "truncated": value.cells.len() > options.max_items.get(),
        "total_cells": value.cells.len(),
    })
}

fn cell_json(value: &ReplCellRecord, options: &ReplCommandJsonOptions) -> Value {
    json!({
        "id": value.id.label(),
        "ordinal": value.ordinal,
        "kind": value.kind.as_str(),
        "source": summarized_string(&value.source, options.max_string_bytes.get()),
        "source_hash": &value.source_hash,
        "synthetic_source_hash": &value.synthetic_source_hash,
        "synthetic_controller_name": &value.synthetic_controller_name,
        "base_program_hash": &value.base_program_hash,
        "generation": value.generation.as_u64(),
        "commit_hash": &value.commit_hash,
        "overlay_hash": &value.overlay_hash,
        "entry": &value.entry,
        "program_stats": program_stats_json(&value.program_stats),
        "verified_effects": &value.verified_effects,
        "bindings": value.bindings.iter().take(options.max_items.get()).map(binding_record_json).collect::<Vec<_>>(),
        "bindings_truncated": value.bindings.len() > options.max_items.get(),
        "execution": repl_execution_json(&value.execution, options),
    })
}

fn undo_json(value: &ReplUndoEvidence, options: &ReplCommandJsonOptions) -> Value {
    json!({
        "kind": "undo",
        "summary": {
            "removed_cell_id": value.summary.removed_cell_id.label(),
            "removed_cell_kind": value.summary.removed_cell_kind.as_str(),
            "removed_source_hash": &value.summary.removed_source_hash,
            "removed_binding_count": value.summary.removed_binding_count,
            "remaining_cells": value.summary.remaining_cells,
            "overlay_hash": &value.summary.overlay_hash,
        },
        "binding_evidence_after": binding_evidence_json(&value.binding_evidence_after, options),
        "generation_evidence_after": generation_evidence_json(&value.generation_evidence_after),
        "tier_invalidations": tier_invalidations_json(&value.tier_invalidations, options),
    })
}

fn reset_json(value: &ReplResetEvidence, options: &ReplCommandJsonOptions) -> Value {
    json!({
        "kind": "reset",
        "summary": {
            "removed_cells": value.summary.removed_cells,
            "retained_generation": value.summary.retained_generation.as_u64(),
            "overlay_hash": &value.summary.overlay_hash,
        },
        "binding_evidence_after": binding_evidence_json(&value.binding_evidence_after, options),
        "generation_evidence_after": generation_evidence_json(&value.generation_evidence_after),
        "tier_invalidations": tier_invalidations_json(&value.tier_invalidations, options),
    })
}

fn capabilities_json(value: &ReplCapabilityReport) -> Value {
    json!({
        "kind": "capabilities",
        "allowed": value.allowed.iter().map(|capability| format!("{capability:?}")).collect::<Vec<_>>(),
    })
}

fn generations_json(
    value: &ReplGenerationCommandEvidence,
    options: &ReplCommandJsonOptions,
) -> Value {
    json!({
        "kind": "generations",
        "generation": generation_evidence_json(&value.generation),
        "bindings": binding_evidence_json(&value.bindings, options),
        "tiers": value.tiers.as_ref().map(|tiers| tier_status_json(tiers, options)),
    })
}

fn warm_json(value: &ReplWarmOutcome, options: &ReplCommandJsonOptions) -> Value {
    json!({
        "kind": "warm",
        "request_id": value.request_id,
        "requested": value.requested,
        "started_background_job": value.started_background_job,
        "target": command_target_json(&value.target),
        "backend_status": value.backend_status.as_str(),
        "fallback": value.fallback.as_str(),
        "reason": value.reason.map(ReplWarmUnsupportedReason::as_str),
        "generation": value.generation.as_u64(),
        "overlay_hash": &value.overlay_hash,
        "warmed_cells": cell_labels(&value.warmed_cells),
        "warmed_regions": bounded_strings(&value.warmed_regions, options),
        "invalidated_artifacts": bounded_strings(&value.invalidated_artifacts, options),
        "diagnostics": value.diagnostics.iter().take(options.max_items.get()).map(tier_diagnostic_json).collect::<Vec<_>>(),
        "diagnostics_truncated": value.diagnostics.len() > options.max_items.get(),
    })
}

fn codegen_json(value: &ReplCodegenStatus, options: &ReplCommandJsonOptions) -> Value {
    json!({
        "kind": "codegen",
        "requested": value.requested,
        "backend_status": value.backend_status.as_str(),
        "fallback": value.fallback.as_str(),
        "enabled_backends": value.enabled_backends.iter().map(|backend| format!("{backend:?}")).collect::<Vec<_>>(),
        "warmed_generations": generation_labels(&value.warmed_generations),
        "warmed_cells": cell_labels(&value.warmed_cells),
        "warmed_regions": bounded_strings(&value.warmed_regions, options),
        "pending_jobs": value.pending_jobs.iter().take(options.max_items.get()).map(|job| json!({
            "request_id": job.request_id,
            "generation": job.generation.as_u64(),
            "overlay_hash": &job.overlay_hash,
            "cells": cell_labels(&job.cells),
            "status": job.status.as_str(),
        })).collect::<Vec<_>>(),
        "pending_jobs_truncated": value.pending_jobs.len() > options.max_items.get(),
        "failures": value.failures.iter().take(options.max_items.get()).map(tier_diagnostic_json).collect::<Vec<_>>(),
        "failures_truncated": value.failures.len() > options.max_items.get(),
        "invalidated_artifacts": bounded_strings(&value.invalidated_artifacts, options),
        "diagnostics": value.diagnostics.iter().take(options.max_items.get()).map(tier_diagnostic_json).collect::<Vec<_>>(),
        "diagnostics_truncated": value.diagnostics.len() > options.max_items.get(),
    })
}

fn background_queued_json(value: &ReplBackgroundQueuedEvidence) -> Value {
    json!({
        "kind": "background_queued",
        "request_id": value.request_id.as_u64(),
        "request": background_request_json(&value.request),
    })
}

fn help_json(value: &ReplHelpEvidence) -> Value {
    json!({
        "kind": "help",
        "topic": &value.topic,
        "commands": &value.commands,
    })
}

fn cell_submission_rejected_json(value: &ReplCellSubmissionEvidence) -> Value {
    json!({
        "kind": "cell_submission_rejected",
        "source_len": value.source_len,
        "policy": value.policy.as_str(),
    })
}

fn tier_diagnostic_json(value: &ReplTierDiagnostic) -> Value {
    json!({
        "severity": tier_diagnostic_severity_label(value.severity),
        "code": value.code.as_str(),
        "message": &value.message,
        "cell_id": value.cell_id.map(ReplCellId::label),
    })
}

fn generation_evidence_json(value: &ReplGenerationEvidence) -> Value {
    json!({
        "active_generation": value.active_generation.as_u64(),
        "base_program_hash": &value.base_program_hash,
        "overlay_hash": &value.overlay_hash,
        "committed_cells": value.committed_cells,
        "invalidation_events": value.invalidation_events,
    })
}

fn binding_evidence_json(value: &ReplBindingEvidence, options: &ReplCommandJsonOptions) -> Value {
    json!({
        "base_program_hash": &value.base_program_hash,
        "generation": value.generation.as_u64(),
        "bindings": value.bindings.iter().take(options.max_items.get()).map(binding_record_json).collect::<Vec<_>>(),
        "truncated": value.bindings.len() > options.max_items.get(),
        "total_bindings": value.bindings.len(),
    })
}

fn binding_record_json(value: &ReplBindingRecord) -> Value {
    json!({
        "name": &value.name,
        "cell_id": value.cell_id.label(),
        "source": &value.source,
        "snapshot_kind": value.snapshot_kind.as_str(),
        "project_bound": value.project_bound,
        "status": binding_status_label(value.status),
        "invalidation": value.invalidated.as_ref().map(|invalidation| json!({
            "reason": &invalidation.reason,
            "old_program_hash": &invalidation.old_program_hash,
            "new_program_hash": &invalidation.new_program_hash,
            "old_generation": invalidation.old_generation.as_u64(),
            "new_generation": invalidation.new_generation.as_u64(),
        })),
    })
}

fn tier_invalidations_json(
    values: &[ReplTierInvalidationToken],
    options: &ReplCommandJsonOptions,
) -> Value {
    json!({
        "items": values.iter().take(options.max_items.get()).map(tier_invalidation_json).collect::<Vec<_>>(),
        "truncated": values.len() > options.max_items.get(),
        "total": values.len(),
    })
}

fn tier_invalidation_json(value: &ReplTierInvalidationToken) -> Value {
    json!({
        "cursor": value.cursor.as_u64(),
        "reason": tier_invalidation_reason_label(value.reason),
        "generation": value.generation.as_u64(),
        "overlay_hash": &value.overlay_hash,
        "cell_id": value.cell_id.map(ReplCellId::label),
        "detail": &value.detail,
    })
}

fn tier_status_json(value: &ReplTierStatusProjection, options: &ReplCommandJsonOptions) -> Value {
    json!({
        "records": value.records.iter().take(options.max_items.get()).map(tier_status_record_json).collect::<Vec<_>>(),
        "truncated": value.records.len() > options.max_items.get(),
        "total_records": value.records.len(),
    })
}

fn tier_status_record_json(value: &ReplTierStatusRecord) -> Value {
    json!({
        "generation": value.generation.as_u64(),
        "overlay_hash": &value.overlay_hash,
        "cell_id": value.cell_id.map(ReplCellId::label),
        "tier": &value.tier,
        "status": &value.status,
        "detail": &value.detail,
    })
}

fn program_stats_json(value: &ReplProgramStats) -> Value {
    json!({
        "flows": value.flows,
        "instructions": value.instructions,
        "line_task_groups": value.line_task_groups,
        "stream_plans": value.stream_plans,
    })
}

/// Execution evidence shared between immediate submissions and cell history.
/// Host responses are supplied only on the live submission path.
#[must_use]
pub fn repl_execution_json(value: &ReplExecutionRecord, options: &ReplCommandJsonOptions) -> Value {
    let diagnostics: Vec<_> = value
        .assertion_diagnostics
        .iter()
        .take(if options.include_diagnostics {
            options.max_items.get()
        } else {
            0
        })
        .map(|observed| {
            let diagnostic = observed.diagnostic();
            let mut json = json!(diagnostic);
            let message = diagnostic.message();
            if message.len() > options.max_string_bytes.get() {
                json["message"] =
                    json!(&message[..message.floor_char_boundary(options.max_string_bytes.get())]);
                json["message_truncated"] = json!(true);
            }
            json
        })
        .collect();
    let exit = value.exit.as_ref();
    json!({
        "status": value.status.as_str(),
        "steps": value.steps,
        "host_calls": value.host_calls,
        "response_count": value.responses.len(),
        "events_emitted": value.events_emitted,
        "final_status": exit.map(arcweft_core::engine::FlowExit::status_label),
        "return_value": exit.and_then(arcweft_core::engine::FlowExit::returned),
        "assertion_failure_count": value.assertion_diagnostics.len(),
        "assertion_diagnostics_truncated": diagnostics.len() < value.assertion_diagnostics.len(),
        "assertion_diagnostics": diagnostics,
        "error": value.error.as_ref().map(ToString::to_string),
        "failure": value.error.as_ref().map(execution_failure_json),
        "host_effects": host_effects_json(&value.host_effects),
        "partially_effectful": value.host_effects.partially_effectful,
    })
}

fn execution_failure_json(error: &crate::ReplExecutionError) -> Value {
    use crate::ReplExecutionError as Error;
    match error {
        Error::Controller(diagnostic) => json!({"kind": "controller", "diagnostic": diagnostic}),
        Error::StepBudget { max_steps } => json!({"kind":"step_budget","max_steps":max_steps}),
        Error::AgentAssertion { kind, .. } => json!({"kind":"agent_assertion","assertion":kind}),
        Error::UnsupportedBindings(bindings) => {
            json!({"kind":"unsupported_bindings","bindings":bindings})
        }
        Error::Assertion(_) => json!({"kind":"assertion_projection"}),
        Error::Source(_) => json!({"kind":"source_projection"}),
        Error::Runner(_) => json!({"kind":"runner"}),
    }
}

fn host_effects_json(value: &ReplHostEffectEvidence) -> Value {
    json!({
        "host_calls": value.host_calls,
        "events_emitted": value.events_emitted,
        "partially_effectful": value.partially_effectful,
        "event_kinds": value.event_kinds.iter().map(debug_event_count_json).collect::<Vec<_>>(),
    })
}

fn debug_event_count_json(value: &ReplDebugEventCount) -> Value {
    json!({
        "kind": format!("{:?}", value.kind),
        "count": value.count,
    })
}

fn command_target_json(value: &ReplCommandTarget) -> Value {
    match value {
        ReplCommandTarget::All => json!({ "kind": "all" }),
        ReplCommandTarget::Latest => json!({ "kind": "latest" }),
        ReplCommandTarget::Cell(cell_id) => json!({ "kind": "cell", "id": cell_id.label() }),
        ReplCommandTarget::Selector(selector) => {
            json!({ "kind": "selector", "selector": selector })
        }
    }
}

fn cancel_target_json(value: &ReplCancelTarget) -> Value {
    match value {
        ReplCancelTarget::All => json!({ "kind": "all" }),
        ReplCancelTarget::Task(id) => json!({ "kind": "task", "id": id }),
        ReplCancelTarget::Scope(id) => json!({ "kind": "scope", "id": id }),
    }
}

fn background_request_json(value: &ReplBackgroundRequest) -> Value {
    match value {
        ReplBackgroundRequest::Warm {
            command,
            generation,
        } => json!({
            "kind": "warm",
            "target": command_target_json(&command.target),
            "generation": generation_evidence_json(generation),
        }),
        ReplBackgroundRequest::Codegen {
            command,
            generation,
        } => json!({
            "kind": "codegen",
            "target": command_target_json(&command.target),
            "generation": generation_evidence_json(generation),
        }),
    }
}

fn base_change_outcome_json(value: &ReplBaseChangeOutcome) -> Value {
    json!({
        "dropped_cells": value.dropped_cells,
        "invalidated_bindings": value.invalidated_bindings,
        "evidence": generation_evidence_json(&value.evidence),
    })
}

fn bounded_strings(values: &[String], options: &ReplCommandJsonOptions) -> Value {
    json!({
        "items": values.iter().take(options.max_items.get()).map(|value| summarized_string(value, options.max_string_bytes.get())).collect::<Vec<_>>(),
        "truncated": values.len() > options.max_items.get(),
        "total": values.len(),
    })
}

fn summarized_string(value: &str, max_bytes: usize) -> Value {
    if value.len() <= max_bytes {
        return json!({ "text": value, "truncated": false, "bytes": value.len() });
    }
    let end = value.floor_char_boundary(max_bytes);
    json!({
        "text": &value[..end],
        "truncated": true,
        "bytes": value.len(),
    })
}

fn cell_labels(values: &[ReplCellId]) -> Vec<String> {
    values.iter().map(|value| value.label()).collect()
}

fn generation_labels(values: &[ReplGenerationId]) -> Vec<u64> {
    values.iter().map(|value| value.as_u64()).collect()
}

fn tier_diagnostic_severity_label(value: ReplTierDiagnosticSeverity) -> &'static str {
    match value {
        ReplTierDiagnosticSeverity::Info => "info",
        ReplTierDiagnosticSeverity::Warning => "warning",
        ReplTierDiagnosticSeverity::Error => "error",
    }
}

fn binding_status_label(value: ReplBindingStatus) -> &'static str {
    match value {
        ReplBindingStatus::Active => "active",
        ReplBindingStatus::Invalidated => "invalidated",
    }
}

fn tier_invalidation_reason_label(value: ReplTierInvalidationReason) -> &'static str {
    match value {
        ReplTierInvalidationReason::CellCommitted => "cell_committed",
        ReplTierInvalidationReason::CellExecutionFailed => "cell_execution_failed",
        ReplTierInvalidationReason::CellUndone => "cell_undone",
        ReplTierInvalidationReason::ResetToBase => "reset_to_base",
        ReplTierInvalidationReason::BaseProjectChanged => "base_project_changed",
        ReplTierInvalidationReason::GenerationChanged => "generation_changed",
        ReplTierInvalidationReason::TierStatusRecorded => "tier_status_recorded",
    }
}

#[cfg(test)]
mod tests {
    use crate::ReplParseCoordinateSpace;
    use arcweft_lang_syntax::{incremental::SyntaxDatabase, parser::ParseOptions};
    use arcweft_source::{
        SourceDocument, SourceDocumentId, SourceName, identity::SourceSnapshotId,
    };
    use std::sync::Arc;

    use super::{ReplTransactionError, repl_transaction_error_json};

    #[test]
    fn transaction_attached_parse_json_preserves_revision_bound_payload() {
        let source = "pub view Card() {\n    export part as card.heading\n    Panel()\n}\n";
        let document = Arc::new(
            SourceDocument::try_new(
                SourceDocumentId::try_new(
                    "arcweft-test://agent-repl/command-json/attached-diagnostic",
                )
                .expect("fixture document ID"),
                SourceName::path("attached-diagnostic.arcw"),
                source,
            )
            .expect("fixture source document"),
        );
        let mut syntax = SyntaxDatabase::try_new().expect("fixture syntax database");
        let parsed = syntax
            .parse_initial(
                SourceSnapshotId::initial(document.display_name().clone()),
                document,
                ParseOptions::default(),
            )
            .expect("attached fixture source");
        let diagnostic = parsed
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.code() == "syntax.view.export_missing_local")
            .expect("missing-local diagnostic")
            .clone();
        let expected_range = diagnostic.primary().range();
        let error = ReplTransactionError::AttachedParse {
            diagnostics: vec![diagnostic],
            coordinate_space: ReplParseCoordinateSpace::SyntheticSourceUtf8Bytes,
        };

        let json = repl_transaction_error_json(&error);
        let diagnostic = &json["diagnostics"][0];

        assert_eq!(json["kind"], "parse");
        assert_eq!(diagnostic["kind"], "attached_source");
        assert_eq!(diagnostic["code"], "syntax.view.export_missing_local");
        assert_eq!(diagnostic["range"]["coordinate_space"], "synthetic_source");
        assert_eq!(diagnostic["range"]["start"], expected_range.start());
        assert_eq!(diagnostic["range"]["end"], expected_range.end());
    }
}
