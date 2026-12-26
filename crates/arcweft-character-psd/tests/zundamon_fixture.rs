use arcweft_character::{id::CharacterId, manifest::CharacterPart};
use arcweft_character_psd::{
    ImportedCharacterFile, PsdCharacterImportOptions, import_psd_character,
};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[test]
fn imports_optional_zundamon_v3_2_psd_fixture() {
    let Some(psd_path) = fixture_psd_path() else {
        eprintln!(
            "skipped optional PSD fixture test; set ARCWEFT_ZUNDAMON_PSD or copy the fixture into .arcweft-local/character-psd/zundamon-v3.2"
        );
        return;
    };

    let bytes = fs::read(&psd_path).expect("fixture PSD is readable");
    let character = CharacterId::try_new("character.zundamon").expect("character id");
    let options = PsdCharacterImportOptions::new(character, psd_path.to_string_lossy());
    let imported = import_psd_character(&bytes, &options).expect("zundamon PSD imports");
    let json = imported
        .manifest()
        .to_json_pretty()
        .expect("manifest serializes");

    assert!(imported.files().len() > 100);
    assert!(imported.manifest().parts().len() > 10);
    let decoded =
        arcweft_character::manifest::CharacterManifest::decode_runtime_json(&json).unwrap();
    assert_eq!(&decoded, imported.manifest());
    let source = decoded.source().unwrap();
    assert_eq!(
        Some(std::ffi::OsStr::new(source.file_name())),
        psd_path.file_name()
    );
    assert_eq!(source.blake3(), blake3::hash(&bytes).to_hex().as_str());

    let files: std::collections::BTreeSet<_> = imported
        .files()
        .iter()
        .map(ImportedCharacterFile::path)
        .collect();
    let variants: Vec<_> = decoded
        .parts()
        .iter()
        .flat_map(CharacterPart::variants)
        .collect();
    assert_eq!(files.len(), variants.len());
    assert_eq!(
        files,
        variants.iter().map(|variant| variant.asset()).collect()
    );
    assert!(variants.iter().any(|variant| {
        variant
            .source_layer()
            .is_some_and(|layer| layer.group().starts_with(['!', '*']))
    }));
}

fn fixture_psd_path() -> Option<PathBuf> {
    env::var_os("ARCWEFT_ZUNDAMON_PSD")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(|| largest_psd_in_dir(&fixture_dir()?))
}

fn fixture_dir() -> Option<PathBuf> {
    env::var_os("ARCWEFT_ZUNDAMON_PSD_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .or_else(|| {
            let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            Some(
                manifest_dir
                    .ancestors()
                    .nth(2)?
                    .join(".arcweft-local")
                    .join("character-psd")
                    .join("zundamon-v3.2"),
            )
            .filter(|path| path.is_dir())
        })
}

fn largest_psd_in_dir(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|extension| extension.to_str()) == Some("psd"))
        .filter_map(|path| {
            let len = path.metadata().ok()?.len();
            Some((len, path))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, path)| path)
}
