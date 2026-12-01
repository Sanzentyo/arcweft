use std::sync::Arc;

use arcweft_audio_core::AudioGraph;
use arcweft_core::{
    pattern::RuntimeSemanticTypeId,
    plan::RuntimeDialogueContentApplicationKey,
    presentation::RuntimeVoiceStartTicket,
    pure::{RuntimeExternalCallBackend, RuntimeExternalCallContext},
    task::RuntimeProgramOwner,
    value::{
        RuntimeBundleAssetContext, RuntimeCallTarget, RuntimeEvalError, RuntimeOpaqueValue,
        RuntimeValue,
    },
};
use arcweft_dialogue::{
    CharacterDialogueRuntimeExternalCallBackend, CharacterDialogueRuntimeSchema,
    CharacterDialogueVoice,
};
use arcweft_id::{LocaleTag, VoiceResourceId};
use arcweft_interaction_model::dialogue::{
    CharacterDialogueOperation, CharacterDialoguePatchField,
};
use arcweft_manifest_model::ProjectLocaleSpec;
use arcweft_text_model::DialogueContentCatalog;

use super::construction::SessionRuntime;

pub(super) fn contains_recording(audio: Option<&AudioGraph>, resource: &VoiceResourceId) -> bool {
    let id = resource.bundle_asset_id();
    audio.is_some_and(|graph| {
        graph
            .assets
            .iter()
            .any(|asset| asset.id.as_str() == id.as_str())
    })
}

pub(super) struct SessionExternalCalls {
    character: CharacterDialogueRuntimeExternalCallBackend<'static>,
    generations: Vec<DialogueVoiceGeneration>,
}

struct DialogueVoiceGeneration {
    bundle: RuntimeBundleAssetContext,
    schema: Arc<CharacterDialogueRuntimeSchema>,
    content: Arc<DialogueContentCatalog>,
    audio: Option<Arc<AudioGraph>>,
    active_locale: LocaleTag,
    project_locale: ProjectLocaleSpec,
}

impl SessionExternalCalls {
    pub(super) fn new<'a>(
        runtimes: impl Iterator<Item = (RuntimeBundleAssetContext, &'a SessionRuntime)>,
    ) -> Self {
        let generations = runtimes
            .filter_map(|(bundle, runtime)| {
                Some(DialogueVoiceGeneration {
                    bundle,
                    schema: runtime.character_dialogue_schema.clone()?,
                    content: runtime.dialogue_content.clone(),
                    audio: runtime.audio_graph.clone(),
                    active_locale: runtime.active_locale.clone(),
                    project_locale: runtime.project_locale.clone(),
                })
            })
            .collect::<Vec<_>>();
        let character = CharacterDialogueRuntimeExternalCallBackend::with_generations(
            generations
                .iter()
                .map(|generation| generation.schema.clone())
                .collect(),
        );
        Self {
            character,
            generations,
        }
    }
}

impl RuntimeExternalCallBackend for SessionExternalCalls {
    fn call_external(
        &mut self,
        context: &RuntimeExternalCallContext,
        callee: &RuntimeCallTarget,
        args: &[RuntimeValue],
    ) -> Option<Result<RuntimeValue, RuntimeEvalError>> {
        self.character.call_external(context, callee, args)
    }

    fn produce_character_dialogue(
        &mut self,
        owner: &RuntimeProgramOwner,
        operation: CharacterDialogueOperation,
        target: RuntimeValue,
        fields: &[CharacterDialoguePatchField<RuntimeValue>],
        result_type: RuntimeSemanticTypeId,
    ) -> Result<RuntimeValue, RuntimeEvalError> {
        self.character
            .produce_character_dialogue(owner, operation, target, fields, result_type)
    }

    fn resolve_dialogue_voice(
        &mut self,
        owner: &RuntimeProgramOwner,
        application: &RuntimeDialogueContentApplicationKey,
        target: &RuntimeOpaqueValue,
    ) -> Result<Option<RuntimeVoiceStartTicket>, RuntimeEvalError> {
        let Some(generation) = self
            .generations
            .iter()
            .find(|generation| generation.schema.program_owner().same_program(owner))
        else {
            return Ok(None);
        };
        generation.resolve(application, target).map(|resource| {
            resource.map(|resource| RuntimeVoiceStartTicket::new(generation.bundle, resource))
        })
    }
}

impl DialogueVoiceGeneration {
    fn resolve(
        &self,
        application: &RuntimeDialogueContentApplicationKey,
        target: &RuntimeOpaqueValue,
    ) -> Result<Option<VoiceResourceId>, RuntimeEvalError> {
        let dialogue = self
            .schema
            .try_decode_opaque(target)
            .map_err(|error| RuntimeEvalError::CharacterDialogueConstruction(error.to_string()))?;
        let dialogue = dialogue.dialogue();
        let config = dialogue.config();
        let (voice, explicit) = match config.voice() {
            None => return Ok(None),
            Some(CharacterDialogueVoice::Id(voice)) => (voice.resource_id().clone(), true),
            Some(CharacterDialogueVoice::Auto) => {
                let Some(voice) = self
                    .content
                    .find(application)
                    .and_then(|content| content.voice_location())
                    .and_then(|location| {
                        location.recording_for_character(dialogue.character().as_str())
                    })
                else {
                    return Ok(None);
                };
                (voice, false)
            }
        };
        let mut candidates = std::iter::once(&self.active_locale)
            .chain(
                config
                    .source_locale()
                    .map(arcweft_dialogue::DialogueLocaleId::locale_tag),
            )
            .chain(std::iter::once(self.project_locale.source()))
            .chain(self.project_locale.fallback())
            .map(|locale| voice.localized_resource(locale))
            .chain(std::iter::once(voice.clone()));
        let selected =
            candidates.find(|candidate| contains_recording(self.audio.as_deref(), candidate));
        if selected.is_none() && explicit {
            return Err(RuntimeEvalError::MissingDialogueVoice(voice));
        }
        Ok(selected)
    }
}
