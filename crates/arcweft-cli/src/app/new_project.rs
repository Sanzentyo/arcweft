//! Create a starter project from the same checked sources as the public sample.

use arcweft_launch::accepted::SourceBackedManifest;
use arcweft_manifest_model::PackageId;
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

const MANIFEST: &str = include_str!("../../../../samples/first-letter/arcw.toml");
const MAIN: &str = include_str!("../../../../samples/first-letter/src/main.arcw");

#[derive(Debug, clap::Args)]
pub(super) struct NewProject {
    /// New directory to create. Existing directories are left untouched.
    directory: PathBuf,
    /// Stable reverse-domain identity. Defaults to local.<directory> for lower-kebab names.
    #[arg(long)]
    package_id: Option<PackageId>,
}

impl NewProject {
    pub(super) fn create(&self) -> Result<(), ExitCode> {
        let package = self.package_id.clone().or_else(|| {
            let folder = self.directory.file_name()?.to_str()?;
            PackageId::new(format!("local.{folder}")).ok()
        }).ok_or_else(|| {
            eprintln!("error: supply --package-id org.example.story when the directory name is not lower-kebab ASCII");
            ExitCode::from(2)
        })?;
        let source = SourceDocument::try_new(
            SourceDocumentId::try_new("arcweft-starter/arcw.toml").expect("static source id"),
            SourceName::Memory,
            MANIFEST,
        )
        .expect("the embedded manifest fits a source document");
        let template = SourceBackedManifest::decode(source.into()).map_err(|error| {
            eprintln!("error: the embedded starter manifest is invalid ({error:?})");
            ExitCode::FAILURE
        })?;
        let manifest = template.with_package_id_text(&package).map_err(|error| {
            eprintln!("error: cannot update the starter package identity ({error:?})");
            ExitCode::FAILURE
        })?;
        self.write_project(&manifest).map_err(|error| {
            eprintln!(
                "error: cannot create project {} ({error})",
                self.directory.display()
            );
            ExitCode::FAILURE
        })?;
        println!("Created {package} in {}", self.directory.display());
        println!("Edit {}", self.directory.join("src/main.arcw").display());
        Ok(())
    }

    fn write_project(&self, manifest: &str) -> std::io::Result<()> {
        let root = &self.directory;
        if let Some(parent) = root.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_dir(root)?;
        fs::create_dir(root.join("src"))?;
        write_new(&root.join("src/main.arcw"), MAIN)?;
        write_new(&root.join("arcw.toml"), manifest)
    }
}

fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    fs::File::create_new(path)?.write_all(text.as_bytes())
}
