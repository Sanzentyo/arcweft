//! Session identity, generation ownership, task access, and environment entrypoints.

use super::{
    Arc, ArtifactIdentity, BundleDigest, BundlePresentationSnapshot, BundleSession,
    BundleSessionArtifactIdentity, GenerationId, PresentationEnvironment,
    PresentationEnvironmentField, PresentationEnvironmentUpdate,
    PresentationEnvironmentUpdateError, PresentationEnvironmentValue,
    PresentationEnvironmentValues, ProgramGeneration, RuntimeTaskCancelOutcome,
    RuntimeTaskCancelTarget, RuntimeTaskListOptions, RuntimeTaskOwner, RuntimeTaskRecord,
    SystemPaletteSet, TaskSequence, ViewStyleProgram,
};
use crate::task::HostTaskDispatch;
use arcweft_core::task::RuntimeProgramOwner;

impl BundleSession {
    /// Final resource registry reconstructed for the active bundle.
    pub const fn resource_types(
        &self,
    ) -> &std::sync::Arc<arcweft_resource_model::registry::ResourceTypeRegistry> {
        &self.resource_types
    }

    pub fn source_label(&self) -> &str {
        &self.source_label
    }

    pub fn active_generation(&self) -> &ProgramGeneration {
        self.swap.active()
    }

    /// Returns the original artifact owner of the installed presentation.
    pub fn presentation_generation(&self) -> &ProgramGeneration {
        &self.presentation_generation
    }

    /// Returns the exact identity assigned to the next committed generation.
    /// Patch owners can bind candidate resources before the endpoint commits.
    #[must_use]
    pub const fn next_generation_id(&self) -> GenerationId {
        GenerationId::new(self.next_generation_id)
    }

    /// Returns the complete artifact identity retained for one generation.
    /// The lookup follows the runtime image so old task dispatches keep their
    /// original identity after a generational swap.
    #[must_use]
    pub fn artifact_identity_for_generation(
        &self,
        generation: GenerationId,
    ) -> Option<BundleSessionArtifactIdentity> {
        self.runtime_images
            .get(generation)
            .ok()
            .map(|image| image.artifact_identity())
    }

    /// Returns the generation currently bound to the active runtime fiber.
    pub fn current_fiber_generation(&self) -> Option<GenerationId> {
        self.runtime_generation_pin
            .as_ref()
            .map(|generation| generation.id)
    }

    /// Returns the generation that emitted an outstanding host task.
    pub fn task_generation(&self, sequence: TaskSequence) -> Option<GenerationId> {
        self.task_generation_pins
            .get(&sequence)
            .map(|pin| pin.generation.id)
    }

    /// Returns the executable lease held by an outstanding product dispatch,
    /// including work originating in a retired generation after replacement.
    pub fn product_program_owner_for_dispatch(
        &self,
        dispatch: &HostTaskDispatch,
    ) -> Option<RuntimeProgramOwner> {
        let pin = self.task_generation_pins.get(&dispatch.sequence)?;
        if pin.generation.id != dispatch.task.handle().correlation.generation
            || !self.tasks.owns_active_dispatch(dispatch)
        {
            return None;
        }
        pin.program.clone()
    }

    pub fn runtime_tasks(&self, options: RuntimeTaskListOptions) -> Vec<RuntimeTaskRecord> {
        self.tasks.list(options)
    }

    /// Borrows the accepted host cancellation batch before runtime ingress
    /// consumes its matching terminal publications.
    pub fn pending_host_task_cancellations(&self) -> crate::task::HostTaskCancellations<'_> {
        self.tasks.pending_host_task_cancellations()
    }

    pub fn cancel_runtime_tasks(
        &mut self,
        target: &RuntimeTaskCancelTarget,
    ) -> RuntimeTaskCancelOutcome {
        let hosted = self.tasks.cancel(target);
        let program = self.executor.request_program_task_cancellations(target);
        let local = self.executor.cancel_local_need_timeouts(target);
        RuntimeTaskCancelOutcome {
            cancelled: hosted.cancelled + program + local.cancelled,
            pending_after: hosted.pending_after + local.pending_after,
        }
    }

    pub fn runtime_image_count(&self) -> usize {
        self.runtime_images.len()
    }

    pub fn has_runtime_image(&self, generation: GenerationId) -> bool {
        self.runtime_images.contains_generation(generation)
    }

    pub fn pin_active_generation(&self) -> Arc<ProgramGeneration> {
        self.swap.pin_active_generation()
    }

    pub fn retired_generation_count(&self) -> usize {
        self.swap.retired().len()
    }

    pub fn retire_unused_generations(&mut self) {
        self.release_table_only_retired_runtime_images();
        self.swap.retire_unused();
        self.prune_runtime_images();
    }

    pub fn active_container_content_root(&self) -> Option<BundleDigest> {
        match self.active_generation().artifact_identity.awfb_container() {
            Some(identity) => Some(identity.content_root),
            None => None,
        }
    }

    /// Returns the logical identity of the active AWFB container, when present.
    pub fn active_container_artifact_identity(&self) -> Option<ArtifactIdentity> {
        self.swap.active().artifact_identity.awfb_container()
    }

    pub const fn presentation(&self) -> &BundlePresentationSnapshot {
        &self.presentation
    }

    /// Canonical native Style program for the currently active View runtime.
    #[must_use]
    pub const fn view_style_program(&self) -> Option<&ViewStyleProgram> {
        self.view_runtime.style_program()
    }

    /// Current revisioned Style-visible presentation environment.
    #[must_use]
    pub const fn presentation_environment(&self) -> PresentationEnvironment {
        self.environment.effective()
    }

    pub fn update_presentation_environment_provider(
        &mut self,
        values: PresentationEnvironmentValues,
    ) -> Result<PresentationEnvironmentUpdate, PresentationEnvironmentUpdateError> {
        self.environment.replace_provider(values)
    }

    pub fn clear_presentation_environment_provider(
        &mut self,
    ) -> Result<PresentationEnvironmentUpdate, PresentationEnvironmentUpdateError> {
        self.environment.clear_provider()
    }

    pub fn set_presentation_environment_override(
        &mut self,
        value: PresentationEnvironmentValue,
    ) -> Result<PresentationEnvironmentUpdate, PresentationEnvironmentUpdateError> {
        self.environment.set_session_override(value)
    }

    pub fn remove_presentation_environment_override(
        &mut self,
        field: PresentationEnvironmentField,
    ) -> Result<PresentationEnvironmentUpdate, PresentationEnvironmentUpdateError> {
        self.environment.remove_session_override(field)
    }

    /// Engine palette plus typed `ViewTheme` role overrides.
    #[must_use]
    pub const fn view_style_palettes(&self) -> &SystemPaletteSet {
        &self.view_style_palettes
    }
}

impl RuntimeTaskOwner for BundleSession {
    fn runtime_tasks(&self, options: RuntimeTaskListOptions) -> Vec<RuntimeTaskRecord> {
        BundleSession::runtime_tasks(self, options)
    }

    fn cancel_runtime_tasks(
        &mut self,
        target: RuntimeTaskCancelTarget,
    ) -> RuntimeTaskCancelOutcome {
        BundleSession::cancel_runtime_tasks(self, &target)
    }
}
