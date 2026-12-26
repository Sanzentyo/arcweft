use arcweft_agent_runner::effect_policy::AgentEffectRegistry;
use arcweft_agent_runner::session::{AgentSession, RagService};
use arcweft_debug_model::sink::DebugEventSink;
use arcweft_lang_sema::{
    env::TypeCheckEnv,
    project_index::{EntitySymbol, ProgramHash},
};
use std::sync::Arc;

use crate::binding::{
    ReplBindingInvalidation, ReplBindingRecord, ReplBindingSnapshotKind, ReplBindingStatus,
    live_binding_prelude,
};
use crate::cell::{
    CommittedReplCell, ReplCellExecutionStatus, ReplCellFilter, ReplCellId, ReplCellInput,
    ReplCellList, ReplCellRecord, ReplEvaluateOutcome, ReplProgramStats, ReplResetOptions,
    ReplResetOutcome, ReplUndoOptions, ReplUndoOutcome,
};
use crate::compile::{ReplCellInspection, compile_repl_cell};
use crate::error::ReplTransactionError;
use crate::evidence::{ReplBindingEvidence, ReplGenerationEvidence, ReplGenerationId};
use crate::hash::hash_parts;
use crate::runtime::{
    ReplCapabilityReport, ReplCapabilitySet, ReplEvaluationRuntime, execute_committed_cell,
};
use crate::source::ParsedReplCell;
use crate::source::classify_repl_cell;
use crate::tier::{
    ReplExecutableCell, ReplExecutableSnapshot, ReplTierCursor, ReplTierInvalidationReason,
    ReplTierInvalidationToken, ReplTierStatusProjection, ReplTierStatusRecord,
};

/// Base project snapshot compiled cells are checked against.
#[derive(Clone, Debug)]
pub struct ReplBaseSnapshot {
    label: String,
    typecheck_environment: Arc<TypeCheckEnv>,
    target_entities: Vec<EntitySymbol>,
    program_hash: String,
    generation: ReplGenerationId,
}

/// Session configuration for the transaction substrate.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReplSessionOptions {
    pub capabilities: ReplCapabilitySet,
}

/// Public outcome after replacing the base project or active generation.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplBaseChangeOutcome {
    pub dropped_cells: usize,
    pub invalidated_bindings: usize,
    pub evidence: ReplGenerationEvidence,
}

/// Transactional Agent REPL session state.
#[derive(Debug)]
pub struct ReplSession {
    base: ReplBaseSnapshot,
    options: ReplSessionOptions,
    cells: Vec<ReplCellRecord>,
    bindings: Vec<ReplBindingRecord>,
    next_ordinal: u64,
    overlay_hash: String,
    generation: ReplGenerationId,
    invalidations: Vec<ReplTierInvalidationToken>,
    tier_status: Vec<ReplTierStatusRecord>,
}

struct ValidatedReplCell {
    parsed: ParsedReplCell,
    compiled: ReplCellInspection,
    program_stats: ReplProgramStats,
    verified_effects: Vec<String>,
    commit_hash: String,
}

impl ReplBaseSnapshot {
    #[must_use]
    pub fn new(
        label: impl Into<String>,
        program_hash: &ProgramHash,
        typecheck_environment: Arc<TypeCheckEnv>,
        target_entities: impl IntoIterator<Item = EntitySymbol>,
    ) -> Self {
        Self {
            label: label.into(),
            typecheck_environment,
            target_entities: target_entities.into_iter().collect(),
            program_hash: program_hash.as_str().to_owned(),
            generation: ReplGenerationId::base(),
        }
    }

    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    #[must_use]
    /// Exact type-check environment accepted for synthetic REPL compilation.
    pub const fn typecheck_environment(&self) -> &Arc<TypeCheckEnv> {
        &self.typecheck_environment
    }

    /// Explicit non-callable target metadata overlaid after semantic publication.
    pub fn target_entities(&self) -> &[EntitySymbol] {
        &self.target_entities
    }

    #[must_use]
    pub fn program_hash(&self) -> &str {
        &self.program_hash
    }

    #[must_use]
    pub const fn generation(&self) -> ReplGenerationId {
        self.generation
    }
}

impl ReplSession {
    #[must_use]
    pub fn new(base: ReplBaseSnapshot, options: ReplSessionOptions) -> Self {
        let generation = base.generation();
        let overlay_hash = hash_parts(
            "repl.overlay.empty",
            [
                base.program_hash().to_owned(),
                generation.as_u64().to_string(),
            ],
        );
        Self {
            base,
            options,
            cells: Vec::new(),
            bindings: Vec::new(),
            next_ordinal: 0,
            overlay_hash,
            generation,
            invalidations: Vec::new(),
            tier_status: Vec::new(),
        }
    }

    /// Parse against current bindings without committing or executing.
    pub fn parse_cell(
        &self,
        input: &ReplCellInput,
    ) -> Result<ParsedReplCell, ReplTransactionError> {
        let prelude = live_binding_prelude(&self.bindings);
        classify_repl_cell(ReplCellId::new(self.next_ordinal), input, &prelude)
    }

    /// Use the same project and typed compilation path as evaluation. This
    /// performs neither the runtime preflight nor any host operations.
    pub fn inspect_cell(
        &self,
        input: &ReplCellInput,
    ) -> Result<ReplCellInspection, ReplTransactionError> {
        let parsed = self.parse_cell(input)?;
        compile_repl_cell(&parsed, &self.base)
    }

    /// Export active, successfully executed cells in submission order.
    /// The caller validates the complete controller before writing it.
    #[must_use]
    pub fn saved_source(&self) -> String {
        crate::source::saved_source(&self.cells)
    }

    pub fn evaluate_cell<S, D, R>(
        &mut self,
        input: &ReplCellInput,
        runtime: ReplEvaluationRuntime<'_, S, D, R>,
    ) -> Result<ReplEvaluateOutcome, ReplTransactionError>
    where
        S: AgentSession,
        D: DebugEventSink,
        R: RagService,
    {
        let mut validated = self.validate_cell(input, &mut *runtime.session)?;
        let cell_id = validated.parsed.id;
        let unsupported = std::mem::take(&mut validated.compiled.projection.unsupported);
        let committed_index = self.cells.len();
        let committed = self.commit_validated_cell(validated);
        let launch_policy = self.options.capabilities.runtime_policy();
        let mut execution = execute_committed_cell(&committed, runtime, launch_policy);
        if execution.status == ReplCellExecutionStatus::Executed && !unsupported.is_empty() {
            execution.status = ReplCellExecutionStatus::ExecutionFailed;
            execution.error = Some(crate::ReplExecutionError::UnsupportedBindings(unsupported));
        }
        let record = &mut self.cells[committed_index];
        if execution.status == ReplCellExecutionStatus::Executed {
            self.bindings.extend(record.bindings.iter().cloned());
            record.execution = execution;
        } else {
            record.bindings.clear();
            let error = execution.error.as_ref().map(ToString::to_string);
            record.execution = execution;
            self.push_invalidation(
                ReplTierInvalidationReason::CellExecutionFailed,
                Some(cell_id),
                error,
            );
        }
        self.overlay_hash = self.compute_overlay_hash();
        self.cells[committed_index]
            .overlay_hash
            .clone_from(&self.overlay_hash);
        Ok(ReplEvaluateOutcome {
            record: self.cells[committed_index].clone(),
            committed: true,
        })
    }

    fn validate_cell<S>(
        &self,
        input: &ReplCellInput,
        session: &mut S,
    ) -> Result<ValidatedReplCell, ReplTransactionError>
    where
        S: AgentSession,
    {
        let parsed = self.parse_cell(input)?;
        let compiled = compile_repl_cell(&parsed, &self.base)?;
        compiled
            .artifact
            .bundle
            .product_awbc()
            .verify_product_executable()
            .map_err(|error| ReplTransactionError::Verifier {
                message: error.to_string(),
            })?;
        let launch_policy = self.options.capabilities.runtime_policy();
        AgentEffectRegistry::canonical()
            .authorization_for_artifact(
                &compiled.artifact.manifest.verified_effects.inferred,
                &launch_policy,
            )
            .map_err(|error| ReplTransactionError::EffectPolicy {
                message: error.to_string(),
            })?;
        let session_info =
            session
                .info()
                .map_err(|error| ReplTransactionError::ProjectBinding {
                    message: error.to_string(),
                })?;
        if session_info.program_hash != self.base.program_hash {
            return Err(ReplTransactionError::ProjectBinding {
                message: format!(
                    "runtime program hash `{}` does not match REPL base `{}`",
                    session_info.program_hash, self.base.program_hash
                ),
            });
        }
        let runtime = compiled.artifact.bundle.runtime_summary();
        let stats = ReplProgramStats {
            flows: runtime.flows,
            instructions: runtime.bytecode_instructions,
            line_task_groups: runtime.line_task_groups,
            stream_plans: runtime.stream_plans,
        };
        let verified_effects = compiled
            .artifact
            .manifest
            .verified_effects
            .inferred
            .iter()
            .map(|effect| effect.as_str().to_owned())
            .collect::<Vec<_>>();
        let commit_hash = hash_parts(
            "repl.cell.commit",
            [
                parsed.source_hash.clone(),
                parsed.synthetic_source_hash.clone(),
                self.base.program_hash.clone(),
                self.generation.as_u64().to_string(),
                verified_effects.join(","),
            ],
        );
        Ok(ValidatedReplCell {
            parsed,
            compiled,
            program_stats: stats,
            verified_effects,
            commit_hash,
        })
    }

    fn commit_validated_cell(&mut self, validated: ValidatedReplCell) -> CommittedReplCell {
        let ValidatedReplCell {
            parsed,
            compiled,
            program_stats,
            verified_effects,
            commit_hash,
        } = validated;
        let id = parsed.id;
        let artifact = compiled.artifact;
        let entry = arcweft_core::plan::EntryRuntimeId::from_source_entity_body(
            artifact.manifest.entry_id.as_str(),
        )
        .expect("checked REPL bundles retain an exact canonical entry");
        self.cells.push(ReplCellRecord {
            id,
            ordinal: id.as_u64(),
            kind: parsed.kind,
            ends_in_return: parsed.ends_in_return,
            source: parsed.source,
            source_hash: parsed.source_hash,
            synthetic_source_hash: parsed.synthetic_source_hash,
            synthetic_controller_name: parsed.synthetic_controller_name,
            base_program_hash: self.base.program_hash.clone(),
            generation: self.generation,
            commit_hash,
            overlay_hash: String::new(),
            entry: Some(entry.public_label().into_string()),
            program_stats,
            verified_effects,
            bindings: compiled.projection.snapshots,
            execution: crate::ReplExecutionRecord::pending(),
        });
        self.next_ordinal = self.next_ordinal.saturating_add(1);
        self.overlay_hash = self.compute_overlay_hash();
        self.push_invalidation(
            ReplTierInvalidationReason::CellCommitted,
            Some(id),
            Some("pre-commit validation passed".to_owned()),
        );
        CommittedReplCell {
            bundle: artifact.bundle,
            diagnostics: artifact.execution_diagnostics,
            source: parsed.source_map,
        }
    }

    #[must_use]
    pub fn cells(&self, filter: ReplCellFilter) -> ReplCellList {
        let cells = self
            .cells
            .iter()
            .filter(|record| {
                filter.include_invalidated
                    || record.execution.status != ReplCellExecutionStatus::Invalidated
            })
            .cloned()
            .collect();
        ReplCellList { cells }
    }

    pub fn undo_latest_cell(
        &mut self,
        _options: ReplUndoOptions,
    ) -> Result<ReplUndoOutcome, ReplTransactionError> {
        let removed = self
            .cells
            .pop()
            .ok_or_else(|| ReplTransactionError::Commit {
                message: "no committed REPL cells to undo".to_owned(),
            })?;
        self.bindings
            .retain(|binding| binding.cell_id != removed.id);
        self.overlay_hash = self.compute_overlay_hash();
        self.push_invalidation(
            ReplTierInvalidationReason::CellUndone,
            Some(removed.id),
            Some("undo removes committed overlay cell; host effects are not reversed".to_owned()),
        );
        Ok(ReplUndoOutcome {
            removed,
            remaining_cells: self.cells.len(),
            overlay_hash: self.overlay_hash.clone(),
        })
    }

    pub fn reset_to_base(&mut self, options: ReplResetOptions) -> ReplResetOutcome {
        let removed_cells = self.cells.len();
        self.cells.clear();
        self.bindings.clear();
        self.next_ordinal = 0;
        if !options.preserve_generation {
            self.generation = self.base.generation();
        }
        self.overlay_hash = self.compute_overlay_hash();
        self.push_invalidation(
            ReplTierInvalidationReason::ResetToBase,
            None,
            Some("reset clears overlay state; host effects are not reversed".to_owned()),
        );
        ReplResetOutcome {
            removed_cells,
            retained_generation: self.generation,
            overlay_hash: self.overlay_hash.clone(),
        }
    }

    #[must_use]
    pub fn generation_evidence(&self) -> ReplGenerationEvidence {
        ReplGenerationEvidence {
            active_generation: self.generation,
            base_program_hash: self.base.program_hash.clone(),
            overlay_hash: self.overlay_hash.clone(),
            committed_cells: self.cells.len(),
            invalidation_events: self.invalidations.len(),
        }
    }

    #[must_use]
    pub fn binding_evidence(&self) -> ReplBindingEvidence {
        ReplBindingEvidence {
            base_program_hash: self.base.program_hash.clone(),
            generation: self.generation,
            bindings: self.bindings.clone(),
        }
    }

    /// Removes one name from the active overlay without changing past effects.
    pub fn drop_local_binding(&mut self, name: &str) -> bool {
        let previous_len = self.bindings.len();
        self.bindings.retain(|binding| binding.name != name);
        if previous_len == self.bindings.len() {
            return false;
        }
        self.overlay_hash = self.compute_overlay_hash();
        true
    }

    #[must_use]
    pub fn capabilities(&self) -> ReplCapabilityReport {
        self.options.capabilities.report()
    }

    pub fn replace_base_snapshot(&mut self, base: ReplBaseSnapshot) -> ReplBaseChangeOutcome {
        let old_program_hash = self.base.program_hash.clone();
        let old_generation = self.generation;
        self.base = base;
        self.generation = self.generation.next();
        let new_program_hash = self.base.program_hash.clone();
        let invalidated_bindings = self.invalidate_project_bound_bindings(
            "base project snapshot changed",
            &old_program_hash,
            old_generation,
            &new_program_hash,
            self.generation,
        );
        let dropped_cells = self.invalidate_cells();
        self.overlay_hash = self.compute_overlay_hash();
        self.push_invalidation(
            ReplTierInvalidationReason::BaseProjectChanged,
            None,
            Some("project-bound REPL evidence invalidated by base snapshot change".to_owned()),
        );
        ReplBaseChangeOutcome {
            dropped_cells,
            invalidated_bindings,
            evidence: self.generation_evidence(),
        }
    }

    pub fn set_active_generation(&mut self, generation: ReplGenerationId) -> ReplBaseChangeOutcome {
        let old_generation = self.generation;
        self.generation = generation;
        let program_hash = self.base.program_hash.clone();
        let invalidated_bindings = self.invalidate_project_bound_bindings(
            "active generation changed",
            &program_hash,
            old_generation,
            &program_hash,
            generation,
        );
        let dropped_cells = self.invalidate_cells();
        self.overlay_hash = self.compute_overlay_hash();
        self.push_invalidation(
            ReplTierInvalidationReason::GenerationChanged,
            None,
            Some("generation-aware REPL evidence invalidated".to_owned()),
        );
        ReplBaseChangeOutcome {
            dropped_cells,
            invalidated_bindings,
            evidence: self.generation_evidence(),
        }
    }

    #[must_use]
    pub fn executable_snapshot(&self) -> ReplExecutableSnapshot {
        let cells = self
            .cells
            .iter()
            .filter(|cell| cell.execution.status == ReplCellExecutionStatus::Executed)
            .map(|cell| ReplExecutableCell {
                cell_id: cell.id,
                ordinal: cell.ordinal,
                commit_hash: cell.commit_hash.clone(),
                source_hash: cell.source_hash.clone(),
                synthetic_controller_name: cell.synthetic_controller_name.clone(),
                entry: cell.entry.clone(),
            })
            .collect();
        ReplExecutableSnapshot {
            base_program_hash: self.base.program_hash.clone(),
            generation: self.generation,
            overlay_hash: self.overlay_hash.clone(),
            cells,
        }
    }

    #[must_use]
    pub fn tier_invalidation_tokens_since(
        &self,
        cursor: ReplTierCursor,
    ) -> Vec<ReplTierInvalidationToken> {
        self.invalidations
            .iter()
            .filter(|token| token.cursor > cursor)
            .cloned()
            .collect()
    }

    pub fn record_tier_status(&mut self, status: ReplTierStatusRecord) {
        self.tier_status.push(status);
        self.push_invalidation(
            ReplTierInvalidationReason::TierStatusRecorded,
            None,
            Some("tier status projection updated".to_owned()),
        );
    }

    #[must_use]
    pub fn tier_status(&self) -> ReplTierStatusProjection {
        ReplTierStatusProjection {
            records: self.tier_status.clone(),
        }
    }

    fn compute_overlay_hash(&self) -> String {
        hash_parts(
            "repl.overlay",
            std::iter::once(self.base.program_hash.clone())
                .chain(std::iter::once(self.generation.as_u64().to_string()))
                .chain(self.cells.iter().map(|cell| cell.commit_hash.clone()))
                .chain(self.bindings.iter().map(|binding| {
                    format!(
                        "{}:{}:{}",
                        binding.name,
                        binding.snapshot_kind.as_str(),
                        binding.status_label()
                    )
                })),
        )
    }

    fn push_invalidation(
        &mut self,
        reason: ReplTierInvalidationReason,
        cell_id: Option<ReplCellId>,
        detail: Option<String>,
    ) {
        let cursor = self
            .invalidations
            .last()
            .map_or(ReplTierCursor::new(1), |token| token.cursor.next());
        self.invalidations.push(ReplTierInvalidationToken {
            cursor,
            reason,
            generation: self.generation,
            overlay_hash: self.overlay_hash.clone(),
            cell_id,
            detail,
        });
    }

    fn invalidate_cells(&mut self) -> usize {
        self.cells
            .iter_mut()
            .filter(|cell| cell.execution.status != ReplCellExecutionStatus::Invalidated)
            .map(|cell| {
                cell.mark_invalidated();
                1_usize
            })
            .sum()
    }

    fn invalidate_project_bound_bindings(
        &mut self,
        reason: &str,
        old_program_hash: &str,
        old_generation: ReplGenerationId,
        new_program_hash: &str,
        new_generation: ReplGenerationId,
    ) -> usize {
        self.bindings
            .iter_mut()
            .filter(|binding| {
                binding.status == ReplBindingStatus::Active
                    && (binding.project_bound
                        || binding.snapshot_kind != ReplBindingSnapshotKind::Literal)
            })
            .map(|binding| {
                binding.invalidate(ReplBindingInvalidation {
                    reason: reason.to_owned(),
                    old_program_hash: old_program_hash.to_owned(),
                    new_program_hash: new_program_hash.to_owned(),
                    old_generation,
                    new_generation,
                });
                1_usize
            })
            .sum()
    }
}

impl ReplBindingRecord {
    fn status_label(&self) -> &'static str {
        match self.status {
            ReplBindingStatus::Active => "active",
            ReplBindingStatus::Invalidated => "invalidated",
        }
    }
}
