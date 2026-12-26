//! Shared exact-source validation for final callable item records.

use std::collections::{BTreeMap, BTreeSet};

use arcweft_lang_syntax::attachment::{
    AttachedCallableContentParameter, AttachedCallableContractClause, AttachedCallableContractKind,
    AttachedCallableParameter, AttachedCallableParameterKind, AttachedContentPresenceSyntax,
    AttachedContentRoleSyntax, AttachedFixedParameterGroup, SyntaxNodeId,
};
use arcweft_lang_syntax::grammar::SyntaxKind;
use arcweft_lang_syntax::incremental::ParsedSource;
use arcweft_source::SourceSpan;

use crate::expr::HirExpressionChildOwnership;
use crate::identity::{
    ExprId, ItemId, LocalGeneration, LocalId, ScopeId, SyntheticKey, SyntheticOwner, SyntheticRole,
    TypeId,
};
use crate::item::{
    HirAttachedContentPresence, HirAttachedContentRole, HirCallableAttachedContentParameter,
    HirContractOperandList, HirFunctionParameterGroup, HirParameter, HirParameterKind,
};
use crate::scope::{HirLocalKind, HirPatternBindingPolicy, HirScope, HirScopeKind, HirScopeOwner};
use crate::slot::{HirOrigin, SlotSnapshot};
use crate::source_index::HirSourceSite;
use crate::source_index::block_projection::{
    BlockValidationArenas, source_expression_matches, source_owner_matches,
};
use crate::source_index::control_projection::canonical_pattern_locals;
use crate::source_index::pattern_projection::{BindingLocalValidation, binding_locals_match};

use super::{ItemValidationContext, slot_is_poisoned, type_owner_matches};

#[derive(Clone, Copy)]
pub(super) struct CallableScopeSource<'a> {
    pub syntax: SyntaxNodeId,
    pub item: &'a SourceSpan,
    pub requires: &'a SourceSpan,
    pub ensures: &'a SourceSpan,
}

#[derive(Clone, Copy)]
pub(super) struct CallableScopeIds {
    pub item: ScopeId,
    pub callable: ScopeId,
    pub requires: ScopeId,
    pub ensures: ScopeId,
}

pub(super) fn contract_scopes_match(
    owner: ItemId,
    source: CallableScopeSource<'_>,
    ids: CallableScopeIds,
    parsed: &ParsedSource,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    let Ok(callable) = arenas.scopes.resolve_prepared(slots, ids.callable) else {
        return false;
    };
    let Ok(requires) = arenas.scopes.resolve_prepared(slots, ids.requires) else {
        return false;
    };
    let Ok(ensures) = arenas.scopes.resolve_prepared(slots, ids.ensures) else {
        return false;
    };
    let Ok(requires_key) = SyntheticKey::try_new(
        SyntheticOwner::Item(owner),
        SyntheticRole::ContractRequiresScope,
        0,
    ) else {
        return false;
    };
    let Ok(ensures_key) = SyntheticKey::try_new(
        SyntheticOwner::Item(owner),
        SyntheticRole::ContractEnsuresScope,
        0,
    ) else {
        return false;
    };
    let Ok(requires_site) = HirSourceSite::from_attached_span(parsed.document(), source.requires)
    else {
        return false;
    };
    let Ok(ensures_site) = HirSourceSite::from_attached_span(parsed.document(), source.ensures)
    else {
        return false;
    };
    let synthetic_scope_matches = |scope, key: &SyntheticKey, site: &HirSourceSite| {
        slots.resolve_prepared(scope).is_ok_and(|metadata| {
            matches!(metadata.origin(), HirOrigin::Synthetic(actual) if actual == key)
                && metadata.source_site() == site
        })
    };

    source_owner_matches(
        slots,
        ids.callable,
        source.syntax,
        &HirSourceSite::Span(source.item.clone()),
    ) && callable.kind() == HirScopeKind::Callable
        && callable.parent() == Some(ids.item)
        && callable.owner() == &HirScopeOwner::Item(owner)
        && callable
            .children()
            .starts_with(&[ids.requires, ids.ensures])
        && arenas
            .scopes
            .resolve_prepared(slots, ids.item)
            .is_ok_and(|scope| scope.children().contains(&ids.callable))
        && synthetic_scope_matches(ids.requires, &requires_key, &requires_site)
        && synthetic_scope_matches(ids.ensures, &ensures_key, &ensures_site)
        && requires.kind() == HirScopeKind::ContractRequires
        && requires.parent() == Some(ids.callable)
        && requires.owner() == &HirScopeOwner::Item(owner)
        && requires.locals().is_empty()
        && scope_locals_are_exact(ids.requires, &[], slots, arenas)
        && ensures.kind() == HirScopeKind::ContractEnsures
        && ensures.parent() == Some(ids.callable)
        && ensures.owner() == &HirScopeOwner::Item(owner)
}

pub(super) fn item_callable_scope_matches(
    owner: ItemId,
    item_scope: ScopeId,
    callable_scope: ScopeId,
    syntax: SyntaxNodeId,
    source: &SourceSpan,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    source_owner_matches(
        slots,
        callable_scope,
        syntax,
        &HirSourceSite::Span(source.clone()),
    ) && arenas
        .scopes
        .resolve_prepared(slots, callable_scope)
        .is_ok_and(|scope| {
            scope.kind() == HirScopeKind::Callable
                && scope.parent() == Some(item_scope)
                && scope.owner() == &HirScopeOwner::Item(owner)
        })
        && arenas
            .scopes
            .resolve_prepared(slots, item_scope)
            .is_ok_and(|scope| scope.children().contains(&callable_scope))
}

/// Confirms that one item owns exactly the source-ordered callable scopes
/// projected by its inline members.
///
/// Direct child scopes may also belong to expressions in an item or member
/// prefix, so the source-ordered row filters those children by owner. The
/// arena-wide comparison is intentionally broader: after excluding the item
/// scope itself, these inline callable families admit no other scope owned by
/// the enclosing item anywhere in its subtree. This prevents an unreferenced
/// second body/callable scope from hiding below a valid method scope.
pub(super) fn item_owned_callable_scopes_are_exact(
    owner: ItemId,
    item_scope: ScopeId,
    expected: &[ScopeId],
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    let expected_set = expected.iter().copied().collect::<BTreeSet<_>>();
    if expected_set.len() != expected.len() {
        return false;
    }
    let Ok(item_scope_payload) = arenas.scopes.resolve_prepared(slots, item_scope) else {
        return false;
    };
    let source_ordered = item_scope_payload
        .children()
        .iter()
        .copied()
        .filter(|scope| {
            arenas
                .scopes
                .resolve_prepared(slots, *scope)
                .is_ok_and(|payload| {
                    payload.parent() == Some(item_scope)
                        && payload.owner() == &HirScopeOwner::Item(owner)
                })
        })
        .collect::<Vec<_>>();
    let Ok(all_scopes) = arenas.scopes.try_iter_prepared(slots) else {
        return false;
    };
    let item_owned = all_scopes
        .filter_map(|(scope, payload)| {
            (scope != item_scope && payload.owner() == &HirScopeOwner::Item(owner)).then_some(scope)
        })
        .collect::<BTreeSet<_>>();
    source_ordered == expected && item_owned == expected_set
}

/// Confirms that a scope's stored children are the complete backlink set in
/// strict source order. This spans child-owner kinds so an item or callable
/// cannot reorder method scopes around expression-owned scopes while retaining
/// individually valid children.
pub(super) fn scope_children_are_exact_in_source_order(
    scope: ScopeId,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    let Ok(payload) = arenas.scopes.resolve_prepared(slots, scope) else {
        return false;
    };
    let expected = payload.children().iter().copied().collect::<BTreeSet<_>>();
    if expected.len() != payload.children().len() {
        return false;
    }
    let mut previous = None;
    for child in payload.children() {
        let Ok(metadata) = slots.resolve_prepared(*child) else {
            return false;
        };
        let current = source_order_key(metadata.source_site());
        if previous.is_some_and(|previous| previous >= current) {
            return false;
        }
        previous = Some(current);
    }
    let Ok(scopes) = arenas.scopes.try_iter_prepared(slots) else {
        return false;
    };
    let actual = scopes
        .filter_map(|(candidate, payload)| (payload.parent() == Some(scope)).then_some(candidate))
        .collect::<BTreeSet<_>>();
    expected == actual
}

fn source_order_key(site: &HirSourceSite) -> (usize, usize) {
    match site {
        HirSourceSite::Span(span) => (span.range().start(), span.range().end()),
        HirSourceSite::Insertion(insertion) => (insertion.offset(), insertion.offset()),
    }
}

pub(super) struct ParameterState {
    pub missing_type: bool,
    pub recovered: bool,
}

pub(super) struct AttachedContentState {
    pub recovered: bool,
}

pub(super) fn attached_content_matches(
    attached: Option<&AttachedCallableContentParameter>,
    retained: Option<HirCallableAttachedContentParameter>,
    callable_scope: ScopeId,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> Option<AttachedContentState> {
    let (Some(attached), Some(retained)) = (attached, retained) else {
        return (attached.is_none() && retained.is_none())
            .then_some(AttachedContentState { recovered: false });
    };
    let binding = retained.binding();
    let source_name = attached.binding().value()?.as_str();
    let local = arenas.locals.resolve_prepared(slots, binding).ok()?;
    if !source_owner_matches(
        slots,
        binding,
        attached.binding().syntax().id(),
        &HirSourceSite::Span(attached.binding().syntax().source_span()),
    ) || local.scope() != callable_scope
        || local.kind() != HirLocalKind::Parameter
        || local.name().as_str() != source_name
        || local.pattern().is_some()
        || local.annotation().is_some()
        || local.is_mutable_binding()
    {
        return None;
    }
    let role_matches = matches!(
        (attached.role(), retained.role()),
        (
            AttachedContentRoleSyntax::InlineContent,
            HirAttachedContentRole::Inline
        ) | (
            AttachedContentRoleSyntax::RichContent,
            HirAttachedContentRole::Rich
        ) | (
            AttachedContentRoleSyntax::DialogueContent,
            HirAttachedContentRole::Dialogue
        )
    );
    if !role_matches {
        return None;
    }
    let default_matches = match (attached.presence(), retained.presence()) {
        (AttachedContentPresenceSyntax::Required, HirAttachedContentPresence::Required)
        | (AttachedContentPresenceSyntax::Optional { .. }, HirAttachedContentPresence::Optional) => {
            true
        }
        (
            AttachedContentPresenceSyntax::Defaulted { value, .. },
            HirAttachedContentPresence::Defaulted { value: retained },
        ) => source_expression_matches(slots, arenas.expressions, retained, value, callable_scope),
        _ => false,
    };
    default_matches.then_some(AttachedContentState {
        recovered: attached.has_recovery()
            || local.is_poisoned()
            || retained
                .presence()
                .default_value()
                .is_some_and(|value| slot_is_poisoned(slots, value)),
    })
}

#[derive(Clone, Copy)]
pub(super) enum ParameterSurfacePolicy {
    Function,
    FixedOnly,
    FixedWithDefaults,
}

pub(super) fn function_parameter_groups_match(
    attached: &[AttachedFixedParameterGroup],
    retained: &[HirFunctionParameterGroup],
    callable_scope: ScopeId,
    policy: HirPatternBindingPolicy,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
    block_arenas: &BlockValidationArenas<'_>,
    attached_content_local: Option<LocalId>,
) -> Option<ParameterState> {
    if attached.len() != retained.len() {
        return None;
    }
    for (group_position, (attached, retained)) in attached.iter().zip(retained).enumerate() {
        if usize::from(attached.source_ordinal()) != group_position
            || attached.parameters().len() != retained.parameters().len()
            || attached
                .parameters()
                .iter()
                .enumerate()
                .any(|(parameter_position, parameter)| {
                    usize::from(parameter.group_ordinal()) != group_position
                        || usize::from(parameter.parameter_ordinal()) != parameter_position
                })
        {
            return None;
        }
    }
    parameters_match(
        attached
            .iter()
            .flat_map(AttachedFixedParameterGroup::parameters),
        attached
            .iter()
            .any(AttachedFixedParameterGroup::has_recovery),
        ParameterSurfacePolicy::Function,
        retained
            .iter()
            .flat_map(HirFunctionParameterGroup::parameters),
        callable_scope,
        policy,
        slots,
        arenas,
        block_arenas,
        attached_content_local,
    )
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "one parameter projection validates surface policy, typed patterns, locals, scope, source order, and recovery together"
)]
pub(super) fn parameters_match<'a, 'b>(
    attached: impl IntoIterator<Item = &'a AttachedCallableParameter>,
    group_has_recovery: bool,
    surface: ParameterSurfacePolicy,
    retained: impl IntoIterator<Item = &'b HirParameter>,
    callable_scope: ScopeId,
    policy: HirPatternBindingPolicy,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
    block_arenas: &BlockValidationArenas<'_>,
    attached_content_local: Option<LocalId>,
) -> Option<ParameterState> {
    let attached = attached.into_iter().collect::<Vec<_>>();
    let retained = retained.into_iter().collect::<Vec<_>>();
    if attached.len() != retained.len() {
        return None;
    }
    let mut expected_locals = Vec::new();
    let mut generations = BTreeMap::new();
    let mut missing_type = false;
    let mut recovered = group_has_recovery;
    for (position, (attached, retained)) in attached.into_iter().zip(retained).enumerate() {
        let surface_recovery = match surface {
            ParameterSurfacePolicy::Function => {
                let kind_matches = matches!(
                    (attached.kind(), retained.kind()),
                    (
                        AttachedCallableParameterKind::Fixed,
                        HirParameterKind::Fixed
                    ) | (
                        AttachedCallableParameterKind::ExtensionReceiver,
                        HirParameterKind::ExtensionReceiver
                    ) | (
                        AttachedCallableParameterKind::Rest { .. },
                        HirParameterKind::RestPositional
                    )
                );
                let default_matches = match (attached.default(), retained.default()) {
                    (None, None) => true,
                    (Some(attached), Some(retained)) => source_expression_matches(
                        slots,
                        block_arenas.expressions,
                        retained,
                        attached.value(),
                        callable_scope,
                    ),
                    _ => false,
                };
                if !kind_matches || !default_matches {
                    return None;
                }
                retained
                    .default()
                    .is_some_and(|default| slot_is_poisoned(slots, default))
            }
            ParameterSurfacePolicy::FixedOnly => {
                if retained.kind() != HirParameterKind::Fixed || retained.default().is_some() {
                    return None;
                }
                attached.is_rest() || attached.default().is_some()
            }
            ParameterSurfacePolicy::FixedWithDefaults => {
                if retained.kind() != HirParameterKind::Fixed {
                    return None;
                }
                let default_matches = match (attached.default(), retained.default()) {
                    (None, None) => true,
                    (Some(attached), Some(retained)) => source_expression_matches(
                        slots,
                        block_arenas.expressions,
                        retained,
                        attached.value(),
                        callable_scope,
                    ),
                    _ => false,
                };
                if !default_matches {
                    return None;
                }
                attached.is_rest()
                    || retained
                        .default()
                        .is_some_and(|default| slot_is_poisoned(slots, default))
            }
        };
        if usize::from(attached.source_ordinal()) != position
            || !source_owner_matches(
                slots,
                retained.pattern(),
                attached.pattern().id(),
                &HirSourceSite::Span(attached.pattern().whole_source_span()),
            )
            || !type_owner_matches(retained.ty(), attached.ty(), slots)
        {
            return None;
        }
        let pattern = arenas
            .patterns
            .resolve_prepared(slots, retained.pattern())
            .ok()?;
        let ty = arenas.types.resolve_prepared(slots, retained.ty()).ok()?;
        if pattern.scope() != callable_scope || ty.scope() != callable_scope {
            return None;
        }
        let locals = canonical_pattern_locals(
            slots,
            block_arenas,
            retained.pattern(),
            retained.pattern(),
            callable_scope,
        )?;
        let local_ids = locals.iter().map(|local| local.local).collect::<Vec<_>>();
        let mut local_validation = BindingLocalValidation::new(
            callable_scope,
            policy,
            &mut generations,
            slots,
            arenas.patterns,
            arenas.locals,
        );
        if retained.locals() != local_ids
            || !binding_locals_match(attached.pattern(), &locals, &mut local_validation)
        {
            return None;
        }
        expected_locals.extend(local_ids);
        missing_type |=
            ty.is_poisoned() && attached.ty().syntax().kind() == SyntaxKind::MissingType;
        recovered |= local_validation.is_poisoned()
            || pattern.is_poisoned()
            || ty.is_poisoned()
            || attached.has_recovery()
            || surface_recovery;
    }
    if let Some(local) = attached_content_local {
        expected_locals.push(local);
    }
    let callable = arenas.scopes.resolve_prepared(slots, callable_scope).ok()?;
    if callable.locals() != expected_locals
        || !scope_locals_are_exact(callable_scope, &expected_locals, slots, arenas)
    {
        return None;
    }
    Some(ParameterState {
        missing_type,
        recovered,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "the contract validator compares one exact attached clause list with all typed require, ensure, effect, and scope owners"
)]
pub(super) fn contracts_match(
    attached: &[AttachedCallableContractClause],
    mut retained_requires: impl Iterator<Item = crate::item::HirContractCondition>,
    mut retained_ensures: impl Iterator<Item = crate::item::HirContractCondition>,
    retained_effects: &[HirContractOperandList],
    requires_scope: ScopeId,
    ensures_scope: ScopeId,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> Option<bool> {
    let mut requires_position = 0_usize;
    let mut ensures_position = 0_usize;
    let mut effects_position = 0_usize;
    let mut recovered = false;
    for (source_position, clause) in attached.iter().enumerate() {
        if usize::from(clause.source_ordinal()) != source_position {
            return None;
        }
        let (retained, scope, family_position, condition) = match clause.kind() {
            AttachedCallableContractKind::Requires { condition, .. } => {
                let retained = retained_requires.next()?;
                let family_position = requires_position;
                requires_position += 1;
                (retained, requires_scope, family_position, condition)
            }
            AttachedCallableContractKind::Ensures { condition, .. } => {
                let retained = retained_ensures.next()?;
                let family_position = ensures_position;
                ensures_position += 1;
                (retained, ensures_scope, family_position, condition)
            }
            AttachedCallableContractKind::Effects { operands, .. } => {
                let retained = retained_effects.get(effects_position)?;
                let family_position = effects_position;
                effects_position += 1;
                if usize::from(clause.family_ordinal()) != family_position
                    || retained.operands().len() != operands.len()
                {
                    return None;
                }
                for (retained, attached) in retained.operands().iter().zip(operands) {
                    if !source_expression_matches(
                        slots,
                        arenas.expressions,
                        *retained,
                        attached,
                        requires_scope,
                    ) {
                        return None;
                    }
                    recovered |=
                        attached.projection().has_recovery() || slot_is_poisoned(slots, *retained);
                }
                recovered |= clause.has_recovery();
                continue;
            }
        };
        if usize::from(clause.family_ordinal()) != family_position
            || retained.mode() != crate::item::HirContractMode::from(clause.mode())
            || !source_expression_matches(
                slots,
                arenas.expressions,
                retained.expression(),
                condition,
                scope,
            )
        {
            return None;
        }
        recovered |= clause.has_recovery() || slot_is_poisoned(slots, retained.expression());
    }
    (retained_requires.next().is_none()
        && retained_ensures.next().is_none()
        && effects_position == retained_effects.len())
    .then_some(recovered)
}

pub(super) fn postcondition_result_matches(
    expected_source: Option<SourceSpan>,
    ensures_scope_id: ScopeId,
    return_type: Option<TypeId>,
    parsed: &ParsedSource,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    let Ok(ensures_scope) = arenas.scopes.resolve_prepared(slots, ensures_scope_id) else {
        return false;
    };
    match expected_source {
        None => {
            ensures_scope.locals().is_empty()
                && scope_locals_are_exact(ensures_scope_id, &[], slots, arenas)
        }
        Some(source) => {
            let [local] = ensures_scope.locals() else {
                return false;
            };
            let Ok(key) = SyntheticKey::try_new(
                SyntheticOwner::Scope(ensures_scope_id),
                SyntheticRole::PostconditionResult,
                0,
            ) else {
                return false;
            };
            let Ok(site) = HirSourceSite::from_attached_span(parsed.document(), &source) else {
                return false;
            };
            let Ok(metadata) = slots.resolve_prepared(*local) else {
                return false;
            };
            let Ok(payload) = arenas.locals.resolve_prepared(slots, *local) else {
                return false;
            };
            matches!(metadata.origin(), HirOrigin::Synthetic(actual) if *actual == key)
                && metadata.source_site() == &site
                && payload.scope() == ensures_scope_id
                && payload.kind() == HirLocalKind::PostconditionResult
                && payload.name().as_str() == "result"
                && payload.generation() == LocalGeneration::FIRST
                && payload.pattern().is_none()
                && payload.annotation() == return_type
                && !payload.is_mutable_binding()
                && !payload.is_poisoned()
                && scope_locals_are_exact(ensures_scope_id, &[*local], slots, arenas)
        }
    }
}

pub(super) fn direct_children_are_exact(
    callable_scope: ScopeId,
    requires_scope: ScopeId,
    ensures_scope: ScopeId,
    item_body_scope: ScopeId,
    callable: &HirScope,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    direct_children_with_default_expressions_are_exact(
        callable_scope,
        requires_scope,
        ensures_scope,
        Some(item_body_scope),
        &[],
        callable,
        slots,
        arenas,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "callable child validation compares one fixed scope prefix with typed default roots and the same arena snapshot"
)]
pub(super) fn direct_children_with_default_expressions_are_exact(
    callable_scope: ScopeId,
    requires_scope: ScopeId,
    ensures_scope: ScopeId,
    item_body_scope: Option<ScopeId>,
    default_roots: &[ExprId],
    callable: &HirScope,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    let fixed = [Some(requires_scope), Some(ensures_scope), item_body_scope];
    let fixed = fixed.into_iter().flatten().collect::<Vec<_>>();
    let Some(default_children) = callable.children().get(fixed.len()..) else {
        return false;
    };
    if callable.children().get(..fixed.len()) != Some(fixed.as_slice()) {
        return false;
    }

    let mut pending = default_roots.to_vec();
    let mut default_expressions = BTreeSet::new();
    while let Some(expression) = pending.pop() {
        if default_expressions.contains(&expression) {
            continue;
        }
        let Ok(payload) = arenas.expressions.resolve_prepared(slots, expression) else {
            return false;
        };
        if payload.scope() != callable_scope {
            continue;
        }
        default_expressions.insert(expression);
        let Ok(edges) = payload.kind().try_child_edges() else {
            return false;
        };
        pending.extend(edges.into_iter().filter_map(|edge| {
            (edge.ownership() == HirExpressionChildOwnership::Owning).then_some(edge.child())
        }));
    }
    if !default_children.iter().copied().all(|child| {
        arenas.scopes.resolve_prepared(slots, child).is_ok_and(|scope| {
            matches!(scope.owner(), HirScopeOwner::Expr(owner) if default_expressions.contains(owner))
        })
    }) {
        return false;
    }
    let source_ordered_children = callable.children().iter().copied().collect::<BTreeSet<_>>();
    if source_ordered_children.len() != callable.children().len()
        || !callable.children().iter().copied().all(|child| {
            arenas
                .scopes
                .resolve_prepared(slots, child)
                .is_ok_and(|payload| payload.parent() == Some(callable_scope))
        })
    {
        return false;
    }
    let Ok(scopes) = arenas.scopes.try_iter_prepared(slots) else {
        return false;
    };
    let backlinked_children = scopes
        .filter_map(|(scope, payload)| (payload.parent() == Some(callable_scope)).then_some(scope))
        .collect::<BTreeSet<_>>();
    source_ordered_children == backlinked_children
}

#[allow(
    clippy::too_many_arguments,
    reason = "the body-scope validator compares one exact item, callable/body scope pair, syntax owner, source site, and arena context"
)]
pub(super) fn item_body_scope_matches(
    owner: ItemId,
    callable_scope: ScopeId,
    body_scope: ScopeId,
    expected_kind: HirScopeKind,
    body_syntax: SyntaxNodeId,
    body_source: SourceSpan,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    item_body_scope_matches_at_site(
        owner,
        callable_scope,
        body_scope,
        expected_kind,
        body_syntax,
        HirSourceSite::Span(body_source),
        slots,
        arenas,
    )
}

#[allow(
    clippy::needless_pass_by_value,
    clippy::too_many_arguments,
    reason = "the body-scope validator consumes one exact typed source site with the complete owner and arena context"
)]
pub(super) fn item_body_scope_matches_at_site(
    owner: ItemId,
    callable_scope: ScopeId,
    body_scope: ScopeId,
    expected_kind: HirScopeKind,
    body_syntax: SyntaxNodeId,
    body_source: HirSourceSite,
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    source_owner_matches(slots, body_scope, body_syntax, &body_source)
        && arenas
            .scopes
            .resolve_prepared(slots, body_scope)
            .is_ok_and(|payload| {
                payload.kind() == expected_kind
                    && payload.parent() == Some(callable_scope)
                    && payload.owner() == &HirScopeOwner::Item(owner)
            })
}

pub(super) fn scope_locals_are_exact(
    scope: ScopeId,
    expected: &[LocalId],
    slots: &SlotSnapshot,
    arenas: &ItemValidationContext<'_>,
) -> bool {
    let expected_len = expected.len();
    let expected = expected.iter().copied().collect::<BTreeSet<_>>();
    if expected.len() != expected_len {
        return false;
    }
    let Ok(locals) = arenas.locals.try_iter_prepared(slots) else {
        return false;
    };
    let actual = locals
        .filter_map(|(local, payload)| (payload.scope() == scope).then_some(local))
        .collect::<BTreeSet<_>>();
    actual == expected
}
