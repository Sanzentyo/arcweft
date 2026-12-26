//! Semantic inventory for authored dialogue View input records.
//!
//! Dialogue presentation is selected by a View reference. The View receives a
//! nominal record whose `#[dialogue_view]` role identifies the projections the
//! runtime supplies. Lowering consults this inventory instead of recognizing a
//! particular type-name spelling.

use crate::types::TypeKind;
pub use arcweft_core::value::RuntimeDialogueOpaqueRole as DialogueRuntimeValueRole;
use arcweft_core::value::{RuntimeDialogueViewField, RuntimeDialogueViewFieldType};
use std::collections::BTreeMap;

/// Attribute that assigns the dialogue View input role to a nominal record.
pub const DIALOGUE_VIEW_ATTRIBUTE: &str = "dialogue_view";

/// Canonical standard-prelude dialogue View input record.
pub const STANDARD_DIALOGUE_VIEW_TYPE: &str = DialogueRuntimeValueRole::View.standard_type_name();

/// Canonical nested Character projection supplied to a dialogue View.
pub const DIALOGUE_CHARACTER_TYPE: &str = DialogueRuntimeValueRole::Character.standard_type_name();

/// Reserved engine-owned dialogue View resource.
pub const STANDARD_DIALOGUE_VIEW_RESOURCE: &str = "std.view.dialogue";

/// Canonical rich dialogue content value exposed by the standard prelude.
pub const DIALOGUE_CONTENT_TYPE: &str = DialogueRuntimeValueRole::Content.standard_type_name();

/// Stable identity of one active dialogue occurrence.
pub const DIALOGUE_OCCURRENCE_ID_TYPE: &str =
    DialogueRuntimeValueRole::Occurrence.standard_type_name();

/// Current lifecycle stage of one active dialogue occurrence.
pub const DIALOGUE_OCCURRENCE_STAGE_TYPE: &str =
    DialogueRuntimeValueRole::Stage.standard_type_name();

/// Current typed reveal state exposed to the authored View.
pub const DIALOGUE_REVEAL_TYPE: &str = DialogueRuntimeValueRole::Reveal.standard_type_name();

/// Typed primary interaction supplied by the dialogue runtime.
pub const DIALOGUE_ACTION_TYPE: &str = DialogueRuntimeValueRole::Action.standard_type_name();

/// Runtime-supplied projection of an input record or its nested Character.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum DialogueProjectionCoordinate {
    Character(DialogueCharacterProjection),
    Field(RuntimeDialogueViewField),
}

/// Projection below `dialogue.character`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum DialogueCharacterProjection {
    Id,
    DisplayName,
}

impl DialogueProjectionCoordinate {
    /// Keep nested Character coordinates distinct from root field ordinals.
    pub const fn semantic_tag(self) -> u8 {
        match self {
            Self::Character(character) => character.semantic_tag(),
            Self::Field(field) => 0x0f + field as u8,
        }
    }

    pub const fn field(self) -> &'static str {
        match self {
            Self::Character(character) => character.field(),
            Self::Field(field) => field.name(),
        }
    }

    pub fn from_field(field: &str) -> Option<Self> {
        RuntimeDialogueViewField::resolve(field).map(Self::Field)
    }

    pub fn value_type(self) -> TypeKind {
        match self {
            Self::Character(character) => character.value_type(),
            Self::Field(field) => match field.value_type() {
                RuntimeDialogueViewFieldType::Opaque(role) => {
                    TypeKind::Named(role.standard_type_name().to_owned())
                }
                RuntimeDialogueViewFieldType::Bool => TypeKind::Bool,
            },
        }
    }
}

/// Nominal field order shared by registration and editor presentation.
pub fn dialogue_view_fields() -> [(&'static str, TypeKind); RuntimeDialogueViewField::ALL.len()] {
    RuntimeDialogueViewField::ALL.map(|field| {
        let projection = DialogueProjectionCoordinate::Field(field);
        (projection.field(), projection.value_type())
    })
}

pub fn dialogue_character_fields() -> [(&'static str, TypeKind); 2] {
    [
        DialogueCharacterProjection::Id,
        DialogueCharacterProjection::DisplayName,
    ]
    .map(|projection| (projection.field(), projection.value_type()))
}

impl DialogueCharacterProjection {
    /// Stable semantic coordinate tag used by checked semantic owners.
    pub const fn semantic_tag(self) -> u8 {
        match self {
            Self::Id => 0,
            Self::DisplayName => 1,
        }
    }

    pub const fn field(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::DisplayName => "display_name",
        }
    }

    pub fn from_field(field: &str) -> Option<Self> {
        match field {
            "id" => Some(Self::Id),
            "display_name" => Some(Self::DisplayName),
            _ => None,
        }
    }

    pub fn value_type(self) -> TypeKind {
        match self {
            Self::Id => TypeKind::Named("CharacterId".to_owned()),
            Self::DisplayName => TypeKind::String,
        }
    }
}

/// One nominal record registered for the dialogue View input role.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DialogueViewModel {
    type_name: String,
}

impl DialogueViewModel {
    fn new(type_name: impl Into<String>) -> Self {
        Self {
            type_name: type_name.into(),
        }
    }

    /// Nominal source type carrying this role.
    pub fn type_name(&self) -> &str {
        &self.type_name
    }

    /// Resolves a field on this role-bearing record.
    pub fn projection(&self, field: &str) -> Option<DialogueProjectionCoordinate> {
        DialogueProjectionCoordinate::from_field(field)
    }
}

/// Closed inventory of standard and source-declared dialogue View models.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DialogueViewModelRegistry {
    models: BTreeMap<String, DialogueViewModel>,
}

impl Default for DialogueViewModelRegistry {
    fn default() -> Self {
        Self::empty()
    }
}

impl DialogueViewModelRegistry {
    /// Creates an inventory without standard or source-declared models.
    pub fn empty() -> Self {
        Self {
            models: BTreeMap::new(),
        }
    }

    /// Creates the standard-prelude inventory.
    pub fn standard() -> Self {
        let model = DialogueViewModel::new(STANDARD_DIALOGUE_VIEW_TYPE);
        Self {
            models: BTreeMap::from([(STANDARD_DIALOGUE_VIEW_TYPE.to_owned(), model)]),
        }
    }

    /// Resolves the semantic role of one nominal source type.
    pub fn model(&self, type_name: &str) -> Option<&DialogueViewModel> {
        self.models.get(type_name)
    }

    /// Resolves both the role-bearing root and its closed nested Character record.
    pub fn projection(&self, type_name: &str, field: &str) -> Option<DialogueProjectionCoordinate> {
        if let Some(model) = self.models.get(type_name) {
            return model.projection(field);
        }
        if type_name != DIALOGUE_CHARACTER_TYPE {
            return None;
        }
        DialogueCharacterProjection::from_field(field).map(DialogueProjectionCoordinate::Character)
    }

    /// Iterates role-bearing records in deterministic nominal-name order.
    pub fn models(&self) -> impl Iterator<Item = &DialogueViewModel> {
        self.models.values()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DialogueCharacterProjection, DialogueProjectionCoordinate, DialogueViewModelRegistry,
        STANDARD_DIALOGUE_VIEW_TYPE,
    };

    #[test]
    fn standard_registry_exposes_the_closed_runtime_projection() {
        let registry = DialogueViewModelRegistry::standard();
        let model = registry
            .model(STANDARD_DIALOGUE_VIEW_TYPE)
            .expect("standard dialogue View model");
        assert_eq!(model.type_name(), STANDARD_DIALOGUE_VIEW_TYPE);
        assert_eq!(
            model.projection("content"),
            Some(DialogueProjectionCoordinate::Field(
                arcweft_core::value::RuntimeDialogueViewField::Content
            ))
        );
        assert_eq!(
            registry.projection("DialogueCharacter", "display_name"),
            Some(DialogueProjectionCoordinate::Character(
                DialogueCharacterProjection::DisplayName
            ))
        );
        assert_eq!(model.projection("unsupported"), None);
    }
}
