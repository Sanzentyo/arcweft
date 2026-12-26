//! Atomic bundle and patch hot-swap transactions.

#[cfg(test)]
mod presentation_generation_tests;

use super::{
    Arc, ArcweftBundle, BundleHotSwapError, BundleHotSwapReport, BundlePatchArtifact,
    BundlePatchReadiness, BundlePatchReadinessReport, BundlePresentationSnapshot, BundleSession,
    BundleSessionArtifactIdentity, BundleSessionError, BundleViewRuntime, GenerationId,
    GenerationRuntimeError, GenerationRuntimeImage, PatchMaterializedTarget, ProgramGeneration,
    SwapCompatibility, ViewProjectionInput, ViewRuntimeTextControl, apply_patch_bundle,
    build_session_runtime, classify_swap_for_entry, decode_patch_bundle, project_view_resources,
    reconciled_root_handles_for_restore, validate_virtual_list_scroll_owner,
};
use arcweft_bundle::BundleArtifact;
use arcweft_bundle::{container::BundleDigest, patch::PatchCompatibility};
use std::sync::Weak;

/// Verified patch bytes and the admitted target artifact.
/// Native and Web inspect the same target that the session can commit.
#[derive(Debug)]
pub struct PreparedBundlePatch {
    base_generation: Weak<ProgramGeneration>,
    readiness: BundlePatchReadinessReport,
    materialized: PatchMaterializedTarget,
    target: BundleArtifact,
}

/// A fresh session staged for one admitted patch when the host supports restart.
#[derive(Debug)]
pub struct PreparedBundlePatchRestart {
    base_generation: Weak<ProgramGeneration>,
    session: BundleSession,
}

impl PreparedBundlePatchRestart {
    /// Borrows the staged generation for host resource validation.
    pub fn generation(&self) -> &ProgramGeneration {
        self.session.active_generation()
    }

    /// Activates this restart candidate for its exact verified patch.
    pub fn into_session(
        self,
        patch: &PreparedBundlePatch,
    ) -> Result<BundleSession, BundleHotSwapError> {
        if !self.base_generation.ptr_eq(&patch.base_generation)
            || self.generation().artifact_identity != patch.target_artifact_identity()
        {
            return Err(BundleHotSwapError::WrongPreparedPatchRestart);
        }
        Ok(self.session)
    }
}

impl PreparedBundlePatch {
    /// Returns whether the patch reproduces the exact active artifact.
    #[must_use]
    pub fn is_noop(&self) -> bool {
        self.readiness.readiness == BundlePatchReadiness::Noop
    }

    /// Returns the verified target AWFB bytes.
    #[must_use]
    pub fn target_awfb_bytes(&self) -> &[u8] {
        self.materialized.bytes()
    }

    /// Returns the verified target content root.
    #[must_use]
    pub const fn target_content_root(&self) -> BundleDigest {
        self.materialized.report().target_artifact.content_root
    }

    /// Returns the exact verified target artifact.
    #[must_use]
    pub const fn target_artifact(&self) -> &BundleArtifact {
        &self.target
    }

    /// Returns the complete identity of the verified target artifact.
    #[must_use]
    pub const fn target_artifact_identity(&self) -> BundleSessionArtifactIdentity {
        self.target.artifact_identity()
    }

    /// Returns the materialized compatibility floor before live state validation.
    #[must_use]
    pub const fn compatibility(&self) -> PatchCompatibility {
        self.materialized.compatibility()
    }

    /// Moves the verified target bytes to the owning host after publication.
    #[must_use]
    pub fn into_target_awfb_bytes(self) -> Vec<u8> {
        self.materialized.into_bytes()
    }

    fn validate_base(&self, session: &BundleSession) -> Result<(), BundleHotSwapError> {
        let active = session.active_generation();
        let active_identity = active
            .artifact_identity
            .awfb_container()
            .ok_or(BundleHotSwapError::MissingActiveContainerIdentity)?;
        let base = self.materialized.report().base_artifact;
        if base != active_identity {
            return Err(BundleHotSwapError::WrongPatchBaseArtifact {
                active: Box::new(active_identity),
                expected: Box::new(base),
            });
        }
        if !self
            .base_generation
            .ptr_eq(&Arc::downgrade(session.swap.active()))
        {
            return Err(BundleHotSwapError::WrongPreparedPatchGeneration {
                prepared: self.readiness.base_generation,
                active: active.id,
            });
        }
        Ok(())
    }
}

impl BundleSession {
    pub fn hot_swap_bundle(
        &mut self,
        bundle: &ArcweftBundle,
    ) -> Result<BundleHotSwapReport, BundleHotSwapError> {
        let identity = bundle.logical_identity().map_err(|error| {
            BundleSessionError::GenerationFingerprint {
                message: error.to_string(),
            }
        })?;
        self.hot_swap_bundle_with_compatibility_floor(
            bundle,
            BundleSessionArtifactIdentity::LogicalBundle { identity },
            SwapCompatibility::ContentOnly,
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "hot-swap validation and commit ordering form one atomic generation transaction"
    )]
    fn hot_swap_bundle_with_compatibility_floor(
        &mut self,
        bundle: &ArcweftBundle,
        next_artifact_identity: BundleSessionArtifactIdentity,
        compatibility_floor: SwapCompatibility,
    ) -> Result<BundleHotSwapReport, BundleHotSwapError> {
        let next_id = GenerationId::new(self.next_generation_id);
        if self.runtime_images.contains_generation(next_id) {
            return Err(GenerationRuntimeError::DuplicateGeneration {
                generation: next_id,
            }
            .into());
        }
        let next_generation = Arc::new(ProgramGeneration::from_bundle(
            next_id,
            next_artifact_identity,
            bundle,
        )?);
        let active_entry = self
            .executor
            .active_entry_snapshot_identity()
            .map_err(|error| BundleHotSwapError::ActiveEntry {
                message: error.to_string(),
            })?
            .ok_or_else(|| BundleHotSwapError::ActiveEntry {
                message: "active executor has no Product AWBC entry identity".to_owned(),
            })?;
        let compatibility =
            classify_swap_for_entry(self.swap.active(), &next_generation, &active_entry.id)
                .max(compatibility_floor);
        if compatibility == SwapCompatibility::ContentOnly
            && next_artifact_identity == self.active_generation().artifact_identity
        {
            return Ok(BundleHotSwapReport {
                generation: self.active_generation().id,
                compatibility,
            });
        }
        let following_generation_id = self
            .next_generation_id
            .checked_add(1)
            .ok_or(BundleHotSwapError::GenerationIdExhausted)?;
        let presentation_is_active =
            self.presentation_generation.id == self.swap.active_generation_id();
        let compatibility = if !presentation_is_active {
            // A prior generational swap left the installed presentation on its
            // original product. Compatibility with the new-entry generation
            // does not authorize replacing that retained View/Style owner.
            compatibility.max(SwapCompatibility::CodeGenerational)
        } else {
            compatibility
        };
        if compatibility == SwapCompatibility::RestartRequired {
            return Err(BundleHotSwapError::RestartRequired { compatibility });
        }
        let root_blockers = self.executor.product_root_save_blockers();
        let reducer_active = root_blockers
            .as_ref()
            .is_some_and(|blockers| blockers.reducer_active);
        let pending_events = root_blockers
            .as_ref()
            .map_or(0, |blockers| blockers.pending_events as usize)
            .checked_add(self.pending_deferred_root_events.len())
            .expect("live root-event queues cannot exceed addressable memory");
        let pending_commands = root_blockers
            .as_ref()
            .map_or(0, |blockers| blockers.pending_commands);
        let pending_command_results = self.pending_root_command_results.len();
        if reducer_active
            || pending_events > 0
            || pending_commands > 0
            || pending_command_results > 0
        {
            return Err(BundleHotSwapError::PendingRootWork {
                reducer_active,
                pending_events,
                pending_commands,
                pending_command_results,
            });
        }

        let mut next_runtime =
            build_session_runtime(bundle, &self.options, next_id, self.active_locale.clone())?;
        drop(
            next_runtime
                .spawn_executor()
                .map_err(BundleSessionError::from)?,
        );
        let timeout_reload = self
            .executor
            .prepare_product_timeout_reload(&next_runtime.program)
            .map_err(BundleSessionError::from)?;
        let reconcile_view = presentation_is_active
            && self.view_runtime.needs_bundle_reconciliation(
                &next_runtime.view_runtime,
                self.swap.active().code_slots != next_generation.code_slots,
            );
        let compatibility = if reconcile_view {
            // A materialized line and its continuation belong to the original
            // executable. View reconciliation admits the old line's inputs
            // against the replacement independently of that executable lease.
            let floor = if !self.presentation.dialogue.is_empty()
                || self.executable_generation.dialogue_content != next_generation.dialogue_content
            {
                SwapCompatibility::CodeGenerational
            } else {
                SwapCompatibility::CodeCompatible
            };
            compatibility.max(floor)
        } else {
            compatibility.max(self.view_replacement_compatibility(&next_runtime.view_runtime))
        };
        let compatibility = if timeout_reload.keeps_original_program()
            || self.executor.product_has_pending_host_calls()
            || !self.executor.pending_stage_commands().is_empty()
            || !self.presentation.line_stage.is_empty()
        {
            compatibility.max(SwapCompatibility::CodeGenerational)
        } else {
            compatibility
        };
        // Runtime images are pristine generation factories. Active View mounts
        // and the sole executor are never copied into the image retained for
        // a future entry start.
        let install_runtime =
            reconcile_view || compatibility != SwapCompatibility::CodeGenerational;
        let image_runtime =
            install_runtime.then(|| next_runtime.fresh_for_entry(next_runtime.entry));
        let mut next_environment = self.environment.clone();
        if install_runtime {
            let _environment_update =
                next_environment.replace_theme(next_runtime.view_theme_environment)?;
        }
        preserve_runtime_text_control_values(&self.text_inputs, &mut next_runtime.text_inputs);
        let mut next_presentation =
            if compatibility == SwapCompatibility::ContentOnly || reconcile_view {
                self.validate_presentation_runtime_context(&self.presentation)
                    .map_err(|error| BundleHotSwapError::CharacterPresentation {
                        message: error.to_string(),
                    })?;
                Some(self.presentation.clone())
            } else {
                None
            };
        if let Some(next_presentation) = &mut next_presentation {
            let catalog_changed = match (
                self.character_presentation.as_ref(),
                next_runtime.character_presentation.as_ref(),
            ) {
                (Some(current), Some(candidate)) => current.data() != candidate.data(),
                (None, None) => false,
                _ => true,
            };
            let retained_name_source = (compatibility == SwapCompatibility::CodeGenerational)
                .then(|| self.executable_image().character_presentation.as_ref())
                .flatten();
            if (catalog_changed || self.project_locale != next_runtime.project_locale)
                && (retained_name_source.is_some() || !next_presentation.dialogue.is_empty())
            {
                let catalog = next_runtime.character_presentation.as_ref().ok_or_else(|| {
                    BundleHotSwapError::CharacterPresentation {
                        message: "replacement removed the Character catalog required by retained dialogue"
                            .to_owned(),
                    }
                })?;
                let locales =
                    arcweft_character::presentation_name::CharacterNameResolutionLocales::new(
                        &next_runtime.active_locale,
                        next_runtime.project_locale.source(),
                        next_runtime.project_locale.fallback(),
                    );
                if let Some(source) = retained_name_source {
                    for record in source.data().records() {
                        catalog
                            .data()
                            .resolve(record.character(), locales)
                            .map_err(|error| BundleHotSwapError::CharacterPresentation {
                                message: error.to_string(),
                            })?;
                    }
                }
                let changed = next_presentation
                    .dialogue
                    .reproject_character_display_names(|character| {
                        catalog
                            .data()
                            .resolve(character, locales)
                            .map(|name| name.value().to_owned())
                            .map_err(|error| error.to_string())
                    })
                    .map_err(|error| BundleHotSwapError::CharacterPresentation {
                        message: error.to_string(),
                    })?;
                if changed {
                    next_presentation.revision = next_presentation.revision.saturating_add(1);
                }
            }
            let dialogue = next_presentation.dialogue.view_inputs();
            next_runtime
                .view_runtime
                .validate_dialogue_inputs(&dialogue)
                .map_err(|error| BundleHotSwapError::ViewRuntime {
                    message: error.to_string(),
                })?;
            if reconcile_view {
                self.view_runtime
                    .reconcile_bundle_replacement(&mut next_runtime.view_runtime)
                    .map_err(|error| BundleHotSwapError::ViewReplacement(Box::new(error)))?;
            } else {
                let reconciled_root_handles = reconciled_root_handles_for_restore(
                    &self.presentation.presentation_handles,
                    dialogue
                        .iter()
                        .map(|input| (input.handle.clone(), input.view)),
                )
                .map_err(|error| BundleHotSwapError::ViewRuntime {
                    message: error.to_string(),
                })?;
                let view_snapshot = self.view_runtime.snapshot().map_err(|error| {
                    BundleHotSwapError::ViewRuntime {
                        message: error.to_string(),
                    }
                })?;
                next_runtime
                    .view_runtime
                    .restore(&view_snapshot, &reconciled_root_handles)
                    .map_err(|error| BundleHotSwapError::ViewRuntime {
                        message: error.to_string(),
                    })?;
            }
            let source_frame = self
                .executor
                .presentation_frame(arcweft_core::entry::RuntimeSchemaLimits::engine_default())
                .map_err(|error| BundleHotSwapError::ViewRuntime {
                    message: error.to_string(),
                })?;
            let origin = self
                .runtime_images
                .get(
                    self.current_fiber_generation()
                        .unwrap_or(self.swap.active_generation_id()),
                )
                .ok()
                .map(|image| &image.runtime().view_runtime);
            let format_context =
                arcweft_core::value::RuntimeFormatContext::new(next_runtime.active_locale.clone());
            let mut backend = arcweft_core::pure::VmRuntimePureCallBackend::default()
                .with_external_calls(
                    arcweft_dialogue::CharacterDialogueRuntimeExternalCallBackend::with_generations(
                        self.runtime_images
                            .images()
                            .filter_map(|image| image.runtime().character_dialogue_schema.as_ref())
                            .chain(next_runtime.character_dialogue_schema.iter())
                            .cloned()
                            .collect(),
                    ),
                );
            backend.set_format_context(format_context.clone());
            let frame = next_runtime
                .view_runtime
                .evaluate_with_dialogue_and_backend(
                    crate::view_runtime::BundleViewRootInput::from_session_execution(
                        source_frame,
                        origin,
                    ),
                    &dialogue,
                    &[],
                    next_environment.effective().reduced_motion(),
                    &format_context,
                    &mut backend,
                );
            if let Some(error) = frame.diagnostics.first() {
                return Err(BundleHotSwapError::ViewFrame {
                    diagnostic: Box::new(error.clone()),
                });
            }
            for list in self.view_virtualization.mounts() {
                validate_virtual_list_scroll_owner(&frame, list.scroll_target(), list.axis())
                    .map_err(|error| BundleHotSwapError::ViewVirtualization {
                        message: error.to_string(),
                    })?;
            }
            drop(dialogue);
            if next_runtime.view_runtime.has_program() {
                let executable_definitions = next_runtime.view_runtime.definition_ids();
                let projected = project_view_resources(
                    &frame,
                    &ViewProjectionInput {
                        executable_definitions: &executable_definitions,
                        current_images: &next_presentation.images,
                        current_text_inputs: &next_presentation.text_inputs,
                        images: &next_runtime.image_objects,
                        text_inputs: &next_runtime.text_inputs,
                        action_buttons: &next_runtime.action_buttons,
                        focus_groups: &next_runtime.focus_groups,
                        focus_navigation: &next_runtime.focus_navigation,
                    },
                );
                next_presentation.replace_view_resources(projected);
            }
            next_presentation.replace_view_frame(frame);
        }
        if next_presentation.is_some()
            && let Err(error) = self
                .presentation
                .fx
                .validate_for_definitions(&next_runtime.fx_definitions)
        {
            return Err(error.into());
        }

        let asset_origins = self
            .prepare_retired_asset_origins()
            .map_err(|error| BundleHotSwapError::RetainedAssets(Box::new(error)))?;
        self.swap
            .prepare_with_compatibility(next_generation, compatibility)
            .map_err(BundleHotSwapError::Prepare)?;
        if let Err(error) = self.swap.begin_quiescence() {
            self.swap.abort_prepared();
            return Err(BundleHotSwapError::Prepare(error));
        }

        // Equal code bytes do not transfer ownership of live handles. A
        // content swap installs the new presentation and future-entry factory
        // while the running program keeps the exact ledger that issued them.
        if compatibility.replaces_executable() {
            let replacement = self
                .executor
                .replace_admitted_product_awbc_program(next_runtime.program.clone());
            if let Err(error) = replacement {
                self.swap.abort_prepared();
                return Err(BundleSessionError::from(error).into());
            }
        }

        let mut next_runtime = Some(next_runtime);

        if install_runtime {
            let runtime = next_runtime.take().expect("active runtime is staged");
            let mut presentation = next_presentation.unwrap_or_else(|| {
                self.pending_input_events.clear();
                self.pending_dialogue_input_actions.clear();
                self.pending_presentation_inputs.clear();
                self.pending_host_call_results.clear();
                self.waiting_action_receive_calls.clear();
                self.view_virtualization = Default::default();
                BundlePresentationSnapshot::default()
            });
            let catalog = if compatibility.replaces_executable() {
                &runtime.dialogue_content
            } else {
                &self.executable_image().dialogue_content
            };
            presentation
                .dialogue
                .inherit_read_lines(&self.presentation.dialogue, catalog);
            self.activate_runtime(runtime);
            self.presentation = presentation;
        }

        let committed = self
            .swap
            .commit()
            .expect("prepared quiescent swap has no remaining fallible commit step");
        if committed == SwapCompatibility::CodeGenerational {
            self.executor.commit_product_timeout_reload(timeout_reload);
        }
        if committed.replaces_executable() {
            self.executor
                .rebind_generation(next_id)
                .expect("the generation allocator advances past the active executor");
        }
        self.runtime_images
            .insert(GenerationRuntimeImage::new(
                self.swap.active().clone(),
                image_runtime.unwrap_or_else(|| next_runtime.take().expect("new image is staged")),
            ))
            .expect("the next generation id was reserved before mutation");
        if install_runtime {
            self.environment = next_environment;
            self.presentation_generation = self.swap.pin_active_generation();
        }
        if committed.replaces_executable() {
            self.executable_generation = self.swap.pin_active_generation();
            self.runtime_generation_pin = Some(Arc::clone(&self.executable_generation));
        }
        self.retained_asset_origins = asset_origins;
        self.retire_unused_generations();
        self.next_generation_id = following_generation_id;
        Ok(BundleHotSwapReport {
            generation: next_id,
            compatibility: committed,
        })
    }

    fn view_replacement_compatibility(&self, candidate: &BundleViewRuntime) -> SwapCompatibility {
        let current = self.view_runtime.product();
        let candidate = candidate.product();
        let same_program = match (current.program(), candidate.program()) {
            (Some(current), Some(candidate)) => {
                current.program_id() == candidate.program_id()
                    && current.accepted_revision() == candidate.accepted_revision()
            }
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        };
        let same_style = match (current.style(), candidate.style()) {
            (Some(current), Some(candidate)) => current.has_same_runtime_semantics(candidate),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        };
        if same_program && same_style {
            SwapCompatibility::ContentOnly
        } else {
            SwapCompatibility::CodeGenerational
        }
    }

    /// Admits a canonical patch and decodes its exact target before mutations.
    pub fn prepare_hot_swap_patch_bytes(
        &self,
        base_awfb_bytes: &[u8],
        patch_awfb_bytes: &[u8],
    ) -> Result<PreparedBundlePatch, BundleHotSwapError> {
        let artifact =
            decode_patch_bundle(patch_awfb_bytes).map_err(BundleHotSwapError::DecodePatch)?;
        let readiness = self.inspect_hot_swap_patch_artifact(&artifact)?;
        let materialized = apply_patch_bundle(base_awfb_bytes, &artifact)
            .map_err(BundleHotSwapError::MaterializePatch)?;
        let target =
            BundleArtifact::from_materialized_target(&materialized, &self.engine_resource_types)
                .map_err(|error| BundleHotSwapError::DecodePatchTarget {
                    message: error.to_string(),
                })?;
        Ok(PreparedBundlePatch {
            base_generation: Arc::downgrade(self.swap.active()),
            readiness,
            materialized,
            target,
        })
    }

    /// Publishes the target previously admitted by this exact active generation.
    pub fn hot_swap_prepared_patch(
        &mut self,
        patch: &PreparedBundlePatch,
    ) -> Result<BundleHotSwapReport, BundleHotSwapError> {
        patch.validate_base(self)?;
        let compatibility_floor =
            SwapCompatibility::from_patch_compatibility(patch.compatibility());
        self.hot_swap_bundle_with_compatibility_floor(
            patch.target.bundle(),
            patch.target_artifact_identity(),
            compatibility_floor,
        )
    }

    /// Builds an inert restart candidate from the same target and session options.
    pub fn prepare_patch_restart(
        &self,
        patch: &PreparedBundlePatch,
    ) -> Result<PreparedBundlePatchRestart, BundleHotSwapError> {
        patch.validate_base(self)?;
        let session = Self::from_decoded_awfb(patch.target_artifact(), self.options.clone())?;
        Ok(PreparedBundlePatchRestart {
            base_generation: patch.base_generation.clone(),
            session,
        })
    }

    pub fn inspect_hot_swap_patch_bytes(
        &self,
        bytes: &[u8],
    ) -> Result<BundlePatchReadinessReport, BundleHotSwapError> {
        let artifact = decode_patch_bundle(bytes).map_err(BundleHotSwapError::DecodePatch)?;
        self.inspect_hot_swap_patch_artifact(&artifact)
    }

    pub fn hot_swap_patch_bytes(
        &mut self,
        base_awfb_bytes: &[u8],
        patch_awfb_bytes: &[u8],
    ) -> Result<BundleHotSwapReport, BundleHotSwapError> {
        let patch = self.prepare_hot_swap_patch_bytes(base_awfb_bytes, patch_awfb_bytes)?;
        self.hot_swap_prepared_patch(&patch)
    }

    pub fn inspect_hot_swap_patch_artifact(
        &self,
        artifact: &BundlePatchArtifact,
    ) -> Result<BundlePatchReadinessReport, BundleHotSwapError> {
        artifact
            .validate()
            .map_err(BundleHotSwapError::InvalidPatch)?;
        let active_container_identity = self
            .active_generation()
            .artifact_identity
            .awfb_container()
            .ok_or(BundleHotSwapError::MissingActiveContainerIdentity)?;
        if artifact.manifest.base_artifact != active_container_identity {
            return Err(BundleHotSwapError::WrongPatchBaseArtifact {
                active: Box::new(active_container_identity),
                expected: Box::new(artifact.manifest.base_artifact),
            });
        }
        artifact
            .plan
            .validate_base(active_container_identity.content_root)
            .map_err(BundleHotSwapError::WrongPatchBase)?;
        let readiness = if artifact.plan.is_empty()
            && artifact.manifest.target_artifact == active_container_identity
        {
            BundlePatchReadiness::Noop
        } else {
            BundlePatchReadiness::TargetBundleRequired {
                operations: artifact.plan.operations.len(),
            }
        };
        Ok(BundlePatchReadinessReport {
            base_generation: self.active_generation().id,
            base_content_root: artifact.plan.base_content_root,
            target_content_root: artifact.plan.target_content_root,
            declared_compatibility: artifact.manifest.compatibility,
            readiness,
        })
    }
}

fn preserve_runtime_text_control_values(
    current: &[ViewRuntimeTextControl],
    next: &mut [ViewRuntimeTextControl],
) {
    for next_control in next.iter_mut() {
        if let Some(current_control) = current.iter().find(|current_control| {
            same_runtime_text_control_identity(current_control, next_control)
        }) {
            next_control.value.clone_from(&current_control.value);
            next_control.selection = current_control.selection;
        }
    }
}

fn same_runtime_text_control_identity(
    left: &ViewRuntimeTextControl,
    right: &ViewRuntimeTextControl,
) -> bool {
    left.public_id == right.public_id
        && left.target == right.target
        && left.session == right.session
}

#[cfg(test)]
mod tests {
    use super::preserve_runtime_text_control_values;
    use crate::session::ViewRuntimeTextControl;
    use arcweft_bundle::resource_codec::view::{
        CompositionOnBlurPolicy, TextAssistPolicy, TextCapitalization, ViewInputKind,
        ViewRuntimeControlVisualStyle, ViewRuntimeTextControlBounds,
        ViewRuntimeTextControlHandlers, ViewRuntimeTextControlOptions, ViewSecureInputPolicy,
        ViewTextSelectionPolicy, ViewTextShortcutPolicy, ViewTextTabPolicy,
        ViewTextVerticalNavigationPolicy,
    };
    use arcweft_presentation::text_input::{EnterKeyHint, TextInputPurpose};

    fn runtime_control(target: &str, session: u64, value: &str) -> ViewRuntimeTextControl {
        ViewRuntimeTextControl {
            public_id: target.to_owned(),
            target: target.to_owned(),
            view: None,
            containing_scroll_region: None,
            session,
            value: value.to_owned(),
            selection: super::super::ViewRuntimeTextSelection::collapsed_at_end(value),
            options: ViewRuntimeTextControlOptions {
                purpose: TextInputPurpose::Text,
                autocorrect: TextAssistPolicy::PlatformDefault,
                spellcheck: TextAssistPolicy::PlatformDefault,
                capitalization: TextCapitalization::None,
                enter_key: EnterKeyHint::Default,
                multiline: false,
                selection_policy: ViewTextSelectionPolicy::Enabled,
                shortcut_policy: ViewTextShortcutPolicy::Enabled,
                tab_policy: ViewTextTabPolicy::FocusNavigation,
                vertical_navigation_policy: ViewTextVerticalNavigationPolicy::LogicalLine,
                secure_policy: ViewSecureInputPolicy::Plain,
                composition_on_blur: CompositionOnBlurPolicy::Commit,
            },
            kind: ViewInputKind::TextField,
            bounds: ViewRuntimeTextControlBounds::from_px(0, 0, 100, 24),
            label: None,
            placeholder: None,
            handlers: ViewRuntimeTextControlHandlers::default(),
            style: ViewRuntimeControlVisualStyle::default(),
        }
    }

    #[test]
    fn hot_swap_preserves_matching_runtime_text_value_and_drops_removed_controls() {
        let current = vec![runtime_control("field.name", 7, "edited")];
        let mut next = vec![runtime_control("field.name", 7, "default")];
        preserve_runtime_text_control_values(&current, &mut next);
        assert_eq!(next[0].value, "edited");

        let mut incompatible = vec![runtime_control("field.other", 8, "default")];
        preserve_runtime_text_control_values(&current, &mut incompatible);
        assert_eq!(incompatible[0].value, "default");
    }
}
