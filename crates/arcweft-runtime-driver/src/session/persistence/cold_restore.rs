//! Cold restoration from already admitted, exact bundle artifacts.

use super::{
    DirectCallRestorePolicy, admit_session_save, decode_session_save,
    required_retired_runtime_generations,
};
use crate::generation_runtime::{GenerationRuntimeImage, GenerationRuntimeTable};
use crate::session::construction::{SessionGenerationOwners, build_session_runtime};
use crate::session::retained_assets::RetainedAssetOrigins;
use crate::session::{BundleSession, BundleSessionOptions};
use crate::session_save::{BundleSessionSaveError, BundleSessionSavePayload};
use crate::swap::{ProgramGeneration, SwapSession};
use arcweft_bundle::BundleArtifact;
use arcweft_core::entry::RuntimeSchemaLimits;
use arcweft_core::executor::{ArcweftRuntimeExecutor, ArcweftRuntimeExecutorSnapshotError};
use arcweft_core::task::GenerationId;
use arcweft_core::value::{RuntimeBorrowedValue, RuntimeFormatContext};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Exact artifact custody for an inert session save. Hosts can install their
/// generation catalogs from these admitted references before restoring values.
pub struct PreparedBundleSessionRestore<'a> {
    payload: BundleSessionSavePayload,
    active: &'a BundleArtifact,
    active_generation: Arc<ProgramGeneration>,
    archived: Vec<PreparedArchivedBundle<'a>>,
}

struct PreparedArchivedBundle<'a> {
    generation: GenerationId,
    artifact: &'a BundleArtifact,
    runtime: Option<Arc<ProgramGeneration>>,
}

impl BundleSession {
    /// Admits the save header and resolves its exact referenced artifacts.
    ///
    /// # Errors
    ///
    /// Rejects the save before installing resources if a required artifact is missing or mismatched.
    pub fn prepare_session_save_artifacts<'a>(
        active: &'a BundleArtifact,
        archived: &[&'a BundleArtifact],
        bytes: &[u8],
        decode: &arcweft_save::SaveDecodeOptions,
    ) -> Result<PreparedBundleSessionRestore<'a>, BundleSessionSaveError> {
        let payload = decode_session_save(bytes, decode)?;
        payload.admit_inert_execution_generation()?;
        let selected = select_archived_artifacts(&payload, active, archived)?;
        let active_generation = admit_generation(payload.generation.active_generation, active)?;
        super::validate_save_header(&payload, &active_generation)?;
        let mut archived = Vec::with_capacity(selected.len());
        for (generation, artifact, needs_runtime) in selected {
            let runtime = needs_runtime
                .then(|| admit_generation(generation, artifact))
                .transpose()?;
            if runtime.as_ref().is_some_and(|retired| {
                retired.awbc_abi != active_generation.awbc_abi
                    || retired.adapter_requirements != active_generation.adapter_requirements
            }) {
                return Err(BundleSessionSaveError::GenerationAdmission {
                    generation,
                    message:
                        "a retained runtime must share the active AWBC ABI and adapter contract"
                            .into(),
                });
            }
            archived.push(PreparedArchivedBundle {
                generation,
                artifact,
                runtime,
            });
        }
        Ok(PreparedBundleSessionRestore {
            payload,
            active,
            active_generation,
            archived,
        })
    }

    /// Restores a session using the exact active bundle and any archived bundles
    /// referenced by the saved executable, presentation or live dispatches.
    /// An archive supplies admitted artifacts from the host without I/O by the driver.
    ///
    /// # Errors
    ///
    /// Returns an error for missing or mismatched artifacts, invalid state, or
    /// a retained bundle asset whose catalog has not been validated.
    pub fn from_session_save_artifacts(
        active: &BundleArtifact,
        archived: &[&BundleArtifact],
        options: BundleSessionOptions,
        bytes: &[u8],
        decode: &arcweft_save::SaveDecodeOptions,
    ) -> Result<Self, BundleSessionSaveError> {
        Self::prepare_session_save_artifacts(active, archived, bytes, decode)?.restore(
            options,
            None,
            DirectCallRestorePolicy::ExternalReply,
        )
    }

    /// Restores using the same exact artifact admission and checks retained
    /// bundle assets against the host's generation catalogs before publication.
    ///
    /// # Errors
    ///
    /// Returns an error if artifact admission or retained value validation fails.
    pub fn from_session_save_artifacts_with_value_validator(
        active: &BundleArtifact,
        archived: &[&BundleArtifact],
        options: BundleSessionOptions,
        bytes: &[u8],
        decode: &arcweft_save::SaveDecodeOptions,
        validator: impl for<'value> FnMut(RuntimeBorrowedValue<'value>) -> Result<(), String>,
    ) -> Result<Self, BundleSessionSaveError> {
        Self::prepare_session_save_artifacts(active, archived, bytes, decode)?
            .restore_with_value_validator(options, validator)
    }
}

impl<'a> PreparedBundleSessionRestore<'a> {
    /// The artifacts required to install host catalogs, including the active image.
    pub fn artifacts(&self) -> impl Iterator<Item = (GenerationId, &'a BundleArtifact)> + '_ {
        self.archived
            .iter()
            .map(|archived| (archived.generation, archived.artifact))
            .chain(std::iter::once((self.active_generation.id, self.active)))
    }

    /// Returns the exact artifact that owns the saved presentation.
    #[must_use]
    pub fn presentation_artifact(&self) -> &'a BundleArtifact {
        self.artifacts()
            .find(|(id, _)| *id == self.payload.generation.presentation_generation)
            .expect("the prepared save contains its presentation artifact")
            .1
    }

    /// Restores a session with its exact executable and validates retained values
    /// against the host catalogs selected from [`Self::artifacts`].
    ///
    /// # Errors
    ///
    /// Rejects malformed state, a refused retained value, or an invalid dispatch.
    pub fn restore_with_value_validator(
        self,
        options: BundleSessionOptions,
        mut validator: impl for<'value> FnMut(RuntimeBorrowedValue<'value>) -> Result<(), String>,
    ) -> Result<BundleSession, BundleSessionSaveError> {
        self.restore(
            options,
            Some(&mut validator),
            DirectCallRestorePolicy::ExternalReply,
        )
    }

    /// Restores a hosted checkpoint after verifying that every outstanding
    /// direct call has an exact admitted reply.
    pub fn restore_hosted_with_value_validator(
        self,
        options: BundleSessionOptions,
        mut validator: impl for<'value> FnMut(RuntimeBorrowedValue<'value>) -> Result<(), String>,
    ) -> Result<BundleSession, BundleSessionSaveError> {
        self.restore(
            options,
            Some(&mut validator),
            DirectCallRestorePolicy::RetainedReply,
        )
    }

    fn restore(
        self,
        options: BundleSessionOptions,
        validator: Option<
            &mut dyn for<'value> FnMut(RuntimeBorrowedValue<'value>) -> Result<(), String>,
        >,
        host_calls: DirectCallRestorePolicy,
    ) -> Result<BundleSession, BundleSessionSaveError> {
        let Self {
            payload,
            active,
            active_generation,
            archived,
        } = self;
        let locale = &payload.active_locale;
        let build = |metadata: Arc<ProgramGeneration>, artifact: &BundleArtifact| {
            let runtime =
                build_session_runtime(artifact.bundle(), &options, metadata.id, locale.clone())
                    .map_err(|error| BundleSessionSaveError::GenerationAdmission {
                        generation: metadata.id,
                        message: error.to_string(),
                    })?;
            Ok::<_, BundleSessionSaveError>(GenerationRuntimeImage::new(metadata, runtime))
        };
        let mut images =
            GenerationRuntimeTable::new(build(Arc::clone(&active_generation), active)?);
        let mut retired = Vec::with_capacity(archived.len());
        let mut asset_origins = RetainedAssetOrigins::default();
        for archived in archived {
            if let Some(runtime) = archived.runtime {
                images
                    .insert(build(Arc::clone(&runtime), archived.artifact)?)
                    .expect("the archived generation inventory is strictly ordered");
                retired.push(runtime);
            } else {
                asset_origins
                    .insert(archived.generation, archived.artifact.artifact_identity())
                    .map_err(|message| BundleSessionSaveError::RuntimeValueValidation {
                        message,
                    })?;
            }
        }
        let lookup = |id| {
            images
                .get(id)
                .expect("all referenced generation images were admitted")
        };
        let executable = lookup(payload.executor.generation);
        let presentation = lookup(payload.generation.presentation_generation);
        let owners = SessionGenerationOwners {
            presentation: Arc::clone(presentation.generation()),
            executable: Arc::clone(executable.generation()),
            running: payload
                .runtime
                .runtime_generation_pin
                .map(|id| Arc::clone(lookup(id).generation())),
            next: payload.runtime.next_generation_id,
        };
        let snapshot = admit_session_save(
            payload,
            executable.runtime(),
            presentation.runtime(),
            &presentation.runtime().view_runtime,
            validator,
            host_calls,
        )?;
        let (state, snapshot) = snapshot.split_executor();
        let executor = ArcweftRuntimeExecutor::restore_admitted_awbc_product_entry(
            executable.runtime().program.clone(),
            state,
            &snapshot.active_entry,
            RuntimeFormatContext::new(snapshot.active_locale.clone()),
        )
        .map_err(ArcweftRuntimeExecutorSnapshotError::from)?;
        let engine_types = Arc::clone(&options.engine_resource_types);
        let mut session = BundleSession::assemble_runtime_images(
            active.bundle(),
            options,
            engine_types,
            SwapSession::with_retired(active_generation, retired),
            images,
            executor,
            owners,
        );
        session.retained_asset_origins = asset_origins;
        session.validate_restored_presentation(&snapshot)?;
        let resources = session.prepare_restored_resources(&snapshot, &session.executor)?;
        session.commit_restored_state(snapshot, resources);
        Ok(session)
    }
}

fn select_archived_artifacts<'a>(
    payload: &BundleSessionSavePayload,
    active: &'a BundleArtifact,
    archived: &[&'a BundleArtifact],
) -> Result<Vec<(GenerationId, &'a BundleArtifact, bool)>, BundleSessionSaveError> {
    let header = &payload.generation;
    if active.artifact_identity() != header.artifact {
        return Err(BundleSessionSaveError::MissingGenerationArtifact {
            generation: header.active_generation,
            artifact: header.artifact,
        });
    }
    let required = required_retired_runtime_generations(
        header.active_generation,
        header.presentation_generation,
        payload.executor.generation,
        payload.runtime.runtime_generation_pin,
        &payload.runtime.restartable_tasks,
    )?;
    if required.iter().any(|id| {
        header
            .retired_artifacts
            .binary_search_by_key(id, |row| row.generation)
            .is_err()
    }) || header
        .retired_artifacts
        .iter()
        .any(|row| row.generation >= header.active_generation)
    {
        return Err(BundleSessionSaveError::GenerationMismatch {
            field: "retired_artifacts",
            saved: format!("{} supplied image rows", header.retired_artifacts.len()),
            actual: format!(
                "all {} required runtime images and any retained asset origins",
                required.len()
            ),
        });
    }
    let limit = RuntimeSchemaLimits::engine_default().max_sequence_items as usize;
    if archived.len() > limit {
        return Err(BundleSessionSaveError::Decode {
            message: "host bundle archive inventory exceeds the collection limit".into(),
        });
    }
    let mut artifacts = BTreeMap::new();
    for artifact in std::iter::once(active).chain(archived.iter().copied()) {
        let identity = artifact.artifact_identity();
        if artifacts
            .insert(identity.binding_digest(), artifact)
            .is_some()
        {
            return Err(BundleSessionSaveError::Decode {
                message: "host bundle archive must contain each exact artifact only once".into(),
            });
        }
    }
    header
        .retired_artifacts
        .iter()
        .map(|row| {
            let artifact = artifacts
                .get(&row.artifact.binding_digest())
                .copied()
                .filter(|value| value.artifact_identity() == row.artifact)
                .ok_or(BundleSessionSaveError::MissingGenerationArtifact {
                    generation: row.generation,
                    artifact: row.artifact,
                })?;
            Ok((row.generation, artifact, required.contains(&row.generation)))
        })
        .collect()
}

fn admit_generation(
    generation: GenerationId,
    artifact: &BundleArtifact,
) -> Result<Arc<ProgramGeneration>, BundleSessionSaveError> {
    ProgramGeneration::from_bundle(generation, artifact.artifact_identity(), artifact.bundle())
        .map(Arc::new)
        .map_err(|error| BundleSessionSaveError::GenerationAdmission {
            generation,
            message: error.to_string(),
        })
}
