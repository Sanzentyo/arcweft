//! Direct attached expression lowering into the final expression arena.
//!
//! One transaction owns reservation, typed family projection, source components,
//! recovery, and publication. Family payloads use separate calls so recursively
//! nested source does not retain unrelated projection temporaries.

mod choice;
mod dialogue;

pub(crate) use dialogue::CandidateCursor;

use std::collections::BTreeSet;

use arcweft_id::{DeclarationName, LifetimeRegistryKey, LifetimeScopeKind};
use arcweft_lang_syntax::attachment::node::MissingExpressionKind;
use arcweft_lang_syntax::attachment::{
    AstNode, AttachedAwaitBranch, AttachedAwaitBranchBody, AttachedExpressionChild,
    AttachedExpressionNode, AttachedMatchArm,
};
use arcweft_lang_syntax::expressions::{
    ExpressionComponentRole, ExpressionProjection, SyntaxAssociatedCallSyntax,
    SyntaxAssociatedReceiver, SyntaxAssociatedSeparator, SyntaxBinaryOperator, SyntaxBorrowKind,
    SyntaxCallArgumentListTerminator, SyntaxCallArgumentPart, SyntaxCallArgumentProjection,
    SyntaxCallCalleeProjection, SyntaxCallProjection, SyntaxCallTypeApplicationSpelling,
    SyntaxCallTypeApplicationTerminator, SyntaxCallTypeArgumentProjection, SyntaxCallTypeChildRole,
    SyntaxExpressionSlot, SyntaxLifetimeRegistryPath, SyntaxMatchArmPart,
    SyntaxMatchBodyTerminator, SyntaxMatchProjection, SyntaxNumericSequence,
    SyntaxNumericSequenceRecovery, SyntaxPlaceholderKind, SyntaxPostfixBracketProjection,
    SyntaxRecordField, SyntaxRequiredTokenState, SyntaxSelectedMember,
};
use arcweft_lang_syntax::grammar::SyntaxAwaitBranchKind;
use arcweft_lang_syntax::name::SyntaxNameIssue;
use arcweft_lang_syntax::types::TypeRefComponentRole;

use crate::diagnostic::{HirRecoveryDiagnostic, HirRecoveryPrimary};
use crate::expr::{
    HirArrayRepeatExpr, HirAssociatedCallSyntax, HirAssociatedReceiver, HirAssociatedSeparator,
    HirAwaitBranch, HirAwaitBranchKind, HirAwaitExpr, HirBinaryExpr, HirBinaryOp, HirBorrowExpr,
    HirBorrowKind, HirBracketSequenceExpr, HirCallArgument, HirCallArgumentListTerminator,
    HirCallBuildError, HirCallCallee, HirCallChildPoison, HirCallChildStates, HirCallInvocation,
    HirCallTypeApplication, HirCallTypeApplicationSpelling, HirCallTypeApplicationTerminator,
    HirCallTypeArgument, HirCallTypeArgumentOrdinal, HirCallValue, HirClosureExpr,
    HirClosureParameter, HirComputationBlockExpr, HirComputationBlockKind, HirDereferenceExpr,
    HirExpr, HirExprError, HirExprKind, HirExpressionRecoveryIssue, HirGenericExprIssue, HirIfExpr,
    HirIfLetExpr, HirIndexExpr, HirLoopExpr, HirMatchArm, HirMatchExpr, HirMatchRecoveryIssue,
    HirNamedBlockExpr, HirNamedBlockName, HirPipeExpr, HirPlaceholderKind, HirPoisonState,
    HirRangeExpr, HirRecordExpr, HirRecordField, HirRecordFieldIssue, HirRecordLiteralExpr,
    HirRecoveryIssue, HirRequiredTokenState, HirSelectExpr, HirSelectedMember, HirThreadIssue,
    HirTryExpr, HirTupleExpr, HirUnaryExpr, HirUnaryOp, literal_recovery_issue,
};
use crate::identity::{
    ExprId, HirLimit, LocalId, ScopeId, SyntheticKey, SyntheticOwner, SyntheticRole,
};
use crate::leaf::{
    HirIntegerLiteral, HirLifetimePathRecovery, HirLifetimePathValue, HirLifetimeRegistryIssue,
    HirLifetimeRegistryPath, HirNumericSequence, HirNumericSequenceElement,
    HirNumericSequenceRecovery, HirPathValue, HirShortVariantName,
};
use crate::lowering::{HirInvariantFailure, HirLimitError, HirLowerFailure, HirLoweringCheckpoint};
use crate::scope::{CaptureAccess, HirPatternBindingPolicy, HirScope, HirScopeKind, HirScopeOwner};
use crate::source_index::{
    HirExprSourceRole, HirMatchArmSourcePart, HirSourceQuery, HirSourceSite,
    expression_component_role,
};
use crate::stmt::HirContextualStmtBody;
use crate::type_ref::HirTypeResolver;

use super::id_ref_projection::id_ref;
use super::literal_projection::{integer_issue, integer_literal, integer_suffix, literal};
use super::name_projection::{
    attempted_name_bytes, name, name_issue, recovered_argument_name, recovered_name,
    require_attempted_name_limit,
};
use super::path_projection::{
    TypedPathProjection, project_attached_path, project_expression_path, project_type_path,
};
use super::statement_lowering::OmittedValueTail;
use super::{StagedHirModuleTransaction, require_limit};

type LoweredRangeChildren = (Option<ExprId>, Option<ExprId>, Option<HirRecoveryIssue>);

/// Syntax context selected for an attached content application.
///
/// The parser's `ContentApplication` dialogue node is the authority for the
/// `ContentCall` context. Everything else entering this expression lowering
/// path is the ordinary DialogueLine context; no target or source re-parsing
/// is used to classify the payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HirAttachedContentApplicationFamilyKind {
    DialogueLine,
    ContentCall,
}

impl HirAttachedContentApplicationFamilyKind {
    fn matches(
        self,
        family: &crate::dialogue_application::HirAttachedContentApplicationFamily,
    ) -> bool {
        matches!(
            (self, family),
            (
                Self::DialogueLine,
                crate::dialogue_application::HirAttachedContentApplicationFamily::DialogueLine { .. }
            ) | (
                Self::ContentCall,
                crate::dialogue_application::HirAttachedContentApplicationFamily::ContentCall { .. }
            )
        )
    }
}

pub(super) fn lower_associated_separator(
    separator: SyntaxAssociatedSeparator,
) -> HirAssociatedSeparator {
    let syntax = |syntax| match syntax {
        SyntaxAssociatedCallSyntax::DotFallback => HirAssociatedCallSyntax::DotFallback,
        SyntaxAssociatedCallSyntax::ExplicitDoubleColon => {
            HirAssociatedCallSyntax::ExplicitDoubleColon
        }
    };
    match separator {
        SyntaxAssociatedSeparator::Present(value) => HirAssociatedSeparator::Present(syntax(value)),
    }
}

impl StagedHirModuleTransaction<'_> {
    /// Lowers one attached expression through the transaction's sole
    /// expression, slot, source, and diagnostic authority.
    pub(crate) fn lower_attached_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        scope: ScopeId,
    ) -> Result<ExprId, HirLowerFailure> {
        let result = self.lower_attached_expression_inner(attached, scope);
        if result.is_err() {
            self.slots.poison();
        }
        result
    }

    fn lower_attached_expression_inner(
        &mut self,
        attached: &AttachedExpressionNode,
        scope: ScopeId,
    ) -> Result<ExprId, HirLowerFailure> {
        self.lower_attached_expression_inner_with_family(
            attached,
            scope,
            HirAttachedContentApplicationFamilyKind::DialogueLine,
        )
    }

    pub(super) fn lower_attached_expression_inner_with_family(
        &mut self,
        attached: &AttachedExpressionNode,
        scope: ScopeId,
        application_family: HirAttachedContentApplicationFamilyKind,
    ) -> Result<ExprId, HirLowerFailure> {
        self.validate_attached_expression(attached, scope)?;
        Self::preflight_expression(attached)?;
        let whole = attached.whole_source_span();
        let reservation = self.arenas.expressions().reserve_source(
            &mut self.slots,
            attached.id(),
            HirSourceSite::Span(whole.clone()),
        )?;
        let owner = reservation.id();
        self.control
            .checkpoint(HirLoweringCheckpoint::ChildReserved)?;
        if !reservation.is_first_touch() {
            if matches!(
                attached.projection(),
                ExpressionProjection::AttachedContentApplication(_)
            ) {
                return self.validate_reused_content_application(owner, scope, application_family);
            }
            return self.validate_reused_expression(owner, scope);
        }

        let (kind, state, parent_diagnostic_required) =
            self.project_expression(attached, owner, scope, application_family)?;
        let poisoned = state.is_poisoned();
        let recovery_primary = (poisoned && parent_diagnostic_required)
            .then(|| {
                recovery_diagnostic_primary(
                    self.request.source().document(),
                    attached,
                    &state,
                    whole.clone(),
                )
            })
            .transpose()?;
        let payload = HirExpr::try_new(scope, kind.clone(), state)
            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;

        self.source_components.stage_attached_expression(
            self.request.source(),
            owner,
            attached,
            &kind,
        )?;
        if let Some((role, site)) = recovery_primary {
            self.stage_recovery_diagnostic(HirRecoveryDiagnostic::new(
                SyntheticOwner::Expr(owner),
                HirRecoveryPrimary::query(HirSourceQuery::Expr { owner, role }),
                site,
            ));
        }

        self.arenas
            .expressions()
            .finalize(&mut self.slots, reservation, payload)
            .map_err(HirLowerFailure::from)
    }

    fn validate_attached_expression(
        &self,
        attached: &AttachedExpressionNode,
        scope: ScopeId,
    ) -> Result<(), HirLowerFailure> {
        if attached.snapshot_id() != self.request.source().snapshot_id() {
            return Err(HirLowerFailure::StaleSource {
                current: self.request.source().snapshot_id().clone(),
                supplied: attached.snapshot_id().clone(),
            });
        }
        let source = attached.whole_source_span();
        if source.source() != self.request.source().document().identity() {
            return Err(HirLowerFailure::SourceIdentityMismatch {
                expected: self.request.source().document().identity().clone(),
                actual: source.source().clone(),
            });
        }
        if !HirTypeResolver::scope_is_live(self, scope) {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        }
        Ok(())
    }

    pub(super) fn validate_reused_expression(
        &mut self,
        owner: ExprId,
        scope: ScopeId,
    ) -> Result<ExprId, HirLowerFailure> {
        let retained = self
            .arenas
            .expressions()
            .resolve_staged(&self.slots, owner)
            .map_err(HirLowerFailure::from)?;
        if retained.scope() == scope {
            Ok(owner)
        } else {
            Err(HirInvariantFailure::InvalidArenaCommit.into())
        }
    }

    pub(super) fn validate_reused_content_application(
        &mut self,
        owner: ExprId,
        scope: ScopeId,
        expected: HirAttachedContentApplicationFamilyKind,
    ) -> Result<ExprId, HirLowerFailure> {
        let retained = self
            .arenas
            .expressions()
            .resolve_staged(&self.slots, owner)
            .map_err(HirLowerFailure::from)?;
        let HirExprKind::AttachedContentApplication(application) = retained.kind() else {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        };
        if retained.scope() == scope && expected.matches(application.family()) {
            Ok(owner)
        } else {
            Err(HirInvariantFailure::InvalidArenaCommit.into())
        }
    }

    fn project_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
        application_family: HirAttachedContentApplicationFamilyKind,
    ) -> Result<(HirExprKind, HirPoisonState, bool), HirLowerFailure> {
        let (kind, recovery) =
            self.project_expression_payload(attached, owner, scope, application_family)?;
        let parent_diagnostic_required = match attached.projection() {
            ExpressionProjection::Select(member) => {
                matches!(member, SyntaxSelectedMember::Missing)
            }
            // Owner-only content/delimiter recovery needs its own diagnostic.
            // A retained missing operand already owns the diagnostic for its
            // exact source role, as it does in other expression families.
            ExpressionProjection::AttachedContentApplication(_) => !matches!(
                &recovery,
                Some(HirRecoveryIssue::MissingOperand { role }) if attached.children().iter().any(|child| {
                    child.missing().is_some()
                        && expression_component_role(attached.projection(), child.component_role()) == Some(*role)
                        && matches!(kind.recovery_operand_slot(child.ordinal(), *role), Some(crate::expr::HirRecoveryOperandSlot::Retained(_)))
                })
            ),
            _ => !matches!(
                &recovery,
                Some(
                    HirRecoveryIssue::MissingOperand { .. } | HirRecoveryIssue::MissingRequiredTail
                )
            ),
        };
        Ok((
            kind,
            recovery.map_or(HirPoisonState::Clean, HirPoisonState::Poisoned),
            parent_diagnostic_required,
        ))
    }

    // Separate family dispatch from final recovery assembly so recursion does
    // not retain intermediate results from every projection family.
    fn project_expression_payload(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
        application_family: HirAttachedContentApplicationFamilyKind,
    ) -> Result<(HirExprKind, Option<HirRecoveryIssue>), HirLowerFailure> {
        match attached.projection() {
            ExpressionProjection::Unit
            | ExpressionProjection::Literal(_)
            | ExpressionProjection::EntityReference(_)
            | ExpressionProjection::LifetimePath(_)
            | ExpressionProjection::Path
            | ExpressionProjection::ShortVariant(_)
            | ExpressionProjection::Placeholder(_)
            | ExpressionProjection::NumericBracketSequence(_) => {
                self.project_leaf_expression(attached, owner, scope)
            }
            ExpressionProjection::Tuple(_)
            | ExpressionProjection::BracketSequence(_)
            | ExpressionProjection::ArrayRepeat(_)
            | ExpressionProjection::Range { .. }
            | ExpressionProjection::Record(_)
            | ExpressionProjection::RecordLiteral(_) => {
                self.project_collection_expression(attached, owner, scope)
            }
            ExpressionProjection::Call(_)
            | ExpressionProjection::ViewBodyApplication(_)
            | ExpressionProjection::Select(_)
            | ExpressionProjection::Index(_)
            | ExpressionProjection::AttachedContentApplication(_)
            | ExpressionProjection::PostfixBracket(_)
            | ExpressionProjection::Pipe(_)
            | ExpressionProjection::Try { .. }
            | ExpressionProjection::Await { .. }
            | ExpressionProjection::Thread(_)
            | ExpressionProjection::Choice => {
                self.project_application_expression(attached, owner, scope, application_family)
            }
            ExpressionProjection::Binary { .. }
            | ExpressionProjection::Borrow { .. }
            | ExpressionProjection::Dereference { .. }
            | ExpressionProjection::Unary { .. } => {
                self.project_operator_expression(attached, owner, scope)
            }
            ExpressionProjection::If { .. }
            | ExpressionProjection::IfLet { .. }
            | ExpressionProjection::Match(_) => {
                self.project_conditional_expression(attached, owner, scope)
            }
            ExpressionProjection::Loop(_)
            | ExpressionProjection::Closure(_)
            | ExpressionProjection::Block
            | ExpressionProjection::ComputationBlock(_) => {
                self.project_scoped_expression(attached, owner, scope)
            }
            ExpressionProjection::NamedBlock {
                name: source_name,
                bench_iterations,
            } => self.project_named_block_expression(
                attached,
                owner,
                scope,
                source_name,
                *bench_iterations,
            ),
            ExpressionProjection::Error => {
                self.lower_error_recovery_prefix(attached, scope)?;
                Ok((
                    HirExprKind::Error(HirExprError::new(HirGenericExprIssue::UnclassifiedSyntax)),
                    Some(HirRecoveryIssue::InvalidExpression(
                        HirExpressionRecoveryIssue::Generic(
                            HirGenericExprIssue::UnclassifiedSyntax,
                        ),
                    )),
                ))
            }
        }
    }

    fn project_leaf_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
    ) -> Result<(HirExprKind, Option<HirRecoveryIssue>), HirLowerFailure> {
        Ok(match attached.projection() {
            ExpressionProjection::Unit => (HirExprKind::Unit, None),
            ExpressionProjection::Literal(value) => {
                let value = literal(value)?;
                let recovery =
                    literal_recovery_issue(&value).map(HirRecoveryIssue::MalformedLiteral);
                (HirExprKind::Literal(value), recovery)
            }
            ExpressionProjection::EntityReference(value) => {
                let value = id_ref(value)?;
                let recovery = value.recovery_issue().map(HirRecoveryIssue::InvalidId);
                (HirExprKind::EntityReference(value), recovery)
            }
            ExpressionProjection::LifetimePath(value) => {
                let value = project_lifetime_path(value)?;
                let recovery = value
                    .recovery()
                    .map(|recovery| HirRecoveryIssue::InvalidLifetimeRegistry(recovery.issue()));
                (HirExprKind::LifetimePath(value), recovery)
            }
            ExpressionProjection::Path => {
                let value = match (attached.path(), attached.nominal_path_type()) {
                    (Some(path), None) => match project_expression_path(path)? {
                        TypedPathProjection::Resolved(projected) => {
                            self.record_attached_path_capture(owner, scope, path, &projected)?;
                            HirPathValue::Resolved(projected)
                        }
                        TypedPathProjection::Recovered(recovery) => {
                            HirPathValue::Recovered(recovery)
                        }
                    },
                    (None, Some(type_ref)) => {
                        let projected = project_type_path(
                            type_ref
                                .value()
                                .nominal_path()
                                .ok_or(HirInvariantFailure::InvalidArenaCommit)?,
                        )?;
                        if projected.lexical_name().is_some() {
                            let source = type_ref
                                .component(TypeRefComponentRole::PathSegment { ordinal: 0 })
                                .ok_or(HirInvariantFailure::InvalidSourceSpan)?;
                            self.record_path_capture(owner, scope, &projected, source)?;
                        }
                        HirPathValue::Resolved(projected)
                    }
                    _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
                };
                let recovery = value
                    .recovery()
                    .map(|recovery| HirRecoveryIssue::InvalidPath(recovery.issue().clone()));
                (HirExprKind::Path(value), recovery)
            }
            ExpressionProjection::ShortVariant(value) => {
                let value = match value {
                    Ok(value) => HirShortVariantName::Resolved(name(value)?),
                    Err(issue) => {
                        require_attempted_name_limit(issue)?;
                        HirShortVariantName::Recovered(name_issue(issue))
                    }
                };
                let recovery = value.recovery_issue().map(HirRecoveryIssue::InvalidName);
                (HirExprKind::ShortVariant(value), recovery)
            }
            ExpressionProjection::Placeholder(value) => (
                HirExprKind::Placeholder(match value {
                    SyntaxPlaceholderKind::PartialApplication => {
                        HirPlaceholderKind::PartialApplication
                    }
                    SyntaxPlaceholderKind::PipeLeft => HirPlaceholderKind::PipeLeft,
                }),
                None,
            ),
            ExpressionProjection::NumericBracketSequence(sequence) => {
                let recovery = sequence
                    .has_recovery()
                    .then_some(HirRecoveryIssue::InvalidNumericSequence);
                (
                    HirExprKind::NumericBracketSequence(project_numeric_sequence(sequence)?),
                    recovery,
                )
            }
            _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
        })
    }

    fn project_collection_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
    ) -> Result<(HirExprKind, Option<HirRecoveryIssue>), HirLowerFailure> {
        Ok(match attached.projection() {
            ExpressionProjection::Tuple(_) => {
                let (elements, recovery) = self.lower_composite_children(attached, owner, scope)?;
                (HirExprKind::Tuple(HirTupleExpr::new(elements)), recovery)
            }
            ExpressionProjection::BracketSequence(_) => {
                let (elements, recovery) = self.lower_composite_children(attached, owner, scope)?;
                (
                    HirExprKind::BracketSequence(HirBracketSequenceExpr::new(elements)),
                    recovery,
                )
            }
            ExpressionProjection::ArrayRepeat(_) => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [value, length] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                (
                    HirExprKind::ArrayRepeat(HirArrayRepeatExpr::new(*value, *length)),
                    recovery,
                )
            }
            ExpressionProjection::Range { inclusive, .. } => {
                let (start, end, recovery) = self.lower_range_children(attached, owner, scope)?;
                (
                    HirExprKind::Range(HirRangeExpr::new(start, end, *inclusive)),
                    recovery,
                )
            }
            ExpressionProjection::Record(fields) => {
                let path = attached
                    .path()
                    .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
                let TypedPathProjection::Resolved(path) = project_attached_path(path)? else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                let (fields, recovery) =
                    self.lower_record_fields(attached, owner, scope, fields)?;
                (
                    HirExprKind::Record(HirRecordExpr::new(path, fields)),
                    recovery,
                )
            }
            ExpressionProjection::RecordLiteral(fields) => {
                let (fields, recovery) =
                    self.lower_record_fields(attached, owner, scope, fields)?;
                (
                    HirExprKind::RecordLiteral(HirRecordLiteralExpr::new(fields)),
                    recovery,
                )
            }
            _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
        })
    }

    fn project_application_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
        application_family: HirAttachedContentApplicationFamilyKind,
    ) -> Result<(HirExprKind, Option<HirRecoveryIssue>), HirLowerFailure> {
        Ok(match attached.projection() {
            ExpressionProjection::Call(call) => {
                let (call, recovery) = self.lower_call_expression(attached, owner, scope, call)?;
                (HirExprKind::Call(call), recovery)
            }
            ExpressionProjection::ViewBodyApplication(_) => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [header, body] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                (
                    HirExprKind::ViewBodyApplication(crate::expr::HirViewBodyApplication::new(
                        *header, *body,
                    )),
                    recovery,
                )
            }
            ExpressionProjection::Select(member) => {
                let (children, mut recovery) =
                    self.lower_composite_children(attached, owner, scope)?;
                let [target] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                let member = match member {
                    SyntaxSelectedMember::Name(member) => HirSelectedMember::Name(name(member)?),
                    SyntaxSelectedMember::Missing => {
                        if recovery.is_none() {
                            recovery = Some(HirRecoveryIssue::MissingOperand {
                                role: HirExprSourceRole::SelectedMember,
                            });
                        }
                        HirSelectedMember::Missing
                    }
                };
                (
                    HirExprKind::Select(HirSelectExpr::new(*target, member)),
                    recovery,
                )
            }
            ExpressionProjection::Index(_) => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [target, index] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                (
                    HirExprKind::Index(HirIndexExpr::new(*target, *index)),
                    recovery,
                )
            }
            ExpressionProjection::AttachedContentApplication(application) => {
                let (application, recovery) = self.lower_dialogue_content_application(
                    attached,
                    owner,
                    scope,
                    application,
                    application_family,
                )?;
                (
                    HirExprKind::AttachedContentApplication(application),
                    recovery,
                )
            }
            ExpressionProjection::PostfixBracket(postfix) => {
                let (postfix, recovery) = self.lower_postfix_bracket(
                    attached,
                    owner,
                    scope,
                    postfix,
                    application_family,
                )?;
                (HirExprKind::PostfixBracket(postfix), recovery)
            }
            ExpressionProjection::Pipe(_) => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [left, right] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                self.lower_pipe(owner, scope, *left, *right, recovery)?
            }
            ExpressionProjection::Try { .. } => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [operand] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                (HirExprKind::Try(HirTryExpr::new(*operand)), recovery)
            }
            ExpressionProjection::Await { .. } => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [operand] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                let (branches, branch_recovery) =
                    self.lower_attached_await_expression_branches(attached, owner, scope)?;
                (
                    HirExprKind::Await(
                        HirAwaitExpr::try_new(*operand, branches)
                            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?,
                    ),
                    recovery.or_else(|| branch_recovery.map(HirRecoveryIssue::InvalidThread)),
                )
            }
            ExpressionProjection::Thread(thread) => {
                let (thread, recovery) =
                    self.lower_attached_thread_expression(attached, owner, scope, thread)?;
                (
                    HirExprKind::Thread(thread),
                    recovery.map(HirRecoveryIssue::InvalidThread),
                )
            }
            ExpressionProjection::Choice => {
                let (choice, recovery) =
                    self.lower_attached_choice_expression(attached, owner, scope)?;
                (HirExprKind::Choice(choice), recovery)
            }
            _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
        })
    }

    fn project_operator_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
    ) -> Result<(HirExprKind, Option<HirRecoveryIssue>), HirLowerFailure> {
        Ok(match attached.projection() {
            ExpressionProjection::Binary { operator, .. } => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [left, right] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                (
                    HirExprKind::Binary(HirBinaryExpr::new(
                        *left,
                        binary_operator(*operator),
                        *right,
                    )),
                    recovery,
                )
            }
            ExpressionProjection::Borrow { kind, .. } => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [operand] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                (
                    HirExprKind::Borrow(HirBorrowExpr::new(borrow_kind(*kind), *operand)),
                    recovery,
                )
            }
            ExpressionProjection::Dereference { .. } => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [operand] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                (
                    HirExprKind::Dereference(HirDereferenceExpr::new(*operand)),
                    recovery,
                )
            }
            ExpressionProjection::Unary { operator, .. } => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let [operand] = children.as_ref() else {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                };
                (
                    HirExprKind::Unary(HirUnaryExpr::new(HirUnaryOp::from(*operator), *operand)),
                    recovery,
                )
            }
            _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
        })
    }

    fn project_conditional_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
    ) -> Result<(HirExprKind, Option<HirRecoveryIssue>), HirLowerFailure> {
        Ok(match attached.projection() {
            ExpressionProjection::If { else_branch, .. } => {
                let (children, recovery) = self.lower_composite_children(attached, owner, scope)?;
                let (condition, then_branch, else_branch) = match (children.as_ref(), else_branch) {
                    ([condition, then_branch, else_branch], Some(_)) => {
                        (*condition, *then_branch, *else_branch)
                    }
                    ([condition, then_branch], None) => {
                        let source = attached
                            .component(ExpressionComponentRole::ElseBranch)
                            .ok_or(HirInvariantFailure::InvalidSourceSpan)?;
                        let else_branch = self.lower_implicit_unit_tail(owner, scope, &source)?;
                        (*condition, *then_branch, else_branch)
                    }
                    _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
                };
                (
                    HirExprKind::If(HirIfExpr::new(condition, then_branch, else_branch)),
                    recovery,
                )
            }
            ExpressionProjection::IfLet { .. } => {
                let (if_let, recovery) = self.lower_if_let_expression(attached, owner, scope)?;
                (HirExprKind::IfLet(if_let), recovery)
            }
            ExpressionProjection::Match(projection) => {
                let (match_expression, recovery) =
                    self.lower_match_expression(attached, owner, scope, projection)?;
                (HirExprKind::Match(match_expression), recovery)
            }
            _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
        })
    }

    fn project_scoped_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
    ) -> Result<(HirExprKind, Option<HirRecoveryIssue>), HirLowerFailure> {
        Ok(match attached.projection() {
            ExpressionProjection::Loop(source_label) => {
                let (label, recovery) = match source_label {
                    None => (None, None),
                    Some(Ok(label)) => (Some(name(label)?), None),
                    Some(Err(issue)) => {
                        require_attempted_name_limit(issue)?;
                        (None, Some(HirRecoveryIssue::InvalidName(name_issue(issue))))
                    }
                };
                let block = self.lower_attached_value_block_parts(
                    attached,
                    owner,
                    scope,
                    OmittedValueTail::ImplicitUnit,
                )?;
                (
                    HirExprKind::Loop(HirLoopExpr::new(
                        label,
                        block.scope,
                        block.statements,
                        block.tail,
                    )),
                    recovery.or(block.recovery),
                )
            }
            ExpressionProjection::Closure(_) => {
                let (closure, recovery) = self.lower_closure_expression(attached, owner, scope)?;
                (HirExprKind::Closure(closure), recovery)
            }
            ExpressionProjection::Block => {
                let (block, recovery) = self.lower_attached_value_block(attached, owner, scope)?;
                (HirExprKind::Block(block), recovery)
            }
            ExpressionProjection::ComputationBlock(kind) => {
                let kind = HirComputationBlockKind::from(*kind);
                let omitted_tail = if kind.is_carrier() {
                    OmittedValueTail::MissingRequired
                } else {
                    OmittedValueTail::ImplicitUnit
                };
                let block =
                    self.lower_attached_value_block_parts(attached, owner, scope, omitted_tail)?;
                (
                    HirExprKind::ComputationBlock(HirComputationBlockExpr::new(
                        kind,
                        block.scope,
                        block.statements,
                        block.tail,
                    )),
                    block.recovery,
                )
            }
            _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
        })
    }

    fn project_named_block_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
        source_name: &Result<arcweft_lang_syntax::name::SyntaxName, SyntaxNameIssue>,
        bench_iterations: Option<std::num::NonZeroU64>,
    ) -> Result<(HirExprKind, Option<HirRecoveryIssue>), HirLowerFailure> {
        let (name, name_recovery) = match source_name {
            Ok(source_name) => (HirNamedBlockName::Resolved(name(source_name)?), None),
            Err(SyntaxNameIssue::Missing) => {
                return Err(HirInvariantFailure::InvalidArenaCommit.into());
            }
            Err(issue) => {
                require_attempted_name_limit(issue)?;
                let issue = name_issue(issue);
                (
                    HirNamedBlockName::InvalidPresent(issue),
                    Some(HirRecoveryIssue::InvalidName(issue)),
                )
            }
        };
        let block = self.lower_attached_value_block_parts(
            attached,
            owner,
            scope,
            OmittedValueTail::ImplicitUnit,
        )?;
        Ok((
            HirExprKind::NamedBlock(HirNamedBlockExpr::new(
                name,
                bench_iterations,
                block.scope,
                block.statements,
                block.tail,
            )),
            name_recovery.or(block.recovery),
        ))
    }

    fn lower_attached_await_expression_branches(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        outer_scope: ScopeId,
    ) -> Result<(Box<[HirAwaitBranch]>, Option<HirThreadIssue>), HirLowerFailure> {
        let Some(body) = attached.await_branches() else {
            return Ok((Box::new([]), None));
        };

        let mut recovery = None;
        let mut branches = Vec::new();
        match body {
            AttachedAwaitBranchBody::Missing(_) => {
                recovery = Some(HirThreadIssue::MissingBody);
            }
            AttachedAwaitBranchBody::Present(block) => {
                if block.branches().is_empty() {
                    recovery = Some(HirThreadIssue::RecoveredBodyChild { ordinal: 0 });
                }
                for (ordinal, attached_branch) in block.branches().iter().enumerate() {
                    let ordinal = u32::try_from(ordinal)
                        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
                    let (branch, branch_recovery) = self.lower_attached_await_expression_branch(
                        owner,
                        outer_scope,
                        ordinal,
                        attached_branch,
                    )?;
                    branches.push(branch);
                    if recovery.is_none() {
                        recovery = branch_recovery;
                    }
                }
                if block.is_unclosed() {
                    recovery.get_or_insert(HirThreadIssue::UnclosedBody);
                }
            }
        }
        Ok((branches.into_boxed_slice(), recovery))
    }

    fn lower_attached_await_expression_branch(
        &mut self,
        owner: ExprId,
        outer_scope: ScopeId,
        ordinal: u32,
        attached: &AttachedAwaitBranch,
    ) -> Result<(HirAwaitBranch, Option<HirThreadIssue>), HirLowerFailure> {
        let prepared = self.prepare_attached_nested_thread_body(
            attached.body(),
            HirScopeOwner::Expr(owner),
            outer_scope,
        )?;
        let branch_scope = prepared.scope();
        let (kind, pattern, locals, pattern_poisoned, head_recovery) =
            if let Some(kind) = attached.kind() {
                let pattern = attached
                    .pattern()
                    .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
                let pattern = self.lower_attached_pattern_binding(
                    pattern,
                    branch_scope,
                    HirPatternBindingPolicy::PatternBinding,
                )?;
                let kind = match kind {
                    SyntaxAwaitBranchKind::Pending => HirAwaitBranchKind::Pending,
                };
                (
                    kind,
                    Some(pattern.owner),
                    pattern.locals,
                    pattern.poisoned,
                    None,
                )
            } else {
                if attached.recovery().is_none() || attached.pattern().is_some() {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                }
                (
                    HirAwaitBranchKind::Recovered,
                    None,
                    Box::<[LocalId]>::from([]),
                    false,
                    Some(HirThreadIssue::RecoveredBodyChild { ordinal }),
                )
            };
        let lowered = self.finish_attached_nested_thread_body(prepared, locals.clone())?;
        let body = HirContextualStmtBody::try_thread(lowered.body)
            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
        let payload = HirAwaitBranch::try_new(kind, pattern, locals, body)
            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
        let recovery = head_recovery
            .or_else(|| pattern_poisoned.then_some(HirThreadIssue::RecoveredBodyChild { ordinal }))
            .or(lowered.recovery);
        Ok((payload, recovery))
    }

    fn preflight_expression(attached: &AttachedExpressionNode) -> Result<(), HirLowerFailure> {
        if let ExpressionProjection::Call(call) = attached.projection() {
            match call {
                SyntaxCallProjection::Parenthesized(call) => {
                    require_limit(HirLimit::CallArguments, call.arguments().len())?;
                    if let Some(application) = call.explicit_type_application() {
                        require_limit(HirLimit::CallTypeArguments, application.arguments().len())?;
                    }
                }
                SyntaxCallProjection::CallbackBlock(_) => {
                    require_limit(HirLimit::CallArguments, 1)?;
                }
            }
        }
        for child in attached.children() {
            if expression_component_role(attached.projection(), child.component_role()).is_none()
                || child.missing().is_some()
                    && !SyntheticRole::RecoveryOperand.accepts_ordinal(child.ordinal())
            {
                return Err(HirInvariantFailure::InvalidSlotCommit.into());
            }
        }
        if let ExpressionProjection::AttachedContentApplication(application) = attached.projection()
        {
            return Self::preflight_dialogue_content_application(attached, application);
        }
        if let ExpressionProjection::PostfixBracket(postfix) = attached.projection() {
            return Self::preflight_postfix_bracket(attached, postfix);
        }
        if matches!(attached.projection(), ExpressionProjection::Call(_)) {
            return Ok(());
        }
        if let ExpressionProjection::Match(expression) = attached.projection() {
            return require_match_arm_scope_limit(expression.arms().len());
        }
        let ExpressionProjection::NumericBracketSequence(sequence) = attached.projection() else {
            return Ok(());
        };
        require_limit(
            HirLimit::NumericSequenceElements,
            sequence.source_element_count(),
        )?;
        for element in sequence.elements() {
            require_limit(HirLimit::NumericDigitsPerLiteral, element.digit_count())?;
        }
        if let SyntaxNumericSequenceRecovery::InvalidElement { digit_count, .. } =
            sequence.recovery()
        {
            require_limit(HirLimit::NumericDigitsPerLiteral, *digit_count)?;
        }
        require_limit(
            HirLimit::NumericSequenceTotalDigits,
            sequence.total_digit_count(),
        )
    }

    #[allow(
        clippy::too_many_lines,
        reason = "the call transaction validates and lowers one closed callee/type-argument/value-argument schema in source order"
    )]
    fn lower_call_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
        projection: &SyntaxCallProjection,
    ) -> Result<(HirCallInvocation, Option<HirRecoveryIssue>), HirLowerFailure> {
        if let SyntaxCallProjection::CallbackBlock(callback) = projection {
            if !attached.call_type_children().is_empty() {
                return Err(HirInvariantFailure::InvalidArenaCommit.into());
            }
            let callee = self.lower_call_value_receiver(attached, scope)?;
            let callee_state = if self.staged_expression_is_poisoned(callee)? {
                HirCallChildPoison::Poisoned
            } else {
                HirCallChildPoison::Clean
            };
            let callback_child = Self::expression_child(
                attached,
                ExpressionComponentRole::CallArgument {
                    argument: 0,
                    part: SyntaxCallArgumentPart::Value,
                },
                callback.callback(),
            )?;
            let (value, argument_state) = if let Some(semantic) = callback_child
                .authored_semantic()
                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
            {
                let value = self.lower_attached_expression_inner(&semantic, scope)?;
                let state = if self.staged_expression_is_poisoned(value)? {
                    HirCallChildPoison::Poisoned
                } else {
                    HirCallChildPoison::Clean
                };
                (HirCallValue::Present { value }, state)
            } else {
                let recovery = self.lower_missing_expression(
                    attached.projection(),
                    owner,
                    scope,
                    callback_child,
                )?;
                (
                    HirCallValue::Missing { recovery },
                    HirCallChildPoison::Poisoned,
                )
            };
            let argument_states = [argument_state];
            let (call, state) = HirCallInvocation::try_new(
                HirCallCallee::value(callee),
                HirCallTypeApplication::absent(),
                Box::new([HirCallArgument::Positional { value }]),
                match callback.terminator() {
                    SyntaxCallArgumentListTerminator::Closed => {
                        HirCallArgumentListTerminator::Closed
                    }
                    SyntaxCallArgumentListTerminator::RecoveredMissing => {
                        HirCallArgumentListTerminator::RecoveredMissing
                    }
                },
                HirCallChildStates::new(callee_state, &argument_states, &[]),
                false,
            )
            .map_err(|error| match error {
                HirCallBuildError::LimitExceeded { limit, observed } => HirLowerFailure::Limit(
                    HirLimitError::with_maximum(limit, observed, limit.maximum()),
                ),
                HirCallBuildError::ChildStateShapeMismatch => {
                    HirInvariantFailure::InvalidArenaCommit.into()
                }
            })?;
            let recovery = match state {
                HirPoisonState::Clean => None,
                HirPoisonState::Poisoned(issue) => Some(issue),
            };
            return Ok((call, recovery));
        }
        let SyntaxCallProjection::Parenthesized(call) = projection else {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        };
        let (callee, callee_state) = match call.callee() {
            SyntaxCallCalleeProjection::Ordinary => {
                if attached.call_type_children().iter().any(|child| {
                    !matches!(
                        child.role(),
                        SyntaxCallTypeChildRole::ExplicitCallTypeArgument { .. }
                    )
                }) {
                    return Err(HirInvariantFailure::InvalidArenaCommit.into());
                }
                let callee = self.lower_call_value_receiver(attached, scope)?;
                let state = if self.staged_expression_is_poisoned(callee)? {
                    HirCallChildPoison::Poisoned
                } else {
                    HirCallChildPoison::Clean
                };
                (HirCallCallee::value(callee), state)
            }
            SyntaxCallCalleeProjection::UnresolvedDot { separator, member } => {
                let value_receiver = self.lower_call_value_receiver(attached, scope)?;
                let value_state = if self.staged_expression_is_poisoned(value_receiver)? {
                    HirCallChildPoison::Poisoned
                } else {
                    HirCallChildPoison::Clean
                };
                let nominal_receiver = self.lower_call_associated_receiver(
                    attached,
                    scope,
                    SyntaxCallTypeChildRole::DotNominalReceiver,
                )?;
                (
                    HirCallCallee::unresolved_dot(
                        value_receiver,
                        nominal_receiver,
                        lower_associated_separator(*separator),
                        recovered_name(member)?,
                    ),
                    value_state,
                )
            }
            SyntaxCallCalleeProjection::Associated {
                receiver,
                separator,
                member,
            } => {
                let SyntaxAssociatedReceiver::Present = receiver;
                let receiver = self.lower_call_associated_receiver(
                    attached,
                    scope,
                    SyntaxCallTypeChildRole::AssociatedReceiver,
                )?;
                (
                    HirCallCallee::associated(
                        receiver,
                        lower_associated_separator(*separator),
                        recovered_name(member)?,
                    ),
                    HirCallChildPoison::Clean,
                )
            }
        };

        let mut type_argument_states = Vec::new();
        let explicit_type_application = match call.explicit_type_application() {
            None => HirCallTypeApplication::absent(),
            Some(application) => {
                let mut arguments = Vec::with_capacity(application.arguments().len());
                for (position, projection) in application.arguments().iter().enumerate() {
                    HirCallTypeArgumentOrdinal::try_new(position)
                        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
                    if matches!(projection, SyntaxCallTypeArgumentProjection::Missing) {
                        arguments.push(HirCallTypeArgument::Missing);
                        continue;
                    }
                    let syntax_ordinal = u16::try_from(position)
                        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
                    let child = attached
                        .call_type_children()
                        .iter()
                        .find(|child| {
                            child.role()
                                == SyntaxCallTypeChildRole::ExplicitCallTypeArgument {
                                    ordinal: syntax_ordinal,
                                }
                        })
                        .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
                    let ty = self.lower_attached_type(child.node(), scope)?;
                    let poisoned = self
                        .arenas
                        .types()
                        .resolve_staged(&self.slots, ty)
                        .map_err(HirLowerFailure::from)?
                        .is_poisoned();
                    let expected_poison =
                        matches!(projection, SyntaxCallTypeArgumentProjection::InvalidPresent);
                    if poisoned != expected_poison {
                        return Err(HirInvariantFailure::InvalidArenaCommit.into());
                    }
                    let state = if poisoned {
                        HirCallChildPoison::Poisoned
                    } else {
                        HirCallChildPoison::Clean
                    };
                    type_argument_states.push(state);
                    arguments.push(if poisoned {
                        HirCallTypeArgument::InvalidPresent { poisoned: ty }
                    } else {
                        HirCallTypeArgument::Resolved { ty }
                    });
                }
                HirCallTypeApplication::present(
                    match application.spelling() {
                        SyntaxCallTypeApplicationSpelling::DirectAngle => {
                            HirCallTypeApplicationSpelling::DirectAngle
                        }
                        SyntaxCallTypeApplicationSpelling::Turbofish => {
                            HirCallTypeApplicationSpelling::Turbofish
                        }
                    },
                    arguments.into_boxed_slice(),
                    match application.terminator() {
                        SyntaxCallTypeApplicationTerminator::Closed => {
                            HirCallTypeApplicationTerminator::Closed
                        }
                        SyntaxCallTypeApplicationTerminator::RecoveredMissing => {
                            HirCallTypeApplicationTerminator::RecoveredMissing
                        }
                        SyntaxCallTypeApplicationTerminator::InvalidPresent => {
                            HirCallTypeApplicationTerminator::InvalidPresent
                        }
                    },
                )
            }
        };

        let mut arguments = Vec::with_capacity(call.arguments().len());
        let mut argument_states = Vec::with_capacity(call.arguments().len());
        for (index, source_argument) in call.arguments().iter().enumerate() {
            let component_role = ExpressionComponentRole::CallArgument {
                argument: u16::try_from(index)
                    .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?,
                part: SyntaxCallArgumentPart::Value,
            };
            let child = Self::expression_child(attached, component_role, source_argument.value())?;
            let (value, child_state) = if let Some(semantic) = child
                .authored_semantic()
                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
            {
                let value = self.lower_attached_expression_inner(&semantic, scope)?;
                let state = if self.staged_expression_is_poisoned(value)? {
                    HirCallChildPoison::Poisoned
                } else {
                    HirCallChildPoison::Clean
                };
                (HirCallValue::Present { value }, state)
            } else {
                let recovery =
                    self.lower_missing_expression(attached.projection(), owner, scope, child)?;
                (
                    HirCallValue::Missing { recovery },
                    HirCallChildPoison::Poisoned,
                )
            };
            argument_states.push(child_state);
            arguments.push(match source_argument {
                SyntaxCallArgumentProjection::Positional { .. } => {
                    HirCallArgument::Positional { value }
                }
                SyntaxCallArgumentProjection::Named {
                    name: source_name,
                    equals,
                    ..
                } => {
                    let call_name = recovered_argument_name(source_name)?;
                    HirCallArgument::Named {
                        name: call_name,
                        equals: match equals {
                            SyntaxRequiredTokenState::Present => HirRequiredTokenState::Present,
                            SyntaxRequiredTokenState::Missing => HirRequiredTokenState::Missing,
                            SyntaxRequiredTokenState::InvalidPresent => {
                                HirRequiredTokenState::InvalidPresent
                            }
                        },
                        value,
                    }
                }
                SyntaxCallArgumentProjection::Spread { ellipsis, .. } => HirCallArgument::Spread {
                    value,
                    ellipsis: match ellipsis {
                        SyntaxRequiredTokenState::Present => HirRequiredTokenState::Present,
                        SyntaxRequiredTokenState::Missing => HirRequiredTokenState::Missing,
                        SyntaxRequiredTokenState::InvalidPresent => {
                            HirRequiredTokenState::InvalidPresent
                        }
                    },
                },
            });
        }

        let (call, state) = HirCallInvocation::try_new(
            callee,
            explicit_type_application,
            arguments.into_boxed_slice(),
            match call.terminator() {
                SyntaxCallArgumentListTerminator::Closed => HirCallArgumentListTerminator::Closed,
                SyntaxCallArgumentListTerminator::RecoveredMissing => {
                    HirCallArgumentListTerminator::RecoveredMissing
                }
            },
            HirCallChildStates::new(callee_state, &argument_states, &type_argument_states),
            false,
        )
        .map_err(|error| match error {
            HirCallBuildError::LimitExceeded { limit, observed } => HirLowerFailure::Limit(
                HirLimitError::with_maximum(limit, observed, limit.maximum()),
            ),
            HirCallBuildError::ChildStateShapeMismatch => {
                HirInvariantFailure::InvalidArenaCommit.into()
            }
        })?;
        let recovery = match state {
            HirPoisonState::Clean => None,
            HirPoisonState::Poisoned(issue) => Some(issue),
        };
        Ok((call, recovery))
    }

    fn lower_call_value_receiver(
        &mut self,
        attached: &AttachedExpressionNode,
        scope: ScopeId,
    ) -> Result<ExprId, HirLowerFailure> {
        let component_role = match attached.projection() {
            ExpressionProjection::Call(SyntaxCallProjection::Parenthesized(call)) => {
                match call.callee() {
                    SyntaxCallCalleeProjection::Ordinary => ExpressionComponentRole::CallCallee,
                    SyntaxCallCalleeProjection::UnresolvedDot { .. } => {
                        ExpressionComponentRole::CallAssociatedReceiver
                    }
                    SyntaxCallCalleeProjection::Associated { .. } => {
                        return Err(HirInvariantFailure::InvalidArenaCommit.into());
                    }
                }
            }
            ExpressionProjection::Call(SyntaxCallProjection::CallbackBlock(_)) => {
                ExpressionComponentRole::CallCallee
            }
            _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
        };
        let callee_child =
            Self::expression_child(attached, component_role, SyntaxExpressionSlot::Authored)?;
        let callee = callee_child
            .authored_semantic()
            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
            .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
        self.lower_attached_expression_inner(&callee, scope)
    }

    fn lower_call_associated_receiver(
        &mut self,
        attached: &AttachedExpressionNode,
        scope: ScopeId,
        expected_role: SyntaxCallTypeChildRole,
    ) -> Result<HirAssociatedReceiver, HirLowerFailure> {
        let receiver = attached
            .call_type_children()
            .iter()
            .find(|child| child.role() == expected_role)
            .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
        let receiver = self.lower_attached_type(receiver.node(), scope)?;
        let poisoned = self
            .arenas
            .types()
            .resolve_staged(&self.slots, receiver)
            .map_err(HirLowerFailure::from)?
            .is_poisoned();
        Ok(if poisoned {
            HirAssociatedReceiver::invalid_present(receiver)
        } else {
            HirAssociatedReceiver::resolved(receiver)
        })
    }

    fn lower_pipe(
        &mut self,
        owner: ExprId,
        scope: ScopeId,
        left: ExprId,
        right: ExprId,
        recovery: Option<HirRecoveryIssue>,
    ) -> Result<(HirExprKind, Option<HirRecoveryIssue>), HirLowerFailure> {
        let pipe = HirPipeExpr::new(left, right);
        if recovery.is_some()
            || pipe
                .has_explicit_input(
                    |id| self.arenas.expressions.resolve_staged(&self.slots, id).ok(),
                    |id| self.arenas.statements.resolve_staged(&self.slots, id).ok(),
                )
                .ok_or(HirInvariantFailure::InvalidArenaCommit)?
        {
            return Ok((HirExprKind::Pipe(pipe), recovery));
        }
        let site = self.slots.resolve_staged(right)?.source_site().clone();
        let [_, application] =
            self.stage_desugared_expressions(site, HirPipeExpr::application_keys(owner)?, |ids| {
                pipe.application_payloads(scope, ids)
            })?;
        Ok((HirExprKind::Pipe(pipe.apply(application)), None))
    }

    fn stage_desugared_expressions<const N: usize>(
        &mut self,
        source_site: HirSourceSite,
        keys: [SyntheticKey; N],
        make_payloads: impl FnOnce([ExprId; N]) -> Result<[HirExpr; N], HirInvariantFailure>,
    ) -> Result<[ExprId; N], HirLowerFailure> {
        let reservations = keys
            .into_iter()
            .zip(std::iter::repeat_n(source_site, N))
            .map(|(key, site)| {
                self.arenas
                    .expressions()
                    .reserve_synthetic(&mut self.slots, key, site)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let ids = std::array::from_fn(|index| reservations[index].id());
        let payloads = make_payloads(ids)?;
        for (reservation, payload) in reservations.into_iter().zip(payloads) {
            if reservation.is_first_touch() {
                self.arenas
                    .expressions()
                    .finalize(&mut self.slots, reservation, payload)?;
            } else if self
                .arenas
                .expressions()
                .resolve_staged(&self.slots, reservation.id())?
                != &payload
            {
                return Err(HirInvariantFailure::InvalidArenaCommit.into());
            }
        }
        Ok(ids)
    }

    fn lower_composite_children(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
    ) -> Result<(Box<[ExprId]>, Option<HirRecoveryIssue>), HirLowerFailure> {
        let mut children = Vec::with_capacity(attached.children().len());
        let mut recovery = None;
        for child in attached.children() {
            let role = expression_component_role(attached.projection(), child.component_role())
                .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
            if let Some(semantic) = child
                .authored_semantic()
                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
            {
                let lowered = self.lower_attached_expression_inner(&semantic, scope)?;
                if self.staged_expression_is_poisoned(lowered)? {
                    recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                        HirExpressionRecoveryIssue::RecoveredChild { role },
                    ));
                }
                children.push(lowered);
            } else {
                children.push(self.lower_missing_expression(
                    attached.projection(),
                    owner,
                    scope,
                    child,
                )?);
                recovery.get_or_insert(HirRecoveryIssue::MissingOperand { role });
            }
        }
        Ok((children.into_boxed_slice(), recovery))
    }

    fn lower_error_recovery_prefix(
        &mut self,
        attached: &AttachedExpressionNode,
        scope: ScopeId,
    ) -> Result<(), HirLowerFailure> {
        match attached.children() {
            [] => Ok(()),
            [prefix] if prefix.ordinal() == 0 && prefix.missing().is_none() => {
                let semantic = prefix
                    .authored_semantic()
                    .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
                    .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
                self.lower_attached_expression_inner(&semantic, scope)?;
                Ok(())
            }
            _ => Err(HirInvariantFailure::InvalidArenaCommit.into()),
        }
    }

    fn lower_closure_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        outer_scope: ScopeId,
    ) -> Result<(HirClosureExpr, Option<HirRecoveryIssue>), HirLowerFailure> {
        let ExpressionProjection::Closure(projection) = attached.projection() else {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        };
        if projection.parameters().len() != attached.closure_parameters().len()
            || projection.has_result_type() != attached.closure_result_type().is_some()
        {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        }

        let closure_scope =
            self.allocate_expression_scope(attached, owner, outer_scope, HirScopeKind::Closure)?;
        let mut parameters = Vec::with_capacity(projection.parameters().len());
        let mut locals = Vec::new();
        let mut recovery = None;
        for (source, attached_parameter) in projection
            .parameters()
            .iter()
            .zip(attached.closure_parameters())
        {
            if source.has_type() != attached_parameter.ty().is_some() {
                return Err(HirInvariantFailure::InvalidArenaCommit.into());
            }
            let lowered_pattern = self.lower_attached_pattern_binding(
                attached_parameter.pattern(),
                closure_scope,
                HirPatternBindingPolicy::ClosureParameter,
            )?;
            match self
                .arenas
                .patterns()
                .resolve_staged(&self.slots, lowered_pattern.owner)?
                .state()
            {
                HirPoisonState::Clean => {}
                HirPoisonState::Poisoned(issue) => {
                    recovery.get_or_insert_with(|| issue.clone());
                }
            }
            let ty = attached_parameter
                .ty()
                .map(|attached_type| self.lower_attached_type(attached_type, closure_scope))
                .transpose()?;
            if let Some(ty) = ty
                && let HirPoisonState::Poisoned(issue) =
                    self.arenas.types().resolve_staged(&self.slots, ty)?.state()
            {
                recovery.get_or_insert_with(|| issue.clone());
            }
            parameters.push(
                HirClosureParameter::try_new(lowered_pattern.owner, ty, closure_scope)
                    .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?,
            );
            locals.extend(lowered_pattern.locals);
        }

        let result_type = attached
            .closure_result_type()
            .map(|attached_type| self.lower_attached_type(attached_type, closure_scope))
            .transpose()?;
        if let Some(result_type) = result_type
            && let HirPoisonState::Poisoned(issue) = self
                .arenas
                .types()
                .resolve_staged(&self.slots, result_type)?
                .state()
        {
            recovery.get_or_insert_with(|| issue.clone());
        }
        self.close_scope_members(closure_scope, locals.into_boxed_slice())?;

        self.begin_closure_captures(owner, closure_scope)?;
        let body_child =
            Self::expression_child(attached, ExpressionComponentRole::Body, projection.body())?;
        let body = if let Some(semantic) = body_child
            .authored_semantic()
            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
        {
            let body = self.lower_attached_expression_inner(&semantic, closure_scope)?;
            if self.staged_expression_is_poisoned(body)? {
                recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                    HirExpressionRecoveryIssue::RecoveredChild {
                        role: HirExprSourceRole::Body,
                    },
                ));
            }
            body
        } else {
            recovery.get_or_insert(HirRecoveryIssue::MissingRequiredTail);
            self.lower_missing_required_tail(owner, closure_scope, &body_child.source_span())?
        };
        let captures = self.finish_closure_captures(owner)?;

        Ok((
            HirClosureExpr::new(
                closure_scope,
                parameters.into_boxed_slice(),
                result_type,
                body,
                captures,
            ),
            recovery,
        ))
    }

    #[allow(
        clippy::too_many_lines,
        reason = "the IfLet lowering is one transactional scope-and-recovery operation whose precedence is source ordered"
    )]
    fn lower_if_let_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        outer_scope: ScopeId,
    ) -> Result<(HirIfLetExpr, Option<HirRecoveryIssue>), HirLowerFailure> {
        let ExpressionProjection::IfLet {
            scrutinee,
            guard,
            then_branch,
            else_branch,
        } = attached.projection()
        else {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        };
        let binding_scope = self.allocate_expression_scope(
            attached,
            owner,
            outer_scope,
            HirScopeKind::Conditional,
        )?;
        let attached_pattern = attached
            .pattern()
            .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
        let lowered_pattern = self.lower_attached_pattern_binding(
            attached_pattern,
            binding_scope,
            HirPatternBindingPolicy::PatternBinding,
        )?;
        let pattern = self
            .arenas
            .patterns()
            .resolve_staged(&self.slots, lowered_pattern.owner)?;
        let mut recovery = match pattern.state() {
            HirPoisonState::Clean => None,
            HirPoisonState::Poisoned(issue) => Some(issue.clone()),
        };

        let scrutinee_child =
            Self::expression_child(attached, ExpressionComponentRole::Scrutinee, *scrutinee)?;
        let scrutinee = self.lower_if_let_operand(
            attached.projection(),
            owner,
            scrutinee_child,
            outer_scope,
            HirExprSourceRole::Scrutinee,
            &mut recovery,
        )?;
        let guard = if let Some(expected) = guard {
            let child =
                Self::expression_child(attached, ExpressionComponentRole::Guard, *expected)?;
            Some(self.lower_if_let_operand(
                attached.projection(),
                owner,
                child,
                binding_scope,
                HirExprSourceRole::Guard,
                &mut recovery,
            )?)
        } else {
            None
        };
        let then_child =
            Self::expression_child(attached, ExpressionComponentRole::ThenBranch, *then_branch)?;
        let then_branch = self.lower_if_let_operand(
            attached.projection(),
            owner,
            then_child,
            binding_scope,
            HirExprSourceRole::ThenBranch,
            &mut recovery,
        )?;
        let else_branch = if let Some(expected) = else_branch {
            let child =
                Self::expression_child(attached, ExpressionComponentRole::ElseBranch, *expected)?;
            if let Some(semantic) = child
                .authored_semantic()
                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
            {
                let lowered = self.lower_attached_expression_inner(&semantic, outer_scope)?;
                if self.staged_expression_is_poisoned(lowered)? {
                    recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                        HirExpressionRecoveryIssue::RecoveredChild {
                            role: HirExprSourceRole::ElseBranch,
                        },
                    ));
                }
                lowered
            } else {
                recovery.get_or_insert(HirRecoveryIssue::MissingRequiredTail);
                self.lower_missing_required_tail(owner, outer_scope, &child.source_span())?
            }
        } else {
            let source = attached
                .component(ExpressionComponentRole::ElseBranch)
                .ok_or(HirInvariantFailure::InvalidSourceSpan)?;
            recovery.get_or_insert(HirRecoveryIssue::MissingRequiredTail);
            self.lower_missing_required_tail(owner, outer_scope, &source)?
        };

        self.close_scope_members(binding_scope, lowered_pattern.locals)?;
        Ok((
            HirIfLetExpr::new(
                binding_scope,
                lowered_pattern.owner,
                scrutinee,
                guard,
                then_branch,
                else_branch,
            ),
            recovery,
        ))
    }

    #[allow(
        clippy::too_many_lines,
        reason = "the Match lowering atomically owns scrutinee order plus every distinct arm scope, binding, guard, body, and recovery edge"
    )]
    fn lower_match_expression(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        outer_scope: ScopeId,
        projection: &SyntaxMatchProjection,
    ) -> Result<(HirMatchExpr, Option<HirRecoveryIssue>), HirLowerFailure> {
        if attached.match_arms().len() != projection.arms().len() {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        }

        let scrutinee_child = Self::expression_child(
            attached,
            ExpressionComponentRole::Scrutinee,
            projection.scrutinee(),
        )?;
        let mut recovery = None;
        let scrutinee = self.lower_if_let_operand(
            attached.projection(),
            owner,
            scrutinee_child,
            outer_scope,
            HirExprSourceRole::Scrutinee,
            &mut recovery,
        )?;

        let mut arms = Vec::with_capacity(projection.arms().len());
        for (arm_index, (source_arm, attached_arm)) in projection
            .arms()
            .iter()
            .zip(attached.match_arms())
            .enumerate()
        {
            let arm =
                u32::try_from(arm_index).map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
            let arm_scope = self.allocate_match_arm_scope(attached_arm, owner, outer_scope)?;
            let lowered_pattern = self.lower_attached_pattern_binding(
                attached_arm.pattern(),
                arm_scope,
                HirPatternBindingPolicy::MatchBinding,
            )?;
            if self
                .arenas
                .patterns()
                .resolve_staged(&self.slots, lowered_pattern.owner)?
                .is_poisoned()
            {
                recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                    HirExpressionRecoveryIssue::RecoveredChild {
                        role: HirExprSourceRole::MatchArm {
                            arm,
                            part: HirMatchArmSourcePart::Pattern,
                        },
                    },
                ));
            }

            let guard_role = HirExprSourceRole::MatchArm {
                arm,
                part: HirMatchArmSourcePart::Guard,
            };
            let guard = match (source_arm.guard(), attached_arm.guard()) {
                (None, None) => None,
                (Some(SyntaxExpressionSlot::Authored), Some(attached_guard)) => {
                    let semantic = attached_guard
                        .authored_semantic()
                        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
                        .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
                    let guard = self.lower_attached_expression_inner(&semantic, arm_scope)?;
                    if self.staged_expression_is_poisoned(guard)? {
                        recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                            HirExpressionRecoveryIssue::RecoveredChild { role: guard_role },
                        ));
                    }
                    Some(guard)
                }
                (Some(SyntaxExpressionSlot::Missing), Some(attached_guard)) => {
                    if attached_guard
                        .authored_semantic()
                        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
                        .is_some()
                        || attached_guard.missing().is_none()
                    {
                        return Err(HirInvariantFailure::InvalidArenaCommit.into());
                    }
                    recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                        HirExpressionRecoveryIssue::RecoveredChild { role: guard_role },
                    ));
                    None
                }
                _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
            };

            if !matches!(source_arm.arrow(), SyntaxRequiredTokenState::Present) {
                recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                    HirExpressionRecoveryIssue::RecoveredChild {
                        role: HirExprSourceRole::MatchArm {
                            arm,
                            part: HirMatchArmSourcePart::Arrow,
                        },
                    },
                ));
            }

            let value_role = HirExprSourceRole::MatchArm {
                arm,
                part: HirMatchArmSourcePart::Value,
            };
            let attached_value = attached_arm.value();
            let value = match source_arm.value() {
                SyntaxExpressionSlot::Authored => {
                    let semantic = attached_value
                        .authored_semantic()
                        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
                        .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
                    let value = self.lower_attached_expression_inner(&semantic, arm_scope)?;
                    if self.staged_expression_is_poisoned(value)? {
                        recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                            HirExpressionRecoveryIssue::RecoveredChild { role: value_role },
                        ));
                    }
                    value
                }
                SyntaxExpressionSlot::Missing => {
                    if attached_value
                        .authored_semantic()
                        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
                        .is_some()
                        || attached_value.missing().is_none()
                    {
                        return Err(HirInvariantFailure::InvalidArenaCommit.into());
                    }
                    recovery.get_or_insert(HirRecoveryIssue::MissingRequiredTail);
                    self.lower_missing_required_tail_for_scope(
                        arm_scope,
                        &attached_value.source_span(),
                    )?
                }
            };

            self.close_scope_members(arm_scope, lowered_pattern.locals.clone())?;
            arms.push(
                HirMatchArm::try_new(
                    arm_scope,
                    lowered_pattern.owner,
                    guard,
                    value,
                    lowered_pattern.locals,
                )
                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?,
            );
        }

        match projection.terminator() {
            SyntaxMatchBodyTerminator::Closed => {}
            SyntaxMatchBodyTerminator::MissingBody => {
                recovery.get_or_insert(HirRecoveryIssue::InvalidMatch(
                    HirMatchRecoveryIssue::MissingBody,
                ));
            }
            SyntaxMatchBodyTerminator::RecoveredMissingClose => {
                recovery.get_or_insert(HirRecoveryIssue::InvalidMatch(
                    HirMatchRecoveryIssue::UnclosedBody,
                ));
            }
        }

        let expression = HirMatchExpr::try_new(scrutinee, arms.into_boxed_slice())
            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
        Ok((expression, recovery))
    }

    fn allocate_match_arm_scope(
        &mut self,
        attached: &AttachedMatchArm,
        owner: ExprId,
        parent: ScopeId,
    ) -> Result<ScopeId, HirLowerFailure> {
        let reservation = self.arenas.scopes().reserve_source(
            &mut self.slots,
            attached.id(),
            HirSourceSite::Span(attached.whole_source_span()),
        )?;
        let scope = reservation.id();
        if reservation.is_first_touch() {
            let payload = HirScope::try_new(
                owner.module(),
                HirScopeKind::MatchArm,
                Some(parent),
                HirScopeOwner::Expr(owner),
                Box::new([]),
                Box::new([]),
            )
            .map_err(|_| HirInvariantFailure::InvalidScopeParent)?;
            self.arenas
                .scopes()
                .finalize(&mut self.slots, reservation, payload)?;
            self.append_scope_child(parent, scope)?;
            return Ok(scope);
        }
        let retained = self.arenas.scopes().resolve_staged(&self.slots, scope)?;
        if retained.kind() == HirScopeKind::MatchArm
            && retained.parent() == Some(parent)
            && retained.owner() == &HirScopeOwner::Expr(owner)
        {
            Ok(scope)
        } else {
            Err(HirInvariantFailure::InvalidScopeParent.into())
        }
    }

    fn allocate_expression_scope(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        parent: ScopeId,
        kind: HirScopeKind,
    ) -> Result<ScopeId, HirLowerFailure> {
        let reservation = self.arenas.scopes().reserve_source(
            &mut self.slots,
            attached.id(),
            HirSourceSite::Span(attached.whole_source_span()),
        )?;
        let scope = reservation.id();
        if reservation.is_first_touch() {
            let payload = HirScope::try_new(
                owner.module(),
                kind,
                Some(parent),
                HirScopeOwner::Expr(owner),
                Box::new([]),
                Box::new([]),
            )
            .map_err(|_| HirInvariantFailure::InvalidScopeParent)?;
            self.arenas
                .scopes()
                .finalize(&mut self.slots, reservation, payload)?;
            self.append_scope_child(parent, scope)?;
            return Ok(scope);
        }
        let retained = self.arenas.scopes().resolve_staged(&self.slots, scope)?;
        if retained.kind() == kind
            && retained.parent() == Some(parent)
            && retained.owner() == &HirScopeOwner::Expr(owner)
        {
            Ok(scope)
        } else {
            Err(HirInvariantFailure::InvalidScopeParent.into())
        }
    }

    fn expression_child(
        attached: &AttachedExpressionNode,
        component_role: ExpressionComponentRole,
        expected: arcweft_lang_syntax::expressions::SyntaxExpressionSlot,
    ) -> Result<&AttachedExpressionChild, HirLowerFailure> {
        let child = attached
            .children()
            .iter()
            .find(|child| child.component_role() == component_role)
            .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
        if child.authored().is_some()
            == matches!(
                expected,
                arcweft_lang_syntax::expressions::SyntaxExpressionSlot::Authored
            )
        {
            Ok(child)
        } else {
            Err(HirInvariantFailure::InvalidArenaCommit.into())
        }
    }

    fn lower_if_let_operand(
        &mut self,
        projection: &ExpressionProjection,
        owner: ExprId,
        child: &AttachedExpressionChild,
        scope: ScopeId,
        role: HirExprSourceRole,
        recovery: &mut Option<HirRecoveryIssue>,
    ) -> Result<ExprId, HirLowerFailure> {
        if let Some(semantic) = child
            .authored_semantic()
            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
        {
            let lowered = self.lower_attached_expression_inner(&semantic, scope)?;
            if self.staged_expression_is_poisoned(lowered)? {
                recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                    HirExpressionRecoveryIssue::RecoveredChild { role },
                ));
            }
            Ok(lowered)
        } else {
            let lowered = self.lower_missing_expression(projection, owner, scope, child)?;
            recovery.get_or_insert(HirRecoveryIssue::MissingOperand { role });
            Ok(lowered)
        }
    }

    fn lower_range_children(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
    ) -> Result<LoweredRangeChildren, HirLowerFailure> {
        let ExpressionProjection::Range {
            start: expected_start,
            end: expected_end,
            ..
        } = attached.projection()
        else {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        };
        let mut start = None;
        let mut end = None;
        let mut recovery = None;
        for child in attached.children() {
            let role = expression_component_role(attached.projection(), child.component_role())
                .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
            let lowered = if let Some(semantic) = child
                .authored_semantic()
                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
            {
                let lowered = self.lower_attached_expression_inner(&semantic, scope)?;
                if self.staged_expression_is_poisoned(lowered)? {
                    recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                        HirExpressionRecoveryIssue::RecoveredChild { role },
                    ));
                }
                lowered
            } else {
                let lowered =
                    self.lower_missing_expression(attached.projection(), owner, scope, child)?;
                recovery.get_or_insert(HirRecoveryIssue::MissingOperand { role });
                lowered
            };
            let slot = match child.component_role() {
                ExpressionComponentRole::RangeStart => &mut start,
                ExpressionComponentRole::RangeEnd => &mut end,
                _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
            };
            if slot.replace(lowered).is_some() {
                return Err(HirInvariantFailure::InvalidArenaCommit.into());
            }
        }
        if start.is_some() != expected_start.is_some() || end.is_some() != expected_end.is_some() {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        }
        Ok((start, end, recovery))
    }

    #[allow(
        clippy::too_many_lines,
        reason = "record-field lowering is one closed source-order schema that jointly owns names, values, shorthand lookup, and recovery precedence"
    )]
    fn lower_record_fields(
        &mut self,
        attached: &AttachedExpressionNode,
        owner: ExprId,
        scope: ScopeId,
        source_fields: &[SyntaxRecordField],
    ) -> Result<(Box<[HirRecordField]>, Option<HirRecoveryIssue>), HirLowerFailure> {
        let mut fields = Vec::with_capacity(source_fields.len());
        let mut names = BTreeSet::new();
        let mut recovery = None;
        for (field, source) in source_fields.iter().enumerate() {
            let field =
                u32::try_from(field).map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
            match source {
                SyntaxRecordField::Explicit {
                    name: source_name,
                    value,
                } => {
                    let Some(child) = attached.children().iter().find(|child| {
                        child.component_role() == ExpressionComponentRole::RecordField {
                            field,
                            part:
                                arcweft_lang_syntax::expressions::ExpressionRecordFieldPart::Value,
                        }
                    }) else {
                        return Err(HirInvariantFailure::InvalidArenaCommit.into());
                    };
                    let field_name = match source_name {
                        Ok(source_name) => name(source_name)?,
                        Err(issue) => {
                            require_attempted_name_limit(issue)?;
                            recovery
                                .get_or_insert(HirRecoveryIssue::InvalidName(name_issue(issue)));
                            fields.push(HirRecordField::invalid(HirRecordFieldIssue::MissingName));
                            continue;
                        }
                    };
                    if !names.insert(field_name.clone()) {
                        recovery.get_or_insert(HirRecoveryIssue::InvalidName(
                            crate::leaf::HirNameInvariantError::InvalidIdentifier,
                        ));
                        fields.push(HirRecordField::invalid(HirRecordFieldIssue::DuplicateName));
                        continue;
                    }
                    match value {
                        arcweft_lang_syntax::expressions::SyntaxExpressionSlot::Authored => {
                            let semantic = child
                                .authored_semantic()
                                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?
                                .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
                            let value = self.lower_attached_expression_inner(&semantic, scope)?;
                            if self.staged_expression_is_poisoned(value)? {
                                let role = HirExprSourceRole::RecordField {
                                    field,
                                    part: crate::source_index::HirRecordFieldSourcePart::Value,
                                };
                                recovery.get_or_insert(HirRecoveryIssue::InvalidExpression(
                                    HirExpressionRecoveryIssue::RecoveredChild { role },
                                ));
                            }
                            fields.push(HirRecordField::explicit(field_name, value));
                        }
                        arcweft_lang_syntax::expressions::SyntaxExpressionSlot::Missing => {
                            let role = HirExprSourceRole::RecordField {
                                field,
                                part: crate::source_index::HirRecordFieldSourcePart::Value,
                            };
                            self.lower_missing_expression(
                                attached.projection(),
                                owner,
                                scope,
                                child,
                            )?;
                            recovery.get_or_insert(HirRecoveryIssue::MissingOperand { role });
                            fields.push(HirRecordField::invalid(HirRecordFieldIssue::MissingValue));
                        }
                    }
                }
                SyntaxRecordField::Shorthand { name: source_name } => {
                    let field_name = match source_name {
                        Ok(source_name) => name(source_name)?,
                        Err(issue) => {
                            require_attempted_name_limit(issue)?;
                            recovery
                                .get_or_insert(HirRecoveryIssue::InvalidName(name_issue(issue)));
                            fields.push(HirRecordField::invalid(HirRecordFieldIssue::MissingName));
                            continue;
                        }
                    };
                    if !names.insert(field_name.clone()) {
                        recovery.get_or_insert(HirRecoveryIssue::InvalidName(
                            crate::leaf::HirNameInvariantError::InvalidIdentifier,
                        ));
                        fields.push(HirRecordField::invalid(HirRecordFieldIssue::DuplicateName));
                        continue;
                    }
                    let first_use = attached
                        .component(ExpressionComponentRole::RecordField {
                            field,
                            part: arcweft_lang_syntax::expressions::ExpressionRecordFieldPart::Name,
                        })
                        .ok_or(HirInvariantFailure::InvalidSourceSpan)?;
                    let Some(local) =
                        self.visible_local(scope, &field_name, first_use.range().start())?
                    else {
                        fields.push(HirRecordField::UnresolvedShorthand { name: field_name });
                        continue;
                    };
                    self.record_local_capture(
                        crate::scope::HirCaptureUseSite::RecordShorthand { owner, field },
                        scope,
                        local,
                        first_use,
                        CaptureAccess::Read,
                    )?;
                    fields.push(HirRecordField::shorthand(field_name, local));
                }
            }
        }
        Ok((fields.into_boxed_slice(), recovery))
    }

    pub(super) fn staged_expression_is_poisoned(
        &mut self,
        owner: ExprId,
    ) -> Result<bool, HirLowerFailure> {
        self.arenas
            .expressions()
            .resolve_staged(&self.slots, owner)
            .map(HirExpr::is_poisoned)
            .map_err(HirLowerFailure::from)
    }

    /// Lowers a parser-owned missing expression that is itself the semantic
    /// value owner, rather than a synthetic child of another expression.
    pub(super) fn lower_source_missing_expression(
        &mut self,
        attached: &AstNode<MissingExpressionKind>,
        scope: ScopeId,
    ) -> Result<ExprId, HirLowerFailure> {
        if attached.syntax().snapshot_id() != self.request.source().snapshot_id() {
            return Err(HirLowerFailure::StaleSource {
                current: self.request.source().snapshot_id().clone(),
                supplied: attached.syntax().snapshot_id().clone(),
            });
        }
        let span = attached.source_span();
        if span.source() != self.request.source().document().identity() {
            return Err(HirLowerFailure::SourceIdentityMismatch {
                expected: self.request.source().document().identity().clone(),
                actual: span.source().clone(),
            });
        }
        if !HirTypeResolver::scope_is_live(self, scope) {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        }
        let site = HirSourceSite::from_attached_span(self.request.source().document(), &span)
            .map_err(|_| HirInvariantFailure::InvalidSourceSpan)?;
        if !matches!(site, HirSourceSite::Insertion(_)) {
            return Err(HirInvariantFailure::InvalidSourceSpan.into());
        }
        let reservation = self.arenas.expressions().reserve_source(
            &mut self.slots,
            attached.id(),
            site.clone(),
        )?;
        let owner = reservation.id();
        if !reservation.is_first_touch() {
            return self.validate_reused_expression(owner, scope);
        }
        let payload = HirExpr::try_new(
            scope,
            HirExprKind::Error(HirExprError::new(
                HirGenericExprIssue::TransactionalChildFailure,
            )),
            HirPoisonState::Poisoned(HirRecoveryIssue::MissingOperand {
                role: HirExprSourceRole::Whole,
            }),
        )
        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
        self.source_components.stage_attached_missing_expression(
            self.request.source(),
            owner,
            attached,
            &payload,
        )?;
        self.stage_recovery_diagnostic(HirRecoveryDiagnostic::new(
            SyntheticOwner::Expr(owner),
            HirRecoveryPrimary::query(HirSourceQuery::Expr {
                owner,
                role: HirExprSourceRole::Whole,
            }),
            site,
        ));
        self.arenas
            .expressions()
            .finalize(&mut self.slots, reservation, payload)
            .map_err(HirLowerFailure::from)
    }

    pub(super) fn lower_missing_owned_expression(
        &mut self,
        parent: SyntheticOwner,
        scope: ScopeId,
        site: HirSourceSite,
        ordinal: u32,
        role: HirExprSourceRole,
    ) -> Result<ExprId, HirLowerFailure> {
        if !matches!(site, HirSourceSite::Insertion(_)) {
            return Err(HirInvariantFailure::InvalidSourceSpan.into());
        }
        let key = SyntheticKey::try_new(parent, SyntheticRole::RecoveryOperand, ordinal)
            .map_err(|_| HirInvariantFailure::InvalidSlotCommit)?;
        let reservation =
            self.arenas
                .expressions()
                .reserve_synthetic(&mut self.slots, key, site.clone())?;
        let expression = reservation.id();
        if !reservation.is_first_touch() {
            return self.validate_reused_expression(expression, scope);
        }
        let payload = HirExpr::try_new(
            scope,
            HirExprKind::Error(HirExprError::new(
                HirGenericExprIssue::TransactionalChildFailure,
            )),
            HirPoisonState::Poisoned(HirRecoveryIssue::MissingOperand { role }),
        )
        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
        self.stage_recovery_diagnostic(HirRecoveryDiagnostic::new(
            SyntheticOwner::Expr(expression),
            HirRecoveryPrimary::owner_whole(SyntheticOwner::Expr(expression)),
            site,
        ));
        self.arenas
            .expressions()
            .finalize(&mut self.slots, reservation, payload)
            .map_err(HirLowerFailure::from)
    }

    fn lower_missing_expression(
        &mut self,
        projection: &ExpressionProjection,
        parent: ExprId,
        scope: ScopeId,
        child: &AttachedExpressionChild,
    ) -> Result<ExprId, HirLowerFailure> {
        if child.missing().is_none() {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        }
        let site = HirSourceSite::from_attached_span(
            self.request.source().document(),
            &child.source_span(),
        )
        .map_err(|_| HirInvariantFailure::InvalidSourceSpan)?;
        if !matches!(site, HirSourceSite::Insertion(_)) {
            return Err(HirInvariantFailure::InvalidSourceSpan.into());
        }
        let role = expression_component_role(projection, child.component_role())
            .ok_or(HirInvariantFailure::InvalidArenaCommit)?;
        self.lower_missing_owned_expression(
            SyntheticOwner::Expr(parent),
            scope,
            site,
            child.ordinal(),
            role,
        )
    }
}

fn require_match_arm_scope_limit(arm_count: usize) -> Result<(), HirLowerFailure> {
    require_limit(HirLimit::Scopes, arm_count)
}

fn recovery_diagnostic_primary(
    document: &arcweft_source::SourceDocument,
    attached: &AttachedExpressionNode,
    state: &HirPoisonState,
    whole: arcweft_source::SourceSpan,
) -> Result<(HirExprSourceRole, HirSourceSite), HirLowerFailure> {
    let role = match attached.projection() {
        // Attached content-call recovery is owned by the target call. The
        // generic recovery channel is used when a recognized language call
        // has an invalid or missing discriminator, and E33 has no standalone
        // `Recovery` component to anchor that diagnostic.
        ExpressionProjection::AttachedContentApplication(_)
            if matches!(
                state,
                HirPoisonState::Poisoned(HirRecoveryIssue::InvalidExpression(
                    HirExpressionRecoveryIssue::Generic(_)
                ))
            ) =>
        {
            HirExprSourceRole::Target
        }
        ExpressionProjection::Select(SyntaxSelectedMember::Missing) => {
            HirExprSourceRole::SelectedMember
        }
        // Choice owns its complete interior source graph through the attached
        // Choice relation rather than generic expression components. Its
        // outer poison therefore anchors at the source-backed Choice owner.
        ExpressionProjection::Choice => HirExprSourceRole::Whole,
        ExpressionProjection::PostfixBracket(SyntaxPostfixBracketProjection::Invalid {
            ..
        }) => HirExprSourceRole::Content,
        _ => match state {
            HirPoisonState::Poisoned(
                HirRecoveryIssue::MissingOperand { role }
                | HirRecoveryIssue::InvalidExpression(HirExpressionRecoveryIssue::RecoveredChild {
                    role,
                }),
            ) => *role,
            HirPoisonState::Poisoned(HirRecoveryIssue::InvalidExpression(
                HirExpressionRecoveryIssue::Generic(_),
            )) => HirExprSourceRole::Recovery,
            _ => HirExprSourceRole::Whole,
        },
    };
    let source = match role {
        HirExprSourceRole::Whole => whole,
        HirExprSourceRole::Recovery => attached
            .component(ExpressionComponentRole::Recovery)
            .ok_or(HirInvariantFailure::InvalidSourceSpan)?,
        HirExprSourceRole::SelectedMember => attached
            .component(ExpressionComponentRole::SelectedMember)
            .ok_or(HirInvariantFailure::InvalidSourceSpan)?,
        HirExprSourceRole::Content => attached
            .component(ExpressionComponentRole::Content)
            .ok_or(HirInvariantFailure::InvalidSourceSpan)?,
        HirExprSourceRole::Plan => attached
            .component(ExpressionComponentRole::Plan)
            .ok_or(HirInvariantFailure::InvalidSourceSpan)?,
        HirExprSourceRole::CloseBracket => attached
            .component(ExpressionComponentRole::CloseBracket)
            .ok_or(HirInvariantFailure::InvalidSourceSpan)?,
        HirExprSourceRole::Statement { ordinal } => attached
            .component(ExpressionComponentRole::Statement { ordinal })
            .ok_or(HirInvariantFailure::InvalidSourceSpan)?,
        HirExprSourceRole::Tail => attached
            .component(ExpressionComponentRole::Tail)
            .ok_or(HirInvariantFailure::InvalidSourceSpan)?,
        HirExprSourceRole::MatchArm { arm, part } => attached
            .match_arms()
            .get(usize::try_from(arm).map_err(|_| HirInvariantFailure::InvalidSourceSpan)?)
            .and_then(|source_arm| {
                source_arm.component(match part {
                    HirMatchArmSourcePart::Whole => SyntaxMatchArmPart::Whole,
                    HirMatchArmSourcePart::Pattern => SyntaxMatchArmPart::Pattern,
                    HirMatchArmSourcePart::Guard => SyntaxMatchArmPart::Guard,
                    HirMatchArmSourcePart::Arrow => SyntaxMatchArmPart::Arrow,
                    HirMatchArmSourcePart::Value => SyntaxMatchArmPart::Value,
                })
            })
            .ok_or(HirInvariantFailure::InvalidSourceSpan)?,
        _ => attached
            .children()
            .iter()
            .find(|child| {
                expression_component_role(attached.projection(), child.component_role())
                    == Some(role)
            })
            .map(AttachedExpressionChild::source_span)
            .ok_or(HirInvariantFailure::InvalidSourceSpan)?,
    };
    let site = HirSourceSite::from_attached_span(document, &source)
        .map_err(|_| HirInvariantFailure::InvalidSourceSpan)?;
    Ok((role, site))
}

const fn binary_operator(operator: SyntaxBinaryOperator) -> HirBinaryOp {
    match operator {
        SyntaxBinaryOperator::Implies => HirBinaryOp::Implies,
        SyntaxBinaryOperator::Or => HirBinaryOp::Or,
        SyntaxBinaryOperator::And => HirBinaryOp::And,
        SyntaxBinaryOperator::In => HirBinaryOp::In,
        SyntaxBinaryOperator::Equal => HirBinaryOp::Equal,
        SyntaxBinaryOperator::NotEqual => HirBinaryOp::NotEqual,
        SyntaxBinaryOperator::GreaterOrEqual => HirBinaryOp::GreaterOrEqual,
        SyntaxBinaryOperator::LessOrEqual => HirBinaryOp::LessOrEqual,
        SyntaxBinaryOperator::Greater => HirBinaryOp::Greater,
        SyntaxBinaryOperator::Less => HirBinaryOp::Less,
        SyntaxBinaryOperator::Merge => HirBinaryOp::Merge,
        SyntaxBinaryOperator::Add => HirBinaryOp::Add,
        SyntaxBinaryOperator::Subtract => HirBinaryOp::Subtract,
        SyntaxBinaryOperator::Multiply => HirBinaryOp::Multiply,
        SyntaxBinaryOperator::Divide => HirBinaryOp::Divide,
        SyntaxBinaryOperator::Remainder => HirBinaryOp::Remainder,
    }
}

const fn borrow_kind(kind: SyntaxBorrowKind) -> HirBorrowKind {
    match kind {
        SyntaxBorrowKind::Shared => HirBorrowKind::Shared,
        SyntaxBorrowKind::Mutable => HirBorrowKind::Mutable,
    }
}

fn project_numeric_sequence(
    sequence: &SyntaxNumericSequence,
) -> Result<HirNumericSequence, HirLowerFailure> {
    let elements = sequence
        .elements()
        .iter()
        .map(|element| match integer_literal(element.integer())? {
            HirIntegerLiteral::Value {
                magnitude, radix, ..
            } => Ok(HirNumericSequenceElement::new(magnitude, radix)),
            HirIntegerLiteral::Invalid(_) => Err(HirInvariantFailure::InvalidArenaCommit.into()),
        })
        .collect::<Result<Vec<_>, HirLowerFailure>>()?
        .into_boxed_slice();
    let recovery = match sequence.recovery() {
        SyntaxNumericSequenceRecovery::Complete => HirNumericSequenceRecovery::Complete,
        SyntaxNumericSequenceRecovery::MissingFinalElement { ordinal } => {
            HirNumericSequenceRecovery::MissingFinalElement { ordinal: *ordinal }
        }
        SyntaxNumericSequenceRecovery::InvalidElement { ordinal, issue, .. } => {
            HirNumericSequenceRecovery::InvalidElement {
                ordinal: *ordinal,
                issue: integer_issue(issue),
            }
        }
        SyntaxNumericSequenceRecovery::ConflictingSuffix {
            ordinal,
            first,
            conflicting,
        } => HirNumericSequenceRecovery::ConflictingSuffix {
            ordinal: *ordinal,
            first: integer_suffix(*first),
            conflicting: integer_suffix(*conflicting),
        },
    };
    HirNumericSequence::try_new(
        elements,
        sequence.common_suffix().map(integer_suffix),
        recovery,
    )
    .map_err(|_| HirInvariantFailure::InvalidArenaCommit.into())
}

fn project_lifetime_path(
    value: &SyntaxLifetimeRegistryPath,
) -> Result<HirLifetimePathValue, HirLowerFailure> {
    require_limit(HirLimit::RegistrySegments, value.segments().len())?;
    let segment_count = u32::try_from(value.segments().len())
        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;

    let (scope, scope_present, mut recovery, mut semantic_bytes) = match value.scope() {
        Ok(scope) => {
            let bytes = match scope {
                LifetimeScopeKind::Named(name) => name.as_str().len(),
                _ => 0,
            };
            require_limit(HirLimit::NameBytes, bytes)?;
            (Some(scope), true, None, bytes)
        }
        Err(issue) => {
            require_attempted_name_limit(issue)?;
            let bytes = attempted_name_bytes(issue);
            let (present, issue) = match issue {
                SyntaxNameIssue::Missing => (false, HirLifetimeRegistryIssue::MissingScope),
                SyntaxNameIssue::InvalidStart { .. }
                | SyntaxNameIssue::InvalidContinuation { .. } => {
                    (true, HirLifetimeRegistryIssue::InvalidNamedScope)
                }
            };
            (None, present, Some(issue), bytes)
        }
    };

    for (position, segment) in value.segments().iter().enumerate() {
        let bytes = match segment {
            Ok(name) => name.as_str().len(),
            Err(issue) => attempted_name_bytes(issue),
        };
        require_limit(HirLimit::NameBytes, bytes)?;
        semantic_bytes = semantic_bytes
            .checked_add(bytes)
            .ok_or_else(|| limit_overflow(HirLimit::RegistrySemanticBytes))?;
        if segment.is_err() && recovery.is_none() {
            recovery = Some(HirLifetimeRegistryIssue::InvalidKeySegment {
                ordinal: u32::try_from(position)
                    .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?,
            });
        }
    }
    require_limit(HirLimit::RegistrySemanticBytes, semantic_bytes)?;

    if let Some(issue) = recovery {
        return Ok(HirLifetimePathValue::Recovered(
            HirLifetimePathRecovery::new(scope_present, segment_count, value.is_optional(), issue),
        ));
    }
    // Admit the complete path budget before copying any owned key data.
    let segments = value
        .segments()
        .iter()
        .map(|segment| {
            let segment = segment
                .as_ref()
                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
            DeclarationName::try_new(segment.as_str())
                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)
        })
        .collect::<Result<Box<[_]>, _>>()?;
    let scope = scope
        .ok_or(HirInvariantFailure::InvalidArenaCommit)?
        .clone();
    Ok(HirLifetimePathValue::Resolved(
        HirLifetimeRegistryPath::new(
            LifetimeRegistryKey::new(scope, segments),
            value.is_optional(),
        ),
    ))
}

fn limit_overflow(limit: HirLimit) -> HirLowerFailure {
    HirLimitError::with_maximum(limit, usize::MAX, limit.maximum()).into()
}

#[cfg(test)]
#[path = "expression_lowering/tests.rs"]
mod tests;
