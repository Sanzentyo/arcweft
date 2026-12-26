//! Nominal declaration publication from final arena HIR.

use std::collections::{BTreeMap, BTreeSet};

use arcweft_lang_syntax::ast::{
    common::Visibility,
    module_path::{CanonicalModulePath, ModuleSegment},
};
use arcweft_source::{SourceDocument, SourceRange, SourceSpan};

use crate::identity::{ItemId, LocalId, PatternId, TypeId};
use crate::item::{
    HirActionDeclaration, HirEnumItem, HirEnumVariantPayload, HirGenericParameter,
    HirParameterKind, HirRequiredName, HirRetainedName, HirStructField, HirStructItem,
    HirTypeAliasItem, HirWherePredicate,
};
use crate::leaf::HirName;
use crate::module::HirModule;
use crate::pattern::{HirPattern, HirPatternBinding, HirPatternKind};
use crate::proof_return::HirProofReturnHeaderModuleView;
use crate::scope::HirLocal;
use crate::source_index::{
    HirDeclarationSourceRole, HirItemSourceRole, HirNominalMemberSourcePart, HirPatternSourceRole,
    HirSourcePresence, HirSourceQuery, HirSourceSite, HirTypeSourceRole,
};
use crate::type_ref::{HirAssociatedTypeBinding, HirType, HirTypeKind};

use super::super::nominal::{
    ProjectNominalBody, ProjectNominalDeclaration, ProjectNominalDeclarationError,
    ProjectNominalDeclarationId, ProjectNominalDeclarationKind, ProjectNominalDeclarationSource,
    ProjectNominalField, ProjectNominalFieldSource, ProjectNominalTypeParameter,
    ProjectNominalTypeParameterSource, ProjectNominalVariant, ProjectNominalVariantPayload,
    ProjectNominalVariantSource, ProjectNominalWherePredicate,
};
use super::{
    ProjectSymbolLimitKind, ProjectSymbolLimits, ProjectSymbolRevision, ProjectSymbolWorldId,
};

#[derive(Clone, Copy)]
pub(super) enum NominalHir<'a> {
    Struct(&'a HirStructItem),
    Enum(&'a HirEnumItem),
    TypeAlias(&'a HirTypeAliasItem),
    Action(&'a HirActionDeclaration),
}

#[derive(Clone, Copy)]
pub(super) enum NominalModuleView<'a, 'source> {
    Published(&'a HirModule),
    ProofHeader(HirProofReturnHeaderModuleView<'a, 'source>),
}

impl<'a> NominalModuleView<'a, '_> {
    fn document(self) -> &'a SourceDocument {
        match self {
            Self::Published(module) => module.provenance().document(),
            Self::ProofHeader(module) => module.document(),
        }
    }

    fn resolve_pattern(self, owner: PatternId) -> Option<&'a HirPattern> {
        match self {
            Self::Published(module) => module.resolve_pattern(owner).ok(),
            Self::ProofHeader(module) => module.resolve_pattern(owner).ok(),
        }
    }

    fn resolve_local(self, owner: LocalId) -> Option<&'a HirLocal> {
        match self {
            Self::Published(module) => module.resolve_local(owner).ok(),
            Self::ProofHeader(module) => module.resolve_local(owner).ok(),
        }
    }

    fn pattern_source(self, owner: PatternId) -> Option<SourceSpan> {
        match self {
            Self::Published(module) => {
                let lookup = module
                    .source_site(
                        module.provenance().source_identity(),
                        HirSourceQuery::Pattern {
                            owner,
                            role: HirPatternSourceRole::Whole,
                        },
                    )
                    .ok()?;
                match lookup.presence() {
                    HirSourcePresence::Present(HirSourceSite::Span(span)) => Some(span.clone()),
                    _ => None,
                }
            }
            Self::ProofHeader(module) => match module.pattern_source_site(owner)? {
                HirSourceSite::Span(span) => Some(span.clone()),
                HirSourceSite::Insertion(_) => None,
            },
        }
    }

    fn resolve_type(self, owner: TypeId) -> Option<&'a HirTypeKind> {
        match self {
            Self::Published(module) => module.resolve_type(owner).ok().map(HirType::kind),
            Self::ProofHeader(module) => module.resolve_type(owner).ok().map(HirType::kind),
        }
    }

    fn item_source(self, owner: ItemId, role: HirItemSourceRole) -> Option<SourceSpan> {
        match self {
            Self::Published(module) => {
                let lookup = module
                    .source_site(
                        module.provenance().source_identity(),
                        HirSourceQuery::Item { owner, role },
                    )
                    .ok()?;
                match lookup.presence() {
                    HirSourcePresence::Present(HirSourceSite::Span(span)) => Some(span.clone()),
                    HirSourcePresence::Present(HirSourceSite::Insertion(_))
                    | HirSourcePresence::AbsentOptional => None,
                }
            }
            Self::ProofHeader(module) => match module.item_source_site(owner, role)? {
                HirSourceSite::Span(span) => Some(span.clone()),
                HirSourceSite::Insertion(_) => None,
            },
        }
    }

    fn type_source(self, owner: TypeId, role: HirTypeSourceRole) -> Option<SourceSpan> {
        match self {
            Self::Published(module) => {
                let lookup = module
                    .source_site(
                        module.provenance().source_identity(),
                        HirSourceQuery::Type { owner, role },
                    )
                    .ok()?;
                match lookup.presence() {
                    HirSourcePresence::Present(HirSourceSite::Span(span)) => Some(span.clone()),
                    HirSourcePresence::Present(HirSourceSite::Insertion(_))
                    | HirSourcePresence::AbsentOptional => None,
                }
            }
            Self::ProofHeader(module) => match module.type_source_site(owner, role)? {
                HirSourceSite::Span(span) => Some(span.clone()),
                HirSourceSite::Insertion(_) => None,
            },
        }
    }
}

impl<'a> NominalHir<'a> {
    pub(super) fn kind(self) -> ProjectNominalDeclarationKind {
        match self {
            Self::Struct(_) => ProjectNominalDeclarationKind::Struct,
            Self::Enum(_) => ProjectNominalDeclarationKind::Enum,
            Self::TypeAlias(_) => ProjectNominalDeclarationKind::TypeAlias,
            Self::Action(item) => ProjectNominalDeclarationKind::Action {
                public_id: item
                    .header()
                    .public_id()
                    .resolved()
                    .expect("nominal Action publication follows retained header admission")
                    .clone(),
            },
        }
    }

    fn name(self) -> Option<&'a str> {
        match self {
            Self::Struct(item) => item.name().resolved().map(HirName::as_str),
            Self::Enum(item) => item.name().resolved().map(HirName::as_str),
            Self::TypeAlias(item) => item.name().resolved().map(HirName::as_str),
            Self::Action(item) => match item.header().name() {
                HirRetainedName::Resolved(name) => Some(name.last_segment()),
                HirRetainedName::IdentityOnly
                | HirRetainedName::Missing
                | HirRetainedName::Invalid => None,
            },
        }
    }

    fn generic_parameters(self) -> &'a [HirGenericParameter] {
        match self {
            Self::Struct(item) => item.generic_parameters(),
            Self::Enum(item) => item.generic_parameters(),
            Self::TypeAlias(item) => item.generic_parameters(),
            Self::Action(_) => &[],
        }
    }

    fn owner_path(self) -> Box<[ModuleSegment]> {
        match self {
            Self::Action(item) => match item.header().name() {
                HirRetainedName::Resolved(name) => name
                    .namespace_segments()
                    .map(|segment| {
                        ModuleSegment::new(segment).expect("declaration namespace component")
                    })
                    .collect(),
                HirRetainedName::IdentityOnly
                | HirRetainedName::Missing
                | HirRetainedName::Invalid => Box::new([]),
            },
            Self::Struct(_) | Self::Enum(_) | Self::TypeAlias(_) => Box::new([]),
        }
    }

    fn where_predicates(self) -> &'a [HirWherePredicate] {
        match self {
            Self::Struct(item) => item.where_predicates(),
            Self::Enum(item) => item.where_predicates(),
            Self::TypeAlias(item) => item.where_predicates(),
            Self::Action(_) => &[],
        }
    }

    pub(super) fn member_count(self) -> usize {
        match self {
            Self::Struct(item) => item.fields().len(),
            Self::Enum(item) => item.variants().len(),
            Self::TypeAlias(_) => 0,
            Self::Action(item) => item.parameters().len(),
        }
    }

    fn root_types(self) -> Vec<TypeId> {
        let mut types = Vec::new();
        for parameter in self.generic_parameters() {
            types.extend_from_slice(parameter.bounds());
        }
        for predicate in self.where_predicates() {
            types.push(predicate.subject());
            types.extend_from_slice(predicate.bounds());
        }
        match self {
            Self::Struct(item) => types.extend(item.fields().iter().map(HirStructField::ty)),
            Self::Enum(item) => {
                for variant in item.variants() {
                    match variant.payload() {
                        HirEnumVariantPayload::Unit => {}
                        HirEnumVariantPayload::Tuple(payload) => types.push(*payload),
                        HirEnumVariantPayload::Record(fields) => {
                            types.extend(fields.iter().map(|field| field.ty()));
                        }
                    }
                }
            }
            Self::TypeAlias(item) => types.push(item.target()),
            Self::Action(item) => {
                types.extend(item.parameters().iter().map(crate::item::HirParameter::ty));
            }
        }
        types
    }

    pub(super) fn link_work_units(self, module: NominalModuleView<'_, '_>) -> u64 {
        1_u64
            .saturating_add(u64::try_from(self.generic_parameters().len()).unwrap_or(u64::MAX))
            .saturating_add(u64::try_from(self.member_count()).unwrap_or(u64::MAX))
            .saturating_add(type_graph_count(module, self.root_types()))
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "one nominal publication transaction validates identity, source roles, generics, members, and accounting before construction"
)]
pub(super) fn build_nominal_declaration(
    owner: ItemId,
    hir: NominalHir<'_>,
    visibility: Option<Visibility>,
    module: NominalModuleView<'_, '_>,
    module_path: &CanonicalModulePath,
    world: ProjectSymbolWorldId,
    revision: ProjectSymbolRevision,
) -> Result<ProjectNominalDeclaration, ProjectNominalDeclarationError> {
    let whole = item_span(module, owner);
    let name = hir
        .name()
        .ok_or_else(|| ProjectNominalDeclarationError::RecoveredName {
            source: whole.clone(),
        })?;
    let name =
        ModuleSegment::new(name).map_err(|reason| ProjectNominalDeclarationError::InvalidName {
            source: whole.clone(),
            reason,
        })?;
    let name_source = item_component_span(
        module,
        owner,
        HirItemSourceRole::Declaration(HirDeclarationSourceRole::Name),
    )
    .unwrap_or_else(|| whole.clone());

    check_limit(
        ProjectSymbolLimitKind::NominalTypeParameters,
        hir.generic_parameters().len(),
        ProjectSymbolLimits::PRODUCTION.nominal_type_parameters(),
        &whole,
    )?;
    check_limit(
        ProjectSymbolLimitKind::NominalTypeNodesPerDeclaration,
        type_graph_count(module, hir.root_types()),
        ProjectSymbolLimits::PRODUCTION.nominal_type_nodes_per_declaration(),
        &whole,
    )?;

    let type_parameters = build_type_parameters(hir, module, owner)?;
    let generics = item_component_span(
        module,
        owner,
        HirItemSourceRole::Declaration(HirDeclarationSourceRole::GenericGroup),
    );
    let where_predicates = hir
        .where_predicates()
        .iter()
        .enumerate()
        .map(|(ordinal, predicate)| ProjectNominalWherePredicate {
            subject: predicate.subject(),
            bounds: predicate.bounds().into(),
            whole: nominal_member_span(
                module,
                owner,
                HirDeclarationSourceRole::WherePredicate {
                    ordinal: u32::try_from(ordinal).expect("where predicate limit fits u32"),
                },
            ),
        })
        .collect::<Vec<_>>()
        .into_boxed_slice();
    let body = match hir {
        NominalHir::Struct(item) => ProjectNominalBody::Struct {
            fields: item
                .fields()
                .iter()
                .enumerate()
                .map(|(ordinal, field)| {
                    let ordinal = u32::try_from(ordinal).expect("nominal member limit fits u32");
                    let whole = nominal_member_span(
                        module,
                        owner,
                        HirDeclarationSourceRole::StructField {
                            field: ordinal,
                            part: HirNominalMemberSourcePart::Whole,
                        },
                    );
                    let name_source = nominal_member_span(
                        module,
                        owner,
                        HirDeclarationSourceRole::StructField {
                            field: ordinal,
                            part: HirNominalMemberSourcePart::Name,
                        },
                    );
                    Ok(ProjectNominalField {
                        name: required_name(field.name(), &name_source)?,
                        ty: field.ty(),
                        source: ProjectNominalFieldSource {
                            whole,
                            name: name_source,
                        },
                    })
                })
                .collect::<Result<Vec<_>, ProjectNominalDeclarationError>>()?
                .into_boxed_slice(),
        },
        NominalHir::Enum(item) => ProjectNominalBody::Enum {
            variants: item
                .variants()
                .iter()
                .enumerate()
                .map(|(ordinal, variant)| {
                    let ordinal = u32::try_from(ordinal).expect("nominal member limit fits u32");
                    let variant_whole = nominal_member_span(
                        module,
                        owner,
                        HirDeclarationSourceRole::EnumVariant {
                            variant: ordinal,
                            part: HirNominalMemberSourcePart::Whole,
                        },
                    );
                    let name_source = nominal_member_span(
                        module,
                        owner,
                        HirDeclarationSourceRole::EnumVariant {
                            variant: ordinal,
                            part: HirNominalMemberSourcePart::Name,
                        },
                    );
                    let (payload, payload_source) = match variant.payload() {
                        HirEnumVariantPayload::Unit => (ProjectNominalVariantPayload::Unit, None),
                        HirEnumVariantPayload::Tuple(payload) => (
                            ProjectNominalVariantPayload::Tuple(*payload),
                            Some(type_span(module, *payload)),
                        ),
                        HirEnumVariantPayload::Record(fields) => {
                            let payload_source = nominal_member_span(
                                module,
                                owner,
                                HirDeclarationSourceRole::EnumVariant {
                                    variant: ordinal,
                                    part: HirNominalMemberSourcePart::Payload,
                                },
                            );
                            let fields = fields
                                .iter()
                                .enumerate()
                                .map(|(field, field_value)| {
                                    let field = u32::try_from(field)
                                        .expect("nominal member limit fits u32");
                                    let whole = nominal_member_span(
                                        module,
                                        owner,
                                        HirDeclarationSourceRole::EnumVariantField {
                                            variant: ordinal,
                                            field,
                                            part: HirNominalMemberSourcePart::Whole,
                                        },
                                    );
                                    let field_name_source = nominal_member_span(
                                        module,
                                        owner,
                                        HirDeclarationSourceRole::EnumVariantField {
                                            variant: ordinal,
                                            field,
                                            part: HirNominalMemberSourcePart::Name,
                                        },
                                    );
                                    Ok(ProjectNominalField {
                                        name: required_name(
                                            field_value.name(),
                                            &field_name_source,
                                        )?,
                                        ty: field_value.ty(),
                                        source: ProjectNominalFieldSource {
                                            whole,
                                            name: field_name_source,
                                        },
                                    })
                                })
                                .collect::<Result<Vec<_>, ProjectNominalDeclarationError>>()?
                                .into_boxed_slice();
                            (
                                ProjectNominalVariantPayload::Record(fields),
                                Some(payload_source),
                            )
                        }
                    };
                    Ok(ProjectNominalVariant {
                        name: required_name(variant.name(), &name_source)?,
                        payload,
                        source: ProjectNominalVariantSource {
                            whole: variant_whole,
                            name: name_source,
                            payload: payload_source,
                        },
                    })
                })
                .collect::<Result<Vec<_>, ProjectNominalDeclarationError>>()?
                .into_boxed_slice(),
        },
        NominalHir::TypeAlias(item) => ProjectNominalBody::TypeAlias {
            target: item.target(),
        },
        NominalHir::Action(item) => ProjectNominalBody::Struct {
            fields: build_action_fields(item, module)?,
        },
    };

    Ok(ProjectNominalDeclaration {
        id: ProjectNominalDeclarationId {
            world,
            revision,
            module: module_path.clone(),
            kind: hir.kind(),
            owner_path: hir.owner_path(),
            name,
        },
        owner,
        visibility,
        type_parameters,
        where_predicates,
        invariant: match hir {
            NominalHir::Struct(item) => item.invariant(),
            _ => None,
        },
        body,
        source: ProjectNominalDeclarationSource {
            whole,
            name: name_source,
            generics,
        },
    })
}

fn build_action_fields(
    item: &HirActionDeclaration,
    module: NominalModuleView<'_, '_>,
) -> Result<Box<[ProjectNominalField]>, ProjectNominalDeclarationError> {
    item.parameters()
        .iter()
        .enumerate()
        .map(|(ordinal, parameter)| {
            let source = module
                .pattern_source(parameter.pattern())
                .expect("an authored Action parameter owns its original pattern span");
            let invalid = || ProjectNominalDeclarationError::InvalidActionParameter {
                parameter: u32::try_from(ordinal).expect("nominal member limit fits u32"),
                source: source.clone(),
            };
            let Some(HirPatternKind::Binding(HirPatternBinding::Bound { name, local })) = module
                .resolve_pattern(parameter.pattern())
                .map(HirPattern::kind)
            else {
                return Err(invalid());
            };
            if parameter.kind() != HirParameterKind::Fixed
                || parameter.locals() != [*local]
                || parameter.default().is_some()
                || !module.resolve_local(*local).is_some_and(|binding| {
                    binding.scope() == item.callable_scope()
                        && !binding.is_mutable_binding()
                        && !binding.is_poisoned()
                        && binding.name() == name
                })
            {
                return Err(invalid());
            }
            let name = ModuleSegment::new(name.as_str()).map_err(|reason| {
                ProjectNominalDeclarationError::InvalidName {
                    source: source.clone(),
                    reason,
                }
            })?;
            let ty_source = type_span(module, parameter.ty());
            let whole = module
                .document()
                .span(SourceRange::new(
                    source.range().start(),
                    ty_source.range().end(),
                ))
                .expect("Action parameter anchors belong to the original document");
            Ok(ProjectNominalField {
                name,
                ty: parameter.ty(),
                source: ProjectNominalFieldSource {
                    whole,
                    name: source,
                },
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Vec::into_boxed_slice)
}

fn build_type_parameters(
    hir: NominalHir<'_>,
    module: NominalModuleView<'_, '_>,
    owner: ItemId,
) -> Result<Box<[ProjectNominalTypeParameter]>, ProjectNominalDeclarationError> {
    let mut parameters = Vec::with_capacity(hir.generic_parameters().len());
    let mut names = BTreeMap::<ModuleSegment, SourceSpan>::new();
    for (ordinal, parameter) in hir.generic_parameters().iter().enumerate() {
        let ordinal = u16::try_from(ordinal).expect("nominal generic limit fits u16");
        let whole = nominal_member_span(
            module,
            owner,
            HirDeclarationSourceRole::GenericParameter {
                ordinal: ordinal.into(),
            },
        );
        let HirGenericParameter::Type { name, bounds } = parameter else {
            return Err(
                ProjectNominalDeclarationError::UnsupportedLifetimeParameter { source: whole },
            );
        };
        let name_source = nominal_member_span(
            module,
            owner,
            HirDeclarationSourceRole::GenericParameterName {
                ordinal: ordinal.into(),
            },
        );
        let name = required_name(name, &name_source)?;
        if let Some(first) = names.insert(name.clone(), name_source.clone()) {
            return Err(ProjectNominalDeclarationError::DuplicateTypeParameter {
                name,
                first,
                duplicate: name_source,
            });
        }
        parameters.push(ProjectNominalTypeParameter {
            ordinal,
            name,
            bounds: bounds.clone(),
            source: ProjectNominalTypeParameterSource {
                whole,
                name: name_source,
            },
        });
    }
    Ok(parameters.into_boxed_slice())
}

fn required_name(
    name: &HirRequiredName,
    source: &SourceSpan,
) -> Result<ModuleSegment, ProjectNominalDeclarationError> {
    let name = name
        .resolved()
        .ok_or_else(|| ProjectNominalDeclarationError::RecoveredName {
            source: source.clone(),
        })?;
    ModuleSegment::new(name.as_str()).map_err(|reason| {
        ProjectNominalDeclarationError::InvalidName {
            source: source.clone(),
            reason,
        }
    })
}

fn item_span(module: NominalModuleView<'_, '_>, owner: ItemId) -> SourceSpan {
    item_component_span(
        module,
        owner,
        HirItemSourceRole::Declaration(HirDeclarationSourceRole::Whole),
    )
    .expect("source-backed final HIR item owns an authored whole span")
}

fn item_component_span(
    module: NominalModuleView<'_, '_>,
    owner: ItemId,
    role: HirItemSourceRole,
) -> Option<SourceSpan> {
    module.item_source(owner, role)
}

fn nominal_member_span(
    module: NominalModuleView<'_, '_>,
    owner: ItemId,
    role: HirDeclarationSourceRole,
) -> SourceSpan {
    item_component_span(module, owner, HirItemSourceRole::Declaration(role))
        .expect("source-backed nominal member owns an exact authored span")
}

fn type_span(module: NominalModuleView<'_, '_>, owner: TypeId) -> SourceSpan {
    module
        .type_source(owner, HirTypeSourceRole::Whole)
        .expect("authored nominal type identity requires a source span")
}

fn type_graph_count(module: NominalModuleView<'_, '_>, roots: Vec<TypeId>) -> u64 {
    let mut seen = BTreeSet::new();
    let mut pending = roots;
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(kind) = module.resolve_type(id) else {
            continue;
        };
        match kind {
            HirTypeKind::Tuple(children) | HirTypeKind::Choice(children) => {
                pending.extend_from_slice(children);
            }
            HirTypeKind::Function(function) => {
                pending.extend_from_slice(function.parameters());
                pending.push(function.return_type());
            }
            HirTypeKind::Generic(generic) => pending.extend_from_slice(generic.arguments()),
            HirTypeKind::TraitBound(bound) => {
                pending.extend_from_slice(bound.arguments());
                pending.extend(
                    bound
                        .associated()
                        .iter()
                        .map(HirAssociatedTypeBinding::value),
                );
            }
            HirTypeKind::Projection(projection) => pending.push(projection.subject()),
            HirTypeKind::Reference(reference) => pending.push(reference.referent()),
            HirTypeKind::Slice(element) => pending.push(*element),
            HirTypeKind::Never
            | HirTypeKind::ConstInt(_)
            | HirTypeKind::Path(_)
            | HirTypeKind::Recovery(_) => {}
        }
    }
    u64::try_from(seen.len()).unwrap_or(u64::MAX)
}

fn check_limit(
    kind: ProjectSymbolLimitKind,
    observed: impl TryInto<u64>,
    maximum: u64,
    source: &SourceSpan,
) -> Result<(), ProjectNominalDeclarationError> {
    let observed = observed.try_into().unwrap_or(u64::MAX);
    if observed > maximum {
        return Err(ProjectNominalDeclarationError::Limit {
            kind,
            observed,
            maximum,
            source: source.clone(),
        });
    }
    Ok(())
}
