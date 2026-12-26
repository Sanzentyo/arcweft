//! Identity of a single offered choice. Re-entering the same source site
//! creates another instance even if the labels and option IDs are unchanged.

use crate::id::Identifier;
use crate::input::{
    InputEpoch, InputEventKind, InputSequence, InteractionTarget, RoutedInputEvent,
};
use crate::payload::InteractionPayload;
use arcweft_id::{IdError, PublicId};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ChoiceInstanceId(NonZeroU64);

impl ChoiceInstanceId {
    pub const fn new(value: NonZeroU64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> NonZeroU64 {
        self.0
    }
}

/// A replayable selection addresses an offered instance and an option identity.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceSelection {
    pub instance: ChoiceInstanceId,
    #[serde(with = "arcweft_id::authored_public_id")]
    pub option: PublicId,
}

impl ChoiceSelection {
    pub fn new(instance: ChoiceInstanceId, option: impl Into<String>) -> Result<Self, IdError> {
        Ok(Self {
            instance,
            option: PublicId::try_new(option)?,
        })
    }
}

/// One visible option. A disabled option participates in layout and
/// accessibility but cannot produce a selection.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresentedChoiceOption {
    pub instance: ChoiceInstanceId,
    #[serde(with = "arcweft_id::authored_public_id")]
    pub id: PublicId,
    pub label: String,
    pub enabled: bool,
}

impl PresentedChoiceOption {
    pub fn selection(&self) -> Option<ChoiceSelection> {
        self.enabled.then(|| ChoiceSelection {
            instance: self.instance,
            option: self.id.clone(),
        })
    }
}

/// Tool-only conversion of a human-readable selection into a replayable target.
/// Exact identities win before any comparison with a translated label.
pub fn resolve_choice_text(
    offered: &[PresentedChoiceOption],
    text: &str,
) -> Result<ChoiceSelection, ChoiceSelectionError> {
    let matches = |by_id| {
        offered.iter().filter(move |option| {
            if by_id {
                option.id.as_str() == text
            } else {
                option.label == text
            }
        })
    };
    for by_id in [true, false] {
        let mut candidates = matches(by_id);
        if let Some(option) = candidates.next() {
            if candidates.next().is_some() {
                return Err(ChoiceSelectionError::Ambiguous);
            }
            return option.selection().ok_or(ChoiceSelectionError::Unavailable);
        }
    }
    Err(ChoiceSelectionError::Unknown)
}

#[derive(Clone, Copy, Debug, thiserror::Error, Eq, PartialEq)]
pub enum ChoiceSelectionError {
    #[error("choice option is unknown")]
    Unknown,
    #[error("choice option is ambiguous")]
    Ambiguous,
    #[error("choice option is disabled")]
    Unavailable,
    #[error("selection belongs to an earlier choice instance")]
    Stale,
}

impl ChoiceSelection {
    /// Native UI, tools and replay use the same event identity and payload.
    ///
    /// # Panics
    ///
    /// Panics only if a built-in target or event name violates the identifier
    /// grammar. Both are fixed by this crate and independent of the selection.
    pub fn into_input(self, epoch: InputEpoch, sequence: InputSequence) -> RoutedInputEvent {
        RoutedInputEvent::new(
            epoch,
            sequence,
            InteractionTarget::new("runtime").expect("static runtime input target"),
            InputEventKind::Custom {
                name: Identifier::new(Self::EVENT_NAME).expect("static input kind"),
            },
        )
        .with_payload(InteractionPayload::Choice(self))
    }

    pub const EVENT_NAME: &'static str = "choice";

    /// Resolve only the bound identity against the current visible options.
    pub fn position(
        &self,
        offered: &[PresentedChoiceOption],
    ) -> Result<usize, ChoiceSelectionError> {
        if offered
            .first()
            .is_none_or(|first| first.instance != self.instance)
        {
            return Err(ChoiceSelectionError::Stale);
        }
        let mut matches = offered
            .iter()
            .enumerate()
            .filter(|(_, item)| item.instance == self.instance && item.id == self.option);
        let (position, item) = matches.next().ok_or(ChoiceSelectionError::Unknown)?;
        if matches.next().is_some() {
            return Err(ChoiceSelectionError::Ambiguous);
        }
        if !item.enabled {
            return Err(ChoiceSelectionError::Unavailable);
        }
        Ok(position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_identity_and_occurrence_survive_translation_and_reordering() {
        let instance = ChoiceInstanceId::new(NonZeroU64::MIN);
        let option = |id: &str, label: &str, enabled| PresentedChoiceOption {
            instance,
            id: PublicId::try_new(id).unwrap(),
            label: label.into(),
            enabled,
        };
        let mut offered = vec![
            option("a", "b", true),
            option("b", "読む", true),
            option("c", "読む", true),
            option("d", "後で", false),
        ];
        let selection = resolve_choice_text(&offered, "b").unwrap();
        assert_eq!(selection.position(&offered), Ok(1));
        assert_eq!(
            resolve_choice_text(&offered, "読む"),
            Err(ChoiceSelectionError::Ambiguous)
        );
        assert_eq!(
            resolve_choice_text(&offered, "後で"),
            Err(ChoiceSelectionError::Unavailable)
        );
        assert_eq!(
            ChoiceSelection::new(instance, "d")
                .unwrap()
                .position(&offered),
            Err(ChoiceSelectionError::Unavailable)
        );
        offered.reverse();
        offered[2].label = "Read".into();
        assert_eq!(selection.position(&offered), Ok(2));
        for item in &mut offered {
            item.instance = ChoiceInstanceId::new(NonZeroU64::new(2).unwrap());
        }
        assert_eq!(
            selection.position(&offered),
            Err(ChoiceSelectionError::Stale)
        );
    }
}
