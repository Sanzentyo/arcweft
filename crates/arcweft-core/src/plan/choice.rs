//! Ordered evaluation and admission of a single choice occurrence.

use arcweft_interaction_model::choice::{ChoiceInstanceId, PresentedChoiceOption};
use serde::{Deserialize, Serialize};

/// Optional boolean operands in source evaluation order. A missing operand
/// means that the corresponding restriction is absent.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceConditions<T> {
    pub present: Option<T>,
    pub visible: Option<T>,
    pub enabled: Option<T>,
}

impl<T> ChoiceConditions<T> {
    pub const fn unrestricted() -> Self {
        Self {
            present: None,
            visible: None,
            enabled: None,
        }
    }

    /// Canonical declaration, hash and wire order. A missing operand still
    /// occupies a presence flag in each encoding.
    pub(crate) const fn slots(&self) -> [Option<T>; 3]
    where
        T: Copy,
    {
        [self.present, self.visible, self.enabled]
    }
    pub(crate) fn try_read<E>(mut next: impl FnMut() -> Result<Option<T>, E>) -> Result<Self, E> {
        Ok(Self {
            present: next()?,
            visible: next()?,
            enabled: next()?,
        })
    }

    pub fn operands(&self) -> impl Iterator<Item = &T> {
        self.present
            .iter()
            .chain(&self.visible)
            .chain(&self.enabled)
    }

    pub fn try_map<U, E>(
        &self,
        mut project: impl FnMut(&T) -> Result<U, E>,
    ) -> Result<ChoiceConditions<U>, E> {
        Ok(ChoiceConditions {
            present: self.present.as_ref().map(&mut project).transpose()?,
            visible: self.visible.as_ref().map(&mut project).transpose()?,
            enabled: self.enabled.as_ref().map(project).transpose()?,
        })
    }

    pub fn map<U>(&self, mut project: impl FnMut(&T) -> U) -> ChoiceConditions<U> {
        ChoiceConditions {
            present: self.present.as_ref().map(&mut project),
            visible: self.visible.as_ref().map(&mut project),
            enabled: self.enabled.as_ref().map(project),
        }
    }

    pub(crate) fn evaluate<E>(
        &self,
        mut read: impl FnMut(&T) -> Result<bool, E>,
    ) -> Result<ChoiceAvailability, E> {
        for (condition, absent) in [
            (self.present.as_ref(), ChoiceAvailability::Absent),
            (self.visible.as_ref(), ChoiceAvailability::Hidden),
            (self.enabled.as_ref(), ChoiceAvailability::Disabled),
        ] {
            if let Some(operand) = condition
                && !read(operand)?
            {
                return Ok(absent);
            }
        }
        Ok(ChoiceAvailability::Enabled)
    }

    pub(crate) const fn permits(&self, state: ChoiceAvailability) -> bool {
        match state {
            ChoiceAvailability::Absent => self.present.is_some(),
            ChoiceAvailability::Hidden => self.visible.is_some(),
            ChoiceAvailability::Disabled => self.enabled.is_some(),
            ChoiceAvailability::Enabled => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceAvailability {
    Absent,
    Hidden,
    Disabled,
    Enabled,
}

impl ChoiceAvailability {
    pub const fn visible(self) -> bool {
        matches!(self, Self::Disabled | Self::Enabled)
    }

    pub const fn enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

/// Frozen state for every source ordinal. No executable option, label or
/// effect is supplied by a snapshot. All come from the admitted program.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceActivation {
    pub instance: ChoiceInstanceId,
    pub availability: Box<[ChoiceAvailability]>,
}

impl ChoiceActivation {
    pub fn has_selection(&self) -> bool {
        self.availability.contains(&ChoiceAvailability::Enabled)
    }

    pub fn is_enabled(&self, position: usize) -> bool {
        self.availability.get(position) == Some(&ChoiceAvailability::Enabled)
    }

    pub(crate) fn source_position(&self, displayed: usize) -> Option<usize> {
        self.availability
            .iter()
            .enumerate()
            .filter(|(_, state)| state.visible())
            .nth(displayed)
            .map(|(index, _)| index)
    }

    pub(crate) fn presented<'a, T, E>(
        &self,
        options: &'a [T],
        mut identity: impl FnMut(&'a T) -> Result<(arcweft_id::PublicId, &'a str), E>,
    ) -> Result<Vec<PresentedChoiceOption>, E> {
        self.availability
            .iter()
            .zip(options)
            .filter(|(state, _)| state.visible())
            .map(|(state, option)| {
                let (id, label) = identity(option)?;
                Ok(PresentedChoiceOption {
                    instance: self.instance,
                    id,
                    label: label.to_owned(),
                    enabled: state.enabled(),
                })
            })
            .collect()
    }
}
