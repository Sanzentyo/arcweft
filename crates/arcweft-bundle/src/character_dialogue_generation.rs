//! Bounded version-one AWFB framing for one Dialogue generation and its
//! referenced Character package metadata.

use crate::{
    ArcweftBundle, BundleCodecError, BundleVirtualFileSpace,
    character_package::BundleCharacterPackage,
};
use arcweft_character::{
    catalog::{CharacterCatalog, CharacterVisualManifestEvidence},
    package::{CHARACTER_PACKAGE_MANIFEST_PATH, CharacterLayerPayload, CharacterPackage},
};
use arcweft_core::awbc::schema::AwbcRuntimeTypeShape;
use arcweft_core::pattern::RuntimeSemanticTypeId;
use arcweft_core::task::RuntimeProgramOwner;
use arcweft_core::value::RuntimeCharacterDialogueProducerId;
use arcweft_dialogue::{CharacterDialogueGenerationDeclaration, CharacterDialogueVisualType};
use std::{collections::BTreeMap, sync::Arc};

const MAGIC: &[u8; 8] = b"AWDG\r\n\x1a\n";
const VERSION: u32 = 1;
const MAX_SECTION_BYTES: usize = 64 * 1024 * 1024;
const MAX_PACKAGES: usize = 4_096;

pub(crate) type RuntimeGeneration = CharacterDialogueGenerationDeclaration<RuntimeSemanticTypeId>;

impl ArcweftBundle {
    /// Binds the bundled Dialogue declaration and actual Character, View and
    /// Style resources to the caller's original executable lease. Both Native
    /// source execution and AWBC use this admission boundary.
    ///
    /// The registry contains accepted View definitions, not live mounts or
    /// reconstructed source. Missing or inconsistent generation resources are
    /// refused before the returned schema can produce a runtime value.
    pub fn admit_character_dialogue_runtime(
        &self,
        owner: RuntimeProgramOwner,
    ) -> Result<Option<Arc<arcweft_dialogue::CharacterDialogueRuntimeSchema>>, BundleCodecError>
    {
        let Some(declaration) = &self.character_dialogue_generation else {
            // An executable opaque Dialogue type still requires a declaration.
            self.admitted_character_catalog()?;
            return Ok(None);
        };
        let product = crate::resource_codec::ValidatedViewProduct::try_from_borrowed(
            Some(&self.source_map),
            self.view_program.as_ref(),
            self.view_style.as_ref(),
            crate::resource_codec::ViewProductValidationLimits::default(),
        )
        .map_err(|error| invalid_generation(error.to_string()))?;
        let mut views = arcweft_view::ViewRegistry::default();
        if let Some(program) = product.program() {
            program
                .register_runtime_views(&mut views)
                .map_err(|error| invalid_generation(error.to_string()))?;
        }
        let style_digest = self
            .view_style
            .as_ref()
            .map(|style| {
                style.canonical_digest().map(|digest| {
                    arcweft_core::entry::RuntimeValueDigest::from_bytes(digest.as_bytes())
                })
            })
            .transpose()
            .map_err(|error| invalid_generation(error.to_string()))?;
        declaration
            .bind_runtime(
                Arc::new(views),
                self.admitted_character_catalog()?,
                style_digest,
                owner,
            )
            .map(Arc::new)
            .map(Some)
            .map_err(|error| invalid_generation(error.to_string()))
    }
}

/// Checks the bundled bytes against the typed package metadata and every
/// logical Character's accepted visual declaration. Package metadata alone is
/// insufficient because an AWFB may carry mismatched manifest or PNG bytes.
pub(crate) fn validate_binding(bundle: &ArcweftBundle) -> Result<(), BundleCodecError> {
    admitted_character_catalog(bundle).map(|_| ())
}

/// Returns the same checked logical and visual Character catalog that AWFB
/// admission validates. Runtime consumers use this result instead of parsing
/// package paths or manifests a second way.
pub(crate) fn admitted_character_catalog(
    bundle: &ArcweftBundle,
) -> Result<CharacterCatalog, BundleCodecError> {
    admit_character_inventory(bundle).map(|(catalog, _)| catalog)
}

impl ArcweftBundle {
    /// Returns typed visual Character packages from the original bundle bytes.
    /// This is the same package and logical inventory admission used by AWFB.
    pub fn admit_character_packages(&self) -> Result<Vec<CharacterPackage>, BundleCodecError> {
        admit_character_inventory(self).map(|(_, packages)| packages)
    }
}

fn admit_character_inventory(
    bundle: &ArcweftBundle,
) -> Result<(CharacterCatalog, Vec<CharacterPackage>), BundleCodecError> {
    let producer = RuntimeCharacterDialogueProducerId::get();
    let program = bundle.product_awbc_program();
    if program.runtime_types.iter().any(|ty| {
        let AwbcRuntimeTypeShape::Opaque { producer: name, .. } = ty.shape() else {
            return false;
        };
        program
            .strings
            .get(name.index())
            .is_some_and(|name| name == producer.as_str())
    }) && bundle.character_dialogue_generation.is_none()
    {
        return Err(invalid_generation(
            "executable CharacterDialogue type has no generation declaration",
        ));
    }
    let mut packages = BTreeMap::new();
    for metadata in &bundle.character_packages {
        let id = &metadata.character;
        let suffix = format!("/{CHARACTER_PACKAGE_MANIFEST_PATH}");
        let root = metadata
            .manifest
            .path
            .strip_suffix(&suffix)
            .ok_or_else(|| invalid_package(id, "manifest path is not a Character package root"))?;
        if root.is_empty() || metadata.manifest.space != BundleVirtualFileSpace::Asset {
            return Err(invalid_package(
                id,
                "manifest is not under an asset package root",
            ));
        }
        let manifest = bundle
            .virtual_files
            .iter()
            .find(|file| {
                file.space == metadata.manifest.space && file.path == metadata.manifest.path
            })
            .ok_or_else(|| invalid_package(id, "manifest file is missing"))?;
        let mut layers = Vec::with_capacity(metadata.layers.len());
        for layer in &metadata.layers {
            if layer.file.space != BundleVirtualFileSpace::Asset
                || layer.file.path != format!("{root}/{}", layer.asset_path.as_str())
            {
                return Err(invalid_package(
                    id,
                    "layer reference differs from its package path",
                ));
            }
            let file = bundle
                .virtual_files
                .iter()
                .find(|file| file.space == layer.file.space && file.path == layer.file.path)
                .ok_or_else(|| invalid_package(id, "layer file is missing"))?;
            layers.push(CharacterLayerPayload::new(
                layer.asset_path.clone(),
                Arc::<[u8]>::from(file.bytes.as_slice()),
            ));
        }
        let package = CharacterPackage::from_manifest_bytes(
            Arc::<[u8]>::from(manifest.bytes.as_slice()),
            layers,
        )
        .map_err(|error| invalid_package(id, error.to_string()))?;
        let (rebuilt, _) = BundleCharacterPackage::from_character_package(&package, root)?;
        if rebuilt != *metadata || package.manifest().character().as_str() != id {
            return Err(invalid_package(
                id,
                "metadata differs from the validated package",
            ));
        }
        if let Some(generation) = &bundle.character_dialogue_generation {
            let row = generation
                .characters()
                .iter()
                .find(|(character, _)| character.as_str() == id)
                .map(|(_, row)| row)
                .ok_or_else(|| invalid_generation("package has no logical Character row"))?;
            match row.visual() {
                CharacterDialogueVisualType::Present { manifest, .. }
                    if manifest.as_bytes()
                        == package.manifest().semantic_fingerprint_v1().as_bytes() => {}
                CharacterDialogueVisualType::Present { .. } => {
                    return Err(invalid_generation(
                        "package manifest fingerprint differs from declaration",
                    ));
                }
                CharacterDialogueVisualType::Absent => {
                    return Err(invalid_generation(
                        "package exists for a visually absent Character",
                    ));
                }
            }
        }
        if packages
            .insert(package.manifest().character().clone(), package)
            .is_some()
        {
            return Err(invalid_package(id, "duplicate Character package"));
        }
    }
    let declarations = if let Some(generation) = &bundle.character_dialogue_generation {
        generation
            .characters()
            .iter()
            .map(|(character, row)| {
                let visual = match row.visual() {
                    CharacterDialogueVisualType::Absent => CharacterVisualManifestEvidence::Absent,
                    CharacterDialogueVisualType::Present { .. } => {
                        let package = packages.get(character).ok_or_else(|| {
                            invalid_generation(format!(
                                "visual Character `{character}` has no bundled package"
                            ))
                        })?;
                        CharacterVisualManifestEvidence::Present(package.manifest().clone())
                    }
                };
                Ok((character.clone(), visual))
            })
            .collect::<Result<Vec<_>, BundleCodecError>>()?
    } else {
        packages
            .iter()
            .map(|(character, package)| {
                (
                    character.clone(),
                    CharacterVisualManifestEvidence::Present(package.manifest().clone()),
                )
            })
            .collect()
    };
    let catalog = CharacterCatalog::try_from_declarations(declarations)
        .map_err(|error| invalid_generation(error.to_string()))?;
    Ok((catalog, packages.into_values().collect()))
}

fn invalid_package(character_id: &str, message: impl Into<String>) -> BundleCodecError {
    BundleCodecError::InvalidCharacterPackage {
        character_id: character_id.to_owned(),
        message: message.into(),
    }
}

fn invalid_generation(message: impl Into<String>) -> BundleCodecError {
    BundleCodecError::InvalidCharacterDialogueGeneration {
        message: message.into(),
    }
}

pub(crate) fn encode_section(
    generation: Option<&RuntimeGeneration>,
    packages: &[BundleCharacterPackage],
    owner: &RuntimeProgramOwner,
) -> Result<Vec<u8>, BundleCodecError> {
    if packages.len() > MAX_PACKAGES {
        return Err(encode_error("too many Character package rows"));
    }
    let declaration = generation
        .map(|generation| {
            generation
                .encode_canonical_bytes(owner)
                .map_err(|error| encode_error(error.to_string()))
        })
        .transpose()?;
    let mut ordered = packages.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| left.character.cmp(&right.character));
    if ordered
        .windows(2)
        .any(|window| window[0].character == window[1].character)
    {
        return Err(encode_error("duplicate Character package row"));
    }
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(
        &u32::try_from(ordered.len())
            .map_err(|_| encode_error("Character package count exceeds u32"))?
            .to_le_bytes(),
    );
    append_blob(&mut out, declaration.as_deref().unwrap_or_default())?;
    for package in ordered {
        let bytes = serde_json::to_vec(package).map_err(|error| encode_error(error.to_string()))?;
        append_blob(&mut out, &bytes)?;
    }
    Ok(out)
}

pub(crate) fn decode_section(
    bytes: &[u8],
    owner: &RuntimeProgramOwner,
) -> Result<(Option<RuntimeGeneration>, Vec<BundleCharacterPackage>), BundleCodecError> {
    if bytes.len() > MAX_SECTION_BYTES {
        return Err(decode_error(
            "CharacterDialogue generation section exceeds 64 MiB",
        ));
    }
    let mut cursor = Cursor::new(bytes);
    if cursor.take(MAGIC.len())? != MAGIC {
        return Err(decode_error(
            "CharacterDialogue generation magic does not match",
        ));
    }
    if cursor.u32()? != VERSION {
        return Err(decode_error(
            "unsupported CharacterDialogue generation section version",
        ));
    }
    let count = usize::try_from(cursor.u32()?)
        .map_err(|_| decode_error("Character package count overflow"))?;
    if count > MAX_PACKAGES {
        return Err(decode_error("too many Character package rows"));
    }
    let declaration = cursor.blob()?;
    let generation = (!declaration.is_empty())
        .then(|| RuntimeGeneration::decode_canonical_bytes(declaration, owner))
        .transpose()
        .map_err(|error| decode_error(error.to_string()))?;
    let mut packages = Vec::with_capacity(count);
    let mut previous = None::<String>;
    for _ in 0..count {
        let encoded = cursor.blob()?;
        let package: BundleCharacterPackage =
            serde_json::from_slice(encoded).map_err(|error| decode_error(error.to_string()))?;
        let canonical =
            serde_json::to_vec(&package).map_err(|error| decode_error(error.to_string()))?;
        if canonical != encoded {
            return Err(decode_error("Character package metadata is not canonical"));
        }
        if previous
            .as_ref()
            .is_some_and(|previous| previous >= &package.character)
        {
            return Err(decode_error(
                "Character package rows are not strictly ordered",
            ));
        }
        previous = Some(package.character.clone());
        packages.push(package);
    }
    if !cursor.is_empty() {
        return Err(decode_error(
            "CharacterDialogue generation section has trailing bytes",
        ));
    }
    Ok((generation, packages))
}

fn append_blob(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), BundleCodecError> {
    let required = out
        .len()
        .checked_add(8)
        .and_then(|value| value.checked_add(bytes.len()))
        .ok_or_else(|| encode_error("CharacterDialogue generation length overflow"))?;
    if required > MAX_SECTION_BYTES {
        return Err(encode_error(
            "CharacterDialogue generation section exceeds 64 MiB",
        ));
    }
    out.extend_from_slice(
        &u64::try_from(bytes.len())
            .map_err(|_| encode_error("CharacterDialogue row length exceeds u64"))?
            .to_le_bytes(),
    );
    out.extend_from_slice(bytes);
    Ok(())
}

struct Cursor<'a> {
    remaining: &'a [u8],
}

impl<'a> Cursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { remaining: bytes }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], BundleCodecError> {
        let (head, tail) = self
            .remaining
            .split_at_checked(len)
            .ok_or_else(|| decode_error("truncated CharacterDialogue generation section"))?;
        self.remaining = tail;
        Ok(head)
    }

    fn u32(&mut self) -> Result<u32, BundleCodecError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes(bytes.try_into().expect("four bytes")))
    }

    fn blob(&mut self) -> Result<&'a [u8], BundleCodecError> {
        let bytes = self.take(8)?;
        let len = u64::from_le_bytes(bytes.try_into().expect("eight bytes"));
        let len = usize::try_from(len)
            .map_err(|_| decode_error("CharacterDialogue row length overflow"))?;
        self.take(len)
    }

    const fn is_empty(&self) -> bool {
        self.remaining.is_empty()
    }
}

fn encode_error(message: impl Into<String>) -> BundleCodecError {
    BundleCodecError::EncodeAwfb {
        message: message.into(),
    }
}

fn decode_error(message: impl Into<String>) -> BundleCodecError {
    BundleCodecError::DecodeAwfb {
        message: message.into(),
    }
}
