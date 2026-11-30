//! Source-backed operands of a checked lifetime promotion request.

use arcweft_id::{LifetimeScopeKind, UnsafeAuditId};
use arcweft_lang_hir::{
    expr::HirExprKind,
    identity::{ExprId, ItemId, LocalId, StmtId},
    item::{HirItemKind, HirParameterKind},
    module::HirModule,
    pattern::HirPatternKind,
    project::{
        HirDeclarationBodyRootRole, HirProjectEvaluationTopology, HirSemanticPathOwnerId,
        HirSemanticPathStep,
    },
    symbol::CallableDeclarationKey,
};
use arcweft_source::{Diagnostic, DiagnosticLabel, SourceSpan};

use super::{
    super::{FinalSemanticAnalysis, FinalSemanticAnalysisError},
    CheckedExpressionResolution, CheckedStatementPayload, CheckedUnsafeAudit,
    LifetimeLexicalActivation,
};

/// The checked relation between an exact proof parameter and a static destination.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedLifetimeOutlives {
    pub(in crate::final_analysis) proof: ItemId,
    pub(in crate::final_analysis) parameter: LocalId,
    pub(in crate::final_analysis) receiver: ExprId,
    pub(in crate::final_analysis) target: LifetimeScopeKind,
}

impl CheckedLifetimeOutlives {
    pub const fn proof(&self) -> ItemId {
        self.proof
    }
    pub const fn parameter(&self) -> LocalId {
        self.parameter
    }
    pub const fn receiver(&self) -> ExprId {
        self.receiver
    }
    pub const fn target(&self) -> &LifetimeScopeKind {
        &self.target
    }

    pub(in crate::final_analysis) fn matches_postcondition(
        &self,
        module: &HirModule,
        owner: ExprId,
    ) -> bool {
        let Ok(item) = module.resolve_item(self.proof) else {
            return false;
        };
        let HirItemKind::Proof(proof) = item.kind() else {
            return false;
        };
        let Ok(expression) = module.resolve_expr(owner) else {
            return false;
        };
        let HirExprKind::Call(call) = expression.kind() else {
            return false;
        };
        proof.ensures_scope() == expression.scope()
            && proof.ensures().contains(&owner)
            && proof.parameters().iter().any(|parameter| {
                parameter.kind() == HirParameterKind::Fixed
                    && parameter.locals() == [self.parameter]
                    && module
                        .resolve_pattern(parameter.pattern())
                        .is_ok_and(|pattern| {
                            matches!(
                                pattern.kind(),
                                HirPatternKind::Binding(_) | HirPatternKind::TypedBinding { .. }
                            )
                        })
            })
            && call.lifetime_outlives(module).is_ok_and(|relation| {
                relation.is_some_and(|relation| {
                    relation.receiver() == self.receiver && relation.target() == &self.target
                })
            })
    }
}

/// A request with checked operands, a reached activation, and the applicable
/// receiver storage checks. Execution requires separate transfer evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedLifetimePromotion {
    pub(in crate::final_analysis) source: SourceSpan,
    pub(in crate::final_analysis) receiver: ExprId,
    pub(in crate::final_analysis) receiver_source: SourceSpan,
    pub(in crate::final_analysis) target: LifetimeScopeKind,
    pub(in crate::final_analysis) target_source: SourceSpan,
    pub(in crate::final_analysis) authorization: CheckedLifetimePromotionAuthorization,
    pub(in crate::final_analysis) owns_callable_storage: bool,
}

/// The authored authorization attached to the checked request. Resolving a
/// proof declaration records its identity without discharging the proof.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheckedLifetimePromotionAuthorization {
    WithoutProof,
    Proof {
        declaration: CallableDeclarationKey,
        reference: SourceSpan,
        declaration_source: SourceSpan,
    },
    Audit {
        owner: StmtId,
        id: UnsafeAuditId,
        declaration_source: SourceSpan,
    },
}

impl FinalSemanticAnalysis {
    /// Looks up the innermost audit in the original checked expression generation.
    pub fn promotion_audit(&self, owner: ExprId) -> Option<&CheckedUnsafeAudit> {
        let CheckedExpressionResolution::LifetimePromotion(request) =
            self.expression(owner)?.resolution()
        else {
            return None;
        };
        let CheckedLifetimePromotionAuthorization::Audit {
            owner: audit_owner,
            id,
            ..
        } = request.authorization()
        else {
            return None;
        };
        let CheckedStatementPayload::UnsafeAudit(audit) = self.statement(*audit_owner)?.payload()
        else {
            return None;
        };
        (audit.id() == id).then_some(audit)
    }
}

impl CheckedLifetimePromotion {
    pub(in crate::final_analysis) fn target_is_reached(
        topology: &HirProjectEvaluationTopology,
        owner: ExprId,
        target: &LifetimeScopeKind,
    ) -> Result<bool, FinalSemanticAnalysisError> {
        if !Self::replay_safe_target(target) {
            return Ok(
                LifetimeLexicalActivation::for_expression(topology, owner, target)?.is_some(),
            );
        }
        // Executable bodies run in the owning program's session. A proof,
        // declaration constant or compile-time operand supplies no such owner.
        let location = topology
            .semantic_path(HirSemanticPathOwnerId::Expression(owner))
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        Ok(location.is_some_and(|location| {
            matches!(
                location.path().steps().first(),
                Some(HirSemanticPathStep::DeclarationBody(
                    HirDeclarationBodyRootRole::FlowBody
                        | HirDeclarationBodyRootRole::FunctionBody
                        | HirDeclarationBodyRootRole::ImplFunctionBody
                ))
            )
        }))
    }

    const fn replay_safe_target(target: &LifetimeScopeKind) -> bool {
        matches!(
            target,
            LifetimeScopeKind::Session | LifetimeScopeKind::Global | LifetimeScopeKind::Persistent
        )
    }

    /// Destinations whose values also require the replay serialization contract.
    pub const fn requires_replay_safe_value(&self) -> bool {
        Self::replay_safe_target(&self.target)
    }

    /// This exact receiver has callable storage whose captures were resolved
    /// through the original call, construction, and binding graph.
    pub const fn owns_callable_storage(&self) -> bool {
        self.owns_callable_storage
    }

    pub const fn source(&self) -> &SourceSpan {
        &self.source
    }

    pub const fn receiver(&self) -> ExprId {
        self.receiver
    }

    pub const fn target(&self) -> &LifetimeScopeKind {
        &self.target
    }

    pub const fn authorization(&self) -> &CheckedLifetimePromotionAuthorization {
        &self.authorization
    }

    pub fn annotate_diagnostic(&self, diagnostic: Diagnostic) -> Diagnostic {
        let diagnostic = diagnostic
            .with_label(DiagnosticLabel::secondary(
                self.receiver_source.clone(),
                Some("promotion receiver".to_owned()),
            ))
            .with_label(DiagnosticLabel::secondary(
                self.target_source.clone(),
                Some(format!("reached '{}' activation", self.target.as_str())),
            ));
        match &self.authorization {
            CheckedLifetimePromotionAuthorization::WithoutProof => diagnostic,
            CheckedLifetimePromotionAuthorization::Proof {
                declaration,
                reference,
                declaration_source,
            } => diagnostic
                .with_label(DiagnosticLabel::secondary(
                    reference.clone(),
                    Some("authored proof reference".to_owned()),
                ))
                .with_label(DiagnosticLabel::secondary(
                    declaration_source.clone(),
                    Some(format!(
                        "resolved proof declaration '{}'",
                        declaration.qualified_name()
                    )),
                )),
            CheckedLifetimePromotionAuthorization::Audit {
                id,
                declaration_source,
                ..
            } => diagnostic.with_label(DiagnosticLabel::secondary(
                declaration_source.clone(),
                Some(format!("enclosing '{}' audit", id.as_public_id().as_str())),
            )),
        }
    }
}
