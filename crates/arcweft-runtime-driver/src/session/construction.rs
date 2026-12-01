//! Bundle product validation, runtime construction, and initial session assembly.

use super::{
    AcceptedCharacterPresentationCatalog, Arc, ArcweftBundle, ArcweftRuntimeExecutor, AwbcEntryId,
    AwbcProductStepBuildError, AwbcProgram, BTreeMap, BundleEntryStart, BundleEntryStartError,
    BundleKind, BundlePresentationSnapshot, BundleSession, BundleSessionArtifactIdentity,
    BundleSessionError, BundleSessionOptions, BundleViewRuntime, BundleViewRuntimeError,
    DialogueContentCatalog, EntryRuntimeId, FxDefinitions, GenerationBuildError, GenerationId,
    GenerationRuntimeImage, GenerationRuntimeTable, PresentationEnvironmentOverrides,
    ProgramGeneration, RootCommandHostCallCatalog, RuntimeTaskRegistry, SessionEnvironmentState,
    SwapSession, SystemPaletteSet, ViewProgramResource, ViewRuntimeActionButton,
    ViewRuntimeFocusGroup, ViewRuntimeFocusNavigation, ViewRuntimeTextControl,
    ViewVirtualizationRuntime,
};
use arcweft_bundle::BundleArtifact;
use arcweft_core::awbc::product_step::AwbcProductProgram;
use arcweft_core::value::RuntimeFormatContext;
use arcweft_id::LocaleTag;
use arcweft_interaction_model::presentation::PresentationImage;
use arcweft_manifest_model::ProjectLocaleSpec;

#[derive(Debug)]
pub(super) struct SessionRuntime {
    pub(super) source_label: String,
    pub(super) generation: GenerationId,
    pub(super) program: AwbcProductProgram,
    pub(super) entry: AwbcEntryId,
    pub(super) dialogue_content: Arc<DialogueContentCatalog>,
    pub(super) audio_graph: Option<Arc<arcweft_audio_core::AudioGraph>>,
    pub(super) character_dialogue_schema:
        Option<Arc<arcweft_dialogue::CharacterDialogueRuntimeSchema>>,
    pub(super) character_presentation: Option<AcceptedCharacterPresentationCatalog>,
    pub(super) project_locale: ProjectLocaleSpec,
    pub(super) active_locale: LocaleTag,
    pub(super) image_objects: Vec<PresentationImage>,
    pub(super) text_inputs: Vec<ViewRuntimeTextControl>,
    pub(super) action_buttons: Vec<ViewRuntimeActionButton>,
    pub(super) focus_groups: Vec<ViewRuntimeFocusGroup>,
    pub(super) focus_navigation: Vec<ViewRuntimeFocusNavigation>,
    pub(super) fx_definitions: FxDefinitions,
    pub(super) view_runtime: BundleViewRuntime,
    pub(super) view_theme_environment: PresentationEnvironmentOverrides,
    pub(super) view_style_palettes: SystemPaletteSet,
}

#[derive(Clone, Debug)]
struct SessionRuntimeResources {
    dialogue_content: Arc<DialogueContentCatalog>,
    audio_graph: Option<Arc<arcweft_audio_core::AudioGraph>>,
    character_dialogue_schema: Option<Arc<arcweft_dialogue::CharacterDialogueRuntimeSchema>>,
    character_presentation: Option<AcceptedCharacterPresentationCatalog>,
    project_locale: ProjectLocaleSpec,
    active_locale: LocaleTag,
    image_objects: Vec<PresentationImage>,
    text_inputs: Vec<ViewRuntimeTextControl>,
    action_buttons: Vec<ViewRuntimeActionButton>,
    focus_groups: Vec<ViewRuntimeFocusGroup>,
    focus_navigation: Vec<ViewRuntimeFocusNavigation>,
    fx_definitions: FxDefinitions,
    view_runtime: BundleViewRuntime,
    view_theme_environment: PresentationEnvironmentOverrides,
    view_style_palettes: SystemPaletteSet,
}

pub(super) struct SessionGenerationOwners {
    pub(super) presentation: Arc<ProgramGeneration>,
    pub(super) executable: Arc<ProgramGeneration>,
    pub(super) running: Option<Arc<ProgramGeneration>>,
    pub(super) next: u64,
}

impl BundleSession {
    /// Builds a portable AWBC session without materializing bundle files.
    pub fn new(
        bundle: &ArcweftBundle,
        options: BundleSessionOptions,
    ) -> Result<Self, BundleSessionError> {
        let identity = bundle.logical_identity().map_err(|error| {
            BundleSessionError::GenerationFingerprint {
                message: error.to_string(),
            }
        })?;
        let engine_resource_types = Arc::clone(&options.engine_resource_types);
        Self::new_with_artifact_identity(
            bundle,
            options,
            engine_resource_types,
            BundleSessionArtifactIdentity::LogicalBundle { identity },
        )
    }

    /// Starts a session from an encoded AWFB product.
    pub fn from_awfb_bytes(
        bytes: &[u8],
        options: BundleSessionOptions,
    ) -> Result<Self, BundleSessionError> {
        Self::from_awfb_bytes_with_bundle(bytes, options).map(|(session, _)| session)
    }

    /// Starts a session and returns the same decoded product for host resources.
    pub fn from_awfb_bytes_with_bundle(
        bytes: &[u8],
        options: BundleSessionOptions,
    ) -> Result<(Self, BundleArtifact), BundleSessionError> {
        let decoded =
            BundleArtifact::from_awfb(bytes, &options.engine_resource_types).map_err(|error| {
                BundleSessionError::DecodeBundle {
                    message: error.to_string(),
                }
            })?;
        let session = Self::from_decoded_awfb(&decoded, options)?;
        Ok((session, decoded))
    }

    // Callers decode the product with the same engine registry before starting
    // it, including when replay changes only the selected locale.
    pub(super) fn from_decoded_awfb(
        decoded: &BundleArtifact,
        options: BundleSessionOptions,
    ) -> Result<Self, BundleSessionError> {
        let engine_resource_types = Arc::clone(&options.engine_resource_types);
        Self::new_with_artifact_identity(
            decoded.bundle(),
            options,
            engine_resource_types,
            decoded.artifact_identity(),
        )
    }

    fn new_with_artifact_identity(
        bundle: &ArcweftBundle,
        options: BundleSessionOptions,
        engine_resource_types: Arc<arcweft_resource_model::registry::ResourceTypeRegistry>,
        active_artifact_identity: BundleSessionArtifactIdentity,
    ) -> Result<Self, BundleSessionError> {
        let generation = Arc::new(initial_generation(bundle, active_artifact_identity)?);
        let active_locale = options
            .active_locale
            .clone()
            .unwrap_or_else(|| bundle.manifest.locale.default_locale().clone());
        let runtime = build_session_runtime(bundle, &options, generation.id, active_locale)?;
        let executor = runtime.spawn_executor()?;
        let owners = SessionGenerationOwners {
            presentation: Arc::clone(&generation),
            executable: Arc::clone(&generation),
            running: Some(Arc::clone(&generation)),
            next: 1,
        };
        let runtime_images = GenerationRuntimeTable::new(GenerationRuntimeImage::new(
            Arc::clone(&generation),
            runtime,
        ));
        Ok(Self::assemble_runtime_images(
            bundle,
            options,
            engine_resource_types,
            SwapSession::new(generation),
            runtime_images,
            executor,
            owners,
        ))
    }

    pub(super) fn assemble_runtime_images(
        active_bundle: &ArcweftBundle,
        options: BundleSessionOptions,
        engine_resource_types: Arc<arcweft_resource_model::registry::ResourceTypeRegistry>,
        swap: SwapSession,
        runtime_images: GenerationRuntimeTable<SessionRuntime>,
        executor: ArcweftRuntimeExecutor,
        owners: SessionGenerationOwners,
    ) -> Self {
        let runtime = runtime_images
            .get(owners.presentation.id)
            .expect("the installed presentation has an admitted image")
            .runtime();
        let character_presentation = runtime.character_presentation.clone();
        let project_locale = runtime.project_locale.clone();
        let active_locale = runtime.active_locale.clone();
        let image_objects = runtime.image_objects.clone();
        let text_inputs = runtime.text_inputs.clone();
        let action_buttons = runtime.action_buttons.clone();
        let focus_groups = runtime.focus_groups.clone();
        let focus_navigation = runtime.focus_navigation.clone();
        let fx_definitions = runtime.fx_definitions.clone();
        let view_runtime = runtime.view_runtime.clone();
        let environment = SessionEnvironmentState::new(
            options.presentation_environment,
            runtime.view_theme_environment,
        );
        let view_style_palettes = runtime.view_style_palettes;
        let source_label = runtime.source_label.clone();
        let resource_types = active_bundle.resource_type_manifests().map_or_else(
            || Arc::clone(&engine_resource_types),
            |manifests| Arc::clone(manifests.registry()),
        );

        Self {
            source_label,
            executor,
            runtime_images,
            retained_asset_origins: Default::default(),
            character_presentation,
            project_locale,
            active_locale,
            image_objects,
            text_inputs,
            action_buttons,
            focus_groups,
            focus_navigation,
            fx_definitions,
            view_runtime,
            environment,
            view_style_palettes,
            engine_resource_types,
            resource_types,
            options,
            pending_input_events: Vec::new(),
            pending_dialogue_input_actions: Vec::new(),
            pending_presentation_inputs: Vec::new(),
            pending_text_control_write_backs: Vec::new(),
            pending_host_call_results: Vec::new(),
            pending_deferred_root_events: Vec::new(),
            pending_root_command_results: BTreeMap::new(),
            waiting_action_receive_calls: Vec::new(),
            presentation: BundlePresentationSnapshot::default(),
            view_virtualization: ViewVirtualizationRuntime::default(),
            next_step_index: 0,
            next_task_sequence: 0,
            next_dialogue_input_sequence: 0,
            swap,
            presentation_generation: owners.presentation,
            executable_generation: owners.executable,
            runtime_generation_pin: owners.running,
            task_generation_pins: BTreeMap::new(),
            pending_task_reensure: BTreeMap::new(),
            tasks: RuntimeTaskRegistry::default(),
            next_generation_id: owners.next,
        }
    }
}

fn initial_generation(
    bundle: &ArcweftBundle,
    artifact_identity: BundleSessionArtifactIdentity,
) -> Result<ProgramGeneration, BundleSessionError> {
    ProgramGeneration::from_bundle(GenerationId::new(0), artifact_identity, bundle).map_err(
        |error| match error {
            GenerationBuildError::UnsupportedBundleKind(kind) => {
                BundleSessionError::UnsupportedBundleKind(kind)
            }
            GenerationBuildError::ProductAwbcVerification { message } => {
                BundleSessionError::ProductAwbcVerification { message }
            }
            GenerationBuildError::EncodeFingerprint(error) => {
                BundleSessionError::GenerationFingerprint {
                    message: error.to_string(),
                }
            }
            GenerationBuildError::ProductAwbcIdentity { message }
            | GenerationBuildError::AdapterRequirementFingerprint { message } => {
                BundleSessionError::GenerationFingerprint { message }
            }
            GenerationBuildError::InvalidEntryKind { entry } => {
                BundleSessionError::ProductAwbcVerification {
                    message: format!("failed to decode executable entry kind for `{entry}`"),
                }
            }
            GenerationBuildError::BundleAssetBinding(error) => {
                BundleSessionError::GenerationFingerprint {
                    message: error.to_string(),
                }
            }
        },
    )
}

impl SessionRuntime {
    fn new(
        source_label: String,
        generation: GenerationId,
        program: AwbcProductProgram,
        entry: AwbcEntryId,
        resources: SessionRuntimeResources,
    ) -> Self {
        Self {
            source_label,
            generation,
            program,
            entry,
            dialogue_content: resources.dialogue_content,
            audio_graph: resources.audio_graph,
            character_dialogue_schema: resources.character_dialogue_schema,
            character_presentation: resources.character_presentation,
            project_locale: resources.project_locale,
            active_locale: resources.active_locale,
            image_objects: resources.image_objects,
            text_inputs: resources.text_inputs,
            action_buttons: resources.action_buttons,
            focus_groups: resources.focus_groups,
            focus_navigation: resources.focus_navigation,
            fx_definitions: resources.fx_definitions,
            view_runtime: resources.view_runtime,
            view_theme_environment: resources.view_theme_environment,
            view_style_palettes: resources.view_style_palettes,
        }
    }

    pub(super) fn spawn_executor(
        &self,
    ) -> Result<ArcweftRuntimeExecutor, AwbcProductStepBuildError> {
        self.spawn_executor_for_entry(self.entry)
    }

    pub(super) fn spawn_executor_for_entry(
        &self,
        entry: AwbcEntryId,
    ) -> Result<ArcweftRuntimeExecutor, AwbcProductStepBuildError> {
        let mut executor = ArcweftRuntimeExecutor::from_admitted_awbc_product(
            self.program.clone(),
            entry,
            self.generation,
        )?;
        executor.set_format_context(RuntimeFormatContext::new(self.active_locale.clone()));
        Ok(executor)
    }

    pub(super) fn start_entry(
        &self,
        start: BundleEntryStart,
        root_command_host_calls: &RootCommandHostCallCatalog,
    ) -> Result<Self, BundleEntryStartError> {
        let entry = match start {
            BundleEntryStart::SessionDefault => self.entry,
            BundleEntryStart::Entry(entry) => {
                ensure_start_awbc_entry_selects_flow(&self.program, entry)?;
                entry
            }
        };
        validate_root_command_host_call_catalog(&self.program, entry, root_command_host_calls)?;
        Ok(self.fresh_for_entry(entry))
    }

    pub(super) fn fresh_for_entry(&self, entry: AwbcEntryId) -> Self {
        Self::new(
            self.source_label.clone(),
            self.generation,
            self.program.clone(),
            entry,
            SessionRuntimeResources {
                dialogue_content: self.dialogue_content.clone(),
                audio_graph: self.audio_graph.clone(),
                character_dialogue_schema: self.character_dialogue_schema.clone(),
                character_presentation: self.character_presentation.clone(),
                project_locale: self.project_locale.clone(),
                active_locale: self.active_locale.clone(),
                image_objects: self.image_objects.clone(),
                text_inputs: self.text_inputs.clone(),
                action_buttons: self.action_buttons.clone(),
                focus_groups: self.focus_groups.clone(),
                focus_navigation: self.focus_navigation.clone(),
                fx_definitions: self.fx_definitions.clone(),
                view_runtime: self.view_runtime.fresh_for_entry(),
                view_theme_environment: self.view_theme_environment,
                view_style_palettes: self.view_style_palettes,
            },
        )
    }
}

pub(super) fn build_session_runtime(
    bundle: &ArcweftBundle,
    options: &BundleSessionOptions,
    generation: GenerationId,
    active_locale: LocaleTag,
) -> Result<SessionRuntime, BundleSessionError> {
    if bundle.bundle_kind != BundleKind::Game {
        return Err(BundleSessionError::UnsupportedBundleKind(
            bundle.bundle_kind,
        ));
    }

    let plain_text_context_proof =
        bundle
            .validate_dialogue_content_contract()
            .map_err(|error| BundleSessionError::DialogueContentContract {
                message: error.to_string(),
            })?;

    let program = bundle.product_awbc().program_lease();
    let entry = selected_awbc_entry(&program, bundle, options)?;
    ensure_session_awbc_entry_selects_flow(&program, entry)?;
    validate_root_command_host_call_catalog(&program, entry, &options.root_command_host_calls)?;
    let text_inputs = bundle.view_input.as_ref().map_or_else(Vec::new, |input| {
        input.runtime_text_controls(bundle.view_text.as_ref(), bundle.view_program.as_ref())
    });
    let action_buttons = bundle
        .view_program
        .as_ref()
        .map_or_else(
            || Ok(Vec::new()),
            |program| program.runtime_action_buttons(bundle.view_text.as_ref()),
        )
        .map_err(BundleViewRuntimeError::from)?;
    let focus_groups = bundle
        .view_program
        .as_ref()
        .map_or_else(Vec::new, ViewProgramResource::runtime_focus_groups);
    let focus_navigation = bundle
        .view_program
        .as_ref()
        .map_or_else(Vec::new, ViewProgramResource::runtime_focus_navigation);
    let view_product = arcweft_bundle::resource_codec::ValidatedViewProduct::try_from_borrowed(
        Some(&bundle.source_map),
        bundle.view_program.as_ref(),
        bundle.view_style.as_ref(),
        arcweft_bundle::resource_codec::ViewProductValidationLimits::default(),
    )
    .map_err(BundleViewRuntimeError::from)?;
    let program = view_product
        .admit_awbc_program(program)
        .map_err(BundleViewRuntimeError::from)?;
    let program = match plain_text_context_proof {
        Some(proof) => program.with_plain_text_context_template_proof(proof)?,
        None => program,
    };
    let view_runtime = BundleViewRuntime::try_new_with_admitted_program(
        view_product,
        bundle.view_text.clone(),
        arcweft_view::ViewRegistry::default(),
        program.clone(),
    )?;
    let character_dialogue_schema = bundle
        .admit_character_dialogue_runtime(arcweft_core::task::RuntimeProgramOwner::Awbc(
            program.program_arc(),
        ))
        .map_err(|error| BundleSessionError::CharacterDialogueGeneration {
            message: error.to_string(),
        })?;
    let view_theme = bundle.view_theme.clone().unwrap_or_default();
    let view_theme_environment = view_theme.environment_overrides();
    let view_style_palettes = view_theme.system_palette_set();
    let character_presentation = accepted_character_presentation(bundle)?;
    let view_runtime = if let Some(schema) = &character_dialogue_schema {
        view_runtime.with_character_dialogue_schema(Arc::clone(schema))?
    } else {
        view_runtime
    };
    let resources = SessionRuntimeResources {
        dialogue_content: Arc::new(bundle.dialogue_content.clone()),
        audio_graph: bundle.audio.clone().map(Arc::new),
        character_dialogue_schema,
        character_presentation,
        project_locale: bundle.manifest.locale.clone(),
        active_locale,
        image_objects: bundle.image_objects.clone(),
        text_inputs,
        action_buttons,
        focus_groups,
        focus_navigation,
        fx_definitions: bundle.fx_definitions.clone(),
        view_runtime,
        view_theme_environment,
        view_style_palettes,
    };
    Ok(SessionRuntime::new(
        bundle.source_display_name().to_owned(),
        generation,
        program,
        entry,
        resources,
    ))
}

fn accepted_character_presentation(
    bundle: &ArcweftBundle,
) -> Result<Option<AcceptedCharacterPresentationCatalog>, BundleSessionError> {
    let catalog = bundle
        .character_presentation
        .clone()
        .map(AcceptedCharacterPresentationCatalog::publish_initial)
        .transpose()
        .map_err(|error| BundleSessionError::CharacterPresentation {
            message: error.to_string(),
        })?;
    if bundle.dialogue_content.records().is_empty() != catalog.is_none() {
        return Err(BundleSessionError::CharacterPresentation {
            message:
                "dialogue content and accepted Character presentation catalog presence disagree"
                    .to_owned(),
        });
    }
    Ok(catalog)
}

fn validate_root_command_host_call_catalog(
    program: &AwbcProgram,
    entry: AwbcEntryId,
    catalog: &RootCommandHostCallCatalog,
) -> Result<(), crate::session::RootCommandHostCallCatalogError> {
    let (contracts, event_type) =
        program
            .entries
            .get(entry.index())
            .map_or((&[][..], None), |entry| match &entry.roles {
                arcweft_core::plan::RuntimeEntryRoles::Stateful(roles) => (
                    roles.command_policy.admitted.as_slice(),
                    Some(roles.event.semantic_identity),
                ),
                arcweft_core::plan::RuntimeEntryRoles::None
                | arcweft_core::plan::RuntimeEntryRoles::Agent(_) => (&[][..], None),
            });
    catalog.validate_for_program(program, contracts, event_type)
}

pub(super) fn selected_awbc_entry(
    program: &AwbcProgram,
    bundle: &ArcweftBundle,
    options: &BundleSessionOptions,
) -> Result<AwbcEntryId, BundleSessionError> {
    let Some(entry) = selected_entry(bundle, options)? else {
        return Err(BundleSessionError::MissingEntrySelection);
    };
    program
        .entries
        .iter()
        .enumerate()
        .find_map(|(index, candidate)| {
            (candidate.runtime_id == entry).then(|| {
                AwbcEntryId(
                    u32::try_from(index)
                        .expect("verified AWBC entry table indices fit the u32 wire contract"),
                )
            })
        })
        .ok_or(BundleSessionError::ProductAwbcEntry {
            entry: entry.public_label().into_string(),
        })
}

fn selected_entry(
    bundle: &ArcweftBundle,
    options: &BundleSessionOptions,
) -> Result<Option<EntryRuntimeId>, BundleSessionError> {
    if let Some(entry) = &options.entry {
        return Ok(Some(entry.clone()));
    }
    bundle
        .manifest
        .entry
        .as_deref()
        .map(|entry| {
            EntryRuntimeId::from_source_entity_body(entry).map_err(|error| {
                BundleSessionError::InvalidEntrySelection {
                    entry: entry.to_owned(),
                    message: error.to_string(),
                }
            })
        })
        .transpose()
}

fn ensure_session_awbc_entry_selects_flow(
    program: &AwbcProgram,
    entry: AwbcEntryId,
) -> Result<(), BundleSessionError> {
    if awbc_entry_selects_flow(program, entry) {
        Ok(())
    } else {
        Err(BundleSessionError::NonFlowEntry {
            entry: awbc_entry_label(program, entry),
        })
    }
}

fn ensure_start_awbc_entry_selects_flow(
    program: &AwbcProgram,
    entry: AwbcEntryId,
) -> Result<(), BundleEntryStartError> {
    if program.entries.get(entry.index()).is_none() {
        return Err(BundleEntryStartError::UnknownEntry { entry });
    }
    if awbc_entry_selects_flow(program, entry) {
        Ok(())
    } else {
        Err(BundleEntryStartError::NonFlowEntry { entry })
    }
}

fn awbc_entry_selects_flow(program: &AwbcProgram, entry: AwbcEntryId) -> bool {
    let Some(entry) = program.entries.get(entry.index()) else {
        return false;
    };
    let Some(function) = entry.target.function() else {
        return false;
    };
    program
        .functions
        .get(function.index())
        .is_some_and(|function| function.kind.is_flow())
}

fn awbc_entry_label(program: &AwbcProgram, entry: AwbcEntryId) -> String {
    program
        .entries
        .get(entry.index())
        .and_then(|entry| program.strings.get(entry.public_id.index()).cloned())
        .unwrap_or_else(|| format!("entry#{}", entry.0))
}
