use crate::container::{
    BundleDigest, BundleView, ExternalSectionPayload, ExternalSectionPayloadError, SectionId,
    SectionInput, SectionKindCode,
};
use crate::resource_codec::{
    CrossSectionRef, ProductResourceEnvelope, ProductSectionCodecKind, SectionCodecBudget,
    SectionCodecError, ViewStyleResource,
};
use std::collections::{BTreeMap, btree_map::Entry};

/// A Style reference must resolve to the same section and optional public ID on both codec paths.
#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum StyleCrossSectionReferenceError {
    #[error("Style cross-section reference targets missing section {section_id}")]
    MissingSection { section_id: SectionId },
    #[error(
        "Style cross-section reference for section {section_id} expects kind {expected_kind} and digest {expected_digest}, but the bundle has kind {actual_kind} and digest {actual_digest}"
    )]
    IdentityMismatch {
        section_id: SectionId,
        expected_kind: u32,
        actual_kind: u32,
        expected_digest: BundleDigest,
        actual_digest: BundleDigest,
    },
    #[error("Style cross-section reference cannot read target section {section_id}: {source}")]
    UnreadableSection {
        section_id: SectionId,
        #[source]
        source: ExternalSectionPayloadError,
    },
    #[error("invalid public-ID table in Style target section {section_id}: {source}")]
    InvalidTable {
        section_id: SectionId,
        #[source]
        source: SectionCodecError,
    },
    #[error(
        "Style cross-section reference has out-of-bounds public ID {public_id} in section {section_id}"
    )]
    PublicIdOutOfBounds {
        section_id: SectionId,
        public_id: u32,
        count: usize,
    },
    #[error(
        "Style cross-section reference has public ID {public_id}, but section {section_id} kind {section_kind} has no public-ID table"
    )]
    UnsupportedPublicIdTarget {
        section_id: SectionId,
        section_kind: u32,
        public_id: u32,
    },
}

pub(super) fn validate_style_section_inputs(
    style: Option<&ViewStyleResource>,
    sections: &[SectionInput],
) -> Result<(), StyleCrossSectionReferenceError> {
    let mut targets = StyleTargets::default();
    for reference in style
        .into_iter()
        .flat_map(|style| &style.adapter_requirements)
    {
        let section_id = reference.section_id;
        let target = sections
            .iter()
            .find(|section| section.id() == section_id)
            .ok_or(StyleCrossSectionReferenceError::MissingSection { section_id })?;
        targets.check(
            reference,
            target.kind_code(),
            target.content_digest(),
            |codec| compact_public_id_count(target.stored_bytes(), codec, section_id),
        )?;
    }
    Ok(())
}

pub(super) fn validate_style_bundle_view(
    style: Option<&ViewStyleResource>,
    view: &BundleView<'_>,
    external_sections: &[ExternalSectionPayload],
) -> Result<(), StyleCrossSectionReferenceError> {
    let mut targets = StyleTargets::default();
    for reference in style
        .into_iter()
        .flat_map(|style| &style.adapter_requirements)
    {
        let section_id = reference.section_id;
        let target = view
            .sections()
            .iter()
            .find(|section| section.id() == section_id)
            .ok_or(StyleCrossSectionReferenceError::MissingSection { section_id })?;
        targets.check(
            reference,
            target.kind_code(),
            target.content_digest(),
            |codec| {
                let bytes = view
                    .decoded_section_with_external_payloads(section_id, external_sections)
                    .map_err(
                        |source| StyleCrossSectionReferenceError::UnreadableSection {
                            section_id,
                            source,
                        },
                    )?
                    .ok_or(StyleCrossSectionReferenceError::MissingSection { section_id })?;
                compact_public_id_count(&bytes, codec, section_id)
            },
        )?;
    }
    Ok(())
}

#[derive(Default)]
struct StyleTargets {
    public_id_counts: BTreeMap<SectionId, usize>,
}

impl StyleTargets {
    fn check(
        &mut self,
        reference: &CrossSectionRef,
        kind: SectionKindCode,
        digest: BundleDigest,
        read_count: impl FnOnce(
            ProductSectionCodecKind,
        ) -> Result<usize, StyleCrossSectionReferenceError>,
    ) -> Result<(), StyleCrossSectionReferenceError> {
        use StyleCrossSectionReferenceError as Error;
        let section_id = reference.section_id;
        if reference.section_kind != kind || reference.content_digest != digest {
            return Err(Error::IdentityMismatch {
                section_id,
                expected_kind: reference.section_kind.encoded(),
                actual_kind: kind.encoded(),
                expected_digest: reference.content_digest,
                actual_digest: digest,
            });
        }
        let Some(public_id) = reference.public_id else {
            return Ok(());
        };
        let count = match self.public_id_counts.entry(section_id) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let codec = kind
                    .known()
                    .and_then(ProductSectionCodecKind::from_section_kind)
                    .ok_or(Error::UnsupportedPublicIdTarget {
                        section_id,
                        section_kind: kind.encoded(),
                        public_id: public_id.0,
                    })?;
                *entry.insert(read_count(codec)?)
            }
        };
        if usize::try_from(public_id.0).map_or(true, |index| index >= count) {
            return Err(Error::PublicIdOutOfBounds {
                section_id,
                public_id: public_id.0,
                count,
            });
        }
        Ok(())
    }
}

fn compact_public_id_count(
    bytes: &[u8],
    codec: ProductSectionCodecKind,
    section_id: SectionId,
) -> Result<usize, StyleCrossSectionReferenceError> {
    ProductResourceEnvelope::decode_all_fields(bytes, codec, SectionCodecBudget::default())
        .map(|envelope| envelope.public_ids.len())
        .map_err(|source| StyleCrossSectionReferenceError::InvalidTable { section_id, source })
}
