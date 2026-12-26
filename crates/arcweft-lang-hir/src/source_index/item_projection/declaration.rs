//! Source projection for ordinary named declaration items.

use arcweft_lang_syntax::attachment::{
    AttachedEnumVariantPayload, AttachedGenericParameterGroup, AttachedWhereClause, TypedItemNode,
};
use arcweft_lang_syntax::incremental::ParsedSource;
use arcweft_source::SourceSpan;

use crate::identity::{ItemId, SyntheticOwner};
use crate::item::{HirEnumVariantPayload, HirItemKind};
use crate::source_index::{
    HirDeclarationSourceRole, HirItemSourceRole, HirNominalMemberSourcePart,
    HirSourceCommitInvariantError, HirSourceIndex, HirSourceQuery, HirSourceQueryError,
    HirSourceRequirement, HirSourceSite, StagedHirSourceIndex,
};

impl StagedHirSourceIndex {
    /// Stages the exact required-name component for one admitted declaration.
    ///
    /// The declaration whole remains on the item slot. Named declaration
    /// families pass through this one dispatch, so no family-specific source
    /// table or later source-name reconstruction exists.
    #[allow(
        clippy::result_large_err,
        reason = "declaration staging failures preserve complete typed owner, role, and source evidence"
    )]
    pub(crate) fn stage_attached_declaration(
        &mut self,
        parsed: &ParsedSource,
        owner: ItemId,
        attached: &TypedItemNode,
        retained: &HirItemKind,
    ) -> Result<(), HirSourceCommitInvariantError> {
        self.ensure_open()?;
        if !is_declaration_syntax(attached) && !is_declaration_kind(retained) {
            return Ok(());
        }
        if attached.snapshot_id() != parsed.snapshot_id() {
            return self.reject(HirSourceCommitInvariantError::WrongSyntaxSnapshot {
                expected: parsed.snapshot_id().clone(),
                actual: attached.snapshot_id().clone(),
            });
        }
        let Some(components) = declaration_component_sources(owner, attached, retained)? else {
            return self.reject(
                HirSourceCommitInvariantError::AttachedPayloadFamilyMismatch {
                    owner: SyntheticOwner::Item(owner),
                },
            );
        };
        for (role, span) in components {
            let query = declaration_query(owner, role);
            let Some(span) = span else {
                self.require(&query, HirSourceRequirement::Optional)?;
                continue;
            };
            self.require(&query, HirSourceRequirement::Required)?;
            let site = match HirSourceSite::from_attached_span(parsed.document(), &span) {
                Ok(site) => site,
                Err(error) => return self.reject(error.into()),
            };
            self.stage(&query, site)?;
        }
        Ok(())
    }
}

impl HirItemKind {
    fn declaration_generics(
        &self,
    ) -> Option<(
        &[crate::item::HirGenericParameter],
        &[crate::item::HirWherePredicate],
    )> {
        Some(match self {
            Self::Function(item) => (item.generic_parameters(), item.where_predicates()),
            Self::Predicate(item) => (item.generic_parameters(), item.where_predicates()),
            Self::Proof(item) => (item.generic_parameters(), item.where_predicates()),
            Self::Struct(item) => (item.generic_parameters(), item.where_predicates()),
            Self::Enum(item) => (item.generic_parameters(), item.where_predicates()),
            Self::TypeAlias(item) => (item.generic_parameters(), item.where_predicates()),
            Self::Trait(item) => (item.generic_parameters(), item.where_predicates()),
            _ => return None,
        })
    }

    pub(crate) fn validate_declaration_source_role(
        &self,
        owner: ItemId,
        role: HirDeclarationSourceRole,
    ) -> Result<(), HirSourceQueryError> {
        match (self, role) {
            (kind, HirDeclarationSourceRole::Whole) if admits_declaration_whole_source(kind) => {
                Ok(())
            }
            (kind, HirDeclarationSourceRole::Name) if is_declaration_kind(kind) => Ok(()),
            (kind, HirDeclarationSourceRole::GenericGroup)
                if kind.declaration_generics().is_some() =>
            {
                Ok(())
            }
            (
                kind,
                HirDeclarationSourceRole::GenericParameter { ordinal }
                | HirDeclarationSourceRole::GenericParameterName { ordinal }
                | HirDeclarationSourceRole::WherePredicate { ordinal },
            ) => {
                let Some((parameters, predicates)) = kind.declaration_generics() else {
                    return Err(HirSourceQueryError::ItemRoleNotApplicable {
                        owner,
                        role: HirItemSourceRole::Declaration(role),
                    });
                };
                let length = if matches!(role, HirDeclarationSourceRole::WherePredicate { .. }) {
                    predicates.len()
                } else {
                    parameters.len()
                };
                validate_member_ordinal(owner, role, ordinal, length)
            }
            (HirItemKind::Character(character), HirDeclarationSourceRole::PublicId)
                if !matches!(
                    character.header().public_id().origin(),
                    Some(crate::item::HirPublicIdOrigin::DerivedFromName)
                ) =>
            {
                Ok(())
            }
            (
                HirItemKind::Proof(proof),
                HirDeclarationSourceRole::ProofTrustAttribute
                | HirDeclarationSourceRole::ProofTrustReason,
            ) if proof.trust().is_directly_trusted() => Ok(()),
            (HirItemKind::Struct(item), HirDeclarationSourceRole::StructField { field, part }) => {
                if !matches!(
                    part,
                    HirNominalMemberSourcePart::Whole | HirNominalMemberSourcePart::Name
                ) {
                    return Err(HirSourceQueryError::ItemRoleNotApplicable {
                        owner,
                        role: HirItemSourceRole::Declaration(role),
                    });
                }
                validate_member_ordinal(owner, role, field, item.fields().len())
            }
            (HirItemKind::Enum(item), HirDeclarationSourceRole::EnumVariant { variant, part }) => {
                validate_member_ordinal(owner, role, variant, item.variants().len())?;
                if part == HirNominalMemberSourcePart::Payload
                    && !matches!(
                        item.variants()[usize::try_from(variant)
                            .expect("validated enum variant ordinal fits usize")]
                        .payload(),
                        HirEnumVariantPayload::Record(_)
                    )
                {
                    return Err(HirSourceQueryError::ItemRoleNotApplicable {
                        owner,
                        role: HirItemSourceRole::Declaration(role),
                    });
                }
                Ok(())
            }
            (
                HirItemKind::Enum(item),
                HirDeclarationSourceRole::EnumVariantField {
                    variant,
                    field,
                    part,
                },
            ) => {
                validate_member_ordinal(owner, role, variant, item.variants().len())?;
                let variant = &item.variants()
                    [usize::try_from(variant).expect("validated enum variant ordinal fits usize")];
                if !matches!(
                    part,
                    HirNominalMemberSourcePart::Whole | HirNominalMemberSourcePart::Name
                ) {
                    return Err(HirSourceQueryError::ItemRoleNotApplicable {
                        owner,
                        role: HirItemSourceRole::Declaration(role),
                    });
                }
                let HirEnumVariantPayload::Record(fields) = variant.payload() else {
                    return Err(HirSourceQueryError::ItemRoleNotApplicable {
                        owner,
                        role: HirItemSourceRole::Declaration(role),
                    });
                };
                validate_member_ordinal(owner, role, field, fields.len())
            }
            _ => Err(HirSourceQueryError::ItemRoleNotApplicable {
                owner,
                role: HirItemSourceRole::Declaration(role),
            }),
        }
    }
}

fn validate_member_ordinal(
    owner: ItemId,
    role: HirDeclarationSourceRole,
    ordinal: u32,
    length: usize,
) -> Result<(), HirSourceQueryError> {
    let length = u32::try_from(length).expect("nominal member limit fits u32");
    if ordinal < length {
        Ok(())
    } else {
        Err(HirSourceQueryError::ItemOrdinalOutOfBounds {
            owner,
            role: HirItemSourceRole::Declaration(role),
            length,
        })
    }
}

pub(super) fn exact_manifest(
    index: &HirSourceIndex,
    parsed: &ParsedSource,
    owner: ItemId,
    attached: &TypedItemNode,
    retained: &HirItemKind,
) -> bool {
    let Ok(expected_components) = declaration_component_sources(owner, attached, retained) else {
        return false;
    };
    let mut expected = Vec::new();
    for (role, span) in expected_components.into_iter().flatten() {
        let site = match span {
            Some(span) => {
                let Ok(site) = HirSourceSite::from_attached_span(parsed.document(), &span) else {
                    return false;
                };
                Some(site)
            }
            None => None,
        };
        expected.push((declaration_query(owner, role), site));
    }
    expected.sort_by(|left, right| left.0.cmp(&right.0));
    index.item_manifest_matches(
        owner,
        |role| matches!(role, HirItemSourceRole::Declaration(_)),
        expected.iter().map(|(query, site)| {
            let requirement = if site.is_some() {
                &HirSourceRequirement::Required
            } else {
                &HirSourceRequirement::Optional
            };
            (query, requirement)
        }),
        expected
            .iter()
            .filter_map(|(query, site)| Some((query, site.as_ref()?))),
    )
}

type DeclarationComponents = Vec<(HirDeclarationSourceRole, Option<SourceSpan>)>;

fn declaration_header(
    name: SourceSpan,
    group: Option<&AttachedGenericParameterGroup>,
    clauses: &[AttachedWhereClause],
) -> DeclarationComponents {
    use HirDeclarationSourceRole as Role;
    let mut components = vec![
        (Role::Name, Some(name)),
        (
            Role::GenericGroup,
            group.map(|group| group.syntax().source_span()),
        ),
    ];
    if let Some(group) = group {
        for (ordinal, parameter) in group.parameters().iter().enumerate() {
            let ordinal = u32::try_from(ordinal).expect("generic parameter limit fits u32");
            components.push((
                Role::GenericParameter { ordinal },
                Some(parameter.syntax().source_span()),
            ));
            components.push((
                Role::GenericParameterName { ordinal },
                Some(parameter.name().syntax().source_span()),
            ));
        }
    }
    for (ordinal, predicate) in clauses
        .iter()
        .flat_map(AttachedWhereClause::predicates)
        .enumerate()
    {
        let ordinal = u32::try_from(ordinal).expect("where predicate limit fits u32");
        components.push((
            Role::WherePredicate { ordinal },
            Some(predicate.syntax().source_span()),
        ));
    }
    components
}

#[allow(
    clippy::result_large_err,
    clippy::too_many_lines,
    reason = "one declaration-family projection owns the complete typed component-source and recovery matrix"
)]
fn declaration_component_sources(
    owner: ItemId,
    attached: &TypedItemNode,
    retained: &HirItemKind,
) -> Result<Option<DeclarationComponents>, HirSourceCommitInvariantError> {
    let result = match (attached, retained) {
        (TypedItemNode::Character(node), HirItemKind::Character(_)) => {
            node.semantics().map(|declaration| {
                let header = declaration.header();
                let mut components = vec![(
                    HirDeclarationSourceRole::Name,
                    Some(header.name().source_span()),
                )];
                if let Some(id) = header.public_id().source_span() {
                    components.push((HirDeclarationSourceRole::PublicId, Some(id)));
                }
                components
            })
        }
        (TypedItemNode::Function(node), HirItemKind::Function(_)) => {
            node.semantics().map(|declaration| {
                declaration_header(
                    declaration.name().syntax().source_span(),
                    declaration.generics(),
                    declaration.where_clauses(),
                )
            })
        }
        (TypedItemNode::Predicate(node), HirItemKind::Predicate(_)) => {
            node.semantics().map(|declaration| {
                declaration_header(
                    declaration.name().syntax().source_span(),
                    declaration.generics(),
                    declaration.where_clauses(),
                )
            })
        }
        (TypedItemNode::Proof(node), HirItemKind::Proof(proof)) => {
            node.semantics().map(|declaration| {
                let mut components = declaration_header(
                    declaration.name().syntax().source_span(),
                    declaration.generics(),
                    declaration.where_clauses(),
                );
                if proof.trust().is_directly_trusted() {
                    if let Some(source) = declaration.trust_attribute_source_span() {
                        components.push((
                            HirDeclarationSourceRole::ProofTrustAttribute,
                            Some(source.clone()),
                        ));
                    }
                    if let Some(source) = declaration.trust_reason_source_span() {
                        components.push((
                            HirDeclarationSourceRole::ProofTrustReason,
                            Some(source.clone()),
                        ));
                    }
                }
                components
            })
        }
        (TypedItemNode::Struct(node), HirItemKind::Struct(_)) => {
            node.semantics().map(|declaration| {
                let mut components = declaration_header(
                    declaration.name().syntax().source_span(),
                    declaration.generics(),
                    declaration.where_clauses(),
                );
                for (field, member) in declaration.body().fields().iter().enumerate() {
                    let field = u32::try_from(field).expect("nominal member limit fits u32");
                    components.push((
                        HirDeclarationSourceRole::StructField {
                            field,
                            part: HirNominalMemberSourcePart::Whole,
                        },
                        Some(member.syntax().source_span()),
                    ));
                    components.push((
                        HirDeclarationSourceRole::StructField {
                            field,
                            part: HirNominalMemberSourcePart::Name,
                        },
                        Some(member.name().syntax().source_span()),
                    ));
                }
                components
            })
        }
        (TypedItemNode::Enum(node), HirItemKind::Enum(_)) => node.semantics().map(|declaration| {
            let mut components = declaration_header(
                declaration.name().syntax().source_span(),
                declaration.generics(),
                declaration.where_clauses(),
            );
            for (variant, member) in declaration.body().variants().iter().enumerate() {
                let variant = u32::try_from(variant).expect("nominal member limit fits u32");
                components.push((
                    HirDeclarationSourceRole::EnumVariant {
                        variant,
                        part: HirNominalMemberSourcePart::Whole,
                    },
                    Some(member.syntax().source_span()),
                ));
                components.push((
                    HirDeclarationSourceRole::EnumVariant {
                        variant,
                        part: HirNominalMemberSourcePart::Name,
                    },
                    Some(member.name().syntax().source_span()),
                ));
                if let AttachedEnumVariantPayload::Record(record) = member.payload() {
                    components.push((
                        HirDeclarationSourceRole::EnumVariant {
                            variant,
                            part: HirNominalMemberSourcePart::Payload,
                        },
                        Some(record.source_span().clone()),
                    ));
                    for (field, member) in record.fields().iter().enumerate() {
                        let field = u32::try_from(field).expect("nominal field limit fits u32");
                        components.push((
                            HirDeclarationSourceRole::EnumVariantField {
                                variant,
                                field,
                                part: HirNominalMemberSourcePart::Whole,
                            },
                            Some(member.syntax().source_span()),
                        ));
                        components.push((
                            HirDeclarationSourceRole::EnumVariantField {
                                variant,
                                field,
                                part: HirNominalMemberSourcePart::Name,
                            },
                            Some(member.name().syntax().source_span()),
                        ));
                    }
                }
            }
            components
        }),
        (TypedItemNode::TypeAlias(node), HirItemKind::TypeAlias(_)) => {
            node.semantics().map(|declaration| {
                declaration_header(
                    declaration.name().syntax().source_span(),
                    declaration.generics(),
                    declaration.where_clauses(),
                )
            })
        }
        (TypedItemNode::Trait(node), HirItemKind::Trait(_)) => {
            node.semantics().map(|declaration| {
                declaration_header(
                    declaration.name().syntax().source_span(),
                    declaration.generics(),
                    declaration.where_clauses(),
                )
            })
        }
        _ if is_declaration_syntax(attached) || is_declaration_kind(retained) => {
            return Err(
                HirSourceCommitInvariantError::AttachedPayloadFamilyMismatch {
                    owner: SyntheticOwner::Item(owner),
                },
            );
        }
        _ => return Ok(None),
    };
    result.map(Some).map_err(
        |error| HirSourceCommitInvariantError::AttachedSyntaxAccess {
            owner: SyntheticOwner::Item(owner),
            error,
        },
    )
}

const fn declaration_query(owner: ItemId, role: HirDeclarationSourceRole) -> HirSourceQuery {
    HirSourceQuery::Item {
        owner,
        role: HirItemSourceRole::Declaration(role),
    }
}

const fn is_declaration_syntax(attached: &TypedItemNode) -> bool {
    matches!(
        attached,
        TypedItemNode::Character(_)
            | TypedItemNode::Function(_)
            | TypedItemNode::Predicate(_)
            | TypedItemNode::Proof(_)
            | TypedItemNode::Struct(_)
            | TypedItemNode::Enum(_)
            | TypedItemNode::TypeAlias(_)
            | TypedItemNode::Trait(_)
    )
}

const fn is_declaration_kind(retained: &HirItemKind) -> bool {
    matches!(
        retained,
        HirItemKind::Character(_)
            | HirItemKind::Function(_)
            | HirItemKind::Predicate(_)
            | HirItemKind::Proof(_)
            | HirItemKind::Struct(_)
            | HirItemKind::Enum(_)
            | HirItemKind::TypeAlias(_)
            | HirItemKind::Trait(_)
    )
}

const fn admits_declaration_whole_source(retained: &HirItemKind) -> bool {
    is_declaration_kind(retained) || retained.retained_header().is_some()
}
