use std::collections::{BTreeMap, BTreeSet};

use arcweft_lang_hir::{
    expr::HirExprKind,
    identity::{ExprId, ItemId, StmtId},
    item::HirItemKind,
    project::{
        HirAnalysisProjectView, HirRuntimeCallCalleeDisposition, HirRuntimeEmissionMode,
        HirRuntimeExecutableOwner, HirRuntimeExpressionProjection, HirRuntimeReachabilityEdge,
        HirRuntimeReachabilityEdgeKind, HirRuntimeReachabilityError, HirRuntimeReachabilityPath,
        HirRuntimeReachabilityRoot, HirRuntimeReachabilityRootKind, HirRuntimeReachabilitySite,
        HirRuntimeSemanticReachability, HirRuntimeSemanticReachabilityInput,
        HirRuntimeValueRetention, HirSelectedCallExpressionDisposition,
        HirSelectedSelectTargetDisposition,
    },
    scope::HirScopeOwner,
    source_index::HirCallableSourceOwner,
    symbol::{CallableDeclarationKey, CallableDeclarationOwner, ProjectSymbolTable},
};
use arcweft_lang_sema::{
    callable::{CheckedCallCalleeExecution, CheckedCallSite, ResolvedCallableOrigin},
    checked_rich_text::{
        CheckedDialogueToken, CheckedDisplayConformance, CheckedDisplayWitness,
        CheckedRichTextReport,
    },
    entry::{CheckedEntryBinding, CheckedEntryCatalog},
    final_analysis::{
        CheckedCallExecutionCallee, CheckedChoice, CheckedExpressionExecution,
        CheckedExpressionResolution, CheckedItemRole, CheckedOrdinaryFunctionEmission,
        CheckedRuntimeValueDisposition, CheckedStatementPayload, CheckedValueResolution,
        FinalAnalysisExecutionProjectionError, FinalSemanticAnalysis, FinalSemanticAnalysisError,
    },
};
use thiserror::Error;

use crate::project::ProjectEntrySelection;

#[derive(Clone, Copy)]
pub enum RuntimeEmissionMode<'selection> {
    CheckAll,
    SelectedEntry(&'selection ProjectEntrySelection),
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimeReachabilityProjectionError {
    #[error(transparent)]
    Generation(#[from] FinalSemanticAnalysisError),
    #[error(transparent)]
    ExecutionProjection(#[from] FinalAnalysisExecutionProjectionError),
    #[error(transparent)]
    Hir(#[from] HirRuntimeReachabilityError),
    #[error("selected Entry has no accepted checked root")]
    MissingSelectedEntry,
    #[error("checked Call {owner:?} has no selected call authority")]
    MissingSelectedCallAuthority { owner: ExprId },
    #[error("checked expression {owner:?} has no matching final-HIR expression")]
    MissingHirExpression { owner: ExprId },
    #[error("checked project executable edge is missing")]
    MissingCheckedEdge {
        site: HirRuntimeReachabilitySite,
        expected_target: Box<HirRuntimeExecutableOwner>,
    },
    #[error("checked project executable edge does not match its exact checked row")]
    MismatchedCheckedEdge {
        site: HirRuntimeReachabilitySite,
        expected: Box<HirRuntimeReachabilityEdge>,
        actual: Box<HirRuntimeReachabilityEdge>,
    },
    #[error("checked runtime reachability contains an unexpected executable edge")]
    UnexpectedCheckedEdge {
        site: HirRuntimeReachabilitySite,
        actual: Box<HirRuntimeReachabilityEdge>,
    },
    #[error("reachable executable has no checked item")]
    MissingCheckedItem { owner: ItemId },
    #[error("reachable ordinary function has no exact checked callable")]
    MissingCheckedCallable { owner: ItemId },
    #[error("reachable executable {owner:?} has no deterministic root path")]
    MissingReachabilityPath { owner: HirRuntimeExecutableOwner },
    #[error(
        "reachable ordinary function {owner:?} cannot be emitted by the current runtime: {reason:?}"
    )]
    UnsupportedOrdinaryFunction {
        owner: ItemId,
        reason: CheckedOrdinaryFunctionEmission,
        path: Box<HirRuntimeReachabilityPath>,
        suspension_site: Option<ExprId>,
    },
}

impl RuntimeReachabilityProjectionError {
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::UnsupportedOrdinaryFunction { reason, .. } => reason.diagnostic_code(),
            Self::Generation(_) => "compiler.runtime_reachability.stale_generation",
            Self::ExecutionProjection(FinalAnalysisExecutionProjectionError::UnselectedCall {
                ..
            }) => "compiler.runtime_reachability.missing_selected_call_authority",
            Self::ExecutionProjection(_) => "compiler.runtime_reachability.invalid_projection",
            Self::MissingSelectedEntry
            | Self::MissingCheckedItem { .. }
            | Self::MissingCheckedCallable { .. }
            | Self::MissingReachabilityPath { .. }
            | Self::MissingHirExpression { .. } => "compiler.runtime_reachability.invalid_root",
            Self::MissingSelectedCallAuthority { .. } => {
                "compiler.runtime_reachability.missing_selected_call_authority"
            }
            Self::MissingCheckedEdge { .. } => "compiler.runtime_reachability.missing_checked_edge",
            Self::MismatchedCheckedEdge { .. } | Self::UnexpectedCheckedEdge { .. } => {
                "compiler.runtime_reachability.mismatched_checked_edge"
            }
            Self::Hir(HirRuntimeReachabilityError::PresentationTarget { .. }) => {
                "compiler.runtime_reachability.presentation_target"
            }
            Self::Hir(HirRuntimeReachabilityError::LimitExceeded { .. }) => {
                "compiler.runtime_reachability.limit_exceeded"
            }
            Self::Hir(_) => "compiler.runtime_reachability.invalid_edge",
        }
    }
}

pub fn project_runtime_reachability<'project>(
    project: HirAnalysisProjectView<'project>,
    symbols: &ProjectSymbolTable,
    analysis: &FinalSemanticAnalysis,
    entries: &CheckedEntryCatalog,
    mode: RuntimeEmissionMode<'_>,
) -> Result<HirRuntimeSemanticReachability<'project>, RuntimeReachabilityProjectionError> {
    analysis.validate_generation(project, symbols)?;
    let (hir_mode, selected_entries) = match mode {
        RuntimeEmissionMode::CheckAll => (
            HirRuntimeEmissionMode::CheckAll,
            entries.entries().collect::<Vec<_>>(),
        ),
        RuntimeEmissionMode::SelectedEntry(selection) => (
            HirRuntimeEmissionMode::SelectedEntry,
            vec![
                entries
                    .get_public(selection.id())
                    .ok_or(RuntimeReachabilityProjectionError::MissingSelectedEntry)?,
            ],
        ),
    };
    let mut roots = if hir_mode == HirRuntimeEmissionMode::CheckAll {
        analysis
            .items()
            .filter(|(_, checked)| matches!(checked.role(), CheckedItemRole::Flow { .. }))
            .map(|(owner, _)| {
                HirRuntimeReachabilityRoot::new(
                    HirRuntimeReachabilityRootKind::CheckedFlow,
                    HirRuntimeExecutableOwner::Item(owner),
                )
            })
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let entry_root_kind = match hir_mode {
        HirRuntimeEmissionMode::CheckAll => HirRuntimeReachabilityRootKind::CheckedEntry,
        HirRuntimeEmissionMode::SelectedEntry => HirRuntimeReachabilityRootKind::SelectedEntry,
    };
    roots.extend(selected_entries.iter().map(|entry| {
        HirRuntimeReachabilityRoot::new(
            entry_root_kind,
            HirRuntimeExecutableOwner::Item(entry.source_item()),
        )
    }));
    let edges = checked_runtime_edges(symbols, analysis, &selected_entries)?;
    let input = HirRuntimeSemanticReachabilityInput::try_new(
        hir_mode,
        symbols.world().clone(),
        *symbols.revision(),
        roots.into_iter().collect(),
        edges.into_iter().collect(),
    )?;
    let mut projection_error = None;
    let mut expression_projection = |owner| {
        if projection_error.is_some() {
            return None;
        }
        match runtime_expression_projection_for_owner(analysis, owner) {
            Ok(projection) => Some(projection),
            Err(error) => {
                projection_error = Some(error);
                None
            }
        }
    };
    let mut selected_call_edges = |owner| selected_runtime_call_edges(analysis, owner);
    let reachability = project.runtime_semantic_reachability_with_select_target_disposition(
        input,
        analysis.hir_topology().as_ref(),
        |owner| {
            let expression = analysis.expression(owner)?;
            let arcweft_lang_sema::final_analysis::CheckedExpressionResolution::PostfixBracket(
                resolution,
            ) = expression.resolution()
            else {
                return None;
            };
            Some(resolution.candidate())
        },
        &mut selected_call_edges,
        |owner| runtime_select_target_disposition(analysis, owner),
        &mut expression_projection,
    );
    if let Some(error) = projection_error {
        return Err(error);
    }
    let reachability = reachability?;
    validate_checked_executable_edges(symbols, analysis, &selected_entries, &reachability)?;
    Ok(reachability)
}

/// Projects admitted program boundaries through their own execution inventory,
/// separate from ordinary Flow/Entry roots. Free inputs enter this transaction
/// in their canonical ABI order.
pub(crate) fn project_program_reachability<'project, 'program>(
    project: HirAnalysisProjectView<'project>,
    symbols: &ProjectSymbolTable,
    analysis: &FinalSemanticAnalysis,
    programs: impl IntoIterator<
        Item = &'program arcweft_lang_sema::final_analysis::CheckedDeterministicProgram,
    >,
) -> Result<HirRuntimeSemanticReachability<'project>, RuntimeReachabilityProjectionError> {
    analysis.validate_generation(project, symbols)?;
    let roots = programs
        .into_iter()
        .map(|program| {
            HirRuntimeReachabilityRoot::new(
                HirRuntimeReachabilityRootKind::CheckedProgram,
                program.reachability_owner(),
            )
        })
        .collect::<BTreeSet<_>>();
    let edges = checked_runtime_edges(symbols, analysis, &[])?;
    let input = HirRuntimeSemanticReachabilityInput::try_new(
        HirRuntimeEmissionMode::CheckAll,
        symbols.world().clone(),
        *symbols.revision(),
        roots.into_iter().collect(),
        edges.into_iter().collect(),
    )?;
    let mut projection_error = None;
    let mut expression_projection = |owner| {
        if projection_error.is_some() {
            return None;
        }
        match runtime_expression_projection_for_owner(analysis, owner) {
            Ok(projection) => Some(projection),
            Err(error) => {
                projection_error = Some(error);
                None
            }
        }
    };
    let mut selected_call_edges = |owner| selected_runtime_call_edges(analysis, owner);
    let reachability = project.runtime_semantic_reachability_with_select_target_disposition(
        input,
        analysis.hir_topology().as_ref(),
        |owner| {
            let expression = analysis.expression(owner)?;
            let CheckedExpressionResolution::PostfixBracket(resolution) = expression.resolution()
            else {
                return None;
            };
            Some(resolution.candidate())
        },
        &mut selected_call_edges,
        |owner| runtime_select_target_disposition(analysis, owner),
        &mut expression_projection,
    );
    if let Some(error) = projection_error {
        return Err(error);
    }
    let reachability = reachability?;
    validate_checked_executable_edges(symbols, analysis, &[], &reachability)?;
    Ok(reachability)
}

fn checked_runtime_edges(
    symbols: &ProjectSymbolTable,
    analysis: &FinalSemanticAnalysis,
    selected_entries: &[&CheckedEntryBinding],
) -> Result<BTreeSet<HirRuntimeReachabilityEdge>, RuntimeReachabilityProjectionError> {
    let mut edges = BTreeSet::new();
    for (call, facts) in analysis.calls() {
        if let Some(edge) = checked_call_edge(call, facts, symbols)? {
            edges.insert(edge);
        }
        if let Some(edge) = checked_format_display_edge(call, facts) {
            edges.insert(edge);
        }
    }
    for (owner, checked) in analysis.expressions() {
        match checked.resolution() {
            CheckedExpressionResolution::Choice(choice) => {
                edges.extend(checked_choice_edges(owner, choice));
            }
            CheckedExpressionResolution::Closure(closure) => {
                edges.insert(checked_closure_execution_edge(owner, closure.owner()));
            }
            CheckedExpressionResolution::Value(CheckedValueResolution::ProjectCallable(
                callable,
            )) => {
                edges.extend(checked_project_callable_value_edge(owner, callable));
            }
            CheckedExpressionResolution::Value(CheckedValueResolution::ProjectItem(item)) => {
                if let Some((CallableDeclarationKey::Flow(declaration), target)) = item.flow_owner()
                {
                    edges.insert(HirRuntimeReachabilityEdge::new(
                        HirRuntimeReachabilitySite::Expression(owner),
                        HirRuntimeExecutableOwner::Item(target),
                        HirRuntimeReachabilityEdgeKind::CheckedFlowValue {
                            value: owner,
                            declaration: declaration.clone(),
                        },
                    ));
                }
            }
            CheckedExpressionResolution::DialogueApplication { rich_text, .. } => {
                checked_dialogue_display_edges(rich_text, &mut edges);
            }
            _ => {}
        }
    }
    for (statement, checked) in analysis.statements() {
        let CheckedStatementPayload::Iteration(iteration) = checked.payload() else {
            continue;
        };
        edges.extend(checked_iteration_edges(statement, iteration));
    }
    for entry in selected_entries {
        append_entry_edges(entry, symbols, &mut edges)?;
    }
    Ok(edges)
}

fn checked_format_display_edge(
    expression: ExprId,
    facts: &arcweft_lang_sema::callable::CallTargetFacts,
) -> Option<HirRuntimeReachabilityEdge> {
    if !matches!(facts.outcome().site(), CheckedCallSite::HirCall(call) if call == expression) {
        return None;
    }
    let conformance = facts
        .selected_application()?
        .format_call()?
        .witness()
        .project_conformance()?;
    Some(checked_selected_trait_method_edge(expression, conformance))
}

fn checked_dialogue_display_edges(
    report: &CheckedRichTextReport,
    edges: &mut BTreeSet<HirRuntimeReachabilityEdge>,
) {
    for token in report.content().tokens() {
        match token {
            CheckedDialogueToken::Interpolation {
                expression,
                witness: Some(CheckedDisplayWitness::Project(conformance)),
                ..
            } => {
                edges.insert(checked_selected_trait_method_edge(*expression, conformance));
            }
            CheckedDialogueToken::ContentInsert(insertion) => {
                if let Some(content) = insertion.argument().checked_content() {
                    checked_dialogue_display_edges(content, edges);
                }
            }
            _ => {}
        }
    }
}

fn checked_selected_trait_method_edge(
    expression: ExprId,
    conformance: &CheckedDisplayConformance,
) -> HirRuntimeReachabilityEdge {
    let method = conformance.method_declaration().clone();
    HirRuntimeReachabilityEdge::new(
        HirRuntimeReachabilitySite::Expression(expression),
        HirRuntimeExecutableOwner::ImplMethod(method.clone()),
        HirRuntimeReachabilityEdgeKind::CheckedSelectedTraitMethod {
            expression,
            implementation: conformance.implementation(),
            member: conformance.method_ordinal(),
            method,
        },
    )
}

fn checked_call_edge(
    call: ExprId,
    facts: &arcweft_lang_sema::callable::CallTargetFacts,
    symbols: &ProjectSymbolTable,
) -> Result<Option<HirRuntimeReachabilityEdge>, RuntimeReachabilityProjectionError> {
    if !matches!(
        facts.outcome().site(),
        CheckedCallSite::HirCall(expression)
            | CheckedCallSite::AttachedContentApplication {
                expression,
                family: arcweft_lang_sema::callable::CheckedAttachedContentApplicationFamily::ContentCall,
            } if expression == call
    ) {
        return Ok(None);
    }
    let Some(application) = facts.selected_application() else {
        return Ok(None);
    };
    if !matches!(
        application.core().callee(),
        CheckedCallCalleeExecution::Direct
    ) {
        return Ok(None);
    }
    let selected = application.core().candidates().selected();
    let ResolvedCallableOrigin::Project { declaration, .. } = selected.origin() else {
        return Ok(None);
    };
    let Some(target) = runtime_owner_for_declaration(symbols, declaration) else {
        return Ok(None);
    };
    let source = HirRuntimeReachabilitySite::Expression(call);
    let kind = match &target {
        HirRuntimeExecutableOwner::ImplMethod(method) => {
            let implementation = symbols
                .callable_symbols()
                .find(|symbol| symbol.declaration() == declaration)
                .map(arcweft_lang_hir::symbol::CallableSymbol::source_item)
                .ok_or_else(|| RuntimeReachabilityProjectionError::MissingCheckedEdge {
                    site: source,
                    expected_target: Box::new(target.clone()),
                })?;
            HirRuntimeReachabilityEdgeKind::CheckedTraitMethodCall {
                call,
                implementation,
                method: method.clone(),
            }
        }
        HirRuntimeExecutableOwner::Item(_) | HirRuntimeExecutableOwner::CallableBody(_) => {
            HirRuntimeReachabilityEdgeKind::CheckedProjectCall {
                call,
                declaration: declaration.clone(),
            }
        }
        HirRuntimeExecutableOwner::Value(_)
        | HirRuntimeExecutableOwner::MatchSelection(_)
        | HirRuntimeExecutableOwner::IterationBindings(_)
        | HirRuntimeExecutableOwner::Statement(_)
        | HirRuntimeExecutableOwner::DeclarationBody { .. } => {
            return Err(RuntimeReachabilityProjectionError::MissingCheckedEdge {
                site: source,
                expected_target: Box::new(target),
            });
        }
    };
    Ok(Some(HirRuntimeReachabilityEdge::new(source, target, kind)))
}

fn checked_choice_edges(
    owner: ExprId,
    choice: &CheckedChoice,
) -> BTreeSet<HirRuntimeReachabilityEdge> {
    let source = HirRuntimeReachabilitySite::Expression(owner);
    choice
        .gotos()
        .iter()
        .filter_map(|goto| goto.target().flow_owner())
        .map(|(declaration, target)| {
            HirRuntimeReachabilityEdge::new(
                source,
                HirRuntimeExecutableOwner::Item(target),
                HirRuntimeReachabilityEdgeKind::CheckedFlowTransfer {
                    source,
                    declaration: declaration.clone(),
                },
            )
        })
        .collect()
}

fn checked_iteration_edges(
    statement: StmtId,
    iteration: &arcweft_lang_sema::final_analysis::CheckedIteration,
) -> BTreeSet<HirRuntimeReachabilityEdge> {
    let source = HirRuntimeReachabilitySite::Statement(statement);
    iteration
        .witness_methods()
        .map(|(role, conformance, _)| {
            let method = conformance.declaration().clone();
            HirRuntimeReachabilityEdge::new(
                source,
                HirRuntimeExecutableOwner::ImplMethod(method.clone()),
                HirRuntimeReachabilityEdgeKind::CheckedIteratorWitnessMethod {
                    role,
                    implementation: conformance.implementation(),
                    member: conformance.method(),
                    method,
                },
            )
        })
        .collect()
}

fn checked_closure_execution_edge(source: ExprId, closure: ExprId) -> HirRuntimeReachabilityEdge {
    HirRuntimeReachabilityEdge::new(
        HirRuntimeReachabilitySite::Expression(source),
        HirRuntimeExecutableOwner::CallableBody(closure),
        HirRuntimeReachabilityEdgeKind::CheckedClosureExecution { closure },
    )
}

fn checked_project_callable_value_edge(
    value: ExprId,
    callable: &arcweft_lang_sema::final_analysis::CheckedProjectCallable,
) -> Option<HirRuntimeReachabilityEdge> {
    (callable.declaration().owner() == CallableDeclarationOwner::Function).then(|| {
        HirRuntimeReachabilityEdge::new(
            HirRuntimeReachabilitySite::Expression(value),
            HirRuntimeExecutableOwner::Item(callable.owner()),
            HirRuntimeReachabilityEdgeKind::CheckedProjectCallableValue {
                value,
                declaration: callable.declaration().clone(),
            },
        )
    })
}

pub fn validate_reachable_runtime_callables(
    symbols: &ProjectSymbolTable,
    analysis: &FinalSemanticAnalysis,
    reachability: &HirRuntimeSemanticReachability<'_>,
) -> Result<(), RuntimeReachabilityProjectionError> {
    for executable in reachability.reachable_executables() {
        let HirRuntimeExecutableOwner::Item(owner) = executable else {
            continue;
        };
        let item = analysis
            .item(*owner)
            .ok_or(RuntimeReachabilityProjectionError::MissingCheckedItem { owner: *owner })?;
        let Some(symbol) = symbols.callable_symbols().find(|symbol| {
            symbol.source_item() == *owner
                && symbol.source_owner() == HirCallableSourceOwner::Item
                && symbol.owner() == CallableDeclarationOwner::Function
        }) else {
            if matches!(item.role(), CheckedItemRole::Function { .. }) {
                return Err(RuntimeReachabilityProjectionError::MissingCheckedCallable {
                    owner: *owner,
                });
            }
            continue;
        };
        let checked = analysis
            .checked_callables()
            .project_callable(symbol.declaration())
            .map_err(
                |_| RuntimeReachabilityProjectionError::MissingCheckedCallable { owner: *owner },
            )?;
        let Some(reason) = checked.ordinary_function_emission() else {
            continue;
        };
        if reason.is_supported() {
            continue;
        }
        let path = reachability.first_path(executable).ok_or_else(|| {
            RuntimeReachabilityProjectionError::MissingReachabilityPath {
                owner: executable.clone(),
            }
        })?;
        return Err(
            RuntimeReachabilityProjectionError::UnsupportedOrdinaryFunction {
                owner: *owner,
                reason,
                path: Box::new(path.clone()),
                suspension_site: first_direct_suspension_site(analysis, reachability, *owner),
            },
        );
    }
    Ok(())
}

fn first_direct_suspension_site(
    analysis: &FinalSemanticAnalysis,
    reachability: &HirRuntimeSemanticReachability<'_>,
    owner: ItemId,
) -> Option<ExprId> {
    let project = reachability.project();
    let module = project.modules().find_map(|(_, module)| {
        (module.module_id() == owner.module()).then_some(module.as_ref())
    })?;
    let HirItemKind::Function(function) = module.resolve_item(owner).ok()?.kind() else {
        return None;
    };
    let callable_scope = function.callable_scope();
    module.expressions().find_map(|(expression, hir)| {
        (reachability.contains_expression(expression)
            && scope_is_direct_callable_descendant(module, hir.scope(), callable_scope)
            && analysis.expression(expression).is_some_and(|checked| {
                matches!(checked.resolution(), CheckedExpressionResolution::Await(_))
            }))
        .then_some(expression)
    })
}

fn scope_is_direct_callable_descendant(
    module: &arcweft_lang_hir::module::HirModule,
    mut scope: arcweft_lang_hir::identity::ScopeId,
    callable_scope: arcweft_lang_hir::identity::ScopeId,
) -> bool {
    loop {
        if scope == callable_scope {
            return true;
        }
        let Ok(record) = module.resolve_scope(scope) else {
            return false;
        };
        if let HirScopeOwner::Expr(expression) = record.owner()
            && module
                .resolve_expr(*expression)
                .is_ok_and(|expression| matches!(expression.kind(), HirExprKind::Closure(_)))
        {
            return false;
        }
        let Some(parent) = record.parent() else {
            return false;
        };
        scope = parent;
    }
}

fn append_entry_edges(
    entry: &CheckedEntryBinding,
    symbols: &ProjectSymbolTable,
    edges: &mut BTreeSet<HirRuntimeReachabilityEdge>,
) -> Result<(), RuntimeReachabilityProjectionError> {
    let source = entry.source_item();
    match entry {
        CheckedEntryBinding::Stateful(entry) => {
            append_entry_callable(source, entry.initializer().declaration(), symbols, edges)?;
            append_entry_callable(source, entry.reducer().declaration(), symbols, edges)?;
            let flow = symbols
                .flow_symbol_for_item(entry.initial_flow().source_item())
                .ok_or(RuntimeReachabilityProjectionError::MissingCheckedEdge {
                    site: HirRuntimeReachabilitySite::Item(source),
                    expected_target: Box::new(HirRuntimeExecutableOwner::Item(
                        entry.initial_flow().source_item(),
                    )),
                })?;
            append_entry_declaration(source, flow.declaration(), symbols, edges)?;
        }
        CheckedEntryBinding::Agent(entry) => {
            append_entry_callable(source, entry.controller().declaration(), symbols, edges)?;
        }
        CheckedEntryBinding::Existing(entry) => {
            entry.target().visit_flows(|target| {
                append_entry_declaration(
                    source,
                    &CallableDeclarationKey::Flow(target.declaration().clone()),
                    symbols,
                    edges,
                )
            })?;
        }
    }
    Ok(())
}

fn append_entry_callable(
    entry: ItemId,
    declaration: &arcweft_lang_hir::symbol::CallableDeclarationId,
    symbols: &ProjectSymbolTable,
    edges: &mut BTreeSet<HirRuntimeReachabilityEdge>,
) -> Result<(), RuntimeReachabilityProjectionError> {
    append_entry_declaration(
        entry,
        &CallableDeclarationKey::Existing(declaration.clone()),
        symbols,
        edges,
    )
}

fn append_entry_declaration(
    entry: ItemId,
    declaration: &CallableDeclarationKey,
    symbols: &ProjectSymbolTable,
    edges: &mut BTreeSet<HirRuntimeReachabilityEdge>,
) -> Result<(), RuntimeReachabilityProjectionError> {
    let target = runtime_owner_for_declaration(symbols, declaration).ok_or({
        RuntimeReachabilityProjectionError::MissingCheckedEdge {
            site: HirRuntimeReachabilitySite::Item(entry),
            expected_target: Box::new(HirRuntimeExecutableOwner::Item(entry)),
        }
    })?;
    edges.insert(HirRuntimeReachabilityEdge::new(
        HirRuntimeReachabilitySite::Item(entry),
        target,
        HirRuntimeReachabilityEdgeKind::CheckedEntryBinding {
            entry,
            declaration: declaration.clone(),
        },
    ));
    Ok(())
}

fn runtime_owner_for_declaration(
    symbols: &ProjectSymbolTable,
    declaration: &CallableDeclarationKey,
) -> Option<HirRuntimeExecutableOwner> {
    match declaration {
        CallableDeclarationKey::ImplMethod(method) => {
            Some(HirRuntimeExecutableOwner::ImplMethod(method.clone()))
        }
        CallableDeclarationKey::Existing(existing)
            if existing.owner().owns_runtime_executable_body() =>
        {
            symbols
                .callable_symbols()
                .find(|symbol| symbol.declaration() == declaration)
                .map(|symbol| HirRuntimeExecutableOwner::Item(symbol.source_item()))
        }
        CallableDeclarationKey::Flow(_) => symbols
            .callable_symbols()
            .find(|symbol| symbol.declaration() == declaration)
            .map(|symbol| HirRuntimeExecutableOwner::Item(symbol.source_item())),
        CallableDeclarationKey::Existing(_) => None,
        CallableDeclarationKey::TraitRequirement(_) => None,
    }
}

fn selected_runtime_call_edges(
    analysis: &FinalSemanticAnalysis,
    owner: ExprId,
) -> Option<HirSelectedCallExpressionDisposition> {
    match analysis.expression(owner)?.resolution() {
        CheckedExpressionResolution::LifetimePromotion(request) => {
            Some(HirSelectedCallExpressionDisposition::LifetimeReceiver {
                receiver: request.receiver(),
            })
        }
        _ => analysis
            .selected_call_expression_inventory(owner)
            .cloned()
            .map(HirSelectedCallExpressionDisposition::Callable),
    }
}

pub(super) fn runtime_expression_projection_for_owner(
    analysis: &FinalSemanticAnalysis,
    owner: ExprId,
) -> Result<HirRuntimeExpressionProjection, RuntimeReachabilityProjectionError> {
    if let Some(CheckedExpressionResolution::LifetimePromotion(request)) = analysis
        .expression(owner)
        .map(|expression| expression.resolution())
    {
        return Ok(HirRuntimeExpressionProjection::LifetimePromotion {
            receiver: request.receiver(),
        });
    }
    let value = |value: CheckedRuntimeValueDisposition| match value {
        CheckedRuntimeValueDisposition::Retain => HirRuntimeValueRetention::Retain,
        CheckedRuntimeValueDisposition::Omit => HirRuntimeValueRetention::Omit,
    };
    match analysis.execution_projection().expression(owner)? {
        CheckedExpressionExecution::Structural { value: result } => {
            Ok(HirRuntimeExpressionProjection::Structural {
                value: value(result),
            })
        }
        CheckedExpressionExecution::Call { result, callee } => {
            let callee = match callee {
                CheckedCallExecutionCallee::Static => HirRuntimeCallCalleeDisposition::Static,
                CheckedCallExecutionCallee::SemanticValue { expression } => {
                    HirRuntimeCallCalleeDisposition::SemanticValue { expression }
                }
                CheckedCallExecutionCallee::RuntimeReceiver => {
                    HirRuntimeCallCalleeDisposition::RuntimeReceiver
                }
                CheckedCallExecutionCallee::RuntimeValue { expression } => {
                    HirRuntimeCallCalleeDisposition::RuntimeValue { expression }
                }
            };
            Ok(HirRuntimeExpressionProjection::Call {
                result: value(result),
                callee,
            })
        }
        CheckedExpressionExecution::ResidualValue { .. } => {
            Ok(HirRuntimeExpressionProjection::ResidualValue)
        }
    }
}

pub(super) fn runtime_select_target_disposition(
    analysis: &FinalSemanticAnalysis,
    owner: ExprId,
) -> Option<HirSelectedSelectTargetDisposition> {
    analysis
        .expression(owner)?
        .resolution()
        .select_target_disposition()
}

fn validate_checked_executable_edges(
    symbols: &ProjectSymbolTable,
    analysis: &FinalSemanticAnalysis,
    selected_entries: &[&CheckedEntryBinding],
    reachability: &HirRuntimeSemanticReachability<'_>,
) -> Result<(), RuntimeReachabilityProjectionError> {
    let mut expected_by_site: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for edge in checked_runtime_edges(symbols, analysis, selected_entries)? {
        expected_by_site
            .entry(edge.source())
            .or_default()
            .insert(edge);
    }
    let sites = expected_by_site
        .keys()
        .copied()
        .chain(reachability.edges().map(HirRuntimeReachabilityEdge::source))
        .collect::<BTreeSet<_>>();
    let empty = BTreeSet::new();
    for site in sites {
        let reached = match site {
            HirRuntimeReachabilitySite::Item(owner) => {
                reachability.contains_runtime_owner(&HirRuntimeExecutableOwner::Item(owner))
            }
            HirRuntimeReachabilitySite::Expression(owner) => {
                reachability.contains_expression(owner)
            }
            HirRuntimeReachabilitySite::Statement(owner) => reachability.contains_statement(owner),
        };
        if reached {
            validate_exact_edge_set(
                reachability,
                site,
                expected_by_site.get(&site).unwrap_or(&empty),
            )?;
        }
    }
    Ok(())
}

fn validate_exact_edge_set(
    reachability: &HirRuntimeSemanticReachability<'_>,
    site: HirRuntimeReachabilitySite,
    expected: &BTreeSet<HirRuntimeReachabilityEdge>,
) -> Result<(), RuntimeReachabilityProjectionError> {
    let actual = reachability
        .edge_from(site)
        .cloned()
        .collect::<BTreeSet<_>>();
    if let Some(missing) = expected.difference(&actual).next() {
        if let Some(unexpected) = actual.difference(expected).next() {
            return Err(RuntimeReachabilityProjectionError::MismatchedCheckedEdge {
                site,
                expected: Box::new(missing.clone()),
                actual: Box::new(unexpected.clone()),
            });
        }
        return Err(RuntimeReachabilityProjectionError::MissingCheckedEdge {
            site,
            expected_target: Box::new(missing.target().clone()),
        });
    }
    if let Some(unexpected) = actual.difference(expected).next() {
        return Err(RuntimeReachabilityProjectionError::UnexpectedCheckedEdge {
            site,
            actual: Box::new(unexpected.clone()),
        });
    }
    Ok(())
}
