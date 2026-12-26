//! Filesystem-backed projects and document leases shared by LSP unit tests.
use crate::{
    documents::{AcceptedOpenDocument, DocumentSnapshot, DocumentStore},
    positions::PositionEncoding,
    profiles::{LspProfile, LspProfileResolver, LspProfileTestHarness, file_uri_from_path},
};
use arcweft_adapter_context::capabilities::RuntimeHostRunnerKind;
use lsp_types::{DidOpenTextDocumentParams, TextDocumentItem, Uri};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) struct TestProject {
    root: tempfile::TempDir,
}

impl TestProject {
    pub(crate) const AGENT_MANIFEST: &'static str = r#"schema = 1

[package]
id = "org.arcweft.tests.lsp"
version = "0.1.0"

[profiles.agent]
kind = "agent"
entry = "@entry.agent.main"
source = "src/main.arcw"
"#;

    pub(crate) fn new(label: &str) -> Self {
        Self {
            root: tempfile::Builder::new()
                .prefix(label)
                .tempdir()
                .expect("isolated LSP project"),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        self.root.path()
    }

    pub(crate) fn path(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.root().join(relative)
    }

    #[track_caller]
    pub(crate) fn write(&self, relative: &str, contents: &(impl AsRef<[u8]> + ?Sized)) {
        let file = self.path(relative);
        fs::create_dir_all(file.parent().expect("parent")).expect("project directories");
        fs::write(file, contents).expect("project input");
    }

    pub(crate) fn write_manifest(&self) {
        self.write("arcw.toml", Self::AGENT_MANIFEST);
    }

    #[track_caller]
    pub(crate) fn open_agent(
        &self,
        source: &str,
        encoding: PositionEncoding,
    ) -> (LspProfile, DocumentSnapshot) {
        self.write("src/main.arcw", source);
        let path = self.path("src/main.arcw");
        let profile = LspProfileTestHarness::new(LspProfileResolver::new(
            RuntimeHostRunnerKind::Native,
            Some("agent".to_owned()),
        ))
        .resolve_for_document_path(&path)
        .expect("profile construction")
        .publish_for_test();
        let document = open_accepted(&profile, &path, source, encoding);
        (profile, document)
    }
}

pub(crate) fn agent_source(authored: &str) -> String {
    format!(
        "{authored}\n\nfn lsp_test_controller() -> Result<Unit, AgentError>\neffects {{}}\n{{\n Ok(())\n}}\n\nentry agent @entry.agent.main {{\n controller = lsp_test_controller\n}}\n"
    )
}

pub(crate) fn file_uri(path: &Path) -> Uri {
    file_uri_from_path(path).expect("fixture file URL")
}

pub(crate) fn open_params(uri: Uri, source: &str) -> DidOpenTextDocumentParams {
    DidOpenTextDocumentParams {
        text_document: TextDocumentItem::new(uri, "arcweft".to_owned(), 1, source.to_owned()),
    }
}

pub(crate) fn open(path: &Path, source: &str) -> DocumentSnapshot {
    DocumentStore::default()
        .open(open_params(file_uri(path), source), PositionEncoding::Utf16)
        .expect("standalone document")
}

#[track_caller]
pub(crate) fn open_accepted(
    profile: &LspProfile,
    path: &Path,
    source: &str,
    encoding: PositionEncoding,
) -> DocumentSnapshot {
    let uri = file_uri(path);
    let accepted = profile.accepted_environment().expect("accepted profile");
    let original = accepted
        .project()
        .sources()
        .by_uri(&uri)
        .expect("accepted source")
        .document();
    let authority = AcceptedOpenDocument::new(Arc::clone(original), None);
    let document = DocumentStore::default()
        .open_with_authority(open_params(uri, source), encoding, Some(&authority))
        .expect("accepted document");
    assert!(
        Arc::ptr_eq(original, document.source_document()),
        "accepted source lease"
    );
    document
}
