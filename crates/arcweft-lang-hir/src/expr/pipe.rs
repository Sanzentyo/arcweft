//! The right operand of a pipeline owns one lexical pipe-left region.
//! A region without an authored placeholder receives one ordinary application
//! group. Both lowering and source validation use this construction.

use super::{
    HirCallArgument, HirCallArgumentListTerminator, HirCallCallee, HirCallChildPoison,
    HirCallChildStates, HirCallInvocation, HirCallTypeApplication, HirCallValue, HirExpr,
    HirExprKind, HirExpressionOwnedChild, HirPlaceholderKind, HirPoisonState,
};
use crate::{
    body_edges::{HirBodyChild, HirBodyChildEdge},
    identity::{ExprId, ScopeId, StmtId, SyntheticKey, SyntheticOwner, SyntheticRole},
    lowering::HirInvariantFailure,
    stmt::{HirStatementChild, HirStmt},
};

/// Left-to-right pipeline operands, with the written right operand retained
/// for editor queries even when it becomes the callee of an application.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HirPipeExpr {
    left: ExprId,
    written: ExprId,
    application: Option<ExprId>,
}

impl HirPipeExpr {
    pub(crate) const fn new(left: ExprId, written: ExprId) -> Self {
        Self {
            left,
            written,
            application: None,
        }
    }

    pub(crate) const fn apply(mut self, application: ExprId) -> Self {
        self.application = Some(application);
        self
    }

    pub const fn left(&self) -> ExprId {
        self.left
    }

    /// The exact expression written after the pipe token.
    pub const fn written_right(&self) -> ExprId {
        self.written
    }

    /// The right-hand computation, including any implied application.
    pub const fn right(&self) -> ExprId {
        match self.application {
            Some(application) => application,
            None => self.written,
        }
    }

    pub const fn implicit_application(&self) -> Option<ExprId> {
        self.application
    }

    /// Traverse the same child edges as the evaluation topology. A nested
    /// pipe binds its own right side only. A closure starts a new region.
    pub(crate) fn has_explicit_input<'a>(
        &self,
        expression: impl Fn(ExprId) -> Option<&'a HirExpr>,
        statement: impl Fn(StmtId) -> Option<&'a HirStmt>,
    ) -> Option<bool> {
        use HirBodyChild::{Expression, Statement};
        let mut pending = vec![Expression(self.written)];
        let mut visited = std::collections::BTreeSet::new();
        while let Some(node) = pending.pop() {
            if !visited.insert(node) {
                continue;
            }
            match node {
                Expression(id) => {
                    let kind = expression(id)?.kind();
                    match kind {
                        HirExprKind::Placeholder(HirPlaceholderKind::PipeLeft) => {
                            return Some(true);
                        }
                        HirExprKind::Closure(_) => continue,
                        HirExprKind::Pipe(inner) => {
                            pending.push(Expression(inner.left()));
                            continue;
                        }
                        _ => {}
                    }
                    if let Some(body) = kind.try_body_projection().ok()? {
                        pending.extend(body.children().iter().map(HirBodyChildEdge::child));
                    }
                    pending.extend(
                        kind.try_child_edges()
                            .ok()?
                            .into_iter()
                            .map(|edge| Expression(edge.child())),
                    );
                    pending.extend(
                        kind.expression_owned_child_edges()
                            .ok()?
                            .into_iter()
                            .filter_map(|edge| match edge.child() {
                                HirExpressionOwnedChild::Body(body) => Some(body.child()),
                                HirExpressionOwnedChild::Statement(id) => Some(Statement(id)),
                                HirExpressionOwnedChild::Pattern(_) => None,
                            }),
                    );
                }
                Statement(id) => {
                    pending.extend(
                        statement(id)?
                            .kind()
                            .try_child_edges()
                            .ok()?
                            .into_iter()
                            .filter_map(|edge| match edge.child() {
                                HirStatementChild::Expression(id) => Some(Expression(id)),
                                HirStatementChild::Statement(id) => Some(Statement(id)),
                                HirStatementChild::Pattern(_)
                                | HirStatementChild::Type(_)
                                | HirStatementChild::Local(_) => None,
                            }),
                    );
                }
            }
        }
        Some(false)
    }

    pub(crate) const GENERATED_ROLES: [SyntheticRole; 2] =
        [SyntheticRole::PipeArgument, SyntheticRole::PipeApplication];

    pub(crate) fn application_keys(
        owner: ExprId,
    ) -> Result<[SyntheticKey; 2], HirInvariantFailure> {
        let [argument, application] = Self::GENERATED_ROLES.map(|role| {
            SyntheticKey::try_new(SyntheticOwner::Expr(owner), role, 0)
                .map_err(|_| HirInvariantFailure::InvalidSlotCommit)
        });
        Ok([argument?, application?])
    }

    pub(crate) fn application_payloads(
        &self,
        scope: ScopeId,
        [argument, _]: [ExprId; 2],
    ) -> Result<[HirExpr; 2], HirInvariantFailure> {
        let (call, state) = HirCallInvocation::try_new(
            HirCallCallee::value(self.written),
            HirCallTypeApplication::absent(),
            Box::new([HirCallArgument::Positional {
                value: HirCallValue::Present { value: argument },
            }]),
            HirCallArgumentListTerminator::Closed,
            HirCallChildStates::new(HirCallChildPoison::Clean, &[HirCallChildPoison::Clean], &[]),
            false,
        )
        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
        let placeholder = HirExpr::try_new(
            scope,
            HirExprKind::Placeholder(HirPlaceholderKind::PipeLeft),
            HirPoisonState::Clean,
        )
        .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
        let application = HirExpr::try_new(scope, HirExprKind::Call(call), state)
            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
        Ok([placeholder, application])
    }
}
