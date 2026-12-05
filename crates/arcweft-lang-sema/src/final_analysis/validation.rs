//! Validation and work collection for one staged semantic generation.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use arcweft_lang_hir::scope::LocalLookup;
use arcweft_lang_hir::symbol::{ProjectTypeLookupError, ProjectTypeTarget};
use arcweft_lang_hir::{
    expr::{
        HirCallCallee, HirChoicePlanItem, HirPlaceholderKind, HirSelectExpr, HirSelectedMember,
    },
    leaf::{HirPathRoot, HirPathSegment, HirPathValue},
    project::HirProjectEvaluationTopology,
    source_index::{
        HirExprSourceRole, HirLocalSourceRole, HirSourcePresence, HirSourceQuery, HirSourceSite,
        HirTypeSourceRole,
    },
    stmt::HirTrigger,
};

use crate::{
    callable::{CallableCandidateId, CallableValidator, DialogueCallableId},
    checked_rich_text::{CheckedDialogueToken, CheckedRichTextReport},
    semantic_coordinate::SemanticCoordinateIndex,
    types::{
        NoopTypeCompatibilityControl, TypeCompatibilityFailure, TypeCompatibilityForbidden,
        TypeCompatibilityPolicy,
    },
};

use super::type_rules::compact_numeric_element_type;
use super::{
    CallAnalysisOutcome, CallCalleeClassificationFact, CallTargetFacts, CallableDeclarationOwner,
    CallableDiagnosticSubject, CaptureId, CheckedBinding, CheckedBindingRole,
    CheckedCallArgumentSlotSource, CheckedCallCalleeExecution, CheckedCallResult,
    CheckedCharacterDialoguePatch, CheckedCharacterDialogueTarget, CheckedChoice,
    CheckedChoicePlanItem, CheckedChoicePlanKey, CheckedEntryReference, CheckedExpression,
    CheckedExpressionResolution, CheckedFunctionExecution, CheckedFunctionSiteBoundary,
    CheckedImplicitCallable, CheckedImplicitCallableBody, CheckedItem, CheckedItemRole,
    CheckedIteration, CheckedPatchOperation, CheckedPattern, CheckedPatternResolution, CheckedPipe,
    CheckedPipeLeft, CheckedProjectCallable, CheckedProjectItem, CheckedProjectItemOwner,
    CheckedProjectNominal, CheckedSelectResolution, CheckedStatement, CheckedStatementPayload,
    CheckedTraitConformance, CheckedTriggerView, CheckedTry, CheckedTryBoundaryOwner,
    CheckedTryCarrier, CheckedValueResolution, CheckedVariantOwnerKind, CheckedVariantResolution,
    DeclarationIdentityFamily, ExprId, FinalSemanticAnalysisError, FinalSemanticAnalysisWork,
    HirExprKind, HirIdRef, HirItemKind, HirModule, HirModuleId, HirPatternKind, ItemId, LocalId,
    PatternId, PhysicalCandidateArgumentEvaluation, PostfixBracketResolution, ProjectNominalBody,
    ProjectSymbolTable, ResolvedCallable, ResolvedCallableOrigin, SemanticFactFamily, StmtId,
    TypeId, TypeKind, TypeResolutionReport,
};

use super::match_edges::CheckedStructuralEdgeDraft;

/// Borrowed semantic fact maps validated and accounted as one generation.
#[derive(Clone, Copy)]
pub(super) struct SemanticFactInventory<'a> {
    pub(super) types: &'a BTreeMap<TypeId, TypeKind>,
    pub(super) locals: &'a BTreeMap<LocalId, CheckedBinding>,
    pub(super) captures: &'a BTreeMap<CaptureId, CheckedBinding>,
    pub(super) expressions: &'a BTreeMap<ExprId, CheckedExpression>,
    pub(super) patterns: &'a BTreeMap<PatternId, CheckedPattern>,
    pub(super) statements: &'a BTreeMap<StmtId, CheckedStatement>,
    pub(super) items: &'a BTreeMap<ItemId, CheckedItem>,
    pub(super) calls: &'a BTreeMap<ExprId, CallTargetFacts>,
}

pub(super) fn collect_work(
    inventory: SemanticFactInventory<'_>,
) -> Result<FinalSemanticAnalysisWork, FinalSemanticAnalysisError> {
    let SemanticFactInventory {
        types,
        locals,
        captures,
        expressions,
        patterns,
        statements,
        items,
        calls,
    } = inventory;
    let mut work = FinalSemanticAnalysisWork {
        type_facts: fact_count(types.len())?,
        local_facts: fact_count(locals.len())?,
        capture_facts: fact_count(captures.len())?,
        expression_facts: fact_count(expressions.len())?,
        pattern_facts: fact_count(patterns.len())?,
        statement_facts: fact_count(statements.len())?,
        item_facts: fact_count(items.len())?,
        call_facts: fact_count(calls.len())?,
        ..FinalSemanticAnalysisWork::default()
    };
    for call in calls.values() {
        let accounting = call.accounting();
        checked_add(
            &mut work.call_diagnostics,
            fact_count(call.diagnostics().len())?,
        )?;
        checked_add(
            &mut work.logical_argument_checks,
            accounting.logical_argument_checks(),
        )?;
        checked_add(
            &mut work.resolver_invocations,
            accounting.resolver_invocations(),
        )?;
        checked_add(
            &mut work.candidate_argument_probes,
            accounting.candidate_argument_probes(),
        )?;
        checked_add(
            &mut work.retained_argument_fact_publications,
            accounting.retained_argument_fact_publications(),
        )?;
    }
    Ok(work)
}

fn fact_count(count: usize) -> Result<u64, FinalSemanticAnalysisError> {
    u64::try_from(count).map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)
}

fn checked_add(target: &mut u64, amount: u64) -> Result<(), FinalSemanticAnalysisError> {
    *target = target
        .checked_add(amount)
        .ok_or(FinalSemanticAnalysisError::AccountingOverflow)?;
    Ok(())
}

pub(super) fn collect_unique<K: Ord, V>(
    values: impl IntoIterator<Item = (K, V)>,
    family: SemanticFactFamily,
) -> Result<BTreeMap<K, V>, FinalSemanticAnalysisError> {
    let mut result = BTreeMap::new();
    for (key, value) in values {
        if result.insert(key, value).is_some() {
            return Err(FinalSemanticAnalysisError::DuplicateFact { family });
        }
    }
    Ok(result)
}

/// Computes the final semantic type inventory after each dot callee has one
/// accepted value-first/nominal-second classification.
///
/// `HirCallCallee::UnresolvedDot` deliberately retains both source-backed
/// candidates until semantic selection. A value selection does not turn the
/// alternative nominal receiver into a runtime type, while an associated-type
/// selection must retain complete nominal-resolution evidence for that exact
/// receiver. Calls in an unselected expression candidate have no semantic fact
/// and likewise cannot admit their alternative type subtree.
pub(super) fn accepted_type_owners(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    calls: &BTreeMap<ExprId, CallTargetFacts>,
    selected: &super::match_edges::CheckedSelectedExpressionGraph,
) -> Result<BTreeSet<TypeId>, FinalSemanticAnalysisError> {
    let mut accepted = modules
        .values()
        .flat_map(|module| module.types().map(|(owner, _)| owner))
        .filter(|owner| {
            selected.contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Type(*owner))
        })
        .collect::<BTreeSet<_>>();

    // An Impl trait reference is a conformance identity, not a runtime value
    // type. Its final semantic consumer selects a typed trait identity from
    // the retained HIR path; publishing the same TypeId as a flattened
    // TypeKind would create a second, incorrect nominal-type authority.
    for owner in implementation_trait_reference_roots(modules) {
        accepted.remove(&owner);
    }

    for module in modules.values() {
        for (owner, expression) in module.expressions() {
            let HirExprKind::Call(call) = expression.kind() else {
                continue;
            };
            let HirCallCallee::UnresolvedDot {
                value_receiver,
                nominal_receiver,
                ..
            } = call.callee()
            else {
                continue;
            };
            let Some(nominal_receiver) = nominal_receiver.type_id() else {
                continue;
            };

            let Some(facts) = calls.get(&owner) else {
                if !expressions.contains_key(&owner)
                    || expressions.get(&owner).is_some_and(|expression| {
                        matches!(
                            expression.resolution(),
                            CheckedExpressionResolution::Effect(_)
                                | CheckedExpressionResolution::LifetimePromotion(_)
                                | CheckedExpressionResolution::LifetimeOutlives(_)
                        )
                    })
                {
                    remove_type_subtree(module, nominal_receiver, &mut accepted)?;
                    continue;
                }
                return Err(FinalSemanticAnalysisError::CallFactMismatch);
            };
            match facts.outcome() {
                CallAnalysisOutcome::Selected(application) => {
                    if application.core().direct_type_receiver().is_none() {
                        remove_type_subtree(module, nominal_receiver, &mut accepted)?;
                    }
                }
                CallAnalysisOutcome::Ambiguous(evidence) => match evidence.callee() {
                    Some(CallCalleeClassificationFact::Value { expression })
                        if expression == *value_receiver =>
                    {
                        remove_type_subtree(module, nominal_receiver, &mut accepted)?;
                    }
                    Some(CallCalleeClassificationFact::AssociatedType { receiver, .. })
                        if receiver == nominal_receiver => {}
                    None if !expressions.contains_key(&owner)
                        || expressions.get(&owner).is_some_and(|expression| {
                            matches!(
                                expression.resolution(),
                                CheckedExpressionResolution::Effect(_)
                            )
                        }) =>
                    {
                        remove_type_subtree(module, nominal_receiver, &mut accepted)?;
                    }
                    Some(_) | None => return Err(FinalSemanticAnalysisError::CallFactMismatch),
                },
                CallAnalysisOutcome::Rejected(evidence) => match evidence.callee() {
                    Some(CallCalleeClassificationFact::Value { expression })
                        if expression == *value_receiver =>
                    {
                        remove_type_subtree(module, nominal_receiver, &mut accepted)?;
                    }
                    Some(CallCalleeClassificationFact::AssociatedType { receiver, .. })
                        if receiver == nominal_receiver => {}
                    None if !expressions.contains_key(&owner)
                        || expressions.get(&owner).is_some_and(|expression| {
                            matches!(
                                expression.resolution(),
                                CheckedExpressionResolution::Effect(_)
                            )
                        }) =>
                    {
                        remove_type_subtree(module, nominal_receiver, &mut accepted)?;
                    }
                    Some(_) | None => return Err(FinalSemanticAnalysisError::CallFactMismatch),
                },
                CallAnalysisOutcome::NonCallable(evidence) => match evidence.callee() {
                    Some(CallCalleeClassificationFact::Value { expression })
                        if expression == *value_receiver =>
                    {
                        remove_type_subtree(module, nominal_receiver, &mut accepted)?;
                    }
                    Some(CallCalleeClassificationFact::AssociatedType { receiver, .. })
                        if receiver == nominal_receiver => {}
                    Some(_) | None => return Err(FinalSemanticAnalysisError::CallFactMismatch),
                },
                CallAnalysisOutcome::Missing(evidence) => match evidence.callee() {
                    Some(CallCalleeClassificationFact::Value { expression })
                        if expression == *value_receiver =>
                    {
                        remove_type_subtree(module, nominal_receiver, &mut accepted)?;
                    }
                    Some(CallCalleeClassificationFact::AssociatedType { receiver, .. })
                        if receiver == nominal_receiver => {}
                    Some(_) | None => return Err(FinalSemanticAnalysisError::CallFactMismatch),
                },
            }
        }
    }

    Ok(accepted)
}

pub(super) fn implementation_trait_reference_roots(
    modules: &BTreeMap<HirModuleId, &HirModule>,
) -> BTreeSet<TypeId> {
    modules
        .values()
        .flat_map(|module| module.items())
        .filter_map(|(_, item)| match item.kind() {
            HirItemKind::Impl(implementation) => implementation.trait_ref(),
            _ => None,
        })
        .collect()
}

fn remove_type_subtree(
    module: &HirModule,
    root: TypeId,
    accepted: &mut BTreeSet<TypeId>,
) -> Result<(), FinalSemanticAnalysisError> {
    let mut pending = vec![root];
    let mut visited = BTreeSet::new();
    while let Some(owner) = pending.pop() {
        if !visited.insert(owner) {
            continue;
        }
        let ty = module
            .resolve_type(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        accepted.remove(&owner);
        pending.extend(ty.kind().direct_type_children());
    }
    Ok(())
}

pub(super) fn validate_complete_inventory(
    topology: &HirProjectEvaluationTopology,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    selected_expressions: &super::match_edges::CheckedSelectedExpressionGraph,
    accepted_type_owners: &BTreeSet<TypeId>,
    inventory: SemanticFactInventory<'_>,
    type_resolutions: &BTreeMap<TypeId, TypeResolutionReport>,
) -> Result<(), FinalSemanticAnalysisError> {
    let SemanticFactInventory {
        types,
        locals,
        captures,
        expressions,
        patterns,
        statements,
        items,
        calls: _,
    } = inventory;
    if type_resolutions.is_empty() {
        require_complete(
            accepted_type_owners.iter().copied(),
            types,
            SemanticFactFamily::Type,
        )?;
    }
    require_complete(
        modules
            .values()
            .flat_map(|module| module.locals().map(|(id, _)| id))
            .filter(|owner| {
                selected_expressions
                    .contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Local(*owner))
            }),
        locals,
        SemanticFactFamily::Local,
    )?;
    require_complete(
        topology
            .modules()
            .iter()
            .flat_map(|module| module.captures().rows().map(|capture| capture.capture()))
            .filter(|owner| {
                selected_expressions
                    .contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Capture(*owner))
            }),
        captures,
        SemanticFactFamily::Capture,
    )?;
    let selected_expression_owners = selected_expressions.owners().collect::<BTreeSet<_>>();
    require_complete_expressions(selected_expression_owners.into_iter(), expressions)?;
    require_complete(
        modules
            .values()
            .flat_map(|module| module.patterns().map(|(id, _)| id))
            .filter(|owner| {
                selected_expressions
                    .contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Pattern(*owner))
            }),
        patterns,
        SemanticFactFamily::Pattern,
    )?;
    require_complete(
        modules
            .values()
            .flat_map(|module| module.statements().map(|(id, _)| id))
            .filter(|owner| {
                selected_expressions
                    .contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Stmt(*owner))
            }),
        statements,
        SemanticFactFamily::Statement,
    )?;
    require_complete(
        modules
            .values()
            .flat_map(|module| module.items().map(|(id, _)| id)),
        items,
        SemanticFactFamily::Item,
    )?;
    Ok(())
}

fn require_complete_expressions(
    expected: impl Iterator<Item = ExprId>,
    actual: &BTreeMap<ExprId, CheckedExpression>,
) -> Result<(), FinalSemanticAnalysisError> {
    let expected = expected.collect::<BTreeSet<_>>();
    if expected.iter().any(|owner| !actual.contains_key(owner)) {
        return Err(FinalSemanticAnalysisError::MissingFact {
            family: SemanticFactFamily::Expression,
        });
    }
    if let Some(owner) = actual.keys().find(|owner| !expected.contains(owner)) {
        return Err(FinalSemanticAnalysisError::UnexpectedExpressionFact { owner: *owner });
    }
    Ok(())
}

fn require_complete<K: Copy + Ord, V>(
    expected: impl Iterator<Item = K>,
    actual: &BTreeMap<K, V>,
    family: SemanticFactFamily,
) -> Result<(), FinalSemanticAnalysisError> {
    let mut observed = 0usize;
    for owner in expected {
        observed = observed.saturating_add(1);
        if !actual.contains_key(&owner) {
            return Err(FinalSemanticAnalysisError::MissingFact { family });
        }
    }
    if observed != actual.len() {
        return Err(FinalSemanticAnalysisError::InvalidOwner);
    }
    Ok(())
}

pub(super) fn validate_types(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    types: &BTreeMap<TypeId, TypeKind>,
) -> Result<(), FinalSemanticAnalysisError> {
    for (&owner, ty) in types {
        let node = resolve_module(modules, owner.module())?
            .resolve_type(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if node.is_poisoned() {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        }
        if ty.contains_nominal_poison() {
            return Err(FinalSemanticAnalysisError::PoisonedType);
        }
        if ty.contains_dialogue_line_operation() {
            return Err(FinalSemanticAnalysisError::DialogueLineEscape {
                escape_span: required_source(
                    resolve_module(modules, owner.module())?,
                    HirSourceQuery::Type {
                        owner,
                        role: HirTypeSourceRole::Whole,
                    },
                )?,
            });
        }
    }
    Ok(())
}

pub(super) fn validate_bindings(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    locals: &BTreeMap<LocalId, CheckedBinding>,
    captures: &BTreeMap<CaptureId, CheckedBinding>,
) -> Result<(), FinalSemanticAnalysisError> {
    for (&owner, fact) in locals {
        let local = resolve_module(modules, owner.module())?
            .resolve_local(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if fact.role() == CheckedBindingRole::DialogueViewParameter
            && local.kind() != arcweft_lang_hir::scope::HirLocalKind::Parameter
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if fact.ty().contains_nominal_poison() {
            return Err(FinalSemanticAnalysisError::PoisonedType);
        }
        if fact.ty().contains_dialogue_line_operation() {
            return Err(FinalSemanticAnalysisError::DialogueLineEscape {
                escape_span: required_source(
                    resolve_module(modules, owner.module())?,
                    HirSourceQuery::Local {
                        owner,
                        role: HirLocalSourceRole::Name,
                    },
                )?,
            });
        }
    }
    for (&owner, fact) in captures {
        let capture = resolve_module(modules, owner.module())?
            .resolve_capture(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if fact.ty().contains_nominal_poison() {
            return Err(FinalSemanticAnalysisError::PoisonedType);
        }
        if fact.ty().contains_dialogue_line_operation() {
            return Err(FinalSemanticAnalysisError::DialogueLineEscape {
                escape_span: required_source(
                    resolve_module(modules, owner.module())?,
                    HirSourceQuery::Local {
                        owner: capture.local(),
                        role: HirLocalSourceRole::Name,
                    },
                )?,
            });
        }
    }
    Ok(())
}

pub(super) fn validate_expressions(
    symbols: &ProjectSymbolTable,
    checked_callables: &crate::callable::CheckedCallableCatalog,
    semantic_shapes: &super::semantic_shapes::AcceptedSemanticShapeCatalog,
    topology: &Arc<HirProjectEvaluationTopology>,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    dialogue_lines: &arcweft_lang_hir::project::AcceptedDialogueLineInventory,
    locals: &BTreeMap<LocalId, CheckedBinding>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    calls: &BTreeMap<ExprId, CallTargetFacts>,
    structural_edges: &CheckedStructuralEdgeDraft,
    coordinates: &SemanticCoordinateIndex<'_, '_>,
) -> Result<(), FinalSemanticAnalysisError> {
    for (&owner, fact) in expressions {
        if let CheckedExpressionResolution::DialogueApplication { rich_text, .. } =
            fact.resolution()
        {
            validate_pure_interpolations(rich_text, expressions)?;
        }
        let expression = resolve_module(modules, owner.module())?
            .resolve_expr(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if expression.is_poisoned() {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        }
        let fact_type = fact.value_type();
        match (expression.kind(), fact.carrier_block()) {
            (HirExprKind::ComputationBlock(block), Some(carrier))
                if carrier.matches_source(block.kind())
                    && match fact.resolution() {
                        CheckedExpressionResolution::ImplicitCallable(callable) => {
                            !carrier.delivers_value()
                                || callable.result().accepts(carrier.carrier_type())
                        }
                        _ => fact_type.is_some_and(|ty| carrier.matches_result_type(ty)),
                    } => {}
            (kind, None) if !matches!(kind, HirExprKind::ComputationBlock(block) if block.kind().is_carrier()) =>
                {}
            _ => return Err(FinalSemanticAnalysisError::WrongPayloadFamily),
        }
        if let CheckedExpressionResolution::Select(CheckedSelectResolution::Field(access)) =
            fact.resolution()
        {
            if let Some(place) = access.binding_place() {
                if !matches!(expression.kind(), HirExprKind::Path(_))
                    || locals
                        .get(&place.local())
                        .zip(fact_type)
                        .is_none_or(|(root, value)| !place.matches_types(root.ty(), value))
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            } else {
                let (
                    super::CheckedFieldReceiver::Expression(receiver),
                    HirExprKind::Select(select),
                ) = (access.receiver(), expression.kind())
                else {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                };
                if receiver != select.target()
                    || expressions
                        .get(&receiver)
                        .and_then(CheckedExpression::value_type)
                        .is_none_or(|ty| {
                            ty.semantic_identity_digest().ok()
                                != Some(access.selection().owner_type())
                        })
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
        }
        if let Some(place) = fact.mutable_place()
            && let Some(field_place) = place.fields().last()
        {
            let CheckedExpressionResolution::Select(CheckedSelectResolution::Field(selection)) =
                fact.resolution()
            else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            if super::CheckedPlace::from_field(owner, |child| expressions.get(&child)).as_ref()
                != Some(&place)
                || selection.selection() != field_place
                || locals
                    .get(&place.local_id())
                    .zip(fact_type)
                    .is_none_or(|(root, value)| !place.matches_types(root.ty(), value))
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
        }
        if let Some(specialization) = fact.function_specialization()
            && (specialization.owner() != owner
                || fact_type != Some(specialization.specialized_type())
                || fact.source_value_type() != Some(specialization.source_type()))
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        match fact.result() {
            super::CheckedExpressionResult::Value(_) => {}
            super::CheckedExpressionResult::NonValue(
                super::CheckedNonValueExpressionResult::RegistryAddress(statement),
            ) if matches!(fact.resolution(), CheckedExpressionResolution::RegistryAddress(address)
                if address.statement() == *statement && address.target() == owner) => {}
            super::CheckedExpressionResult::NonValue(_)
                if matches!(
                    fact.resolution(),
                    CheckedExpressionResolution::ContentApplication(_)
                ) => {}
            super::CheckedExpressionResult::Unavailable
                if matches!(fact.resolution(), CheckedExpressionResolution::Call)
                    && calls
                        .get(&owner)
                        .is_some_and(|call| call.selected_application().is_none()) => {}
            _ => return Err(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner }),
        }
        if !matches!(expression.kind(), HirExprKind::Match(_)) && fact.match_fact().is_some() {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let accepts_nested_path_evidence = match (expression.kind(), fact.resolution()) {
            (HirExprKind::Choice(_), CheckedExpressionResolution::Choice(_)) => true,
            (
                HirExprKind::AttachedContentApplication(application),
                CheckedExpressionResolution::DialogueApplication { .. },
            ) => match application.family() {
                arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::DialogueLine {
                    target,
                    plan,
                    coordinates,
                } => {
                    let _ = (target, plan, coordinates);
                    true
                }
                arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::ContentCall {
                    ..
                } => false,
            },
            _ => false,
        };
        if !accepts_nested_path_evidence && fact.nested_path_evidence().is_some() {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if fact_type.is_some_and(TypeKind::contains_nominal_poison) {
            return Err(FinalSemanticAnalysisError::PoisonedType);
        }
        if let Some(fact_type) = fact_type
            && fact_type.contains_dialogue_line_operation()
            && !matches!(
                (fact_type, fact.resolution()),
                (
                    TypeKind::DialogueLine(_),
                    CheckedExpressionResolution::DialogueApplication { .. }
                        | CheckedExpressionResolution::PostfixBracket(
                            PostfixBracketResolution::Dialogue { .. }
                        )
                )
            )
        {
            return Err(FinalSemanticAnalysisError::DialogueLineEscape {
                escape_span: required_expression_source(
                    resolve_module(modules, owner.module())?,
                    owner,
                    HirExprSourceRole::Whole,
                )?,
            });
        }
        if let (HirExprKind::Select(select), CheckedExpressionResolution::Variant(variant)) =
            (expression.kind(), fact.resolution())
        {
            validate_qualified_variant_select(symbols, modules, owner, select, variant)?;
        }
        if !expression_resolution_matches(expression.kind(), fact.resolution())
            && !nominal_fallback_receiver_matches(owner, fact, modules, calls)?
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if let Some(fact_type) = fact.source_value_type() {
            validate_expression_resolution(
                symbols,
                checked_callables,
                semantic_shapes,
                topology,
                modules,
                dialogue_lines,
                expressions,
                owner,
                fact_type,
                fact.resolution(),
                structural_edges,
                coordinates,
            )?;
            if let CheckedExpressionResolution::Value(CheckedValueResolution::ProjectItem(item)) =
                fact.resolution()
                && &item.ty() != fact_type
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            if let CheckedExpressionResolution::Value(
                CheckedValueResolution::ImportedProjectEntity(entity),
            ) = fact.resolution()
                && &entity.ty() != fact_type
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            if let CheckedExpressionResolution::Value(CheckedValueResolution::Entry(entry)) =
                fact.resolution()
                && &entry.ty() != fact_type
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
        } else if let super::CheckedExpressionResult::NonValue(result) = fact.result() {
            match result {
                super::CheckedNonValueExpressionResult::ContentEmission(_) => {
                    validate_content_application_resolution(modules, owner)?;
                }
                super::CheckedNonValueExpressionResult::RegistryAddress(statement) => {
                    let CheckedExpressionResolution::RegistryAddress(address) = fact.resolution()
                    else {
                        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                    };
                    address.validate_statement(
                        resolve_module(modules, statement.module())?,
                        *statement,
                        owner,
                    )?;
                    if !fact.effects().is_empty() {
                        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                    }
                }
            }
        }
        let call_backed = match fact.resolution() {
            CheckedExpressionResolution::Call
            | CheckedExpressionResolution::CharacterDialogueFactory(_)
            | CheckedExpressionResolution::CharacterDialogueReconfigure(_)
            | CheckedExpressionResolution::DialogueApplication { .. }
            | CheckedExpressionResolution::ViewFxApplication(_) => true,
            CheckedExpressionResolution::CompileTimeScalar(scalar) => {
                scalar.original().checked_call_site(owner).is_some()
            }
            resolution @ CheckedExpressionResolution::ImplicitCallable(_) => {
                resolution.checked_call_site(owner).is_some()
            }
            CheckedExpressionResolution::ContentApplication(_) => matches!(
                resolve_module(modules, owner.module())
                    .and_then(|module| {
                        module
                            .resolve_expr(owner)
                            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)
                    })?
                    .kind(),
                HirExprKind::AttachedContentApplication(application)
                    if matches!(
                        application.family(),
                        arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::ContentCall {
                            invocation,
                            ..
                        } if matches!(
                            invocation.form(),
                            arcweft_lang_hir::expr::HirCallInvocationForm::Parenthesized
                        )
                    )
            ),
            _ => false,
        };
        if call_backed != calls.contains_key(&owner) {
            return Err(FinalSemanticAnalysisError::CallFactMismatch);
        }
        if let Some(effect) = fact.evaluated_effect() {
            let terminal = match (expression.kind(), fact.resolution()) {
                (HirExprKind::Call(_), _) => owner,
                (HirExprKind::Pipe(pipe), CheckedExpressionResolution::Pipe(checked_pipe))
                    if checked_pipe.lookup_left() == pipe.left()
                        && checked_pipe.lookup_right() == pipe.right() =>
                {
                    checked_pipe.lookup_right()
                }
                _ => return Err(FinalSemanticAnalysisError::WrongPayloadFamily),
            };
            let application = calls
                .get(&terminal)
                .and_then(CallTargetFacts::selected_application)
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            let selected = application.core().candidates().selected();
            if effect.site_root() != owner
                || fact.value_type() != Some(effect.result())
                || effect.application().raw() != crate::callable::CheckedCallSite::HirCall(terminal)
                || application.core().site() != crate::callable::CheckedCallSite::HirCall(terminal)
                || application.core().application_site() != effect.application()
                || application.digest() != effect.application_digest()
                || selected.schema().evaluated_effect() != Some(effect.disposition())
                || application.core().retains_inputs()
                || !matches!(application.result(), CheckedCallResult::Value(_))
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
        }
    }
    Ok(())
}

fn validate_pure_interpolations(
    rich_text: &CheckedRichTextReport,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
) -> Result<(), FinalSemanticAnalysisError> {
    let owner = rich_text.content().id().owner();
    for token in rich_text.content().tokens() {
        match token {
            CheckedDialogueToken::Interpolation { expression, .. } => {
                let checked =
                    expressions
                        .get(expression)
                        .ok_or(FinalSemanticAnalysisError::MissingFact {
                            family: SemanticFactFamily::Expression,
                        })?;
                if !checked.effects().is_empty() {
                    return Err(FinalSemanticAnalysisError::ImpureDialogueInterpolation {
                        owner,
                        expression: *expression,
                        effects: checked.effects().clone(),
                    });
                }
            }
            CheckedDialogueToken::ContentInsert(insertion) => {
                if let Some(nested) = insertion.argument().checked_content() {
                    validate_pure_interpolations(nested, expressions)?;
                }
            }
            CheckedDialogueToken::Text(_)
            | CheckedDialogueToken::Escape(_)
            | CheckedDialogueToken::PointAction(_)
            | CheckedDialogueToken::LineBreak(_)
            | CheckedDialogueToken::RawLiteral(_) => {}
        }
    }
    Ok(())
}

fn nominal_fallback_receiver_matches(
    owner: ExprId,
    fact: &CheckedExpression,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    calls: &BTreeMap<ExprId, CallTargetFacts>,
) -> Result<bool, FinalSemanticAnalysisError> {
    if !matches!(fact.resolution(), CheckedExpressionResolution::Structural) {
        return Ok(false);
    }
    let Some(fact_type) = fact.value_type() else {
        return Ok(false);
    };
    for call_fact in calls.values() {
        let expression = resolve_module(modules, call_fact.expression().module())?
            .resolve_expr(call_fact.expression())
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if let HirExprKind::Call(hir_call) = expression.kind()
            && matches!(
                hir_call.callee(),
                arcweft_lang_hir::expr::HirCallCallee::UnresolvedDot {
                    value_receiver,
                    ..
                } if *value_receiver == owner
            )
        {
            let accepted = match call_fact.outcome() {
                CallAnalysisOutcome::Selected(application) => application
                    .core()
                    .direct_type_receiver()
                    .is_some_and(|receiver| receiver == fact_type),
                CallAnalysisOutcome::Ambiguous(evidence) => {
                    matches!(
                        evidence.callee(),
                        Some(CallCalleeClassificationFact::AssociatedType { .. })
                    ) || (matches!(
                        evidence.callee(),
                        Some(CallCalleeClassificationFact::Value { expression })
                            if expression == owner
                    ) && free_path_call_target(call_fact))
                }
                CallAnalysisOutcome::Rejected(evidence) => {
                    matches!(
                        evidence.callee(),
                        Some(CallCalleeClassificationFact::AssociatedType { .. })
                    ) || (matches!(
                        evidence.callee(),
                        Some(CallCalleeClassificationFact::Value { expression })
                            if expression == owner
                    ) && free_path_call_target(call_fact))
                }
                CallAnalysisOutcome::Missing(evidence) => matches!(
                    evidence.callee(),
                    Some(CallCalleeClassificationFact::AssociatedType { .. })
                ),
                CallAnalysisOutcome::NonCallable(_) => false,
            };
            if accepted {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn free_path_call_target(call: &CallTargetFacts) -> bool {
    let is_free = |candidate: &ResolvedCallable| {
        matches!(
            candidate.instantiation(),
            crate::callable::ResolvedCallableBaseInstantiation::None
        )
    };
    match call.outcome() {
        CallAnalysisOutcome::Selected(application) => {
            is_free(application.core().candidates().selected().as_ref())
        }
        CallAnalysisOutcome::Ambiguous(evidence) => {
            !evidence.candidates().is_empty()
                && evidence
                    .candidates()
                    .iter()
                    .all(|candidate| is_free(candidate))
        }
        CallAnalysisOutcome::Rejected(evidence) => {
            !evidence.candidates().is_empty()
                && evidence
                    .candidates()
                    .iter()
                    .all(|candidate| is_free(candidate))
        }
        CallAnalysisOutcome::Missing(_) | CallAnalysisOutcome::NonCallable(_) => false,
    }
}

fn expression_resolution_matches(
    kind: &HirExprKind,
    resolution: &CheckedExpressionResolution,
) -> bool {
    match (kind, resolution) {
        (
            HirExprKind::Literal(_) | HirExprKind::ShortVariant(_) | HirExprKind::Path(_) | HirExprKind::Select(_) | HirExprKind::Call(_),
            CheckedExpressionResolution::StyleOperand(_),
        ) => true,
        (
            HirExprKind::Literal(_) | HirExprKind::Unary(_) | HirExprKind::BracketSequence(_) | HirExprKind::ShortVariant(_),
            CheckedExpressionResolution::StyleValue(_),
        ) => true,
        (HirExprKind::Select(_), CheckedExpressionResolution::Value(_)) => {
            resolution.select_target_disposition().is_some()
        },
        (HirExprKind::ViewBodyApplication(_),
         CheckedExpressionResolution::ViewCall(super::CheckedViewCall::ContainerBody(_))) => true,
        (HirExprKind::Literal(authored), CheckedExpressionResolution::Literal(checked)) => {
            authored == checked
        }
        (HirExprKind::Path(_) | HirExprKind::Select(_), CheckedExpressionResolution::ViewPartName(_)) => true,
        (
            kind,
            CheckedExpressionResolution::Value(CheckedValueResolution::DialogueVoiceReference(voice)),
        ) => matches!(kind, HirExprKind::EntityReference(reference)
            if reference.as_resolved().and_then(|reference| reference.catalog_resource_id())
                .is_some_and(|id| matches!(id, arcweft_id::CatalogResourceId::Voice(authored) if &authored == voice))),
        (
            HirExprKind::Path(_) | HirExprKind::EntityReference(_),
            CheckedExpressionResolution::Value(_),
        )
        | (
            HirExprKind::Path(_),
            CheckedExpressionResolution::Select(CheckedSelectResolution::Field(_)),
        )
        | (HirExprKind::Select(_), CheckedExpressionResolution::Select(_))
        | (
            HirExprKind::Record(_) | HirExprKind::RecordLiteral(_) | HirExprKind::Path(_),
            CheckedExpressionResolution::Nominal(_),
        )
        | (
            HirExprKind::Path(_) | HirExprKind::ShortVariant(_),
            CheckedExpressionResolution::Variant(_),
        )
        | (HirExprKind::Select(_), CheckedExpressionResolution::Variant(_))
        | (HirExprKind::ShortVariant(_), CheckedExpressionResolution::StageLook(_))
        | (
            HirExprKind::Path(_)
            | HirExprKind::Select(_)
            | HirExprKind::Call(_)
            | HirExprKind::LifetimePath(_),
            CheckedExpressionResolution::Effect(_),
        )
        | (
            HirExprKind::EntityReference(_),
            CheckedExpressionResolution::DialogueLineReference(_)
            | CheckedExpressionResolution::DialogueLineCoordinate(_)
            | CheckedExpressionResolution::DialogueTextKeyCoordinate(_),
        )
        | (
            HirExprKind::Call(_),
            CheckedExpressionResolution::CharacterDialogueFactory(_)
            | CheckedExpressionResolution::CharacterDialogueReconfigure(_)
            | CheckedExpressionResolution::Call
            | CheckedExpressionResolution::LifetimePromotion(_)
            | CheckedExpressionResolution::LifetimeOutlives(_)
            | CheckedExpressionResolution::ViewFxApplication(_)
            | CheckedExpressionResolution::ViewCall(_)
            | CheckedExpressionResolution::StyleValue(_),
        )
        | (
            HirExprKind::Path(_),
            CheckedExpressionResolution::CompileTimeCallee(_)
                | CheckedExpressionResolution::TypeValue(_),
        )
        | (
            HirExprKind::Path(_) | HirExprKind::ShortVariant(_),
            CheckedExpressionResolution::CompileTimeEnum(_),
        )
        | (HirExprKind::Await(_), CheckedExpressionResolution::Await(_))
        | (HirExprKind::Choice(_), CheckedExpressionResolution::Choice(_))
        | (
            HirExprKind::Placeholder(HirPlaceholderKind::PartialApplication),
            CheckedExpressionResolution::ImplicitParameter(_),
        )
        | (
            HirExprKind::Placeholder(HirPlaceholderKind::PipeLeft),
            CheckedExpressionResolution::PipeLeft(_),
        ) => true,
        (
            HirExprKind::AttachedContentApplication(application),
            CheckedExpressionResolution::DialogueApplication { rich_text, .. },
        ) => {
            let arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::DialogueLine {
                target,
                plan,
                coordinates,
            } = application.family()
            else {
                return false;
            };
            let _ = (target, plan, coordinates);
            rich_text.content().id() == application.content().id() && rich_text.is_valid()
        }
        (
            HirExprKind::AttachedContentApplication(application),
            CheckedExpressionResolution::ContentApplication(_),
        ) => matches!(
            application.family(),
            arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::ContentCall {
                ..
            }
        ),
        (
            HirExprKind::PostfixBracket(postfix),
            CheckedExpressionResolution::PostfixBracket(resolution),
        ) => match (postfix.candidates(), resolution) {
            (
                arcweft_lang_hir::dialogue_application::HirPostfixBracketCandidates::Ambiguous {
                    index: authored,
                    ..
                },
                PostfixBracketResolution::Index { candidate: checked },
            )
            | (
                arcweft_lang_hir::dialogue_application::HirPostfixBracketCandidates::Ambiguous {
                    dialogue: authored,
                    ..
                },
                PostfixBracketResolution::Dialogue { candidate: checked },
            ) => authored == checked,
            _ => false,
        },
        (HirExprKind::Try(authored), CheckedExpressionResolution::Try(checked)) => {
            let _ = (authored, checked);
            true
        }
        (kind, CheckedExpressionResolution::ImplicitCallable(callable)) => {
            match callable.body() {
                CheckedImplicitCallableBody::Plain(resolution) => {
                    expression_resolution_matches(kind, resolution.resolution())
                }
                CheckedImplicitCallableBody::Try(_) => matches!(kind, HirExprKind::Try(_)),
                CheckedImplicitCallableBody::Pipe(pipe) => matches!(
                    kind,
                    HirExprKind::Pipe(authored)
                        if authored.left() == pipe.lookup_left()
                            && authored.right() == pipe.lookup_right()
                ),
            }
        }
        (kind, CheckedExpressionResolution::CompileTimeScalar(scalar)) => {
            expression_resolution_matches(kind, scalar.original())
        }
        (HirExprKind::Closure(_), CheckedExpressionResolution::Closure(_)) => true,
        (HirExprKind::Thread(authored), CheckedExpressionResolution::Thread(checked)) => {
            checked.matches_source(authored)
        }
        (HirExprKind::LifetimePath(path), CheckedExpressionResolution::RegistryAddress(address)) => {
            path.as_resolved().is_some_and(|path| address.matches_path(path))
        }
        (HirExprKind::LifetimePath(path), CheckedExpressionResolution::Value(CheckedValueResolution::RegistryRead(_))) => {
            path.as_resolved().is_some()
        }
        (HirExprKind::Pipe(authored), CheckedExpressionResolution::Pipe(checked)) => {
            authored.left() == checked.lookup_left() && authored.right() == checked.lookup_right()
        }
        (HirExprKind::NamedBlock(block), CheckedExpressionResolution::Scope(super::CheckedScopeIdentity::Named(name))) => {
            matches!(block.name(), arcweft_lang_hir::expr::HirNamedBlockName::Resolved(authored) if authored.as_str() == name.as_str())
        }
        (kind, CheckedExpressionResolution::Structural) => structural_resolution_matches(kind),
        _ => false,
    }
}

fn validate_qualified_variant_select(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    owner: ExprId,
    select: &HirSelectExpr,
    variant: &CheckedVariantResolution,
) -> Result<(), FinalSemanticAnalysisError> {
    let HirSelectedMember::Name(selected_member) = select.member() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    if variant.selected().diagnostic_name() != Some(selected_member.as_str()) {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }

    let module = resolve_module(modules, owner.module())?;
    let target = module
        .resolve_expr(select.target())
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    let HirExprKind::Path(HirPathValue::Resolved(type_path)) = target.kind() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let source = required_expression_source(module, select.target(), HirExprSourceRole::Whole)?;
    if !matches!(
        module.lookup_path_local(target.scope(), type_path, &source),
        Ok(LocalLookup::NotFound)
    ) {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }

    match symbols.resolve_hir_type_target(module.key().path(), type_path, source) {
        Ok(ProjectTypeTarget::Nominal(declaration)) => variant
            .owner()
            .project()
            .is_some_and(|nominal| nominal.declaration() == declaration.id())
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily),
        Err(ProjectTypeLookupError::Unknown { .. }) => {
            let [HirPathSegment::Identifier(type_name)] = type_path.segments() else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            let owner_is_closed_environment = matches!(
                variant.owner().kind(),
                CheckedVariantOwnerKind::BuiltinClosed { .. }
                    | CheckedVariantOwnerKind::RuntimeBuiltin { .. }
            );
            (type_path.root() == HirPathRoot::ImplicitCrate
                && owner_is_closed_environment
                && variant.owner().ty().source_label() == type_name.as_str())
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        Ok(ProjectTypeTarget::External(_)) | Err(_) => {
            Err(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
    }
}

const fn structural_resolution_matches(kind: &HirExprKind) -> bool {
    matches!(
        kind,
        HirExprKind::Unit
            | HirExprKind::LifetimePath(_)
            | HirExprKind::Tuple(_)
            | HirExprKind::BracketSequence(_)
            | HirExprKind::NumericBracketSequence(_)
            | HirExprKind::ArrayRepeat(_)
            | HirExprKind::Index(_)
            | HirExprKind::Range(_)
            | HirExprKind::Binary(_)
            | HirExprKind::Borrow(_)
            | HirExprKind::Dereference(_)
            | HirExprKind::Unary(_)
            | HirExprKind::Block(_)
            | HirExprKind::ComputationBlock(_)
            | HirExprKind::Loop(_)
            | HirExprKind::If(_)
            | HirExprKind::IfLet(_)
            | HirExprKind::Match(_)
            | HirExprKind::ForSynthetic(_)
    )
}

fn validate_content_application_resolution(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    owner: ExprId,
) -> Result<(), FinalSemanticAnalysisError> {
    let expression = resolve_module(modules, owner.module())?
        .resolve_expr(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    matches!(
        expression.kind(),
        HirExprKind::AttachedContentApplication(application)
            if matches!(
                application.family(),
                arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::ContentCall {
                    ..
                }
            )
    )
    .then_some(())
    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
}

fn validate_expression_resolution(
    symbols: &ProjectSymbolTable,
    checked_callables: &crate::callable::CheckedCallableCatalog,
    semantic_shapes: &super::semantic_shapes::AcceptedSemanticShapeCatalog,
    topology: &Arc<HirProjectEvaluationTopology>,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    dialogue_lines: &arcweft_lang_hir::project::AcceptedDialogueLineInventory,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    ty: &TypeKind,
    resolution: &CheckedExpressionResolution,
    structural_edges: &CheckedStructuralEdgeDraft,
    coordinates: &SemanticCoordinateIndex<'_, '_>,
) -> Result<(), FinalSemanticAnalysisError> {
    match resolution {
        CheckedExpressionResolution::LifetimeOutlives(relation) => {
            let module = resolve_module(modules, owner.module())?;
            (ty == &TypeKind::Bool
                && relation.matches_postcondition(module, owner)
                && expressions.get(&relation.receiver()).is_some_and(|receiver| {
                    matches!(receiver.resolution(), CheckedExpressionResolution::Value(CheckedValueResolution::Local(local)) if *local == relation.parameter())
                }))
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::LifetimePromotion(request) => {
            let module = resolve_module(modules, owner.module())?;
            let expression = module.resolve_expr(owner).map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let HirExprKind::Call(call) = expression.kind() else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            let authored = call.lifetime_promotion(module)
                .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            (authored.receiver() == request.receiver()
                && authored.target() == request.target()
                && super::model::CheckedLifetimePromotion::target_is_reached(topology, owner, request.target())?
                && expressions.get(&request.receiver()).and_then(CheckedExpression::value_type) == Some(ty))
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::StyleOperand(operand) => {
            if ty != &TypeKind::CompileTimeStyle(operand.style_type()) {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            if let super::CheckedStyleOperand::Environment(environment) = operand {
                let module = resolve_module(modules, owner.module())?;
                if !environment.matches_source(module, owner) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            if let super::CheckedStyleOperand::Number(number) = operand {
                let expression = resolve_module(modules, owner.module())?.resolve_expr(owner).map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                let HirExprKind::Literal(literal) = expression.kind() else { return Err(FinalSemanticAnalysisError::WrongPayloadFamily); };
                if super::CheckedStyleNumber::try_from((number.kind(), literal)).as_ref() != Ok(number) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            if let super::CheckedStyleOperand::Duration(duration) = operand {
                let expression = resolve_module(modules, owner.module())?.resolve_expr(owner).map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                let HirExprKind::Literal(literal) = expression.kind() else { return Err(FinalSemanticAnalysisError::WrongPayloadFamily); };
                if super::CheckedStyleDuration::try_from(literal).as_ref() != Ok(duration) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            if let super::CheckedStyleOperand::Property(property) = operand {
                let expression = resolve_module(modules, owner.module())?
                    .resolve_expr(owner)
                    .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                if super::CheckedStyleOperand::transition_property(expression.kind()) != Some(*property) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            if let super::CheckedStyleOperand::ResourceId(id) = operand {
                let expression = resolve_module(modules, owner.module())?
                    .resolve_expr(owner)
                    .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                let HirExprKind::Literal(arcweft_lang_hir::leaf::HirLiteral::String(
                    arcweft_lang_hir::leaf::HirStringLiteral::Value(value),
                )) = expression.kind() else {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                };
                if arcweft_id::PublicId::try_new(value.as_ref()).as_ref() != Ok(id) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            if let super::CheckedStyleOperand::Token(reference) = operand {
                use arcweft_lang_hir::project::{HirSemanticPathOwnerId, HirSemanticPathRoot};
                let module = resolve_module(modules, owner.module())?;
                let location = topology.semantic_path(HirSemanticPathOwnerId::Expression(owner))
                    .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?
                    .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
                if !matches!(location.root(), HirSemanticPathRoot::Item { item, .. } if *item == reference.style()) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
                let item = module.resolve_item(reference.style()).map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                let super::HirItemKind::Style(style) = item.kind() else { return Err(FinalSemanticAnalysisError::WrongPayloadFamily); };
                let token = style.tokens().get(reference.ordinal() as usize).ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
                if token.value() != reference.initializer()
                    || arcweft_id::PublicId::try_from(token).as_ref() != Ok(reference.id().public_id())
                    || expressions.get(&token.value()).and_then(CheckedExpression::value_type) != Some(&TypeKind::CompileTimeStyle(crate::types::CompileTimeStyleType::Value(reference.kind()))) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
                if !reference.matches_source_path(module, owner) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            Ok(())
        }
        CheckedExpressionResolution::StyleValue(value) => {
            (ty == &TypeKind::CompileTimeStyle(crate::types::CompileTimeStyleType::Value(
                value.kind(),
            )))
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::ViewPartName(_) => matches!(ty, TypeKind::CompileTimeScalar(scalar) if scalar.kind() == crate::types::CompileTimeScalarKind::PublicId)
            .then_some(()).ok_or(FinalSemanticAnalysisError::WrongPayloadFamily),
        CheckedExpressionResolution::ViewCall(super::CheckedViewCall::ContainerBody(
            application,
        )) => {
            let authored = modules
                .get(&owner.module())
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?
                .resolve_expr(owner)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let HirExprKind::ViewBodyApplication(authored) = authored.kind() else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            if authored.header() != application.header() || authored.body() != application.body() {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let header = expressions
                .get(&application.header())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            let layout = match header.resolution() {
                CheckedExpressionResolution::ViewCall(super::CheckedViewCall::Element(element)) => {
                    element.element().is_layout_container()
                }
                CheckedExpressionResolution::CompileTimeCallee(
                    super::CheckedCompileTimeCallee::View(crate::types::ViewCallableId::Element(
                        element,
                    )),
                ) => element.is_layout_container(),
                _ => false,
            };
            let body = expressions
                .get(&application.body())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            let expected = if body.value_type() == Some(&TypeKind::Never) {
                TypeKind::Never
            } else {
                TypeKind::ViewValue
            };
            (layout
                && ty == &expected
                && matches!(
                    body.value_type(),
                    Some(TypeKind::ViewValue | TypeKind::Unit | TypeKind::Never)
                ))
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::RegistryAddress(_) => {
            Err(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::Value(CheckedValueResolution::RegistryRead(read)) => {
            let authored = resolve_module(modules, owner.module())?
                .resolve_expr(owner)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let HirExprKind::LifetimePath(path) = authored.kind() else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            let path = path.as_resolved().ok_or(FinalSemanticAnalysisError::RecoveredOwner)?;
            let (expected, _, _) = super::CheckedRegistryRead::from_path(topology, owner, path)?;
            (read == &expected
                && path.scope_selector().is_none()
                && (!path.optional() || matches!(ty, TypeKind::Option(_))))
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::Closure(closure) => {
            validate_explicit_closure(topology, owner, closure)
        }
        CheckedExpressionResolution::ImplicitCallable(callable) => validate_implicit_callable(
            symbols,
            checked_callables,
            semantic_shapes,
            topology,
            modules,
            dialogue_lines,
            expressions,
            owner,
            callable,
            structural_edges,
            coordinates,
        ),
        CheckedExpressionResolution::ImplicitParameter(parameter) => {
            validate_implicit_parameter(expressions, owner, parameter)
        }
        CheckedExpressionResolution::Pipe(pipe) => {
            validate_pipe(topology, modules, expressions, owner, pipe)
        }
        CheckedExpressionResolution::PipeLeft(pipe) => {
            validate_pipe_left(expressions, owner, ty, pipe)
        }
        CheckedExpressionResolution::Value(CheckedValueResolution::ImportedProjectEntity(
            entity,
        )) if entity.target().family()
            == arcweft_id::ProjectEntityReferenceFamily::DialogueLine
            && dialogue_lines.records().iter().any(|line| {
                line.id().as_str() == entity.target().symbol().public_id().as_str()
            }) =>
        {
            Err(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::Value(CheckedValueResolution::PresentationAddress(
            identity,
        )) => {
            let expression = resolve_module(modules, owner.module())?
                .resolve_expr(owner)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let HirExprKind::EntityReference(reference) = expression.kind() else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            let public_id = reference
                .as_resolved()
                .and_then(|reference| reference.project_entity_public_id(identity.kind().family()));
            (public_id.as_ref() == Some(identity.public_id())
                && *ty == TypeKind::presentation_address_reference(identity.kind()))
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::Value(value) => validate_value(
            symbols,
            checked_callables,
            topology.generation(),
            modules,
            value,
        ),
        CheckedExpressionResolution::Select(select) => match select {
            CheckedSelectResolution::Method(method) => method
                .has_valid_receiver_identity()
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog),
            CheckedSelectResolution::AgentField { field, receiver } => {
                let target =
                    validate_builtin_field_receiver(modules, expressions, owner, *receiver)?;
                (target.agent_field_type(field.as_label()) == Some((*field, ty.clone())))
                    .then_some(())
                    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
            }
            CheckedSelectResolution::ProgressField { field, receiver } => {
                let target =
                    validate_builtin_field_receiver(modules, expressions, owner, *receiver)?;
                (target == &TypeKind::Progress && field.ty() == *ty)
                    .then_some(())
                    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
            }
            CheckedSelectResolution::Field(selection) => validate_field_selection(
                semantic_shapes,
                modules,
                expressions,
                owner,
                ty,
                selection.selection(),
            ),
            CheckedSelectResolution::DialogueView {
                projection,
                field,
                receiver,
            } => {
                validate_builtin_field_receiver(modules, expressions, owner, *receiver)?;
                validate_field_selection(semantic_shapes, modules, expressions, owner, ty, field)?;
                (match projection {
                    crate::dialogue_view::DialogueProjectionCoordinate::Character(character) => {
                        character.field()
                    }
                    other => other.field(),
                } == field.diagnostic_name().as_str())
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
            }
        },
        CheckedExpressionResolution::Nominal(nominal) => {
            validate_nominal(symbols, modules, nominal)
        }
        CheckedExpressionResolution::Variant(variant) => {
            validate_variant(symbols, modules, variant)
        }
        CheckedExpressionResolution::CompileTimeEnum(_) => Ok(()),
        CheckedExpressionResolution::CharacterDialogueFactory(factory) => {
            validate_character_dialogue_call(
                symbols,
                modules,
                expressions,
                owner,
                factory.target(),
                factory.patch(),
            )
        }
        CheckedExpressionResolution::CharacterDialogueReconfigure(reconfigure) => {
            validate_character_dialogue_call(
                symbols,
                modules,
                expressions,
                owner,
                reconfigure.target(),
                reconfigure.patch(),
            )
        }
        CheckedExpressionResolution::DialogueApplication {
            target,
            application_patch,
            ..
        } => {
            validate_character_dialogue_application_target(
                symbols,
                modules,
                expressions,
                owner,
                target,
            )?;
            application_patch
                .as_ref()
                .map(|patch| {
                    validate_character_dialogue_patch(
                        modules,
                        expressions,
                        target.expression(),
                        patch,
                    )
                })
                .transpose()
                .map(|_| ())
        }
        CheckedExpressionResolution::ContentApplication(_) => {
            let expression = resolve_module(modules, owner.module())?
                .resolve_expr(owner)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            matches!(
                expression.kind(),
                HirExprKind::AttachedContentApplication(application)
                    if matches!(
                        application.family(),
                        arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::ContentCall {
                            ..
                        }
                    )
            )
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::ViewFxApplication(application) => {
            let expression = resolve_module(modules, owner.module())?
                .resolve_expr(owner)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            if !matches!(expression.kind(), HirExprKind::Call(_)) || ty != &TypeKind::ViewValue {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            for argument in application.arguments() {
                if let super::CheckedFxBindingDecision::Explicit(
                    super::CheckedViewFxBinding::Reactive(program),
                ) = argument.decision()
                    && program.program().schema().return_type() != program.return_type()
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            Ok(())
        }
        CheckedExpressionResolution::CompileTimeCallee(callee) => {
            let expected = match callee {
                super::CheckedCompileTimeCallee::View(view) => TypeKind::CompileTimeCallable(
                    crate::types::CompileTimeCallableType::View(*view),
                ),
                super::CheckedCompileTimeCallee::Style(style) => TypeKind::CompileTimeCallable(
                    crate::types::CompileTimeCallableType::Style(*style),
                ),
            };
            (ty == &expected)
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::TypeValue(value) => {
            let expected = value.ty();
            (ty == &expected)
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::CompileTimeScalar(scalar) => validate_expression_resolution(
            symbols,
            checked_callables,
            semantic_shapes,
            topology,
            modules,
            dialogue_lines,
            expressions,
            owner,
            ty,
            scalar.original(),
            structural_edges,
            coordinates,
        ),
        CheckedExpressionResolution::DialogueLineReference(target)
        | CheckedExpressionResolution::DialogueLineCoordinate(target) => dialogue_lines
            .get(target)
            .map(|_| ())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily),
        CheckedExpressionResolution::DialogueTextKeyCoordinate(target) => dialogue_lines
            .records()
            .iter()
            .any(|line| line.text_key() == target)
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily),
        CheckedExpressionResolution::Try(tried) => validate_checked_try(
            symbols,
            modules,
            expressions,
            owner,
            tried,
            structural_edges,
            coordinates,
        ),
        CheckedExpressionResolution::Choice(choice) => {
            validate_choice(symbols, checked_callables, modules, owner, choice)
        }
        CheckedExpressionResolution::StageLook(look) => {
            let expression = resolve_module(modules, owner.module())?
                .resolve_expr(owner)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let HirExprKind::ShortVariant(authored) = expression.kind() else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            let authored = authored
                .as_resolved()
                .ok_or(FinalSemanticAnalysisError::RecoveredOwner)?;
            (look.matches_type(ty) && look.diagnostic_name() == authored)
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::Thread(thread) => {
            matches!(ty, TypeKind::ThreadHandle(payload) if payload.as_ref() == thread.result())
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedExpressionResolution::Await(_)
        | CheckedExpressionResolution::PostfixBracket(_)
        | CheckedExpressionResolution::Effect(_)
        | CheckedExpressionResolution::ViewCall(_)
        | CheckedExpressionResolution::Structural
        | CheckedExpressionResolution::Scope(_)
        | CheckedExpressionResolution::Literal(_)
        | CheckedExpressionResolution::Call => Ok(()),
    }
}

fn validate_checked_try(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    tried: &CheckedTry,
    structural_edges: &CheckedStructuralEdgeDraft,
    coordinates: &SemanticCoordinateIndex<'_, '_>,
) -> Result<(), FinalSemanticAnalysisError> {
    let operand_id = structural_edges
        .exact_operand_child(owner)
        .map_err(FinalSemanticAnalysisError::from)?;
    let operand = expressions
        .get(&operand_id)
        .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
    let operand_type = operand
        .value_type()
        .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner: operand_id })?;
    let stored_operand = tried.operand();
    if stored_operand.lookup_owner() != operand_id {
        return Err(FinalSemanticAnalysisError::TryOperandAuthority {
            violation: super::CheckedTryOperandAuthorityViolation::OperandChildMismatch {
                owner,
                expected: operand_id,
                actual: stored_operand.lookup_owner(),
            },
        });
    }
    if stored_operand.value_type() != operand_type {
        return Err(FinalSemanticAnalysisError::TryOperandAuthority {
            violation: super::CheckedTryOperandAuthorityViolation::OperandTypeMismatch {
                owner,
                expected: Box::new(operand_type.clone()),
                actual: Box::new(stored_operand.value_type().clone()),
            },
        });
    }
    let expected_coordinate = coordinates
        .expression(operand_id)
        .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
    if stored_operand.coordinate() != &expected_coordinate {
        return Err(FinalSemanticAnalysisError::TryOperandAuthority {
            violation: super::CheckedTryOperandAuthorityViolation::OperandCoordinateMismatch {
                owner,
                expected: Box::new(expected_coordinate),
                actual: Box::new(stored_operand.coordinate().clone()),
            },
        });
    }

    let carrier_type = tried.carrier().as_type();
    if operand_type != &carrier_type {
        return Err(FinalSemanticAnalysisError::TryOperandAuthority {
            violation: super::CheckedTryOperandAuthorityViolation::OperandTypeMismatch {
                owner,
                expected: Box::new(carrier_type),
                actual: Box::new(operand_type.clone()),
            },
        });
    }
    let carrier_matches = match (tried.carrier(), operand_type) {
        (CheckedTryCarrier::Result { success, residual }, TypeKind::Result { ok, error }) => {
            success == ok.as_ref() && residual.as_ref() == error.as_ref()
        }
        (CheckedTryCarrier::Option { success }, TypeKind::Option(item)) => success == item.as_ref(),
        _ => false,
    };
    if !carrier_matches {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    match tried.boundary().owner() {
        CheckedTryBoundaryOwner::Infallible => {
            if tried.boundary().boundary_type() != &carrier_type || !tried.carrier().is_infallible()
            {
                return Err(try_boundary_authority_failure(owner, tried, None));
            }
            Ok(())
        }
        CheckedTryBoundaryOwner::CarrierBlock(boundary) => {
            let boundary_expression = resolve_module(modules, boundary.lookup_owner().module())?
                .resolve_expr(boundary.lookup_owner())
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let HirExprKind::ComputationBlock(block) = boundary_expression.kind() else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            let family_matches = matches!(
                (block.kind(), tried.carrier()),
                (
                    arcweft_lang_hir::expr::HirComputationBlockKind::Result,
                    CheckedTryCarrier::Result { .. }
                ) | (
                    arcweft_lang_hir::expr::HirComputationBlockKind::Option,
                    CheckedTryCarrier::Option { .. }
                )
            );
            let boundary_fact = expressions
                .get(&boundary.lookup_owner())
                .and_then(CheckedExpression::carrier_block)
                .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                    owner: boundary.lookup_owner(),
                })?;
            if !family_matches || boundary_fact.carrier_type() != tried.boundary().boundary_type() {
                return Err(try_boundary_authority_failure(
                    owner,
                    tried,
                    Some(boundary_fact.carrier_type()),
                ));
            }
            boundary_fact
                .accepts_carrier(tried.carrier())
                .then_some(())
                .ok_or_else(|| {
                    try_boundary_authority_failure(owner, tried, Some(boundary_fact.carrier_type()))
                })
        }
        CheckedTryBoundaryOwner::Callable(super::CheckedCallableBoundary::FunctionSite(site)) => {
            let boundary = site.site();
            let expression = resolve_module(modules, boundary.lookup_owner().module())?
                .resolve_expr(boundary.lookup_owner())
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let valid_site = match site {
                CheckedFunctionSiteBoundary::Explicit(_) => {
                    matches!(expression.kind(), HirExprKind::Closure(_))
                }
                CheckedFunctionSiteBoundary::Implicit { callable, .. } => {
                    matches!(
                        expressions.get(&boundary.lookup_owner())
                            .map(CheckedExpression::resolution),
                        Some(CheckedExpressionResolution::ImplicitCallable(found))
                            if found.identity() == *callable
                    )
                }
            };
            if !valid_site {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            tried
                .carrier()
                .accepts_boundary_type(tried.boundary().boundary_type())
                .then_some(())
                .ok_or_else(|| {
                    try_boundary_authority_failure(
                        owner,
                        tried,
                        Some(tried.boundary().boundary_type()),
                    )
                })
        }
        CheckedTryBoundaryOwner::Callable(super::CheckedCallableBoundary::Thread(boundary)) => {
            let expression = resolve_module(modules, boundary.lookup_owner().module())?
                .resolve_expr(boundary.lookup_owner())
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let result = expressions
                .get(&boundary.lookup_owner())
                .and_then(CheckedExpression::value_type);
            if !matches!(expression.kind(), HirExprKind::Thread(_)) {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let Some(TypeKind::ThreadHandle(result)) = result else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            (result.as_ref() == tried.boundary().boundary_type()
                && tried.carrier().accepts_boundary_type(result))
            .then_some(())
            .ok_or_else(|| try_boundary_authority_failure(owner, tried, Some(result)))
        }
        CheckedTryBoundaryOwner::Callable(super::CheckedCallableBoundary::Declaration(
            boundary,
        )) => {
            let valid_declaration = symbols
                .callable_symbols()
                .any(|symbol| symbol.declaration() == boundary.declaration());
            if !valid_declaration {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            tried
                .carrier()
                .accepts_boundary_type(tried.boundary().boundary_type())
                .then_some(())
                .ok_or_else(|| {
                    try_boundary_authority_failure(
                        owner,
                        tried,
                        Some(tried.boundary().boundary_type()),
                    )
                })
        }
    }
}

fn try_boundary_authority_failure(
    owner: ExprId,
    tried: &CheckedTry,
    boundary: Option<&TypeKind>,
) -> FinalSemanticAnalysisError {
    FinalSemanticAnalysisError::TryOperandAuthority {
        violation: super::CheckedTryOperandAuthorityViolation::BoundaryMismatch {
            owner,
            carrier: Box::new(tried.carrier().as_type()),
            boundary: boundary.cloned().map(Box::new),
        },
    }
}

fn validate_builtin_field_receiver<'a>(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &'a BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    receiver: ExprId,
) -> Result<&'a TypeKind, FinalSemanticAnalysisError> {
    let source = resolve_module(modules, owner.module())?
        .resolve_expr(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    if !matches!(source.kind(), HirExprKind::Select(select) if select.target() == receiver) {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    expressions
        .get(&receiver)
        .and_then(CheckedExpression::value_type)
        .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner: receiver })
}

fn validate_field_selection(
    semantic_shapes: &super::semantic_shapes::AcceptedSemanticShapeCatalog,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    ty: &TypeKind,
    selection: &super::CheckedFieldSelection,
) -> Result<(), FinalSemanticAnalysisError> {
    let module = resolve_module(modules, owner.module())?;
    let expression = module
        .resolve_expr(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    let target_type = match expression.kind() {
        HirExprKind::Select(select) => {
            let target = expressions.get(&select.target()).ok_or(
                FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                    owner: select.target(),
                },
            )?;
            target
                .value_type()
                .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                    owner: select.target(),
                })?
                .clone()
        }
        HirExprKind::Path(path) => {
            let path = path
                .as_resolved()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            if path.root() != arcweft_lang_hir::leaf::HirPathRoot::ImplicitCrate
                || path.segments().len() < 2
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let mut base_path = path.clone();
            let mut names = Vec::new();
            while base_path.segments().len() > 1 {
                let Some((base, arcweft_lang_hir::leaf::HirPathSegment::Identifier(name))) =
                    base_path.split_terminal_segment()
                else {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                };
                names.push(name);
                base_path = base;
            }
            let checked = expressions
                .get(&owner)
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            let place = checked
                .mutable_place()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            let field_place = place
                .fields()
                .last()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            if field_place != selection
                || names.len() != place.fields().len()
                || !names
                    .iter()
                    .rev()
                    .zip(place.fields())
                    .all(|(name, field)| name.as_str() == field.diagnostic_name().as_str())
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let source = required_expression_source(module, owner, HirExprSourceRole::Whole)?;
            if !matches!(
                module.lookup_path_local(expression.scope(), &base_path, &source),
                Ok(LocalLookup::Found(base)) if base == place.local_id()
            ) {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            return (matches!(
                selection.field(),
                crate::record_field::CheckedRecordFieldSemanticId::Project(_)
            ) && selection
                .runtime_field()
                .is_some_and(|field| field.zero_based() == selection.declaration_ordinal())
                && ty.semantic_identity_digest()? == selection.field_type())
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        _ => return Err(FinalSemanticAnalysisError::WrongPayloadFamily),
    };
    let valid_family = match (selection.field(), selection.runtime_field(), &target_type) {
        (
            crate::record_field::CheckedRecordFieldSemanticId::Project(_),
            Some(runtime_field),
            TypeKind::ProjectNominal(_),
        ) => runtime_field.zero_based() == selection.declaration_ordinal(),
        (
            crate::record_field::CheckedRecordFieldSemanticId::Environment(semantic_id),
            None,
            TypeKind::Named(_) | TypeKind::AcceptedNominal(_),
        ) => {
            semantic_id
                == crate::env::nominal::AcceptedEnvironmentFieldSemanticId::issue(
                    selection.owner_type(),
                    selection.declaration_ordinal(),
                    selection.field_type(),
                )
        }
        (crate::record_field::CheckedRecordFieldSemanticId::Environment(semantic_id), None, _) => {
            semantic_shapes
                .environment_record(selection.owner_type())
                .filter(|record| record.ty() == &target_type)
                .and_then(|record| record.field(selection.diagnostic_name().as_str()))
                .is_some_and(|field| {
                    field.semantic_id() == semantic_id
                        && field.ordinal() == selection.declaration_ordinal()
                        && field.type_digest() == selection.field_type()
                })
        }
        _ => false,
    };
    (valid_family
        && target_type.semantic_identity_digest()? == selection.owner_type()
        && ty.semantic_identity_digest()? == selection.field_type())
    .then_some(())
    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
}

fn validate_choice(
    symbols: &ProjectSymbolTable,
    checked_callables: &crate::callable::CheckedCallableCatalog,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    owner: ExprId,
    choice: &CheckedChoice,
) -> Result<(), FinalSemanticAnalysisError> {
    let module = resolve_module(modules, owner.module())?;
    let expression = module
        .resolve_expr(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    let HirExprKind::Choice(authored) = expression.kind() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let public_id = authored
        .id()
        .map(|id| super::choice_identity::public_id(symbols, module, expression.scope(), id))
        .transpose()?;
    if choice.public_id() != public_id.as_ref()
        || choice.option_ids().len() != authored.body().items().len()
    {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    let mut option_ids = BTreeSet::new();
    let mut gotos = Vec::new();
    for (ordinal, (authored, admitted)) in authored
        .body()
        .items()
        .iter()
        .zip(choice.option_ids())
        .enumerate()
    {
        let arcweft_lang_hir::expr::HirChoiceItem::CompactArm(arm) = authored else {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        };
        let expected = super::choice_identity::option_id(arm.id(), public_id.as_ref())?;
        if admitted != &expected
            || Some(admitted) == public_id.as_ref()
            || !option_ids.insert(admitted)
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if let arcweft_lang_hir::expr::HirChoiceCompactAction::Goto(reference) = arm.action() {
            let ordinal = u32::try_from(ordinal)
                .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?;
            let target = super::choice_identity::goto(symbols, module, owner, ordinal, reference)?;
            validate_project_item(symbols, modules, &target)?;
            let source_span = required_expression_source(
                module,
                owner,
                HirExprSourceRole::ChoiceCompactArm {
                    arm: ordinal,
                    part: arcweft_lang_hir::source_index::HirChoiceCompactArmSourcePart::GotoTarget,
                },
            )?;
            checked_callables.validate_empty_flow_transfer(&target, owner, source_span)?;
            gotos.push(super::CheckedChoiceGoto::new(ordinal, target));
        }
    }
    if choice.gotos() != gotos.as_slice() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }

    match (choice.plan(), authored.plan()) {
        (None, None) => {}
        (Some(checked), Some(authored)) if checked.items().len() == authored.items().len() => {
            for (checked, authored) in checked.items().iter().zip(authored.items()) {
                let valid = match (checked, authored) {
                    (
                        CheckedChoicePlanItem::Assignment(checked),
                        HirChoicePlanItem::Assignment { key, .. },
                    ) => CheckedChoicePlanKey::from_hir_name(key) == Some(*checked),
                    (CheckedChoicePlanItem::Timeout, HirChoicePlanItem::Timeout { .. })
                    | (CheckedChoicePlanItem::OnSelect, HirChoicePlanItem::OnSelect { .. }) => true,
                    (
                        CheckedChoicePlanItem::Cancel(checked),
                        HirChoicePlanItem::Cancel { trigger, .. },
                    ) => matches!(
                        (checked.view(), trigger),
                        (CheckedTriggerView::Input, HirTrigger::Input(_))
                            | (CheckedTriggerView::Event, HirTrigger::Event(_))
                            | (CheckedTriggerView::Signal, HirTrigger::Signal { .. })
                            | (CheckedTriggerView::Timeout, HirTrigger::Timeout(_))
                            | (CheckedTriggerView::Select, HirTrigger::Select(_))
                            | (CheckedTriggerView::Task, HirTrigger::Task(_))
                            | (CheckedTriggerView::Scope, HirTrigger::Scope(_))
                            | (CheckedTriggerView::Expression, HirTrigger::Expression(_))
                    ),
                    _ => false,
                };
                if !valid {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
        }
        _ => return Err(FinalSemanticAnalysisError::WrongPayloadFamily),
    }
    Ok(())
}

fn validate_implicit_callable(
    symbols: &ProjectSymbolTable,
    checked_callables: &crate::callable::CheckedCallableCatalog,
    semantic_shapes: &super::semantic_shapes::AcceptedSemanticShapeCatalog,
    topology: &Arc<HirProjectEvaluationTopology>,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    dialogue_lines: &arcweft_lang_hir::project::AcceptedDialogueLineInventory,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    callable: &CheckedImplicitCallable,
    structural_edges: &CheckedStructuralEdgeDraft,
    coordinates: &SemanticCoordinateIndex<'_, '_>,
) -> Result<(), FinalSemanticAnalysisError> {
    let checked = expressions
        .get(&owner)
        .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
    let checked_type = checked
        .source_value_type()
        .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
    let TypeKind::Function {
        params,
        return_type,
        ..
    } = checked_type
    else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    if params.len() != 1
        || &params[0] != callable.parameter()
        || return_type.as_ref() != callable.result()
        || checked_type.semantic_identity_digest()? != callable.function_type()
        || callable.parameter_occurrences().is_empty()
    {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    callable.validate_authority(topology, owner)?;
    for occurrence in callable.parameter_occurrences() {
        let placeholder = occurrence.lookup_expression();
        let expression = resolve_module(modules, placeholder.module())?
            .resolve_expr(placeholder)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        let (resolution, type_matches) = if placeholder == owner {
            let resolution = match callable.body() {
                CheckedImplicitCallableBody::Plain(resolution) => resolution.resolution(),
                CheckedImplicitCallableBody::Try(_) | CheckedImplicitCallableBody::Pipe(_) => {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            };
            (resolution, true)
        } else {
            let fact = expressions
                .get(&placeholder)
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            (
                fact.resolution(),
                fact.source_value_type() == Some(callable.parameter()),
            )
        };
        if !matches!(
            expression.kind(),
            HirExprKind::Placeholder(HirPlaceholderKind::PartialApplication)
        ) || !type_matches
            || !matches!(
                resolution,
                CheckedExpressionResolution::ImplicitParameter(parameter)
                    if parameter.callable() == callable.identity()
                        && parameter.occurrence_ordinal() == occurrence.ordinal()
                        && parameter.parameter_type()
                            == callable.parameter().semantic_identity_digest()?
            )
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
    }
    match callable.body() {
        CheckedImplicitCallableBody::Plain(resolution) => validate_expression_resolution(
            symbols,
            checked_callables,
            semantic_shapes,
            topology,
            modules,
            dialogue_lines,
            expressions,
            owner,
            callable.result(),
            resolution.resolution(),
            structural_edges,
            coordinates,
        ),
        CheckedImplicitCallableBody::Try(tried) => validate_checked_try(
            symbols,
            modules,
            expressions,
            owner,
            tried,
            structural_edges,
            coordinates,
        ),
        CheckedImplicitCallableBody::Pipe(pipe) => {
            validate_pipe(topology, modules, expressions, owner, pipe)
        }
    }
}

fn validate_explicit_closure(
    topology: &Arc<HirProjectEvaluationTopology>,
    owner: ExprId,
    checked: &super::CheckedClosure,
) -> Result<(), FinalSemanticAnalysisError> {
    checked.validate_authority(topology, owner)?;
    Ok(())
}

fn validate_implicit_parameter(
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    parameter: &super::CheckedImplicitParameter,
) -> Result<(), FinalSemanticAnalysisError> {
    for callable_fact in expressions.values() {
        let CheckedExpressionResolution::ImplicitCallable(implicit) = callable_fact.resolution()
        else {
            continue;
        };
        if implicit.identity() != parameter.callable() {
            continue;
        }
        let parameter_type = implicit.parameter().semantic_identity_digest()?;
        if parameter.parameter_type() == parameter_type
            && implicit.parameter_occurrences().iter().any(|occurrence| {
                occurrence.lookup_expression() == owner
                    && occurrence.ordinal() == parameter.occurrence_ordinal()
            })
        {
            return Ok(());
        }
    }
    Err(FinalSemanticAnalysisError::WrongPayloadFamily)
}

fn validate_pipe(
    topology: &Arc<HirProjectEvaluationTopology>,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    pipe: &CheckedPipe,
) -> Result<(), FinalSemanticAnalysisError> {
    let module = resolve_module(modules, owner.module())?;
    let module_topology = topology
        .module(owner.module())
        .filter(|topology| topology.snapshot() == module.snapshot_id())
        .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
    let region = module_topology
        .expression_uses()
        .pipe_left_region(owner)
        .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
    if region.left() != pipe.lookup_left() || region.right() != pipe.lookup_right() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    let placeholders = region
        .placeholders()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
    if placeholders.len() != pipe.occurrences().len()
        || placeholders.iter().zip(pipe.occurrences()).enumerate().any(
            |(ordinal, (placeholder, occurrence))| {
                occurrence.lookup_expression() != *placeholder
                    || u32::try_from(ordinal).ok() != Some(occurrence.ordinal())
            },
        )
    {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    let left_type = expressions
        .get(&pipe.lookup_left())
        .and_then(CheckedExpression::value_type)
        .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
            owner: pipe.lookup_left(),
        })?;
    if left_type.semantic_identity_digest()? != pipe.value_type() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    for (placeholder, occurrence) in placeholders.iter().zip(pipe.occurrences()) {
        let fact = expressions
            .get(placeholder)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        if !matches!(
            fact.resolution(),
            CheckedExpressionResolution::PipeLeft(pipe_left)
                if pipe_left.binding_identity() == pipe.binding_identity()
                    && pipe_left.occurrence_ordinal() == occurrence.ordinal()
                    && pipe_left.value_type() == pipe.value_type()
        ) {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
    }
    Ok(())
}

fn validate_pipe_left(
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    ty: &TypeKind,
    pipe: &CheckedPipeLeft,
) -> Result<(), FinalSemanticAnalysisError> {
    if pipe.value_type() != ty.semantic_identity_digest()? {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    expressions
        .values()
        .find_map(|pipe_fact| match pipe_fact.resolution() {
            CheckedExpressionResolution::Pipe(checked)
                if checked.value_type() == pipe.value_type()
                    && checked.binding_identity() == pipe.binding_identity()
                    && checked.occurrences().iter().any(|occurrence| {
                        occurrence.lookup_expression() == owner
                            && occurrence.ordinal() == pipe.occurrence_ordinal()
                    }) =>
            {
                Some(())
            }
            _ => None,
        })
        .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
}

fn validate_value(
    symbols: &ProjectSymbolTable,
    checked_callables: &crate::callable::CheckedCallableCatalog,
    generation: &Arc<arcweft_lang_hir::project::AcceptedHirProjectGeneration>,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    value: &CheckedValueResolution,
) -> Result<(), FinalSemanticAnalysisError> {
    match value {
        CheckedValueResolution::Local(local) => resolve_module(modules, local.module())?
            .resolve_local(*local)
            .map(|_| ())
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner),
        CheckedValueResolution::CharacterField { receiver, .. } => {
            validate_value(symbols, checked_callables, generation, modules, receiver)
        }
        CheckedValueResolution::ProjectCallable(callable) => {
            validate_callable(symbols, modules, callable)
        }
        CheckedValueResolution::EnvironmentCallable(callable) => {
            if !matches!(
                callable.declaration(),
                crate::callable::CheckedCallableDeclaration::Environment(_)
            ) {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            }
            let facts = checked_callables
                .callable(callable)
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            matches!(
                facts.record().key(),
                crate::callable::CallableLookupKey::Free(_)
            )
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedValueResolution::ProjectItem(item) => validate_project_item(symbols, modules, item),
        CheckedValueResolution::ImportedProjectEntity(entity) => entity
            .has_valid_analysis_binding(symbols, generation)
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::InvalidOwner),
        CheckedValueResolution::Entry(entry) => validate_entry_reference(modules, entry),
        CheckedValueResolution::CatalogAsset(_)
        | CheckedValueResolution::DialogueVoiceReference(_)
        | CheckedValueResolution::LineContext
        | CheckedValueResolution::RegistryRead(_)
        | CheckedValueResolution::PresentationAddress(_)
        | CheckedValueResolution::Registered(_)
        | CheckedValueResolution::Constant(_) => Ok(()),
    }
}

fn validate_entry_reference(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    entry: &CheckedEntryReference,
) -> Result<(), FinalSemanticAnalysisError> {
    let item = resolve_item(modules, entry.lookup_owner())?;
    let HirItemKind::Entry(declaration) = item.kind() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let Some(HirIdRef::Absolute(public_id)) =
        declaration.id().value().and_then(|id| id.as_resolved())
    else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    (public_id.as_str() == entry.diagnostic_public_id().as_str())
        .then_some(())
        .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
}

pub(super) fn validate_patterns(
    symbols: &ProjectSymbolTable,
    generation: &Arc<arcweft_lang_hir::project::AcceptedHirProjectGeneration>,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    types: &BTreeMap<TypeId, TypeKind>,
    patterns: &BTreeMap<PatternId, CheckedPattern>,
    locals: &BTreeMap<LocalId, super::CheckedBinding>,
) -> Result<(), FinalSemanticAnalysisError> {
    for (&owner, fact) in patterns {
        let pattern = resolve_module(modules, owner.module())?
            .resolve_pattern(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if pattern.is_poisoned() {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        }
        if fact.ty().contains_nominal_poison() {
            return Err(FinalSemanticAnalysisError::PoisonedType);
        }
        let matches = match (pattern.kind(), fact.resolution()) {
            (HirPatternKind::Literal(authored), CheckedPatternResolution::Literal(checked)) => {
                authored == checked
            }
            (HirPatternKind::EntityReference(_), CheckedPatternResolution::Entity(item)) => {
                validate_project_item(symbols, modules, item).is_ok() && &item.ty() == fact.ty()
            }
            (
                HirPatternKind::EntityReference(_),
                CheckedPatternResolution::ImportedProjectEntity(entity),
            ) => {
                entity.has_valid_analysis_binding(symbols, generation) && &entity.ty() == fact.ty()
            }
            (
                HirPatternKind::EntityReference(reference),
                CheckedPatternResolution::PresentationAddress(identity),
            ) => {
                reference
                    .as_resolved()
                    .and_then(|reference| {
                        reference.project_entity_public_id(identity.kind().family())
                    })
                    .as_ref()
                    == Some(identity.public_id())
                    && fact.ty() == &TypeKind::presentation_address_reference(identity.kind())
            }
            (HirPatternKind::Variant(_), CheckedPatternResolution::Variant(variant)) => {
                validate_variant(symbols, modules, variant).is_ok()
            }
            (HirPatternKind::Record { .. }, CheckedPatternResolution::Record(record)) => {
                let exact_owner = match record.owner() {
                    super::CheckedRecordPatternOwner::Project { nominal, .. } => {
                        validate_nominal(symbols, modules, nominal).is_ok()
                    }
                    super::CheckedRecordPatternOwner::Environment { record } => {
                        record.semantic_type() == fact.ty().semantic_identity_digest()?
                    }
                    super::CheckedRecordPatternOwner::VariantPayload { payload, .. } => {
                        fact.ty() == &TypeKind::VariantPayload(Box::new(payload.to_type()))
                    }
                };
                exact_owner
                    && record.owner().semantic_type() == fact.ty().semantic_identity_digest()?
            }
            (
                HirPatternKind::TypedBinding {
                    binding,
                    ty: annotation,
                },
                CheckedPatternResolution::TypedBinding(checked),
            ) => {
                let arcweft_lang_hir::pattern::HirPatternBinding::Bound { local, .. } = binding
                else {
                    return Err(FinalSemanticAnalysisError::RecoveredOwner);
                };
                if locals.get(local).map(CheckedBinding::ty) != Some(checked.annotation()) {
                    return Err(FinalSemanticAnalysisError::LocalTypeUnavailable { owner: *local });
                }
                let mut compatibility_control = NoopTypeCompatibilityControl;
                let relation = match fact.ty() {
                    // Choice patterns retain the scrutinee-to-annotation
                    // direction. Reversing this would turn a multi-
                    // alternative scrutinee into an apparent single-choice
                    // success and discard the unique-injection rule.
                    TypeKind::Choice(_) => fact.ty().accepts_with(
                        checked.annotation(),
                        TypeCompatibilityPolicy::Invariant,
                        &mut compatibility_control,
                    ),
                    _ => checked.annotation().accepts_with(
                        fact.ty(),
                        TypeCompatibilityPolicy::Invariant,
                        &mut compatibility_control,
                    ),
                };
                let compatible = match relation {
                    Ok(compatible) => compatible,
                    Err(TypeCompatibilityFailure::Forbidden { kind, .. }) => {
                        return Err(match kind {
                            TypeCompatibilityForbidden::Error
                            | TypeCompatibilityForbidden::ArrayLengthError => {
                                FinalSemanticAnalysisError::PoisonedType
                            }
                            TypeCompatibilityForbidden::Projection
                            | TypeCompatibilityForbidden::Placeholder
                            | TypeCompatibilityForbidden::ArrayLengthInferred
                            | TypeCompatibilityForbidden::UnknownEffectTail => {
                                FinalSemanticAnalysisError::WrongPayloadFamily
                            }
                        });
                    }
                    Err(TypeCompatibilityFailure::Control(error)) => match error {},
                };
                types
                    .get(annotation)
                    .and_then(|annotation| {
                        super::CheckedTypedBinding::try_new(annotation.clone(), fact.ty())
                    })
                    .as_ref()
                    == Some(checked)
                    && checked.has_valid_semantic_identity()
                    && compatible
            }
            (
                HirPatternKind::Binding(_)
                | HirPatternKind::MutableBinding(_)
                | HirPatternKind::Discard
                | HirPatternKind::Tuple { .. }
                | HirPatternKind::BracketSequence { .. }
                | HirPatternKind::WholeBinding { .. }
                | HirPatternKind::Or { .. },
                CheckedPatternResolution::Structural,
            ) => true,
            _ => false,
        };
        if !matches {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
    }
    Ok(())
}

fn validate_character_dialogue_target(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    target: &CheckedCharacterDialogueTarget,
) -> Result<(), FinalSemanticAnalysisError> {
    let checked = expressions
        .get(&target.expression())
        .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
    let checked_type =
        checked
            .value_type()
            .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                owner: target.expression(),
            })?;
    match target {
        CheckedCharacterDialogueTarget::Character {
            item: Some(item),
            character,
            ..
        } => {
            if item.family() != DeclarationIdentityFamily::Character {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            if item.character().as_ref() != character.exact()
                || !checked_type.is_entity_ref_kind(&crate::types::EntityKind::Character)
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            validate_project_item(symbols, modules, item)
        }
        CheckedCharacterDialogueTarget::Character {
            item: None,
            character,
            ..
        } => (character.exact().is_none()
            && checked_type.is_entity_ref_kind(&crate::types::EntityKind::Character))
        .then_some(())
        .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily),
        CheckedCharacterDialogueTarget::Dialogue { ty, .. } => (checked_type
            == &TypeKind::CharacterDialogue(ty.clone()))
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily),
    }
}

fn validate_character_dialogue_call(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    target: &CheckedCharacterDialogueTarget,
    patch: &CheckedCharacterDialoguePatch,
) -> Result<(), FinalSemanticAnalysisError> {
    let module = resolve_module(modules, owner.module())?;
    let expression = module
        .resolve_expr(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    let HirExprKind::Call(call) = expression.kind() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    if !matches!(call.callee(), HirCallCallee::Value { value } if *value == target.expression()) {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    validate_character_dialogue_target(symbols, modules, expressions, target)?;
    validate_character_dialogue_patch(modules, expressions, owner, patch)
}

fn validate_character_dialogue_application_target(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    target: &CheckedCharacterDialogueTarget,
) -> Result<(), FinalSemanticAnalysisError> {
    let expression = resolve_module(modules, owner.module())?
        .resolve_expr(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    let HirExprKind::AttachedContentApplication(application) = expression.kind() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::DialogueLine {
        target: application_target,
        plan,
        coordinates,
    } = application.family()
    else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let _ = (plan, coordinates);
    if *application_target != target.expression() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    validate_character_dialogue_target(symbols, modules, expressions, target)
}

fn validate_character_dialogue_patch(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    patch: &CheckedCharacterDialoguePatch,
) -> Result<(), FinalSemanticAnalysisError> {
    let module = resolve_module(modules, owner.module())?;
    let expression = module
        .resolve_expr(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    let HirExprKind::Call(call) = expression.kind() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let whole = required_expression_source(module, owner, HirExprSourceRole::Whole)?;
    if patch.source() != &whole || patch.fields().len() > call.arguments().len() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }

    let mut argument_sources = Vec::with_capacity(call.arguments().len());
    for index in 0..call.arguments().len() {
        let argument = arcweft_lang_hir::expr::HirCallArgumentOrdinal::try_from_usize(index)
            .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?;
        argument_sources.push(required_expression_source(
            module,
            owner,
            HirExprSourceRole::CallArgument {
                argument,
                part: arcweft_lang_hir::source_index::HirCallArgumentSourcePart::Whole,
            },
        )?);
    }

    let mut last_argument = None;
    let mut coordinates = BTreeSet::new();
    for field in patch.fields() {
        if !coordinates.insert(field.coordinate()) {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let argument_index = argument_sources
            .iter()
            .position(|source| source == field.source())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        if last_argument.is_some_and(|previous| argument_index <= previous) {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        last_argument = Some(argument_index);
        let argument = &call.arguments()[argument_index];
        let checked = expressions
            .get(&argument.value())
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        match field.operation() {
            CheckedPatchOperation::Set { value, ty } => {
                if *value != argument.value() || checked.value_type() != Some(ty) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            CheckedPatchOperation::Clear => {
                if !matches!(
                    checked.resolution(),
                    CheckedExpressionResolution::Variant(variant)
                        if matches!(variant.owner().kind(), CheckedVariantOwnerKind::Option { .. })
                            && variant.ordinal() == 1
                ) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
        }
    }
    Ok(())
}

fn required_expression_source(
    module: &HirModule,
    owner: ExprId,
    role: HirExprSourceRole,
) -> Result<arcweft_source::SourceSpan, FinalSemanticAnalysisError> {
    required_source(module, HirSourceQuery::Expr { owner, role })
}

fn required_source(
    module: &HirModule,
    query: HirSourceQuery,
) -> Result<arcweft_source::SourceSpan, FinalSemanticAnalysisError> {
    let lookup = module
        .source_site(module.provenance().source_identity(), query)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    match lookup.presence() {
        HirSourcePresence::Present(HirSourceSite::Span(span)) => Ok(span.clone()),
        HirSourcePresence::Present(HirSourceSite::Insertion(_))
        | HirSourcePresence::AbsentOptional => Err(FinalSemanticAnalysisError::InvalidOwner),
    }
}

fn validate_project_item(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    item: &CheckedProjectItem,
) -> Result<(), FinalSemanticAnalysisError> {
    if !item.has_valid_semantic_identity() {
        return Err(FinalSemanticAnalysisError::InvalidOwner);
    }
    match item.owner() {
        CheckedProjectItemOwner::Retained(owner) => {
            let accepted = symbols
                .retained(item.public_id())
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            if accepted.owner() != *owner || accepted.family() != item.family() {
                return Err(FinalSemanticAnalysisError::InvalidOwner);
            }
            if let Some(payload) = accepted.action_payload()
                && !matches!(item.ty(), TypeKind::Ref(entity)
                    if entity.kind() == &crate::types::EntityKind::Action
                    && matches!(entity.value(), Some(TypeKind::ProjectNominal(nominal))
                        if nominal.declaration() == payload && nominal.arguments().is_empty()))
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let owner = resolve_item(modules, *owner)?;
            let family_matches = owner.kind().retained_header().is_some_and(|header| {
                header.family() == accepted.family()
                    && header.public_id().resolved() == Some(accepted.public_id())
            });
            family_matches
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedProjectItemOwner::Flow {
            declaration,
            item: owner,
        } => {
            let arcweft_lang_hir::symbol::CallableDeclarationKey::Flow(flow) = declaration else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            };
            if item.family() != DeclarationIdentityFamily::Flow
                || item.public_id() != flow.public_id()
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let symbol = symbols
                .callable(declaration)
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            if symbol.source_item() != *owner || symbol.owner() != CallableDeclarationOwner::Flow {
                return Err(FinalSemanticAnalysisError::InvalidOwner);
            }
            matches!(resolve_item(modules, *owner)?.kind(), HirItemKind::Flow(_))
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)
        }
        CheckedProjectItemOwner::External(declaration) => {
            let character = item
                .character()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            if item.family() != DeclarationIdentityFamily::Character
                || character.as_str() != item.public_id().as_str()
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let external = symbols
                .external(*declaration)
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            (external.canonical_path().canonical_string() == character.as_str())
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)
        }
    }
}

pub(super) fn validate_statements(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    locals: &BTreeMap<LocalId, CheckedBinding>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    statements: &BTreeMap<StmtId, CheckedStatement>,
) -> Result<(), FinalSemanticAnalysisError> {
    for (&owner, fact) in statements {
        let statement = resolve_module(modules, owner.module())?
            .resolve_stmt(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if statement.is_poisoned() {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        }
        match fact.payload() {
            CheckedStatementPayload::RegistryWrite(write) => {
                let arcweft_lang_hir::stmt::HirStmtKind::LifetimeSet { target, value } =
                    statement.kind()
                else {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                };
                write.address().validate_statement(
                    resolve_module(modules, owner.module())?,
                    owner,
                    *target,
                )?;
                if write.value() != *value
                    || expressions
                        .get(value)
                        .and_then(CheckedExpression::value_type)
                        != Some(write.value_type())
                    || !matches!(expressions.get(target).map(CheckedExpression::resolution),
                        Some(CheckedExpressionResolution::RegistryAddress(address)) if address.as_ref() == write.address())
                    || !fact.effects().contains(write.address().effect())
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            CheckedStatementPayload::Assignment(assignment) => {
                let place = assignment.place();
                let valid = locals
                    .get(&place.local_id())
                    .is_some_and(|root| place.matches_types(root.ty(), assignment.value_type()))
                    && (!place.fields().is_empty()
                        || resolve_module(modules, place.local_id().module())?
                            .resolve_local(place.local_id())
                            .is_ok_and(|local| local.is_mutable_binding()));
                if !valid {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            CheckedStatementPayload::EvaluatedEffect(effect) => {
                let arcweft_lang_hir::stmt::HirStmtKind::Expression { expression } =
                    statement.kind()
                else {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                };
                if *expression != effect.site_root()
                    || expressions
                        .get(expression)
                        .and_then(CheckedExpression::evaluated_effect)
                        .is_none_or(|checked| checked.reference() != *effect)
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            CheckedStatementPayload::Iteration(iteration) => {
                validate_iteration(modules, iteration)?;
            }
            CheckedStatementPayload::Suspension(suspension) => {
                let super::CheckedSuspensionStatement::Wait { target } = suspension.as_ref();
                if !matches!(statement.kind(), arcweft_lang_hir::stmt::HirStmtKind::Wait { target: actual } if actual == target)
                    || expressions
                        .get(target)
                        .and_then(CheckedExpression::value_type)
                        != Some(&crate::types::TypeKind::Duration)
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
            CheckedStatementPayload::Structural
            | CheckedStatementPayload::Assertion(_)
            | CheckedStatementPayload::Defer(_)
            | CheckedStatementPayload::ControlTransfer(_)
            | CheckedStatementPayload::Trigger(_)
            | CheckedStatementPayload::UnsafeAudit(_)
            | CheckedStatementPayload::Select(_)
            | CheckedStatementPayload::SourceLocale(_)
            | CheckedStatementPayload::Scope(_)
            | CheckedStatementPayload::Include(_)
            | CheckedStatementPayload::Yield => {}
        }
    }
    Ok(())
}

fn validate_iteration(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    iteration: &CheckedIteration,
) -> Result<(), FinalSemanticAnalysisError> {
    match iteration {
        CheckedIteration::Builtin { item, .. } => (!item.contains_nominal_poison())
            .then_some(())
            .ok_or(FinalSemanticAnalysisError::PoisonedType),
        CheckedIteration::Witness {
            source,
            item,
            into_iter,
            into_iterator,
            iterator,
        } => {
            if source.contains_nominal_poison()
                || item.contains_nominal_poison()
                || into_iter.contains_nominal_poison()
            {
                return Err(FinalSemanticAnalysisError::PoisonedType);
            }
            validate_conformance(modules, into_iterator)?;
            validate_conformance(modules, iterator)
        }
        CheckedIteration::IteratorWitness {
            source,
            item,
            iterator,
        } => {
            if source.contains_nominal_poison() || item.contains_nominal_poison() {
                return Err(FinalSemanticAnalysisError::PoisonedType);
            }
            validate_conformance(modules, iterator)
        }
    }
}

fn validate_conformance(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    conformance: &CheckedTraitConformance,
) -> Result<(), FinalSemanticAnalysisError> {
    let implementation = resolve_item(modules, conformance.implementation())?;
    let HirItemKind::Impl(implementation) = implementation.kind() else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let method = implementation
        .members()
        .get(usize::from(conformance.method()));
    let Some(arcweft_lang_hir::item::HirImplMember::Function(method)) = method else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    if conformance.declaration().kind() != arcweft_lang_hir::symbol::ImplMethodKind::Trait
        || method
            .name()
            .resolved()
            .map(arcweft_lang_hir::leaf::HirName::as_str)
            != Some(conformance.declaration().method().as_str())
    {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    let expected_method = match conformance.trait_identity() {
        super::CheckedTraitIdentity::Project(trait_item) => {
            if !matches!(
                resolve_item(modules, *trait_item)?.kind(),
                HirItemKind::Trait(_)
            ) {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            None
        }
        super::CheckedTraitIdentity::StandardIterator => Some("next"),
        super::CheckedTraitIdentity::StandardIntoIterator => Some("into_iter"),
    };
    if expected_method.is_some_and(|expected| {
        method
            .name()
            .resolved()
            .map(arcweft_lang_hir::leaf::HirName::as_str)
            != Some(expected)
    }) {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    Ok(())
}

pub(super) fn validate_items(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    items: &BTreeMap<ItemId, CheckedItem>,
) -> Result<(), FinalSemanticAnalysisError> {
    for (&owner, fact) in items {
        let item = resolve_item(modules, owner)?;
        if item.is_poisoned() {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        }
        if item.kind().family() != fact.role().family() {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if let (HirItemKind::Flow(flow), CheckedItemRole::Flow { identity }) =
            (item.kind(), fact.role())
            && flow.identity() != identity
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if let CheckedItemRole::Function {
            execution:
                CheckedFunctionExecution::StreamFactory {
                    item,
                    error,
                    own_scope_yields,
                },
            ..
        } = fact.role()
            && (*own_scope_yields == 0
                || item.contains_nominal_poison()
                || error.contains_nominal_poison())
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
    }
    Ok(())
}

pub(super) fn validate_calls(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    calls: &BTreeMap<ExprId, CallTargetFacts>,
) -> Result<(), FinalSemanticAnalysisError> {
    for (&owner, call) in calls {
        let expression = resolve_module(modules, owner.module())?
            .resolve_expr(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        match expression.kind() {
            HirExprKind::Call(hir_call) => validate_call_acceptance(call, hir_call)?,
            HirExprKind::AttachedContentApplication(application) => match application.family() {
                arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::DialogueLine {
                    ..
                } => validate_dialogue_application_call_acceptance(call, application)?,
                arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::ContentCall {
                    invocation,
                    evidence,
                } => validate_content_application_call_acceptance(
                    call,
                    owner,
                    invocation,
                    matches!(
                        evidence,
                        arcweft_lang_hir::dialogue_application::HirContentCallSemanticEvidence::TextProxyObject { .. }
                    ),
                )?,
            },
            _ => return Err(FinalSemanticAnalysisError::WrongPayloadFamily),
        }
        validate_call_callee(modules, call)?;
        validate_call_result(expressions, owner, call)?;
        validate_call_argument_slots(modules, expressions, call)?;
        validate_call_target(symbols, modules, call)?;
        validate_call_context(symbols, modules, call)?;
    }
    Ok(())
}

fn validate_content_application_call_acceptance(
    call: &CallTargetFacts,
    owner: ExprId,
    invocation: &arcweft_lang_hir::expr::HirCallInvocation,
    text_proxy_object: bool,
) -> Result<(), FinalSemanticAnalysisError> {
    // A bare `#name` is a value producer and deliberately has no call fact.
    // Any call fact for this HIR family therefore has to be the ordinary
    // parenthesized invocation routed through the shared resolver.
    if invocation.form() != arcweft_lang_hir::expr::HirCallInvocationForm::Parenthesized {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    let Some(application) = call.selected_application() else {
        return Err(FinalSemanticAnalysisError::UnacceptedCall);
    };
    let core = application.core();
    let result_matches = match (text_proxy_object, application.result()) {
        (false, CheckedCallResult::Value(_)) | (false, CheckedCallResult::ContentEmission(_)) => {
            true
        }
        (
            true,
            CheckedCallResult::ContentEmission(
                crate::callable::ContentCallableIdentity::TextProxyObject { .. },
            ),
        ) => true,
        (true, CheckedCallResult::ContentEmission(_))
        | (true, CheckedCallResult::Value(_))
        | (_, CheckedCallResult::Continuation(_)) => false,
    };
    if core.site()
        != (crate::callable::CheckedCallSite::AttachedContentApplication {
            expression: owner,
            family: crate::callable::CheckedAttachedContentApplicationFamily::ContentCall,
        })
        || core.execution().arguments().len() != invocation.arguments().len()
        || !result_matches
    {
        return Err(FinalSemanticAnalysisError::UnacceptedCall);
    }
    Ok(())
}

fn validate_dialogue_application_call_acceptance(
    call: &CallTargetFacts,
    application: &arcweft_lang_hir::dialogue_application::HirAttachedContentApplication,
) -> Result<(), FinalSemanticAnalysisError> {
    let arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::DialogueLine {
        target: application_target,
        plan,
        coordinates,
    } = application.family()
    else {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    };
    let _ = coordinates;
    let Some(application_facts) = call.selected_application() else {
        return Err(FinalSemanticAnalysisError::UnacceptedCall);
    };
    let core = application_facts.core();
    let selected = core.candidates().selected();
    let execution = application_facts.core().execution();
    let semantic_operands = execution.semantic_operands();
    let result_matches = match (application_facts.result().value_type(), semantic_operands) {
        (Some(TypeKind::DialogueLine(result)), [_, _]) => matches!(result.as_ref(), TypeKind::Unit),
        (Some(TypeKind::DialogueLine(result)), [_, _, plan]) => {
            plan.inferred() == result.as_ref() && plan.expected() == Some(result.as_ref())
        }
        _ => false,
    };
    let structural_sources_match = matches!(
        semantic_operands,
        [target, content]
            if matches!(target.source(), crate::callable::CheckedCallSemanticOperandSource::DialogueTarget(source)
            if source.raw()
                == crate::callable::CheckedCallArgumentSlotSource::Expression(*application_target))
                && matches!(content.source(), crate::callable::CheckedCallSemanticOperandSource::DialogueContent { .. })
                && plan.is_none()
    ) || matches!(
        semantic_operands,
        [target, content, line_plan]
            if matches!(target.source(), crate::callable::CheckedCallSemanticOperandSource::DialogueTarget(source)
            if source.raw()
                == crate::callable::CheckedCallArgumentSlotSource::Expression(*application_target))
                && matches!(content.source(), crate::callable::CheckedCallSemanticOperandSource::DialogueContent { .. })
                && matches!(line_plan.source(), crate::callable::CheckedCallSemanticOperandSource::DialogueLinePlan { .. })
                && plan.is_some()
    );
    if !matches!(core.callee(), CheckedCallCalleeExecution::Direct)
        || !execution.arguments().is_empty()
        || !structural_sources_match
        || core.current_group() != crate::callable::CallableGroupIndex::ZERO
        || !result_matches
        || core.candidates().candidates().len() != 1
        || selected.id() != &CallableCandidateId::Dialogue(DialogueCallableId::ContentApplication)
        || selected.schema().validator()
            != &CallableValidator::Dialogue(DialogueCallableId::ContentApplication)
    {
        return Err(FinalSemanticAnalysisError::UnacceptedCall);
    }
    Ok(())
}

fn validate_call_acceptance(
    call: &CallTargetFacts,
    hir_call: &arcweft_lang_hir::expr::HirCallInvocation,
) -> Result<(), FinalSemanticAnalysisError> {
    match call.outcome() {
        CallAnalysisOutcome::Selected(application) => {
            let arguments = application.core().execution().arguments();
            if arguments.len() != hir_call.arguments().len() {
                return Err(FinalSemanticAnalysisError::UnacceptedCall);
            }
            Ok(())
        }
        CallAnalysisOutcome::Ambiguous(evidence) if evidence.candidates().len() >= 2 => Ok(()),
        CallAnalysisOutcome::Rejected(evidence) if !evidence.candidates().is_empty() => Ok(()),
        CallAnalysisOutcome::NonCallable(_) | CallAnalysisOutcome::Missing(_) => Ok(()),
        CallAnalysisOutcome::Ambiguous(_) | CallAnalysisOutcome::Rejected(_) => {
            Err(FinalSemanticAnalysisError::UnacceptedCall)
        }
    }
}

fn validate_call_callee(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    call: &CallTargetFacts,
) -> Result<(), FinalSemanticAnalysisError> {
    let callee = match call.outcome() {
        CallAnalysisOutcome::Selected(_) => return Ok(()),
        CallAnalysisOutcome::Ambiguous(evidence) => evidence.callee(),
        CallAnalysisOutcome::Rejected(evidence) => evidence.callee(),
        CallAnalysisOutcome::NonCallable(evidence) => evidence.callee(),
        CallAnalysisOutcome::Missing(evidence) => evidence.callee(),
    };
    match callee {
        Some(CallCalleeClassificationFact::Value { expression }) => {
            resolve_module(modules, expression.module())?
                .resolve_expr(expression)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        }
        Some(CallCalleeClassificationFact::AssociatedType { receiver, .. }) => {
            resolve_module(modules, receiver.module())?
                .resolve_type(receiver)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        }
        None => {}
    }
    Ok(())
}

fn validate_call_result(
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    owner: ExprId,
    call: &CallTargetFacts,
) -> Result<(), FinalSemanticAnalysisError> {
    let checked = expressions
        .get(&owner)
        .ok_or(FinalSemanticAnalysisError::MissingFact {
            family: SemanticFactFamily::Expression,
        })?;
    let Some(application) = call.selected_application() else {
        // Unselected evidence deliberately owns no result/effect projection.
        return matches!(
            checked.result(),
            super::CheckedExpressionResult::Unavailable
        )
        .then_some(())
        .ok_or(FinalSemanticAnalysisError::CallFactMismatch);
    };
    let effects = application.core().effects();
    if !effects.is_known() {
        return Err(FinalSemanticAnalysisError::CallFactMismatch);
    }
    let effects = effects
        .constant_effects()
        .map_err(|_| FinalSemanticAnalysisError::OpenEffectRow)?;
    let matches =
        if let CheckedExpressionResolution::ImplicitCallable(callable) = checked.resolution() {
            let Some(TypeKind::Function {
                effects: latent, ..
            }) = checked.source_value_type()
            else {
                return Err(FinalSemanticAnalysisError::CallFactMismatch);
            };
            application
                .result()
                .value_type()
                .is_some_and(|result| result == callable.result() || *result == TypeKind::Never)
                && effects.is_subset(
                    &latent
                        .constant_effects()
                        .map_err(|_| FinalSemanticAnalysisError::OpenEffectRow)?,
                )
        } else {
            application.result().value_type() == checked.source_value_type()
                && effects.is_subset(checked.effects())
        };
    if !matches {
        return Err(FinalSemanticAnalysisError::CallFactMismatch);
    }
    // A checked application inside a generic body may retain a symbolic row
    // from its exact application solution. The expression fact exposes only
    // the row's unconditional effects; the prepared application remains the
    // authority for the bound generic tail.
    Ok(())
}

fn validate_call_argument_slots(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
    call: &CallTargetFacts,
) -> Result<(), FinalSemanticAnalysisError> {
    let Some(application) = call.selected_application() else {
        // Argument execution rows are selected-only; do not rebuild recovery
        // projections for an unselected outcome.
        return Ok(());
    };
    for argument in application.core().execution().arguments() {
        for slot in argument.slots() {
            let source = slot.source().raw();
            let inferred_matches_source = match source {
                // The C sealer has already consumed a checked-base projection
                // token and compared FrozenSolution::apply(projected raw) with
                // this exact inferred row. Final validation only rechecks that
                // the stable source coordinate still names a live fact.
                CheckedCallArgumentSlotSource::Expression(expression) => {
                    expressions.contains_key(&expression)
                }
                CheckedCallArgumentSlotSource::CompactNumericElement { sequence, ordinal } => {
                    let module = resolve_module(modules, sequence.module())?;
                    let expression = module
                        .resolve_expr(sequence)
                        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                    let HirExprKind::NumericBracketSequence(sequence) = expression.kind() else {
                        return Err(FinalSemanticAnalysisError::InvalidOwner);
                    };
                    let ordinal = usize::try_from(ordinal)
                        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                    if sequence.elements().get(ordinal).is_none() {
                        return Err(FinalSemanticAnalysisError::InvalidOwner);
                    }
                    let inferred =
                        compact_numeric_element_type(sequence.common_suffix(), slot.expected());
                    slot.inferred() == &inferred
                }
            };
            if !inferred_matches_source
                || slot
                    .expected()
                    .is_some_and(TypeKind::contains_nominal_poison)
            {
                return Err(FinalSemanticAnalysisError::CallFactMismatch);
            }
            if slot.inferred().contains_dialogue_line_operation() {
                let owner = match source {
                    CheckedCallArgumentSlotSource::Expression(expression) => expression,
                    CheckedCallArgumentSlotSource::CompactNumericElement { sequence, .. } => {
                        sequence
                    }
                };
                return Err(FinalSemanticAnalysisError::DialogueLineEscape {
                    escape_span: required_expression_source(
                        resolve_module(modules, owner.module())?,
                        owner,
                        HirExprSourceRole::Whole,
                    )?,
                });
            }
        }
    }
    Ok(())
}

fn validate_call_target(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    call: &CallTargetFacts,
) -> Result<(), FinalSemanticAnalysisError> {
    match call.outcome() {
        CallAnalysisOutcome::Selected(application) => {
            for candidate in application.core().candidates().candidates() {
                validate_resolved_callable(symbols, modules, candidate)?;
            }
        }
        CallAnalysisOutcome::Ambiguous(evidence) => {
            for candidate in evidence.considered() {
                validate_resolved_callable(symbols, modules, candidate)?;
            }
        }
        CallAnalysisOutcome::Rejected(evidence) => {
            for candidate in evidence.candidates() {
                validate_resolved_callable(symbols, modules, candidate)?;
            }
        }
        // These sealed outcomes have no callable candidate to validate. Their
        // typed callee, source and unavailable result are checked separately.
        CallAnalysisOutcome::NonCallable(_) | CallAnalysisOutcome::Missing(_) => {}
    }
    Ok(())
}

fn validate_call_context(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    call: &CallTargetFacts,
) -> Result<(), FinalSemanticAnalysisError> {
    if let Some(declaration) = call.enclosing_callable() {
        let symbol = symbols
            .callable(declaration)
            .ok_or(FinalSemanticAnalysisError::InvalidCallableOwner)?;
        resolve_item(modules, symbol.source_item())?;
    }
    for diagnostic in call.diagnostics() {
        if let CallableDiagnosticSubject::Argument(expression) = diagnostic.subject() {
            resolve_module(modules, expression.module())?
                .resolve_expr(*expression)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        }
        validate_diagnostic_span(modules, diagnostic.span())?;
        for related in diagnostic.related() {
            validate_diagnostic_span(modules, related.span())?;
        }
    }
    Ok(())
}

fn physical_call_invocation(
    kind: &HirExprKind,
) -> Option<&arcweft_lang_hir::expr::HirCallInvocation> {
    match kind {
        HirExprKind::Call(invocation) => Some(invocation),
        HirExprKind::AttachedContentApplication(application) => {
            let arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::ContentCall {
                invocation,
                ..
            } = application.family()
            else {
                return None;
            };
            Some(invocation)
        }
        _ => None,
    }
}

pub(super) fn validate_physical_candidate_argument_evaluations(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    traces: &BTreeMap<ExprId, Arc<[PhysicalCandidateArgumentEvaluation]>>,
) -> Result<(), FinalSemanticAnalysisError> {
    for (&root, evaluations) in traces {
        let root_expression = resolve_module(modules, root.module())?
            .resolve_expr(root)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        physical_call_invocation(root_expression.kind())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        for evaluation in evaluations.iter() {
            let expression = resolve_module(modules, evaluation.call_expression().module())?
                .resolve_expr(evaluation.call_expression())
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            let invocation = physical_call_invocation(expression.kind())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            if usize::from(evaluation.argument().get()) >= invocation.arguments().len()
                || evaluation.source().owner().module() != evaluation.call_expression().module()
            {
                return Err(FinalSemanticAnalysisError::InvalidOwner);
            }
            if let CheckedCallArgumentSlotSource::CompactNumericElement { sequence, ordinal } =
                evaluation.source()
            {
                let sequence = resolve_module(modules, sequence.module())?
                    .resolve_expr(sequence)
                    .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                let HirExprKind::NumericBracketSequence(sequence) = sequence.kind() else {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                };
                let ordinal = usize::try_from(ordinal)
                    .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                if sequence.elements().get(ordinal).is_none() {
                    return Err(FinalSemanticAnalysisError::InvalidOwner);
                }
            }
        }
    }
    Ok(())
}

fn validate_nominal(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    nominal: &CheckedProjectNominal,
) -> Result<(), FinalSemanticAnalysisError> {
    let item = resolve_item(modules, nominal.owner())?;
    if !matches!(
        item.kind(),
        HirItemKind::Struct(_)
            | HirItemKind::Enum(_)
            | HirItemKind::TypeAlias(_)
            | HirItemKind::Action(_)
    ) {
        return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
    }
    let declaration = symbols
        .nominal(nominal.declaration())
        .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
    if declaration.owner() != nominal.owner() {
        return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
    }
    Ok(())
}

fn validate_variant(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    variant: &CheckedVariantResolution,
) -> Result<(), FinalSemanticAnalysisError> {
    match variant.owner().kind() {
        CheckedVariantOwnerKind::Project { nominal } => {
            validate_nominal(symbols, modules, nominal)?;
            let declaration = symbols
                .nominal(nominal.declaration())
                .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
            if !matches!(declaration.body(), ProjectNominalBody::Enum { .. }) {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
        }
        CheckedVariantOwnerKind::CharacterNominal { .. }
        | CheckedVariantOwnerKind::BuiltinClosed { .. }
        | CheckedVariantOwnerKind::RuntimeBuiltin { .. }
        | CheckedVariantOwnerKind::Option { .. }
        | CheckedVariantOwnerKind::Result { .. } => {}
    }
    Ok(())
}

fn validate_callable(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    callable: &CheckedProjectCallable,
) -> Result<(), FinalSemanticAnalysisError> {
    let item = resolve_item(modules, callable.owner())?;
    let expected_family = match callable.declaration().owner() {
        CallableDeclarationOwner::Function => matches!(item.kind(), HirItemKind::Function(_)),
        CallableDeclarationOwner::ExternCapability => {
            matches!(item.kind(), HirItemKind::ExternCapability(_))
        }
        CallableDeclarationOwner::View => matches!(item.kind(), HirItemKind::View(_)),
        CallableDeclarationOwner::Predicate => matches!(item.kind(), HirItemKind::Predicate(_)),
        CallableDeclarationOwner::Proof => matches!(item.kind(), HirItemKind::Proof(_)),
        CallableDeclarationOwner::TraitRequirement => {
            matches!(item.kind(), HirItemKind::Trait(_))
        }
        CallableDeclarationOwner::TraitImplementation
        | CallableDeclarationOwner::InherentMethod => {
            matches!(item.kind(), HirItemKind::Impl(_))
        }
        CallableDeclarationOwner::Flow => matches!(item.kind(), HirItemKind::Flow(_)),
    };
    let symbol = symbols
        .callable(callable.declaration())
        .ok_or(FinalSemanticAnalysisError::InvalidCallableOwner)?;
    if !expected_family
        || symbol.source_item() != callable.owner()
        || symbol.source_snapshot()
            != resolve_module(modules, callable.owner().module())?.snapshot_id()
    {
        return Err(FinalSemanticAnalysisError::InvalidCallableOwner);
    }
    Ok(())
}

fn validate_resolved_callable(
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<HirModuleId, &HirModule>,
    callable: &ResolvedCallable,
) -> Result<(), FinalSemanticAnalysisError> {
    let ResolvedCallableOrigin::Project { declaration, .. } = callable.origin() else {
        return Ok(());
    };
    let symbol = symbols
        .callable(declaration)
        .ok_or(FinalSemanticAnalysisError::InvalidCallableOwner)?;
    let owner = symbol.source_item();
    let item = resolve_item(modules, owner)?;
    if item.is_poisoned()
        || symbol.source_snapshot() != resolve_module(modules, owner.module())?.snapshot_id()
    {
        return Err(FinalSemanticAnalysisError::InvalidCallableOwner);
    }
    Ok(())
}

fn validate_diagnostic_span(
    modules: &BTreeMap<HirModuleId, &HirModule>,
    span: Option<&arcweft_source::SourceSpan>,
) -> Result<(), FinalSemanticAnalysisError> {
    let Some(span) = span else {
        return Ok(());
    };
    modules
        .values()
        .any(|module| module.provenance().source_identity() == span.source())
        .then_some(())
        .ok_or(FinalSemanticAnalysisError::DiagnosticSourceMismatch)
}

fn resolve_module<'a>(
    modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
    owner: HirModuleId,
) -> Result<&'a HirModule, FinalSemanticAnalysisError> {
    modules
        .get(&owner)
        .copied()
        .ok_or(FinalSemanticAnalysisError::InvalidOwner)
}

fn resolve_item<'a>(
    modules: &'a BTreeMap<HirModuleId, &'a HirModule>,
    owner: ItemId,
) -> Result<&'a arcweft_lang_hir::item::HirItem, FinalSemanticAnalysisError> {
    resolve_module(modules, owner.module())?
        .resolve_item(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)
}

#[cfg(test)]
#[path = "validation/choice_tests.rs"]
mod choice_tests;
