use super::{
    HirRuntimeExecutableOwner, HirRuntimeReachabilityEdge, HirRuntimeReachabilityEdgeKind,
    HirRuntimeReachabilityError, HirRuntimeReachabilityRoot, HirRuntimeReachabilityRootKind,
    HirRuntimeReachabilitySite, HirRuntimeSemanticReachabilityInput, execution_roots,
    resolve_item_kind,
};
use crate::{
    expr::HirExprKind,
    identity::{ExprId, StmtId},
    item::HirItemKind,
    project::HirAnalysisProjectView,
    stmt::HirStmtKind,
    symbol::{CallableDeclarationOwner, ImplMethodKind},
};

pub(super) fn validate_roots_and_edges(
    project: HirAnalysisProjectView<'_>,
    input: &HirRuntimeSemanticReachabilityInput,
    topology: &super::super::HirProjectEvaluationTopology,
) -> Result<(), HirRuntimeReachabilityError> {
    for root in &input.roots {
        execution_roots(project, topology, &root.owner).map_err(|_| {
            HirRuntimeReachabilityError::UnknownRoot {
                owner: root.owner.clone(),
            }
        })?;
        if !root_kind_matches(project, root) {
            return Err(HirRuntimeReachabilityError::InvalidRootKind {
                root: Box::new(root.clone()),
            });
        }
    }
    for edge in &input.edges {
        validate_site(project, edge.source)?;
        if !edge_source_family_matches(project, edge) {
            return Err(HirRuntimeReachabilityError::InvalidEdgeKind {
                site: edge.source,
                kind: Box::new(edge.kind.clone()),
            });
        }
        execution_roots(project, topology, &edge.target).map_err(|error| match error {
            HirRuntimeReachabilityError::PresentationTarget { .. } => error,
            _ => HirRuntimeReachabilityError::UnknownEdgeTarget {
                target: edge.target.clone(),
            },
        })?;
        if !edge_kind_matches_target(project, edge) {
            return Err(HirRuntimeReachabilityError::InvalidEdgeTarget {
                edge: Box::new(edge.clone()),
            });
        }
    }
    Ok(())
}

fn edge_source_family_matches(
    project: HirAnalysisProjectView<'_>,
    edge: &HirRuntimeReachabilityEdge,
) -> bool {
    match (&edge.source, &edge.kind) {
        (
            HirRuntimeReachabilitySite::Expression(owner),
            HirRuntimeReachabilityEdgeKind::CheckedProjectCall { .. },
        ) => resolve_expression_kind(project, *owner)
            .is_some_and(|kind| {
                matches!(kind, HirExprKind::Call(_))
                    || matches!(kind, HirExprKind::AttachedContentApplication(application) if application.is_content_call())
            }),
        (
            HirRuntimeReachabilitySite::Expression(owner),
            HirRuntimeReachabilityEdgeKind::CheckedTraitMethodCall { .. },
        ) => resolve_expression_kind(project, *owner)
            .is_some_and(|kind| matches!(kind, HirExprKind::Call(_))),
        (
            HirRuntimeReachabilitySite::Expression(owner),
            HirRuntimeReachabilityEdgeKind::CheckedSelectedTraitMethod { .. },
        ) => resolve_expression_kind(project, *owner).is_some(),
        (
            HirRuntimeReachabilitySite::Expression(owner),
            HirRuntimeReachabilityEdgeKind::CheckedProjectCallableValue { .. },
        ) => resolve_expression_kind(project, *owner)
            .is_some_and(|kind| matches!(kind, HirExprKind::Path(_))),
        (
            HirRuntimeReachabilitySite::Expression(owner),
            HirRuntimeReachabilityEdgeKind::CheckedFlowValue { .. },
        ) => resolve_expression_kind(project, *owner)
            .is_some_and(|kind| matches!(kind, HirExprKind::EntityReference(_))),
        (
            HirRuntimeReachabilitySite::Statement(owner),
            HirRuntimeReachabilityEdgeKind::CheckedIteratorWitnessMethod { .. },
        ) => resolve_statement_kind(project, *owner)
            .is_some_and(|kind| matches!(kind, HirStmtKind::For(_))),
        (
            HirRuntimeReachabilitySite::Expression(owner),
            HirRuntimeReachabilityEdgeKind::CheckedClosureExecution { .. },
        ) => resolve_expression_kind(project, *owner)
            .is_some_and(|kind| matches!(kind, HirExprKind::Closure(_))),
        (
            HirRuntimeReachabilitySite::Expression(owner),
            HirRuntimeReachabilityEdgeKind::CheckedFlowTransfer { .. },
        ) => resolve_expression_kind(project, *owner)
            .is_some_and(|kind| matches!(kind, HirExprKind::Choice(_))),
        (
            HirRuntimeReachabilitySite::Statement(owner),
            HirRuntimeReachabilityEdgeKind::CheckedFlowTransfer { .. },
        ) => resolve_statement_kind(project, *owner)
            .is_some_and(|kind| matches!(kind, HirStmtKind::Goto { .. })),
        (
            HirRuntimeReachabilitySite::Item(owner),
            HirRuntimeReachabilityEdgeKind::CheckedEntryBinding { .. },
        ) => resolve_item_kind(project, *owner)
            .is_some_and(|kind| matches!(kind, HirItemKind::Entry(_))),
        _ => false,
    }
}

fn resolve_expression_kind(
    project: HirAnalysisProjectView<'_>,
    owner: ExprId,
) -> Option<&HirExprKind> {
    project
        .modules()
        .find_map(|(_, module)| (module.module_id() == owner.module()).then_some(module.as_ref()))?
        .resolve_expr(owner)
        .ok()
        .map(crate::expr::HirExpr::kind)
}

fn resolve_statement_kind(
    project: HirAnalysisProjectView<'_>,
    owner: StmtId,
) -> Option<&HirStmtKind> {
    project
        .modules()
        .find_map(|(_, module)| (module.module_id() == owner.module()).then_some(module.as_ref()))?
        .resolve_stmt(owner)
        .ok()
        .map(crate::stmt::HirStmt::kind)
}

fn edge_kind_matches_target(
    project: HirAnalysisProjectView<'_>,
    edge: &HirRuntimeReachabilityEdge,
) -> bool {
    match (&edge.kind, &edge.target) {
        (
            HirRuntimeReachabilityEdgeKind::CheckedProjectCallableValue { declaration, .. },
            HirRuntimeExecutableOwner::Item(target),
        ) => {
            declaration.owner() == CallableDeclarationOwner::Function
                && resolve_item_kind(project, *target)
                    .is_some_and(|kind| matches!(kind, HirItemKind::Function(_)))
        }
        (HirRuntimeReachabilityEdgeKind::CheckedProjectCallableValue { .. }, _) => false,
        (
            HirRuntimeReachabilityEdgeKind::CheckedFlowValue { declaration, .. },
            HirRuntimeExecutableOwner::Item(target),
        ) => project.modules().any(|(path, module)| {
            path == declaration.module()
                && module.resolve_item(*target).is_ok_and(|item| {
                    matches!(item.kind(), HirItemKind::Flow(flow)
                        if flow.accepted_publication()
                            == Some((declaration.public_id(), declaration.publication())))
                })
        }),
        (HirRuntimeReachabilityEdgeKind::CheckedFlowValue { .. }, _) => false,
        (
            HirRuntimeReachabilityEdgeKind::CheckedTraitMethodCall {
                implementation,
                method,
                ..
            },
            HirRuntimeExecutableOwner::ImplMethod(target),
        ) => {
            method == target
                && project
                    .module(method.implementation().module())
                    .and_then(|module| method.resolve_in(module))
                    .is_some_and(|(owner, _)| owner == *implementation)
        }
        (
            HirRuntimeReachabilityEdgeKind::CheckedSelectedTraitMethod {
                implementation,
                member,
                method,
                ..
            }
            | HirRuntimeReachabilityEdgeKind::CheckedIteratorWitnessMethod {
                implementation,
                member,
                method,
                ..
            },
            HirRuntimeExecutableOwner::ImplMethod(target),
        ) => {
            method == target
                && method.kind() == ImplMethodKind::Trait
                && project
                    .module(method.implementation().module())
                    .and_then(|module| method.resolve_at(module, *implementation, *member))
                    .is_some_and(|function| function.body().is_some())
        }
        (
            HirRuntimeReachabilityEdgeKind::CheckedTraitMethodCall { .. }
            | HirRuntimeReachabilityEdgeKind::CheckedSelectedTraitMethod { .. }
            | HirRuntimeReachabilityEdgeKind::CheckedIteratorWitnessMethod { .. },
            _,
        ) => false,
        (
            HirRuntimeReachabilityEdgeKind::CheckedClosureExecution { closure },
            HirRuntimeExecutableOwner::CallableBody(target),
        ) => closure == target,
        (HirRuntimeReachabilityEdgeKind::CheckedClosureExecution { .. }, _) => false,
        _ => true,
    }
}

fn root_kind_matches(
    project: HirAnalysisProjectView<'_>,
    root: &HirRuntimeReachabilityRoot,
) -> bool {
    match (root.kind, &root.owner) {
        (HirRuntimeReachabilityRootKind::ConstEval, HirRuntimeExecutableOwner::Value(owner)) => {
            matches!(resolve_expression_kind(project, *owner),
                Some(crate::expr::HirExprKind::ComputationBlock(block))
                    if block.kind() == crate::expr::HirComputationBlockKind::Const)
        }
        (
            HirRuntimeReachabilityRootKind::CheckedProgram,
            HirRuntimeExecutableOwner::IterationBindings(owner),
        ) => project
            .modules()
            .find(|(_, module)| module.module_id() == owner.module())
            .is_some_and(|(_, module)| {
                module
                    .resolve_stmt(*owner)
                    .is_ok_and(|row| matches!(row.kind(), crate::stmt::HirStmtKind::For(_)))
            }),
        (
            HirRuntimeReachabilityRootKind::CheckedProgram,
            HirRuntimeExecutableOwner::Statement(owner),
        ) => project
            .modules()
            .find(|(_, module)| module.module_id() == owner.module())
            .is_some_and(|(_, module)| module.resolve_stmt(*owner).is_ok()),
        (
            HirRuntimeReachabilityRootKind::CheckedProgram,
            HirRuntimeExecutableOwner::MatchSelection(owner),
        ) => project
            .modules()
            .find(|(_, module)| module.module_id() == owner.module())
            .is_some_and(|(_, module)| owner.resolve(module).is_ok()),
        (HirRuntimeReachabilityRootKind::CheckedFlow, HirRuntimeExecutableOwner::Item(owner)) => {
            resolve_item_kind(project, *owner)
                .is_some_and(|kind| matches!(kind, HirItemKind::Flow(_)))
        }
        (
            HirRuntimeReachabilityRootKind::CheckedEntry
            | HirRuntimeReachabilityRootKind::SelectedEntry,
            HirRuntimeExecutableOwner::Item(owner),
        ) => resolve_item_kind(project, *owner)
            .is_some_and(|kind| matches!(kind, HirItemKind::Entry(_))),
        (
            HirRuntimeReachabilityRootKind::CheckedProgram,
            HirRuntimeExecutableOwner::CallableBody(owner),
        ) => resolve_expression_kind(project, *owner).is_some(),
        (
            HirRuntimeReachabilityRootKind::CheckedProgram,
            HirRuntimeExecutableOwner::Value(owner),
        ) => resolve_expression_kind(project, *owner).is_some(),
        (
            HirRuntimeReachabilityRootKind::CheckedProgram,
            HirRuntimeExecutableOwner::DeclarationBody { .. },
        ) => true,
        _ => false,
    }
}

fn validate_site(
    project: HirAnalysisProjectView<'_>,
    site: HirRuntimeReachabilitySite,
) -> Result<(), HirRuntimeReachabilityError> {
    let resolved = match site {
        HirRuntimeReachabilitySite::Item(owner) => resolve_item_kind(project, owner).is_some(),
        HirRuntimeReachabilitySite::Expression(owner) => project
            .modules()
            .find(|(_, module)| module.module_id() == owner.module())
            .is_some_and(|(_, module)| module.resolve_expr(owner).is_ok()),
        HirRuntimeReachabilitySite::Statement(owner) => project
            .modules()
            .find(|(_, module)| module.module_id() == owner.module())
            .is_some_and(|(_, module)| module.resolve_stmt(owner).is_ok()),
    };
    if resolved {
        Ok(())
    } else {
        Err(HirRuntimeReachabilityError::UnknownEdgeSource { site })
    }
}
