use lsp_types::Uri;
use std::path::{Path, PathBuf};

pub(crate) fn file_path_from_uri(uri: &lsp_types::Uri) -> Option<PathBuf> {
    if uri.scheme()?.as_str() != "file" {
        return None;
    }
    let path = percent_decode(uri.path().as_str())?;
    if let Some(authority) = uri.authority()
        && !authority.host().as_str().is_empty()
    {
        if authority.userinfo().is_some() || authority.port().is_some() {
            return None;
        }
        let server = percent_decode(authority.host().as_str())?;
        let share_path = path.strip_prefix('/')?;
        if server.is_empty() || share_path.is_empty() {
            return None;
        }
        return Some(PathBuf::from(format!(
            r"\\{server}\{}",
            share_path.replace('/', r"\")
        )));
    }
    Some(normalize_file_uri_path(&path))
}

pub(crate) fn file_uri_from_path(path: &Path) -> Option<Uri> {
    let normalized = path.to_str()?.replace('\\', "/");
    let normalized = match normalized.strip_prefix("//?/") {
        Some(path) if is_drive_path(path) => path,
        Some(path) => return file_uri_from_unc_path(path.strip_prefix("UNC/")?),
        None => normalized.as_str(),
    };
    if let Some(path) = normalized.strip_prefix("//") {
        return file_uri_from_unc_path(path);
    }
    let body = if normalized
        .as_bytes()
        .get(1)
        .is_some_and(|byte| *byte == b':')
    {
        format!("/{normalized}")
    } else {
        normalized.to_owned()
    };
    format!("file://{}", percent_encode_file_path(&body))
        .parse()
        .ok()
}

fn file_uri_from_unc_path(path: &str) -> Option<Uri> {
    let (server, share_path) = path.split_once('/')?;
    if server.is_empty() || share_path.is_empty() {
        return None;
    }
    format!(
        "file://{}/{}",
        percent_encode_file_path(server),
        percent_encode_file_path(share_path)
    )
    .parse()
    .ok()
}

fn is_drive_path(path: &str) -> bool {
    path.as_bytes().get(1).is_some_and(|byte| *byte == b':')
}

fn normalize_file_uri_path(path: &str) -> PathBuf {
    let without_leading_windows_slash = path
        .strip_prefix('/')
        .filter(|rest| is_drive_path(rest))
        .unwrap_or(path);
    let normalized = without_leading_windows_slash.replace('/', std::path::MAIN_SEPARATOR_STR);
    PathBuf::from(normalized)
}

// The URI parser validates escapes. Reject decoded bytes that are not UTF-8.
fn percent_decode(input: &str) -> Option<String> {
    percent_encoding::percent_decode_str(input)
        .decode_utf8()
        .ok()
        .map(std::borrow::Cow::into_owned)
}

fn percent_encode_file_path(input: &str) -> percent_encoding::PercentEncode<'_> {
    const ENCODE: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~')
        .remove(b'/')
        .remove(b':');
    percent_encoding::utf8_percent_encode(input, ENCODE)
}

#[cfg(test)]
mod tests {
    use super::{file_path_from_uri, file_uri_from_path};
    use std::path::{Path, PathBuf};

    #[test]
    fn file_uri_keeps_path_data_separate_from_the_query_and_fragment() {
        let path = Path::new("C:/ゲーム/会話 #1%20?.arcw");
        let uri = file_uri_from_path(path).unwrap();
        assert!(uri.query().is_none());
        assert!(uri.fragment().is_none());
        assert_eq!(
            file_path_from_uri(&uri),
            Some(PathBuf::from(
                path.to_str()
                    .unwrap()
                    .replace('/', std::path::MAIN_SEPARATOR_STR)
            ))
        );
        assert_eq!(file_path_from_uri(&"file:///C:/%FF".parse().unwrap()), None);
    }

    #[test]
    fn windows_extended_drive_path_uses_the_client_file_uri_spelling() {
        let uri = file_uri_from_path(Path::new(r"\\?\C:\Project Files\src\main.arcw"))
            .expect("extended drive path is a file URI");

        assert_eq!(uri.as_str(), "file:///C:/Project%20Files/src/main.arcw");
        assert_eq!(
            file_path_from_uri(&uri),
            Some(PathBuf::from(
                r"C:\Project Files\src\main.arcw".replace('\\', std::path::MAIN_SEPARATOR_STR),
            ))
        );
    }

    #[test]
    fn windows_extended_unc_path_remains_an_unc_authority() {
        let uri = file_uri_from_path(Path::new(r"\\?\UNC\server\share\src\main.arcw"))
            .expect("extended UNC path is a file URI");

        assert_eq!(uri.as_str(), "file://server/share/src/main.arcw");
        assert_eq!(
            file_path_from_uri(&uri),
            Some(PathBuf::from(r"\\server\share\src\main.arcw"))
        );
    }
}
