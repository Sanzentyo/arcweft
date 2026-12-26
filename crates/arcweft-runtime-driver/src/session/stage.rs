//! Binds retained Character stage work to the accepted bundle session.

use super::{ArcweftRuntimeExecutor, BundleSession, RuntimeClockStep, RuntimeLineHostOutcome};
use crate::line_stage::{BundleLineStage, BundleLineStagePolicy};

impl BundleSession {
    pub(super) fn prepare_retained_line_stage(
        &self,
        clock: RuntimeClockStep,
        outcomes: &mut Vec<RuntimeLineHostOutcome>,
        diagnostics: &mut Vec<super::BundleStepDiagnostic>,
    ) -> Option<BundleLineStage> {
        if self.options.line_stage != BundleLineStagePolicy::Retained {
            return None;
        }
        let count = outcomes.len();
        outcomes.retain(|outcome| !matches!(outcome, RuntimeLineHostOutcome::Stage(_)));
        if outcomes.len() != count {
            diagnostics.push(super::BundleStepDiagnostic::RetainedStageOwnership);
        }
        let queued = self.executor.queued_stage_outcomes();
        let queued_ids: std::collections::BTreeSet<_> =
            queued.iter().map(|outcome| outcome.command()).collect();
        let mut commands = self.executor.pending_stage_commands();
        commands.retain(|command| !queued_ids.contains(command.command()));
        if commands.is_empty() {
            return None;
        }
        let mut stage = self.presentation.line_stage.clone();
        outcomes.extend(stage.step(
            &commands,
            clock.dt(),
            |command| {
                let fingerprint = command.activation().artifact();
                let image = self
                    .runtime_images
                    .get(self.executable_generation.id)
                    .ok()?;
                if image.runtime().program.artifact_fingerprint() != fingerprint {
                    return None;
                }
                Some((
                    image.generation().bundle_asset_context(),
                    image
                        .runtime()
                        .character_dialogue_schema
                        .as_ref()?
                        .look_source_authority()
                        .character_catalog()
                        .as_ref(),
                ))
            },
            |generation| {
                Some(
                    self.runtime_images
                        .get(generation)
                        .ok()?
                        .runtime()
                        .character_dialogue_schema
                        .as_ref()?
                        .look_source_authority()
                        .character_catalog()
                        .as_ref(),
                )
            },
        ));
        Some(stage)
    }

    pub(super) fn validate_retained_line_stage(
        &self,
        executor: &ArcweftRuntimeExecutor,
        stage: &BundleLineStage,
    ) -> Result<(), &'static str> {
        if self.options.line_stage == BundleLineStagePolicy::External {
            return if stage.is_empty() {
                Ok(())
            } else {
                Err("retained Character stage requires its owning runtime host")
            };
        }
        stage.validate(executor, |actor| {
            let image = self
                .runtime_images
                .get(self.executable_generation.id)
                .ok()?;
            if image.generation().bundle_asset_context() != actor.origin()
                || image.runtime().program.artifact_fingerprint()
                    != actor.token().activation().artifact()
            {
                return None;
            }
            let schema = image.runtime().character_dialogue_schema.as_ref()?;
            Some(schema.look_source_authority().character_catalog().as_ref())
        })
    }
}
