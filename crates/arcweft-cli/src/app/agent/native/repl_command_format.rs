use arcweft_agent_repl::command::{
    ReplBackgroundQueuedEvidence, ReplBackgroundRequest, ReplCancelOutcome, ReplCancelTarget,
    ReplCommandDiagnostic, ReplCommandEvidence, ReplCommandJsonOptions, ReplCommandResult,
    ReplCommandTarget, ReplGenerationCommandEvidence, ReplHelpEvidence, ReplResetEvidence,
    ReplTaskRecord, ReplTasksEvidence, ReplUndoEvidence,
};
use arcweft_agent_repl::{
    ReplBaseChangeOutcome, ReplCapabilityReport, ReplCellId, ReplCellList, ReplCellRecord,
    ReplCodegenStatus, ReplGenerationId, ReplWarmOutcome, ReplWarmUnsupportedReason,
};

pub(super) fn human_command(
    result: &ReplCommandResult,
    options: &ReplCommandJsonOptions,
) -> String {
    let mut lines = vec![human_evidence(
        result.status.as_str(),
        &result.evidence,
        options,
    )];
    if options.include_diagnostics {
        lines.extend(result.diagnostics.iter().map(human_diagnostic));
    }
    lines.join("\n")
}

fn human_evidence(
    status: &'static str,
    evidence: &ReplCommandEvidence,
    options: &ReplCommandJsonOptions,
) -> String {
    match evidence {
        ReplCommandEvidence::Empty => format!("{status}: no evidence"),
        ReplCommandEvidence::Observation(value) => format!(
            "{status}: observe tick={} frame={} state={} render={} actions={} signals={}",
            value.tick,
            value.frame_id,
            value.state_hash,
            value.render_hash,
            value.action_count,
            value.signal_count
        ),
        ReplCommandEvidence::Step(value) => format!(
            "{status}: step frames={} tick={} frame={} state={} render={}",
            value.frames,
            value.observation.tick,
            value.observation.frame_id,
            value.observation.state_hash,
            value.observation.render_hash
        ),
        ReplCommandEvidence::Tasks(value) => human_tasks(status, value, options),
        ReplCommandEvidence::Cancel(value) => human_cancel(status, &value.outcome),
        ReplCommandEvidence::Load(value) => format!(
            "{status}: load path={} base={} outcome={}",
            value.path,
            value.base_label,
            base_change_outcome_label(&value.outcome)
        ),
        ReplCommandEvidence::Reload(value) => format!(
            "{status}: reload path={} base={} outcome={}",
            value.path.as_deref().unwrap_or("<current>"),
            value.base_label,
            base_change_outcome_label(&value.outcome)
        ),
        ReplCommandEvidence::Cells(value) => human_cells(status, value, options),
        ReplCommandEvidence::Undo(value) => human_undo(status, value),
        ReplCommandEvidence::Reset(value) => human_reset(status, value),
        ReplCommandEvidence::Capabilities(value) => human_capabilities(status, value),
        ReplCommandEvidence::Generations(value) => human_generations(status, value),
        ReplCommandEvidence::Warm(value) => human_warm(status, value),
        ReplCommandEvidence::Codegen(value) => human_codegen(status, value),
        ReplCommandEvidence::BackgroundQueued(value) => human_background_queued(status, value),
        ReplCommandEvidence::Help(value) => human_help(status, value),
        ReplCommandEvidence::Quit => format!("{status}: quit requested"),
        ReplCommandEvidence::CellSubmissionRejected(value) => format!(
            "{status}: cell submission rejected source_len={} policy={}",
            value.source_len,
            value.policy.as_str()
        ),
    }
}

fn human_undo(status: &'static str, value: &ReplUndoEvidence) -> String {
    format!(
        "{status}: undo removed={} kind={} bindings_removed={} remaining_cells={} overlay={} bindings_after={} active_generation={} tier_invalidations={}",
        value.summary.removed_cell_id.label(),
        value.summary.removed_cell_kind.as_str(),
        value.summary.removed_binding_count,
        value.summary.remaining_cells,
        value.summary.overlay_hash,
        value.binding_evidence_after.bindings.len(),
        value.generation_evidence_after.active_generation.as_u64(),
        value.tier_invalidations.len()
    )
}

fn human_reset(status: &'static str, value: &ReplResetEvidence) -> String {
    format!(
        "{status}: reset removed_cells={} retained_generation={} overlay={} bindings_after={} tier_invalidations={}",
        value.summary.removed_cells,
        value.summary.retained_generation.as_u64(),
        value.summary.overlay_hash,
        value.binding_evidence_after.bindings.len(),
        value.tier_invalidations.len()
    )
}

fn human_capabilities(status: &'static str, value: &ReplCapabilityReport) -> String {
    format!(
        "{status}: capabilities allowed={}",
        value
            .allowed
            .iter()
            .map(|capability| format!("{capability:?}"))
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn human_generations(status: &'static str, value: &ReplGenerationCommandEvidence) -> String {
    format!(
        "{status}: generations active={} base={} overlay={} cells={} invalidations={} bindings={} tiers={}",
        value.generation.active_generation.as_u64(),
        value.generation.base_program_hash,
        value.generation.overlay_hash,
        value.generation.committed_cells,
        value.generation.invalidation_events,
        value.bindings.bindings.len(),
        value.tiers.as_ref().map_or(0, |tiers| tiers.records.len())
    )
}

fn human_warm(status: &'static str, value: &ReplWarmOutcome) -> String {
    format!(
        "{status}: warm request={} target={} backend={} fallback={} requested={} background={} generation={} warmed_cells={} invalidated_artifacts={} reason={}",
        value.request_id,
        target_label(&value.target),
        value.backend_status.as_str(),
        value.fallback.as_str(),
        value.requested,
        value.started_background_job,
        value.generation.as_u64(),
        cell_labels(&value.warmed_cells).join(","),
        value.invalidated_artifacts.len(),
        value
            .reason
            .map_or("none", ReplWarmUnsupportedReason::as_str)
    )
}

fn human_codegen(status: &'static str, value: &ReplCodegenStatus) -> String {
    format!(
        "{status}: codegen requested={} backend={} fallback={} enabled_backends={} warmed_generations={} warmed_cells={} pending_jobs={} failures={} invalidated_artifacts={}",
        value.requested,
        value.backend_status.as_str(),
        value.fallback.as_str(),
        value.enabled_backends.len(),
        generation_label_text(&value.warmed_generations),
        cell_labels(&value.warmed_cells).join(","),
        value.pending_jobs.len(),
        value.failures.len(),
        value.invalidated_artifacts.len()
    )
}

fn human_background_queued(status: &'static str, value: &ReplBackgroundQueuedEvidence) -> String {
    format!(
        "{status}: background queued request_id={} kind={}",
        value.request_id.as_u64(),
        background_request_kind(&value.request)
    )
}

fn human_help(status: &'static str, value: &ReplHelpEvidence) -> String {
    format!(
        "{status}: help topic={} commands={}",
        value.topic.as_deref().unwrap_or("all"),
        value.commands.join(",")
    )
}

fn human_tasks(
    status: &'static str,
    value: &ReplTasksEvidence,
    options: &ReplCommandJsonOptions,
) -> String {
    if value.tasks.tasks.is_empty() {
        return format!(
            "{status}: tasks none include_completed={}",
            value.include_completed
        );
    }
    let task_lines = value
        .tasks
        .tasks
        .iter()
        .take(options.max_items.get())
        .map(human_task)
        .collect::<Vec<_>>()
        .join("; ");
    let suffix = if value.tasks.tasks.len() > options.max_items.get() {
        format!(
            "; ... {} more",
            value.tasks.tasks.len() - options.max_items.get()
        )
    } else {
        String::new()
    };
    format!(
        "{status}: tasks include_completed={} total={} {task_lines}{suffix}",
        value.include_completed,
        value.tasks.tasks.len()
    )
}

fn human_task(value: &ReplTaskRecord) -> String {
    format!(
        "{} status={} generation={} epoch={} dispatch={} publication={} scope={}",
        value.dispatch.correlation.task_id,
        value.status.as_str(),
        value.dispatch.correlation.generation.get(),
        value.dispatch.logical_epoch.0,
        value.dispatch.sequence.0,
        value
            .cursor
            .map_or_else(|| "-".to_owned(), |cursor| cursor.sequence.0.to_string()),
        value.cancel_scope.0
    )
}

fn human_cancel(status: &'static str, value: &ReplCancelOutcome) -> String {
    format!(
        "{status}: cancel target={} cancelled={} pending_after={}",
        cancel_target_label(&value.target),
        value.cancelled,
        value.pending_after
    )
}

fn human_cells(
    status: &'static str,
    value: &ReplCellList,
    options: &ReplCommandJsonOptions,
) -> String {
    if value.cells.is_empty() {
        return format!("{status}: cells none");
    }
    let cell_lines = value
        .cells
        .iter()
        .take(options.max_items.get())
        .map(human_cell)
        .collect::<Vec<_>>()
        .join("; ");
    let suffix = if value.cells.len() > options.max_items.get() {
        format!("; ... {} more", value.cells.len() - options.max_items.get())
    } else {
        String::new()
    };
    format!(
        "{status}: cells total={} {cell_lines}{suffix}",
        value.cells.len()
    )
}

fn human_cell(value: &ReplCellRecord) -> String {
    format!(
        "{} kind={} status={} gen={} source_hash={} bindings={} assertions_failed={}",
        value.id.label(),
        value.kind.as_str(),
        value.execution.status.as_str(),
        value.generation.as_u64(),
        value.source_hash,
        value.bindings.len(),
        value.execution.assertion_diagnostics.len()
    )
}

pub(super) fn human_diagnostic(value: &ReplCommandDiagnostic) -> String {
    let field = value
        .field
        .as_deref()
        .map_or(String::new(), |field| format!(" field={field}"));
    format!(
        "diagnostic[{}:{}]{}: {}",
        value.severity.as_str(),
        value.code.as_str(),
        field,
        value.message
    )
}

fn cell_labels(values: &[ReplCellId]) -> Vec<String> {
    values.iter().map(|value| value.label()).collect()
}

fn generation_label_text(values: &[ReplGenerationId]) -> String {
    values
        .iter()
        .map(|value| value.as_u64().to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn target_label(value: &ReplCommandTarget) -> String {
    match value {
        ReplCommandTarget::All => "all".to_owned(),
        ReplCommandTarget::Latest => "latest".to_owned(),
        ReplCommandTarget::Cell(cell_id) => cell_id.label(),
        ReplCommandTarget::Selector(selector) => format!("selector:{selector}"),
    }
}

fn cancel_target_label(value: &ReplCancelTarget) -> String {
    match value {
        ReplCancelTarget::All => "all".to_owned(),
        ReplCancelTarget::Task(id) => format!("task:{id}"),
        ReplCancelTarget::Scope(id) => format!("scope:{id}"),
    }
}

fn background_request_kind(value: &ReplBackgroundRequest) -> &'static str {
    match value {
        ReplBackgroundRequest::Warm { .. } => "warm",
        ReplBackgroundRequest::Codegen { .. } => "codegen",
    }
}

fn base_change_outcome_label(value: &ReplBaseChangeOutcome) -> String {
    format!("{value:?}")
}
