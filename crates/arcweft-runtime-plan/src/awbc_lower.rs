//! `RuntimePlan` -> canonical AWBC lowering.
//!
//! This module is intentionally compiler-side. It depends on `arcweft-core`'s
//! AWBC schema/codec/verifier contract, but `arcweft-core` does not depend on
//! this crate. Product players consume the emitted `AwbcProgram`; they do not
//! need HIR, sema, syntax, compiler, or this lowerer.

mod audio;
mod expr;
#[cfg(test)]
mod field_tests;
mod flow;
mod frame;
mod inventory;
mod line;
mod pattern;
#[cfg(test)]
mod tests;
mod trait_method;

pub(crate) use audio::AwbcAudioLowerer;
pub use expr::AwbcExprLowerer;
pub use flow::AwbcFlowLowerer;
pub use frame::{FrameBuilder, FrameSlotKey};
pub use inventory::{AwbcInventory, AwbcLowerDiagnostic, AwbcLowerStats};
pub use line::AwbcLineLowerer;
pub(crate) use trait_method::AwbcTraitMethodLowerer;

use arcweft_core::awbc::schema::{AwbcProgram, AwbcSourceMapEntry};
use arcweft_core::awbc::verify::{AwbcVerifyBudget, AwbcVerifyContext, AwbcVerifyError};
use arcweft_core::plan::{EntryRuntimeId, RuntimeDialogueContentApplicationKey, RuntimePlan};
use arcweft_text_model::{DialogueContentCatalog, DialogueContentFragmentTemplate};
use thiserror::Error;

/// Compiler-side context for one `RuntimePlan` to AWBC lowering operation.
#[derive(Clone, Copy, Debug)]
pub struct AwbcLowerer<'a> {
    plan: &'a RuntimePlan,
    dialogue_content: &'a DialogueContentCatalog,
    source_label: &'a str,
    entry: Option<&'a EntryRuntimeId>,
    options: AwbcLowerOptions,
}

/// Stable options that affect lowering shape, never runtime semantics.
#[allow(
    clippy::struct_excessive_bools,
    reason = "Lowering feature switches are independent emission flags, not state variants."
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AwbcLowerOptions {
    pub original_source_limits: arcweft_core::plan::RuntimeTaskSourceArtifactLimits,
    pub verify: bool,
    pub include_structured_debug_names: bool,
    pub emit_display_map: bool,
    pub emit_source_map: bool,
}

impl Default for AwbcLowerOptions {
    fn default() -> Self {
        Self {
            original_source_limits: arcweft_core::plan::RuntimeTaskSourceArtifactLimits::default(),
            verify: true,
            include_structured_debug_names: true,
            emit_display_map: true,
            emit_source_map: true,
        }
    }
}

/// Lowering output plus deterministic inventory/debug evidence.
#[derive(Clone, Debug)]
pub struct AwbcLowerReport {
    pub program: AwbcProgram,
    pub stats: AwbcLowerStats,
    pub diagnostics: Vec<AwbcLowerDiagnostic>,
}

/// Top-level failure. Diagnostics remain structured and reusable by CLI/LSP.
#[derive(Clone, Debug, Error)]
pub enum AwbcLowerError {
    #[error(transparent)]
    OriginalSource(arcweft_core::plan::RuntimeTaskSourceArtifactError),
    #[error("Product AWBC lowering reported structured diagnostics: {0:?}")]
    Lowering(Vec<AwbcLowerDiagnostic>),
    #[error(transparent)]
    Verify(AwbcVerifyError),
}

impl<'a> AwbcLowerer<'a> {
    /// Creates a lowerer with the stable default emission options.
    pub fn new(
        plan: &'a RuntimePlan,
        dialogue_content: &'a DialogueContentCatalog,
        source_label: &'a str,
    ) -> Self {
        Self {
            plan,
            dialogue_content,
            source_label,
            entry: None,
            options: AwbcLowerOptions::default(),
        }
    }

    /// Creates a lowerer for one selected entry and its executable Flow closure.
    ///
    /// Selection is resolved against the complete accepted plan. The lowerer
    /// never reconstructs a partial `RuntimePlan`, so plan-local identities
    /// retain their original owner while Product AWBC tables are allocated
    /// afresh for the selected artifact.
    pub fn for_entry(
        plan: &'a RuntimePlan,
        dialogue_content: &'a DialogueContentCatalog,
        source_label: &'a str,
        entry: &'a EntryRuntimeId,
    ) -> Self {
        Self {
            plan,
            dialogue_content,
            source_label,
            entry: Some(entry),
            options: AwbcLowerOptions::default(),
        }
    }

    /// Replaces the emission options for this lowering operation.
    #[must_use]
    pub const fn with_options(mut self, options: AwbcLowerOptions) -> Self {
        self.options = options;
        self
    }

    /// Lowers the configured runtime plan to canonical AWBC tables.
    pub fn lower(self) -> Result<AwbcLowerReport, AwbcLowerError> {
        self.lower_with_function(None)
    }

    pub(crate) fn lower_with_function(
        self,
        root: Option<arcweft_core::runtime_id::RuntimeFunctionSiteId>,
    ) -> Result<AwbcLowerReport, AwbcLowerError> {
        let Self {
            plan,
            dialogue_content,
            source_label,
            entry,
            options,
        } = self;
        let original_source = plan
            .task_source_artifact(options.original_source_limits)
            .map_err(AwbcLowerError::OriginalSource)?;
        let mut inventory = AwbcInventory::new(options);
        inventory.intern_runtime_primitives();
        pattern::preflight_plan_types(&mut inventory, plan).map_err(AwbcLowerError::Lowering)?;
        let join_diagnostics = validate_dialogue_content_join(plan, dialogue_content);
        if join_diagnostics.iter().any(AwbcLowerDiagnostic::is_error) {
            return Err(AwbcLowerError::Lowering(join_diagnostics));
        }
        inventory.intern_dialogue_content_catalog(dialogue_content, plan);

        let mut diagnostics = {
            let mut flow_lowerer = AwbcFlowLowerer::new(&mut inventory, plan);
            if let Some(entry) = entry {
                flow_lowerer.lower_entry_plan(entry);
            } else {
                flow_lowerer.lower_plan();
            }
            flow_lowerer.into_diagnostics()
        };
        if let Some(site) = root {
            expr::ensure_function_site(&mut inventory, plan, site, "const root");
        }
        expr::lower_pending_closures(&mut inventory, plan);
        inventory.lower_callable_states(plan);
        inventory.lower_pure_program_bindings(plan);

        diagnostics.extend(inventory.take_diagnostics());
        if diagnostics.iter().any(AwbcLowerDiagnostic::is_error) {
            return Err(AwbcLowerError::Lowering(diagnostics));
        }
        // A source identity belongs to an emitted map location. Libraries
        // without code and map-disabled products retain no unused label.
        if options.emit_source_map
            && inventory.program.source_map.is_empty()
            && !inventory.program.blocks.is_empty()
        {
            let source_file = inventory.intern_string(source_label);
            inventory.program.source_map.push(AwbcSourceMapEntry {
                location: arcweft_core::awbc::schema::AwbcCodeLocation::Block(
                    arcweft_core::awbc::schema::AwbcBlockId(0),
                ),
                source_file,
                start: 0,
                end: 0,
                anchor: None,
            });
        }
        let mut program = inventory.finish();
        program.original_source = Some(original_source);
        program.plain_text_context_template = plan.dialogue_content().plain_text_context_template();
        program.canonicalize_string_table();

        program
            .seal_assignment_displacements(
                AwbcVerifyBudget::default(),
                AwbcVerifyContext {
                    require_entrypoint: false,
                    ..AwbcVerifyContext::default()
                },
            )
            .map_err(AwbcLowerError::Verify)?;

        if options.verify {
            program
                .verify(
                    AwbcVerifyBudget::default(),
                    AwbcVerifyContext {
                        // Whole-plan artifacts also support explicitly selected
                        // Flow and callable library roots. A public entry is
                        // required only when the accepted plan declares one or
                        // this operation selects one.
                        require_entrypoint: entry.is_some() || !plan.entries().is_empty(),
                        ..AwbcVerifyContext::default()
                    },
                )
                .map_err(AwbcLowerError::Verify)?;
        }
        let stats = AwbcLowerStats::from_program(&program);
        Ok(AwbcLowerReport {
            program,
            stats,
            diagnostics,
        })
    }
}

fn validate_dialogue_content_join(
    plan: &RuntimePlan,
    catalog: &DialogueContentCatalog,
) -> Vec<AwbcLowerDiagnostic> {
    let mut diagnostics = Vec::new();
    if let Some(identity) = plan.dialogue_content().plain_text_context_template() {
        let path = format!("dialogue.template.{}", identity.id());
        let manifest = plan.dialogue_content_templates().get(identity.id());
        let catalog_template = catalog.find_template(identity.id());
        let canonical_template = DialogueContentFragmentTemplate::plain_text_context(identity.id());
        match (manifest, catalog_template, canonical_template) {
            (Some(manifest), Some(template), Ok(canonical))
                if manifest.digest() == identity.digest()
                    && template == &canonical
                    && template.digest() == identity.digest() => {}
            (_, _, Err(error)) => diagnostics.push(AwbcLowerDiagnostic::error(
                path,
                format!("plain-text context template factory failed: {error}"),
            )),
            (None, _, _) => diagnostics.push(AwbcLowerDiagnostic::error(
                path,
                "RuntimePlan plain-text context pointer has no manifest row",
            )),
            (_, None, _) => diagnostics.push(AwbcLowerDiagnostic::error(
                path,
                "plain-text context template is absent from the text-model catalog",
            )),
            _ => diagnostics.push(AwbcLowerDiagnostic::error(
                path,
                "plain-text context template identity, canonical body, or digest disagrees with its RuntimePlan authority",
            )),
        }
    }
    for content in plan.dialogue_content().rows() {
        let path = format!("dialogue.line.{}", content.line().public_label());
        let key =
            RuntimeDialogueContentApplicationKey::new(content.line().clone(), content.template());
        let Some(spec) = catalog.find(&key) else {
            diagnostics.push(AwbcLowerDiagnostic::error(
                path,
                "RuntimePlan dialogue content line is absent from the text-model catalog",
            ));
            continue;
        };
        let Some(manifest) = plan.dialogue_content().template(content.template()) else {
            diagnostics.push(AwbcLowerDiagnostic::error(
                path.clone(),
                "RuntimePlan dialogue content row references a missing plan-owned template manifest",
            ));
            continue;
        };
        if spec.template_id() != manifest.id() || spec.template_digest() != manifest.digest() {
            diagnostics.push(AwbcLowerDiagnostic::error(
                path.clone(),
                "RuntimePlan dialogue content template identity or digest disagrees with the text-model catalog record",
            ));
        }
        let Some(template) = catalog.find_template(content.template()) else {
            diagnostics.push(AwbcLowerDiagnostic::error(
                path,
                "RuntimePlan dialogue content template is absent from the text-model catalog",
            ));
            continue;
        };
        if template.digest() != manifest.digest()
            || template.slots().len() != manifest.slots().len()
            || template
                .slots()
                .iter()
                .zip(manifest.slots())
                .any(|(expected, actual)| {
                    expected.slot() != actual.slot()
                        || expected.role() != actual.role()
                        || expected.semantic_type() != actual.semantic_type()
                })
            || template.marks().len() != content.marks().len()
            || template
                .marks()
                .iter()
                .zip(content.marks())
                .any(|(expected, actual)| {
                    expected.id() != actual.id() || expected.diagnostic_name() != actual.label()
                })
            || template.effects().len() != content.effect_site_count().get() as usize
        {
            diagnostics.push(AwbcLowerDiagnostic::error(
                format!("dialogue.template.{}", content.template()),
                "RuntimePlan dialogue content manifest disagrees with the text-model template authority",
            ));
        }
    }
    for manifest in plan.dialogue_content_templates().rows() {
        let path = format!("dialogue.template.{}", manifest.id());
        let Some(template) = catalog.find_template(manifest.id()) else {
            diagnostics.push(AwbcLowerDiagnostic::error(
                path,
                "RuntimePlan template manifest has no text-model catalog authority",
            ));
            continue;
        };
        if template.digest() != manifest.digest()
            || template.slots().len() != manifest.slots().len()
            || template
                .slots()
                .iter()
                .zip(manifest.slots())
                .any(|(expected, actual)| {
                    expected.slot() != actual.slot()
                        || expected.role() != actual.role()
                        || expected.semantic_type() != actual.semantic_type()
                })
        {
            diagnostics.push(AwbcLowerDiagnostic::error(
                path,
                "RuntimePlan template manifest disagrees with the text-model catalog authority",
            ));
        }
    }
    for template in catalog.templates() {
        if plan
            .dialogue_content_templates()
            .get(template.id())
            .is_none()
        {
            diagnostics.push(AwbcLowerDiagnostic::error(
                format!("dialogue.template.{}", template.id()),
                "text-model template has no bijective RuntimePlan manifest row",
            ));
        }
    }
    for spec in catalog.records() {
        if plan.dialogue_content().find(&spec.key()).is_none() {
            diagnostics.push(AwbcLowerDiagnostic::error(
                format!("dialogue.line.{}", spec.line().public_label()),
                "text-model catalog record has no bijective RuntimePlan dialogue content row",
            ));
        }
    }
    diagnostics
}

pub(crate) fn table_index(value: usize) -> u32 {
    u32::try_from(value).expect("AWBC table index exceeded u32 address space")
}

pub(crate) fn table_range_len(start: u32, end: usize) -> u32 {
    table_index(end)
        .checked_sub(start)
        .expect("AWBC table range end precedes start")
}

#[cfg(test)]
mod scope_exit_tests;
