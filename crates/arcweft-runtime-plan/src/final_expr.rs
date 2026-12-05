//! Runtime-expression seed projection from accepted final HIR.

mod scopes;

use arcweft_lang_hir::identity::HirValueTypeOwner;
use std::{collections::BTreeMap, sync::Arc};

use arcweft_core::plan::{
    RuntimeAgentExprSeed, RuntimeCallArgumentSeed, RuntimeCallableSpecializationSeedId,
    RuntimeCallableStateSeedId, RuntimeDialogueEffectSiteSeed, RuntimeDialogueValueRole,
    RuntimeExprMatchArmSeed, RuntimeExprSeed, RuntimeExprSeedKind, RuntimeFieldProjectionSeed,
    RuntimeFlowOpSeed, RuntimeFormatContentOperandSeed, RuntimeFunctionSiteSeedId,
    RuntimeHostArgumentSeed, RuntimeHostCallTargetSeed, RuntimeLocalReadSeed, RuntimeLocalSeedId,
    RuntimeMutablePlaceSeed, RuntimeNominalRecordFieldSeed, RuntimeRecordFieldSeedId,
    RuntimeTraitMethodSeedId, RuntimeValueTargetSeed,
};
use arcweft_core::task::NamedHostArg;
use arcweft_core::value::{
    RuntimeAgentCompareOp, RuntimeBinaryOp, RuntimeCallArgumentMode, RuntimeCallTarget,
    RuntimeDialogueOpaqueRole, RuntimeFmtParameterId, RuntimeIntrinsic, RuntimeLocalReadMode,
    RuntimeUnaryOp, RuntimeValue,
};
use arcweft_dialogue::CharacterDialoguePolicyTypeGraph;
use arcweft_lang_hir::expr::{HirBinaryOp, HirExprKind, HirUnaryOp};
use arcweft_lang_hir::identity::{ExprId, LocalId, PatternId, StmtId};
use arcweft_lang_hir::item::HirFunctionBody;
use arcweft_lang_hir::module::HirModule;
use arcweft_lang_hir::pattern::{HirPatternBinding, HirPatternKind};
use arcweft_lang_hir::stmt::HirStmtKind;
use arcweft_lang_sema::callable::{CheckedFmtFailurePolicy, FmtParameterId};
use arcweft_lang_sema::final_analysis::{
    CheckedFieldReceiver, CheckedLocalCopyEvidence, CheckedLocalPlaceMode, CheckedLocalReadMode,
    CheckedLocalUseSite, CheckedSyntheticUseOwner,
};

use crate::agent::RuntimeAgentIntrinsic;
use crate::final_pattern::FinalPatternLowerer;
use crate::final_variant::{
    normalized_variant_binding_pattern_seed, normalized_variant_expression_seed,
};
use crate::flow::{ScopeLocalSeeds, TryLocalSeeds};
use crate::semantic_facts::{
    RuntimeAssignmentFact, RuntimeCallParameterCoordinate, RuntimeCallResultShape,
    RuntimeCallableSpecializationKey, RuntimeClosureInstanceKey, RuntimeDialogueEffectProgramKey,
    RuntimeFormatTemplateKey, RuntimeImplicitCallableSiteKey, RuntimeNormalizedType,
    RuntimePlanSemanticFacts, RuntimePositionedAttachedContent, RuntimeProjectCallableSourceKey,
    RuntimeProjectCallableValueTarget, RuntimeRecordExpressionFact, RuntimeRecordExpressionSource,
    RuntimeReductionConstructor, RuntimeResolvedAttachedContent, RuntimeResolvedCall,
    RuntimeResolvedCallDispatch, RuntimeResolvedCallMutation, RuntimeResolvedCallOperand,
    RuntimeResolvedCallOperandBinding, RuntimeResolvedCallOperandOrigin,
    RuntimeResolvedCallOperandProjection, RuntimeResolvedCallOperandSource, RuntimeResolvedPlace,
    RuntimeResolvedSelect, RuntimeResolvedStaticCallTarget, RuntimeResolvedValue,
    RuntimeResolvedVariant, RuntimeScopeContinuation, RuntimeScopeOwner,
    RuntimeScopedExecutableSemanticFactView, RuntimeTraitMethodInstanceKey,
    RuntimeTryBoundaryOwner, RuntimeTryCarrierFact, RuntimeTryFact, RuntimeTypeShape,
};
use arcweft_interaction_model::dialogue::{
    CharacterDialoguePatchField, CharacterDialoguePatchOperation,
};

#[derive(Clone, Copy)]
pub(crate) struct FinalExprSourceSites<'hir> {
    pub(crate) functions: &'hir BTreeMap<RuntimeImplicitCallableSiteKey, RuntimeFunctionSiteSeedId>,
    pub(crate) dialogue_effects:
        &'hir BTreeMap<RuntimeDialogueEffectProgramKey, RuntimeCallableStateSeedId>,
    pub(crate) tasks: &'hir arcweft_core::plan::RuntimeTaskPlanConstructionContext,
}

/// Source operands already executed by an enclosing continuation. Semantic
/// callees record completion without inventing a runtime value or local slot.
#[derive(Clone, Default)]
pub(crate) struct RuntimeExpressionOverrides {
    values: BTreeMap<ExprId, RuntimeExpressionEvaluation>,
}

#[derive(Clone)]
enum RuntimeExpressionEvaluation {
    Value(RuntimeExprSeed),
    SemanticValue,
}

impl RuntimeExpressionOverrides {
    pub(crate) const fn new() -> Self {
        Self {
            values: BTreeMap::new(),
        }
    }
    pub(crate) fn get(&self, owner: &ExprId) -> Option<&RuntimeExprSeed> {
        match self.values.get(owner)? {
            RuntimeExpressionEvaluation::Value(value) => Some(value),
            RuntimeExpressionEvaluation::SemanticValue => None,
        }
    }

    pub(crate) fn contains_key(&self, owner: &ExprId) -> bool {
        self.values.contains_key(owner)
    }

    pub(crate) fn insert(&mut self, owner: ExprId, value: RuntimeExprSeed) {
        self.values
            .insert(owner, RuntimeExpressionEvaluation::Value(value));
    }

    pub(crate) fn insert_semantic_value(&mut self, owner: ExprId) {
        self.values
            .insert(owner, RuntimeExpressionEvaluation::SemanticValue);
    }

    pub(crate) fn extend(&mut self, other: Self) {
        self.values.extend(other.values);
    }

    pub(crate) fn extend_values(
        &mut self,
        values: impl IntoIterator<Item = (ExprId, RuntimeExprSeed)>,
    ) {
        for (owner, value) in values {
            self.insert(owner, value);
        }
    }
}

impl FromIterator<(ExprId, RuntimeExprSeed)> for RuntimeExpressionOverrides {
    fn from_iter<T: IntoIterator<Item = (ExprId, RuntimeExprSeed)>>(values: T) -> Self {
        let mut overrides = Self::new();
        overrides.extend_values(values);
        overrides
    }
}

pub(crate) struct FinalExprLowerer<'hir> {
    module: &'hir HirModule,
    facts: &'hir RuntimePlanSemanticFacts,
    semantic_facts: RuntimeScopedExecutableSemanticFactView<'hir>,
    locals: &'hir BTreeMap<LocalId, RuntimeLocalSeedId>,
    trait_methods: &'hir BTreeMap<RuntimeTraitMethodInstanceKey, RuntimeTraitMethodSeedId>,
    format_attempts: Option<
        &'hir BTreeMap<RuntimeFormatTemplateKey, arcweft_core::plan::RuntimeFormatAttemptSeedId>,
    >,
    source_sites: FinalExprSourceSites<'hir>,
    pipe_locals: &'hir BTreeMap<ExprId, RuntimeLocalSeedId>,
    try_locals: &'hir BTreeMap<ExprId, TryLocalSeeds>,
    scope_locals: Option<&'hir BTreeMap<RuntimeScopeOwner, ScopeLocalSeeds>>,
    map_functions: Option<&'hir BTreeMap<ExprId, RuntimeFunctionSiteSeedId>>,
    scope_continuations: Vec<RuntimeScopeContinuation>,
    /// Synthetic destinations for specialized call operands.  Structural
    /// payloads are allowed to consume these locals in ABI/role order only
    /// after the source row has been evaluated once, in source order, by the
    /// enclosing Let chain.
    specialized_operand_locals: Option<&'hir BTreeMap<(ExprId, u32), RuntimeLocalSeedId>>,
    closure_sites: Option<&'hir BTreeMap<RuntimeClosureInstanceKey, RuntimeFunctionSiteSeedId>>,
    project_callable_states: Option<
        &'hir BTreeMap<
            crate::semantic_facts::RuntimeProjectFunctionInstanceKey,
            Box<[arcweft_core::plan::RuntimeCallableStateSeedId]>,
        >,
    >,
    environment_callable_states: Option<&'hir crate::flow::ExternalCallableStates<'hir>>,
    callable_specializations: Option<
        &'hir BTreeMap<RuntimeCallableSpecializationKey, RuntimeCallableSpecializationSeedId>,
    >,
    callable_sources:
        Option<&'hir BTreeMap<RuntimeProjectCallableSourceKey, RuntimeCallableStateSeedId>>,
    overrides: RuntimeExpressionOverrides,
    /// The exact admitted callable being executed. All other implicit roots
    /// remain values that create function sites in this lexical frame.
    implicit_body_root: Option<ExprId>,
}

pub(crate) const fn runtime_local_read_mode(mode: CheckedLocalReadMode) -> RuntimeLocalReadMode {
    match mode {
        CheckedLocalReadMode::Copy => RuntimeLocalReadMode::Copy,
        CheckedLocalReadMode::Move => RuntimeLocalReadMode::Move,
        CheckedLocalReadMode::Borrow => {
            panic!("a selected borrowed receiver cannot lower as a value expression")
        }
    }
}

#[derive(Clone)]
enum PureTryContinuation {
    Return,
    DiscardValue {
        body: Box<RuntimeExprSeed>,
        outer: Box<Self>,
    },
    Try {
        owner: ExprId,
        outer: Box<Self>,
    },
    Compose {
        owner: ExprId,
        child: ExprId,
        overrides: RuntimeExpressionOverrides,
        outer: Box<Self>,
    },
    LetBlock {
        pattern: PatternId,
        initializer: ExprId,
        statements: Box<[StmtId]>,
        tail: ExprId,
        outer: Box<Self>,
    },
    AssignBlock {
        statement: StmtId,
        statements: Box<[StmtId]>,
        tail: ExprId,
        outer: Box<Self>,
    },
    DiscardBlock {
        statements: Box<[StmtId]>,
        tail: ExprId,
        outer: Box<Self>,
    },
    WrapCarrier {
        owner: ExprId,
    },
    IfCondition {
        then_branch: ExprId,
        else_branch: ExprId,
        outer: Box<Self>,
    },
    MatchScrutinee {
        owner: ExprId,
        outer: Box<Self>,
    },
    IfLetScrutinee {
        owner: ExprId,
        outer: Box<Self>,
    },
    ShortCircuit {
        operator: HirBinaryOp,
        right: ExprId,
        outer: Box<Self>,
    },
    PipeLeft {
        owner: ExprId,
        outer: Box<Self>,
    },
    WrapSuccess {
        boundary: Box<RuntimeNormalizedType>,
    },
}

impl PureTryContinuation {
    fn targets_carrier(&self, target: ExprId) -> bool {
        match self {
            Self::WrapCarrier { owner } => *owner == target,
            Self::Try { outer, .. }
            | Self::Compose { outer, .. }
            | Self::LetBlock { outer, .. }
            | Self::AssignBlock { outer, .. }
            | Self::DiscardBlock { outer, .. }
            | Self::DiscardValue { outer, .. }
            | Self::IfCondition { outer, .. }
            | Self::MatchScrutinee { outer, .. }
            | Self::IfLetScrutinee { outer, .. }
            | Self::ShortCircuit { outer, .. }
            | Self::PipeLeft { outer, .. } => outer.targets_carrier(target),
            Self::Return | Self::WrapSuccess { .. } => false,
        }
    }
}

impl<'hir> FinalExprLowerer<'hir> {
    pub(crate) const fn new(
        module: &'hir HirModule,
        facts: &'hir RuntimePlanSemanticFacts,
        locals: &'hir BTreeMap<LocalId, RuntimeLocalSeedId>,
        trait_methods: &'hir BTreeMap<RuntimeTraitMethodInstanceKey, RuntimeTraitMethodSeedId>,
        source_sites: FinalExprSourceSites<'hir>,
        control_locals: (
            &'hir BTreeMap<ExprId, RuntimeLocalSeedId>,
            &'hir BTreeMap<ExprId, TryLocalSeeds>,
        ),
    ) -> Self {
        let (pipe_locals, try_locals) = control_locals;
        Self {
            module,
            facts,
            semantic_facts: RuntimeScopedExecutableSemanticFactView::global(facts),
            locals,
            trait_methods,
            format_attempts: None,
            source_sites,
            pipe_locals,
            try_locals,
            scope_locals: None,
            map_functions: None,
            scope_continuations: Vec::new(),
            specialized_operand_locals: None,
            closure_sites: None,
            project_callable_states: None,
            environment_callable_states: None,
            callable_specializations: None,
            callable_sources: None,
            overrides: RuntimeExpressionOverrides::new(),
            implicit_body_root: None,
        }
    }

    pub(crate) fn with_scoped_semantics(
        mut self,
        semantic_facts: RuntimeScopedExecutableSemanticFactView<'hir>,
    ) -> Self {
        self.semantic_facts = semantic_facts;
        self
    }

    pub(crate) fn with_locals(
        mut self,
        locals: &'hir BTreeMap<LocalId, RuntimeLocalSeedId>,
    ) -> Self {
        self.locals = locals;
        self
    }

    pub(crate) fn with_control_locals(
        mut self,
        pipes: &'hir BTreeMap<ExprId, RuntimeLocalSeedId>,
        tries: &'hir BTreeMap<ExprId, TryLocalSeeds>,
        map_functions: &'hir BTreeMap<ExprId, RuntimeFunctionSiteSeedId>,
    ) -> Self {
        self.pipe_locals = pipes;
        self.try_locals = tries;
        self.map_functions = Some(map_functions);
        self
    }

    pub(crate) fn with_scope_locals(
        mut self,
        scopes: &'hir BTreeMap<RuntimeScopeOwner, ScopeLocalSeeds>,
    ) -> Self {
        self.scope_locals = Some(scopes);
        self
    }

    pub(crate) fn with_map_functions(
        mut self,
        sites: &'hir BTreeMap<ExprId, RuntimeFunctionSiteSeedId>,
    ) -> Self {
        self.map_functions = Some(sites);
        self
    }

    pub(crate) fn with_specialized_operand_locals(
        mut self,
        locals: &'hir BTreeMap<(ExprId, u32), RuntimeLocalSeedId>,
    ) -> Self {
        self.specialized_operand_locals = Some(locals);
        self
    }

    pub(crate) fn with_closure_sites(
        mut self,
        sites: &'hir BTreeMap<RuntimeClosureInstanceKey, RuntimeFunctionSiteSeedId>,
    ) -> Self {
        self.closure_sites = Some(sites);
        self
    }

    pub(crate) fn with_format_attempts(
        mut self,
        attempts: &'hir BTreeMap<
            RuntimeFormatTemplateKey,
            arcweft_core::plan::RuntimeFormatAttemptSeedId,
        >,
    ) -> Self {
        self.format_attempts = Some(attempts);
        self
    }

    pub(crate) fn with_overrides(mut self, overrides: RuntimeExpressionOverrides) -> Self {
        self.overrides.extend(overrides);
        self
    }

    pub(crate) fn with_implicit_body_root(mut self, owner: Option<ExprId>) -> Self {
        self.implicit_body_root = owner;
        self
    }

    pub(crate) fn with_environment_callable_states(
        mut self,
        states: &'hir crate::flow::ExternalCallableStates<'hir>,
    ) -> Self {
        self.environment_callable_states = Some(states);
        self
    }

    pub(crate) fn with_project_callable_states(
        mut self,
        states: &'hir BTreeMap<
            crate::semantic_facts::RuntimeProjectFunctionInstanceKey,
            Box<[arcweft_core::plan::RuntimeCallableStateSeedId]>,
        >,
    ) -> Self {
        self.project_callable_states = Some(states);
        self
    }

    pub(crate) fn with_callable_specializations(
        mut self,
        specializations: &'hir BTreeMap<
            RuntimeCallableSpecializationKey,
            RuntimeCallableSpecializationSeedId,
        >,
    ) -> Self {
        self.callable_specializations = Some(specializations);
        self
    }

    pub(crate) fn with_callable_sources(
        mut self,
        sources: &'hir BTreeMap<RuntimeProjectCallableSourceKey, RuntimeCallableStateSeedId>,
    ) -> Self {
        self.callable_sources = Some(sources);
        self
    }

    fn call(&self, id: ExprId) -> Result<&RuntimeResolvedCall, String> {
        self.semantic_facts
            .call(id)
            .ok_or_else(|| format!("checked call fact is missing for expression {id:?}"))
    }

    fn value(&self, id: ExprId) -> Option<&RuntimeResolvedValue> {
        self.semantic_facts.value(id)
    }

    fn literal(&self, id: ExprId) -> Option<&RuntimeValue> {
        self.semantic_facts.expression_literal(id)
    }

    fn expression_children(&self, id: ExprId) -> Result<&[ExprId], String> {
        self.semantic_facts
            .expression_children(id)
            .ok_or_else(|| format!("checked expression row is missing for {id:?}"))
    }

    fn expression_variant(&self, id: ExprId) -> Option<&RuntimeResolvedVariant> {
        self.semantic_facts.expression_variant(id)
    }

    fn implicit_callable(
        &self,
        id: ExprId,
    ) -> Option<&crate::semantic_facts::RuntimeImplicitCallableFact> {
        self.semantic_facts.implicit_callable(id)
    }

    fn pipe(&self, id: ExprId) -> Option<&crate::semantic_facts::RuntimePipeFact> {
        self.semantic_facts.pipe(id)
    }

    fn select(&self, id: ExprId) -> Option<&RuntimeResolvedSelect> {
        self.semantic_facts.select(id)
    }

    fn nominal_record(&self, id: ExprId) -> Option<&RuntimeRecordExpressionFact> {
        self.semantic_facts.nominal_record(id)
    }

    fn postfix_candidate(&self, id: ExprId) -> Option<ExprId> {
        self.semantic_facts.postfix_candidate(id)
    }

    fn tried(&self, id: ExprId) -> Option<&RuntimeTryFact> {
        self.semantic_facts.tried(id)
    }

    fn assignment(&self, id: StmtId) -> Option<&RuntimeAssignmentFact> {
        self.semantic_facts.assignment(id)
    }

    fn dialogue_content_fragment_for_source(
        &self,
        source: ExprId,
    ) -> Option<&crate::semantic_facts::RuntimeContentFragmentFact> {
        self.semantic_facts
            .dialogue_content_fragment_for_source(source)
    }

    /// Preserves the accepted argument role and source binding for Host-backed
    /// calls, including MakeNeed startup. Value lowering is performed once by
    /// the caller's checked control/evaluation context.
    pub(crate) fn request_argument_seed(
        &self,
        id: ExprId,
        ordinal: usize,
        value: RuntimeExprSeed,
    ) -> Result<RuntimeHostArgumentSeed, String> {
        let operand =
            self.call(id)?.operands().get(ordinal).ok_or_else(|| {
                format!("request call {id:?} has no accepted argument at {ordinal}")
            })?;
        let identity = operand
            .request_role_identity()
            .ok_or_else(|| format!("request call {id:?} has no accepted argument role"))?
            .runtime_identity();
        if !matches!(
            operand.origin(),
            RuntimeResolvedCallOperandOrigin::Argument { .. }
        ) {
            return Err(format!(
                "request call {id:?} cannot project a non-argument operand"
            ));
        }
        match (operand.projection(), operand.binding()) {
            (
                RuntimeResolvedCallOperandProjection::Scalar,
                RuntimeResolvedCallOperandBinding::Positional,
            ) => Ok(RuntimeHostArgumentSeed::Positional(identity, value)),
            (
                RuntimeResolvedCallOperandProjection::Scalar,
                RuntimeResolvedCallOperandBinding::Named(name),
            ) => Ok(RuntimeHostArgumentSeed::Named(
                identity,
                NamedHostArg {
                    name: name.as_str().to_owned(),
                    value,
                },
            )),
            (
                RuntimeResolvedCallOperandProjection::SpreadContainer(_),
                RuntimeResolvedCallOperandBinding::Positional,
            ) => Ok(RuntimeHostArgumentSeed::Spread(identity, value)),
            _ => Err(format!(
                "request call {id:?} has an unsupported operand binding/projection"
            )),
        }
    }

    pub(crate) fn lower_host_call_target(
        &self,
        id: ExprId,
    ) -> Result<Option<RuntimeHostCallTargetSeed>, String> {
        let call = self.call(id)?;
        let RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Host(host)) =
            call.dispatch()
        else {
            return Ok(None);
        };
        let operands = self.lower_call_operands(id, call)?;
        if operands.len() != call.operands().len() {
            return Err(format!(
                "request call {id:?} lowered argument count differs from its accepted row"
            ));
        }
        let args = operands
            .into_iter()
            .enumerate()
            .map(|(ordinal, (value, _))| self.request_argument_seed(id, ordinal, value))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(RuntimeHostCallTargetSeed {
            producer: {
                let definition = self
                    .semantic_facts
                    .call_producer(id)
                    .ok_or_else(|| format!("host call {id:?} has no accepted producer seal"))?;
                arcweft_core::task::HostCallProducerDefinition {
                    contract: host.producer_contract(),
                    plan: self
                        .source_sites
                        .tasks
                        .reserve_original_source()
                        .map_err(|error| error.to_string())?,
                    site: definition.site(),
                }
            },
            public_id: host.public_id().to_owned(),
            capability: host.capability().to_owned(),
            operation: host.operation().to_owned(),
            contract: host.contract(),
            args,
            result: self.expression_type(id)?,
            mode: host.mode(),
            deterministic: host.deterministic(),
        }))
    }

    /// Carries the selected guard's pattern-local Copy obligations on the
    /// guard expression itself, rather than reconstructing reads at runtime.
    pub(crate) fn lower_guard(&self, id: ExprId) -> Result<RuntimeExprSeed, String> {
        Ok(self
            .lower(id)?
            .with_guard_copy_locals(self.guard_copy_locals(id)?))
    }

    pub(crate) fn guard_copy_locals(&self, id: ExprId) -> Result<Vec<RuntimeLocalSeedId>, String> {
        let locals =
            self.semantic_facts
                .checked_guard_copy_locals(id)
                .into_iter()
                .map(|local| {
                    self.locals.get(&local).cloned().ok_or_else(|| {
                        format!("guard {id:?} reads unadmitted pattern local {local:?}")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
        Ok(locals)
    }

    pub(crate) fn lower(&self, id: ExprId) -> Result<RuntimeExprSeed, String> {
        if let Some(value) = self.overrides.get(&id) {
            return self.specialize_result(id, value.clone());
        }
        if self.implicit_body_root == Some(id) {
            return self.lower_body(id);
        }
        let source = self.lower_source(id)?;
        self.specialize_result(id, source)
    }

    pub(crate) fn lower_project_function_callee(
        &self,
        callee: ExprId,
        plan: &crate::semantic_facts::RuntimeProjectFunctionCallPlan,
    ) -> Result<RuntimeExprSeed, String> {
        use crate::semantic_facts::RuntimeProjectFunctionSpecializationPlacement;

        let value = self.lower(callee)?;
        let Some(specialization) = plan.input_specialization() else {
            return Ok(value);
        };
        match specialization.placement() {
            RuntimeProjectFunctionSpecializationPlacement::CalleeExpression => {
                let matches = self
                    .semantic_facts
                    .expression_specialization(callee)
                    .is_some_and(|expression| {
                        expression.key() == specialization.key()
                            && expression.source() == specialization.source()
                    });
                if !matches || value.ty() != plan.application_type().identity() {
                    return Err(format!(
                        "callee {callee:?} does not carry the selected input specialization"
                    ));
                }
                Ok(value)
            }
            RuntimeProjectFunctionSpecializationPlacement::CallInput => {
                let seed = self
                    .callable_specializations
                    .and_then(|specializations| specializations.get(specialization.key()))
                    .cloned()
                    .ok_or_else(|| {
                        format!("callable input specialization is absent for {callee:?}")
                    })?;
                Ok(RuntimeExprSeed::new(
                    plan.application_type().identity(),
                    RuntimeExprSeedKind::SpecializeCallable {
                        value: Box::new(value),
                        specialization: seed,
                    },
                ))
            }
        }
    }

    pub(crate) fn lower_source(&self, id: ExprId) -> Result<RuntimeExprSeed, String> {
        if let Some(value) = self.overrides.get(&id) {
            return Ok(value.clone());
        }
        if let Some(transfer) = self
            .semantic_facts
            .checked_local_value_transfer(CheckedLocalUseSite::Expression(id))
            && !transfer.fields().is_empty()
        {
            return Ok(RuntimeExprSeed::new(
                self.expression_source_type(id)?,
                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new_place(
                    self.local(transfer.local())?,
                    runtime_local_read_mode(transfer.mode()),
                    transfer
                        .fields()
                        .iter()
                        .map(|field| {
                            field
                                .runtime_field()
                                .map(|field| {
                                    RuntimeRecordFieldSeedId::from_zero_based(field.zero_based())
                                })
                                .ok_or_else(|| {
                                    "selected local field lacks an executable storage coordinate"
                                        .to_owned()
                                })
                        })
                        .collect::<Result<Vec<_>, _>>()?
                        .into_boxed_slice(),
                )),
            ));
        }
        if self.implicit_body_root != Some(id) && self.implicit_callable(id).is_some() {
            let callable = self
                .implicit_callable(id)
                .ok_or_else(|| format!("implicit callable fact is missing for {id:?}"))?;
            return Ok(RuntimeExprSeed::new(
                self.expression_source_type(id)?,
                RuntimeExprSeedKind::Function {
                    site: self
                        .source_sites
                        .functions
                        .get(&RuntimeImplicitCallableSiteKey::new(
                            self.semantic_facts.scope(),
                            id,
                        ))
                        .cloned()
                        .ok_or_else(|| {
                            format!("builder-issued function site seed is missing for {id:?}")
                        })?,
                    captures: callable
                        .captures()
                        .iter()
                        .map(|capture| -> Result<_, String> {
                            Ok(RuntimeExprSeed::new(
                                self.local_type(capture.local())?,
                                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                    self.local(capture.local())?,
                                    runtime_local_read_mode(capture.transfer().mode()),
                                )),
                            ))
                        })
                        .collect::<Result<Vec<_>, _>>()?
                        .into_boxed_slice(),
                },
            ));
        }
        self.lower_body(id)
    }

    pub(crate) fn specialize_result(
        &self,
        id: ExprId,
        value: RuntimeExprSeed,
    ) -> Result<RuntimeExprSeed, String> {
        let Some(specialization) = self.semantic_facts.expression_specialization(id) else {
            return Ok(value);
        };
        if value.ty() == specialization.key().target() {
            return Ok(value);
        }
        if value.ty() != specialization.source().identity() {
            return Err(format!(
                "source value for callable specialization at {id:?} has type {:?}, expected {:?}",
                value.ty(),
                specialization.source().identity()
            ));
        }
        let seed = self
            .callable_specializations
            .and_then(|seeds| seeds.get(specialization.key()))
            .cloned()
            .ok_or_else(|| {
                format!("builder-issued callable specialization seed is missing for {id:?}")
            })?;
        let result_type = self.expression_type(id)?;
        if result_type != specialization.key().target() {
            return Err(format!(
                "callable specialization target at {id:?} disagrees with its accepted expression type"
            ));
        }
        Ok(RuntimeExprSeed::new(
            result_type,
            RuntimeExprSeedKind::SpecializeCallable {
                value: Box::new(value),
                specialization: seed,
            },
        ))
    }

    pub(crate) fn lower_callable_value_body(
        &self,
        site: Option<RuntimeTryBoundaryOwner>,
        body: ExprId,
        overrides: RuntimeExpressionOverrides,
    ) -> Result<RuntimeExprSeed, String> {
        let lowerer = self.clone_with_overrides(overrides);
        if let Some(tried) = lowerer.tried(body)
            && Some(tried.boundary()) == site
        {
            let boundary = tried.wrapped_success_at(tried.boundary()).ok_or_else(|| {
                format!("checked Try success does not fit function-site body {body:?}")
            })?;
            lowerer.lower_with_try_continuation(
                body,
                PureTryContinuation::WrapSuccess {
                    boundary: Box::new(boundary.clone()),
                },
            )
        } else if lowerer.contains_executable_try(body)? {
            lowerer.lower_with_try_continuation(body, PureTryContinuation::Return)
        } else {
            lowerer.lower(body)
        }
    }

    pub(crate) fn lower_implicit_callable_body(
        &self,
        owner: ExprId,
        overrides: RuntimeExpressionOverrides,
    ) -> Result<RuntimeExprSeed, String> {
        self.implicit_callable(owner)
            .ok_or_else(|| format!("admitted implicit callable is missing for {owner:?}"))?;
        let mut lowerer = self.clone_with_overrides(RuntimeExpressionOverrides::new());
        lowerer.implicit_body_root = Some(owner);
        lowerer.lower_callable_value_body(
            Some(RuntimeTryBoundaryOwner::ImplicitFunctionSite(owner)),
            owner,
            overrides,
        )
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one closed final-HIR expression projection"
    )]
    fn lower_body(&self, id: ExprId) -> Result<RuntimeExprSeed, String> {
        if let Some(value) = self.overrides.get(&id) {
            return Ok(value.clone());
        }
        let expression = self
            .module
            .resolve_expr(id)
            .map_err(|error| format!("cannot resolve final-HIR expression {id:?}: {error}"))?;
        if expression.is_poisoned() {
            return Err(format!(
                "final-HIR expression {id:?} contains recovery and is not executable"
            ));
        }
        if let Some(value) = self.literal(id)
            && matches!(expression.kind(), HirExprKind::Call(_))
        {
            return Ok(RuntimeExprSeed::new(
                self.expression_source_type(id)?,
                RuntimeExprSeedKind::Value(value.clone()),
            ));
        }
        if let Some(RuntimeResolvedValue::LifetimePromotion {
            operation,
            transfer,
        }) = self.value(id)
        {
            use crate::semantic_facts::RuntimePromotionTransfer;
            use arcweft_interaction_model::presentation::{
                PresentationHandleMethodId, PresentationPromotionScope,
            };
            let receiver = operation.request().receiver();
            let ty = self.expression_source_type(id)?;
            if self.expression_type(receiver)? != ty {
                return Err(format!("promotion {id:?} changes the type of its receiver"));
            }
            let method = match transfer {
                RuntimePromotionTransfer::Independent => {
                    return Ok(require_unrestricted_initializer(self.lower(receiver)?));
                }
                RuntimePromotionTransfer::ReplaySafe => {
                    return Ok(guard_owned_value(
                        self.lower(receiver)?,
                        RuntimeIntrinsic::CoreRequireReplaySafe,
                    ));
                }
                RuntimePromotionTransfer::Presentation(PresentationPromotionScope::Flow) => {
                    PresentationHandleMethodId::PromoteToFlow
                }
                RuntimePromotionTransfer::Presentation(PresentationPromotionScope::Line) => {
                    PresentationHandleMethodId::PromoteToLine
                }
            };
            let target = self.lower_presentation_handle_target(receiver)?;
            return Ok(RuntimeExprSeed::new(
                ty,
                RuntimeExprSeedKind::PresentationHandleMethod { method, target },
            ));
        }
        let kind = match expression.kind() {
            HirExprKind::Unit => RuntimeExprSeedKind::Value(RuntimeValue::Unit),
            HirExprKind::Literal(_) | HirExprKind::NumericBracketSequence(_) => {
                RuntimeExprSeedKind::Value(self.literal(id).cloned().ok_or_else(|| {
                    format!("checked literal fact is missing for expression {id:?}")
                })?)
            }
            // Accepted reference tokens can denote an entity or a reduced
            // public-id constant. The checked resolution owns that choice.
            HirExprKind::EntityReference(_) => self.lower_resolved_value(id)?,
            HirExprKind::Path(_) | HirExprKind::Select(_)
                if self.expression_variant(id).is_some() =>
            {
                self.lower_unit_variant(id)?
            }
            HirExprKind::Path(_) => self.lower_resolved_value(id)?,
            HirExprKind::LifetimePath(_) => self.lower_resolved_value(id)?,
            HirExprKind::ShortVariant(_) => self.lower_unit_variant(id)?,
            HirExprKind::Tuple(tuple) => RuntimeExprSeedKind::Tuple(
                tuple
                    .elements()
                    .iter()
                    .map(|element| self.lower(*element))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_boxed_slice(),
            ),
            HirExprKind::BracketSequence(sequence) => RuntimeExprSeedKind::BracketSeq(
                sequence
                    .elements()
                    .iter()
                    .map(|element| self.lower(*element))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_boxed_slice(),
            ),
            HirExprKind::ArrayRepeat(repeat) => RuntimeExprSeedKind::RepeatSeq {
                value: Box::new(self.lower(repeat.value())?),
                len: self.lower_constant_length(repeat.length())?,
            },
            HirExprKind::Call(call) => {
                let kind = self.lower_call(id, call)?;
                if let arcweft_lang_hir::expr::HirCallCallee::Value { value } = call.callee()
                    && !self.overrides.contains_key(value)
                    && self
                        .semantic_facts
                        .semantic_value_type(HirValueTypeOwner::Expression(*value))
                        .is_some()
                {
                    let body = RuntimeExprSeed::new(self.expression_source_type(id)?, kind);
                    return self.lower_with_try_continuation(
                        *value,
                        PureTryContinuation::DiscardValue {
                            body: Box::new(body),
                            outer: Box::new(PureTryContinuation::Return),
                        },
                    );
                }
                kind
            }
            HirExprKind::Select(select) => self.lower_select(id, select.target())?,
            HirExprKind::Range(range) => RuntimeExprSeedKind::Range {
                start: range
                    .start()
                    .map(|value| self.lower(value))
                    .transpose()?
                    .map(Box::new),
                end: range
                    .end()
                    .map(|value| self.lower(value))
                    .transpose()?
                    .map(Box::new),
                inclusive: range.inclusive(),
            },
            HirExprKind::RecordLiteral(_) | HirExprKind::Record(_) => {
                RuntimeExprSeedKind::NominalRecord(
                    self.lower_nominal_fields(id)?.into_boxed_slice(),
                )
            }
            HirExprKind::Binary(binary) => RuntimeExprSeedKind::Binary {
                lhs: Box::new(self.lower(binary.left())?),
                op: runtime_binary(binary.operator()).ok_or_else(|| {
                    format!(
                        "binary operator {:?} at {id:?} has no runtime expression representation",
                        binary.operator()
                    )
                })?,
                rhs: Box::new(self.lower(binary.right())?),
            },
            HirExprKind::Unary(unary) => RuntimeExprSeedKind::Unary {
                op: match unary.operator() {
                    HirUnaryOp::Not => RuntimeUnaryOp::Not,
                    HirUnaryOp::Negate => RuntimeUnaryOp::Neg,
                },
                expr: Box::new(self.lower(unary.operand())?),
            },
            HirExprKind::Closure(_) => self.lower_closure(id)?,
            HirExprKind::Block(block) => {
                return self.lower_scoped_block(id, block.statements(), block.tail());
            }
            HirExprKind::ComputationBlock(block) if block.kind().is_carrier() => {
                return self.lower_scoped_carrier(id, block);
            }
            HirExprKind::ComputationBlock(block) => {
                return self.lower_block(id, block.statements(), block.tail());
            }
            HirExprKind::NamedBlock(block) => {
                return self.lower_scoped_block(id, block.statements(), block.tail());
            }
            HirExprKind::If(branch) => RuntimeExprSeedKind::If {
                condition: Box::new(self.lower(branch.condition())?),
                then_expr: Box::new(self.lower(branch.then_branch())?),
                else_expr: Box::new(self.lower(branch.else_branch())?),
            },
            HirExprKind::IfLet(branch) => RuntimeExprSeedKind::IfLet {
                pattern: self.pattern().lower(branch.pattern())?,
                expr: Box::new(self.lower(branch.scrutinee())?),
                guard: branch
                    .guard()
                    .map(|guard| self.lower_guard(guard))
                    .transpose()?
                    .map(Box::new),
                then_expr: Box::new(self.lower(branch.then_branch())?),
                else_expr: Box::new(self.lower(branch.else_branch())?),
            },
            HirExprKind::Match(matched) => RuntimeExprSeedKind::Match {
                scrutinee: Box::new(self.lower(matched.scrutinee())?),
                arms: matched
                    .arms()
                    .iter()
                    .map(|arm| {
                        Ok(RuntimeExprMatchArmSeed::new(
                            self.pattern().lower(arm.pattern())?,
                            arm.guard()
                                .map(|guard| self.lower_guard(guard))
                                .transpose()?,
                            self.lower(arm.value())?,
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?
                    .into_boxed_slice(),
            },
            HirExprKind::PostfixBracket(_) => {
                return self.lower(self.postfix_candidate(id).ok_or_else(|| {
                    format!("checked postfix candidate is missing for expression {id:?}")
                })?);
            }
            HirExprKind::Index(index) => RuntimeExprSeedKind::Call {
                callee: RuntimeCallTarget::intrinsic(
                    arcweft_core::value::RuntimeIntrinsic::CoreIndex,
                ),
                args: vec![
                    RuntimeCallArgumentSeed::new(
                        self.lower(index.target())?,
                        RuntimeCallArgumentMode::Value,
                        0,
                    ),
                    RuntimeCallArgumentSeed::new(
                        self.lower(index.index())?,
                        RuntimeCallArgumentMode::Value,
                        1,
                    ),
                ]
                .into_boxed_slice(),
            },
            HirExprKind::Pipe(pipe) => {
                let binding = self.pipe_locals.get(&id).cloned().ok_or_else(|| {
                    format!("builder-issued once-only pipe local is missing for {id:?}")
                })?;
                let left_type = self.expression_type(pipe.left())?;
                let pipe_fact = self
                    .pipe(id)
                    .ok_or_else(|| format!("checked pipe fact is missing for {id:?}"))?;
                let overrides = pipe_fact
                    .placeholders()
                    .iter()
                    .map(|placeholder| {
                        let use_row = self
                            .semantic_facts
                            .checked_synthetic_use(*placeholder)
                            .ok_or_else(|| {
                                format!("checked pipe use is missing for {placeholder:?}")
                            })?;
                        if use_row.owner()
                            != CheckedSyntheticUseOwner::Pipe(pipe_fact.binding_identity())
                        {
                            return Err(format!(
                                "checked pipe use at {placeholder:?} has another owner"
                            ));
                        }
                        Ok((
                            *placeholder,
                            RuntimeExprSeed::new(
                                left_type,
                                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                    binding.clone(),
                                    runtime_local_read_mode(use_row.mode()),
                                )),
                            ),
                        ))
                    })
                    .collect::<Result<RuntimeExpressionOverrides, String>>()?;
                let body = self.clone_with_overrides(overrides).lower(pipe.right())?;
                return Ok(RuntimeExprSeed::new(
                    self.expression_source_type(id)?,
                    RuntimeExprSeedKind::Let {
                        binding,
                        expr: Box::new(self.lower(pipe.left())?),
                        body: Box::new(body),
                    },
                ));
            }
            HirExprKind::Placeholder(_)
            | HirExprKind::Try(_)
            | HirExprKind::Await(_)
            | HirExprKind::Loop(_)
            | HirExprKind::Thread(_)
            | HirExprKind::Choice(_)
            | HirExprKind::ViewBodyApplication(_)
            | HirExprKind::Borrow(_)
            | HirExprKind::Dereference(_) => {
                return Err(format!(
                    "final-HIR expression family {:?} at {id:?} is not a pure runtime expression",
                    expression.kind()
                ));
            }
            HirExprKind::AttachedContentApplication(application) => {
                let invocation = application.family().invocation().ok_or_else(|| {
                    format!(
                        "dialogue-line application {id:?} cannot be embedded in a pure expression"
                    )
                })?;
                match invocation.form() {
                    arcweft_lang_hir::expr::HirCallInvocationForm::Value => {
                        let target = invocation.callee().value_expression().ok_or_else(|| {
                            format!("content value application {id:?} has no checked value source")
                        })?;
                        return self.lower(target);
                    }
                    arcweft_lang_hir::expr::HirCallInvocationForm::Parenthesized => {
                        self.lower_call(id, invocation)?
                    }
                }
            }
            HirExprKind::Error(_) | HirExprKind::ForSynthetic(_) => {
                return Err(format!(
                    "final-HIR expression family {:?} at {id:?} is not a pure runtime expression",
                    expression.kind()
                ));
            }
        };
        Ok(RuntimeExprSeed::new(self.expression_source_type(id)?, kind))
    }

    fn clone_with_overrides(&self, overrides: RuntimeExpressionOverrides) -> Self {
        let mut merged = self.overrides.clone();
        merged.extend(overrides);
        Self {
            module: self.module,
            facts: self.facts,
            locals: self.locals,
            trait_methods: self.trait_methods,
            format_attempts: self.format_attempts,
            source_sites: self.source_sites,
            pipe_locals: self.pipe_locals,
            try_locals: self.try_locals,
            scope_locals: self.scope_locals,
            map_functions: self.map_functions,
            scope_continuations: self.scope_continuations.clone(),
            specialized_operand_locals: self.specialized_operand_locals,
            closure_sites: self.closure_sites,
            project_callable_states: self.project_callable_states,
            environment_callable_states: self.environment_callable_states,
            callable_specializations: self.callable_specializations,
            callable_sources: self.callable_sources,
            semantic_facts: self.semantic_facts,
            overrides: merged,
            implicit_body_root: self.implicit_body_root,
        }
    }

    fn lower_try_continuation(
        &self,
        owner: ExprId,
        value: RuntimeExprSeed,
        outer: PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        let tried = self
            .tried(owner)
            .ok_or_else(|| format!("checked Try fact is missing for {owner:?}"))?;
        let locals = self
            .try_locals
            .get(&owner)
            .ok_or_else(|| format!("admitted Try locals are missing for {owner:?}"))?;
        let success_value = RuntimeExprSeed::new(
            tried.carrier().success().identity(),
            RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                locals.success.clone(),
                RuntimeLocalReadMode::Move,
            )),
        );
        let success = self.apply_try_continuation(success_value, outer.clone())?;
        let success_pattern = normalized_variant_binding_pattern_seed(
            tried.carrier_type(),
            0,
            Some(locals.success.clone()),
        )
        .map_err(|error| format!("Try {owner:?} success pattern is invalid: {error}"))?;
        let (failure_pattern, failure_payload) = match tried.carrier() {
            RuntimeTryCarrierFact::Result { residual, .. } => {
                let local = locals.residual.clone().ok_or_else(|| {
                    format!("Result Try {owner:?} has no admitted residual local")
                })?;
                (
                    normalized_variant_binding_pattern_seed(
                        tried.carrier_type(),
                        1,
                        Some(local.clone()),
                    )
                    .map_err(|error| {
                        format!("Try {owner:?} residual pattern is invalid: {error}")
                    })?,
                    Some(RuntimeExprSeed::new(
                        residual.identity(),
                        RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                            local,
                            RuntimeLocalReadMode::Move,
                        )),
                    )),
                )
            }
            RuntimeTryCarrierFact::Option { .. } => (
                normalized_variant_binding_pattern_seed(tried.carrier_type(), 1, None).map_err(
                    |error| format!("Try {owner:?} empty residual pattern is invalid: {error}"),
                )?,
                None,
            ),
        };
        let failure = self.propagate_pure_residual(
            tried.boundary(),
            tried.boundary_type(),
            failure_payload,
            outer,
        )?;
        if failure.ty() != success.ty() {
            return Err(format!(
                "Try {owner:?} branches do not produce one continuation type"
            ));
        }
        Ok(RuntimeExprSeed::new(
            success.ty(),
            RuntimeExprSeedKind::Match {
                scrutinee: Box::new(value),
                arms: vec![
                    RuntimeExprMatchArmSeed::new(success_pattern, None, success),
                    RuntimeExprMatchArmSeed::new(failure_pattern, None, failure),
                ]
                .into_boxed_slice(),
            },
        ))
    }

    pub(crate) fn lower_function_body(
        &self,
        body: &HirFunctionBody,
    ) -> Result<RuntimeExprSeed, String> {
        match body {
            HirFunctionBody::Block {
                statements, tail, ..
            } => self.lower_function_block(statements, *tail, PureTryContinuation::Return),
            HirFunctionBody::Error(expression) => Err(format!(
                "recovered ordinary-function body {expression:?} cannot enter runtime lowering"
            )),
        }
    }

    /// Consumes the admitted declaration layout through the ordinary expression
    /// lowering path, without constructing another HIR body or interpreter.
    pub(crate) fn lower_body_projection(
        &self,
        body: &arcweft_lang_hir::body_edges::HirBodyProjection,
    ) -> Result<RuntimeExprSeed, String> {
        use arcweft_lang_hir::body_edges::{HirBodyChild, HirBodyChildRole, HirBodyKind};
        match body.kind() {
            HirBodyKind::Expression => {
                let [edge] = body.children() else {
                    return Err("expression body requires exactly one expression".to_owned());
                };
                let HirBodyChild::Expression(expression) = edge.child() else {
                    return Err("expression body contains a statement".to_owned());
                };
                self.lower(expression)
            }
            HirBodyKind::Ordinary => {
                let mut statements = Vec::new();
                let mut tail = None;
                for edge in body.children() {
                    match (edge.child(), edge.role()) {
                        (
                            HirBodyChild::Statement(statement),
                            HirBodyChildRole::Statement { .. },
                        ) => statements.push(statement),
                        (HirBodyChild::Expression(expression), HirBodyChildRole::Tail) => {
                            tail = Some(expression)
                        }
                        _ => {
                            return Err(
                                "ordinary expression body has an incompatible child".to_owned()
                            );
                        }
                    }
                }
                self.lower_function_block(
                    &statements,
                    tail.ok_or_else(|| "ordinary expression body has no tail".to_owned())?,
                    PureTryContinuation::Return,
                )
            }
            HirBodyKind::Thread => {
                Err("Thread body requires executable control transfer".to_owned())
            }
        }
    }

    fn lower_function_block(
        &self,
        statements: &[StmtId],
        tail: ExprId,
        continuation: PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        let Some((statement_id, remaining)) = statements.split_first() else {
            return self.lower_with_try_continuation(tail, continuation);
        };
        let statement = self.module.resolve_stmt(*statement_id).map_err(|error| {
            format!("cannot resolve function statement {statement_id:?}: {error}")
        })?;
        if statement.is_poisoned() {
            return Err("recovered function statement is not executable".to_owned());
        }
        match statement.kind() {
            HirStmtKind::Let {
                pattern,
                initializer,
                ..
            } if self
                .semantic_facts
                .semantic_value_type(HirValueTypeOwner::Expression(*initializer))
                .is_some() =>
            {
                let body = self.lower_function_block(remaining, tail, continuation.clone())?;
                self.lower_with_try_continuation(
                    *initializer,
                    PureTryContinuation::DiscardValue {
                        body: Box::new(body),
                        outer: Box::new(continuation),
                    },
                )
            }
            HirStmtKind::Let {
                pattern,
                initializer,
                ..
            } => self.lower_with_try_continuation(
                *initializer,
                PureTryContinuation::LetBlock {
                    pattern: *pattern,
                    initializer: *initializer,
                    statements: remaining.into(),
                    tail,
                    outer: Box::new(continuation),
                },
            ),
            HirStmtKind::Assign { value, .. } => self.lower_with_try_continuation(
                *value,
                PureTryContinuation::AssignBlock {
                    statement: *statement_id,
                    statements: remaining.into(),
                    tail,
                    outer: Box::new(continuation),
                },
            ),
            HirStmtKind::Expression { expression } => self.lower_with_try_continuation(
                *expression,
                PureTryContinuation::DiscardBlock {
                    statements: remaining.into(),
                    tail,
                    outer: Box::new(continuation),
                },
            ),
            other => Err(format!(
                "statement {other:?} cannot be embedded in a pure runtime expression block"
            )),
        }
    }

    fn contains_executable_try(&self, owner: ExprId) -> Result<bool, String> {
        self.contains_selected_try(owner, &|_| true)
    }

    fn contains_selected_try(
        &self,
        owner: ExprId,
        selected: &impl Fn(ExprId) -> bool,
    ) -> Result<bool, String> {
        if self.implicit_body_root != Some(owner) && self.implicit_callable(owner).is_some() {
            return Ok(false);
        }
        if selected(owner) && self.tried(owner).is_some() {
            return Ok(true);
        }
        let expression = self.resolve_expression(owner)?;
        if matches!(expression.kind(), HirExprKind::Closure(_)) {
            return Ok(false);
        }
        match expression.kind() {
            HirExprKind::Block(block) => {
                return self.block_contains_selected_try(
                    block.statements(),
                    block.tail(),
                    selected,
                );
            }
            HirExprKind::ComputationBlock(block) => {
                return self.block_contains_selected_try(
                    block.statements(),
                    block.tail(),
                    selected,
                );
            }
            HirExprKind::NamedBlock(block) => {
                return self.block_contains_selected_try(
                    block.statements(),
                    block.tail(),
                    selected,
                );
            }
            _ => {}
        }
        for child in self.expression_children(owner)? {
            if self.contains_selected_try(*child, selected)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn block_contains_selected_try(
        &self,
        statements: &[StmtId],
        tail: ExprId,
        selected: &impl Fn(ExprId) -> bool,
    ) -> Result<bool, String> {
        for statement in statements {
            if let Some(child) = self.pure_statement_operand(*statement)?
                && self.contains_selected_try(child, selected)?
            {
                return Ok(true);
            }
        }
        self.contains_selected_try(tail, selected)
    }

    fn lower_with_try_continuation(
        &self,
        owner: ExprId,
        continuation: PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        if self.implicit_body_root != Some(owner) && self.implicit_callable(owner).is_some() {
            return self.apply_try_continuation(self.lower(owner)?, continuation);
        }
        let expression = self.resolve_expression(owner)?;
        if let HirExprKind::Try(operation) = expression.kind() {
            return self.lower_with_try_continuation(
                operation.operand(),
                PureTryContinuation::Try {
                    owner,
                    outer: Box::new(continuation),
                },
            );
        }
        if let Some(lowered) =
            self.lower_pipe_try_continuation(owner, expression.kind(), continuation.clone())?
        {
            return Ok(lowered);
        }
        if let Some(lowered) =
            self.lower_block_try_continuation(owner, expression.kind(), continuation.clone())
        {
            return lowered;
        }
        if let HirExprKind::If(branch) = expression.kind() {
            return self.lower_if_continuation(owner, branch, continuation);
        }
        if let HirExprKind::Match(matched) = expression.kind() {
            if self.contains_executable_try(matched.scrutinee())? {
                return self.lower_with_try_continuation(
                    matched.scrutinee(),
                    PureTryContinuation::MatchScrutinee {
                        owner,
                        outer: Box::new(continuation),
                    },
                );
            }
            return self.lower_match_continuation(
                matched,
                self.lower(matched.scrutinee())?,
                &continuation,
            );
        }
        if let HirExprKind::IfLet(branch) = expression.kind() {
            if self.contains_executable_try(branch.scrutinee())? {
                return self.lower_with_try_continuation(
                    branch.scrutinee(),
                    PureTryContinuation::IfLetScrutinee {
                        owner,
                        outer: Box::new(continuation),
                    },
                );
            }
            return self.lower_if_let_continuation(
                branch,
                self.lower(branch.scrutinee())?,
                continuation,
            );
        }
        if let HirExprKind::Binary(binary) = expression.kind()
            && matches!(
                binary.operator(),
                HirBinaryOp::And | HirBinaryOp::Or | HirBinaryOp::Implies
            )
        {
            if self.contains_executable_try(binary.left())? {
                return self.lower_with_try_continuation(
                    binary.left(),
                    PureTryContinuation::ShortCircuit {
                        operator: binary.operator(),
                        right: binary.right(),
                        outer: Box::new(continuation),
                    },
                );
            }
            return self.lower_short_circuit(
                self.lower(binary.left())?,
                binary.operator(),
                binary.right(),
                continuation,
            );
        }
        for child in self.expression_children(owner)? {
            if !self.overrides.contains_key(child) && self.contains_executable_try(*child)? {
                return self.lower_with_try_continuation(
                    *child,
                    PureTryContinuation::Compose {
                        owner,
                        child: *child,
                        overrides: self.overrides.clone(),
                        outer: Box::new(continuation),
                    },
                );
            }
        }
        if self
            .semantic_facts
            .semantic_value_type(HirValueTypeOwner::Expression(owner))
            .is_some()
        {
            return match continuation {
                PureTryContinuation::DiscardValue { body, .. } => Ok(*body),
                _ => Err(format!(
                    "semantic callee {owner:?} cannot produce a runtime value"
                )),
            };
        }
        self.apply_try_continuation(self.lower(owner)?, continuation)
    }

    fn lower_block_try_continuation(
        &self,
        owner: ExprId,
        kind: &HirExprKind,
        continuation: PureTryContinuation,
    ) -> Option<Result<RuntimeExprSeed, String>> {
        match kind {
            HirExprKind::Block(block) => Some(self.lower_scope_continuation(
                owner,
                block.statements(),
                block.tail(),
                continuation,
            )),
            HirExprKind::NamedBlock(block) => Some(self.lower_scope_continuation(
                owner,
                block.statements(),
                block.tail(),
                continuation,
            )),
            HirExprKind::ComputationBlock(block) if block.kind().is_carrier() => Some(
                self.lower_scoped_carrier(owner, block)
                    .and_then(|carrier| self.apply_try_continuation(carrier, continuation)),
            ),
            _ => None,
        }
    }

    fn lower_pipe_try_continuation(
        &self,
        owner: ExprId,
        kind: &HirExprKind,
        continuation: PureTryContinuation,
    ) -> Result<Option<RuntimeExprSeed>, String> {
        let HirExprKind::Pipe(pipe) = kind else {
            return Ok(None);
        };
        if self.contains_executable_try(pipe.left())? {
            return self
                .lower_with_try_continuation(
                    pipe.left(),
                    PureTryContinuation::PipeLeft {
                        owner,
                        outer: Box::new(continuation),
                    },
                )
                .map(Some);
        }
        self.lower_pipe_continuation(owner, pipe, self.lower(pipe.left())?, continuation)
            .map(Some)
    }

    fn apply_try_continuation(
        &self,
        value: RuntimeExprSeed,
        continuation: PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        match continuation {
            PureTryContinuation::DiscardValue { body, .. } => {
                let value_type = value.ty();
                Ok(RuntimeExprSeed::new(
                    body.ty(),
                    RuntimeExprSeedKind::Match {
                        scrutinee: Box::new(value),
                        arms: vec![RuntimeExprMatchArmSeed::new(
                            arcweft_core::plan::RuntimePatternSeed::new(
                                value_type,
                                arcweft_core::plan::RuntimePatternSeedKind::Discard,
                            ),
                            None,
                            *body,
                        )]
                        .into_boxed_slice(),
                    },
                ))
            }
            PureTryContinuation::Return => Ok(value),
            PureTryContinuation::Compose {
                owner,
                child,
                mut overrides,
                outer,
            } => {
                overrides.insert(child, value);
                self.clone_with_overrides(overrides)
                    .lower_with_try_continuation(owner, *outer)
            }
            PureTryContinuation::Try { owner, outer } => {
                self.lower_try_continuation(owner, value, *outer)
            }
            PureTryContinuation::LetBlock {
                pattern,
                initializer,
                statements,
                tail,
                outer,
            } => {
                let value = if self.requires_initializer_copy_check(pattern, initializer)? {
                    require_unrestricted_initializer(value)
                } else {
                    value
                };
                let body = self.lower_function_block(&statements, tail, *outer)?;
                let result_type = body.ty();
                let kind = if let Some(binding) = self.simple_binding(pattern)? {
                    RuntimeExprSeedKind::Let {
                        binding,
                        expr: Box::new(value),
                        body: Box::new(body),
                    }
                } else {
                    RuntimeExprSeedKind::Match {
                        scrutinee: Box::new(value),
                        arms: vec![RuntimeExprMatchArmSeed::new(
                            self.pattern().lower(pattern)?,
                            None,
                            body,
                        )]
                        .into_boxed_slice(),
                    }
                };
                Ok(RuntimeExprSeed::new(result_type, kind))
            }
            PureTryContinuation::AssignBlock {
                statement,
                statements,
                tail,
                outer,
            } => {
                let body = self.lower_function_block(&statements, tail, *outer)?;
                self.lower_assignment_value(statement, value, body)
            }
            PureTryContinuation::DiscardBlock {
                statements,
                tail,
                outer,
            } => {
                let body = self.lower_function_block(&statements, tail, *outer)?;
                let value_type = value.ty();
                Ok(RuntimeExprSeed::new(
                    body.ty(),
                    RuntimeExprSeedKind::Match {
                        scrutinee: Box::new(value),
                        arms: vec![RuntimeExprMatchArmSeed::new(
                            arcweft_core::plan::RuntimePatternSeed::new(
                                value_type,
                                arcweft_core::plan::RuntimePatternSeedKind::Discard,
                            ),
                            None,
                            body,
                        )]
                        .into_boxed_slice(),
                    },
                ))
            }
            PureTryContinuation::WrapCarrier { owner } => {
                let boundary = self
                    .semantic_facts
                    .expression_scope(owner)
                    .and_then(crate::semantic_facts::RuntimeScopeFact::carrier_block)
                    .ok_or_else(|| format!("carrier block {owner:?} has no local carrier type"))?
                    .carrier_type();
                normalized_variant_expression_seed(boundary, 0, Some(value))
                    .map_err(|error| format!("carrier block {owner:?} success is invalid: {error}"))
            }
            PureTryContinuation::IfCondition {
                then_branch,
                else_branch,
                outer,
            } => {
                let then_expr = self.lower_with_try_continuation(then_branch, (*outer).clone())?;
                let else_expr = self.lower_with_try_continuation(else_branch, *outer)?;
                if then_expr.ty() != else_expr.ty() {
                    return Err("If Try branches do not produce one continuation type".to_owned());
                }
                Ok(RuntimeExprSeed::new(
                    then_expr.ty(),
                    RuntimeExprSeedKind::If {
                        condition: Box::new(value),
                        then_expr: Box::new(then_expr),
                        else_expr: Box::new(else_expr),
                    },
                ))
            }
            PureTryContinuation::MatchScrutinee { owner, outer } => {
                let expression = self
                    .module
                    .resolve_expr(owner)
                    .map_err(|error| format!("cannot resolve Match {owner:?}: {error}"))?;
                let HirExprKind::Match(matched) = expression.kind() else {
                    return Err(format!("Match continuation owner {owner:?} changed family"));
                };
                self.lower_match_continuation(matched, value, &outer)
            }
            PureTryContinuation::IfLetScrutinee { owner, outer } => {
                let expression = self
                    .module
                    .resolve_expr(owner)
                    .map_err(|error| format!("cannot resolve IfLet {owner:?}: {error}"))?;
                let HirExprKind::IfLet(branch) = expression.kind() else {
                    return Err(format!("IfLet continuation owner {owner:?} changed family"));
                };
                self.lower_if_let_continuation(branch, value, *outer)
            }
            PureTryContinuation::ShortCircuit {
                operator,
                right,
                outer,
            } => self.lower_short_circuit(value, operator, right, *outer),
            PureTryContinuation::PipeLeft { owner, outer } => {
                self.apply_pipe_left_continuation(owner, value, *outer)
            }
            PureTryContinuation::WrapSuccess { boundary } => {
                normalized_variant_expression_seed(boundary.as_ref(), 0, Some(value))
                    .map_err(|error| format!("function-site Try success is invalid: {error}"))
            }
        }
    }

    fn lower_pipe_continuation(
        &self,
        owner: ExprId,
        pipe: &arcweft_lang_hir::expr::HirPipeExpr,
        left: RuntimeExprSeed,
        continuation: PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        let binding = self.pipe_locals.get(&owner).cloned().ok_or_else(|| {
            format!("builder-issued once-only pipe local is missing for {owner:?}")
        })?;
        let left_type = self.expression_type(pipe.left())?;
        let pipe_fact = self
            .pipe(owner)
            .ok_or_else(|| format!("checked pipe fact is missing for {owner:?}"))?;
        let overrides = pipe_fact
            .placeholders()
            .iter()
            .map(|placeholder| {
                let use_row = self
                    .semantic_facts
                    .checked_synthetic_use(*placeholder)
                    .ok_or_else(|| format!("checked pipe use is missing for {placeholder:?}"))?;
                if use_row.owner() != CheckedSyntheticUseOwner::Pipe(pipe_fact.binding_identity()) {
                    return Err(format!(
                        "checked pipe use at {placeholder:?} has another owner"
                    ));
                }
                Ok((
                    *placeholder,
                    RuntimeExprSeed::new(
                        left_type,
                        RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                            binding.clone(),
                            runtime_local_read_mode(use_row.mode()),
                        )),
                    ),
                ))
            })
            .collect::<Result<RuntimeExpressionOverrides, String>>()?;
        let body = self
            .clone_with_overrides(overrides)
            .lower_with_try_continuation(pipe.right(), continuation)?;
        Ok(RuntimeExprSeed::new(
            body.ty(),
            RuntimeExprSeedKind::Let {
                binding,
                expr: Box::new(left),
                body: Box::new(body),
            },
        ))
    }

    fn apply_pipe_left_continuation(
        &self,
        owner: ExprId,
        value: RuntimeExprSeed,
        continuation: PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        let expression = self.resolve_expression(owner)?;
        let HirExprKind::Pipe(pipe) = expression.kind() else {
            return Err(format!("Pipe continuation owner {owner:?} changed family"));
        };
        self.lower_pipe_continuation(owner, pipe, value, continuation)
    }

    fn lower_if_continuation(
        &self,
        owner: ExprId,
        branch: &arcweft_lang_hir::expr::HirIfExpr,
        continuation: PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        if self.contains_executable_try(branch.condition())? {
            return self.lower_with_try_continuation(
                branch.condition(),
                PureTryContinuation::IfCondition {
                    then_branch: branch.then_branch(),
                    else_branch: branch.else_branch(),
                    outer: Box::new(continuation),
                },
            );
        }
        let condition = self.lower(branch.condition())?;
        let checked_result = if matches!(&continuation, PureTryContinuation::Return) {
            Some(self.expression_type(owner)?)
        } else {
            None
        };
        let then_expr =
            self.lower_with_try_continuation(branch.then_branch(), continuation.clone())?;
        let else_expr = self.lower_with_try_continuation(branch.else_branch(), continuation)?;
        let result_type = if let Some(checked_result) = checked_result {
            // Sema owns the branch join. Core validates each exact child against
            // this accepted result without rewriting its runtime identity.
            checked_result
        } else if then_expr.ty() == else_expr.ty() {
            then_expr.ty()
        } else {
            return Err(format!("If expression {owner:?} Try branches disagree"));
        };
        Ok(RuntimeExprSeed::new(
            result_type,
            RuntimeExprSeedKind::If {
                condition: Box::new(condition),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
        ))
    }

    fn lower_short_circuit(
        &self,
        condition: RuntimeExprSeed,
        operator: HirBinaryOp,
        right: ExprId,
        continuation: PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        let bool_type = self
            .semantic_facts
            .expression_type(right)
            .ok_or_else(|| format!("short-circuit right operand {right:?} has no type"))?;
        let literal = |value| {
            RuntimeExprSeed::new(
                bool_type.identity(),
                RuntimeExprSeedKind::Value(RuntimeValue::Bool(value)),
            )
        };
        let evaluated = self.lower_with_try_continuation(right, continuation.clone())?;
        let skipped = self.apply_try_continuation(
            literal(matches!(operator, HirBinaryOp::Or | HirBinaryOp::Implies)),
            continuation,
        )?;
        let (then_expr, else_expr) = match operator {
            HirBinaryOp::And | HirBinaryOp::Implies => (evaluated, skipped),
            HirBinaryOp::Or => (skipped, evaluated),
            _ => return Err("non-short-circuit operator reached short-circuit lowering".to_owned()),
        };
        if then_expr.ty() != else_expr.ty() {
            return Err("short-circuit Try branches disagree".to_owned());
        }
        Ok(RuntimeExprSeed::new(
            then_expr.ty(),
            RuntimeExprSeedKind::If {
                condition: Box::new(condition),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
        ))
    }

    fn lower_match_continuation(
        &self,
        matched: &arcweft_lang_hir::expr::HirMatchExpr,
        scrutinee: RuntimeExprSeed,
        continuation: &PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        let mut arms = Vec::with_capacity(matched.arms().len());
        let mut ty = None;
        for arm in matched.arms() {
            if let Some(guard) = arm.guard()
                && self.contains_executable_try(guard)?
            {
                return Err("Try in a pure Match guard requires guard-local CPS".to_owned());
            }
            let value = self.lower_with_try_continuation(arm.value(), continuation.clone())?;
            if ty.is_some_and(|ty| ty != value.ty()) {
                return Err("pure Match Try arms do not produce one continuation type".to_owned());
            }
            ty = Some(value.ty());
            arms.push(RuntimeExprMatchArmSeed::new(
                self.pattern().lower(arm.pattern())?,
                arm.guard()
                    .map(|guard| self.lower_guard(guard))
                    .transpose()?,
                value,
            ));
        }
        let ty = ty.ok_or_else(|| "pure Match has no checked arms".to_owned())?;
        Ok(RuntimeExprSeed::new(
            ty,
            RuntimeExprSeedKind::Match {
                scrutinee: Box::new(scrutinee),
                arms: arms.into_boxed_slice(),
            },
        ))
    }

    fn lower_if_let_continuation(
        &self,
        branch: &arcweft_lang_hir::expr::HirIfLetExpr,
        scrutinee: RuntimeExprSeed,
        continuation: PureTryContinuation,
    ) -> Result<RuntimeExprSeed, String> {
        if let Some(guard) = branch.guard()
            && self.contains_executable_try(guard)?
        {
            return Err("Try in a pure IfLet guard requires guard-local CPS".to_owned());
        }
        let then_expr =
            self.lower_with_try_continuation(branch.then_branch(), continuation.clone())?;
        let else_expr = self.lower_with_try_continuation(branch.else_branch(), continuation)?;
        if then_expr.ty() != else_expr.ty() {
            return Err("pure IfLet Try branches do not produce one continuation type".to_owned());
        }
        Ok(RuntimeExprSeed::new(
            then_expr.ty(),
            RuntimeExprSeedKind::IfLet {
                pattern: self.pattern().lower(branch.pattern())?,
                expr: Box::new(scrutinee),
                guard: branch
                    .guard()
                    .map(|guard| self.lower_guard(guard))
                    .transpose()?
                    .map(Box::new),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
        ))
    }

    fn lower_assignment_value(
        &self,
        statement: StmtId,
        value: RuntimeExprSeed,
        body: RuntimeExprSeed,
    ) -> Result<RuntimeExprSeed, String> {
        let place = self.assignment_place(statement)?;
        Ok(RuntimeExprSeed::new(
            body.ty(),
            RuntimeExprSeedKind::Assign {
                place,
                expr: Box::new(value),
                body: Box::new(body),
            },
        ))
    }

    pub(crate) fn lower_flow_assignment(
        &self,
        statement: StmtId,
        value: ExprId,
    ) -> Result<RuntimeFlowOpSeed, String> {
        self.lower_flow_assignment_value(statement, self.lower(value)?)
    }

    pub(crate) fn lower_flow_assignment_value(
        &self,
        statement: StmtId,
        value: RuntimeExprSeed,
    ) -> Result<RuntimeFlowOpSeed, String> {
        let place = self.assignment_place(statement)?;
        Ok(RuntimeFlowOpSeed::Assign { place, value })
    }

    fn assignment_place(
        &self,
        statement: StmtId,
    ) -> Result<arcweft_core::plan::RuntimeAssignmentSeed, String> {
        let assignment = self.assignment(statement).ok_or_else(|| {
            format!("checked assignment fact is missing for statement {statement:?}")
        })?;
        let hir = self
            .module
            .resolve_stmt(statement)
            .map_err(|error| error.to_string())?;
        let HirStmtKind::Assign { target, .. } = hir.kind() else {
            return Err(format!(
                "assignment {statement:?} has the wrong source family"
            ));
        };
        let place = assignment.place();
        let mode = CheckedLocalPlaceMode::Assign;
        let place = self.checked_place_seed(*target, place, mode)?;
        let access = self
            .semantic_facts
            .checked_local_place_access(*target)
            .ok_or_else(|| format!("checked assignment access is missing for {target:?}"))?;
        let initialization = |state| match state {
            arcweft_lang_sema::final_analysis::CheckedPlaceInitialization::Initialized => {
                arcweft_core::value::RuntimePlaceInitialization::Initialized
            }
            arcweft_lang_sema::final_analysis::CheckedPlaceInitialization::Uninitialized => {
                arcweft_core::value::RuntimePlaceInitialization::Uninitialized
            }
            arcweft_lang_sema::final_analysis::CheckedPlaceInitialization::Conditional => {
                arcweft_core::value::RuntimePlaceInitialization::Conditional
            }
        };
        let displacement = match access
            .displacement()
            .ok_or_else(|| format!("checked post-RHS displacement is missing for {target:?}"))?
        {
            arcweft_lang_sema::final_analysis::CheckedPlaceDisplacement::Unreachable => {
                arcweft_core::value::RuntimePlaceDisplacement::Unreachable
            }
            arcweft_lang_sema::final_analysis::CheckedPlaceDisplacement::Reachable {
                initialization: state,
                fields,
            } => {
                let fields = fields
                    .iter()
                    .map(|path| {
                        let fields = path
                            .fields()
                            .iter()
                            .map(|field| {
                                field
                                    .runtime_field()
                                    .map(|field| {
                                        RuntimeRecordFieldSeedId::from_zero_based(
                                            field.zero_based(),
                                        )
                                    })
                                    .ok_or_else(|| {
                                        "displaced child lacks an executable field coordinate"
                                            .to_owned()
                                    })
                            })
                            .collect::<Result<Box<[_]>, _>>()?;
                        Ok(arcweft_core::value::RuntimeDisplacedField {
                            fields,
                            initialization: initialization(path.initialization()),
                        })
                    })
                    .collect::<Result<Box<[_]>, String>>()?;
                arcweft_core::value::RuntimePlaceDisplacement::Reachable {
                    initialization: initialization(*state),
                    fields,
                }
            }
        };
        Ok(arcweft_core::plan::RuntimeAssignmentSeed {
            place,
            displacement,
        })
    }

    fn checked_place_seed(
        &self,
        source: ExprId,
        place: &RuntimeResolvedPlace,
        mode: CheckedLocalPlaceMode,
    ) -> Result<RuntimeMutablePlaceSeed, String> {
        let access = self
            .semantic_facts
            .checked_local_place_access(source)
            .ok_or_else(|| format!("checked place access is missing for {source:?}"))?;
        if access.mode() != mode || !place.matches_checked(access.place()) {
            return Err(format!(
                "place {source:?} disagrees with its checked access"
            ));
        }
        match place {
            RuntimeResolvedPlace::Local(local) => {
                Ok(RuntimeMutablePlaceSeed::Local(self.local(*local)?))
            }
            RuntimeResolvedPlace::Fields { base, fields } => Ok(RuntimeMutablePlaceSeed::Fields {
                base: self.local(*base)?,
                fields: fields
                    .iter()
                    .map(|field| RuntimeRecordFieldSeedId::from_zero_based(field.zero_based()))
                    .collect(),
            }),
        }
    }

    fn lower_resolved_value(&self, id: ExprId) -> Result<RuntimeExprSeedKind, String> {
        match self
            .value(id)
            .ok_or_else(|| format!("checked value fact is missing for expression {id:?}"))?
        {
            RuntimeResolvedValue::Local(local) => Ok(RuntimeExprSeedKind::Local(
                self.checked_local_read(CheckedLocalUseSite::Expression(id), *local)?,
            )),
            RuntimeResolvedValue::RegistryRead(read) => Ok(RuntimeExprSeedKind::RegistryRead {
                key: read.key().clone(),
                kind: read.kind(),
            }),
            RuntimeResolvedValue::LifetimePromotion { .. } => {
                Err(format!("promotion value {id:?} is not a path"))
            }
            RuntimeResolvedValue::Place(place) => Ok(RuntimeExprSeedKind::Local(
                self.checked_local_read(CheckedLocalUseSite::Expression(id), place.local())?,
            )),
            RuntimeResolvedValue::Constant(value) => Ok(RuntimeExprSeedKind::Value(value.clone())),
            RuntimeResolvedValue::Entity(entity) => {
                Ok(RuntimeExprSeedKind::EntityRef(entity.runtime_reference()))
            }
            RuntimeResolvedValue::DialogueLine(line) => Ok(RuntimeExprSeedKind::EntityRef(
                arcweft_core::value::RuntimeEntityReference::DialogueLine(line.clone()),
            )),
            RuntimeResolvedValue::ProjectCallable { target, .. } => {
                let state = match target {
                    RuntimeProjectCallableValueTarget::Closed { instance, .. } => self
                        .project_callable_states
                        .and_then(|states| states.get(instance))
                        .and_then(|states| states.first())
                        .cloned(),
                    RuntimeProjectCallableValueTarget::Source(source) => self
                        .callable_sources
                        .and_then(|sources| sources.get(source))
                        .cloned(),
                }
                .ok_or_else(|| {
                    format!(
                        "project declaration value {id:?} has no admitted initial callable state"
                    )
                })?;
                Ok(RuntimeExprSeedKind::MakeCallable {
                    state,
                    captures: Box::new([]),
                })
            }
            RuntimeResolvedValue::ExternalCallable(value) => {
                let key = crate::flow::ExternalCallableKey::of(value);
                let state = self.environment_callable_states
                    .and_then(|states| states.get(&key))
                    .and_then(|states| states.first()).cloned()
                    .ok_or_else(|| format!("environment declaration value {id:?} has no admitted initial callable state"))?;
                Ok(RuntimeExprSeedKind::MakeCallable {
                    state,
                    captures: Box::new([]),
                })
            }
            RuntimeResolvedValue::Intrinsic(_) | RuntimeResolvedValue::Registered(_) => {
                Err(format!(
                    "resolved callable/project value at {id:?} requires a builder-issued runtime function-value identity"
                ))
            }
        }
    }

    fn checked_local_read(
        &self,
        site: CheckedLocalUseSite,
        local: LocalId,
    ) -> Result<RuntimeLocalReadSeed, String> {
        let checked = self
            .semantic_facts
            .checked_local_value_transfer(site)
            .ok_or_else(|| format!("checked local use is missing for {site:?}"))?;
        if checked.local() != local {
            return Err(format!(
                "checked local use at {site:?} targets {:?}, not {local:?}",
                checked.local()
            ));
        }
        Ok(RuntimeLocalReadSeed::new(
            self.local(local)?,
            runtime_local_read_mode(checked.mode()),
        ))
    }

    fn lower_closure(&self, id: ExprId) -> Result<RuntimeExprSeedKind, String> {
        let fact = self
            .semantic_facts
            .closure_instance(id)
            .ok_or_else(|| format!("closed project closure fact is missing for {id:?}"))?;
        let site = self
            .closure_sites
            .and_then(|sites| sites.get(fact.key()))
            .cloned()
            .ok_or_else(|| {
                format!(
                    "builder-issued project closure function site is missing for {:?}",
                    fact.key()
                )
            })?;
        let captures = fact
            .captures()
            .iter()
            .map(|capture| {
                let value = RuntimeExprSeed::new(
                    self.local_type(capture.source())?,
                    RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                        self.local(capture.source())?,
                        runtime_local_read_mode(capture.transfer().mode()),
                    )),
                );
                if value.ty() != capture.ty().identity() {
                    return Err(format!(
                        "project closure {:?} capture {} type disagrees with its closed ABI",
                        fact.key(),
                        capture.position()
                    ));
                }
                Ok(value)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(RuntimeExprSeedKind::Function {
            site,
            captures: captures.into_boxed_slice(),
        })
    }

    fn lower_unit_variant(&self, id: ExprId) -> Result<RuntimeExprSeedKind, String> {
        let selected = self
            .expression_variant(id)
            .ok_or_else(|| format!("checked variant fact is missing for expression {id:?}"))?;
        if selected
            .selected_payload_type()
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err(format!(
                "payload-bearing variant at {id:?} was selected without a payload"
            ));
        }
        Ok(RuntimeExprSeedKind::Variant {
            ordinal: selected
                .checked_selection()
                .map_err(|error| error.to_string())?
                .ordinal(),
            payload: None,
        })
    }

    fn lower_presentation_handle_target(
        &self,
        receiver: ExprId,
    ) -> Result<arcweft_core::plan::RuntimeValueTargetSeed, String> {
        use arcweft_core::plan::RuntimeValueTargetSeed;
        if let Some(access) = self.semantic_facts.checked_local_place_access(receiver)
            && access.mode() == CheckedLocalPlaceMode::Inspect
        {
            let place = RuntimeResolvedPlace::try_from_checked(access.place())
                .ok_or_else(|| format!("handle receiver {receiver:?} has no storage coordinate"))?;
            return Ok(RuntimeValueTargetSeed::Inspect(self.checked_place_seed(
                receiver,
                &place,
                CheckedLocalPlaceMode::Inspect,
            )?));
        }
        if let Some(transfer) = self
            .semantic_facts
            .checked_local_value_transfer(CheckedLocalUseSite::Expression(receiver))
            && transfer.mode() == CheckedLocalReadMode::Move
        {
            let fields = transfer
                .fields()
                .iter()
                .map(|field| {
                    field
                        .runtime_field()
                        .map(|field| RuntimeRecordFieldSeedId::from_zero_based(field.zero_based()))
                        .ok_or_else(|| {
                            format!("handle receiver {receiver:?} lacks a stored field coordinate")
                        })
                })
                .collect::<Result<Box<[_]>, _>>()?;
            let base = self.local(transfer.local())?;
            let place = if fields.is_empty() {
                RuntimeMutablePlaceSeed::Local(base)
            } else {
                RuntimeMutablePlaceSeed::Fields { base, fields }
            };
            return Ok(RuntimeValueTargetSeed::Take(place));
        }
        Ok(RuntimeValueTargetSeed::Value(Box::new(
            self.lower_source(receiver)?,
        )))
    }

    #[allow(
        clippy::too_many_lines,
        reason = "the closed call target projection remains together"
    )]
    fn lower_call(
        &self,
        id: ExprId,
        call: &arcweft_lang_hir::expr::HirCallInvocation,
    ) -> Result<RuntimeExprSeedKind, String> {
        let selected = self.call(id)?;
        if let RuntimeResolvedCallDispatch::Static(
            RuntimeResolvedStaticCallTarget::PresentationHandleMethod { method, receiver },
        ) = selected.dispatch()
        {
            return Ok(RuntimeExprSeedKind::PresentationHandleMethod {
                method: *method,
                target: self.lower_presentation_handle_target(*receiver)?,
            });
        }
        if let RuntimeResolvedCallDispatch::Static(
            RuntimeResolvedStaticCallTarget::StandardMapPrefix(map),
        ) = selected.dispatch()
        {
            let site = self
                .map_functions
                .and_then(|sites| sites.get(&id))
                .ok_or_else(|| {
                    format!("Map prefix {id:?} has no admitted executable function site")
                })?;
            return Ok(RuntimeExprSeedKind::Function {
                site: site.clone(),
                captures: Box::new([self.lower(map.mapping())?]),
            });
        }
        if let Some(mutation) = selected.mutation() {
            let (source, place) = match mutation {
                RuntimeResolvedCallMutation::VecPopFront { source, place }
                | RuntimeResolvedCallMutation::VecPop { source, place }
                | RuntimeResolvedCallMutation::VecPush { source, place } => (source, place),
            };
            let place = self.checked_place_seed(*source, place, CheckedLocalPlaceMode::Mutate)?;
            return match mutation {
                RuntimeResolvedCallMutation::VecPopFront { .. } => {
                    Ok(RuntimeExprSeedKind::SequencePopFront { place })
                }
                RuntimeResolvedCallMutation::VecPop { .. } => {
                    Ok(RuntimeExprSeedKind::SequencePopBack { place })
                }
                RuntimeResolvedCallMutation::VecPush { .. } => {
                    let Some(RuntimeResolvedCallOperandSource::Expression(value)) = selected
                        .operands()
                        .get(1)
                        .map(RuntimeResolvedCallOperand::source)
                    else {
                        return Err(format!(
                            "Vec.push call {id:?} lacks its checked value source"
                        ));
                    };
                    Ok(RuntimeExprSeedKind::SequencePush {
                        place,
                        value: Box::new(self.lower_source(value)?),
                    })
                }
            };
        }
        if let RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::StandardMap(
            _,
        )) = selected.dispatch()
        {
            return Err(format!(
                "Map call {id:?} requires its admitted control context"
            ));
        }
        if let RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Format(
            formatted,
        )) = selected.dispatch()
        {
            return self.lower_format_call(id, selected, formatted);
        }
        let operands = selected.operands();
        if selected.requires_specialized_operand_anf() {
            if selected.attached_content().is_some() {
                return Err(format!(
                    "specialized call {id:?} cannot carry attached content outside its admitted source-row ABI"
                ));
            }
            let lowered = self.lower_call_operands(id, selected)?;
            return self.lower_specialized_call(id, selected, lowered, operands);
        }
        let lowered = self.lower_call_operands(id, selected)?;
        let values = lowered
            .iter()
            .map(|(value, mode)| (value.clone(), *mode))
            .collect::<Vec<_>>();
        if matches!(
            selected.dispatch(),
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Intrinsic(
                RuntimeIntrinsic::CoreSeqSum
            ))
        ) {
            let [(source, RuntimeCallArgumentMode::Value)] = values.as_slice() else {
                return Err(format!("sequence sum {id:?} requires one checked receiver"));
            };
            return Ok(RuntimeExprSeedKind::Sum {
                source: Box::new(source.clone()),
            });
        }
        let arguments = self.lower_function_arguments(id, selected, &values)?;
        match selected.dispatch() {
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Intrinsic(
                intrinsic,
            )) => Ok(RuntimeExprSeedKind::Call {
                callee: RuntimeCallTarget::intrinsic(*intrinsic),
                args: arguments.into_boxed_slice(),
            }),
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::PresentationSlot(call),
            ) => Ok(RuntimeExprSeedKind::Call {
                callee: RuntimeCallTarget::PresentationSlot(*call),
                args: arguments.into_boxed_slice(),
            }),
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::PresentationFactory { call, .. },
            ) => Ok(RuntimeExprSeedKind::Call {
                callee: RuntimeCallTarget::PresentationFactory(Arc::clone(call)),
                args: arguments.into_boxed_slice(),
            }),
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::PresentationView { call, .. },
            ) => Ok(RuntimeExprSeedKind::Call {
                callee: RuntimeCallTarget::PresentationView(Arc::clone(call)),
                args: arguments.into_boxed_slice(),
            }),
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Format(_)) => {
                unreachable!("formatter is lowered before generic call operands")
            }
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Agent(_))
            | RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::VecPopFront)
            | RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::VecPop)
            | RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::VecPush)
            | RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::AgentProbeComparison(_),
            )
            | RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::AgentDiagnosticsHasError
                | RuntimeResolvedStaticCallTarget::AgentFieldMethod(_),
            )
            | RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Variant(_))
            | RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::RecordConstructor { .. },
            )
            | RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::CharacterDialogue(_),
            )
            | RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Reduction(_))
            | RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Traverse) => {
                unreachable!("specialized dispatch was handled by source-row ANF")
            }
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::PresentationHandleMethod { .. },
            ) => {
                unreachable!("presentation handle receiver is lowered before call operands")
            }
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Declaration(
                _,
            )) => Err(format!(
                "declaration call {id:?} has no flow-owned project-call projection"
            )),
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::FlowTransfer(
                _,
            )) => Err(format!("Flow transfer {id:?} requires a Goto statement")),
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::StandardMap(
                _,
            )) => unreachable!("standard map is lowered before generic call operands"),
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::StandardMapPrefix(_),
            ) => unreachable!("Map prefix is lowered before generic call operands"),
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Registered(
                registered,
            )) => {
                let mut callee = registered
                    .runtime_target()
                    .map_err(|error| error.to_string())?;
                if let RuntimeCallTarget::External(call) = callee {
                    let mut operands = selected
                        .operands()
                        .iter()
                        .map(|operand| {
                            let expansion_width = match operand.projection() {
                                RuntimeResolvedCallOperandProjection::Scalar => 1,
                                RuntimeResolvedCallOperandProjection::SpreadContainer(_) => {
                                    match operand.ty().shape() {
                                        RuntimeTypeShape::Tuple(items) => {
                                            u32::try_from(items.len())
                                                .map_err(|_| "external tuple width exceeds u32")?
                                        }
                                        RuntimeTypeShape::Array { length, .. } => length
                                            .constant()
                                            .and_then(|length| u32::try_from(length).ok())
                                            .ok_or("external array width is not closed u32")?,
                                        _ => {
                                            return Err(
                                                "external operand has no fixed expansion width",
                                            );
                                        }
                                    }
                                }
                            };
                            Ok(arcweft_core::value::RuntimeExternalCallOperand {
                                projection: arcweft_core::value::RuntimeExternalCallOperandProjection::Value,
                                parameter: operand.parameter().map(|parameter| {
                                    arcweft_core::plan::RuntimeCallableParameterCoordinate {
                                        group: parameter.group(),
                                        parameter: parameter.parameter(),
                                    }
                                }),
                                abi_position: operand.abi_position(),
                                expansion_width,
                            })
                        })
                        .collect::<Result<Vec<_>, &str>>()?;
                    if let Some(attached) = selected.positioned_attached_content() {
                        operands.push(arcweft_core::value::RuntimeExternalCallOperand {
                            projection:
                                arcweft_core::value::RuntimeExternalCallOperandProjection::Value,
                            parameter: None,
                            abi_position: attached.abi_position(),
                            expansion_width: 1,
                        });
                    }
                    callee = RuntimeCallTarget::External(
                        call.with_operands(operands.into_boxed_slice())
                            .map_err(|error| error.to_string())?,
                    );
                }
                Ok(RuntimeExprSeedKind::Call {
                    callee,
                    args: arguments.into_boxed_slice(),
                })
            }
            RuntimeResolvedCallDispatch::Value { callee } => {
                if call.callee().value_expression() != Some(*callee) {
                    return Err(format!(
                        "value callee projection for {id:?} does not match final HIR"
                    ));
                }
                Ok(RuntimeExprSeedKind::Apply {
                    callee: Box::new(self.lower(*callee)?),
                    args: arguments.into_boxed_slice(),
                })
            }
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::TraitMethod {
                method,
                ..
            }) => {
                let receiver_type = operands
                    .iter()
                    .find(|operand| {
                        matches!(operand.origin(), RuntimeResolvedCallOperandOrigin::Receiver)
                    })
                    .ok_or_else(|| format!("trait call {id:?} has no checked receiver"))?
                    .ty();
                let method_key =
                    RuntimeTraitMethodInstanceKey::new(method.clone(), receiver_type.identity());
                let scalar_values = self.scalar_values(id, &values)?;
                let receiver = self.exact_scalar_operand_value(
                    id,
                    &values,
                    operands,
                    "trait receiver",
                    |operand| {
                        matches!(operand.origin(), RuntimeResolvedCallOperandOrigin::Receiver)
                    },
                )?;
                let mut args = Vec::new();
                for (abi_position, source) in selected
                    .abi_operands()
                    .filter(|operand| {
                        !matches!(operand.origin(), RuntimeResolvedCallOperandOrigin::Receiver)
                    })
                    .enumerate()
                {
                    let source_index = operands
                        .iter()
                        .position(|candidate| candidate == source)
                        .ok_or_else(|| {
                            format!("trait call {id:?} lost a checked source operand")
                        })?;
                    let value = scalar_values
                        .get(source_index)
                        .cloned()
                        .ok_or_else(|| format!("trait call {id:?} lost a scalar source operand"))?;
                    let abi_position = u32::try_from(abi_position)
                        .map_err(|_| format!("trait call {id:?} has too many runtime arguments"))?;
                    args.push(RuntimeCallArgumentSeed::new(
                        value,
                        RuntimeCallArgumentMode::Value,
                        abi_position,
                    ));
                }
                Ok(RuntimeExprSeedKind::TraitCall {
                    callable: self
                        .trait_methods
                        .get(&method_key)
                        .cloned()
                        .ok_or_else(|| {
                            format!(
                                "builder-issued trait-method seed is missing for {method_key:?}"
                            )
                        })?,
                    receiver: Box::new(receiver),
                    args: args.into_boxed_slice(),
                })
            }
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Host(_)) => Err(
                format!("host call {id:?} is effectful and cannot enter pure expression lowering"),
            ),
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::ProgramNeed(
                _,
            )) => Err(format!(
                "Program Need call {id:?} requires its flow-owned producer lowering"
            )),
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Line(_)) => Err(
                format!("line capability call {id:?} must be consumed by typed line-plan lowering"),
            ),
        }
    }

    fn lower_format_call(
        &self,
        id: ExprId,
        selected: &RuntimeResolvedCall,
        formatted: &crate::semantic_facts::RuntimeResolvedFormatCall,
    ) -> Result<RuntimeExprSeedKind, String> {
        let content = RuntimeDialogueOpaqueRole::Content.semantic_identity();
        if self.expression_type(id)? != content
            || selected.result() != RuntimeCallResultShape::Value
            || selected.attached_content().is_some()
            || selected.project_function().is_some()
        {
            return Err(format!(
                "formatter call {id:?} has an invalid Content result contract"
            ));
        }
        let key = RuntimeFormatTemplateKey::for_call(self.semantic_facts.scope(), formatted);
        let attempt = self
            .format_attempts
            .and_then(|attempts| attempts.get(&key))
            .cloned();
        let template = self
            .facts
            .format_template(&key)
            .ok_or_else(|| format!("formatter call {id:?} has no exact scoped template"))?
            .template();
        let [slot] = template.slots() else {
            return Err(format!(
                "formatter call {id:?} does not own one Content slot"
            ));
        };
        if slot.role() != RuntimeDialogueValueRole::Formatted
            || slot.semantic_type() != content
            || !template.marks().is_empty()
            || !template.effects().is_empty()
        {
            return Err(format!(
                "formatter call {id:?} has an invalid template schema"
            ));
        }
        let checked = formatted.checked();
        let policy = checked.failure_policy();
        let expected = [
            Some(checked.value()),
            checked.style(),
            checked.locale(),
            checked.currency(),
            checked.none(),
            checked.color(),
            match policy {
                CheckedFmtFailurePolicy::OnError(source) => Some(source),
                _ => None,
            },
            match policy {
                CheckedFmtFailurePolicy::FallbackText(source) => Some(source),
                _ => None,
            },
            match policy {
                CheckedFmtFailurePolicy::DiscardError(source) => Some(source),
                _ => None,
            },
        ];
        let parameters = [
            (FmtParameterId::Value, RuntimeFmtParameterId::Value),
            (FmtParameterId::Style, RuntimeFmtParameterId::Style),
            (FmtParameterId::Locale, RuntimeFmtParameterId::Locale),
            (FmtParameterId::Currency, RuntimeFmtParameterId::Currency),
            (FmtParameterId::NoneValue, RuntimeFmtParameterId::NoneValue),
            (FmtParameterId::Color, RuntimeFmtParameterId::Color),
            (FmtParameterId::OnError, RuntimeFmtParameterId::OnError),
            (FmtParameterId::Fallback, RuntimeFmtParameterId::Fallback),
            (
                FmtParameterId::DiscardError,
                RuntimeFmtParameterId::DiscardError,
            ),
        ];
        let mut seen = [false; 9];
        let mut operands = Vec::with_capacity(selected.operands().len());
        for operand in selected.operands() {
            let Some(parameter) = operand.parameter() else {
                return Err(format!("formatter call {id:?} has an unbound operand"));
            };
            let Some((_, identity)) = parameters.iter().find(|(schema, _)| {
                parameter.group() == 0 && parameter.parameter() == schema.index() as u32
            }) else {
                return Err(format!("formatter call {id:?} has an unknown parameter"));
            };
            let index = identity.index();
            if seen[index]
                || !matches!(
                    operand.projection(),
                    RuntimeResolvedCallOperandProjection::Scalar
                )
                || !matches!(
                    (expected[index], operand.source()),
                    (Some(source), RuntimeResolvedCallOperandSource::Expression(owner))
                        if source.owner() == owner
                )
            {
                return Err(format!(
                    "formatter call {id:?} has a conflicting selected operand"
                ));
            }
            seen[index] = true;
            if index == FmtParameterId::Value.index() && !formatted.admits_primary(operand.ty()) {
                return Err(format!(
                    "formatter call {id:?} has an invalid display witness"
                ));
            }
            if attempt.is_none() {
                operands.push(RuntimeFormatContentOperandSeed {
                    definition: self
                        .semantic_facts
                        .expression_coordinate(id)
                        .ok_or_else(|| {
                            format!("formatter call {id:?} has no accepted function owner")
                        })?
                        .runtime_function_definition()
                        .map_err(|error| error.to_string())?
                        .generated_child(
                            arcweft_core::plan::RuntimeGeneratedFunctionRole::FormatOperand {
                                parameter: *identity,
                            },
                        ),
                    parameter: *identity,
                    expression: self.lower_scalar_operand_source(operand.source(), operand.ty())?,
                });
            }
        }
        if seen
            .iter()
            .enumerate()
            .any(|(index, seen)| *seen != expected[index].is_some())
        {
            return Err(format!(
                "formatter call {id:?} is missing a selected parameter"
            ));
        }
        let project_method = formatted
            .display_witness()
            .project_conformance()
            .map(|conformance| {
                let self_type = formatted.project_self_type().ok_or_else(|| {
                    format!("formatter call {id:?} has no closed project self type")
                })?;
                let key = RuntimeTraitMethodInstanceKey::new(
                    conformance.method_declaration().clone(),
                    self_type.identity(),
                );
                self.trait_methods.get(&key).cloned().ok_or_else(|| {
                    format!("formatter call {id:?} has no selected project DisplayText method")
                })
            })
            .transpose()?;
        Ok(RuntimeExprSeedKind::FormatContent {
            template: template.id(),
            attempt,
            operands: operands.into_boxed_slice(),
            project_method,
            project_option: matches!(
                formatted.display_witness(),
                arcweft_lang_sema::checked_rich_text::CheckedDisplayWitness::OptionProject(_)
            ),
        })
    }

    /// Lower structural call payloads only after their complete source row has
    /// been materialized into synthetic locals.  The payload may then inspect
    /// those locals in ABI/semantic-role order without changing evaluation
    /// order of the original source expressions.
    fn lower_specialized_call(
        &self,
        id: ExprId,
        selected: &RuntimeResolvedCall,
        lowered: Vec<(RuntimeExprSeed, RuntimeCallArgumentMode)>,
        operands: &[RuntimeResolvedCallOperand],
    ) -> Result<RuntimeExprSeedKind, String> {
        if lowered.len() != operands.len() {
            return Err(format!(
                "specialized call {id:?} lost a source operand during source-row lowering"
            ));
        }
        let local_map = self.specialized_operand_locals.ok_or_else(|| {
            format!("specialized call {id:?} has no admitted source-row ANF local map")
        })?;
        let local_values = lowered
            .iter()
            .enumerate()
            .map(|(source_index, (value, mode))| {
                if *mode != RuntimeCallArgumentMode::Value {
                    return Err(format!(
                        "specialized call {id:?} cannot consume a spread source operand at index {source_index}"
                    ));
                }
                let source_index = u32::try_from(source_index).map_err(|_| {
                    format!(
                        "specialized call {id:?} source operand index exceeds checked limits"
                    )
                })?;
                let local = local_map
                    .get(&(id, source_index))
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "specialized call {id:?} source operand {source_index} has no admitted ANF local"
                        )
                    })?;
                Ok((
                    RuntimeExprSeed::new(
                        value.ty(),
                        RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                            local,
                            RuntimeLocalReadMode::Move,
                        )),
                    ),
                    RuntimeCallArgumentMode::Value,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let body = match selected.dispatch() {
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Traverse) => {
                let source = self.exact_scalar_operand_value(
                    id,
                    &local_values,
                    operands,
                    "traversal source",
                    |operand| {
                        matches!(operand.origin(), RuntimeResolvedCallOperandOrigin::Receiver)
                    },
                )?;
                let mapping = self.exact_scalar_operand_value(
                    id,
                    &local_values,
                    operands,
                    "traversal mapping",
                    |operand| {
                        operand.parameter() == Some(RuntimeCallParameterCoordinate::new(0, 0))
                    },
                )?;
                RuntimeExprSeedKind::Tuple(Box::new([source, mapping]))
            }
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::CharacterDialogue(dialogue),
            ) => {
                let value = |index: u32| {
                    usize::try_from(index)
                        .ok()
                        .and_then(|index| local_values.get(index))
                        .map(|(value, _)| value.clone())
                        .ok_or_else(|| {
                            format!("CharacterDialogue call {id:?} lost source operand {index}")
                        })
                };
                let fields = dialogue
                    .fields()
                    .iter()
                    .map(|field| {
                        Ok(CharacterDialoguePatchField {
                            coordinate: field.coordinate.clone(),
                            operation: match field.operation {
                                CharacterDialoguePatchOperation::Set(index) => {
                                    CharacterDialoguePatchOperation::Set(value(index)?)
                                }
                                CharacterDialoguePatchOperation::Clear => {
                                    CharacterDialoguePatchOperation::Clear
                                }
                            },
                        })
                    })
                    .collect::<Result<Box<[_]>, String>>()?;
                RuntimeExprSeedKind::CharacterDialogue {
                    operation: dialogue.operation(),
                    target: Box::new(value(dialogue.target())?),
                    fields,
                }
            }
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Agent(
                intrinsic,
            )) => self.lower_agent_intrinsic(id, *intrinsic, &local_values, selected)?,
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::AgentProbeComparison(operation),
            ) => self.lower_agent_compare(id, *operation, &local_values, operands)?,
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::AgentDiagnosticsHasError,
            ) => RuntimeExprSeedKind::Agent(RuntimeAgentExprSeed::PredicateDiagnosticsHasError {
                diagnostics: Box::new(self.exact_scalar_operand_value(
                    id,
                    &local_values,
                    operands,
                    "diagnostics receiver",
                    |operand| {
                        matches!(operand.origin(), RuntimeResolvedCallOperandOrigin::Receiver)
                    },
                )?),
            }),
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::AgentFieldMethod(field),
            ) => RuntimeExprSeedKind::Field {
                target: RuntimeValueTargetSeed::Value(Box::new(self.exact_scalar_operand_value(
                    id,
                    &local_values,
                    operands,
                    "Agent field receiver",
                    |operand| {
                        matches!(operand.origin(), RuntimeResolvedCallOperandOrigin::Receiver)
                    },
                )?)),
                field: RuntimeFieldProjectionSeed::Agent(*field),
            },
            RuntimeResolvedCallDispatch::Static(
                RuntimeResolvedStaticCallTarget::RecordConstructor { record, .. },
            ) => {
                let fields = record
                    .fields()
                    .iter()
                    .enumerate()
                    .map(|(ordinal, field)| {
                        let ordinal = u32::try_from(ordinal).map_err(|_| {
                            format!("record constructor {id:?} has too many fields")
                        })?;
                        let value = self.exact_scalar_operand_value(
                            id,
                            &local_values,
                            operands,
                            "record field",
                            |operand| {
                                operand.parameter()
                                    == Some(RuntimeCallParameterCoordinate::new(0, ordinal))
                            },
                        )?;
                        if value.ty() != field.ty().identity() {
                            return Err(format!(
                                "record constructor {id:?} field {ordinal} has another type"
                            ));
                        }
                        Ok(RuntimeNominalRecordFieldSeed::new(
                            RuntimeRecordFieldSeedId::from_zero_based(ordinal),
                            value,
                        ))
                    })
                    .collect::<Result<Box<[_]>, String>>()?;
                RuntimeExprSeedKind::NominalRecord(fields)
            }
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Variant(
                variant,
            )) => {
                self.validate_variant_call_payload(id, selected, variant)?;
                let scalar_values = self.abi_scalar_values(id, &local_values, selected)?;
                let payload_ty = variant
                    .selected_payload_type()
                    .map_err(|error| error.to_string())?;
                let payload = match payload_ty {
                    None if scalar_values.is_empty() => None,
                    Some(payload) if matches!(payload.shape(), RuntimeTypeShape::Tuple(_)) => {
                        Some(Box::new(RuntimeExprSeed::new(
                            payload.identity(),
                            RuntimeExprSeedKind::Tuple(scalar_values.into_boxed_slice()),
                        )))
                    }
                    Some(payload)
                        if matches!(payload.shape(), RuntimeTypeShape::Record(fields)
                            if fields.len() == scalar_values.len() && fields.iter().zip(&scalar_values)
                                .all(|(field, value)| field.ty().identity() == value.ty())) =>
                    {
                        let fields = scalar_values
                            .into_iter()
                            .enumerate()
                            .map(|(ordinal, value)| {
                                let ordinal = u32::try_from(ordinal).map_err(|_| {
                                    format!("variant constructor {id:?} has too many fields")
                                })?;
                                Ok(RuntimeNominalRecordFieldSeed::new(
                                    RuntimeRecordFieldSeedId::from_zero_based(ordinal),
                                    value,
                                ))
                            })
                            .collect::<Result<Box<[_]>, String>>()?;
                        Some(Box::new(RuntimeExprSeed::new(
                            payload.identity(),
                            RuntimeExprSeedKind::NominalRecord(fields),
                        )))
                    }
                    Some(payload)
                        if scalar_values.len() == 1
                            && scalar_values
                                .first()
                                .is_some_and(|value| value.ty() == payload.identity()) =>
                    {
                        scalar_values.into_iter().next().map(Box::new)
                    }
                    Some(payload) if self.is_inline_failure_fallback(variant, payload)? => {
                        let [text] = scalar_values.as_slice() else {
                            return Err(format!(
                                "InlineFailure.fallback at {id:?} requires one text or InlineFallback value"
                            ));
                        };
                        Some(Box::new(self.lower_inline_failure_fallback_text(
                            id,
                            text.clone(),
                            payload,
                        )?))
                    }
                    Some(_) => {
                        return Err(format!(
                            "variant constructor at {id:?} requires a non-positional payload"
                        ));
                    }
                    None => {
                        return Err(format!(
                            "unit variant constructor at {id:?} received payload operands"
                        ));
                    }
                };
                RuntimeExprSeedKind::Variant {
                    ordinal: variant
                        .checked_selection()
                        .map_err(|error| error.to_string())?
                        .ordinal(),
                    payload,
                }
            }
            RuntimeResolvedCallDispatch::Static(RuntimeResolvedStaticCallTarget::Reduction(
                RuntimeReductionConstructor::Unchanged,
            )) => RuntimeExprSeedKind::ReductionUnchanged {
                state: Box::new(self.exact_scalar_operand_value(
                    id,
                    &local_values,
                    operands,
                    "reduction state",
                    |operand| {
                        matches!(
                            operand.origin(),
                            RuntimeResolvedCallOperandOrigin::Argument { .. }
                        ) && operand.parameter() == Some(RuntimeCallParameterCoordinate::new(0, 0))
                    },
                )?),
            },
            _ => {
                return Err(format!(
                    "call {id:?} changed dispatch while lowering its specialized source row"
                ));
            }
        };
        let result_ty = self.expression_source_type(id)?;
        let body = RuntimeExprSeed::new(result_ty, body);
        let body = lowered
            .into_iter()
            .enumerate()
            .rev()
            .try_fold(body, |body, (source_index, (source, _))| {
                let source_index = u32::try_from(source_index).map_err(|_| {
                    format!(
                        "specialized call {id:?} source operand index exceeds checked limits"
                    )
                })?;
                let binding = local_map
                    .get(&(id, source_index))
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "specialized call {id:?} source operand {source_index} has no admitted ANF local"
                        )
                    })?;
                Ok::<_, String>(RuntimeExprSeed::new(
                    result_ty,
                    RuntimeExprSeedKind::Let {
                        binding,
                        expr: Box::new(source),
                        body: Box::new(body),
                    },
                ))
            })?;
        Ok(body.kind().clone())
    }

    fn is_inline_failure_fallback(
        &self,
        variant: &RuntimeResolvedVariant,
        payload: &RuntimeNormalizedType,
    ) -> Result<bool, String> {
        let Some(policy_types) = self.facts.character_dialogue_policy_types() else {
            return Ok(false);
        };
        let Some(failure_owner) =
            CharacterDialoguePolicyTypeGraph::owner_for_language_type("InlineFailure")
        else {
            return Ok(false);
        };
        let Some(fallback_owner) =
            CharacterDialoguePolicyTypeGraph::owner_for_language_type("InlineFallback")
        else {
            return Ok(false);
        };
        Ok(
            variant.owner().semantic_identity() == policy_types.semantic_identity(failure_owner)
                && variant.selected_name().map_err(|error| error.to_string())? == "Fallback"
                && policy_types.owner_for_semantic_identity(payload.identity())
                    == Some(fallback_owner),
        )
    }

    fn is_character_dialogue_policy_variant(&self, variant: &RuntimeResolvedVariant) -> bool {
        self.facts
            .character_dialogue_policy_types()
            .is_some_and(|policy_types| {
                policy_types
                    .owner_for_semantic_identity(variant.owner().semantic_identity())
                    .is_some()
            })
    }

    fn lower_inline_failure_fallback_text(
        &self,
        id: ExprId,
        text: RuntimeExprSeed,
        expected: &RuntimeNormalizedType,
    ) -> Result<RuntimeExprSeed, String> {
        let policy_types = self
            .facts
            .character_dialogue_policy_types()
            .ok_or_else(|| {
                format!("InlineFailure.fallback at {id:?} has no accepted policy graph")
            })?;
        let fallback_owner =
            CharacterDialoguePolicyTypeGraph::owner_for_language_type("InlineFallback")
                .ok_or_else(|| "accepted policy graph has no InlineFallback owner".to_owned())?;
        let style_owner =
            CharacterDialoguePolicyTypeGraph::owner_for_language_type("FallbackStyle")
                .ok_or_else(|| "accepted policy graph has no FallbackStyle owner".to_owned())?;
        let text_case = policy_types
            .cases(fallback_owner)
            .iter()
            .find(|case| case.language_name() == "text")
            .ok_or_else(|| "accepted InlineFallback graph has no text case".to_owned())?;
        let text_variant = RuntimeResolvedVariant::character_dialogue_policy(
            Arc::clone(policy_types),
            fallback_owner,
            text_case.ordinal(),
            text_case.language_name(),
        )
        .map_err(|error| error.to_string())?;
        let tuple_type = text_variant
            .selected_payload_type()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "InlineFallback.text has no graph-owned tuple payload".to_owned())?;
        let RuntimeTypeShape::Tuple(items) = tuple_type.shape() else {
            return Err("InlineFallback.text payload is not the graph-owned tuple".to_owned());
        };
        let [text_type, style_type] = items.as_ref() else {
            return Err("InlineFallback.text graph payload does not have two fields".to_owned());
        };
        if text.ty() != text_type.identity()
            || policy_types.owner_for_semantic_identity(style_type.identity()) != Some(style_owner)
        {
            return Err(format!(
                "InlineFailure.fallback at {id:?} does not match the graph-owned text and style payloads"
            ));
        }
        let plain_case = policy_types
            .cases(style_owner)
            .iter()
            .find(|case| case.language_name() == "plain")
            .ok_or_else(|| "accepted FallbackStyle graph has no plain case".to_owned())?;
        let plain_variant = RuntimeResolvedVariant::character_dialogue_policy(
            Arc::clone(policy_types),
            style_owner,
            plain_case.ordinal(),
            plain_case.language_name(),
        )
        .map_err(|error| error.to_string())?;
        if plain_variant
            .selected_payload_type()
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err("FallbackStyle.plain unexpectedly has a payload".to_owned());
        }
        let plain = RuntimeExprSeed::new(
            plain_variant.owner().semantic_identity(),
            RuntimeExprSeedKind::Variant {
                ordinal: plain_case.ordinal(),
                payload: None,
            },
        );
        let tuple = RuntimeExprSeed::new(
            tuple_type.identity(),
            RuntimeExprSeedKind::Tuple(Box::new([text, plain])),
        );
        let fallback = RuntimeExprSeed::new(
            text_variant.owner().semantic_identity(),
            RuntimeExprSeedKind::Variant {
                ordinal: text_case.ordinal(),
                payload: Some(Box::new(tuple)),
            },
        );
        if fallback.ty() != expected.identity() {
            return Err(format!(
                "InlineFailure.fallback at {id:?} produced a value outside its checked InlineFallback payload"
            ));
        }
        Ok(fallback)
    }

    fn lower_function_arguments(
        &self,
        id: ExprId,
        selected: &RuntimeResolvedCall,
        values: &[(RuntimeExprSeed, RuntimeCallArgumentMode)],
    ) -> Result<Vec<RuntimeCallArgumentSeed>, String> {
        let operands = selected.operands();
        values
            .iter()
            .enumerate()
            .map(|(source_position, (value, mode))| {
                let abi_position = if let Some(operand) = operands.get(source_position) {
                    operand.abi_position()
                } else if source_position == operands.len() {
                    selected
                        .positioned_attached_content()
                        .map(RuntimePositionedAttachedContent::abi_position)
                        .ok_or_else(|| {
                            format!(
                                "call {id:?} has a runtime value outside its checked source row"
                            )
                        })?
                } else {
                    return Err(format!(
                        "call {id:?} has a non-canonical checked source operand row"
                    ));
                };
                Ok(RuntimeCallArgumentSeed::new(
                    value.clone(),
                    *mode,
                    abi_position,
                ))
            })
            .collect::<Result<Vec<_>, String>>()
    }

    pub(crate) fn lower_function_application(
        &self,
        id: ExprId,
        selected: &RuntimeResolvedCall,
    ) -> Result<(RuntimeExprSeed, Box<[RuntimeCallArgumentSeed]>), String> {
        let callee = match selected.dispatch() {
            RuntimeResolvedCallDispatch::Value { callee } => match selected.project_function() {
                Some(plan) => self.lower_project_function_callee(*callee, plan)?,
                None => self.lower(*callee)?,
            },
            RuntimeResolvedCallDispatch::Static(_) => {
                let plan = selected
                    .project_function()
                    .ok_or_else(|| format!("call {id:?} has no checked value callee"))?;
                let crate::semantic_facts::RuntimeProjectFunctionCallOutcome::Partial {
                    instance,
                    ..
                } = plan.outcome()
                else {
                    return Err(format!("call {id:?} has no checked partial application"));
                };
                let state = self
                    .project_callable_states
                    .and_then(|states| states.get(instance))
                    .and_then(|states| states.first())
                    .cloned()
                    .ok_or_else(|| {
                        format!("partial call {id:?} has no admitted declaration state")
                    })?;
                RuntimeExprSeed::new(
                    plan.application_type().identity(),
                    RuntimeExprSeedKind::MakeCallable {
                        state,
                        captures: Box::new([]),
                    },
                )
            }
        };
        let values = self.lower_call_operands(id, selected)?;
        let arguments = self.lower_function_arguments(id, selected, &values)?;
        Ok((callee, arguments.into_boxed_slice()))
    }
    fn lower_call_operands(
        &self,
        id: ExprId,
        call: &RuntimeResolvedCall,
    ) -> Result<Vec<(RuntimeExprSeed, RuntimeCallArgumentMode)>, String> {
        let mut operands = call
            .operands()
            .iter()
            .map(|operand| {
                let value = self.lower_scalar_operand_source(operand.source(), operand.ty())?;
                let mode = match operand.projection() {
                    RuntimeResolvedCallOperandProjection::Scalar => RuntimeCallArgumentMode::Value,
                    RuntimeResolvedCallOperandProjection::SpreadContainer(_) => {
                        RuntimeCallArgumentMode::Spread
                    }
                };
                Ok::<_, String>((value, mode))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(attached) = call.attached_content() {
            let value = self.lower_attached_content_operand(id, attached)?;
            operands.push((value, RuntimeCallArgumentMode::Value));
        }
        Ok(operands)
    }

    pub(crate) fn lower_attached_content_operand(
        &self,
        owner: ExprId,
        attached: &RuntimeResolvedAttachedContent,
    ) -> Result<RuntimeExprSeed, String> {
        let content = match attached.source() {
            Some(source) => self.lower_dialogue_content(source)?,
            None => return self.lower_omitted_attached_content(owner, attached.ty()),
        };
        match attached {
            RuntimeResolvedAttachedContent::Required { .. } => {
                if attached.ty().identity()
                    != RuntimeDialogueOpaqueRole::Content.semantic_identity()
                {
                    return Err(format!(
                        "required attached content at {owner:?} has a non-Content runtime type"
                    ));
                }
                Ok(content)
            }
            RuntimeResolvedAttachedContent::OptionalPresent { .. }
            | RuntimeResolvedAttachedContent::DefaultedPresent { .. } => {
                normalized_variant_expression_seed(attached.ty(), 0, Some(content)).map_err(
                    |error| {
                        format!(
                            "present attached content at {owner:?} cannot construct Some: {error}"
                        )
                    },
                )
            }
            RuntimeResolvedAttachedContent::OptionalOmitted { .. }
            | RuntimeResolvedAttachedContent::DefaultedOmitted { .. } => unreachable!(
                "omitted attached content has no source and returns before present wrapping"
            ),
        }
    }

    pub(crate) fn lower_attached_content_source(
        &self,
        source: ExprId,
    ) -> Result<RuntimeExprSeed, String> {
        self.lower_dialogue_content(source)
    }

    fn lower_omitted_attached_content(
        &self,
        owner: ExprId,
        ty: &RuntimeNormalizedType,
    ) -> Result<RuntimeExprSeed, String> {
        normalized_variant_expression_seed(ty, 1, None).map_err(|error| {
            format!("omitted attached content at {owner:?} cannot construct None: {error}")
        })
    }

    fn lower_dialogue_content(&self, source: ExprId) -> Result<RuntimeExprSeed, String> {
        let fragment = self
            .dialogue_content_fragment_for_source(source)
            .ok_or_else(|| {
                format!("attached content source {source:?} has no checked content fragment fact")
            })?;
        let content_ty = RuntimeDialogueOpaqueRole::Content.semantic_identity();
        let values = fragment
            .values()
            .iter()
            .map(|value| {
                let lowered = self.lower(value.expression())?;
                if lowered.ty() != value.ty().identity() {
                    return Err(format!(
                        "attached content value {:?} has type {:?}, expected {:?}",
                        value.expression(),
                        lowered.ty(),
                        value.ty().identity()
                    ));
                }
                Ok(lowered)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let effects = fragment
            .effects()
            .iter()
            .map(|effect| {
                let program =
                    RuntimeDialogueEffectProgramKey::new(fragment.template().id(), effect.site());
                let state = self
                    .source_sites
                    .dialogue_effects
                    .get(&program)
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "attached content effect site {:?} has no reserved callback site",
                            effect.site()
                        )
                    })?;
                let captures = effect
                    .captures()
                    .iter()
                    .map(|capture| {
                        let read = RuntimeLocalReadSeed::new(
                            self.local(capture.local())?,
                            runtime_local_read_mode(capture.transfer().mode()),
                        );
                        Ok(RuntimeExprSeed::new(
                            capture.ty().identity(),
                            RuntimeExprSeedKind::Local(read),
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(RuntimeDialogueEffectSiteSeed {
                    site: effect.site(),
                    state,
                    captures: captures.into_boxed_slice(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(RuntimeExprSeed::dialogue_content_with_effects(
            content_ty,
            fragment.template().id(),
            values,
            effects,
        ))
    }

    pub(crate) fn lower_scalar_operand_source(
        &self,
        source: RuntimeResolvedCallOperandSource,
        ty: &RuntimeNormalizedType,
    ) -> Result<RuntimeExprSeed, String> {
        match source {
            RuntimeResolvedCallOperandSource::Expression(source) => {
                let value = self.lower(source)?;
                if value.ty() != ty.identity() {
                    return Err(format!(
                        "call operand source {source:?} has type {:?}, expected {:?}",
                        value.ty(),
                        ty.identity()
                    ));
                }
                Ok(value)
            }
            RuntimeResolvedCallOperandSource::CompactNumericElement { sequence, ordinal } => {
                let literal = self.literal(sequence).ok_or_else(|| {
                    format!("compact call operand sequence {sequence:?} has no checked literal")
                })?;
                let RuntimeValue::Seq(values) = literal else {
                    return Err(format!(
                        "compact call operand sequence {sequence:?} is not a checked sequence"
                    ));
                };
                let ordinal = usize::try_from(ordinal).map_err(|_| {
                    format!("compact call operand ordinal {ordinal} does not fit usize")
                })?;
                if ordinal >= values.len() {
                    return Err(format!(
                        "compact call operand ordinal {ordinal} is out of range for {sequence:?}"
                    ));
                }
                Ok(RuntimeExprSeed::new(
                    ty.identity(),
                    RuntimeExprSeedKind::Value(values.value_at(ordinal)),
                ))
            }
        }
    }

    fn scalar_values(
        &self,
        id: ExprId,
        values: &[(RuntimeExprSeed, RuntimeCallArgumentMode)],
    ) -> Result<Vec<RuntimeExprSeed>, String> {
        if values
            .iter()
            .any(|(_, mode)| *mode != RuntimeCallArgumentMode::Value)
        {
            return Err(format!(
                "typed call {id:?} requires non-spread runtime operands"
            ));
        }
        Ok(values.iter().map(|(value, _)| value.clone()).collect())
    }

    fn abi_scalar_values(
        &self,
        id: ExprId,
        values: &[(RuntimeExprSeed, RuntimeCallArgumentMode)],
        call: &RuntimeResolvedCall,
    ) -> Result<Vec<RuntimeExprSeed>, String> {
        let operands = call.operands();
        if values.len() != operands.len() {
            return Err(format!(
                "typed call {id:?} lost a source operand during ABI projection"
            ));
        }
        let values = self.scalar_values(id, values)?;
        call.abi_operands()
            .map(|operand| {
                let source_index = operands
                    .iter()
                    .position(|candidate| candidate == operand)
                    .ok_or_else(|| format!("typed call {id:?} lost an ABI operand source row"))?;
                values
                    .get(source_index)
                    .cloned()
                    .ok_or_else(|| format!("typed call {id:?} lost an ABI operand value"))
            })
            .collect()
    }

    fn exact_scalar_operand_value(
        &self,
        id: ExprId,
        values: &[(RuntimeExprSeed, RuntimeCallArgumentMode)],
        operands: &[RuntimeResolvedCallOperand],
        role: &str,
        matches_role: impl Fn(&RuntimeResolvedCallOperand) -> bool,
    ) -> Result<RuntimeExprSeed, String> {
        let mut matches = operands
            .iter()
            .enumerate()
            .filter(|(_, operand)| matches_role(operand));
        let Some((source_index, _)) = matches.next() else {
            return Err(format!("typed call {id:?} has no accepted {role} operand"));
        };
        if matches.next().is_some() {
            return Err(format!("typed call {id:?} has duplicate {role} operands"));
        }
        let Some((value, mode)) = values.get(source_index) else {
            return Err(format!("typed call {id:?} lost its {role} value"));
        };
        if *mode != RuntimeCallArgumentMode::Value {
            return Err(format!("typed call {id:?} has a spread {role} operand"));
        }
        Ok(value.clone())
    }

    /*
     * Call operand lowering is intentionally driven only by the sealed
     * runtime carrier above.  The old authored-ordinal recovery helpers were
     * deleted so runtime projection cannot re-search HIR arguments.
     */

    fn lower_select(&self, id: ExprId, target_id: ExprId) -> Result<RuntimeExprSeedKind, String> {
        if self
            .value(id)
            .is_some_and(RuntimeResolvedValue::has_static_qualifier)
        {
            return self.lower_resolved_value(id);
        }
        let target = if let Some(access) = self.semantic_facts.checked_local_place_access(id)
            && access.mode() == CheckedLocalPlaceMode::Inspect
        {
            let receiver = self
                .select(id)
                .and_then(RuntimeResolvedSelect::receiver)
                .ok_or_else(|| format!("field inspection {id:?} lacks its checked receiver"))?;
            self.lower_inspection_receiver(id, receiver, access.place())?
        } else {
            Box::new(self.lower(target_id)?).into()
        };
        self.lower_field_projection(id, target)
    }

    /// The local-use event observes one stored prefix. Any remaining checked
    /// field receivers are evaluated in order; only their selected Copy values
    /// are materialized. An opaque projection is never a writable stored field.
    fn lower_inspection_receiver(
        &self,
        owner: ExprId,
        mut receiver: CheckedFieldReceiver,
        place: &arcweft_lang_sema::final_analysis::CheckedPlace,
    ) -> Result<arcweft_core::plan::RuntimeValueTargetSeed, String> {
        let mut projections = Vec::new();
        loop {
            let expression = match receiver {
                CheckedFieldReceiver::Binding(local)
                    if RuntimeResolvedPlace::Local(local).matches_checked(place) =>
                {
                    break;
                }
                CheckedFieldReceiver::Binding(_) => {
                    return Err(format!(
                        "field inspection {owner:?} disagrees with its checked receiver place"
                    ));
                }
                CheckedFieldReceiver::Expression(expression) => expression,
            };
            let source = match self.value(expression) {
                Some(RuntimeResolvedValue::Local(local)) => {
                    Some(RuntimeResolvedPlace::Local(*local))
                }
                Some(RuntimeResolvedValue::Place(place)) => Some(place.clone()),
                _ => None,
            };
            if source
                .as_ref()
                .is_some_and(|source| source.matches_checked(place))
            {
                break;
            }
            receiver = self
                .select(expression)
                .and_then(RuntimeResolvedSelect::receiver)
                .ok_or_else(|| {
                    format!(
                        "field inspection {owner:?} lacks an admitted receiver at {expression:?}"
                    )
                })?;
            projections.push(expression);
        }
        let stored = RuntimeResolvedPlace::try_from_checked(place)
            .ok_or_else(|| "field inspection lacks an admitted storage coordinate".to_owned())?;
        let mut target = arcweft_core::plan::RuntimeValueTargetSeed::Inspect(
            self.checked_place_seed(owner, &stored, CheckedLocalPlaceMode::Inspect)?,
        );
        for expression in projections.into_iter().rev() {
            let projection = RuntimeExprSeed::new(
                self.expression_type(expression)?,
                self.lower_field_projection(expression, target)?,
            );
            target = Box::new(projection).into();
        }
        Ok(target)
    }

    fn lower_field_projection(
        &self,
        id: ExprId,
        target: arcweft_core::plan::RuntimeValueTargetSeed,
    ) -> Result<RuntimeExprSeedKind, String> {
        match self
            .select(id)
            .ok_or_else(|| format!("checked member fact is missing for expression {id:?}"))?
        {
            RuntimeResolvedSelect::Method => Err(format!(
                "bound method at {id:?} cannot execute outside its checked Call"
            )),
            RuntimeResolvedSelect::AgentField { field, .. } => Ok(RuntimeExprSeedKind::Field {
                target,
                field: RuntimeFieldProjectionSeed::Agent(*field),
            }),
            RuntimeResolvedSelect::ProgressField { field, .. } => Ok(RuntimeExprSeedKind::Field {
                target,
                field: RuntimeFieldProjectionSeed::Progress(*field),
            }),
            RuntimeResolvedSelect::Field { owner, field, .. } => Ok(RuntimeExprSeedKind::Field {
                target,
                field: RuntimeFieldProjectionSeed::Nominal {
                    owner: *owner,
                    field: RuntimeRecordFieldSeedId::from_zero_based(field.zero_based()),
                },
            }),
            RuntimeResolvedSelect::OpaqueRecord {
                owner,
                producer,
                field,
                field_type,
                ..
            } => Ok(RuntimeExprSeedKind::Field {
                target,
                field: RuntimeFieldProjectionSeed::OpaqueRecord {
                    owner: *owner,
                    producer: producer.clone(),
                    field: RuntimeRecordFieldSeedId::from_zero_based(field.zero_based()),
                    field_type: *field_type,
                },
            }),
        }
    }

    fn lower_nominal_fields(
        &self,
        id: ExprId,
    ) -> Result<Vec<RuntimeNominalRecordFieldSeed>, String> {
        let record = self.nominal_record(id).ok_or_else(|| {
            format!(
                "nominal record expression {id:?} requires a typed runtime nominal-expression owner"
            )
        })?;
        record
            .fields()
            .iter()
            .enumerate()
            .map(|(source_ordinal, field)| {
                let value = match field.source() {
                    RuntimeRecordExpressionSource::Expression(value) => self.lower(value)?,
                    RuntimeRecordExpressionSource::Binding(local) => RuntimeExprSeed::new(
                        self.local_type(local)?,
                        RuntimeExprSeedKind::Local(self.checked_local_read(
                            CheckedLocalUseSite::RecordField {
                                owner: id,
                                source_ordinal: u32::try_from(source_ordinal).map_err(|_| {
                                    format!("record {id:?} has too many source fields")
                                })?,
                            },
                            local,
                        )?),
                    ),
                };
                Ok(RuntimeNominalRecordFieldSeed::new(
                    RuntimeRecordFieldSeedId::from_zero_based(field.field().zero_based()),
                    value,
                ))
            })
            .collect()
    }

    fn lower_block(
        &self,
        owner: ExprId,
        statements: &[StmtId],
        tail: ExprId,
    ) -> Result<RuntimeExprSeed, String> {
        let source_type = if self.implicit_body_root == Some(owner) {
            self.implicit_callable(owner)
                .map(|callable| callable.result())
        } else {
            self.semantic_facts.expression_source_type(owner)
        };
        let (statements, tail) =
            if source_type.is_some_and(|ty| matches!(ty.shape(), RuntimeTypeShape::Never)) {
                self.terminal_block_prefix(statements, tail)?
            } else {
                (statements, tail)
            };
        let body = self.lower_function_block(statements, tail, PureTryContinuation::Return)?;
        Ok(RuntimeExprSeed::new(
            self.expression_source_type(owner)?,
            body.kind().clone(),
        ))
    }

    /// A checked Never block evaluates its terminal operand and any preceding
    /// statements. Subsequent checked statements have no runtime continuation.
    fn terminal_block_prefix<'a>(
        &self,
        statements: &'a [StmtId],
        tail: ExprId,
    ) -> Result<(&'a [StmtId], ExprId), String> {
        for (index, owner) in statements.iter().copied().enumerate() {
            if let Some(value) = self.pure_statement_operand(owner)?
                && self
                    .semantic_facts
                    .expression_type(value)
                    .is_some_and(|ty| matches!(ty.shape(), RuntimeTypeShape::Never))
            {
                return Ok((&statements[..index], value));
            }
        }
        Ok((statements, tail))
    }

    fn pure_statement_operand(&self, owner: StmtId) -> Result<Option<ExprId>, String> {
        let statement = self
            .module
            .resolve_stmt(owner)
            .map_err(|error| format!("cannot resolve pure block statement {owner:?}: {error}"))?;
        Ok(match statement.kind() {
            HirStmtKind::Let { initializer, .. } => Some(*initializer),
            HirStmtKind::Assign { value, .. } => Some(*value),
            HirStmtKind::Expression { expression } => Some(*expression),
            _ => None,
        })
    }

    fn lower_agent_intrinsic(
        &self,
        id: ExprId,
        intrinsic: RuntimeAgentIntrinsic,
        values: &[(RuntimeExprSeed, RuntimeCallArgumentMode)],
        call: &RuntimeResolvedCall,
    ) -> Result<RuntimeExprSeedKind, String> {
        if let Some(operation) = intrinsic.host_operation() {
            return Err(format!(
                "Agent host call {operation} at {id:?} cannot enter pure expression lowering"
            ));
        }
        let values = self.abi_scalar_values(id, values, call)?;
        let operands = call.operands();
        let one = |values: &Vec<RuntimeExprSeed>| exact_one(id, values);
        Ok(RuntimeExprSeedKind::Agent(match intrinsic {
            RuntimeAgentIntrinsic::StatePath => RuntimeAgentExprSeed::StatePath {
                path: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::ObservationPath => RuntimeAgentExprSeed::ObservationPath {
                path: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::Viewport => {
                require_count(id, intrinsic, &values, 0)?;
                RuntimeAgentExprSeed::CaptureViewport
            }
            RuntimeAgentIntrinsic::Layer => RuntimeAgentExprSeed::CaptureLayer {
                target: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::Object => RuntimeAgentExprSeed::CaptureObject {
                target: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::Signal => RuntimeAgentExprSeed::ProbeSignal {
                target: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::Metric => RuntimeAgentExprSeed::ProbeMetric {
                target: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::State => RuntimeAgentExprSeed::ProbeState {
                path: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::Observation => RuntimeAgentExprSeed::ProbeObservation {
                path: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::Diagnostics => {
                require_count(id, intrinsic, &values, 0)?;
                RuntimeAgentExprSeed::Diagnostics
            }
            RuntimeAgentIntrinsic::Exists => RuntimeAgentExprSeed::PredicateExists {
                probe: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::ActionEnabled => RuntimeAgentExprSeed::PredicateActionEnabled {
                target: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::All => RuntimeAgentExprSeed::PredicateAll {
                predicates: values.into_boxed_slice(),
            },
            RuntimeAgentIntrinsic::Any => RuntimeAgentExprSeed::PredicateAny {
                predicates: values.into_boxed_slice(),
            },
            RuntimeAgentIntrinsic::Not => RuntimeAgentExprSeed::PredicateNot {
                predicate: Box::new(one(&values)?),
            },
            RuntimeAgentIntrinsic::ChoiceAction => RuntimeAgentExprSeed::ChoiceAction {
                choice: self.choice_target(operands, id)?,
            },
            RuntimeAgentIntrinsic::ViewportPoint => {
                let mut values = values;
                if values.len() != 2 {
                    return Err(format!(
                        "typed Agent intrinsic {intrinsic:?} at {id:?} has {} runtime arguments instead of 2",
                        values.len()
                    ));
                }
                RuntimeAgentExprSeed::ViewportPoint {
                    x: Box::new(values.remove(0)),
                    y: Box::new(values.remove(0)),
                }
            }
            RuntimeAgentIntrinsic::Observe
            | RuntimeAgentIntrinsic::Expect
            | RuntimeAgentIntrinsic::Deny
            | RuntimeAgentIntrinsic::Checkpoint
            | RuntimeAgentIntrinsic::Note
            | RuntimeAgentIntrinsic::Attach
            | RuntimeAgentIntrinsic::Capture
            | RuntimeAgentIntrinsic::ReadResource
            | RuntimeAgentIntrinsic::EntityMeta
            | RuntimeAgentIntrinsic::ProjectNeighbors
            | RuntimeAgentIntrinsic::Wait
            | RuntimeAgentIntrinsic::AdvanceText
            | RuntimeAgentIntrinsic::Choose
            | RuntimeAgentIntrinsic::PointerClick
            | RuntimeAgentIntrinsic::Invoke
            | RuntimeAgentIntrinsic::RagQuery => {
                unreachable!("host operations return before deterministic value lowering")
            }
        }))
    }

    fn lower_agent_compare(
        &self,
        id: ExprId,
        op: RuntimeAgentCompareOp,
        values: &[(RuntimeExprSeed, RuntimeCallArgumentMode)],
        operands: &[RuntimeResolvedCallOperand],
    ) -> Result<RuntimeExprSeedKind, String> {
        let probe = self.exact_scalar_operand_value(
            id,
            values,
            operands,
            "comparison receiver",
            |operand| matches!(operand.origin(), RuntimeResolvedCallOperandOrigin::Receiver),
        )?;
        let value = self.exact_scalar_operand_value(
            id,
            values,
            operands,
            "comparison argument",
            |operand| {
                matches!(
                    operand.origin(),
                    RuntimeResolvedCallOperandOrigin::Argument { .. }
                ) && operand.parameter() == Some(RuntimeCallParameterCoordinate::new(0, 0))
            },
        )?;
        Ok(RuntimeExprSeedKind::Agent(
            RuntimeAgentExprSeed::PredicateCompare {
                probe: Box::new(probe),
                op,
                value: Box::new(value),
            },
        ))
    }

    fn choice_target(
        &self,
        operands: &[RuntimeResolvedCallOperand],
        id: ExprId,
    ) -> Result<arcweft_core::entry::RuntimeCommandTargetId, String> {
        let operand = operands
            .iter()
            .find(|operand| {
                matches!(
                    operand.origin(),
                    RuntimeResolvedCallOperandOrigin::Argument { .. }
                ) && operand.parameter() == Some(RuntimeCallParameterCoordinate::new(0, 0))
            })
            .ok_or_else(|| format!("choice_action at {id:?} has no accepted choice operand"))?;
        let RuntimeResolvedCallOperandSource::Expression(expression) = operand.source() else {
            return Err(format!(
                "choice_action at {id:?} requires an expression operand"
            ));
        };
        arcweft_core::entry::RuntimeCommandTargetId::try_new(
            self.entity_reference(expression)?.runtime_label(),
        )
        .map_err(|error| format!("choice_action at {id:?} has invalid target identity: {error}"))
    }

    fn entity_reference(
        &self,
        id: ExprId,
    ) -> Result<arcweft_core::value::RuntimeEntityReference, String> {
        match self.value(id) {
            Some(RuntimeResolvedValue::Entity(entity)) => Ok(entity.runtime_reference()),
            Some(RuntimeResolvedValue::DialogueLine(line)) => Ok(
                arcweft_core::value::RuntimeEntityReference::DialogueLine(line.clone()),
            ),
            _ => Err(format!(
                "Agent semantic identity at {id:?} is not an exact accepted entity"
            )),
        }
    }

    fn validate_variant_call_payload(
        &self,
        id: ExprId,
        call: &RuntimeResolvedCall,
        variant: &RuntimeResolvedVariant,
    ) -> Result<(), String> {
        let types = call
            .abi_operands()
            .map(|operand| {
                if matches!(operand.origin(), RuntimeResolvedCallOperandOrigin::Receiver) {
                    return Err(format!(
                        "variant constructor {id:?} has an invalid receiver"
                    ));
                }
                if !matches!(
                    operand.projection(),
                    RuntimeResolvedCallOperandProjection::Scalar
                ) {
                    return Err(format!(
                        "variant constructor {id:?} cannot consume a spread container"
                    ));
                }
                Ok(operand.ty())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let payload = variant
            .selected_payload_type()
            .map_err(|error| error.to_string())?;
        let graph_owned = self.is_character_dialogue_policy_variant(variant);
        let direct_graph_payload = graph_owned
            && payload.is_some_and(|expected| {
                types.len() == 1 && types.first().is_some_and(|actual| *actual == expected)
            });
        let string_fallback = match payload {
            Some(expected) => {
                self.is_inline_failure_fallback(variant, expected)?
                    && types.len() == 1
                    && types
                        .first()
                        .is_some_and(|actual| matches!(actual.shape(), RuntimeTypeShape::String))
            }
            None => false,
        };
        (variant_payload_accepts_argument_types(payload, &types)
                || direct_graph_payload
                || string_fallback)
        .then_some(())
        .ok_or_else(|| {
            format!(
                "variant constructor at {id:?} does not match its selected normalized payload type"
            )
        })
    }

    fn lower_constant_length(&self, id: ExprId) -> Result<usize, String> {
        match self
            .literal(id)
            .ok_or_else(|| format!("checked array length fact is missing for {id:?}"))?
        {
            RuntimeValue::UInt(value) => usize::try_from(value.as_u128())
                .map_err(|_| format!("array length at {id:?} does not fit usize")),
            RuntimeValue::Int(value) if value.as_i128() >= 0 => usize::try_from(value.as_i128())
                .map_err(|_| format!("array length at {id:?} does not fit usize")),
            _ => Err(format!(
                "array length at {id:?} is not a checked non-negative integer"
            )),
        }
    }

    fn simple_binding(
        &self,
        id: arcweft_lang_hir::identity::PatternId,
    ) -> Result<Option<RuntimeLocalSeedId>, String> {
        let pattern = self
            .module
            .resolve_pattern(id)
            .map_err(|error| format!("cannot resolve final-HIR binding pattern {id:?}: {error}"))?;
        let local = match pattern.kind() {
            arcweft_lang_hir::pattern::HirPatternKind::Binding(
                arcweft_lang_hir::pattern::HirPatternBinding::Bound { local, .. },
            )
            | arcweft_lang_hir::pattern::HirPatternKind::MutableBinding(
                arcweft_lang_hir::pattern::HirPatternBinding::Bound { local, .. },
            )
            | arcweft_lang_hir::pattern::HirPatternKind::TypedBinding {
                binding: arcweft_lang_hir::pattern::HirPatternBinding::Bound { local, .. },
                ..
            } => *local,
            _ => return Ok(None),
        };
        self.local(local).map(Some)
    }

    pub(crate) fn requires_initializer_copy_check(
        &self,
        pattern: PatternId,
        initializer: ExprId,
    ) -> Result<bool, String> {
        let pattern = self.module.resolve_pattern(pattern).map_err(|error| {
            format!("cannot resolve initializer binding pattern {pattern:?}: {error}")
        })?;
        let (HirPatternKind::Binding(HirPatternBinding::Bound { local, .. })
        | HirPatternKind::TypedBinding {
            binding: HirPatternBinding::Bound { local, .. },
            ..
        }
        | HirPatternKind::WholeBinding {
            binding: HirPatternBinding::Bound { local, .. },
            ..
        }) = pattern.kind()
        else {
            return Ok(false);
        };
        Ok(matches!(
            self.semantic_facts.checked_copy_evidence(*local),
            Some(CheckedLocalCopyEvidence::InvocationInitializer { expression, .. }) if expression == initializer
        ))
    }

    fn expression_type(
        &self,
        id: ExprId,
    ) -> Result<arcweft_core::pattern::RuntimeSemanticTypeId, String> {
        if self.implicit_body_root == Some(id) {
            return self
                .implicit_callable(id)
                .map(|callable| callable.body_result().identity())
                .ok_or_else(|| format!("admitted implicit body result is missing for {id:?}"));
        }
        self.semantic_facts
            .expression_type(id)
            .map(RuntimeNormalizedType::identity)
            .ok_or_else(|| format!("accepted type is missing for expression {id:?}"))
    }

    fn expression_source_type(
        &self,
        id: ExprId,
    ) -> Result<arcweft_core::pattern::RuntimeSemanticTypeId, String> {
        if self.implicit_body_root == Some(id) {
            return self
                .implicit_callable(id)
                .map(|callable| callable.body_result().identity())
                .ok_or_else(|| format!("admitted implicit body result is missing for {id:?}"));
        }
        self.semantic_facts
            .expression_source_type(id)
            .map(RuntimeNormalizedType::identity)
            .ok_or_else(|| format!("accepted source type is missing for expression {id:?}"))
    }

    fn resolve_expression(
        &self,
        owner: ExprId,
    ) -> Result<&arcweft_lang_hir::expr::HirExpr, String> {
        self.module
            .resolve_expr(owner)
            .map_err(|error| format!("cannot resolve expression {owner:?}: {error}"))
    }
    fn local_type(
        &self,
        id: LocalId,
    ) -> Result<arcweft_core::pattern::RuntimeSemanticTypeId, String> {
        self.semantic_facts
            .local_type(id)
            .map(RuntimeNormalizedType::identity)
            .ok_or_else(|| format!("accepted type is missing for local {id:?}"))
    }
    fn local(&self, id: LocalId) -> Result<RuntimeLocalSeedId, String> {
        self.locals.get(&id).cloned().ok_or_else(|| {
            format!("runtime local seed handle is missing for accepted local {id:?}")
        })
    }
    fn pattern(&self) -> FinalPatternLowerer<'hir> {
        FinalPatternLowerer::new(self.module, self.facts, self.locals)
            .with_semantic_facts(self.semantic_facts.facts())
    }
}

fn exact_one(id: ExprId, values: &[RuntimeExprSeed]) -> Result<RuntimeExprSeed, String> {
    if values.len() == 1 {
        Ok(values[0].clone())
    } else {
        Err(format!(
            "typed Agent intrinsic at {id:?} has {} runtime arguments instead of one",
            values.len()
        ))
    }
}
fn require_count(
    id: ExprId,
    intrinsic: RuntimeAgentIntrinsic,
    values: &[RuntimeExprSeed],
    expected: usize,
) -> Result<(), String> {
    (values.len() == expected).then_some(()).ok_or_else(|| format!("typed Agent intrinsic {intrinsic:?} at {id:?} has {} runtime arguments instead of {expected}", values.len()))
}
fn variant_payload_accepts_argument_types(
    payload: Option<&RuntimeNormalizedType>,
    arguments: &[&RuntimeNormalizedType],
) -> bool {
    match payload.map(RuntimeNormalizedType::shape) {
        None => arguments.is_empty(),
        Some(RuntimeTypeShape::Tuple(items)) => {
            items.len() == arguments.len()
                && items
                    .iter()
                    .zip(arguments)
                    .all(|(expected, actual)| expected == *actual)
        }
        Some(RuntimeTypeShape::Record(fields)) => {
            fields.len() == arguments.len()
                && fields
                    .iter()
                    .zip(arguments)
                    .all(|(field, actual)| field.ty() == *actual)
        }
        _ => false,
    }
}
pub(crate) fn require_unrestricted_initializer(value: RuntimeExprSeed) -> RuntimeExprSeed {
    guard_owned_value(value, RuntimeIntrinsic::CoreRequireUnrestricted)
}

fn guard_owned_value(value: RuntimeExprSeed, guard: RuntimeIntrinsic) -> RuntimeExprSeed {
    RuntimeExprSeed::new(
        value.ty(),
        RuntimeExprSeedKind::Call {
            callee: RuntimeCallTarget::intrinsic(guard),
            args: Box::new([RuntimeCallArgumentSeed::new(
                value,
                RuntimeCallArgumentMode::Value,
                0,
            )]),
        },
    )
}

fn runtime_binary(operator: HirBinaryOp) -> Option<RuntimeBinaryOp> {
    Some(match operator {
        HirBinaryOp::Or => RuntimeBinaryOp::Or,
        HirBinaryOp::And => RuntimeBinaryOp::And,
        HirBinaryOp::Equal => RuntimeBinaryOp::Eq,
        HirBinaryOp::NotEqual => RuntimeBinaryOp::Ne,
        HirBinaryOp::GreaterOrEqual => RuntimeBinaryOp::Ge,
        HirBinaryOp::LessOrEqual => RuntimeBinaryOp::Le,
        HirBinaryOp::Greater => RuntimeBinaryOp::Gt,
        HirBinaryOp::Less => RuntimeBinaryOp::Lt,
        HirBinaryOp::Add => RuntimeBinaryOp::Add,
        HirBinaryOp::Subtract => RuntimeBinaryOp::Sub,
        HirBinaryOp::Multiply => RuntimeBinaryOp::Mul,
        HirBinaryOp::Divide => RuntimeBinaryOp::Div,
        HirBinaryOp::Remainder => RuntimeBinaryOp::Rem,
        HirBinaryOp::Implies | HirBinaryOp::In | HirBinaryOp::Merge => {
            return None;
        }
    })
}
