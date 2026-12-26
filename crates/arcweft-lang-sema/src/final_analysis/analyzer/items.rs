//! Item roles and checked callable-catalog publication.

use super::{
    Analyzer, Arc, BTreeMap, CallableAccess, CallableCandidateId, CallableEffectContract,
    CallableEffectSchema, CallableMethodRole, CheckedCallableCatalog,
    CheckedCallableCatalogBuildError, CheckedCallableCatalogBuilder, CheckedCallableDeclaration,
    CheckedCallableExecution, CheckedCallableId, CheckedExpressionResolution,
    CheckedFunctionExecution, CheckedItem, CheckedItemRole, CheckedSuspensionRole, EffectId,
    EffectRow, EffectSet, EffectSubsetError, ExprId, FinalSemanticAnalysisError,
    FinalSemanticAnalysisInput, HirCallCallee, HirCallableSourceOwner, HirExprKind,
    HirFlowContractClause, HirFlowContractSourcePart, HirFlowSourceRole, HirFunctionBody,
    HirImplMember, HirItem, HirItemKind, HirItemSourceRole, HirModule, HirPathSegment,
    HirPredicateBody, HirProofBody, HirSourceQuery, HirStmtKind, HirTraitMember, ItemId,
    ProjectSymbolTable, STANDARD_TRAIT_CATALOG_VERSION, ScopeId, SourceSpan, StagedCallableBody,
    StagedCheckedCallables, TypeId, TypeKind,
    callable_effect_graph::{
        CallableEffectClosureWork, CallableEffectGraph, prepared_call_execution_rows,
    },
    calls::{AnalyzerPreparedCallGraph, AnalyzerPreparedCallPrefix},
    statements::{checked_effect_expression, function_effect_contract, scope_span, source_span},
};
use crate::callable::{
    CallableResultSchema, CheckedCallSite, EffectPermission, PreparedCallGraphSelectedNode,
};
use crate::final_analysis::{EffectContribution, EffectContributionKind};
use crate::types::{TypeCompatibilityControl, TypeProjectionControl};
use arcweft_lang_hir::{
    body_edges::{HirBodyChild, HirBodyProjection},
    expr::{
        HirComputationBlockKind, HirExpressionChildOwnership, HirExpressionChildRole,
        HirExpressionOwnedChild,
    },
    stmt::{HirStatementBodyRole, HirStatementChild, HirStatementChildRole},
};

fn prepared_call_node(
    prepared_calls: &AnalyzerPreparedCallGraph,
    owner: ExprId,
) -> Option<PreparedCallGraphSelectedNode<'_, AnalyzerPreparedCallPrefix>> {
    prepared_calls
        .selected_nodes()
        .find(|node| node.site() == CheckedCallSite::HirCall(owner))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EffectTraceCallDispatch {
    Direct,
    Value,
}

struct EffectTraceSelectedCall<'a> {
    dispatch: EffectTraceCallDispatch,
    producer: Option<ExprId>,
    argument_sources: Box<[ExprId]>,
    selected: &'a CallableCandidateId,
}

struct PreparedEffectTraceCallAuthority<'a> {
    graph: &'a AnalyzerPreparedCallGraph,
}

impl<'a> PreparedEffectTraceCallAuthority<'a> {
    const fn new(graph: &'a AnalyzerPreparedCallGraph) -> Self {
        Self { graph }
    }

    fn selected_call(&self, owner: ExprId) -> Option<EffectTraceSelectedCall<'_>> {
        let node = prepared_call_node(self.graph, owner)?;
        let prefix = node.prefix();
        let application = prefix.application();
        let record = prefix.record();
        let origin = record.function_value_origin();
        let producer = origin.and_then(|origin| match origin.producer() {
            crate::callable::PreparedFunctionValueOriginProducer::PreparedContinuation(site)
            | crate::callable::PreparedFunctionValueOriginProducer::Call(site) => {
                Some(site.expression())
            }
            crate::callable::PreparedFunctionValueOriginProducer::IndependentExpression {
                producer,
            } => prepared_call_node(self.graph, *producer).map(|_| *producer),
            crate::callable::PreparedFunctionValueOriginProducer::Declaration { .. }
            | crate::callable::PreparedFunctionValueOriginProducer::Lexical { .. } => None,
        });
        let argument_sources = record.inputs().expression_sources();
        Some(EffectTraceSelectedCall {
            dispatch: if origin.is_some() {
                EffectTraceCallDispatch::Value
            } else {
                EffectTraceCallDispatch::Direct
            },
            producer,
            argument_sources,
            selected: application.selected().id(),
        })
    }
}

fn callable_label(module: &HirModule, owner: ItemId) -> Result<String, FinalSemanticAnalysisError> {
    let item = module
        .resolve_item(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    match item.kind() {
        HirItemKind::Flow(flow) => match flow.identity().public_id() {
            Some(arcweft_lang_hir::leaf::HirIdRef::Absolute(reference)) => {
                Ok(reference.as_str().to_owned())
            }
            _ => flow
                .identity()
                .name()
                .map(|name| name.as_str().to_owned())
                .ok_or(FinalSemanticAnalysisError::RecoveredOwner),
        },
        HirItemKind::Function(function) => function
            .name()
            .resolved()
            .map(|name| name.as_str().to_owned())
            .ok_or(FinalSemanticAnalysisError::RecoveredOwner),
        HirItemKind::Predicate(predicate) => predicate
            .name()
            .resolved()
            .map(|name| name.as_str().to_owned())
            .ok_or(FinalSemanticAnalysisError::RecoveredOwner),
        HirItemKind::Proof(proof) => proof
            .name()
            .resolved()
            .map(|name| name.as_str().to_owned())
            .ok_or(FinalSemanticAnalysisError::RecoveredOwner),
        _ => Err(FinalSemanticAnalysisError::InvalidCallableOwner),
    }
}

pub(super) fn inferred_callable_result_schema<C>(
    schema: &crate::callable::CallableSignatureSchema,
    returns: &[ExprId],
    work: &mut C,
    mut close: impl FnMut(ExprId, &mut C) -> Result<TypeKind, FinalSemanticAnalysisError>,
) -> Result<Option<CallableResultSchema>, FinalSemanticAnalysisError>
where
    C: TypeProjectionControl<Error = FinalSemanticAnalysisError>
        + TypeCompatibilityControl<Error = FinalSemanticAnalysisError>,
{
    let Some(declared) = schema.result_schema().value_type() else {
        return Ok(None);
    };
    if !result_schema_has_omitted_function_rows(schema) {
        return Ok(None);
    }
    let mut inferred = None;
    for &owner in returns {
        work.visit_binding()?;
        let actual = close(owner, work)?;
        let result = declared
            .binding_type_with_inferred_effects_with_control(&actual, work)
            .map_err(|error| {
                FinalSemanticAnalysisError::source_type_projection(owner.into(), error)
            })?
            .filter(|result| result != declared)
            .ok_or(FinalSemanticAnalysisError::OpenEffectRow)?;
        if let Some(previous) = &inferred {
            if previous != &result {
                return Err(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner });
            }
        } else {
            inferred = Some(result);
        }
    }
    inferred
        .map(CallableResultSchema::Value)
        .map(Some)
        .ok_or(FinalSemanticAnalysisError::OpenEffectRow)
}

impl Analyzer<'_, '_, '_> {
    pub(super) fn callable_return_owners(
        &self,
        symbol: &arcweft_lang_hir::symbol::CallableSymbol,
    ) -> Result<Vec<ExprId>, FinalSemanticAnalysisError> {
        let module = self.module(symbol.source_item().module())?;
        let item = module
            .resolve_item(symbol.source_item())
            .map_err(|_| FinalSemanticAnalysisError::InvalidCallableOwner)?;
        let body = match (symbol.source_owner(), item.kind()) {
            (HirCallableSourceOwner::Item, HirItemKind::Function(function)) => function.body(),
            (
                HirCallableSourceOwner::ImplFunction { member },
                HirItemKind::Impl(implementation),
            ) => {
                let Some(HirImplMember::Function(function)) =
                    implementation.members().get(usize::from(member))
                else {
                    return Err(FinalSemanticAnalysisError::InvalidCallableOwner);
                };
                let Some(body) = function.body() else {
                    return Err(FinalSemanticAnalysisError::UnsupportedCallableBody {
                        owner: symbol.source_item(),
                    });
                };
                body
            }
            _ => return Err(FinalSemanticAnalysisError::OpenEffectRow),
        };
        let HirFunctionBody::Block {
            statements, tail, ..
        } = body
        else {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        };
        let values = self
            .checked_function_value_sources(
                module,
                (symbol.source_item(), symbol.declaration()),
                statements,
                *tail,
            )
            .map_err(|error| error.into_public(*tail))?;
        // A propagated error supplies only the residual field. Only complete
        // returned values can determine all omitted rows of a result annotation.
        Ok(values
            .into_iter()
            .filter_map(|source| match source {
                crate::final_analysis::model::CallableResultSource::Returned(value) => Some(value),
                _ => None,
            })
            .collect())
    }
}

pub(super) fn result_schema_has_omitted_function_rows(
    schema: &crate::callable::CallableSignatureSchema,
) -> bool {
    schema
        .result_schema()
        .value_type()
        .is_some_and(TypeKind::has_omitted_function_effect_rows)
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "effect trace construction joins the accepted module, scope, staged calls, symbols, modules, and missing effect without a side table"
)]
fn effect_contributions(
    module: &HirModule,
    input: &FinalSemanticAnalysisInput,
    call_authority: &PreparedEffectTraceCallAuthority<'_>,
    root_expressions: &std::collections::BTreeSet<ExprId>,
    prepared_effects: &crate::final_analysis::statement_effects::PreparedExecutionEffectCatalog,
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<super::HirModuleId, &HirModule>,
    missing: &EffectSet,
) -> Result<Vec<EffectContribution>, FinalSemanticAnalysisError> {
    let mut contributions = Vec::new();
    for effect in missing {
        let mut record = |span: SourceSpan, kind| {
            contributions.push(EffectContribution {
                effect: effect.clone(),
                span,
                kind,
            });
        };
        let trace = function_value_effect_trace(
            module,
            input,
            call_authority,
            root_expressions,
            symbols,
            modules,
            effect,
        )?;
        for (owner, checked) in &input.expressions {
            if !root_expressions.contains(owner) {
                continue;
            }
            let expression = module
                .resolve_expr(*owner)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            match expression.kind() {
                HirExprKind::Await(_) if checked.effects().contains(effect) => {
                    record(
                        super::statements::expression_span(module, *owner)?,
                        EffectContributionKind::Await,
                    );
                }
                HirExprKind::Call(call) => {
                    let mut record_call = |kind| -> Result<(), FinalSemanticAnalysisError> {
                        record(super::statements::expression_span(module, *owner)?, kind);
                        Ok(())
                    };
                    if trace.function_value_calls.contains(owner) {
                        record_call(EffectContributionKind::FunctionValueCall(call_label(
                            module, call,
                        )))?;
                    }
                    if trace.returned_calls.contains(owner) {
                        record_call(EffectContributionKind::ReturnedFunction(call_label(
                            module, call,
                        )))?;
                    }
                    if checked.effects().contains(effect)
                        && call_authority
                            .selected_call(*owner)
                            .is_some_and(|call| call.dispatch == EffectTraceCallDispatch::Direct)
                    {
                        record_call(EffectContributionKind::DirectCall(call_label(module, call)))?;
                    }
                }
                _ => {}
            }
        }
        for callback in &trace.callback_closures {
            let callback_module = modules
                .get(&callback.module())
                .copied()
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            let row = prepared_effects
                .closure(*callback)
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            for candidate in row.expressions() {
                let Some(checked) = input
                    .expressions
                    .iter()
                    .find_map(|(owner, checked)| (*owner == candidate).then_some(checked))
                else {
                    return Err(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                        owner: candidate,
                    });
                };
                if !checked.effects().contains(effect) {
                    continue;
                }
                let expression = callback_module
                    .resolve_expr(candidate)
                    .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                let HirExprKind::Call(call) = expression.kind() else {
                    continue;
                };
                record(
                    super::statements::expression_span(callback_module, candidate)?,
                    EffectContributionKind::DirectCall(call_label(callback_module, call)),
                );
            }
        }
        for returned in &trace.returned_closures {
            let returned_module = modules
                .get(&returned.module())
                .copied()
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            let row = prepared_effects
                .closure(*returned)
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            let closure_performs = row.expressions().any(|candidate| {
                input.expressions.iter().any(|(owner, checked)| {
                    *owner == candidate && checked.effects().contains(effect)
                })
            });
            if !closure_performs {
                continue;
            }
            let checked_closure = input
                .expressions
                .iter()
                .find_map(|(owner, checked)| {
                    (*owner == *returned).then(|| match checked.checked_resolution() {
                        Some(super::CheckedExpressionResolution::Closure(closure)) => Some(closure),
                        _ => None,
                    })?
                })
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            for capture in checked_closure.captures() {
                let local = returned_module
                    .resolve_local(capture.local())
                    .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
                let span = source_span(
                    returned_module,
                    HirSourceQuery::Local {
                        owner: capture.local(),
                        role: arcweft_lang_hir::source_index::HirLocalSourceRole::Name,
                    },
                )?;
                record(
                    span,
                    EffectContributionKind::CapturedBinding(local.name().as_str().to_owned()),
                );
            }
        }
    }
    contributions.dedup();
    Ok(contributions)
}

#[derive(Default)]
struct FunctionValueEffectTrace {
    function_value_calls: std::collections::BTreeSet<ExprId>,
    returned_calls: std::collections::BTreeSet<ExprId>,
    callback_closures: std::collections::BTreeSet<ExprId>,
    returned_closures: std::collections::BTreeSet<ExprId>,
}

fn function_value_effect_trace(
    module: &HirModule,
    input: &FinalSemanticAnalysisInput,
    call_authority: &PreparedEffectTraceCallAuthority<'_>,
    root_expressions: &std::collections::BTreeSet<ExprId>,
    symbols: &ProjectSymbolTable,
    modules: &BTreeMap<super::HirModuleId, &HirModule>,
    effect: &super::EffectId,
) -> Result<FunctionValueEffectTrace, FinalSemanticAnalysisError> {
    let mut trace = FunctionValueEffectTrace::default();
    for (owner, checked) in &input.expressions {
        if !root_expressions.contains(owner) || !checked.effects().contains(effect) {
            continue;
        }
        let expression = module
            .resolve_expr(*owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        let HirExprKind::Call(_) = expression.kind() else {
            continue;
        };
        let Some(call) = call_authority.selected_call(*owner) else {
            continue;
        };
        if call.dispatch != EffectTraceCallDispatch::Value {
            continue;
        }
        trace.function_value_calls.insert(*owner);
        let Some(origin) = call.producer else {
            continue;
        };
        let origin_call = call_authority
            .selected_call(origin)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        trace.returned_calls.insert(origin);
        for argument in origin_call.argument_sources {
            let argument_module = modules
                .get(&argument.module())
                .copied()
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            let argument_expression = argument_module
                .resolve_expr(argument)
                .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
            if matches!(argument_expression.kind(), HirExprKind::Closure(_)) {
                trace.callback_closures.insert(argument);
            }
        }
        let CallableCandidateId::Project(declaration) = origin_call.selected else {
            continue;
        };
        let Some(symbol) = symbols.callable(declaration) else {
            return Err(FinalSemanticAnalysisError::InvalidCallableOwner);
        };
        let target_module = modules
            .get(&symbol.source_item().module())
            .copied()
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        let target = target_module
            .resolve_item(symbol.source_item())
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        let HirItemKind::Function(function) = target.kind() else {
            continue;
        };
        let HirFunctionBody::Block { tail, .. } = function.body() else {
            continue;
        };
        if let Some(returned) = returned_closure_expression(target_module, *tail)? {
            trace.returned_closures.insert(returned);
        }
    }
    Ok(trace)
}

fn returned_closure_expression(
    module: &HirModule,
    mut owner: ExprId,
) -> Result<Option<ExprId>, FinalSemanticAnalysisError> {
    loop {
        let expression = module
            .resolve_expr(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        match expression.kind() {
            HirExprKind::Closure(_) => return Ok(Some(owner)),
            HirExprKind::Block(block) => owner = block.tail(),
            HirExprKind::Unit
            | HirExprKind::Literal(_)
            | HirExprKind::Path(_)
            | HirExprKind::EntityReference(_)
            | HirExprKind::LifetimePath(_)
            | HirExprKind::ShortVariant(_)
            | HirExprKind::Placeholder(_)
            | HirExprKind::Tuple(_)
            | HirExprKind::BracketSequence(_)
            | HirExprKind::NumericBracketSequence(_)
            | HirExprKind::ArrayRepeat(_)
            | HirExprKind::Call(_)
            | HirExprKind::ViewBodyApplication(_)
            | HirExprKind::Select(_)
            | HirExprKind::Index(_)
            | HirExprKind::Pipe(_)
            | HirExprKind::Try(_)
            | HirExprKind::Await(_)
            | HirExprKind::Thread(_)
            | HirExprKind::Choice(_)
            | HirExprKind::Range(_)
            | HirExprKind::Record(_)
            | HirExprKind::RecordLiteral(_)
            | HirExprKind::Binary(_)
            | HirExprKind::Borrow(_)
            | HirExprKind::Dereference(_)
            | HirExprKind::Unary(_)
            | HirExprKind::ComputationBlock(_)
            | HirExprKind::NamedBlock(_)
            | HirExprKind::Loop(_)
            | HirExprKind::If(_)
            | HirExprKind::IfLet(_)
            | HirExprKind::Match(_)
            | HirExprKind::AttachedContentApplication(_)
            | HirExprKind::PostfixBracket(_)
            | HirExprKind::Error(_)
            | HirExprKind::ForSynthetic(_) => return Ok(None),
        }
    }
}

fn call_label(
    module: &HirModule,
    call: &arcweft_lang_hir::expr::HirCallInvocation,
) -> Option<String> {
    match call.callee() {
        HirCallCallee::Value { value } => expression_label(module, *value),
        HirCallCallee::UnresolvedDot {
            value_receiver,
            member,
            ..
        } => {
            let mut label = expression_label(module, *value_receiver)?;
            label.push('.');
            label.push_str(member.resolved()?.as_str());
            Some(label)
        }
        HirCallCallee::Associated { member, .. } => Some(member.resolved()?.as_str().to_owned()),
    }
}

fn expression_label(module: &HirModule, owner: ExprId) -> Option<String> {
    let expression = module.resolve_expr(owner).ok()?;
    match expression.kind() {
        HirExprKind::Path(path) => {
            let path = path.as_resolved()?;
            Some(
                path.segments()
                    .iter()
                    .map(|segment| match segment {
                        HirPathSegment::Identifier(name) => name.as_str(),
                        HirPathSegment::ProjectSymbol(name) => name.as_str(),
                    })
                    .collect::<Vec<_>>()
                    .join("."),
            )
        }
        HirExprKind::Select(select) => {
            let target = module.resolve_expr(select.target()).ok()?;
            let HirExprKind::Path(path) = target.kind() else {
                return None;
            };
            let mut label = path
                .as_resolved()?
                .segments()
                .iter()
                .map(|segment| match segment {
                    HirPathSegment::Identifier(name) => name.as_str(),
                    HirPathSegment::ProjectSymbol(name) => name.as_str(),
                })
                .collect::<Vec<_>>()
                .join(".");
            let arcweft_lang_hir::expr::HirSelectedMember::Name(member) = select.member() else {
                return None;
            };
            label.push('.');
            label.push_str(member.as_str());
            Some(label)
        }
        _ => None,
    }
}

impl Analyzer<'_, '_, '_> {
    /// Registration, dialogue checks and projection all require a portable
    /// public identity, even when nothing refers to the declaration yet.
    pub(super) fn validate_character_ids(&self) -> Result<(), FinalSemanticAnalysisError> {
        use arcweft_lang_hir::{item::HirPublicIdOrigin, source_index::HirDeclarationSourceRole};

        for module in self.modules.values().copied() {
            for (owner, item) in module.items() {
                let HirItemKind::Character(character) = item.kind() else {
                    continue;
                };
                let identity = character.header().public_id();
                let Some(id) = identity.resolved() else {
                    return Err(FinalSemanticAnalysisError::RecoveredOwner);
                };
                if let Err(cause) = arcweft_character::id::CharacterId::validate_source(id.as_str())
                {
                    let role = match identity
                        .origin()
                        .ok_or(FinalSemanticAnalysisError::RecoveredOwner)?
                    {
                        HirPublicIdOrigin::DerivedFromName => HirDeclarationSourceRole::Name,
                        HirPublicIdOrigin::Explicit => HirDeclarationSourceRole::PublicId,
                    };
                    return Err(FinalSemanticAnalysisError::InvalidCharacterIdentity {
                        source_span: source_span(
                            module,
                            HirSourceQuery::Item {
                                owner,
                                role: HirItemSourceRole::Declaration(role),
                            },
                        )?,
                        cause,
                    });
                }
            }
        }
        Ok(())
    }

    pub(super) fn analyze_items(
        &self,
        input: &mut FinalSemanticAnalysisInput,
    ) -> Result<(), FinalSemanticAnalysisError> {
        for module in self.modules.values().copied() {
            for (owner, item) in module.items() {
                if item.is_poisoned() {
                    return Err(FinalSemanticAnalysisError::RecoveredOwner);
                }
                let role = item_role(module, owner, item, &self.types, self.facts.expressions())?;
                let effects = match item.kind() {
                    HirItemKind::Flow(flow) => flow
                        .contracts()
                        .iter()
                        .filter_map(|clause| clause.admitted_effect_operands())
                        .flatten()
                        .map(|owner| {
                            let checked = self
                                .facts
                                .expressions()
                                .get(owner)
                                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
                            match checked.checked_resolution() {
                                Some(CheckedExpressionResolution::Effect(effect)) => {
                                    Ok(effect.clone())
                                }
                                _ => Err(FinalSemanticAnalysisError::WrongPayloadFamily),
                            }
                        })
                        .collect::<Result<EffectSet, _>>()?,
                    _ => EffectSet::new(),
                };
                input.push_item(owner, CheckedItem::new(effects, role));
            }
        }
        Ok(())
    }

    pub(super) fn stage_checked_callables(
        &mut self,
    ) -> Result<StagedCheckedCallables, FinalSemanticAnalysisError> {
        self.control.check()?;
        let accepted = Arc::clone(self.catalogs.world.environment().callable_catalog_arc());
        let mut builder = CheckedCallableCatalogBuilder::for_registered(
            Arc::clone(&accepted),
            Arc::clone(self.topology.generation()),
            STANDARD_TRAIT_CATALOG_VERSION,
        )
        .map_err(checked_catalog_error)?;
        let mut bodies = Vec::new();
        let mut effect_expressions = Vec::new();
        for module in self.modules.values().copied() {
            effect_expressions.extend(module_effect_expression_facts(module)?);
        }

        for record in builder
            .registered_records()
            .map_err(checked_catalog_error)?
        {
            self.control.check()?;
            let execution = fixed_record_execution(&record);
            let id = match record.schema().effects() {
                CallableEffectSchema::Fixed(_) => builder
                    .insert_fixed_shell(Arc::clone(&record), execution)
                    .map_err(checked_catalog_error)?,
                CallableEffectSchema::Project { declaration }
                    if matches!(
                        record.id(),
                        CallableCandidateId::Project(candidate) if candidate == declaration
                    ) =>
                {
                    let symbol = self
                        .symbols
                        .callable(declaration)
                        .ok_or(FinalSemanticAnalysisError::InvalidCallableOwner)?;
                    let module = self.module(symbol.source_item().module())?;
                    if symbol.source_snapshot() != module.snapshot_id() {
                        return Err(FinalSemanticAnalysisError::CatalogGenerationMismatch);
                    }
                    match source_callable_shell(module, symbol)? {
                        SourceCallableShell::Body { scope, contract } => {
                            let body_source = scope_span(module, scope)?;
                            let id = builder
                                .insert_body_shell(Arc::clone(&record), *contract, &body_source)
                                .map_err(checked_catalog_error)?;
                            bodies.push(StagedCallableBody {
                                id: id.clone(),
                                module: module.module_id(),
                                item: symbol.source_item(),
                                owner: symbol.declaration().owner(),
                            });
                            id
                        }
                        SourceCallableShell::BodylessTraitRequirement { name } => {
                            let contract = CallableEffectContract::omitted_bodyless_trait(name);
                            builder
                                .insert_bodyless_trait_shell(
                                    Arc::clone(&record),
                                    CheckedCallableExecution::DispatchContract,
                                    contract,
                                )
                                .map_err(checked_catalog_error)?
                        }
                    }
                }
                CallableEffectSchema::Project { .. } | CallableEffectSchema::Detached { .. } => {
                    return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
                }
            };

            if let Some(method) = record.extension_method_name() {
                builder
                    .stage_extension_candidate(method, id)
                    .map_err(checked_catalog_error)?;
            } else if let Some(key) = record.receiver_method_key()
                && !matches!(record.access(), CallableAccess::TraitImplementation)
            {
                builder
                    .stage_method_candidate(&key, id)
                    .map_err(checked_catalog_error)?;
            }
        }

        builder.begin_inference().map_err(checked_catalog_error)?;
        let declarations = super::callable_effect_graph::prepare_declarations(
            &bodies,
            &builder,
            self.catalogs.callable_limits.max_catalog_build_work(),
            self.control,
        )?;
        self.facts
            .initialize_effect_declarations(declarations)
            .map_err(FinalSemanticAnalysisError::from)?;
        Ok(StagedCheckedCallables {
            builder,
            bodies,
            effect_expressions,
            accepted,
        })
    }

    pub(super) fn finish_checked_callables(
        &mut self,
        mut staged: StagedCheckedCallables,
        input: &FinalSemanticAnalysisInput,
        selected: &crate::final_analysis::match_edges::CheckedSelectedExpressionGraph,
        closure_work: &mut CallableEffectClosureWork<'_>,
    ) -> Result<
        (
            Arc<CheckedCallableCatalog>,
            BTreeMap<ItemId, EffectSet>,
            BTreeMap<ItemId, CheckedSuspensionRole>,
            crate::final_analysis::execution_regions::PreparedExecutableSuspensionCatalog,
            crate::effect_row::prepared::PrincipalEffectClosure,
        ),
        FinalSemanticAnalysisError,
    > {
        let prepared_calls = self
            .facts
            .prepared_calls()
            .map_err(FinalSemanticAnalysisError::from)?;
        let fixed_call_effect_rows = prepared_call_execution_rows(prepared_calls, self.control)?;
        let mut prepared_effects =
            crate::final_analysis::statement_effects::prepare_execution_effects(
                crate::final_analysis::statement_effects::PreparedExecutionEffectInput {
                    modules: &self.modules,
                    topology: self.topology.as_ref(),
                    selected,
                    call_effects: &fixed_call_effect_rows,
                    expressions: &input.expressions,
                    statements: &input.statements,
                    control: self.control,
                },
            )?;
        let mut rows = BTreeMap::<CheckedCallableId, EffectRow>::new();
        for body in &staged.bodies {
            self.control.check()?;
            let CheckedCallableDeclaration::Project(declaration) = body.id.declaration() else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            };
            rows.insert(
                body.id.clone(),
                prepared_effects
                    .declaration_effects(declaration)
                    .cloned()
                    .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?,
            );
        }
        let graph = CallableEffectGraph::build(
            &staged.bodies,
            prepared_calls,
            &prepared_effects,
            self.facts.expressions(),
            &staged.builder,
            self.control,
        )?;
        graph.reject_recursive_contracts(self.control)?;
        let mut bounded_call_effect_rows = BTreeMap::new();
        for body in &staged.bodies {
            let contract = staged
                .builder
                .pending_by_id(&body.id)
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?
                .body_contract()
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            if let EffectPermission::Bounded(row) = contract.permission()
                && bounded_call_effect_rows
                    .insert(body.id.clone(), row.clone())
                    .is_some()
            {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            }
        }
        let (effect_declarations, type_observations) = self
            .facts
            .effect_declarations_and_type_observations()
            .map_err(FinalSemanticAnalysisError::from)?;
        let mut observed = crate::types::PreparedTypeEffectRoots::default();
        let mut observe = |owner, ty| {
            observed
                .extend([ty], closure_work)
                .map_err(|error| FinalSemanticAnalysisError::source_type_projection(owner, error))
        };
        for (owner, fact) in &input.expressions {
            fact.visit_types(&mut |ty| observe((*owner).into(), ty))?;
        }
        for decision in type_observations.decisions() {
            if selected.contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Expr(
                decision.owner,
            )) {
                observe(decision.owner.into(), &decision.expected)?;
                observe(decision.owner.into(), &decision.actual)?;
            }
        }
        for (owner, fact) in &input.patterns {
            fact.visit_types(&mut |ty| observe((*owner).into(), ty))?;
        }
        for (owner, fact) in &input.statements {
            fact.visit_types(&mut |ty| observe((*owner).into(), ty))?;
        }
        for (owner, ty) in type_observations.locals() {
            if selected.contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Local(*owner)) {
                observe((*owner).into(), ty)?;
            }
        }
        for owner in selected.capture_sources() {
            if !selected.contains_owner(arcweft_lang_hir::identity::SyntheticOwner::Local(owner)) {
                let ty = type_observations
                    .local(owner)
                    .ok_or(FinalSemanticAnalysisError::LocalTypeUnavailable { owner })?;
                observe(owner.into(), ty)?;
            }
        }
        let type_effects = graph.close_effect_rows(
            &mut rows,
            &bounded_call_effect_rows,
            &staged.builder,
            effect_declarations,
            &observed,
            closure_work,
        )?;
        // Preparation rows were derived within candidate transactions. The
        // complete selected execution graph must independently confirm every
        // surviving prerequisite before any checked catalog is published.
        for (checked, prepared) in self
            .facts
            .prepared_calls()
            .map_err(FinalSemanticAnalysisError::from)?
            .effect_rows()
            .rows()
        {
            if Some(prepared) != rows.get(checked) {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            }
        }
        let mut suspension_rows = staged
            .bodies
            .iter()
            .map(|body| {
                let CheckedCallableDeclaration::Project(declaration) = body.id.declaration() else {
                    return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
                };
                let direct = prepared_effects
                    .declaration_direct_suspension(declaration)
                    .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
                Ok((body.id.clone(), direct))
            })
            .collect::<Result<BTreeMap<_, _>, FinalSemanticAnalysisError>>()?;
        graph.close_suspension_roles(&mut suspension_rows, &prepared_effects, self.control)?;
        let executable_suspensions = graph.close_executable_expression_suspensions(
            &prepared_effects,
            &suspension_rows,
            self.control,
        )?;
        let mut item_suspensions = BTreeMap::new();
        for body in &staged.bodies {
            if body.owner != arcweft_lang_hir::symbol::CallableDeclarationOwner::Function {
                continue;
            }
            let role = if suspension_rows
                .get(&body.id)
                .copied()
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?
            {
                CheckedSuspensionRole::MaySuspend
            } else {
                CheckedSuspensionRole::NonSuspending
            };
            if item_suspensions.insert(body.item, role).is_some() {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            }
        }

        // Body rows remain the authority for validating each callable's own
        // contract. Calls execute the callable's exposed interface instead:
        // an authored upper bound is observable even when this project build
        // can prove that the current body performs fewer effects. Closure
        // latent rows must therefore close project-call edges with exposed
        // rows, exactly like final call applications do.
        let call_effect_rows = staged
            .bodies
            .iter()
            .map(|body| {
                let inferred = rows
                    .get(&body.id)
                    .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
                let contract = staged
                    .builder
                    .pending_by_id(&body.id)
                    .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?
                    .body_contract()
                    .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
                let exposed = match contract.permission() {
                    EffectPermission::UnboundedInference => inferred.clone(),
                    EffectPermission::Bounded(row) => row.clone(),
                };
                Ok((body.id.clone(), exposed))
            })
            .collect::<Result<BTreeMap<_, _>, FinalSemanticAnalysisError>>()?;

        for item in prepared_effects.item_owners().collect::<Vec<_>>() {
            let expressions = prepared_effects
                .item_effect_expressions(item)
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?
                .collect::<Vec<_>>();
            let base = prepared_effects
                .item_effects(item)
                .cloned()
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            let closed = graph.close_selected_expression_effects(
                expressions,
                &base,
                &call_effect_rows,
                self.control,
            )?;
            prepared_effects.replace_item_effects(item, closed)?;
        }

        for body in &staged.bodies {
            self.control.check()?;
            let row = rows
                .get(&body.id)
                .cloned()
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            staged
                .builder
                .assign_inferred_row(&body.id, row)
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            let CheckedCallableDeclaration::Project(declaration) = body.id.declaration() else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            };
            let result_schema = {
                let pending = staged
                    .builder
                    .pending_by_id(&body.id)
                    .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
                let symbol = self
                    .symbols
                    .callable(declaration)
                    .ok_or(FinalSemanticAnalysisError::InvalidCallableOwner)?;
                let schema = pending.record().schema();
                if result_schema_has_omitted_function_rows(schema) {
                    let returns = self.callable_return_owners(symbol)?;
                    inferred_callable_result_schema(
                        schema,
                        &returns,
                        closure_work,
                        |owner, work| {
                            let ty = self
                                .facts
                                .expressions()
                                .get(&owner)
                                .and_then(super::PreparedExpressionFact::value_type)
                                .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable {
                                    owner,
                                })?;
                            let source = staged.builder.constraint_source_owner(&self.topology, owner)
                            .map_err(|error| FinalSemanticAnalysisError::SourceTypeRetention {
                                owner: owner.into(),
                                error: crate::final_analysis::SourceTypeRetentionFailure::Owner(error),
                            })?;
                            let formals =
                                source
                                    .declaration_formals_with_control(work)
                                    .map_err(|error| {
                                        FinalSemanticAnalysisError::source_type_projection(
                                            owner.into(),
                                            error,
                                        )
                                    })?;
                            ty.project_canonical_effects(
                                formals.template_scope(),
                                &type_effects,
                                work,
                            )
                            .map_err(|error| {
                                FinalSemanticAnalysisError::source_type_effect_projection(
                                    owner.into(),
                                    error,
                                )
                            })
                        },
                    )?
                } else {
                    None
                }
            };
            if let Some(prepared) = self
                .facts
                .prepared_calls()?
                .effect_rows()
                .result_schema(&body.id)
                && Some(prepared) != result_schema.as_ref()
            {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            }
            if let Some(result_schema) = result_schema {
                staged
                    .builder
                    .assign_inferred_result_schema(&body.id, result_schema)
                    .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            }
            let suspension = if suspension_rows
                .get(&body.id)
                .copied()
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?
            {
                CheckedSuspensionRole::MaySuspend
            } else {
                CheckedSuspensionRole::NonSuspending
            };
            staged
                .builder
                .assign_suspension_role(&body.id, suspension)
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            let symbol = self
                .symbols
                .callable(declaration)
                .ok_or(FinalSemanticAnalysisError::InvalidCallableOwner)?;
            let execution = source_callable_execution(
                self.module(body.module)?,
                symbol,
                &self.types,
                self.facts.expressions(),
            )?;
            staged
                .builder
                .assign_execution_role(&body.id, execution)
                .map_err(checked_catalog_error)?;
            let control_role = graph.selected_expressions_control_role(
                prepared_effects
                    .declaration_expressions(declaration)
                    .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?,
                prepared_effects.declaration_requires_flow(declaration),
            );
            staged
                .builder
                .assign_control_role(&body.id, control_role)
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            let module = self.module(body.module)?;
            for closure in prepared_effects.closures(declaration) {
                let id = super::CheckedClosureId::from_checked_expression(
                    body.id.clone(),
                    super::statements::expression_span(module, closure.owner())?,
                )
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
                let row = graph.close_selected_expression_effects(
                    closure.effect_expressions(),
                    closure.effects(),
                    &call_effect_rows,
                    self.control,
                )?;
                let suspension = if graph.close_selected_expression_suspension(
                    closure.expressions(),
                    closure.direct_suspension(),
                    &suspension_rows,
                    self.control,
                )? {
                    CheckedSuspensionRole::MaySuspend
                } else {
                    CheckedSuspensionRole::NonSuspending
                };
                let control_role = graph.selected_expressions_control_role(
                    closure.expressions(),
                    closure.requires_flow(),
                );
                staged
                    .builder
                    .insert_closure_row(id, row, suspension, control_role)
                    .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            }
        }
        staged
            .builder
            .begin_validation()
            .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
        for body in &staged.bodies {
            self.control.check()?;
            let contract = staged
                .builder
                .pending_by_id(&body.id)
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?
                .body_contract()
                .cloned()
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            match staged.builder.validate_body_contract(&body.id) {
                Ok(()) => {}
                Err(CheckedCallableCatalogBuildError::EffectSubset(error)) => {
                    let EffectSubsetError::MissingEffects { missing } = *error else {
                        return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
                    };
                    let module = self.module(body.module)?;
                    let call_authority = PreparedEffectTraceCallAuthority::new(
                        self.facts
                            .prepared_calls()
                            .map_err(FinalSemanticAnalysisError::from)?,
                    );
                    let CheckedCallableDeclaration::Project(declaration) = body.id.declaration()
                    else {
                        return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
                    };
                    let root_expressions = prepared_effects
                        .declaration_effect_expressions(declaration)
                        .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?
                        .collect::<std::collections::BTreeSet<_>>();
                    return Err(FinalSemanticAnalysisError::EffectUpperBoundExceeded {
                        owner: body.item,
                        callable: callable_label(module, body.item)?,
                        contributions: effect_contributions(
                            module,
                            input,
                            &call_authority,
                            &root_expressions,
                            &prepared_effects,
                            self.symbols,
                            &self.modules,
                            &missing,
                        )?
                        .into_boxed_slice(),
                        missing,
                        contract_source: contract.source().anchor().clone(),
                    });
                }
                Err(_) => return Err(FinalSemanticAnalysisError::CheckedCallableCatalog),
            }
        }
        self.validate_flow_effect_bounds(input, &prepared_effects)?;
        let closed_flow_effects = input
            .items
            .iter()
            .filter(|(_, item)| matches!(item.role(), CheckedItemRole::Flow { .. }))
            .map(|(owner, item)| {
                let actual = prepared_effects
                    .item_effects(*owner)
                    .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?
                    .closed_value()
                    .ok_or(FinalSemanticAnalysisError::OpenEffectRow)?;
                // Preserve authored scopes and unused permissions. Only body
                // effects not already covered by that bound need publication
                // (all inferred effects, or implicit control.suspend).
                Ok((
                    *owner,
                    item.effects()
                        .union(&actual.effects_not_covered_by(item.effects())),
                ))
            })
            .collect::<Result<BTreeMap<_, _>, FinalSemanticAnalysisError>>()?;
        let checked = staged
            .builder
            .finish()
            .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
        checked
            .validate_registered_authority(
                staged.accepted.as_ref(),
                self.topology.generation().as_ref(),
            )
            .map_err(|_| FinalSemanticAnalysisError::CatalogGenerationMismatch)?;
        Ok((
            checked,
            closed_flow_effects,
            item_suspensions,
            executable_suspensions,
            type_effects,
        ))
    }

    /// A Flow is statement-oriented. A reachable end contributes Unit, even
    /// when another arm returns, transfers to another Flow, or diverges.
    pub(super) fn validate_flow_completions(&self) -> Result<(), FinalSemanticAnalysisError> {
        for module in self.modules.values().copied() {
            for (owner, item) in module.items() {
                self.control.check()?;
                let HirItemKind::Flow(flow) = item.kind() else {
                    continue;
                };
                let Some(result) = flow.result().authored_type() else {
                    continue;
                };
                let ty = self
                    .types
                    .get(&result)
                    .ok_or(FinalSemanticAnalysisError::TypeResolutionFailed { owner: result })?;
                if matches!(ty, TypeKind::Unit) {
                    continue;
                }
                let completion = self
                    .flow_body_completion(module, flow.body())
                    .map_err(|error| error.into_public_at(None))?;
                if completion.continues() {
                    return Err(FinalSemanticAnalysisError::FlowFallsThrough {
                        witness: completion
                            .witness()
                            .map(|(query, message)| {
                                source_span(module, query).map(|span| (span, message))
                            })
                            .transpose()?,
                        expected: ty.source_label(),
                        end: source_span(
                            module,
                            HirSourceQuery::Item {
                                owner,
                                role: HirItemSourceRole::Flow(HirFlowSourceRole::BodyClose),
                            },
                        )?,
                        declaration: source_span(
                            module,
                            HirSourceQuery::Type {
                                owner: result,
                                role: arcweft_lang_hir::source_index::HirTypeSourceRole::Whole,
                            },
                        )?,
                    });
                }
            }
        }
        Ok(())
    }

    /// Validates authored Flow effect upper bounds after selected calls and
    /// their body effects have closed. Flows are structural execution owners
    /// rather than ordinary callable symbols, so they do not enter the checked
    /// callable catalog. Their bodies nevertheless consume the same final
    /// expression effects and typed effect identities as ordinary functions.
    fn validate_flow_effect_bounds(
        &self,
        input: &FinalSemanticAnalysisInput,
        prepared_effects: &crate::final_analysis::statement_effects::PreparedExecutionEffectCatalog,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let call_authority = PreparedEffectTraceCallAuthority::new(
            self.facts
                .prepared_calls()
                .map_err(FinalSemanticAnalysisError::from)?,
        );
        for module in self.modules.values().copied() {
            for (owner, item) in module.items() {
                self.control.check()?;
                let HirItemKind::Flow(flow) = item.kind() else {
                    continue;
                };
                let Some(contract_source) = flow
                    .contracts()
                    .iter()
                    .enumerate()
                    .find_map(|(ordinal, clause)| {
                        matches!(clause, HirFlowContractClause::Effects(_)).then_some(ordinal)
                    })
                    .map(|ordinal| {
                        let ordinal = u16::try_from(ordinal)
                            .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?;
                        source_span(
                            module,
                            HirSourceQuery::Item {
                                owner,
                                role: HirItemSourceRole::Flow(HirFlowSourceRole::ContractClause {
                                    ordinal,
                                    part: HirFlowContractSourcePart::Whole,
                                }),
                            },
                        )
                    })
                    .transpose()?
                else {
                    // An omitted Flow effects clause means body inference,
                    // exactly like an omitted ordinary-function clause.
                    continue;
                };
                let mut permitted = input
                    .items
                    .iter()
                    .find_map(|(candidate, checked)| {
                        (*candidate == owner).then_some(checked.effects())
                    })
                    .ok_or(FinalSemanticAnalysisError::MissingFact {
                        family: super::SemanticFactFamily::Item,
                    })?
                    .clone();
                permitted.insert(EffectId::control_suspend());
                let actual = prepared_effects
                    .item_effects(owner)
                    .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?
                    .closed_value()
                    .ok_or(FinalSemanticAnalysisError::OpenEffectRow)?;
                let missing = actual.effects_not_covered_by(&permitted);
                if missing.is_empty() {
                    continue;
                }
                let root_expressions = prepared_effects
                    .item_effect_expressions(owner)
                    .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?
                    .collect::<std::collections::BTreeSet<_>>();
                return Err(FinalSemanticAnalysisError::EffectUpperBoundExceeded {
                    owner,
                    callable: callable_label(module, owner)?,
                    contributions: effect_contributions(
                        module,
                        input,
                        &call_authority,
                        &root_expressions,
                        prepared_effects,
                        self.symbols,
                        &self.modules,
                        &missing,
                    )?
                    .into_boxed_slice(),
                    missing,
                    contract_source,
                });
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn freeze_checked_callables(
        &mut self,
        input: &FinalSemanticAnalysisInput,
        selected: &crate::final_analysis::match_edges::CheckedSelectedExpressionGraph,
    ) -> Result<Arc<CheckedCallableCatalog>, FinalSemanticAnalysisError> {
        let staged = self.stage_checked_callables()?;
        let mut work = CallableEffectClosureWork::new(
            self.catalogs.callable_limits.max_catalog_build_work(),
            self.control,
        );
        self.finish_checked_callables(staged, input, selected, &mut work)
            .map(|(catalog, _, _, _, _)| catalog)
    }
}

pub(super) enum SourceCallableShell {
    Body {
        scope: ScopeId,
        contract: Box<CallableEffectContract>,
    },
    BodylessTraitRequirement {
        name: SourceSpan,
    },
}

pub(super) fn checked_catalog_error<E>(_: E) -> FinalSemanticAnalysisError {
    FinalSemanticAnalysisError::CheckedCallableCatalog
}

fn fixed_record_execution(record: &crate::callable::CallableRecord) -> CheckedCallableExecution {
    if record
        .method_role()
        .is_some_and(CallableMethodRole::is_dispatch_contract)
    {
        CheckedCallableExecution::DispatchContract
    } else {
        CheckedCallableExecution::Runtime(CheckedFunctionExecution::DirectFrame)
    }
}

fn module_effect_expression_facts(
    module: &HirModule,
) -> Result<Vec<(ExprId, super::PreparedResolvedExpression)>, FinalSemanticAnalysisError> {
    let mut facts = Vec::new();
    for (_, item) in module.items() {
        for effect in item.kind().effect_expression_roots() {
            facts.extend(checked_effect_expression(module, effect)?.1);
        }
    }
    Ok(facts)
}

fn source_callable_shell(
    module: &HirModule,
    symbol: &arcweft_lang_hir::symbol::CallableSymbol,
) -> Result<SourceCallableShell, FinalSemanticAnalysisError> {
    let item = module
        .resolve_item(symbol.source_item())
        .map_err(|_| FinalSemanticAnalysisError::InvalidCallableOwner)?;
    let inferred_body = |scope| {
        let anchor = scope_span(module, scope)?;
        let contract =
            CallableEffectContract::body_inference(anchor, EffectSet::new(), Box::new([]))
                .map_err(checked_catalog_error)?;
        Ok(SourceCallableShell::Body {
            scope,
            contract: Box::new(contract),
        })
    };
    if symbol.owner() == arcweft_lang_hir::symbol::CallableDeclarationOwner::View {
        return view_source_callable_shell(module, symbol, item);
    }
    match (symbol.source_owner(), item.kind()) {
        (HirCallableSourceOwner::Item, HirItemKind::Flow(flow)) => inferred_body(flow.body_scope()),
        (HirCallableSourceOwner::Item, HirItemKind::Function(function)) => match function.body() {
            HirFunctionBody::Block { scope, .. } => {
                function_effect_contract(module, symbol.source_item(), function, *scope)
            }
            HirFunctionBody::Error(_) => Err(FinalSemanticAnalysisError::RecoveredOwner),
        },
        (HirCallableSourceOwner::Item, HirItemKind::Predicate(predicate)) => {
            match predicate.body() {
                HirPredicateBody::Expression { scope, .. }
                | HirPredicateBody::Block { scope, .. } => inferred_body(*scope),
                HirPredicateBody::Error { .. } => Err(FinalSemanticAnalysisError::RecoveredOwner),
            }
        }
        (HirCallableSourceOwner::Item, HirItemKind::Proof(proof)) => match proof.body() {
            HirProofBody::Expression { scope, .. } | HirProofBody::Block { scope, .. } => {
                inferred_body(*scope)
            }
            HirProofBody::Error { .. } => Err(FinalSemanticAnalysisError::RecoveredOwner),
        },
        (HirCallableSourceOwner::TraitFunction { member }, HirItemKind::Trait(trait_item)) => {
            let Some(HirTraitMember::Function(function)) =
                trait_item.members().get(usize::from(member))
            else {
                return Err(FinalSemanticAnalysisError::InvalidCallableOwner);
            };
            if function.body().is_some() {
                return Err(FinalSemanticAnalysisError::UnsupportedCallableBody {
                    owner: symbol.source_item(),
                });
            }
            Ok(SourceCallableShell::BodylessTraitRequirement {
                name: symbol.name_span().clone(),
            })
        }
        (HirCallableSourceOwner::ImplFunction { member }, HirItemKind::Impl(impl_item)) => {
            let Some(HirImplMember::Function(function)) =
                impl_item.members().get(usize::from(member))
            else {
                return Err(FinalSemanticAnalysisError::InvalidCallableOwner);
            };
            let Some(HirFunctionBody::Block { scope, .. }) = function.body() else {
                return Err(FinalSemanticAnalysisError::UnsupportedCallableBody {
                    owner: symbol.source_item(),
                });
            };
            inferred_body(*scope)
        }
        _ => Err(FinalSemanticAnalysisError::InvalidCallableOwner),
    }
}

fn view_source_callable_shell(
    module: &HirModule,
    symbol: &arcweft_lang_hir::symbol::CallableSymbol,
    item: &HirItem,
) -> Result<SourceCallableShell, FinalSemanticAnalysisError> {
    let (HirCallableSourceOwner::ViewItem, HirItemKind::View(view)) =
        (symbol.source_owner(), item.kind())
    else {
        return Err(FinalSemanticAnalysisError::InvalidCallableOwner);
    };
    let anchor = scope_span(module, view.callable_scope())?;
    let contract = CallableEffectContract::body_inference(anchor, EffectSet::new(), Box::new([]))
        .map_err(checked_catalog_error)?;
    Ok(SourceCallableShell::Body {
        scope: view.callable_scope(),
        contract: Box::new(contract),
    })
}

fn source_callable_execution(
    module: &HirModule,
    symbol: &arcweft_lang_hir::symbol::CallableSymbol,
    types: &BTreeMap<TypeId, TypeKind>,
    expressions: &BTreeMap<ExprId, super::PreparedExpressionFact>,
) -> Result<CheckedCallableExecution, FinalSemanticAnalysisError> {
    let item = module
        .resolve_item(symbol.source_item())
        .map_err(|_| FinalSemanticAnalysisError::InvalidCallableOwner)?;
    let (body, result) = match (symbol.source_owner(), item.kind()) {
        (HirCallableSourceOwner::Item, HirItemKind::Function(function)) => {
            (function.body(), function.return_type())
        }
        (HirCallableSourceOwner::ImplFunction { member }, HirItemKind::Impl(implementation)) => {
            let Some(HirImplMember::Function(function)) =
                implementation.members().get(usize::from(member))
            else {
                return Err(FinalSemanticAnalysisError::InvalidCallableOwner);
            };
            (
                function
                    .body()
                    .ok_or(FinalSemanticAnalysisError::UnsupportedCallableBody {
                        owner: symbol.source_item(),
                    })?,
                function.return_type(),
            )
        }
        (
            HirCallableSourceOwner::Item,
            HirItemKind::Flow(_) | HirItemKind::Predicate(_) | HirItemKind::Proof(_),
        ) => {
            return Ok(CheckedCallableExecution::Runtime(
                CheckedFunctionExecution::DirectFrame,
            ));
        }
        (HirCallableSourceOwner::ViewItem, HirItemKind::View(_)) => {
            return Ok(CheckedCallableExecution::RetainedView);
        }
        _ => return Err(FinalSemanticAnalysisError::InvalidCallableOwner),
    };
    let roles = function_body_roles(module, body, expressions)?;
    checked_function_execution(symbol.source_item(), result, types, roles.yields)
        .map(CheckedCallableExecution::Runtime)
}

fn item_role(
    module: &HirModule,
    owner: ItemId,
    item: &HirItem,
    types: &BTreeMap<TypeId, TypeKind>,
    expressions: &BTreeMap<ExprId, super::PreparedExpressionFact>,
) -> Result<CheckedItemRole, FinalSemanticAnalysisError> {
    let direct_body = match item.kind() {
        HirItemKind::Flow(flow) => Some(flow.body().try_body_projection()),
        HirItemKind::Predicate(predicate) => Some(predicate.body().try_body_projection()),
        HirItemKind::Proof(proof) => Some(proof.body().try_body_projection()),
        _ => None,
    };
    if let Some(body) = direct_body {
        let body = body.map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?;
        if let Some(statement) = execution_body_roles(module, &body, expressions)?.first_yield {
            return Err(FinalSemanticAnalysisError::YieldOutsideGenerator {
                owner: statement,
                container: owner,
                source_span: source_span(
                    module,
                    HirSourceQuery::Stmt {
                        owner: statement,
                        role: arcweft_lang_hir::source_index::HirStmtSourceRole::Whole,
                    },
                )?,
            });
        }
    }
    Ok(match item.kind() {
        HirItemKind::Module(_) => CheckedItemRole::Module,
        HirItemKind::Use(_) => CheckedItemRole::Use,
        HirItemKind::Flow(flow) => CheckedItemRole::Flow {
            identity: flow.identity().clone(),
        },
        HirItemKind::Function(function) => {
            let roles = function_body_roles(module, function.body(), expressions)?;
            let execution =
                checked_function_execution(owner, function.return_type(), types, roles.yields)?;
            CheckedItemRole::Function {
                execution,
                suspension: if roles.suspension {
                    CheckedSuspensionRole::MaySuspend
                } else {
                    CheckedSuspensionRole::NonSuspending
                },
            }
        }
        HirItemKind::Predicate(_) => CheckedItemRole::Predicate,
        HirItemKind::Proof(_) => CheckedItemRole::Proof,
        HirItemKind::Trait(_) => CheckedItemRole::Trait,
        HirItemKind::Impl(_) => CheckedItemRole::Impl,
        HirItemKind::Enum(_) => CheckedItemRole::Enum,
        HirItemKind::Struct(_) => CheckedItemRole::Struct,
        HirItemKind::TypeAlias(_) => CheckedItemRole::TypeAlias,
        HirItemKind::Resource(_) => CheckedItemRole::Resource,
        HirItemKind::Character(_) => CheckedItemRole::Character,
        HirItemKind::View(_) => CheckedItemRole::View,
        HirItemKind::Action(_) => CheckedItemRole::Action,
        HirItemKind::Activity(_) => CheckedItemRole::Activity,
        HirItemKind::Signal(signal) => {
            let observable = signal.observable_type();
            if types
                .get(&observable)
                .and_then(TypeKind::signal_observable)
                .is_none()
            {
                return Err(FinalSemanticAnalysisError::SignalObservableType {
                    owner: observable,
                    source_span: source_span(
                        module,
                        HirSourceQuery::Type {
                            owner: observable,
                            role: arcweft_lang_hir::source_index::HirTypeSourceRole::Whole,
                        },
                    )?,
                });
            }
            CheckedItemRole::Signal
        }
        HirItemKind::Metric(_) => CheckedItemRole::Metric,
        HirItemKind::Layer(_) => CheckedItemRole::Layer,
        HirItemKind::Entry(_) => CheckedItemRole::Entry,
        HirItemKind::ExternCapability(_) => CheckedItemRole::ExternCapability,
        HirItemKind::Test(_) => CheckedItemRole::Test,
        HirItemKind::Bench(_) => CheckedItemRole::Bench,
        HirItemKind::Style(_) => CheckedItemRole::Style,
        HirItemKind::Error(_) => return Err(FinalSemanticAnalysisError::RecoveredOwner),
    })
}

pub(super) struct ExecutionBodyRoles {
    pub(super) yields: u32,
    first_yield: Option<super::StmtId>,
    suspension: bool,
}

pub(super) fn function_body_roles(
    module: &HirModule,
    body: &HirFunctionBody,
    expressions: &BTreeMap<ExprId, super::PreparedExpressionFact>,
) -> Result<ExecutionBodyRoles, FinalSemanticAnalysisError> {
    let body = body
        .try_body_projection()
        .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?;
    execution_body_roles(module, &body, expressions)
}

fn execution_body_roles(
    module: &HirModule,
    body: &HirBodyProjection,
    expressions: &BTreeMap<ExprId, super::PreparedExpressionFact>,
) -> Result<ExecutionBodyRoles, FinalSemanticAnalysisError> {
    let mut fold = ExecutionBodyRoleFold {
        module,
        expressions,
        statements: std::collections::BTreeSet::new(),
        visited_expressions: std::collections::BTreeSet::new(),
        yields: 0,
        first_yield: None,
        suspension: false,
    };
    fold.fold_body(body)?;
    Ok(ExecutionBodyRoles {
        yields: fold.yields,
        first_yield: fold.first_yield,
        suspension: fold.suspension,
    })
}

/// Typed execution traversal shared by generator classification and direct
/// frame admission. It follows the same eager/latent boundaries as the final
/// expression/statement effect fold and never infers membership from scopes.
struct ExecutionBodyRoleFold<'a> {
    module: &'a HirModule,
    expressions: &'a BTreeMap<ExprId, super::PreparedExpressionFact>,
    statements: std::collections::BTreeSet<super::StmtId>,
    visited_expressions: std::collections::BTreeSet<ExprId>,
    yields: u32,
    first_yield: Option<super::StmtId>,
    suspension: bool,
}

impl ExecutionBodyRoleFold<'_> {
    fn fold_body(&mut self, body: &HirBodyProjection) -> Result<(), FinalSemanticAnalysisError> {
        for edge in body.children() {
            match edge.child() {
                HirBodyChild::Expression(owner) => self.fold_expression(owner)?,
                HirBodyChild::Statement(owner) => self.fold_statement(owner)?,
            }
        }
        Ok(())
    }

    fn fold_statement(&mut self, owner: super::StmtId) -> Result<(), FinalSemanticAnalysisError> {
        if !self.statements.insert(owner) {
            return Ok(());
        }
        let statement = self
            .module
            .resolve_stmt(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if statement.is_poisoned() {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        }
        let kind = statement.kind();
        match kind {
            HirStmtKind::Yield { .. } => {
                self.first_yield.get_or_insert(owner);
                self.yields = self
                    .yields
                    .checked_add(1)
                    .ok_or(FinalSemanticAnalysisError::AccountingOverflow)?;
                self.suspension = true;
            }
            HirStmtKind::Wait { .. } => self.suspension = true,
            HirStmtKind::Assertion { .. }
            | HirStmtKind::Let { .. }
            | HirStmtKind::Assign { .. }
            | HirStmtKind::LetElse { .. }
            | HirStmtKind::Return { .. }
            | HirStmtKind::Out { .. }
            | HirStmtKind::Goto { .. }
            | HirStmtKind::Defer { .. }
            | HirStmtKind::Signal { .. }
            | HirStmtKind::LifetimeSet { .. }
            | HirStmtKind::On { .. }
            | HirStmtKind::CancelRule { .. }
            | HirStmtKind::UnsafeLifetime { .. }
            | HirStmtKind::Choice { .. }
            | HirStmtKind::If(_)
            | HirStmtKind::IfLet(_)
            | HirStmtKind::Match(_)
            | HirStmtKind::While(_)
            | HirStmtKind::WhileLet(_)
            | HirStmtKind::For(_)
            | HirStmtKind::Close { .. }
            | HirStmtKind::Select(_)
            | HirStmtKind::SourceLocale(_)
            | HirStmtKind::Scope(_)
            | HirStmtKind::Include(_)
            | HirStmtKind::Break { .. }
            | HirStmtKind::Continue { .. }
            | HirStmtKind::Expression { .. }
            | HirStmtKind::ProofCall { .. } => {}
            HirStmtKind::Error => return Err(FinalSemanticAnalysisError::RecoveredOwner),
        }
        for edge in kind
            .try_child_edges()
            .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?
        {
            match edge.child() {
                HirStatementChild::Expression(owner) => self.fold_expression(owner)?,
                HirStatementChild::Statement(owner)
                    if !matches!(edge.role(), HirStatementChildRole::BodyItem { .. }) =>
                {
                    self.fold_statement(owner)?;
                }
                HirStatementChild::Statement(_)
                | HirStatementChild::Pattern(_)
                | HirStatementChild::Type(_)
                | HirStatementChild::Local(_) => {}
            }
        }
        for body in kind
            .body_projections()
            .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?
        {
            if body.role() != &HirStatementBodyRole::On {
                self.fold_body(body.projection())?;
            }
        }
        Ok(())
    }

    fn fold_expression(&mut self, owner: ExprId) -> Result<(), FinalSemanticAnalysisError> {
        if !self.visited_expressions.insert(owner) {
            return Ok(());
        }
        let expression = self
            .module
            .resolve_expr(owner)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if expression.is_poisoned() {
            return Err(FinalSemanticAnalysisError::RecoveredOwner);
        }
        let kind = expression.kind();
        if matches!(kind, HirExprKind::Await(_)) {
            self.suspension = true;
        }
        let latent_callable = matches!(kind, HirExprKind::Closure(_))
            || matches!(
                self.expressions
                    .get(&owner)
                    .and_then(super::PreparedExpressionFact::checked_resolution),
                Some(super::CheckedExpressionResolution::ImplicitCallable(_))
            );
        let independent_computation = matches!(
            kind,
            HirExprKind::ComputationBlock(expression)
                if matches!(
                    expression.kind(),
                    HirComputationBlockKind::Seq | HirComputationBlockKind::Stream
                )
        );
        for edge in kind
            .try_child_edges()
            .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?
        {
            if matches!(
                edge.role(),
                HirExpressionChildRole::PostfixIndexCandidate
                    | HirExpressionChildRole::PostfixDialogueCandidate
            ) {
                let selected = self
                    .expressions
                    .get(&owner)
                    .and_then(super::PreparedExpressionFact::selected_postfix_candidate)
                    .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
                if edge.child() != selected {
                    continue;
                }
            }
            if edge.ownership() != HirExpressionChildOwnership::Owning
                || matches!(edge.role(), HirExpressionChildRole::ClosureBody)
                || latent_callable
                || independent_computation
            {
                continue;
            }
            self.fold_expression(edge.child())?;
        }
        if let Some(body) = kind
            .try_body_projection()
            .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?
            && !matches!(kind, HirExprKind::Thread(_))
            && !latent_callable
            && !independent_computation
        {
            self.fold_body(&body)?;
        }
        if matches!(kind, HirExprKind::Await(_)) {
            for edge in kind
                .expression_owned_child_edges()
                .map_err(|_| FinalSemanticAnalysisError::RecoveredOwner)?
            {
                match edge.child() {
                    HirExpressionOwnedChild::Pattern(_) => {}
                    HirExpressionOwnedChild::Statement(owner) => self.fold_statement(owner)?,
                    HirExpressionOwnedChild::Body(edge) => match edge.child() {
                        HirBodyChild::Expression(owner) => self.fold_expression(owner)?,
                        HirBodyChild::Statement(owner) => self.fold_statement(owner)?,
                    },
                }
            }
        }
        Ok(())
    }
}

fn checked_function_execution(
    owner: ItemId,
    return_type: Option<TypeId>,
    types: &BTreeMap<TypeId, TypeKind>,
    yield_count: u32,
) -> Result<CheckedFunctionExecution, FinalSemanticAnalysisError> {
    if yield_count == 0 {
        return Ok(CheckedFunctionExecution::DirectFrame);
    }
    let return_type = return_type
        .and_then(|id| types.get(&id))
        .ok_or(FinalSemanticAnalysisError::InvalidFunctionExecution { owner })?;
    let TypeKind::Stream { item, error } = return_type else {
        return Err(FinalSemanticAnalysisError::InvalidFunctionExecution { owner });
    };
    Ok(CheckedFunctionExecution::StreamFactory {
        item: (**item).clone(),
        error: (**error).clone(),
        own_scope_yields: yield_count,
    })
}
