use crate::dialogue::{
    BundlePresentationTransition, DialogueAdvanceTarget, DialoguePresentationOperation,
    DialoguePresentationStore, DialoguePresentationStoreError,
};
use crate::fx_runtime::{BundleFxRuntimeError, BundleFxRuntimeSnapshot};
use crate::presentation_handles::{
    PresentationHandleDiagnostic, PresentationHandleRecord, filter_presentation_action_buttons,
    filter_presentation_focus_groups, filter_presentation_focus_navigation,
    filter_presentation_text_inputs, hidden_focus_diagnostics,
};
use crate::presentation_projection::PresentationProjection;
pub use crate::presentation_projection::PresentationProjectionError;
use crate::view_projection::ProjectedViewResources;
use crate::view_runtime::BundleViewFrame;
use arcweft_bundle::resource_codec::{
    ViewRuntimeActionButton, ViewRuntimeFocusGroup, ViewRuntimeFocusNavigation,
    ViewRuntimeTextControl,
};
use arcweft_character::presentation_name::{
    AcceptedCharacterPresentationCatalog, CharacterNameResolutionLocales,
};
use arcweft_core::engine::FlowFiberStatus;
use arcweft_core::plan::{
    FlowEvent, RuntimeDialogueContentApplicationKey, RuntimeDialogueContentSlot,
    RuntimeDialogueValueBinding,
};
use arcweft_core::presentation::RuntimePresentationFrame;
use arcweft_core::value::{
    RuntimeCharacterDialogueProducerId, RuntimeDialogueContentValue, RuntimeOpaqueValue,
    RuntimeValue,
};
use arcweft_dialogue::character_presentation::CharacterPresentationTargetEvidence;
use arcweft_dialogue::{
    CharacterDialogueRolePayloadCodec, CharacterDialogueRuntimeSchema, CharacterDialogueType,
};
use arcweft_id::{DeclarationIdentityFamily, LocaleTag};
use arcweft_interaction_model::presentation::PresentationImage;
use arcweft_layout::ScalePolicy;
use arcweft_manifest_model::ProjectLocaleSpec;
use arcweft_presentation::fx::FxDiagnostic;
use arcweft_render_text::{RuntimeLineContext, resolve_materialized_frame};
use arcweft_text_model::{
    CharacterDialoguePresentationConfig, DialogueContentCatalog, DialogueContentFragmentTemplate,
    DialogueContentSpec, DialoguePresentationCharacter,
    project_character_dialogue_rich_text_properties,
};
use arcweft_view::{ViewStyleProgram, ViewStyleSheetId};
use core::fmt;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use arcweft_interaction_model::choice::PresentedChoiceOption as BundleChoice;

/// Runtime-selected player viewport fit.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BundleViewportFit {
    pub design_width: u32,
    pub design_height: u32,
    pub scale_policy: ScalePolicy,
}

/// Display frames and non-fatal display diagnostics resolved from one VM step.
#[derive(Debug, Default, PartialEq)]
pub struct DisplayResolution {
    pub dialogue_operations: Vec<DialoguePresentationOperation>,
    pub diagnostics: Vec<DisplayResolutionError>,
}

/// Failure of a specific stage of dialogue presentation.
#[derive(Debug, Error, PartialEq)]
pub enum DisplayResolutionError {
    #[error(transparent)]
    Context(#[from] DialogueRuntimeContextError),
    #[error("dialogue line {line:?} references missing content template {template}")]
    MissingTemplate {
        line: arcweft_core::plan::RuntimeLineId,
        template: arcweft_core::runtime_id::RuntimeDialogueContentTemplateId,
    },
    #[error("dialogue line {line:?} has a stale content template identity")]
    StaleTemplate {
        line: arcweft_core::plan::RuntimeLineId,
    },
    #[error(transparent)]
    Content(#[from] arcweft_core::value::RuntimeDialogueContentValueError),
    #[error(transparent)]
    Catalog(#[from] arcweft_text_model::DialogueContentFragmentCatalogError),
    #[error(transparent)]
    Materialize(#[from] arcweft_text_model::DialogueContentMaterializationError),
    #[error(transparent)]
    Frame(#[from] arcweft_render_text::LineDisplayError),
}

/// Checked dynamic presentation context for one static dialogue-content row.
///
/// The static bundle catalog deliberately cannot manufacture character or
/// `CharacterDialogue` values. Runtime integrations provide this boundary
/// only after validating the exact value selected for the emitted line.
pub trait DialogueRuntimeContextProvider {
    fn context_for(
        &self,
        content: &DialogueContentSpec,
        target: &RuntimeOpaqueValue,
        values: &[RuntimeDialogueValueBinding],
    ) -> Result<RuntimeLineContext, DialogueRuntimeContextError>;
}

/// Runtime view over one accepted Character catalog generation and locale.
pub(crate) struct CatalogDialogueRuntimeContextProvider<'a> {
    catalog: &'a AcceptedCharacterPresentationCatalog,
    display_names: Option<&'a AcceptedCharacterPresentationCatalog>,
    active_locale: &'a LocaleTag,
    project_locale: &'a ProjectLocaleSpec,
    schema: Option<&'a CharacterDialogueRuntimeSchema>,
    style_program: Option<&'a ViewStyleProgram>,
}

impl<'a> CatalogDialogueRuntimeContextProvider<'a> {
    #[must_use]
    pub(crate) const fn new(
        catalog: &'a AcceptedCharacterPresentationCatalog,
        active_locale: &'a LocaleTag,
        project_locale: &'a ProjectLocaleSpec,
        schema: Option<&'a CharacterDialogueRuntimeSchema>,
        style_program: Option<&'a ViewStyleProgram>,
    ) -> Self {
        Self {
            catalog,
            display_names: Some(catalog),
            active_locale,
            project_locale,
            schema,
            style_program,
        }
    }

    /// Names are projected by the installed presentation. The issuing
    /// executable still authenticates the content, target and line style.
    pub(crate) const fn with_display_names(
        mut self,
        catalog: Option<&'a AcceptedCharacterPresentationCatalog>,
        locale: &'a ProjectLocaleSpec,
    ) -> Self {
        self.display_names = catalog;
        self.project_locale = locale;
        self
    }
}

impl DialogueRuntimeContextProvider for CatalogDialogueRuntimeContextProvider<'_> {
    fn context_for(
        &self,
        content: &DialogueContentSpec,
        target: &RuntimeOpaqueValue,
        values: &[RuntimeDialogueValueBinding],
    ) -> Result<RuntimeLineContext, DialogueRuntimeContextError> {
        let generation = self.catalog.generation();
        if content.character().semantic_digest() != generation.semantic_digest() {
            return Err(DialogueRuntimeContextError::Rejected {
                line: content.line().clone(),
                reason: "Character presentation plan is stale for the active catalog generation"
                    .to_owned(),
            });
        }
        let reject = |reason: String| DialogueRuntimeContextError::Rejected {
            line: content.line().clone(),
            reason,
        };
        let admitted = self.schema.map(|schema| {
            schema
                .admit(
                    schema.program_owner(),
                    &RuntimeValue::Opaque(target.clone()),
                    target.semantic_identity(),
                )
                .map_err(|error| reject(error.to_string()))
        });
        let admitted = admitted.transpose()?;
        let character = match content.character().target() {
            CharacterPresentationTargetEvidence::Exact(character) => {
                let matches = match admitted.as_ref() {
                    Some(value) => value.dialogue().character() == character,
                    None => {
                        target.producer() == &RuntimeCharacterDialogueProducerId::get()
                            && target.semantic_identity()
                                == CharacterDialogueType::exact(character.clone())
                                    .runtime_semantic_identity()
                    }
                };
                if !matches {
                    return Err(DialogueRuntimeContextError::CharacterMismatch {
                        line: content.line().clone(),
                        expected: character.clone(),
                        actual: admitted
                            .as_ref()
                            .map(|value| value.dialogue().character().clone()),
                    });
                }
                character
            }
            CharacterPresentationTargetEvidence::RuntimeCharacterDialogue { generation } => {
                let Some(schema) = self.schema else {
                    return Err(DialogueRuntimeContextError::Unavailable {
                        line: content.line().clone(),
                    });
                };
                if schema.generation_digest() != *generation {
                    return Err(DialogueRuntimeContextError::GenerationMismatch {
                        line: content.line().clone(),
                        expected: *generation,
                        actual: schema.generation_digest(),
                    });
                }
                admitted
                    .as_ref()
                    .expect("schema admission completed above")
                    .dialogue()
                    .character()
            }
        };
        let names = self.display_names.ok_or_else(|| {
            reject("Character display names are unavailable in the installed presentation".into())
        })?;
        let resolved = names
            .data()
            .resolve(
                character,
                CharacterNameResolutionLocales::new(
                    self.active_locale,
                    self.project_locale.source(),
                    self.project_locale.fallback(),
                ),
            )
            .map_err(|source| DialogueRuntimeContextError::DisplayName {
                line: content.line().clone(),
                source: Box::new(source),
            })?;
        let presentation = content.presentation();
        let (effective, base_styles) = if let (Some(schema), Some(value)) =
            (self.schema, admitted.as_ref())
        {
            let config = value.dialogue().config();
            let style_sheet = match config.style().typed().value() {
                RuntimeValue::EntityRef(reference)
                    if reference.project_family() == Some(DeclarationIdentityFamily::Style) =>
                {
                    let label = reference
                        .project_label(DeclarationIdentityFamily::Style)
                        .ok_or_else(|| {
                            reject("Style reference has another entity family".to_owned())
                        })?;
                    let sheet = ViewStyleSheetId::parse_public(label.to_owned())
                        .map_err(|error| reject(error.to_string()))?;
                    if self
                        .style_program
                        .is_none_or(|program| program.sheet(&sheet).is_none())
                    {
                        return Err(reject(format!(
                            "selected Style sheet `{sheet:?}` is absent from the accepted View product"
                        )));
                    }
                    Some(sheet)
                }
                RuntimeValue::Opaque(style) => {
                    let properties = CharacterDialogueRolePayloadCodec::RichTextProperties
                        .decode_properties(style.payload())
                        .map_err(|error| reject(error.to_string()))?;
                    if !properties.is_empty() {
                        return Err(reject(
                            "structured CharacterDialogue Style cannot select a View sheet"
                                .to_owned(),
                        ));
                    }
                    None
                }
                _ => {
                    return Err(reject(
                        "admitted Style role has no supported presentation value".to_owned(),
                    ));
                }
            };
            let RuntimeValue::Opaque(rich_text) = config.rich_text().typed().value() else {
                return Err(reject(
                    "admitted RichText role has no opaque payload".to_owned(),
                ));
            };
            let properties = CharacterDialogueRolePayloadCodec::RichTextProperties
                .decode_properties(rich_text.payload())
                .map_err(|error| reject(error.to_string()))?;
            let styles = project_character_dialogue_rich_text_properties(&properties)
                .map_err(|error| reject(error.to_string()))?;
            (
                CharacterDialoguePresentationConfig::from_admitted(schema, value, style_sheet)
                    .map_err(|error| reject(error.to_string()))?,
                styles,
            )
        } else {
            (
                CharacterDialoguePresentationConfig::standalone(
                    presentation.view().clone(),
                    presentation.inline_failure().clone(),
                ),
                Vec::new(),
            )
        };
        Ok(RuntimeLineContext::new(
            values.to_vec(),
            DialoguePresentationCharacter {
                id: character.clone(),
                display_name: resolved.value().to_owned(),
            },
            effective,
            base_styles,
        ))
    }
}

/// Failure to obtain one checked dynamic dialogue presentation context.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum DialogueRuntimeContextError {
    #[error(
        "runtime CharacterDialogue generation differs from the checked target on line {line:?}"
    )]
    GenerationMismatch {
        line: arcweft_core::plan::RuntimeLineId,
        expected: arcweft_core::entry::RuntimeValueDigest,
        actual: arcweft_core::entry::RuntimeValueDigest,
    },
    #[error("dialogue target does not match Character {expected} on line {line:?}")]
    CharacterMismatch {
        line: arcweft_core::plan::RuntimeLineId,
        expected: arcweft_character::id::CharacterId,
        actual: Option<arcweft_character::id::CharacterId>,
    },
    #[error("cannot resolve Character display name on line {line:?}: {source}")]
    DisplayName {
        line: arcweft_core::plan::RuntimeLineId,
        #[source]
        source: Box<arcweft_character::presentation_name::CharacterDisplayNameLookupError>,
    },
    #[error("checked runtime CharacterDialogue context is unavailable for line {line:?}")]
    Unavailable {
        line: arcweft_core::plan::RuntimeLineId,
    },
    #[error("checked runtime CharacterDialogue context was rejected for line {line:?}: {reason}")]
    Rejected {
        line: arcweft_core::plan::RuntimeLineId,
        reason: String,
    },
}

/// Failure to atomically apply one presentation update.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum BundlePresentationUpdateError {
    #[error(transparent)]
    Dialogue(#[from] DialoguePresentationStoreError),
    #[error(transparent)]
    Projection(#[from] PresentationProjectionError),
}

/// Current portable presentation state consumed by renderer adapters.
///
/// This value is a diagnostic/render input model, not a DOM instruction set.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[serde(bound(
    serialize = "F: Serialize + PartialEq",
    deserialize = "F: Deserialize<'de>"
))]
pub struct BundlePresentationSnapshot<F = arcweft_text_model::LineDisplayFrame> {
    pub revision: u64,
    pub dialogue: DialoguePresentationStore<F>,
    pub choices: Vec<BundleChoice>,
    pub images: Vec<PresentationImage>,
    #[serde(
        default,
        skip_serializing_if = "crate::line_stage::BundleLineStage::is_empty"
    )]
    pub line_stage: crate::line_stage::BundleLineStage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presentation_handles: Vec<PresentationHandleRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport_fit: Option<BundleViewportFit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_inputs: Vec<ViewRuntimeTextControl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_buttons: Vec<ViewRuntimeActionButton>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub focus_groups: Vec<ViewRuntimeFocusGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub focus_navigation: Vec<ViewRuntimeFocusNavigation>,
    /// Mount-scoped executable View output for this presentation revision.
    #[serde(default, skip_serializing_if = "is_default")]
    pub view: BundleViewFrame<F>,
    /// Activation-relative logical clock and complete live Fx save state.
    pub fx: BundleFxRuntimeSnapshot,
    /// Typed failures consumed unchanged by native, Web, headless, and Agent observers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fx_diagnostics: Vec<FxDiagnostic>,
}

impl<F> Default for BundlePresentationSnapshot<F> {
    fn default() -> Self {
        Self {
            revision: 0,
            dialogue: DialoguePresentationStore::default(),
            choices: Vec::new(),
            images: Vec::new(),
            line_stage: crate::line_stage::BundleLineStage::default(),
            presentation_handles: Vec::new(),
            viewport_fit: None,
            text_inputs: Vec::new(),
            action_buttons: Vec::new(),
            focus_groups: Vec::new(),
            focus_navigation: Vec::new(),
            view: BundleViewFrame::default(),
            fx: BundleFxRuntimeSnapshot::default(),
            fx_diagnostics: Vec::new(),
        }
    }
}

impl<F> BundlePresentationSnapshot<F> {
    /// Visits every retained frame once through the owning presentation grammar.
    pub(crate) fn try_visit_frames<E>(
        &self,
        mut visit: impl FnMut(&F) -> Result<(), E>,
    ) -> Result<(), E> {
        for dialogue in self.dialogue.iter() {
            for entry in dialogue.entries() {
                visit(entry.frame())?;
            }
        }
        for mount in &self.view.mounts {
            for text in &mount.text {
                match &text.value {
                    crate::view_runtime::BundleViewTextValue::CharacterDisplayName { frame }
                    | crate::view_runtime::BundleViewTextValue::DisplayFrame { frame, .. } => {
                        visit(frame)?;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub(crate) fn try_map_frames<T, E>(
        self,
        mut map: impl FnMut(F) -> Result<T, E>,
    ) -> Result<BundlePresentationSnapshot<T>, E> {
        Ok(BundlePresentationSnapshot {
            revision: self.revision,
            dialogue: self.dialogue.try_map_frames(&mut map)?,
            choices: self.choices,
            images: self.images,
            line_stage: self.line_stage,
            presentation_handles: self.presentation_handles,
            viewport_fit: self.viewport_fit,
            text_inputs: self.text_inputs,
            action_buttons: self.action_buttons,
            focus_groups: self.focus_groups,
            focus_navigation: self.focus_navigation,
            view: self.view.try_map_frames(&mut map)?,
            fx: self.fx,
            fx_diagnostics: self.fx_diagnostics,
        })
    }
}

/// Runtime resources that affect portable presentation state.
#[derive(Clone, Copy)]
pub(crate) struct BundlePresentationResources<'a> {
    pub(crate) text_inputs: &'a [ViewRuntimeTextControl],
    pub(crate) action_buttons: &'a [ViewRuntimeActionButton],
    pub(crate) focus_groups: &'a [ViewRuntimeFocusGroup],
    pub(crate) focus_navigation: &'a [ViewRuntimeFocusNavigation],
}

/// Resolves dialogue flow events into host-renderable, Sans I/O display frames.
pub fn resolve_display_frames(
    catalog: &DialogueContentCatalog,
    events: &[FlowEvent],
    context_provider: Option<&dyn DialogueRuntimeContextProvider>,
) -> DisplayResolution {
    let mut resolution = DisplayResolution::default();
    for event in events {
        match event {
            FlowEvent::DialogueAbandoned { activation } => {
                resolution
                    .dialogue_operations
                    .push(DialoguePresentationOperation::Abandon {
                        activation: *activation,
                    });
            }
            FlowEvent::DialogueLine {
                activation,
                line,
                template,
                target,
                values,
            } => {
                let Some(spec) = catalog.find(&RuntimeDialogueContentApplicationKey::new(
                    line.clone(),
                    *template,
                )) else {
                    continue;
                };
                match resolve_dialogue_line(
                    catalog,
                    context_provider,
                    spec,
                    activation.artifact(),
                    target,
                    values,
                ) {
                    Ok(frame) => resolution
                        .dialogue_operations
                        .push(DialoguePresentationOperation::append(*activation, frame)),
                    Err(error) => resolution.diagnostics.push(error),
                }
            }
            _ => {}
        }
    }
    resolution
}

fn resolve_dialogue_line(
    catalog: &DialogueContentCatalog,
    provider: Option<&dyn DialogueRuntimeContextProvider>,
    spec: &DialogueContentSpec,
    artifact: arcweft_core::effect::RuntimeArtifactFingerprint,
    target: &RuntimeOpaqueValue,
    values: &[RuntimeDialogueValueBinding],
) -> Result<arcweft_text_model::LineDisplayFrame, DisplayResolutionError> {
    let provider = provider.ok_or_else(|| DialogueRuntimeContextError::Unavailable {
        line: spec.line().clone(),
    })?;
    let template = catalog.find_template(spec.template_id()).ok_or_else(|| {
        DisplayResolutionError::MissingTemplate {
            line: spec.line().clone(),
            template: spec.template_id(),
        }
    })?;
    let content = build_dialogue_content_value(spec, template, artifact, values)?;
    let display_context = provider.context_for(spec, target, values)?;
    let fragments = catalog.fragment_catalog(artifact)?;
    let materialized = arcweft_text_model::DialogueContentMaterializer::new(&fragments)
        .materialize_with_policy(&content, display_context.inline_failure_policy())?;
    let display_context = display_context.with_materialized_bindings(materialized.bindings());
    Ok(resolve_materialized_frame(
        spec,
        &materialized,
        &content,
        &display_context,
    )?)
}

fn build_dialogue_content_value(
    spec: &DialogueContentSpec,
    template: &DialogueContentFragmentTemplate,
    artifact: arcweft_core::effect::RuntimeArtifactFingerprint,
    values: &[RuntimeDialogueValueBinding],
) -> Result<RuntimeDialogueContentValue, DisplayResolutionError> {
    if spec.template_id() != template.id() || spec.template_digest() != template.digest() {
        return Err(DisplayResolutionError::StaleTemplate {
            line: spec.line().clone(),
        });
    }
    let slots = template
        .slots()
        .iter()
        .map(|slot| RuntimeDialogueContentSlot::new(slot.slot(), slot.role(), slot.semantic_type()))
        .collect::<Vec<_>>();
    RuntimeDialogueContentValue::try_from_evaluated_bindings_parts(
        artifact,
        spec.template_id(),
        spec.template_digest(),
        &slots,
        values,
    )
    .map_err(DisplayResolutionError::Content)
}

impl BundlePresentationSnapshot {
    /// Character actors currently published by the retained stage host.
    pub fn line_stage_actors(&self) -> &[crate::line_stage::BundleLineStageActor] {
        self.line_stage.actors()
    }
    /// Uses the same frame admission as the inert wire producer before copying
    /// presentation state or accepting a direct live snapshot candidate.
    pub(crate) fn validate_runtime_context(
        &self,
        owner: &arcweft_core::task::RuntimeProgramOwner,
        schema: Option<&arcweft_dialogue::CharacterDialogueRuntimeSchema>,
    ) -> Result<(), String> {
        let mut admission = arcweft_core::value::RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
        );
        self.admit_retained(&mut admission, schema)
    }

    pub(crate) fn admit_retained(
        &self,
        admission: &mut arcweft_core::value::RuntimeRetainedValueAdmission,
        schema: Option<&arcweft_dialogue::CharacterDialogueRuntimeSchema>,
    ) -> Result<(), String> {
        self.try_visit_frames(|frame| frame.admit_retained_metadata(admission))?;
        self.try_visit_frames(|frame| {
            if schema.is_some() && frame.effective.admitted().is_none() {
                return Err(
                    "session display frame has no generation-admitted CharacterDialogue".to_owned(),
                );
            }
            frame.admit_retained_values(admission, schema)
        })
    }

    pub(crate) fn advance_fx_clock(&mut self, milliseconds: u64) {
        match self.fx.advance_millis(milliseconds) {
            Ok(()) => {
                self.fx_diagnostics.clear();
                self.revision = self.revision.saturating_add(1);
            }
            Err(error) => self.record_fx_error(&error),
        }
    }

    pub(crate) fn record_fx_error(&mut self, error: &BundleFxRuntimeError) {
        let diagnostic = error.diagnostic();
        if self.fx_diagnostics.as_slice() != std::slice::from_ref(&diagnostic) {
            self.fx_diagnostics = vec![diagnostic];
            self.revision = self.revision.saturating_add(1);
        }
    }

    pub(crate) fn update(
        &mut self,
        resolution: &DisplayResolution,
        status: &FlowFiberStatus,
        frame: RuntimePresentationFrame<'_>,
        resources: BundlePresentationResources<'_>,
    ) -> Result<Vec<PresentationHandleDiagnostic>, BundlePresentationUpdateError> {
        let mut next_dialogue = self.dialogue.clone();
        next_dialogue.apply_operations(&resolution.dialogue_operations)?;
        next_dialogue.synchronize_waiting_activation(waiting_dialogue_activation(status))?;
        let next_choices = choices_from_status(status);
        let projection = PresentationProjection::try_new(
            frame,
            arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
        )?;
        let next_presentation_handles = projection.handles;
        let next_images = projection.images;
        let next_viewport_fit = projection.viewport_fit;
        let mut handle_diagnostics = Vec::new();
        let next_text_inputs = filter_presentation_text_inputs(
            resources.text_inputs.to_vec(),
            &next_presentation_handles,
        );
        let next_action_buttons = filter_presentation_action_buttons(
            resources.action_buttons.to_vec(),
            &next_presentation_handles,
        );
        let next_focus_groups = filter_presentation_focus_groups(
            resources.focus_groups.to_vec(),
            &next_presentation_handles,
        );
        let raw_focus_navigation = resources.focus_navigation.to_vec();
        handle_diagnostics.extend(hidden_focus_diagnostics(
            &next_presentation_handles,
            &raw_focus_navigation,
        ));
        let next_focus_navigation =
            filter_presentation_focus_navigation(raw_focus_navigation, &next_presentation_handles);
        if self.dialogue != next_dialogue
            || self.choices != next_choices
            || self.images != next_images
            || self.presentation_handles != next_presentation_handles
            || self.viewport_fit != next_viewport_fit
            || self.text_inputs != next_text_inputs
            || self.action_buttons != next_action_buttons
            || self.focus_groups != next_focus_groups
            || self.focus_navigation != next_focus_navigation
        {
            self.revision = self.revision.saturating_add(1);
            self.dialogue = next_dialogue;
            self.choices = next_choices;
            self.images = next_images;
            self.presentation_handles = next_presentation_handles;
            self.viewport_fit = next_viewport_fit;
            self.text_inputs = next_text_inputs;
            self.action_buttons = next_action_buttons;
            self.focus_groups = next_focus_groups;
            self.focus_navigation = next_focus_navigation;
        }
        Ok(handle_diagnostics)
    }

    pub(crate) fn replace_view_frame(&mut self, view: BundleViewFrame) {
        if self.view != view {
            self.revision = self.revision.saturating_add(1);
            self.view = view;
        }
    }

    pub(crate) fn replace_view_resources(&mut self, resources: ProjectedViewResources) {
        if self.images != resources.images
            || self.text_inputs != resources.text_inputs
            || self.action_buttons != resources.action_buttons
            || self.focus_groups != resources.focus_groups
            || self.focus_navigation != resources.focus_navigation
        {
            self.revision = self.revision.saturating_add(1);
            self.images = resources.images;
            self.text_inputs = resources.text_inputs;
            self.action_buttons = resources.action_buttons;
            self.focus_groups = resources.focus_groups;
            self.focus_navigation = resources.focus_navigation;
        }
    }

    pub(crate) fn advance_dialogue(
        &mut self,
        target: DialogueAdvanceTarget,
        catalog: &DialogueContentCatalog,
    ) -> (
        BundlePresentationTransition,
        Option<arcweft_core::runtime_id::DialogueActivationId>,
    ) {
        let result = self.dialogue.advance_dialogue(target, catalog);
        if matches!(
            result.0,
            BundlePresentationTransition::RuntimeLineAdvanceQueued { .. }
                | BundlePresentationTransition::StageAdvanced { .. }
        ) {
            self.revision = self.revision.saturating_add(1);
        }
        result
    }
}

impl<F: Clone> BundlePresentationSnapshot<F> {
    #[must_use]
    pub fn redacted_for_observation(&self) -> Self {
        Self {
            text_inputs: self
                .text_inputs
                .iter()
                .map(ViewRuntimeTextControl::redacted_for_observation)
                .collect(),
            view: self.view.redacted_for_observation(),
            ..self.clone()
        }
    }
}

fn waiting_dialogue_activation(
    status: &FlowFiberStatus,
) -> Option<&arcweft_core::runtime_id::DialogueActivationId> {
    match status {
        FlowFiberStatus::Dialogue(status) => status.waiting_presentation_activation(),
        _ => None,
    }
}

impl<F: fmt::Debug + Clone> fmt::Debug for BundlePresentationSnapshot<F> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BundlePresentationSnapshot")
            .field("revision", &self.revision)
            .field("dialogue", &self.dialogue)
            .field("choices", &self.choices)
            .field("images", &self.images)
            .field("presentation_handles", &self.presentation_handles)
            .field("viewport_fit", &self.viewport_fit)
            .field("text_inputs", &self.redacted_for_observation().text_inputs)
            .field("action_buttons", &self.action_buttons)
            .field("focus_groups", &self.focus_groups)
            .field("focus_navigation", &self.focus_navigation)
            .field("view", &self.view.redacted_for_observation())
            .field("fx", &self.fx)
            .field("fx_diagnostics", &self.fx_diagnostics)
            .finish()
    }
}

impl BundleViewportFit {
    pub const fn raw() -> Self {
        Self {
            design_width: 0,
            design_height: 0,
            scale_policy: ScalePolicy::Raw,
        }
    }

    pub const fn design(design_width: u32, design_height: u32, scale_policy: ScalePolicy) -> Self {
        Self {
            design_width,
            design_height,
            scale_policy,
        }
    }
}

fn choices_from_status(status: &FlowFiberStatus) -> Vec<BundleChoice> {
    let FlowFiberStatus::Choice(state) = status else {
        return Vec::new();
    };
    state.options().to_vec()
}

fn is_default<T>(value: &T) -> bool
where
    T: Default + PartialEq,
{
    value == &T::default()
}

#[cfg(test)]
mod tests;
