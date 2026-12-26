//! Atomic execution-plan publication from checked expression and call facts.
//!
//! Selected applications, evaluated effects and dialogue targets are joined
//! here before plans are published. Tooling-only call outcomes own no plan.

use std::collections::{BTreeMap, BTreeSet};

use super::{CheckedExpression, ExprId, FinalSemanticAnalysisError, StmtId};
use crate::checked_rich_text::CheckedDialogueToken;

#[cfg(test)]
mod tests;

pub(super) fn seal(
    project: super::HirAnalysisProjectView<'_>,
    control: super::FinalSemanticAnalysisControl<'_>,
    mut expressions: BTreeMap<ExprId, CheckedExpression>,
    calls: &BTreeMap<ExprId, crate::callable::CallTargetFacts>,
    statements: &BTreeMap<StmtId, super::PreparedStatementPayload<crate::types::CanonicalEffects>>,
    dialogue_lines: &arcweft_lang_hir::project::AcceptedDialogueLineInventory,
) -> Result<BTreeMap<ExprId, CheckedExpression>, FinalSemanticAnalysisError> {
    // All field receivers are sealed before publishing local-rooted paths.
    // Dense expression IDs do not imply a dependency ordering.
    let places = expressions
        .iter()
        .filter(|(_, checked)| {
            matches!(
                checked.resolution(),
                super::CheckedExpressionResolution::Select(super::CheckedSelectResolution::Field(
                    _
                ))
            )
        })
        .filter_map(|(owner, _)| {
            super::CheckedPlace::from_field(*owner, |child| expressions.get(&child))
                .map(|place| (*owner, place))
        })
        .collect::<Vec<_>>();
    for (owner, place) in places {
        let checked = expressions
            .remove(&owner)
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        expressions.insert(
            owner,
            checked
                .with_mutable_place(place)
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?,
        );
    }
    let mut roles = BTreeMap::<ExprId, BTreeSet<super::CheckedEvaluatedEffectRole>>::new();
    let mut statement_roots =
        BTreeMap::<ExprId, (StmtId, super::CheckedEvaluatedEffectReference)>::new();
    for (statement, payload) in statements {
        let super::PreparedStatementPayload::SealedEvaluatedEffectReference(reference) = payload
        else {
            continue;
        };
        if statement_roots
            .insert(reference.site_root(), (*statement, *reference))
            .is_some()
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
    }
    for (owner, checked) in &expressions {
        let Some(effect) = checked.evaluated_effect() else {
            continue;
        };
        if effect.site_root() != *owner {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let statement = match statement_roots.remove(owner) {
            Some((statement, reference)) if reference == effect.reference() => Some(statement),
            Some(_) => return Err(FinalSemanticAnalysisError::WrongPayloadFamily),
            None => None,
        };
        add_effect_execution_roles(effect, statement, None, calls, &mut roles)?;
    }
    if !statement_roots.is_empty() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    for (owner, checked) in &expressions {
        let super::CheckedExpressionResolution::DialogueApplication {
            target, rich_text, ..
        } = checked.resolution()
        else {
            continue;
        };
        dialogue_lines
            .for_semantic_expr(*owner)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        // The target is evaluated as an ordinary value before line content.
        // The application owns line execution, not the target's call/result.
        if expressions
            .get(&target.expression())
            .and_then(|target| target.value_type())
            != Some(&target.ty())
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        add_rich_text_effect_execution_roles(rich_text, calls, &mut roles)?;
    }

    let contextual_receivers = contextual_receiver_sources(&expressions, calls)?;
    let line_schedule_prefixes = fused_line_schedule_prefixes(calls)?;
    for (owner, checked) in &expressions {
        let contextual_kind = match checked.value_type() {
            Some(crate::types::TypeKind::LineContext) => {
                Some(crate::callable::CheckedCallContextualReceiverKind::LineContext)
            }
            Some(crate::types::TypeKind::StageApi(_)) => {
                Some(crate::callable::CheckedCallContextualReceiverKind::CharacterStage)
            }
            _ => None,
        };
        if contextual_kind.is_some_and(|kind| contextual_receivers.get(owner) != Some(&kind)) {
            return Err(
                FinalSemanticAnalysisError::ContextualCapabilityRequiresDirectReceiver {
                    owner: *owner,
                },
            );
        }
    }

    let mut numbers = numeric_sites(project, control, &expressions)?;
    let replacements = expressions
        .into_iter()
        .map(|(owner, checked)| {
            let effect_roles = roles
                .remove(&owner)
                .unwrap_or_default()
                .into_iter()
                .collect::<Vec<_>>()
                .into_boxed_slice();
            let mut plan = execution_plan_for_expression_with_roles(
                owner,
                &checked,
                calls,
                &contextual_receivers,
                &line_schedule_prefixes,
                &effect_roles,
            )?;
            if let Some(number) = numbers.remove(&owner) {
                let Some(super::CheckedExpressionExecutionPlan::Structural {
                    reason, value, ..
                }) = &mut plan
                else {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                };
                *reason = number;
                if number == super::CheckedStructuralExecutionReason::IntegerMagnitude {
                    *value = super::CheckedRuntimeValueDisposition::Omit;
                }
            }
            let plan = match plan {
                Some(plan) => Some(plan.with_evaluated_effect_roles(effect_roles)),
                None if effect_roles.is_empty() => None,
                None => return Err(FinalSemanticAnalysisError::WrongPayloadFamily),
            };
            Ok((owner, checked.with_execution_plan(plan)))
        })
        .collect::<Result<BTreeMap<_, _>, FinalSemanticAnalysisError>>()?;
    if !roles.is_empty() || !numbers.is_empty() {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    Ok(replacements)
}

/// Check each numeric literal once after contextual inference has fixed its width.
/// A syntactic minus immediately enclosing an integer owns the complete
/// value. Its child remains addressable for source tools but is never a
/// separately evaluated positive operand. All other negations stay unary.
fn numeric_sites(
    project: super::HirAnalysisProjectView<'_>,
    control: super::FinalSemanticAnalysisControl<'_>,
    expressions: &BTreeMap<ExprId, CheckedExpression>,
) -> Result<BTreeMap<ExprId, super::CheckedStructuralExecutionReason>, FinalSemanticAnalysisError> {
    use super::{
        CheckedExpressionResolution, CheckedInteger, CheckedStructuralExecutionReason as Reason,
    };
    use arcweft_lang_hir::{
        expr::{HirExprKind, HirUnaryOp},
        leaf::{HirFloatLiteral, HirIntegerLiteral, HirLiteral},
        source_index::{HirExprSourceRole, HirSourceQuery},
    };
    let mut sites = BTreeMap::new();
    for (_, module) in project.modules() {
        control.check()?;
        let negations = module
            .expressions()
            .filter_map(|(owner, expression)| {
                let HirExprKind::Unary(unary) = expression.kind() else {
                    return None;
                };
                (unary.operator() == HirUnaryOp::Negate && expressions.contains_key(&owner))
                    .then_some((unary.operand(), owner))
            })
            .collect::<BTreeMap<_, _>>();
        for (operand, expression) in module.expressions() {
            if !matches!(
                expression.kind(),
                HirExprKind::Literal(HirLiteral::Integer(_) | HirLiteral::Float(_))
            ) {
                continue;
            }
            let Some(checked) = expressions.get(&operand) else {
                continue;
            };
            let CheckedExpressionResolution::Literal(literal) = checked.resolution() else {
                continue;
            };
            control.check()?;
            let ty = checked
                .value_type()
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            let span = |owner| {
                module
                    .source_anchor(HirSourceQuery::Expr {
                        owner,
                        role: HirExprSourceRole::Whole,
                    })
                    .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?
                    .ok_or(FinalSemanticAnalysisError::RecoveredOwner)
            };
            if let HirLiteral::Float(HirFloatLiteral::Value { decimal, .. }) = literal {
                let Some(width) = ty.float_format() else {
                    continue;
                };
                let Some(bits) = decimal.float_bits(width) else {
                    return Err(FinalSemanticAnalysisError::FloatOutOfRange {
                        source_span: span(operand)?,
                        expected: width,
                    });
                };
                sites.insert(operand, Reason::Float(bits));
                continue;
            }
            let HirLiteral::Integer(HirIntegerLiteral::Value { magnitude, .. }) = literal else {
                continue;
            };
            if !ty.is_integer() {
                continue;
            }
            let negation = negations.get(&operand).copied();
            let owner = negation.unwrap_or(operand);
            if negation.is_some() {
                if expressions
                    .get(&owner)
                    .and_then(CheckedExpression::value_type)
                    != Some(ty)
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
                sites.insert(operand, Reason::IntegerMagnitude);
            }
            let Some(integer) = CheckedInteger::from_magnitude(magnitude, ty, negation.is_some())
            else {
                let source_span = span(owner)?;
                return Err(FinalSemanticAnalysisError::IntegerOutOfRange {
                    source_span,
                    expected: ty.source_label(),
                });
            };
            sites.insert(owner, Reason::Integer(integer));
        }
    }
    Ok(sites)
}

fn add_rich_text_effect_execution_roles(
    report: &super::CheckedRichTextReport,
    calls: &BTreeMap<ExprId, crate::callable::CallTargetFacts>,
    roles: &mut BTreeMap<ExprId, BTreeSet<super::CheckedEvaluatedEffectRole>>,
) -> Result<(), FinalSemanticAnalysisError> {
    let owner = report.content().id().owner();
    for site in report.effect_plan().effect_sites() {
        match site.operation() {
            super::CheckedDialogueEffectOperation::EvaluatedEffect(effect) => {
                add_effect_execution_roles(
                    effect,
                    None,
                    Some((owner, site.root(), site.id())),
                    calls,
                    roles,
                )?;
            }
            super::CheckedDialogueEffectOperation::Call {
                application,
                application_digest,
                result,
            } => {
                if result != &crate::types::TypeKind::Unit {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
                add_dialogue_call_execution_roles(
                    owner,
                    site.root(),
                    site.id(),
                    application,
                    *application_digest,
                    calls,
                    roles,
                )?;
            }
        }
    }
    for token in report.content().tokens() {
        if let CheckedDialogueToken::ContentInsert(insertion) = token
            && let Some(child) = insertion.argument().checked_content()
        {
            add_rich_text_effect_execution_roles(child, calls, roles)?;
        }
    }
    Ok(())
}

fn add_dialogue_call_execution_roles(
    owner: ExprId,
    root: ExprId,
    ordinal: super::CheckedDialogueEffectSiteOrdinal,
    application_site: &crate::callable::CheckedCallApplicationSite,
    application_digest: crate::callable::CheckedCallApplicationDigest,
    calls: &BTreeMap<ExprId, crate::callable::CallTargetFacts>,
    roles: &mut BTreeMap<ExprId, BTreeSet<super::CheckedEvaluatedEffectRole>>,
) -> Result<(), FinalSemanticAnalysisError> {
    let terminal = application_site.raw().expression();
    let application = calls
        .get(&terminal)
        .and_then(crate::callable::CallTargetFacts::selected_application)
        .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
    if application.core().application_site() != application_site
        || application.digest() != application_digest
        || !matches!(
            application.result(),
            crate::callable::CheckedCallResult::Value(crate::types::TypeKind::Unit)
        )
    {
        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
    }
    let site_role = super::CheckedEvaluatedEffectRole::DialogueCallSite {
        owner,
        root,
        ordinal,
    };
    roles.entry(root).or_default().insert(site_role.clone());
    roles.entry(terminal).or_default().insert(site_role);

    let mut current = Some(terminal);
    let mut visited = BTreeSet::new();
    while let Some(expression) = current {
        if !visited.insert(expression) {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let selected = calls
            .get(&expression)
            .and_then(crate::callable::CallTargetFacts::selected_application)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        if expression == terminal
            && (selected.core().application_site() != application_site
                || selected.digest() != application_digest)
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        roles.entry(expression).or_default().insert(
            super::CheckedEvaluatedEffectRole::DialogueCallApplication {
                application: selected.digest(),
            },
        );
        current = match selected.core().candidates().selected().state() {
            crate::callable::ResolvedCallableState::Base => None,
            crate::callable::ResolvedCallableState::Continuation(continuation) => {
                Some(continuation.prefix_call_site().expression())
            }
        };
    }
    Ok(())
}

fn add_effect_execution_roles(
    effect: &super::CheckedEvaluatedEffect,
    statement: Option<StmtId>,
    dialogue_site: Option<(ExprId, ExprId, super::CheckedDialogueEffectSiteOrdinal)>,
    calls: &BTreeMap<ExprId, crate::callable::CallTargetFacts>,
    roles: &mut BTreeMap<ExprId, BTreeSet<super::CheckedEvaluatedEffectRole>>,
) -> Result<(), FinalSemanticAnalysisError> {
    let root = effect.site_root();
    if dialogue_site.is_none() {
        roles
            .entry(root)
            .or_default()
            .insert(super::CheckedEvaluatedEffectRole::ExpressionRoot { root });
    }
    if let Some(statement) = statement {
        roles
            .entry(root)
            .or_default()
            .insert(super::CheckedEvaluatedEffectRole::StatementRoot { statement });
    }
    if let Some((owner, site_root, ordinal)) = dialogue_site {
        if site_root != root {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        roles.entry(root).or_default().insert(
            super::CheckedEvaluatedEffectRole::DialogueEffectSite {
                owner,
                root: site_root,
                ordinal,
            },
        );
    }

    let application = effect.application_digest();
    let terminal = effect.application().raw().expression();
    let mut current = Some(terminal);
    let mut visited = BTreeSet::new();
    while let Some(owner) = current {
        if !visited.insert(owner) {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let selected = calls
            .get(&owner)
            .and_then(crate::callable::CallTargetFacts::selected_application)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        if owner == terminal && selected.digest() != application {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        roles
            .entry(owner)
            .or_default()
            .insert(super::CheckedEvaluatedEffectRole::Application { application });
        current = match selected.core().candidates().selected().state() {
            crate::callable::ResolvedCallableState::Base => None,
            crate::callable::ResolvedCallableState::Continuation(continuation) => {
                Some(continuation.prefix_call_site().expression())
            }
        };
    }

    let invocation = match effect.operation() {
        super::CheckedEvaluatedEffectOperation::Drop { invocation, .. } => Some(invocation),
        super::CheckedEvaluatedEffectOperation::RegistryDrop { target, invocation } => {
            roles
                .entry(target.address())
                .or_default()
                .insert(super::CheckedEvaluatedEffectRole::RegistryDropAddress { application });
            Some(invocation)
        }
        _ => None,
    };
    if let Some(super::CheckedDropInvocation::DropWithPolicy { source, .. }) = invocation
        && let crate::callable::CheckedCallArgumentSlotSource::Expression(owner) =
            source.operand().source().raw()
    {
        roles
            .entry(owner)
            .or_default()
            .insert(super::CheckedEvaluatedEffectRole::DropPolicy { application });
    }
    Ok(())
}

fn fused_line_schedule_prefixes(
    calls: &BTreeMap<ExprId, crate::callable::CallTargetFacts>,
) -> Result<BTreeSet<ExprId>, FinalSemanticAnalysisError> {
    use crate::callable::{
        CallableCandidateId, CheckedCallCalleeExecution, CheckedCallResult, LineScheduleCallableId,
        ResolvedCallableState,
    };

    let mut prefixes = BTreeSet::new();
    for facts in calls.values() {
        let Some(completion) = facts.selected_application() else {
            continue;
        };
        let selected = completion.core().candidates().selected();
        if selected.id() != &CallableCandidateId::LineSchedule(LineScheduleCallableId::At) {
            continue;
        }
        let ResolvedCallableState::Continuation(continuation) = selected.state() else {
            continue;
        };
        let prefix_owner = continuation.prefix_call_site().expression();
        let CheckedCallCalleeExecution::Value { source } = completion.core().callee() else {
            return Err(FinalSemanticAnalysisError::CallFactMismatch);
        };
        if source.owner() != prefix_owner {
            continue;
        }
        let prefix = calls
            .get(&prefix_owner)
            .and_then(crate::callable::CallTargetFacts::selected_application)
            .ok_or(FinalSemanticAnalysisError::CallFactMismatch)?;
        if prefix.core().digest() != continuation.prefix_application_core()
            || prefix.core().stable_site() != continuation.prefix_application_site()
            || prefix.core().site() != continuation.prefix_call_site()
            || !matches!(prefix.result(), CheckedCallResult::Continuation(_))
        {
            return Err(FinalSemanticAnalysisError::CallFactMismatch);
        }
        prefixes.insert(prefix_owner);
    }
    Ok(prefixes)
}

#[cfg(test)]
fn execution_plan_for_expression(
    owner: ExprId,
    checked: &super::CheckedExpression,
    calls: &BTreeMap<ExprId, crate::callable::CallTargetFacts>,
    contextual_receivers: &BTreeMap<ExprId, crate::callable::CheckedCallContextualReceiverKind>,
    line_schedule_prefixes: &BTreeSet<ExprId>,
) -> Result<Option<super::CheckedExpressionExecutionPlan>, FinalSemanticAnalysisError> {
    execution_plan_for_expression_with_roles(
        owner,
        checked,
        calls,
        contextual_receivers,
        line_schedule_prefixes,
        &[],
    )
}

fn execution_plan_for_expression_with_roles(
    owner: ExprId,
    checked: &super::CheckedExpression,
    calls: &BTreeMap<ExprId, crate::callable::CallTargetFacts>,
    contextual_receivers: &BTreeMap<ExprId, crate::callable::CheckedCallContextualReceiverKind>,
    line_schedule_prefixes: &BTreeSet<ExprId>,
    effect_roles: &[super::CheckedEvaluatedEffectRole],
) -> Result<Option<super::CheckedExpressionExecutionPlan>, FinalSemanticAnalysisError> {
    use super::{
        CheckedExpressionCallCallee, CheckedExpressionResolution, CheckedRuntimeValueDisposition,
        CheckedStructuralExecutionReason, CheckedValueResolution,
    };
    if matches!(
        checked.result(),
        super::CheckedExpressionResult::Unavailable
    ) {
        let facts = calls
            .get(&owner)
            .ok_or(FinalSemanticAnalysisError::CallFactMismatch)?;
        if !matches!(checked.resolution(), CheckedExpressionResolution::Call)
            || facts.outcome().site() != crate::callable::CheckedCallSite::HirCall(owner)
            || facts.selected_application().is_some()
        {
            return Err(FinalSemanticAnalysisError::CallFactMismatch);
        }
        return Ok(None);
    }
    if line_schedule_prefixes.contains(&owner) {
        let application = calls
            .get(&owner)
            .and_then(crate::callable::CallTargetFacts::selected_application)
            .ok_or(FinalSemanticAnalysisError::CallFactMismatch)?;
        if !matches!(checked.resolution(), CheckedExpressionResolution::Call) {
            return Err(FinalSemanticAnalysisError::CallFactMismatch);
        }
        return Ok(Some(
            super::CheckedExpressionExecutionPlan::fused_line_schedule_prefix(application.digest()),
        ));
    }
    let dialogue_call_site = effect_roles.iter().any(|role| {
        matches!(
            role,
            super::CheckedEvaluatedEffectRole::DialogueCallSite { .. }
        )
    });
    let value = if checked.result().value_type().is_some()
        && !matches!(
            checked.result().value_type(),
            Some(crate::types::TypeKind::CompileTimeCallable(_))
        )
        && (effect_roles.is_empty() || dialogue_call_site)
    {
        CheckedRuntimeValueDisposition::Retain
    } else {
        CheckedRuntimeValueDisposition::Omit
    };
    let call =
        |expected: crate::callable::CheckedCallSite,
         expected_digest: Option<crate::callable::CheckedCallApplicationDigest>| {
            let facts = calls
                .get(&owner)
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            if facts.outcome().site() != expected {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let Some(application) = facts.selected_application() else {
                return Err(FinalSemanticAnalysisError::CallFactMismatch);
            };
            if expected_digest.is_some_and(|digest| application.digest() != digest) {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            let value_callee = match checked.resolution() {
                CheckedExpressionResolution::CharacterDialogueFactory(factory) => {
                    Some(factory.target().expression())
                }
                CheckedExpressionResolution::CharacterDialogueReconfigure(reconfigure) => {
                    Some(reconfigure.target().expression())
                }
                _ => match application.core().callee() {
                    crate::callable::CheckedCallCalleeExecution::Value { source } => {
                        Some(source.owner())
                    }
                    crate::callable::CheckedCallCalleeExecution::Direct
                    | crate::callable::CheckedCallCalleeExecution::SemanticValue { .. } => None,
                },
            };
            let callee =
                if let crate::callable::CheckedCallCalleeExecution::SemanticValue { source } =
                    application.core().callee()
                {
                    CheckedExpressionCallCallee::SemanticValue {
                        expression: source.owner(),
                    }
                } else if let Some(expression) = value_callee {
                    CheckedExpressionCallCallee::RuntimeValue { expression }
                } else if matches!(
                    application.core().execution().receiver(),
                    crate::callable::CheckedCallReceiverProjection::Operand { .. }
                ) {
                    CheckedExpressionCallCallee::RuntimeReceiver
                } else {
                    CheckedExpressionCallCallee::Static
                };
            Ok(super::CheckedExpressionExecutionPlan::call(
                application.digest(),
                value,
                callee,
            ))
        };

    let plan = match checked.resolution() {
        CheckedExpressionResolution::RegistryAddress(_) => {
            Ok(super::CheckedExpressionExecutionPlan::structural(
                super::CheckedRuntimeValueDisposition::Omit,
                CheckedStructuralExecutionReason::RegistryAddress,
            ))
        }
        CheckedExpressionResolution::Call
        | CheckedExpressionResolution::CharacterDialogueFactory(_)
        | CheckedExpressionResolution::CharacterDialogueReconfigure(_)
        | CheckedExpressionResolution::ViewFxApplication(_) => {
            call(crate::callable::CheckedCallSite::HirCall(owner), None)
        }
        resolution @ CheckedExpressionResolution::ImplicitCallable(_)
            if let Some(site) = resolution.checked_call_site(owner) =>
        {
            call(site, None)
        }
        CheckedExpressionResolution::ContentApplication(application) => {
            match application.as_ref() {
                super::CheckedContentApplication::Value { .. } => {
                    Ok(super::CheckedExpressionExecutionPlan::structural(
                        value,
                        CheckedStructuralExecutionReason::ContentValue,
                    ))
                }
                super::CheckedContentApplication::ContentResultCall { application, .. } => call(
                    crate::callable::CheckedCallSite::AttachedContentApplication {
                        expression: owner,
                        family:
                            crate::callable::CheckedAttachedContentApplicationFamily::ContentCall,
                    },
                    Some(*application),
                ),
                super::CheckedContentApplication::EmissionCall { .. } => {
                    Ok(super::CheckedExpressionExecutionPlan::structural(
                        CheckedRuntimeValueDisposition::Omit,
                        CheckedStructuralExecutionReason::ContentEmission,
                    ))
                }
            }
        }
        CheckedExpressionResolution::DialogueApplication { .. } => {
            Ok(super::CheckedExpressionExecutionPlan::structural(
                CheckedRuntimeValueDisposition::Omit,
                CheckedStructuralExecutionReason::DialogueApplication,
            ))
        }
        CheckedExpressionResolution::CompileTimeScalar(scalar)
            if matches!(
                scalar.value(),
                super::CheckedCompileTimeScalar::Color(
                    crate::checked_rich_text::CheckedColor::Rgba8(_)
                )
            ) =>
        {
            if matches!(scalar.original(), CheckedExpressionResolution::Call) {
                let facts = calls
                    .get(&owner)
                    .ok_or(FinalSemanticAnalysisError::CallFactMismatch)?;
                if facts.outcome().site() != crate::callable::CheckedCallSite::HirCall(owner) {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
                let application = facts
                    .selected_application()
                    .ok_or(FinalSemanticAnalysisError::CallFactMismatch)?;
                if application.core().candidates().selected().id()
                    != &crate::callable::CallableCandidateId::Builtin(
                        crate::callable::BuiltinCallableId::Rgb,
                    )
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
                Ok(super::CheckedExpressionExecutionPlan::residual_value(
                    application.digest(),
                ))
            } else {
                Ok(super::CheckedExpressionExecutionPlan::structural(
                    value,
                    CheckedStructuralExecutionReason::Value,
                ))
            }
        }
        CheckedExpressionResolution::CompileTimeScalar(scalar)
            if scalar.value().runtime_quantity().is_some()
                || matches!(
                    scalar.value(),
                    super::CheckedCompileTimeScalar::FontFamily(_)
                ) =>
        {
            if matches!(scalar.original(), CheckedExpressionResolution::Call) {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
            }
            Ok(super::CheckedExpressionExecutionPlan::structural(
                value,
                CheckedStructuralExecutionReason::Value,
            ))
        }
        CheckedExpressionResolution::CompileTimeCallee(_)
        | CheckedExpressionResolution::ViewPartName(_)
        | CheckedExpressionResolution::TypeValue(_)
        | CheckedExpressionResolution::CompileTimeScalar(_) => {
            Ok(super::CheckedExpressionExecutionPlan::structural(
                CheckedRuntimeValueDisposition::Omit,
                CheckedStructuralExecutionReason::CompileTimeOnly,
            ))
        }
        CheckedExpressionResolution::PostfixBracket(resolution) => {
            // An index used as an argument owns the authored operand type.
            // Dialogue lowering consumes the selected application directly.
            let retention = match resolution {
                super::PostfixBracketResolution::Index { .. } => value,
                super::PostfixBracketResolution::Dialogue { .. } => {
                    CheckedRuntimeValueDisposition::Omit
                }
            };
            Ok(super::CheckedExpressionExecutionPlan::structural(
                retention,
                CheckedStructuralExecutionReason::PostfixBracket,
            ))
        }
        CheckedExpressionResolution::Structural
        | CheckedExpressionResolution::LifetimePromotion(_)
        | CheckedExpressionResolution::LifetimeOutlives(_)
        | CheckedExpressionResolution::Scope(_) => {
            Ok(super::CheckedExpressionExecutionPlan::structural(
                value,
                CheckedStructuralExecutionReason::Structural,
            ))
        }
        CheckedExpressionResolution::Literal(_) => {
            Ok(super::CheckedExpressionExecutionPlan::structural(
                value,
                CheckedStructuralExecutionReason::Literal,
            ))
        }
        CheckedExpressionResolution::Value(CheckedValueResolution::LineContext)
            if contextual_receivers.get(&owner)
                == Some(&crate::callable::CheckedCallContextualReceiverKind::LineContext) =>
        {
            Ok(super::CheckedExpressionExecutionPlan::structural(
                CheckedRuntimeValueDisposition::Omit,
                CheckedStructuralExecutionReason::ContextualCapability,
            ))
        }
        CheckedExpressionResolution::Value(CheckedValueResolution::CharacterField {
            field: crate::types::CharacterField::Stage,
            ..
        }) if contextual_receivers.get(&owner)
            == Some(&crate::callable::CheckedCallContextualReceiverKind::CharacterStage) =>
        {
            Ok(super::CheckedExpressionExecutionPlan::structural(
                CheckedRuntimeValueDisposition::Omit,
                CheckedStructuralExecutionReason::ContextualCapability,
            ))
        }
        CheckedExpressionResolution::Value(_)
        | CheckedExpressionResolution::Select(_)
        | CheckedExpressionResolution::Nominal(_)
        | CheckedExpressionResolution::Variant(_)
        | CheckedExpressionResolution::CompileTimeEnum(_)
        | CheckedExpressionResolution::DialogueLineReference(_)
        | CheckedExpressionResolution::DialogueLineCoordinate(_)
        | CheckedExpressionResolution::DialogueTextKeyCoordinate(_)
        | CheckedExpressionResolution::StageLook(_)
        | CheckedExpressionResolution::Effect(_)
        | CheckedExpressionResolution::Await(_)
        | CheckedExpressionResolution::Thread(_)
        | CheckedExpressionResolution::Choice(_)
        | CheckedExpressionResolution::Try(_)
        | CheckedExpressionResolution::ImplicitCallable(_)
        | CheckedExpressionResolution::Closure(_)
        | CheckedExpressionResolution::ImplicitParameter(_)
        | CheckedExpressionResolution::Pipe(_)
        | CheckedExpressionResolution::PipeLeft(_)
        | CheckedExpressionResolution::ViewCall(_)
        | CheckedExpressionResolution::StyleValue(_)
        | CheckedExpressionResolution::StyleOperand(_) => {
            Ok(super::CheckedExpressionExecutionPlan::structural(
                value,
                CheckedStructuralExecutionReason::Value,
            ))
        }
    }?;
    Ok(Some(plan))
}

fn contextual_receiver_sources(
    expressions: &BTreeMap<ExprId, super::CheckedExpression>,
    calls: &BTreeMap<ExprId, crate::callable::CallTargetFacts>,
) -> Result<
    BTreeMap<ExprId, crate::callable::CheckedCallContextualReceiverKind>,
    FinalSemanticAnalysisError,
> {
    use crate::callable::{
        CheckedCallArgumentSlotSource, CheckedCallContextualReceiverKind,
        CheckedCallReceiverProjection, CheckedCallSite,
    };

    let mut contextual = BTreeMap::new();
    for (call_owner, facts) in calls {
        let Some(application) = facts.selected_application() else {
            continue;
        };
        let CheckedCallReceiverProjection::Contextual { kind, source, ty } =
            application.core().execution().receiver()
        else {
            continue;
        };
        if application.core().site() != CheckedCallSite::HirCall(*call_owner)
            || source.raw() != CheckedCallArgumentSlotSource::Expression(source.owner())
            || !matches!(
                source.coordinate(),
                crate::semantic_coordinate::StableCheckedValueCoordinate::Expression(_)
            )
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let checked_source = expressions
            .get(&source.owner())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        let source_matches_kind = match (kind, ty, checked_source.resolution()) {
            (
                CheckedCallContextualReceiverKind::LineContext,
                crate::types::TypeKind::LineContext,
                super::CheckedExpressionResolution::Value(
                    super::CheckedValueResolution::LineContext,
                ),
            ) => checked_source.value_type() == Some(&crate::types::TypeKind::LineContext),
            (
                CheckedCallContextualReceiverKind::CharacterStage,
                crate::types::TypeKind::StageApi(expected_character),
                super::CheckedExpressionResolution::Value(
                    super::CheckedValueResolution::CharacterField {
                        character,
                        field: crate::types::CharacterField::Stage,
                        ..
                    },
                ),
            ) => expected_character == character && checked_source.value_type() == Some(ty),
            _ => false,
        };
        if !source_matches_kind || contextual.insert(source.owner(), *kind).is_some() {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
    }
    Ok(contextual)
}
