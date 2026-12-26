use arcweft_lang_hir::{
    expr::HirExprKind,
    item::{HirFunctionBody, HirItemKind},
    module::HirModule,
    project::HirProject,
    source_index::{
        HirExprSourceRole, HirSourcePresence, HirSourceQuery, HirSourceSite, HirStmtSourceRole,
    },
    stmt::HirStmtKind,
};
use arcweft_lang_sema::{
    callable::{AgentIntrinsicSignatureId, CallableCandidateId},
    final_analysis::FinalSemanticAnalysis,
};
use arcweft_source::{SourceDocument, SourceRange};

use crate::cell::ReplCellId;
use crate::evidence::ReplGenerationId;

/// Snapshot family for a binding that may be reintroduced in later cells.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplBindingSnapshotKind {
    Literal,
    ProjectRef,
    Observation,
    Resource,
    RagContext,
}

/// Binding validity in the current base project/generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplBindingStatus {
    Active,
    Invalidated,
}

/// Reason captured when a project-bound binding becomes invalid.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplBindingInvalidation {
    pub reason: String,
    pub old_program_hash: String,
    pub new_program_hash: String,
    pub old_generation: ReplGenerationId,
    pub new_generation: ReplGenerationId,
}

/// Public binding evidence produced by committed cells.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplBindingRecord {
    pub name: String,
    pub cell_id: ReplCellId,
    pub source: String,
    pub snapshot_kind: ReplBindingSnapshotKind,
    pub project_bound: bool,
    pub status: ReplBindingStatus,
    pub invalidated: Option<ReplBindingInvalidation>,
}

#[derive(Default)]
pub(crate) struct ReplCellProjection {
    pub(crate) expression: Option<arcweft_lang_hir::identity::ExprId>,
    pub(crate) snapshots: Vec<ReplBindingRecord>,
    pub(crate) unsupported: Vec<String>,
}

impl ReplBindingSnapshotKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Literal => "literal",
            Self::ProjectRef => "project_ref",
            Self::Observation => "observation",
            Self::Resource => "resource",
            Self::RagContext => "rag_context",
        }
    }

    #[must_use]
    pub const fn project_bound(self) -> bool {
        !matches!(self, Self::Literal)
    }
}

impl ReplBindingRecord {
    pub(crate) fn invalidate(&mut self, invalidation: ReplBindingInvalidation) {
        self.status = ReplBindingStatus::Invalidated;
        self.invalidated = Some(invalidation);
    }
}

pub(crate) fn project_cell(
    cell: &crate::source::ParsedReplCell,
    project: &HirProject,
    analysis: &FinalSemanticAnalysis,
) -> Result<ReplCellProjection, String> {
    let cell_id = cell.id;
    let document = cell.parsed_source.document();
    let controller_name = cell.synthetic_controller_name.as_str();
    let cell_source = cell.source_map.range();
    let module = project
        .view()
        .modules()
        .find_map(|(_, module)| {
            (module.provenance().source_identity() == document.identity()).then_some(module)
        })
        .ok_or_else(|| "compiled REPL project omitted its accepted synthetic source".to_owned())?;
    let function = module
        .source_ordered_items()
        .iter()
        .filter_map(|&id| module.resolve_item(id).ok())
        .find_map(|item| match item.kind() {
            HirItemKind::Function(function)
                if function
                    .name()
                    .resolved()
                    .is_some_and(|name| name.as_str() == controller_name) =>
            {
                Some(function)
            }
            _ => None,
        })
        .ok_or_else(|| "compiled REPL project omitted its synthetic controller".to_owned())?;
    let HirFunctionBody::Block { statements, .. } = function.body() else {
        return Ok(ReplCellProjection::default());
    };

    let mut bindings = ReplCellProjection::default();
    if cell.kind == crate::ReplCellKind::Expression {
        // The expression cell contributes one direct wildcard let after
        // the live prelude. Its initializer is the entire user expression.
        let last = statements
            .last()
            .ok_or("expression cell omitted its binding")?;
        let statement = module
            .resolve_stmt(*last)
            .map_err(|error| error.to_string())?;
        let HirStmtKind::Let {
            initializer,
            locals,
            ..
        } = statement.kind()
        else {
            return Err("expression cell did not produce an initializer".to_owned());
        };
        let range = source_span(
            module,
            document,
            HirSourceQuery::Expr {
                owner: *initializer,
                role: HirExprSourceRole::Whole,
            },
        )?;
        if !locals.is_empty()
            || range.start() < cell_source.start()
            || range.end() > cell_source.end()
        {
            return Err("expression cell escaped its input".to_owned());
        }
        bindings.expression = Some(*initializer);
        return Ok(bindings);
    }
    for &statement_id in statements {
        let statement_span = source_span(
            module,
            document,
            HirSourceQuery::Stmt {
                owner: statement_id,
                role: HirStmtSourceRole::Whole,
            },
        )?;
        if statement_span.start() < cell_source.start() || statement_span.end() > cell_source.end()
        {
            continue;
        }
        let statement = module
            .resolve_stmt(statement_id)
            .map_err(|error| error.to_string())?;
        let HirStmtKind::Let {
            initializer,
            locals,
            ..
        } = statement.kind()
        else {
            continue;
        };
        let [local_id] = locals.as_ref() else {
            continue;
        };
        let local = module
            .resolve_local(*local_id)
            .map_err(|error| error.to_string())?;
        if local.is_poisoned() {
            continue;
        }
        let Some(snapshot_kind) = snapshot_expr_kind(module, analysis, *initializer)? else {
            bindings.unsupported.push(local.name().as_str().to_owned());
            continue;
        };
        let expression_span = source_span(
            module,
            document,
            HirSourceQuery::Expr {
                owner: *initializer,
                role: HirExprSourceRole::Whole,
            },
        )?;
        let source = document
            .text()
            .get(expression_span.as_range())
            .ok_or_else(|| "accepted HIR expression source escaped its document".to_owned())?
            .trim()
            .to_owned();
        if source.is_empty() {
            continue;
        }
        bindings.snapshots.push(ReplBindingRecord {
            name: local.name().as_str().to_owned(),
            cell_id,
            source,
            snapshot_kind,
            project_bound: snapshot_kind.project_bound(),
            status: ReplBindingStatus::Active,
            invalidated: None,
        });
    }
    bindings
        .snapshots
        .sort_by(|left, right| left.name.cmp(&right.name));
    bindings
        .snapshots
        .dedup_by(|left, right| left.name == right.name);
    bindings.unsupported.sort_unstable();
    bindings.unsupported.dedup();
    Ok(bindings)
}

pub(crate) fn live_binding_prelude(bindings: &[ReplBindingRecord]) -> String {
    bindings
        .iter()
        .filter(|binding| binding.status == ReplBindingStatus::Active)
        .map(|binding| format!("let {} = {}", binding.name, binding.source))
        .collect::<Vec<_>>()
        .join("\n")
}

fn source_span(
    module: &HirModule,
    document: &SourceDocument,
    query: HirSourceQuery,
) -> Result<SourceRange, String> {
    let lookup = module
        .source_site(document.identity(), query)
        .map_err(|error| error.to_string())?;
    let HirSourcePresence::Present(HirSourceSite::Span(span)) = lookup.presence() else {
        return Err("REPL binding owner has no authored source span".to_owned());
    };
    span.validate_for(document)
        .map_err(|error| error.to_string())?;
    Ok(span.range())
}

fn snapshot_expr_kind(
    module: &HirModule,
    analysis: &FinalSemanticAnalysis,
    expression_id: arcweft_lang_hir::identity::ExprId,
) -> Result<Option<ReplBindingSnapshotKind>, String> {
    let expression = module
        .resolve_expr(expression_id)
        .map_err(|error| error.to_string())?;
    let kind = match expression.kind() {
        HirExprKind::Literal(_) | HirExprKind::NumericBracketSequence(_) => {
            Some(ReplBindingSnapshotKind::Literal)
        }
        HirExprKind::EntityReference(_) => Some(ReplBindingSnapshotKind::ProjectRef),
        HirExprKind::BracketSequence(sequence) => {
            let members = sequence
                .elements()
                .iter()
                .map(|&member| snapshot_expr_kind(module, analysis, member))
                .collect::<Result<Vec<_>, _>>()?;
            if members
                .iter()
                .all(|member| *member == Some(ReplBindingSnapshotKind::Literal))
            {
                Some(ReplBindingSnapshotKind::Literal)
            } else if members.iter().all(Option::is_some) {
                Some(ReplBindingSnapshotKind::ProjectRef)
            } else {
                None
            }
        }
        HirExprKind::Try(expression) => snapshot_expr_kind(module, analysis, expression.operand())?,
        HirExprKind::Await(expression) => {
            snapshot_expr_kind(module, analysis, expression.operand())?
        }
        HirExprKind::Call(call)
            if call_arguments_are_snapshots(module, analysis, call.arguments())? =>
        {
            analysis
                .call(expression_id)
                .and_then(|call| call.selected_application())
                .and_then(
                    |application| match application.core().candidates().selected().id() {
                        CallableCandidateId::Agent(AgentIntrinsicSignatureId::Observe) => {
                            Some(ReplBindingSnapshotKind::Observation)
                        }
                        CallableCandidateId::Agent(AgentIntrinsicSignatureId::ReadResource) => {
                            Some(ReplBindingSnapshotKind::Resource)
                        }
                        CallableCandidateId::Agent(AgentIntrinsicSignatureId::RagQuery) => {
                            Some(ReplBindingSnapshotKind::RagContext)
                        }
                        _ => None,
                    },
                )
        }
        _ => None,
    };
    Ok(kind)
}

fn call_arguments_are_snapshots(
    module: &HirModule,
    analysis: &FinalSemanticAnalysis,
    arguments: &[arcweft_lang_hir::expr::HirCallArgument],
) -> Result<bool, String> {
    for argument in arguments {
        if snapshot_expr_kind(module, analysis, argument.value())?.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}
