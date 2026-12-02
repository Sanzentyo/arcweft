//! Exact artifact provenance for asset values that outlive their executable.

use super::{BundleSession, BundleSessionArtifactIdentity, BundleSessionSaveError, GenerationId};
use crate::session_save::BundleSessionRetiredArtifactSnapshot;
use arcweft_core::entry::RuntimeSchemaLimits;
use arcweft_core::value::{
    RuntimeBorrowedValue, RuntimeBundleAssetArtifactDigest, RuntimeBundleAssetContext,
};
use std::collections::BTreeMap;

/// The already admitted origins that can still be referenced after a patch.
/// An asset does not keep an executable image or presentation runtime alive.
#[derive(Debug, Default)]
pub(super) struct RetainedAssetOrigins(BTreeMap<GenerationId, BundleSessionArtifactIdentity>);

impl RetainedAssetOrigins {
    pub(super) fn get(&self, id: GenerationId) -> Option<BundleSessionArtifactIdentity> {
        self.0.get(&id).copied()
    }

    pub(super) fn insert(
        &mut self,
        id: GenerationId,
        identity: BundleSessionArtifactIdentity,
    ) -> Result<(), String> {
        if let Some(first) = self.get(id) {
            return if first == identity {
                Ok(())
            } else {
                Err(format!(
                    "retained asset generation {id:?} has conflicting artifact identities"
                ))
            };
        }
        let limit = RuntimeSchemaLimits::engine_default().max_sequence_items as usize;
        if self.0.len() == limit {
            return Err("retained asset origins exceed the generation collection limit".into());
        }
        self.0.insert(id, identity);
        Ok(())
    }

    pub(super) fn into_rows(
        self,
        active: GenerationId,
    ) -> Vec<BundleSessionRetiredArtifactSnapshot> {
        self.0
            .into_iter()
            .filter(|(generation, _)| *generation != active)
            .map(
                |(generation, artifact)| BundleSessionRetiredArtifactSnapshot {
                    generation,
                    artifact,
                },
            )
            .collect()
    }
}

#[derive(Default)]
pub(super) struct RetainedAssetReferences(BTreeMap<GenerationId, RuntimeBundleAssetArtifactDigest>);

impl RetainedAssetReferences {
    pub(super) fn record(&mut self, context: RuntimeBundleAssetContext) -> Result<(), String> {
        let id = context.generation();
        let artifact = context.artifact();
        if let Some(previous) = self.0.get(&id) {
            return if *previous == artifact {
                Ok(())
            } else {
                Err(format!(
                    "retained asset generation {id:?} has conflicting artifact identities"
                ))
            };
        }
        let limit = RuntimeSchemaLimits::engine_default().max_sequence_items as usize;
        if self.0.len() == limit {
            return Err("retained asset references exceed the generation collection limit".into());
        }
        self.0.insert(id, artifact);
        Ok(())
    }

    pub(super) fn visit(&mut self, value: RuntimeBorrowedValue<'_>) -> Result<(), String> {
        if let Some((_, context)) = RuntimeBundleAssetContext::from_retained_value(value)
            .map_err(|error| error.to_string())?
        {
            self.record(context)?;
        }
        Ok(())
    }

    pub(super) fn resolve(
        self,
        mut origin: impl FnMut(GenerationId) -> Option<BundleSessionArtifactIdentity>,
    ) -> Result<RetainedAssetOrigins, String> {
        let mut origins = RetainedAssetOrigins::default();
        for (generation, digest) in self.0 {
            let artifact = origin(generation)
                .filter(|identity| identity.binding_digest().as_bytes() == *digest.as_bytes())
                .ok_or_else(|| {
                    format!("retained asset generation {generation:?} has no exact artifact")
                })?;
            origins.insert(generation, artifact)?;
        }
        Ok(origins)
    }
}

impl BundleSession {
    /// Returns the original artifact available for a resource owned by this
    /// generation, including one retained only by asset values.
    pub fn asset_artifact_identity_for_generation(
        &self,
        generation: GenerationId,
    ) -> Option<BundleSessionArtifactIdentity> {
        self.artifact_identity_for_generation(generation)
            .or_else(|| self.retained_asset_origins.get(generation))
    }

    /// Follows settled values once at replacement, before any old image can
    /// be released. Unsettled deliveries keep their own original task pins.
    pub(super) fn prepare_retired_asset_origins(
        &self,
    ) -> Result<RetainedAssetOrigins, BundleSessionSaveError> {
        let prepare = || {
            let mut references = RetainedAssetReferences::default();
            let limits = RuntimeSchemaLimits::engine_default();
            let mut visit_root = |value: &arcweft_core::value::RuntimeValue| {
                RuntimeBorrowedValue::from(value)
                    .try_visit(limits, |value| references.visit(value))
                    .map_err(|error| error.to_string())
            };
            self.executor
                .visit_product_live_runtime_values(&mut visit_root)?;
            for value in self.view_runtime.retained_runtime_values() {
                visit_root(value)?;
            }
            self.presentation.try_visit_frames(|frame| {
                frame.visit_runtime_values(|value| references.visit(value))
            })?;
            for actor in self.presentation.line_stage_actors() {
                references.record(actor.origin())?;
            }
            let mut origins =
                references.resolve(|id| self.asset_artifact_identity_for_generation(id))?;
            for pin in self.task_generation_pins.values() {
                origins.insert(pin.generation.id, pin.generation.artifact_identity)?;
            }
            Ok(origins)
        };
        prepare().map_err(|message| BundleSessionSaveError::RuntimeValueValidation { message })
    }
}
