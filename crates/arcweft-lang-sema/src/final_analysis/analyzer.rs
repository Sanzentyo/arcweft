//! Sole production construction path for [`FinalSemanticAnalysis`].
//!
//! This pass consumes the exact, accepted arena inventories.  It never opens
//! source text, constructs a detached HIR, or publishes a partial report.

use super::prepared::PreparedResolvedExpression;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
};

use arcweft_lang_hir::{
    dialogue_application::{HirPostfixBracket, HirPostfixBracketCandidates},
    expr::{
        HirAssociatedSeparator, HirAwaitBranchKind, HirBinaryOp, HirBorrowKind, HirCallArgument,
        HirCallCallee, HirCallInvocation, HirCallValue, HirChoiceCompactAction, HirChoiceItem,
        HirComputationBlockKind, HirExpr, HirExprKind, HirRecordField, HirSelectedMember,
        HirUnaryOp,
    },
    identity::{
        ExprId, HirModuleId, ItemId, LocalId, PatternId, ScopeId, StmtId, SyntheticOwner, TypeId,
    },
    item::{
        HirFlowContractClause, HirFunctionBody, HirFunctionItem, HirGenericParameter,
        HirImplMember, HirItem, HirItemKind, HirPredicateBody, HirProofBody, HirStyleBodyItem,
        HirTraitMember,
    },
    leaf::{
        HirFloatLiteral, HirFloatWidth, HirIdRef, HirIntegerLiteral, HirLiteral, HirName,
        HirPathRoot, HirPathSegment,
    },
    module::HirModule,
    pattern::{
        HirPatternBinding, HirPatternField, HirPatternKind, HirPatternRecordPath,
        HirPatternSequenceRest, HirVariantPattern, HirVariantPatternHead,
        HirVariantPatternHeadValue, HirVariantPatternName, HirVariantPatternPayload,
    },
    project::{HirAnalysisProjectView, HirProjectEvaluationTopology, HirProjectView},
    scope::{HirScopeKind, HirScopeOwner, LocalLookup},
    source_index::{
        HirCallArgumentSourcePart, HirCallableEffectSourcePart, HirCallableSourceOwner,
        HirCallableSourceRole, HirExprSourceRole, HirFlowContractSourcePart, HirFlowSourceRole,
        HirItemSourceRole, HirPatternSourceRole, HirScopeSourceRole, HirSourcePresence,
        HirSourceQuery, HirSourceSite, HirTypeSourceRole,
    },
    stmt::{HirAssertionMode, HirStmtKind},
    symbol::{
        CallableDeclarationKey, CallableDeclarationOwner, ProjectSymbolTable, ProjectTypeTarget,
        ProjectValueLookup, ResolvedProjectSymbol,
        nominal::{ProjectNominalBody, ProjectNominalDeclaration},
    },
    type_ref::HirTypeKind,
};
use arcweft_lang_syntax::{ast::module_path::ModuleSegment, reference::BorrowKind};
use arcweft_source::SourceSpan;

use crate::{
    assertion::AssertionContext,
    callable::{
        CallCalleeClassificationFact, CallResolverAuthority, CallResolverContext,
        CallResolverRequest, CallTargetFacts, CallableAccess, CallableAuthorityRank,
        CallableCandidateId, CallableEffectContract, CallableEffectSchema, CallableGroupIndex,
        CallableInstantiation, CallableMethodRole, CharacterOwnerSource,
        CheckedCallArgumentSlotSource, CheckedCallableCatalog, CheckedCallableCatalogBuildError,
        CheckedCallableCatalogBuilder, CheckedCallableDeclaration, CheckedCallableExecution,
        CheckedCallableId, CheckedClosureId, EffectClauseSource, EffectItemSource,
        FinalCallCalleeFacts, MappedCallArgumentSlot, PreparedResolvedCallable, ResolveCallOutcome,
        ResolvedCallTarget, ResolvedCharacterOwner, ResolverWork, STANDARD_TRAIT_CATALOG_VERSION,
        map_call_arguments, prepare_final_call_callee, prepare_language_free_dot_path,
        resolve_call_target,
    },
    callable::{
        CallableLimits, CallableValidator, PRODUCTION_CALLABLE_LIMITS, SpreadArgumentPolicy,
    },
    effect_row::{EffectRow, EffectSubsetError, EffectSubstitution},
    effects::{EffectId, EffectSet},
    env::{EnumVariantPayload, EnvironmentEnumSchema, TypeCheckEnv},
    nominal::{
        BuiltinTypeConstructor, GenericTypeBinding, GenericTypeScope, NominalResolutionLimits,
        ResolvedTypeRefOutcome, SelfTypeScope, TypeNameResolution, TypeResolutionFailure,
        TypeResolutionInput, TypeResolutionReport, TypeSourceEvidence, resolve_type_ref,
    },
    registration::RegisteredSemanticWorld,
    semantic_coordinate::{AcceptedSemanticRootCatalog, SemanticCoordinateIndex},
    types::{
        ArrayLength, CharacterDialogueCharacterType, EntityKind, GenericParameterOwnerId,
        GenericTypeParameterId, ProjectNominalType, TypeKind,
    },
};

use super::{
    CandidateFactTransactionViolation, CharacterDialogueFieldCoordinate,
    CharacterDialoguePatchContext, CheckedAssertionDisposition, CheckedAwait,
    CheckedAwaitPendingObserver, CheckedBinding, CheckedBindingRole,
    CheckedCharacterDialogueFactory, CheckedCharacterDialoguePatch,
    CheckedCharacterDialoguePatchField, CheckedCharacterDialogueReconfigure,
    CheckedCharacterDialogueTarget, CheckedChoice, CheckedChoiceGoto, CheckedChoicePlan,
    CheckedChoicePlanItem, CheckedChoicePlanKey, CheckedClosure, CheckedDialogueEffectSiteOrdinal,
    CheckedDialogueEffectTrigger, CheckedExpression, CheckedExpressionResolution,
    CheckedFunctionExecution, CheckedItem, CheckedItemRole, CheckedIteration,
    CheckedIteratorFamily, CheckedPatchOperation, CheckedPattern, CheckedPatternResolution,
    CheckedProjectCallable, CheckedProjectItem, CheckedSelectResolution, CheckedStageLook,
    CheckedSuspensionRole, CheckedSuspensionStatement, CheckedTraitConformance,
    CheckedTraitIdentity, CheckedTrigger, CheckedTryCarrier, CheckedTypeSelection,
    CheckedTypedBinding, CheckedValueResolution, CheckedViewCall, FinalSemanticAnalysis,
    FinalSemanticAnalysisControl, FinalSemanticAnalysisError, FinalSemanticAnalysisInput,
    PhysicalArgumentEvaluationKind, PhysicalCandidateArgumentEvaluation, PostfixBracketResolution,
    PreparedAssignmentStatement, PreparedDialogueApplication, PreparedDialogueEffectPlan,
    PreparedDialogueEffectSite, PreparedEntryExpression, PreparedEntryReference,
    PreparedExpressionFact, PreparedExpressionShell, PreparedImplicitCallableBody,
    PreparedOwnerBoundExpression, PreparedOwnerBoundResolution, PreparedPatternFact,
    PreparedStatementPayload, PreparedTryBoundary, PreparedVariantCaseSeed,
    PreparedVariantExpression, PreparedVariantOwnerSeed, PreparedVariantPattern,
    ProjectHirSymbolLookupError, ProjectSymbolResolutionError, RecursiveCallableContractEdge,
    RegisteredSemanticValueId, SemanticFactFamily,
};

/// Immutable catalogs used by the one accepted semantic pass.
#[derive(Clone, Copy)]
pub struct FinalSemanticCatalogs<'a> {
    world: &'a RegisteredSemanticWorld,
    callable_limits: CallableLimits,
}

impl<'a> FinalSemanticCatalogs<'a> {
    /// Creates the production catalog bundle with the compiled inclusive call
    /// limits.  The analyzer validates the exact symbol/world lease before it
    /// performs any work.
    pub const fn production(world: &'a RegisteredSemanticWorld) -> Self {
        Self {
            world,
            callable_limits: PRODUCTION_CALLABLE_LIMITS,
        }
    }

    pub const fn world(self) -> &'a RegisteredSemanticWorld {
        self.world
    }

    pub const fn callable_limits(self) -> CallableLimits {
        self.callable_limits
    }

    #[cfg(test)]
    pub(crate) const fn with_callable_limits(mut self, limits: CallableLimits) -> Self {
        self.callable_limits = limits;
        self
    }
}

/// Analyzes and atomically publishes one complete executable HIR generation.
///
/// This is the sole public constructor.  Staging types remain crate-private so
/// compiler, LSP, runtime, and tests cannot publish hand-assembled facts.
pub fn analyze_final_project(
    project: HirAnalysisProjectView<'_>,
    symbols: &ProjectSymbolTable,
    catalogs: FinalSemanticCatalogs<'_>,
    control: FinalSemanticAnalysisControl<'_>,
) -> Result<FinalSemanticAnalysis, super::FinalSemanticProjectError> {
    Analyzer::new(project, symbols, catalogs, control)?.analyze()
}

#[cfg(test)]
pub(super) fn freeze_checked_callables_for_test(
    project: HirAnalysisProjectView<'_>,
    symbols: &ProjectSymbolTable,
    catalogs: FinalSemanticCatalogs<'_>,
    input: &FinalSemanticAnalysisInput,
) -> Result<
    (
        Arc<HirProjectEvaluationTopology>,
        Arc<CheckedCallableCatalog>,
    ),
    FinalSemanticAnalysisError,
> {
    let cancellation = std::sync::atomic::AtomicBool::new(false);
    let mut analyzer = Analyzer::new(
        project,
        symbols,
        catalogs,
        FinalSemanticAnalysisControl::new(&cancellation),
    )?;
    let topology = Arc::clone(&analyzer.topology);
    let expressions = input
        .expressions
        .iter()
        .cloned()
        .collect::<BTreeMap<_, _>>();
    if expressions.len() != input.expressions.len() {
        return Err(FinalSemanticAnalysisError::DuplicateFact {
            family: SemanticFactFamily::Expression,
        });
    }
    let selected = super::match_edges::CheckedSelectedExpressionGraph::seal_call_free_fixture(
        project,
        Arc::clone(&topology),
        &expressions,
    )?;
    let callables = analyzer.freeze_checked_callables(input, &selected)?;
    Ok((topology, callables))
}

#[cfg(test)]
pub(super) fn analyze_final_project_with_physical_trace_for_test(
    project: HirAnalysisProjectView<'_>,
    symbols: &ProjectSymbolTable,
    catalogs: FinalSemanticCatalogs<'_>,
    control: FinalSemanticAnalysisControl<'_>,
) -> (
    Result<FinalSemanticAnalysis, FinalSemanticAnalysisError>,
    Vec<PhysicalCandidateArgumentEvaluation>,
) {
    let mut analyzer = match Analyzer::new(project, symbols, catalogs, control) {
        Ok(analyzer) => analyzer,
        Err(error) => return (Err(error), Vec::new()),
    };
    let result = analyzer.analyze_staged(NoPreparedStatementMutation);
    let physical = match &result {
        Ok(report) => report
            .physical_candidate_argument_evaluations()
            .cloned()
            .collect(),
        Err(_) => analyzer
            .facts
            .physical_candidate_argument_evaluations()
            .values()
            .flat_map(|evaluations| evaluations.iter().cloned())
            .collect(),
    };
    (
        result.map_err(super::FinalSemanticProjectError::into_semantic_fixture_error),
        physical,
    )
}

#[cfg(test)]
pub(super) fn analyze_final_project_with_statement_mutation_for_test(
    project: HirAnalysisProjectView<'_>,
    symbols: &ProjectSymbolTable,
    catalogs: FinalSemanticCatalogs<'_>,
    control: FinalSemanticAnalysisControl<'_>,
    owner: StmtId,
    replacement: super::PreparedStatementPayload,
) -> Result<FinalSemanticAnalysis, FinalSemanticAnalysisError> {
    Analyzer::new(project, symbols, catalogs, control)?
        .analyze_staged(ExactPreparedStatementMutation { owner, replacement })
        .map_err(super::FinalSemanticProjectError::into_semantic_fixture_error)
}

#[cfg(test)]
pub(super) enum FinalAuthorityMutationForTest {
    ThreadExpression {
        owner: ExprId,
        mutation: ThreadExpressionMutationForTest,
    },
    EventDigest {
        statement: StmtId,
        replacement: crate::types::SemanticTypeDigest,
    },
    MissingCheckedCallable {
        declaration: arcweft_lang_hir::symbol::CallableDeclarationKey,
    },
    SubstituteCheckedCallable {
        declaration: arcweft_lang_hir::symbol::CallableDeclarationKey,
        replacement: CheckedCallableId,
    },
}

#[cfg(test)]
pub(super) enum ThreadExpressionMutationForTest {
    Preserve,
    Structural,
    ForeignBody { owner: ExprId },
    UnitResult,
}

#[cfg(test)]
pub(super) fn analyze_final_project_with_authority_mutation_for_test(
    project: HirAnalysisProjectView<'_>,
    symbols: &ProjectSymbolTable,
    catalogs: FinalSemanticCatalogs<'_>,
    control: FinalSemanticAnalysisControl<'_>,
    mutation: FinalAuthorityMutationForTest,
) -> Result<FinalSemanticAnalysis, super::FinalSemanticProjectError> {
    Analyzer::new(project, symbols, catalogs, control)?.analyze_staged(mutation)
}

struct Analyzer<'project, 'catalog, 'control> {
    executable: HirAnalysisProjectView<'project>,
    project: HirProjectView<'project>,
    symbols: &'catalog ProjectSymbolTable,
    catalogs: FinalSemanticCatalogs<'catalog>,
    control: FinalSemanticAnalysisControl<'control>,
    preparation_work: preparation_work::AnalyzerPreparationWork<'control>,
    topology: Arc<HirProjectEvaluationTopology>,
    modules: BTreeMap<HirModuleId, &'project HirModule>,
    styles: style::StyleAnalysisContext,
    types: BTreeMap<TypeId, TypeKind>,
    record_invariants: super::record_invariants::CheckedRecordInvariants,
    type_reports: BTreeMap<TypeId, TypeResolutionReport>,
    facts: SemanticFactState,
    staged_callables: Option<StagedCheckedCallables>,
    display_conformances: Option<display::DisplayConformanceCatalog>,
    text_proxies: Option<crate::checked_text_proxy::PreparedCheckedTextProxyCatalog>,
    fx_definitions: Option<super::CheckedFxDefinitionCatalog>,
    fx_definition_body_obligations: Option<PreparedFxDefinitionBodyObligations>,
    call_frames: Rc<expression_error::CallFrameStack>,
    implicit_callable_stack: Vec<ImplicitCallableContext>,
    pipe_stack: Vec<PipeContext>,
    function_site_stack: Vec<FunctionSiteContext>,
}

struct ImplicitCallableContext {
    owner: ExprId,
    parameter: TypeKind<crate::types::PreparedEffects>,
    result: Option<TypeKind<crate::types::PreparedEffects>>,
    placeholders: Box<[ExprId]>,
}

struct PipeContext {
    owner: ExprId,
    left: ExprId,
    right: ExprId,
    value: TypeKind<crate::types::PreparedEffects>,
}

struct FunctionSiteContext {
    owner: ExprId,
    result: TypeKind<crate::types::PreparedEffects>,
}

trait FinalAnalysisMutation {
    #[cfg(test)]
    fn apply_publication_input(
        &mut self,
        _input: &mut FinalSemanticAnalysisInput,
    ) -> Result<(), FinalSemanticAnalysisError> {
        Ok(())
    }

    fn apply_prepared_input(
        &mut self,
        input: &mut FinalSemanticAnalysisInput,
    ) -> Result<(), FinalSemanticAnalysisError>;

    fn apply_checked_callables(
        &mut self,
        checked_callables: &mut Arc<crate::callable::CheckedCallableCatalog>,
    ) -> Result<(), FinalSemanticAnalysisError>;
}

struct NoPreparedStatementMutation;

impl FinalAnalysisMutation for NoPreparedStatementMutation {
    fn apply_prepared_input(
        &mut self,
        _input: &mut FinalSemanticAnalysisInput,
    ) -> Result<(), FinalSemanticAnalysisError> {
        Ok(())
    }

    fn apply_checked_callables(
        &mut self,
        _checked_callables: &mut Arc<crate::callable::CheckedCallableCatalog>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        Ok(())
    }
}

#[cfg(test)]
struct ExactPreparedStatementMutation {
    owner: StmtId,
    replacement: super::PreparedStatementPayload,
}

#[cfg(test)]
impl FinalAnalysisMutation for ExactPreparedStatementMutation {
    fn apply_prepared_input(
        &mut self,
        input: &mut FinalSemanticAnalysisInput,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let matches = input
            .statements
            .iter()
            .enumerate()
            .filter_map(|(index, (owner, _))| (*owner == self.owner).then_some(index))
            .collect::<Vec<_>>();
        let [index] = matches.as_slice() else {
            return Err(if matches.is_empty() {
                FinalSemanticAnalysisError::MissingFact {
                    family: SemanticFactFamily::Statement,
                }
            } else {
                FinalSemanticAnalysisError::DuplicateFact {
                    family: SemanticFactFamily::Statement,
                }
            });
        };
        let (_, payload) = input
            .statements
            .get_mut(*index)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        let replacement = std::mem::replace(
            &mut self.replacement,
            super::PreparedStatementPayload::HirOwned,
        );
        *payload = replacement;
        Ok(())
    }

    fn apply_checked_callables(
        &mut self,
        _checked_callables: &mut Arc<crate::callable::CheckedCallableCatalog>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        Ok(())
    }
}

#[cfg(test)]
impl FinalAnalysisMutation for FinalAuthorityMutationForTest {
    fn apply_publication_input(
        &mut self,
        input: &mut FinalSemanticAnalysisInput,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let Self::ThreadExpression { owner, mutation } = self else {
            return Ok(());
        };
        let original = input
            .expressions
            .iter()
            .find(|(candidate, _)| candidate == owner)
            .and_then(|(_, fact)| fact.resolved())
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        let mut ty = original
            .value_type()
            .cloned()
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        let resolution = match mutation {
            ThreadExpressionMutationForTest::Preserve => return Ok(()),
            ThreadExpressionMutationForTest::Structural => CheckedExpressionResolution::Structural,
            ThreadExpressionMutationForTest::ForeignBody { owner } => input
                .expressions
                .iter()
                .find(|(candidate, _)| candidate == owner)
                .and_then(|(_, fact)| fact.resolved())
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?
                .resolution()
                .clone(),
            ThreadExpressionMutationForTest::UnitResult => {
                ty = TypeKind::Unit;
                original.resolution().clone()
            }
        };
        let replacement = PreparedResolvedExpression::value(
            ty,
            original
                .type_selection()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?,
            original.effects().clone(),
            resolution,
        );
        let (_, fact) = input
            .expressions
            .iter_mut()
            .find(|(candidate, _)| candidate == owner)
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        *fact = replacement.into();
        Ok(())
    }

    fn apply_prepared_input(
        &mut self,
        input: &mut FinalSemanticAnalysisInput,
    ) -> Result<(), FinalSemanticAnalysisError> {
        match self {
            Self::EventDigest {
                statement,
                replacement,
            } => input
                .ingress_seal
                .as_mut()
                .ok_or(FinalSemanticAnalysisError::MissingFact {
                    family: SemanticFactFamily::Statement,
                })?
                .replace_event_digest_for_test(*statement, *replacement),
            Self::ThreadExpression { .. }
            | Self::MissingCheckedCallable { .. }
            | Self::SubstituteCheckedCallable { .. } => Ok(()),
        }
    }

    fn apply_checked_callables(
        &mut self,
        checked_callables: &mut Arc<crate::callable::CheckedCallableCatalog>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        match self {
            Self::ThreadExpression { .. } | Self::EventDigest { .. } => Ok(()),
            Self::MissingCheckedCallable { declaration } => Arc::get_mut(checked_callables)
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?
                .remove_project_candidate_for_test(declaration)
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog),
            Self::SubstituteCheckedCallable {
                declaration,
                replacement,
            } => Arc::get_mut(checked_callables)
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?
                .replace_project_candidate_for_test(declaration, replacement.clone())
                .then_some(())
                .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog),
        }
    }
}

struct StagedCheckedCallables {
    builder: CheckedCallableCatalogBuilder,
    bodies: Vec<StagedCallableBody>,
    effect_expressions: Vec<(ExprId, PreparedResolvedExpression)>,
    accepted: Arc<crate::callable::RegisteredCallableCatalog>,
}

#[derive(Clone)]
struct StagedCallableBody {
    id: CheckedCallableId,
    module: HirModuleId,
    item: ItemId,
    owner: CallableDeclarationOwner,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AcceptedCandidateRank {
    exact_matches: usize,
    declared_exact_matches: usize,
    unchecked_or_open: usize,
    omitted_parameters: usize,
    authority: Option<CallableAuthorityRank>,
}

enum CandidateSelection {
    Selected(usize),
    Ambiguous { primary: usize, tied: Vec<usize> },
    Rejected { primary: usize },
}

impl<'project, 'catalog, 'control> Analyzer<'project, 'catalog, 'control> {
    fn new(
        executable: HirAnalysisProjectView<'project>,
        symbols: &'catalog ProjectSymbolTable,
        catalogs: FinalSemanticCatalogs<'catalog>,
        control: FinalSemanticAnalysisControl<'control>,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        control.check()?;
        if !std::ptr::eq(symbols, catalogs.world.symbols())
            || symbols.world() != catalogs.world.environment().world()
            || symbols.revision() != catalogs.world.environment().symbol_revision()
        {
            return Err(FinalSemanticAnalysisError::CatalogGenerationMismatch);
        }
        let project = executable.project_view();
        let topology = executable
            .accept_symbol_generation(symbols)
            .map_err(|_| FinalSemanticAnalysisError::SymbolGenerationMismatch)?
            .into_evaluation_topology()
            .map_err(|error| match error {
                arcweft_lang_hir::project::HirSemanticPathError::ControlTransfer(error) => {
                    FinalSemanticAnalysisError::ControlTransfer(error)
                }
                _ => FinalSemanticAnalysisError::InvalidOwner,
            })?;
        let modules = executable
            .modules()
            .map(|(_, module)| (module.module_id(), module.as_ref()))
            .collect();
        let styles = style::StyleAnalysisContext::from_modules(&modules)?;
        Ok(Self {
            executable,
            project,
            symbols,
            catalogs,
            control,
            topology,
            preparation_work: preparation_work::AnalyzerPreparationWork::root(
                catalogs.callable_limits.max_catalog_build_work(),
                control,
            ),
            modules,
            styles,
            types: BTreeMap::new(),
            type_reports: BTreeMap::new(),
            facts: SemanticFactState::new(),
            staged_callables: None,
            display_conformances: None,
            text_proxies: None,
            fx_definitions: None,
            fx_definition_body_obligations: None,
            call_frames: expression_error::CallFrameStack::new(
                catalogs.callable_limits.max_nested_calls(),
            )
            .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?,
            implicit_callable_stack: Vec::new(),
            pipe_stack: Vec::new(),
            function_site_stack: Vec::new(),
            record_invariants: super::record_invariants::CheckedRecordInvariants::default(),
        })
    }

    fn analyze(mut self) -> Result<FinalSemanticAnalysis, super::FinalSemanticProjectError> {
        self.analyze_staged(NoPreparedStatementMutation)
    }

    fn published_expression_context(
        &self,
    ) -> expression_error::AnalyzerExpressionContext<'control> {
        expression_error::AnalyzerExpressionContext::published(
            Rc::clone(&self.call_frames),
            self.preparation_work.clone(),
        )
    }

    fn prepare_callable_analysis(&mut self) -> Result<(), FinalSemanticAnalysisError> {
        let staged = self.stage_checked_callables()?;
        for (owner, fact) in &staged.effect_expressions {
            self.facts
                .publish_new_expression(*owner, fact.clone())
                .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
        }
        self.staged_callables = Some(staged);
        Ok(())
    }

    fn analyze_staged<M: FinalAnalysisMutation>(
        &mut self,
        mut mutation: M,
    ) -> Result<FinalSemanticAnalysis, super::FinalSemanticProjectError> {
        self.resolve_region_types(None)?;
        self.record_invariants = super::record_invariants::CheckedRecordInvariants::build(
            self.executable,
            self.symbols,
            &self.types,
            &mut self.preparation_work.clone(),
        )?;
        self.styles.complete_annotations(&self.type_reports)?;
        self.styles.infer_tokens(&self.modules)?;
        let entry_roots =
            crate::entry::prepare_entry_root_seeds(self.executable, self.symbols, &self.types)
                .map_err(|diagnostics| {
                    super::FinalSemanticProjectError::Entry(diagnostics.into())
                })?;
        self.prepare_callable_analysis()?;
        self.seed_local_types(&self.published_expression_context(), None)?;
        self.prepare_text_proxy_catalog()?;
        self.analyze_fx_definition_bodies()?;
        let ingress_seal = self.complete_contextual_declarations(entry_roots)?;
        self.infer_residual_statement_bindings()?;
        self.analyze_residual_expressions()?;
        self.residualize_runtime_rgb_colors()?;
        let selected_expressions = super::match_edges::CheckedSelectedExpressionGraph::seal(
            self.executable,
            Arc::clone(&self.topology),
            self.facts.expressions(),
            self.facts
                .prepared_calls()
                .map_err(FinalSemanticAnalysisError::from)?,
            self.fx_definition_body_obligations
                .as_ref()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?,
        )?;
        self.finalize_residual_locals(&selected_expressions)?;
        let mut input = FinalSemanticAnalysisInput::new();
        input.set_ingress_seal(ingress_seal)?;
        for (owner, ty) in &self.types {
            if selected_expressions.contains_owner(SyntheticOwner::Type(*owner)) {
                input.push_type(*owner, ty.clone());
            }
        }
        let dialogue_view_parameters = self
            .modules
            .values()
            .flat_map(|module| module.items())
            .filter_map(|(_, item)| match item.kind() {
                HirItemKind::View(view) => Some(view.parameters()),
                _ => None,
            })
            .flatten()
            .filter(|parameter| {
                self.types.get(&parameter.ty()).is_some_and(|ty| {
                    let name = match ty {
                        TypeKind::Named(name) => Some(name.as_str()),
                        TypeKind::AcceptedNominal(nominal) => {
                            crate::types::direct_type_name(nominal.declaration().canonical_path())
                        }
                        _ => None,
                    };
                    let Some(name) = name else {
                        return false;
                    };
                    self.catalogs
                        .world
                        .environment()
                        .typecheck_env()
                        .dialogue_view_models()
                        .model(name)
                        .is_some()
                })
            })
            .flat_map(|parameter| parameter.locals().iter().copied())
            .collect::<BTreeSet<_>>();
        self.analyze_patterns(&mut input, &selected_expressions)?;
        self.analyze_statements(&mut input, &selected_expressions)?;
        mutation.apply_prepared_input(&mut input)?;
        self.analyze_items(&mut input)?;
        for (owner, fact) in self.facts.expressions() {
            if selected_expressions.contains_owner(SyntheticOwner::Expr(*owner)) {
                input.push_prepared_expression(*owner, fact.clone());
            }
        }
        let staged = self
            .staged_callables
            .take()
            .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
        let mut closure_work = callable_effect_graph::CallableEffectClosureWork::new(
            self.catalogs.callable_limits.max_catalog_build_work(),
            self.control,
        );
        let (
            mut checked_callables,
            mut closed_flow_effects,
            item_suspensions,
            executable_suspensions,
            type_effects,
        ) = self.finish_checked_callables(
            staged,
            &input,
            &selected_expressions,
            &mut closure_work,
        )?;
        let checked_bindings = {
            let mut types = super::type_seal::PublicationTypes::new(
                &checked_callables,
                &self.topology,
                super::type_seal::PublicationTypeEffects {
                    principal: &type_effects,
                    work: &mut closure_work,
                },
            );
            for decision in self.facts.source_type_decisions() {
                types.visit_binding()?;
                if selected_expressions.contains_owner(SyntheticOwner::Expr(decision.owner)) {
                    let accepted = types
                        .source(decision.owner)?
                        .check_observed_recovery(&decision.expected, &decision.actual)?;
                    if let Some(error) = decision.publication_failure(accepted) {
                        return Err(error.into());
                    }
                }
            }
            let capture_sources = selected_expressions
                .capture_sources()
                .collect::<BTreeSet<_>>();
            let mut bindings = BTreeMap::new();
            for (owner, ty) in self.facts.locals() {
                if !selected_expressions.contains_owner(SyntheticOwner::Local(*owner))
                    && !capture_sources.contains(owner)
                {
                    continue;
                }
                let role = if dialogue_view_parameters.contains(owner) {
                    CheckedBindingRole::DialogueViewParameter
                } else {
                    CheckedBindingRole::Ordinary
                };
                let ty = types.source(*owner)?.canonical(ty)?;
                bindings.insert(*owner, CheckedBinding::with_role(ty, role));
            }
            for module in self.topology.modules() {
                for capture in module.captures().rows() {
                    if !selected_expressions
                        .contains_owner(SyntheticOwner::Capture(capture.capture()))
                    {
                        continue;
                    }
                    let binding = bindings.get(&capture.local()).ok_or(
                        FinalSemanticAnalysisError::LocalTypeUnavailable {
                            owner: capture.local(),
                        },
                    )?;
                    types.visit_binding()?;
                    input.push_capture(capture.capture(), binding.clone());
                }
            }
            bindings
        };
        self.display_conformances = Some(display::DisplayConformanceCatalog::build(
            self,
            &checked_callables,
        )?);
        input.set_executable_suspensions(executable_suspensions)?;
        for (owner, fact) in &mut input.items {
            if let Some(effects) = closed_flow_effects.remove(owner) {
                if !matches!(fact.role(), CheckedItemRole::Flow { .. }) {
                    return Err(FinalSemanticAnalysisError::CheckedCallableCatalog.into());
                }
                *fact = CheckedItem::new(effects, fact.role().clone());
            } else if matches!(fact.role(), CheckedItemRole::Flow { .. }) {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog.into());
            }
            let Some(suspension) = item_suspensions.get(owner).copied() else {
                continue;
            };
            let CheckedItemRole::Function { execution, .. } = fact.role() else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog.into());
            };
            *fact = CheckedItem::new(
                fact.effects().clone(),
                CheckedItemRole::Function {
                    execution: execution.clone(),
                    suspension,
                },
            );
        }
        if !closed_flow_effects.is_empty() {
            return Err(FinalSemanticAnalysisError::CheckedCallableCatalog.into());
        }
        let mut item_facts = BTreeMap::new();
        for (item, fact) in &input.items {
            if item_facts.insert(*item, fact).is_some() {
                return Err(FinalSemanticAnalysisError::DuplicateFact {
                    family: SemanticFactFamily::Item,
                }
                .into());
            }
        }
        let accepted_roots = Arc::new(AcceptedSemanticRootCatalog::seal(
            Arc::clone(&self.topology),
            &checked_callables,
            &item_facts,
        )?);
        let structural_edges = super::match_edges::CheckedStructuralEdgeDraft::seal(
            &selected_expressions,
            &self.modules,
            self.facts.expressions(),
            &checked_callables,
            super::type_seal::PublicationTypeEffects {
                principal: &type_effects,
                work: &mut closure_work,
            },
        )?;
        let semantic_coordinates =
            SemanticCoordinateIndex::new(accepted_roots.as_ref(), &structural_edges);

        // Owner-bound expression identities are issued only after accepted
        // roots, structural edges, and their coordinate index are complete.
        // Drain the temporary capture ledger into one transaction-local
        // batch, seal every owner, then publish all replacements together so
        // no partially closed owner-bound row can reach the final report.
        let owner_bound_callables = self
            .facts
            .expressions()
            .iter()
            .filter_map(|(owner, fact)| {
                matches!(
                    fact,
                    super::PreparedExpressionFact::OwnerBound(prepared)
                        if matches!(
                            prepared.resolution(),
                            super::PreparedOwnerBoundResolution::ImplicitCallable(_)
                        )
                )
                .then_some(*owner)
            })
            .collect::<BTreeSet<_>>();
        let pending_capture_uses = self
            .facts
            .take_implicit_capture_uses_for_owners(&owner_bound_callables)
            .map_err(FinalSemanticAnalysisError::from)?;
        let owner_bound_replacements = {
            let mut types = super::type_seal::PublicationTypes::new(
                &checked_callables,
                &self.topology,
                super::type_seal::PublicationTypeEffects {
                    principal: &type_effects,
                    work: &mut closure_work,
                },
            );
            super::owner_bound_resolution::seal(
                Arc::clone(&self.topology),
                self.facts.expressions(),
                (self.facts.locals(), &checked_bindings),
                &pending_capture_uses,
                &semantic_coordinates,
                &structural_edges,
                &checked_callables,
                &mut types,
            )?
        };
        self.facts
            .replace_existing_expressions(owner_bound_replacements)
            .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
        self.finalize_call_facts(
            &checked_callables,
            &semantic_coordinates,
            super::type_seal::PublicationTypeEffects {
                principal: &type_effects,
                work: &mut closure_work,
            },
        )?;
        self.validate_target_capabilities(&checked_callables)?;
        self.finalize_view_fx_applications(&semantic_coordinates)?;
        self.finalize_evaluated_effects(
            &mut input,
            &semantic_coordinates,
            &structural_edges,
            &checked_callables,
            &checked_bindings,
            super::type_seal::PublicationTypeEffects {
                principal: &type_effects,
                work: &mut closure_work,
            },
        )?;
        self.validate_view_modifier_handler_effects(&checked_callables)?;
        let callable_joins = super::match_edges::prepare_checked_callable_joins(
            self.facts.calls(),
            &checked_callables,
        );
        let method_selections = super::match_edges::prepare_checked_method_selections(
            &structural_edges,
            self.facts.expressions(),
            &callable_joins,
            &semantic_coordinates,
        )?;
        for (owner, selection) in method_selections {
            let previous = self
                .facts
                .expressions()
                .get(&owner)
                .cloned()
                .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
            let super::PreparedExpressionFact::Method(previous) = previous else {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily.into());
            };
            let (shell, _diagnostic_name) = previous.into_parts();
            let (value, effects) = shell
                .into_value_parts()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
            self.facts
                .replace_existing_expression(
                    owner,
                    PreparedResolvedExpression::typed_value(
                        value,
                        effects,
                        CheckedExpressionResolution::Select(CheckedSelectResolution::Method(
                            selection,
                        )),
                    ),
                )
                .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
        }
        input.set_callable_joins(callable_joins);
        self.type_reports
            .retain(|owner, _| selected_expressions.contains_owner(SyntheticOwner::Type(*owner)));
        for (owner, binding) in checked_bindings {
            if selected_expressions.contains_owner(SyntheticOwner::Local(owner)) {
                input.push_local(owner, binding);
            }
        }
        input.set_structural_edges(structural_edges)?;
        input.expressions.clear();
        for (owner, fact) in self.facts.expressions() {
            // Candidate queries may retain a well-typed receiver or callee
            // after their application is rejected. Only the canonical graph
            // admits expression facts to the final semantic product.
            if selected_expressions.contains_owner(SyntheticOwner::Expr(*owner)) {
                input.push_prepared_expression(*owner, fact.clone());
            }
        }
        input.set_selected_expressions(selected_expressions)?;
        for call in self.facts.calls().values() {
            input.push_call(call.clone());
        }
        input.set_physical_candidate_argument_evaluations(
            self.facts
                .physical_candidate_argument_evaluations()
                .iter()
                .map(|(root, evaluations)| (*root, Arc::from(evaluations.clone())))
                .collect(),
        );
        self.control.check()?;
        let semantic_shapes =
            super::AcceptedSemanticShapeCatalog::build(self.catalogs.world.environment())?;
        #[cfg(test)]
        mutation.apply_publication_input(&mut input)?;
        mutation.apply_checked_callables(&mut checked_callables)?;
        self.record_invariants.check_constructions(
            self.executable,
            &self.topology,
            self.symbols,
            &input.expressions,
            self.facts.calls(),
            &mut self.preparation_work.clone(),
        )?;
        input.record_invariants = std::mem::take(&mut self.record_invariants);
        let report = FinalSemanticAnalysis::try_new_with_control_and_type_resolutions_and_catalog(
            self.executable,
            self.symbols,
            checked_callables,
            input,
            std::mem::take(&mut self.type_reports),
            accepted_roots,
            semantic_shapes,
            self.text_proxies
                .take()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?,
            self.fx_definitions
                .take()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?,
            super::report::FinalSemanticAnalysisAuthority::Registered(self.catalogs.world.clone()),
            self.control,
            super::type_seal::PublicationTypeEffects {
                principal: &type_effects,
                work: &mut closure_work,
            },
        )?;
        Ok(report.with_display_conformances(
            self.display_conformances
                .take()
                .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?,
        ))
    }

    /// Reconciles contextual closure types with the accepted latent effect row
    /// after nested call effects have been closed project-wide.
    ///
    /// A callback closure is initially checked under its parameter contract,
    /// while project-call effect rows are sealed later. View modifiers are the
    /// first retained-call owner that requires the final row at admission, so
    /// this join consumes the checked closure catalog rather than trusting the
    /// earlier contextual shell.
    fn validate_view_modifier_handler_effects(
        &self,
        checked_callables: &crate::callable::CheckedCallableCatalog,
    ) -> Result<(), FinalSemanticAnalysisError> {
        for (owner, facts) in self.facts.calls() {
            let Some(application) = facts.selected_application() else {
                continue;
            };
            let selected = application.core().candidates().selected();
            let CallableValidator::ViewModifier(modifier) = selected.schema().validator() else {
                continue;
            };
            if modifier.event().is_none() {
                continue;
            }
            let [argument] = application.core().execution().arguments() else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            };
            let [slot] = argument.slots() else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            };
            let Some(TypeKind::Function {
                return_type,
                params,
                ..
            }) = slot.expected()
            else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            };
            if !params.is_empty() || modifier.handler_value_role(return_type).is_none() {
                return Err(FinalSemanticAnalysisError::CallResolutionFailed { owner: *owner });
            }
            let handler = slot.source().owner();
            let Some(checked_handler) = self
                .facts
                .expressions()
                .get(&handler)
                .and_then(PreparedExpressionFact::resolved)
            else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            };
            if !matches!(
                checked_handler.resolution(),
                CheckedExpressionResolution::Closure(_)
            ) {
                return Err(FinalSemanticAnalysisError::CallResolutionFailed { owner: *owner });
            }
            let [group] = selected.schema().groups() else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            };
            let [parameter] = group.parameters() else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            };
            let Some(TypeKind::Function {
                effects: permitted, ..
            }) = parameter.declared_type()
            else {
                return Err(FinalSemanticAnalysisError::CheckedCallableCatalog);
            };
            let module = self.module(handler.module())?;
            let source = statements::expression_span(module, handler)?;
            let actual = checked_callables
                .closure_at_source(&source)
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            EffectRow::check_subset(actual, permitted, &mut EffectSubstitution::new())
                .map_err(|_| FinalSemanticAnalysisError::CallResolutionFailed { owner: *owner })?;
        }
        Ok(())
    }

    pub(super) fn record_physical_candidate_argument_evaluation(
        &mut self,
        evaluation: PhysicalCandidateArgumentEvaluation,
    ) -> Result<(), FinalSemanticAnalysisError> {
        // A lower candidate may probe a source and later materialize the same
        // source to extract its semantic projection.  The operational product
        // is the candidate/pass/argument-slot projection, so that second
        // callback phase is not a second candidate evaluation row.  This is a
        // monotonic admission check: no previously completed row is removed.
        let owner = evaluation.call_expression();
        let limit = self
            .catalogs
            .callable_limits
            .max_query_work()
            .checked_mul(
                u64::try_from(self.catalogs.callable_limits.max_nested_calls())
                    .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?,
            )
            .ok_or(FinalSemanticAnalysisError::AccountingOverflow)?;
        match self
            .facts
            .record_physical_candidate_argument_evaluation(evaluation, limit)
            .map_err(FinalSemanticAnalysisError::from)?
        {
            state::PhysicalCandidateEvaluationAdmission::Recorded
            | state::PhysicalCandidateEvaluationAdmission::Duplicate => Ok(()),
            state::PhysicalCandidateEvaluationAdmission::LimitReached => {
                Err(FinalSemanticAnalysisError::CallResolutionFailed { owner })
            }
        }
    }

    pub(super) fn module(
        &self,
        id: HirModuleId,
    ) -> Result<&'project HirModule, FinalSemanticAnalysisError> {
        self.modules
            .get(&id)
            .copied()
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)
    }
}

#[path = "analyzer/call_seal.rs"]
mod call_seal;
#[path = "analyzer/callable_effect_graph.rs"]
mod callable_effect_graph;
pub(super) use callable_effect_graph::CallableEffectClosureWork;
#[path = "analyzer/callable_values.rs"]
mod callable_values;
#[path = "analyzer/calls.rs"]
mod calls;
#[path = "analyzer/checked_value_program.rs"]
mod checked_value_program;
#[path = "analyzer/display.rs"]
pub(super) mod display;
#[path = "analyzer/pending_effects.rs"]
mod pending_effects;
pub(super) use calls::AnalyzerPreparedCallGraph;
pub(crate) use calls::CallAnalysisFailure;
pub(crate) use expression_error::CallFrameInvariant;
#[path = "analyzer/entities.rs"]
mod entities;
#[path = "analyzer/evaluated_effects.rs"]
mod evaluated_effects;
#[path = "analyzer/executable_ingress.rs"]
mod executable_ingress;
#[path = "analyzer/expression_error.rs"]
mod expression_error;
#[path = "analyzer/expression_types.rs"]
mod expression_types;
#[path = "analyzer/expressions.rs"]
mod expressions;
#[path = "analyzer/function_value_use.rs"]
mod function_value_use;
#[path = "analyzer/fx_definition.rs"]
mod fx_definition;
#[path = "analyzer/preparation_work.rs"]
mod preparation_work;
#[path = "analyzer/style.rs"]
mod style;
#[path = "analyzer/view_fx.rs"]
mod view_fx;
pub(super) use fx_definition::PreparedFxDefinitionBodyObligations;
#[path = "analyzer/function_body.rs"]
mod function_body;
#[path = "analyzer/items.rs"]
mod items;
#[path = "analyzer/lifetime_promotion.rs"]
mod lifetime_promotion;
#[path = "analyzer/patterns.rs"]
mod patterns;
#[path = "analyzer/preparation.rs"]
mod preparation;
#[path = "analyzer/state.rs"]
mod state;
#[path = "analyzer/statement_bindings.rs"]
mod statement_bindings;
#[path = "analyzer/statement_scrutinee.rs"]
mod statement_scrutinee;
#[path = "analyzer/statements.rs"]
mod statements;
#[path = "analyzer/target_effects.rs"]
mod target_effects;
#[path = "analyzer/text_proxy.rs"]
mod text_proxy;

pub(crate) use executable_ingress::{
    PreparedEntryIngressSeal, PreparedExecutableIngressFacts, PreparedExecutableIngressSeal,
    PreparedStatementIngressSeal,
};

pub(super) use expression_error::AnalyzerExpressionContext;
pub(in crate::final_analysis) use expression_error::PhysicalCallAttemptId;

use state::{CandidateSemanticProjection, SemanticFactState};

#[cfg(test)]
#[path = "analyzer/tests.rs"]
mod semantic_fact_transaction_tests;
