//! Portable file identities shared by the language, packages and their hosts.

use core::{fmt, str::FromStr};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Logical roots in the standard path capability and the bundle file table.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VirtualPathSpace {
    Asset,
    Save,
    Temp,
    Export,
}

impl VirtualPathSpace {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Asset => "asset",
            Self::Save => "save",
            Self::Temp => "temp",
            Self::Export => "export",
        }
    }

    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "asset" => Some(Self::Asset),
            "save" => Some(Self::Save),
            "temp" => Some(Self::Temp),
            "export" => Some(Self::Export),
            _ => None,
        }
    }

    /// Checks a file task label before any physical root is selected.
    pub fn split_label(label: &str) -> Result<(Self, &str), VirtualPathError> {
        let (space, relative) = label
            .split_once(':')
            .ok_or(VirtualPathError::UnknownSpace)?;
        let space = Self::from_label(space).ok_or(VirtualPathError::UnknownSpace)?;
        RelativeVirtualPath::validate(relative)?;
        Ok((space, relative))
    }
}

impl fmt::Display for VirtualPathSpace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A non-empty, normalized file name relative to one virtual root.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RelativeVirtualPath(String);

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum VirtualPathError {
    #[error("virtual file space must be asset, save, temp or export")]
    UnknownSpace,
    #[error("virtual path must not be empty")]
    Empty,
    #[error("virtual path must be relative and contain no drive or stream prefix")]
    Absolute,
    #[error("virtual path must use '/' separators")]
    Backslash,
    #[error("virtual path contains an empty component")]
    EmptyComponent,
    #[error("virtual path cannot contain '.' or '..' components")]
    RelativeComponent,
    #[error("virtual path contains a control character")]
    ContainsControl,
}

impl RelativeVirtualPath {
    pub fn try_new(value: impl Into<String>) -> Result<Self, VirtualPathError> {
        let value = value.into();
        Self::validate(&value)?;
        Ok(Self(value))
    }

    /// Check the portable grammar directly. Host path parsing can silently
    /// collapse empty and dot components or interpret drive names differently.
    pub fn validate(value: &str) -> Result<(), VirtualPathError> {
        if value.is_empty() {
            return Err(VirtualPathError::Empty);
        }
        if value.starts_with('/') || value.contains(':') {
            return Err(VirtualPathError::Absolute);
        }
        if value.contains('\\') {
            return Err(VirtualPathError::Backslash);
        }
        if value.chars().any(char::is_control) {
            return Err(VirtualPathError::ContainsControl);
        }
        for component in value.split('/') {
            match component {
                "" => return Err(VirtualPathError::EmptyComponent),
                "." | ".." => return Err(VirtualPathError::RelativeComponent),
                _ => {}
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for RelativeVirtualPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RelativeVirtualPath {
    type Err = VirtualPathError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_space_uses_the_same_non_lossy_path_grammar() {
        for space in [
            VirtualPathSpace::Asset,
            VirtualPathSpace::Export,
            VirtualPathSpace::Save,
            VirtualPathSpace::Temp,
        ] {
            let name = "場面/朝 01.json";
            let label = format!("{space}:{name}");
            assert_eq!(VirtualPathSpace::split_label(&label), Ok((space, name)));
            for invalid in [
                "",
                "/slot",
                "C:/slot",
                "x:slot",
                "file:stream",
                "foo\\bar",
                "//host",
                "a//b",
                "..",
                "a/.",
                "a/../b",
                "x/",
                "x\0a",
                "x\na",
            ] {
                assert!(
                    RelativeVirtualPath::try_new(invalid).is_err(),
                    "{invalid:?}"
                );
                assert!(VirtualPathSpace::split_label(&format!("{space}:{invalid}")).is_err());
            }
        }
        assert_eq!(
            VirtualPathSpace::split_label("unknown:ok"),
            Err(VirtualPathError::UnknownSpace)
        );
    }
}
