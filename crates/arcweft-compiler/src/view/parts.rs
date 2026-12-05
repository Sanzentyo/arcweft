//! Publication of authored View-part exports into the shared product table.

use arcweft_bundle::resource_codec::{
    SourceRangeRef,
    view::{ViewExportedPart, ViewOwnedPartRef, ViewPartExportSourceRef, ViewResourceBudget},
};
use arcweft_lang_hir::{
    item::HirDeclarationMemberKind,
    leaf::{HirPathRoot, HirPathSegment, HirPathValue},
    source_index::{HirViewExportSourcePart, HirViewSourceRole},
};
use arcweft_source::ProductSourceRef;
use arcweft_view::{ViewPartLocalName, ViewPartName, part::ViewPartNameError};

use super::{
    AuthoredViewLowering, PreparedAuthoredView, ViewDefinitionRef, ViewProjectLowerError,
    view_source_span,
};

pub(super) fn lower_view_part_exports(
    view: &PreparedAuthoredView<'_>,
    output: &mut AuthoredViewLowering,
) -> Result<(), ViewProjectLowerError> {
    let exports = view.declaration.exports();
    if exports.is_empty() {
        return Ok(());
    }
    let limit = ViewResourceBudget::default().exported_parts;
    if exports.len() > limit.saturating_sub(output.exported_parts.len()) {
        return Err(ViewProjectLowerError::TooManyViewPartExports { limit });
    }

    let source = ProductSourceRef::try_for_identity(view.source.source())?;
    if !output.program_sources.contains(&source) {
        output.program_sources.push(source.clone());
    }
    let owner = ViewDefinitionRef::new(view.id.clone());
    for &member in exports {
        let ordinal = member.ordinal();
        let invalid = || ViewProjectLowerError::InvalidViewPartExport {
            owner: view.owner,
            ordinal,
        };
        let declaration = view
            .module
            .declaration_members()
            .resolve(member)
            .map_err(|_| invalid())?;
        let HirDeclarationMemberKind::ViewExport(export) = declaration.kind() else {
            return Err(invalid());
        };
        let local = export_name(export.local_part()).ok_or_else(invalid)??;
        let public = export_name(export.public_part()).ok_or_else(invalid)??;
        let range = |part, label| {
            let span = view_source_span(
                view.module,
                view.owner,
                HirViewSourceRole::Export { ordinal, part },
                label,
            )?;
            Ok::<_, ViewProjectLowerError>(SourceRangeRef::try_for_source(
                &output.program_sources,
                &source,
                u32::try_from(span.range().start()).map_err(|_| invalid())?,
                u32::try_from(span.range().end()).map_err(|_| invalid())?,
            )?)
        };
        let source = ViewPartExportSourceRef {
            declaration: range(HirViewExportSourcePart::Whole, "part export")?,
            local_name: range(HirViewExportSourcePart::LocalPart, "local part name")?,
            public_name: range(HirViewExportSourcePart::PublicPart, "public part name")?,
        };
        output.exported_parts.push(ViewExportedPart {
            target: ViewOwnedPartRef::new(owner.clone(), local),
            public_name: ViewPartName::try_new(public.as_str())?,
            source,
        });
    }
    Ok(())
}

fn export_name(qualified: &HirPathValue) -> Option<Result<ViewPartLocalName, ViewPartNameError>> {
    let path = qualified.as_resolved()?;
    (path.root() == HirPathRoot::ImplicitCrate).then(|| {
        ViewPartLocalName::try_from_segments(path.segments().iter().map(|segment| match segment {
            HirPathSegment::Identifier(name) => name.as_str(),
            HirPathSegment::ProjectSymbol(name) => name.as_str(),
        }))
    })
}
