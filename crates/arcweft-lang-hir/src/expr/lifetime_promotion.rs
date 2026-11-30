//! Source operands of receiver-based lifetime promotion.

use arcweft_id::{DeclarationIdentityFamily, LifetimeScopeKind};
use thiserror::Error;

use super::{
    HirCallArgument, HirCallArgumentListTerminator, HirCallCallee, HirCallInvocation,
    HirCallInvocationForm, HirCallTypeApplication, HirCallValue, HirExprKind,
    HirRequiredTokenState, HirSelectedMember,
};
use crate::{identity::ExprId, leaf::HirIdRef, module::HirModule};

/// Exact receiver and static operands of an authored lifetime promotion.
/// Semantic checking resolves the target selector and proof reference against
/// the enclosing execution context and registered proof declarations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HirLifetimePromotion {
    receiver: ExprId,
    target_source: ExprId,
    target: LifetimeScopeKind,
    authorization: HirLifetimePromotionAuthorization,
}

/// The exact predicate operands in `value.outlives('scope)`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HirLifetimeOutlives {
    receiver: ExprId,
    target_source: ExprId,
    target: LifetimeScopeKind,
}

impl HirLifetimeOutlives {
    pub const fn receiver(&self) -> ExprId {
        self.receiver
    }

    pub const fn target_source(&self) -> ExprId {
        self.target_source
    }

    pub const fn target(&self) -> &LifetimeScopeKind {
        &self.target
    }
}

/// The authored authorization request, before semantic checking.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HirLifetimePromotionAuthorization {
    Safe { proof: Option<(ExprId, HirIdRef)> },
    Audited,
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum HirLifetimePromotionError {
    #[error("lifetime promotion operand {operand:?} is outside this HIR module")]
    UnresolvedOperand { operand: ExprId },
    #[error(
        "lifetime promotion requires one positional scope and, for promote, an optional named proof"
    )]
    InvalidArguments,
    #[error("lifetime promotion requires a bare, nonoptional scope selector")]
    InvalidTarget { operand: ExprId },
    #[error("lifetime promotion requires a proof declaration reference")]
    InvalidProof { operand: ExprId },
}

impl HirCallInvocation {
    fn lifetime_receiver_member<'a>(
        &'a self,
        module: &'a HirModule,
    ) -> Result<Option<(ExprId, &'a str)>, HirLifetimePromotionError> {
        match self.callee() {
            HirCallCallee::UnresolvedDot {
                value_receiver,
                member,
                ..
            } => Ok(member
                .resolved()
                .map(|name| (*value_receiver, name.as_str()))),
            HirCallCallee::Value { value } => {
                let expression = module.resolve_expr(*value).map_err(|_| {
                    HirLifetimePromotionError::UnresolvedOperand { operand: *value }
                })?;
                let HirExprKind::Select(select) = expression.kind() else {
                    return Ok(None);
                };
                let HirSelectedMember::Name(member) = select.member() else {
                    return Ok(None);
                };
                Ok(Some((select.target(), member.as_str())))
            }
            HirCallCallee::Associated { .. } => Ok(None),
        }
    }

    fn lifetime_scope_argument(
        &self,
        module: &HirModule,
    ) -> Result<Option<(ExprId, LifetimeScopeKind)>, HirLifetimePromotionError> {
        let Some(argument) = self.arguments().first() else {
            return Ok(None);
        };
        let first = module.resolve_expr(argument.value()).map_err(|_| {
            HirLifetimePromotionError::UnresolvedOperand {
                operand: argument.value(),
            }
        })?;
        let HirExprKind::LifetimePath(path) = first.kind() else {
            // Only the static-scope grammar reserves the receiver spelling.
            // Ordinary project methods can use the same name with values.
            return Ok(None);
        };
        if self.form() != HirCallInvocationForm::Parenthesized
            || self.terminator() != HirCallArgumentListTerminator::Closed
            || self.explicit_type_application() != &HirCallTypeApplication::Absent
        {
            return Err(HirLifetimePromotionError::InvalidArguments);
        }
        let HirCallArgument::Positional {
            value: HirCallValue::Present {
                value: target_source,
            },
        } = argument
        else {
            return Err(HirLifetimePromotionError::InvalidArguments);
        };
        let target = path.as_resolved().and_then(|path| path.scope_selector());
        let target = target.ok_or(HirLifetimePromotionError::InvalidTarget {
            operand: *target_source,
        })?;
        Ok(Some((*target_source, target.clone())))
    }

    /// Projects the receiver grammar from the typed HIR operands.
    pub fn lifetime_promotion(
        &self,
        module: &HirModule,
    ) -> Result<Option<HirLifetimePromotion>, HirLifetimePromotionError> {
        let Some((receiver, member)) = self.lifetime_receiver_member(module)? else {
            return Ok(None);
        };
        let audited = match member {
            "promote" => false,
            "promote_unchecked" => true,
            _ => return Ok(None),
        };
        let Some((target_source, target)) = self.lifetime_scope_argument(module)? else {
            return Ok(None);
        };
        let remaining = &self.arguments()[1..];
        let authorization = match (audited, remaining) {
            (true, []) => HirLifetimePromotionAuthorization::Audited,
            (false, []) => HirLifetimePromotionAuthorization::Safe { proof: None },
            (
                false,
                [
                    HirCallArgument::Named {
                        name,
                        equals: HirRequiredTokenState::Present,
                        value: HirCallValue::Present { value },
                    },
                ],
            ) if name.resolved().is_some_and(|name| name.as_str() == "proof") => {
                let expression = module.resolve_expr(*value).map_err(|_| {
                    HirLifetimePromotionError::UnresolvedOperand { operand: *value }
                })?;
                let proof = match expression.kind() {
                    HirExprKind::EntityReference(reference) => {
                        reference.as_resolved().filter(|reference| {
                            reference
                                .declaration_public_id(DeclarationIdentityFamily::Proof)
                                .is_some()
                        })
                    }
                    _ => None,
                };
                let proof =
                    proof.ok_or(HirLifetimePromotionError::InvalidProof { operand: *value })?;
                HirLifetimePromotionAuthorization::Safe {
                    proof: Some((*value, proof.clone())),
                }
            }
            _ => return Err(HirLifetimePromotionError::InvalidArguments),
        };
        Ok(Some(HirLifetimePromotion {
            receiver,
            target_source,
            target,
            authorization,
        }))
    }

    /// Projects the typed lifetime postcondition operands, if authored.
    pub fn lifetime_outlives(
        &self,
        module: &HirModule,
    ) -> Result<Option<HirLifetimeOutlives>, HirLifetimePromotionError> {
        let Some((receiver, "outlives")) = self.lifetime_receiver_member(module)? else {
            return Ok(None);
        };
        let (target_source, target) = match self.lifetime_scope_argument(module) {
            Ok(Some(target)) => target,
            Ok(None) | Err(HirLifetimePromotionError::InvalidTarget { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        if self.arguments().len() != 1 {
            return Err(HirLifetimePromotionError::InvalidArguments);
        }
        Ok(Some(HirLifetimeOutlives {
            receiver,
            target_source,
            target,
        }))
    }
}

impl HirLifetimePromotion {
    pub const fn receiver(&self) -> ExprId {
        self.receiver
    }

    pub const fn target_source(&self) -> ExprId {
        self.target_source
    }

    pub const fn target(&self) -> &LifetimeScopeKind {
        &self.target
    }

    pub const fn authorization(&self) -> &HirLifetimePromotionAuthorization {
        &self.authorization
    }
}
