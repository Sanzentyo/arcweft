//! Authored Choice identities and static targets shared by analysis and sealing.

use super::{ChoiceAction, ChoiceRoute, ChoiceRoutes};
use arcweft_id::PublicId;
use arcweft_lang_hir::expr::{
    HirChoiceAction, HirChoiceBranch, HirChoiceMenu, HirChoiceStep, HirExprKind,
};
use arcweft_lang_hir::leaf::HirLiteral;
use arcweft_lang_hir::{
    identity::{ExprId, ScopeId},
    leaf::{HirIdRef, HirIdRefValue},
    module::HirModule,
    scope::HirScopeOwner,
    source_index::{HirChoiceOptionSourcePart, HirExprSourceRole, HirSourceQuery},
    symbol::{
        CallableDeclarationKey, CallableDeclarationOwner, ProjectSymbolTable, ResolvedProjectSymbol,
    },
};
use arcweft_source::SourceSpan;
use std::collections::{BTreeMap, BTreeSet};

use super::{CheckedProjectItem, FinalSemanticAnalysisError};

fn checked_id(value: &str) -> Result<PublicId, FinalSemanticAnalysisError> {
    let id = PublicId::try_new(value.to_owned())
        .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
    (id.as_str().split('.').next() == Some("choice"))
        .then_some(id)
        .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
}

pub(super) fn public_id(
    symbols: &ProjectSymbolTable,
    module: &HirModule,
    mut scope: ScopeId,
    value: &HirIdRefValue,
) -> Result<PublicId, FinalSemanticAnalysisError> {
    let reference = value
        .as_resolved()
        .ok_or(FinalSemanticAnalysisError::RecoveredOwner)?;
    if let HirIdRef::Absolute(value) = reference {
        return checked_id(value.as_str());
    }
    let mut named_scopes = Vec::new();
    let item = loop {
        let node = module
            .resolve_scope(scope)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if let HirScopeOwner::Item(owner) = node.owner() {
            break *owner;
        }
        if let Some(named) = module
            .scope_namespace(scope)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?
        {
            named_scopes.push(named.name().as_str());
        }
        scope = node
            .parent()
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
    };
    named_scopes.reverse();
    let symbol = symbols
        .flow_symbol_for_item(item)
        .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
    let CallableDeclarationKey::Flow(flow) = symbol.declaration() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let flow_path = flow
        .public_id()
        .as_str()
        .strip_prefix("flow.")
        .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
    let relative = match reference {
        HirIdRef::Relative(relative) => relative,
        HirIdRef::FamilyRelative(relative) if relative.family().as_str() == "choice" => {
            relative.relative()
        }
        HirIdRef::FamilyRelative(_) | HirIdRef::Absolute(_) => {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
    };
    if relative.parent_depth() > named_scopes.len() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    let mut id = String::from("choice.");
    id.push_str(flow_path);
    for name in &named_scopes[..named_scopes.len() - relative.parent_depth()] {
        id.push('.');
        id.push_str(name);
    }
    id.push('.');
    id.push_str(relative.suffix().as_str());
    checked_id(&id)
}

pub(super) fn option_id(
    value: &HirIdRefValue,
    parent: Option<&PublicId>,
) -> Result<PublicId, FinalSemanticAnalysisError> {
    let reference = value
        .as_resolved()
        .ok_or(FinalSemanticAnalysisError::RecoveredOwner)?;
    if let HirIdRef::Absolute(value) = reference {
        return checked_id(value.as_str());
    }
    let relative = match reference {
        HirIdRef::Relative(relative) => relative,
        HirIdRef::FamilyRelative(relative) if relative.family().as_str() == "choice" => {
            relative.relative()
        }
        HirIdRef::FamilyRelative(_) | HirIdRef::Absolute(_) => {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
    };
    let parent = parent.ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
    let mut segments = parent.as_str().split('.').collect::<Vec<_>>();
    if relative.parent_depth() >= segments.len() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    segments.truncate(segments.len() - relative.parent_depth());
    segments.extend(relative.suffix().as_str().split('.'));
    checked_id(&segments.join("."))
}

fn goto(
    symbols: &ProjectSymbolTable,
    module: &HirModule,
    owner: ExprId,
    source: &SourceSpan,
    value: &HirIdRefValue,
) -> Result<CheckedProjectItem, FinalSemanticAnalysisError> {
    let reference = value
        .as_resolved()
        .ok_or(FinalSemanticAnalysisError::RecoveredOwner)?;
    let target = symbols
        .resolve_entity_reference(module.key().path(), reference, source.clone())
        .map_err(|_| FinalSemanticAnalysisError::ValueResolutionFailed { owner })?;
    match target {
        ResolvedProjectSymbol::StructuralCallable(symbol)
            if symbol.owner() == CallableDeclarationOwner::Flow =>
        {
            CheckedProjectItem::new_flow(symbol.declaration().clone(), symbol.source_item())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        _ => Err(FinalSemanticAnalysisError::WrongPayloadFamily),
    }
}

fn source(
    module: &HirModule,
    owner: ExprId,
    role: HirExprSourceRole,
) -> Result<SourceSpan, FinalSemanticAnalysisError> {
    module
        .source_anchor(HirSourceQuery::Expr { owner, role })
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?
        .ok_or(FinalSemanticAnalysisError::RecoveredOwner)
}

pub(super) struct ChoiceProjection<'a> {
    pub menu: HirChoiceMenu<'a>,
    pub routes: ChoiceRoutes<CheckedProjectItem>,
}

/// Reconstruct the required identity and transfer rows from typed HIR at
/// admission and at the public seal. The latter also checks callable arity
/// against the complete, generation-bound catalog.
pub(super) fn project<'a>(
    symbols: &ProjectSymbolTable,
    module: &'a HirModule,
    owner: ExprId,
    mut check_transfer: impl FnMut(
        &CheckedProjectItem,
        SourceSpan,
    ) -> Result<(), FinalSemanticAnalysisError>,
) -> Result<ChoiceProjection<'a>, FinalSemanticAnalysisError> {
    let expression = module
        .resolve_expr(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    let HirExprKind::Choice(choice) = expression.kind() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let menu = match choice.static_menu(module) {
        Ok(menu) => menu,
        Err(cause) => {
            return Err(FinalSemanticAnalysisError::InvalidChoiceMenu {
                source_span: source(module, owner, HirExprSourceRole::Whole)?,
                cause,
            });
        }
    };
    let public_id = choice
        .id()
        .map(|id| public_id(symbols, module, expression.scope(), id))
        .transpose()?;
    let mut seen = BTreeMap::new();
    if let Some(id) = &public_id {
        seen.insert(id.clone(), HirExprSourceRole::ChoiceIdentity);
    }
    let mut transfer = |reference: &HirIdRefValue, span: SourceSpan| {
        let target = goto(symbols, module, owner, &span, reference)?;
        check_transfer(&target, span)?;
        Ok::<_, FinalSemanticAnalysisError>(target)
    };
    let mut options = Vec::new();
    for (index, offer) in menu.offers().enumerate() {
        let arm =
            u32::try_from(index).map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?;
        let role = |part| HirExprSourceRole::ChoiceOption { arm, part };
        let id = option_id(offer.id, public_id.as_ref())?;
        let identity = role(HirChoiceOptionSourcePart::Identity);
        if let Some(previous) = seen.insert(id.clone(), identity) {
            return Err(FinalSemanticAnalysisError::DuplicateChoiceOption {
                id,
                source_span: source(module, owner, identity)?,
                first: source(module, owner, previous)?,
            });
        }
        let action = match offer.action {
            HirChoiceAction::Goto { reference, select } => {
                let at = match select {
                    Some((_, id)) => source(module, id, HirExprSourceRole::Whole)?,
                    None => source(module, owner, role(HirChoiceOptionSourcePart::GotoTarget))?,
                };
                ChoiceAction::Goto(transfer(reference, at)?)
            }
            HirChoiceAction::Out(value) => ChoiceAction::Out(value),
        };
        options.push(ChoiceRoute {
            id,
            label: offer.label,
            action,
        });
    }
    let fallback = menu
        .fallback
        .map(|reference| {
            transfer(
                reference,
                source(module, owner, HirExprSourceRole::ChoiceFallbackTarget)?,
            )
        })
        .transpose()?;
    if fallback.is_none() && !can_offer(module, &menu) {
        return Err(FinalSemanticAnalysisError::EmptyChoice {
            source_span: source(module, owner, HirExprSourceRole::Whole)?,
        });
    }
    Ok(ChoiceProjection {
        menu,
        routes: ChoiceRoutes {
            public_id,
            options: options.into_boxed_slice(),
            fallback,
        },
    })
}

/// A literal or a skipped branch can rule an option out at publication.
/// An unknown bound value is decided by the single runtime activation.
fn can_offer(module: &HirModule, menu: &HirChoiceMenu<'_>) -> bool {
    let known = |value| match module.resolve_expr(value).ok()?.kind() {
        HirExprKind::Literal(HirLiteral::Boolean(value)) => Some(*value),
        _ => None,
    };
    let mut impossible = BTreeSet::new();
    for step in &menu.steps {
        match *step {
            HirChoiceStep::Test { parent, condition } => {
                let inactive = parent.is_some_and(|branch| impossible.contains(&branch));
                let literal = known(condition);
                for taken in [false, true] {
                    if inactive || literal.is_some_and(|value| value != taken) {
                        impossible.insert(HirChoiceBranch { condition, taken });
                    }
                }
            }
            HirChoiceStep::Offer(offer) => {
                if offer
                    .parent
                    .is_none_or(|branch| !impossible.contains(&branch))
                    && offer.enabled.and_then(known) != Some(false)
                    && offer.visible.and_then(known) != Some(false)
                {
                    return true;
                }
            }
        }
    }
    false
}
