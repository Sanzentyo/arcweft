//! Checked source operands for the lifetime registry.

use arcweft_core::effect::{RuntimeRegistryDropTarget, RuntimeRegistryReadKind};
use arcweft_id::{LifetimeRegistryKey, LifetimeScopeKind};
use std::sync::Arc;

use arcweft_lang_hir::{
    body_edges::HirBodyChildRole,
    expr::{
        HirExprKind, HirExpressionChildRole, HirExpressionOwnedBodyRole, HirLinePlanStatementRole,
        HirNestedExpressionPathSegment,
    },
    identity::{ExprId, StmtId},
    leaf::HirLifetimeRegistryPath,
    module::HirModule,
    project::{
        HirDeclarationBodyRootRole, HirProjectEvaluationTopology, HirSemanticPathLocation,
        HirSemanticPathOwnerId, HirSemanticPathStep,
    },
    stmt::{HirStatementBodyRole, HirStmtKind},
    symbol::{CallableDeclarationKey, CallableDeclarationOwner},
};

use super::super::FinalSemanticAnalysisError;
use crate::{effects::EffectId, types::TypeKind};

pub(in crate::final_analysis) fn is_same_stack_registry_callable(
    declaration: &CallableDeclarationKey,
) -> bool {
    matches!(
        declaration.owner(),
        CallableDeclarationOwner::Function
            | CallableDeclarationOwner::InherentMethod
            | CallableDeclarationOwner::TraitImplementation
    )
}

/// Root-relative lifetime activation reached by an authored operation.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::final_analysis) enum LifetimeLexicalActivation<'a> {
    Flow,
    Line(&'a [HirSemanticPathStep]),
}

impl<'a> LifetimeLexicalActivation<'a> {
    pub(in crate::final_analysis) fn for_expression(
        topology: &'a HirProjectEvaluationTopology,
        owner: ExprId,
        scope: &LifetimeScopeKind,
    ) -> Result<Option<(HirSemanticPathLocation<'a>, Self)>, FinalSemanticAnalysisError> {
        let location = topology
            .semantic_path(HirSemanticPathOwnerId::Expression(owner))
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        Ok(location.and_then(|location| {
            Self::at(location.path().steps(), scope).map(|activation| (location, activation))
        }))
    }

    pub(in crate::final_analysis) fn at(
        steps: &'a [HirSemanticPathStep],
        scope: &LifetimeScopeKind,
    ) -> Option<Self> {
        let flow = matches!(
            steps.first(),
            Some(HirSemanticPathStep::DeclarationBody(
                HirDeclarationBodyRootRole::FlowBody
            ))
        );
        Self::at_with_flow(steps, scope, flow)
    }

    pub(in crate::final_analysis) fn in_same_stack_body(steps: &'a [HirSemanticPathStep]) -> bool {
        matches!(
            steps.first(),
            Some(HirSemanticPathStep::DeclarationBody(
                HirDeclarationBodyRootRole::FunctionBody
                    | HirDeclarationBodyRootRole::ImplFunctionBody
            ))
        ) && Self::at_with_flow(steps, &LifetimeScopeKind::Flow, true) == Some(Self::Flow)
    }

    fn at_with_flow(
        steps: &'a [HirSemanticPathStep],
        scope: &LifetimeScopeKind,
        mut flow: bool,
    ) -> Option<Self> {
        let mut line = None;
        // ThreadItems also occur in Flow control bodies and Await observers.
        // Those bodies execute in the current activation.
        for (index, step) in steps.iter().enumerate().skip(2) {
            match (&steps[index - 1], step) {
                (
                    _,
                    HirSemanticPathStep::ExpressionOwned(
                        HirExpressionOwnedBodyRole::DialogueLinePlanStatement { .. },
                    ),
                ) => line = Some(Self::Line(&steps[..index])),
                (
                    HirSemanticPathStep::StatementBody(role),
                    HirSemanticPathStep::Body(HirBodyChildRole::ThreadItem { .. }),
                ) if *role != HirStatementBodyRole::CancelRule || line.is_some() => {}
                (
                    HirSemanticPathStep::ExpressionOwned(
                        HirExpressionOwnedBodyRole::AwaitBranchBody { .. },
                    ),
                    HirSemanticPathStep::Body(HirBodyChildRole::ThreadItem { .. }),
                ) => {}
                (
                    _,
                    HirSemanticPathStep::Body(HirBodyChildRole::ThreadItem { .. })
                    | HirSemanticPathStep::Expression(HirExpressionChildRole::ClosureBody),
                ) => {
                    flow = false;
                    line = None;
                }
                _ => {}
            }
        }
        match scope {
            LifetimeScopeKind::Flow if flow => Some(Self::Flow),
            LifetimeScopeKind::Line => line,
            _ => None,
        }
    }
}

/// Structural position of a checked registry write. Ordered bodies supply
/// precedence within their own sequence. Scheduled line items are separate
/// from the line's eager initialization sequence.
#[derive(Clone, Copy)]
pub(in crate::final_analysis) struct RegistryWritePosition<'a>(&'a [HirSemanticPathStep]);

impl<'a> RegistryWritePosition<'a> {
    pub(in crate::final_analysis) const fn new(path: &'a [HirSemanticPathStep]) -> Self {
        Self(path)
    }

    pub(in crate::final_analysis) const fn steps(self) -> &'a [HirSemanticPathStep] {
        self.0
    }

    /// A terminal application completes before the enclosing ordered
    /// statement can proceed to its next sibling. The ownership graph later
    /// checks whether the application executes along every reaching path.
    pub(in crate::final_analysis) fn for_application(
        path: &'a [HirSemanticPathStep],
    ) -> Option<Self> {
        let statement = path.iter().rposition(|step| {
            matches!(
                step,
                HirSemanticPathStep::Body(
                    HirBodyChildRole::Statement { .. } | HirBodyChildRole::ThreadItem { .. }
                )
            ) || eager_line_statement_position(step).is_some()
        })?;
        Some(Self(&path[..=statement]))
    }

    pub(in crate::final_analysis) fn precedes(self, other: &[HirSemanticPathStep]) -> bool {
        let Some((write, parent)) = self.0.split_last() else {
            return false;
        };
        let Some(other) = other.strip_prefix(parent).and_then(|rest| rest.first()) else {
            return false;
        };
        match (write, other) {
            (
                HirSemanticPathStep::Body(HirBodyChildRole::Statement { ordinal: left }),
                HirSemanticPathStep::Body(HirBodyChildRole::Statement { ordinal: right }),
            )
            | (
                HirSemanticPathStep::Body(HirBodyChildRole::ThreadItem { ordinal: left }),
                HirSemanticPathStep::Body(HirBodyChildRole::ThreadItem { ordinal: right }),
            ) => left < right,
            (
                HirSemanticPathStep::Body(HirBodyChildRole::Statement { .. }),
                HirSemanticPathStep::Body(HirBodyChildRole::Tail),
            ) => true,
            (left, right) => eager_line_statement_position(left)
                .zip(eager_line_statement_position(right))
                .is_some_and(|(left, right)| left < right),
        }
    }
}

fn eager_line_statement_position(step: &HirSemanticPathStep) -> Option<(u32, u32)> {
    let HirSemanticPathStep::ExpressionOwned(
        HirExpressionOwnedBodyRole::DialogueLinePlanStatement { path, role },
    ) = step
    else {
        return None;
    };
    let [HirNestedExpressionPathSegment::LinePlanItem { ordinal }] = path.segments() else {
        return None;
    };
    let statement = match role {
        HirLinePlanStatementRole::Init { statement } => *statement,
        HirLinePlanStatementRole::Statement => 0,
        _ => return None,
    };
    Some((*ordinal, statement))
}

/// The checked key and presence mode of one registry value expression.
/// The enclosing expression owns the result type. The runtime must still
/// resolve the actual activation from the current execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedRegistryRead {
    owner: ExprId,
    key: Arc<LifetimeRegistryKey>,
    kind: RuntimeRegistryReadKind,
}

impl CheckedRegistryRead {
    pub(in crate::final_analysis) fn from_path<'a>(
        topology: &'a HirProjectEvaluationTopology,
        owner: ExprId,
        path: &HirLifetimeRegistryPath,
    ) -> Result<
        (
            Self,
            HirSemanticPathLocation<'a>,
            LifetimeLexicalActivation<'a>,
        ),
        FinalSemanticAnalysisError,
    > {
        let Some((location, activation)) =
            LifetimeLexicalActivation::for_expression(topology, owner, path.scope())?
        else {
            return Err(FinalSemanticAnalysisError::RegistryReadScope {
                owner,
                scope: path.scope().clone(),
            });
        };
        let kind = if path.optional() {
            RuntimeRegistryReadKind::Optional
        } else {
            RuntimeRegistryReadKind::Required
        };
        Ok((
            Self {
                owner,
                key: Arc::clone(path.key()),
                kind,
            },
            location,
            activation,
        ))
    }

    pub fn key(&self) -> &LifetimeRegistryKey {
        &self.key
    }

    pub(in crate::final_analysis) fn shared_key(&self) -> Arc<LifetimeRegistryKey> {
        Arc::clone(&self.key)
    }

    pub const fn kind(&self) -> RuntimeRegistryReadKind {
        self.kind
    }

    pub fn matches_path(&self, owner: ExprId, path: &HirLifetimeRegistryPath) -> bool {
        self.owner == owner
            && self.key == *path.key()
            && path.optional() == matches!(self.kind, RuntimeRegistryReadKind::Optional)
    }
}

/// The checked address and original item type of a destructive registry operand.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedRegistryDrop {
    address: ExprId,
    argument: crate::callable::CheckedCallExecutionSource,
    target: RuntimeRegistryDropTarget<TypeKind>,
}

impl CheckedRegistryDrop {
    pub(in crate::final_analysis) fn new(
        read: &CheckedRegistryRead,
        argument: crate::callable::CheckedCallExecutionSource,
        item: TypeKind,
    ) -> Self {
        Self {
            address: read.owner,
            argument,
            target: RuntimeRegistryDropTarget::new(read.key().clone(), read.kind(), item),
        }
    }

    pub const fn address(&self) -> ExprId {
        self.address
    }

    pub const fn argument(&self) -> &crate::callable::CheckedCallExecutionSource {
        &self.argument
    }

    pub fn uses_pipe_address(&self) -> bool {
        self.address != self.argument.owner()
    }

    pub const fn target(&self) -> &RuntimeRegistryDropTarget<TypeKind> {
        &self.target
    }

    pub fn effect(&self) -> EffectId {
        EffectId::state_write(self.target.key())
    }
}

/// The exact address operand owned by one lifetime-registry write.
/// Its source identity does not grant a runtime scope or a value lease.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedRegistryAddress {
    statement: StmtId,
    target: ExprId,
    key: Arc<LifetimeRegistryKey>,
    effect: EffectId,
}

impl CheckedRegistryAddress {
    pub(crate) fn from_statement(
        module: &HirModule,
        owner: StmtId,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let (target, path) = Self::statement_path(module, owner)?;
        Ok(Self {
            statement: owner,
            target,
            key: Arc::clone(path.key()),
            effect: EffectId::state_write(path.key()),
        })
    }

    pub(in crate::final_analysis) fn validate_statement(
        &self,
        module: &HirModule,
        owner: StmtId,
        target: ExprId,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let (authored_target, path) = Self::statement_path(module, owner)?;
        if self.statement != owner
            || self.target != target
            || target != authored_target
            || !self.matches_path(path)
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        Ok(())
    }

    fn statement_path(
        module: &HirModule,
        owner: StmtId,
    ) -> Result<(ExprId, &HirLifetimeRegistryPath), FinalSemanticAnalysisError> {
        let statement = module
            .resolve_stmt(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        let HirStmtKind::LifetimeSet { target, .. } = statement.kind() else {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        };
        let expression = module
            .resolve_expr(*target)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        let HirExprKind::LifetimePath(path) = expression.kind() else {
            return Err(FinalSemanticAnalysisError::RegistryWriteTarget {
                owner,
                target: *target,
            });
        };
        let path = path.as_resolved().filter(|path| !path.optional()).ok_or(
            FinalSemanticAnalysisError::RegistryWriteTarget {
                owner,
                target: *target,
            },
        )?;
        Ok((*target, path))
    }

    pub const fn statement(&self) -> StmtId {
        self.statement
    }
    pub const fn target(&self) -> ExprId {
        self.target
    }
    pub fn key(&self) -> &LifetimeRegistryKey {
        &self.key
    }
    pub(in crate::final_analysis) fn shared_key(&self) -> Arc<LifetimeRegistryKey> {
        Arc::clone(&self.key)
    }
    pub fn matches_path(&self, path: &HirLifetimeRegistryPath) -> bool {
        !path.optional() && self.key == *path.key()
    }
    pub const fn effect(&self) -> &EffectId {
        &self.effect
    }
}

/// A checked value entering the address's actual registry storage role.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedRegistryWrite {
    address: Arc<CheckedRegistryAddress>,
    value: ExprId,
    value_type: TypeKind,
}

impl CheckedRegistryWrite {
    pub(crate) const fn new(
        address: Arc<CheckedRegistryAddress>,
        value: ExprId,
        value_type: TypeKind,
    ) -> Self {
        Self {
            address,
            value,
            value_type,
        }
    }
    pub fn address(&self) -> &CheckedRegistryAddress {
        &self.address
    }
    pub const fn value(&self) -> ExprId {
        self.value
    }
    pub const fn value_type(&self) -> &TypeKind {
        &self.value_type
    }
}
