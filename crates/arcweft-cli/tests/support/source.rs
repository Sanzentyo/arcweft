//! Temporary CLI inputs retain their requested file extension and release their handle before the child starts.
use std::ffi::OsStr;
use std::io::Write as _;
use std::ops::Deref;
use std::path::Path;

/// Owns the file until the test finishes using it. A command copies its
/// argument immediately, so only a borrow may be passed as an OS string.
pub(crate) struct TemporarySource(tempfile::TempPath);

impl Deref for TemporarySource {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<OsStr> for &TemporarySource {
    fn as_ref(&self) -> &OsStr {
        self.as_os_str()
    }
}

impl AsRef<Path> for &TemporarySource {
    fn as_ref(&self) -> &Path {
        self
    }
}

pub(crate) fn temp_arcw(name: &str, source: &str) -> TemporarySource {
    temp_file(name, "arcw", source)
}

pub(crate) fn temp_file(name: &str, extension: &str, source: &str) -> TemporarySource {
    let suffix = if extension.is_empty() {
        String::new()
    } else {
        format!(".{extension}")
    };
    let mut file = tempfile::Builder::new()
        .prefix(name)
        .suffix(&suffix)
        .tempfile()
        .expect("create fixture");
    file.write_all(source.as_bytes()).expect("write fixture");
    TemporarySource(file.into_temp_path())
}
