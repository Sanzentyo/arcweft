//! Generated locals for one closed executable view. Transformation iteration temporaries
//! remain borrowed requests until their complete inventory passes the Core issuer.
use super::{AwaitLocalSeeds, ScopeLocalSeeds, TryLocalSeeds};
use crate::errors::RuntimePlanLowerError;
use crate::semantic_facts::{
    RuntimeExecutableSemanticFactView, RuntimeNormalizedType, RuntimeScopeOwner,
    RuntimeStandardTransform,
};
use arcweft_core::plan::{RuntimeLocalDeclarationSeed, RuntimeLocalSeedId, RuntimePlanBuilder};
use arcweft_lang_hir::identity::ExprId;
use arcweft_lang_sema::final_analysis::CheckedPipeBindingIdentity;
use arcweft_lang_sema::semantic_coordinate::{
    CheckedGeneratedLocalRole as Role, CheckedSemanticPath,
};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub(super) struct ControlLocals {
    pub(super) awaits: BTreeMap<ExprId, AwaitLocalSeeds>,
    pub(super) tries: BTreeMap<ExprId, TryLocalSeeds>,
    pub(super) pipes: BTreeMap<CheckedPipeBindingIdentity, RuntimeLocalSeedId>,
    pub(super) expression_values: BTreeMap<ExprId, RuntimeLocalSeedId>,
    pub(super) extension_receivers: BTreeMap<ExprId, RuntimeLocalSeedId>,
    pub(super) extension_prefixes: BTreeMap<ExprId, RuntimeLocalSeedId>,
    pub(super) guard_values: BTreeMap<ExprId, RuntimeLocalSeedId>,
    pub(super) choice_alternatives: BTreeMap<ExprId, RuntimeLocalSeedId>,
    pub(super) choice_predicates: BTreeMap<ExprId, RuntimeLocalSeedId>,
    pub(super) choice_selections: BTreeMap<ExprId, RuntimeLocalSeedId>,
    pub(super) expression_final_values: BTreeMap<ExprId, RuntimeLocalSeedId>,
    pub(super) scopes: BTreeMap<RuntimeScopeOwner, ScopeLocalSeeds>,
    pub(super) transforms: BTreeMap<ExprId, TransformLocalSeeds>,
    pub(super) transform_frames: BTreeMap<ExprId, TransformFrameLocalSeeds>,
    pub(super) transform_functions: BTreeMap<ExprId, arcweft_core::plan::RuntimeFunctionSiteSeedId>,
    pub(super) fanouts: BTreeMap<ExprId, FanoutLocalSeeds>,
    pub(super) action_receivers: BTreeMap<ExprId, (RuntimeLocalSeedId, RuntimeLocalSeedId)>,
}
#[derive(Clone)]
pub(super) struct FanoutLocalSeeds {
    pub(super) source: RuntimeLocalSeedId,
    pub(super) limit: RuntimeLocalSeedId,
    pub(super) callable: RuntimeLocalSeedId,
    pub(super) item: RuntimeLocalSeedId,
    pub(super) need: RuntimeLocalSeedId,
    pub(super) result: RuntimeLocalSeedId,
}
#[derive(Clone)]
pub(super) struct TransformFrameLocalSeeds {
    pub(super) source: RuntimeLocalSeedId,
    pub(super) result: RuntimeLocalSeedId,
}
#[derive(Clone)]
pub(super) struct TransformLocalSeeds {
    pub(super) callable: RuntimeLocalSeedId,
    pub(super) item: RuntimeLocalSeedId,
    pub(super) callback_result: RuntimeLocalSeedId,
    pub(super) iterator: Option<RuntimeLocalSeedId>,
    pub(super) next_iterator: Option<RuntimeLocalSeedId>,
    pub(super) accumulator: Option<RuntimeLocalSeedId>,
    pub(super) residual: Option<RuntimeLocalSeedId>,
}
#[derive(Clone, Copy)]
enum ValueRole {
    Await,
    Pipe(CheckedPipeBindingIdentity),
    Expression,
    FinalExpression,
    ImplicitBodyResult,
    ExtensionReceiver,
    ExtensionPrefix,
    Guard,
    ChoiceAlternative,
    ChoicePredicate,
    ChoiceSelection,
}
impl ValueRole {
    const fn semantic_role(self) -> Role {
        match self {
            Self::Await => Role::AwaitPayload,
            Self::Pipe(_) => Role::PipeOperand,
            Self::Expression => Role::ExpressionSource,
            Self::FinalExpression => Role::ExpressionResult,
            Self::ImplicitBodyResult => Role::ImplicitBodyResult,
            Self::ExtensionReceiver => Role::ExtensionReceiver,
            Self::ExtensionPrefix => Role::ExtensionPrefix,
            Self::Guard => Role::GuardValue,
            Self::ChoiceAlternative => Role::ChoiceAlternative,
            Self::ChoicePredicate => Role::ChoicePredicate,
            Self::ChoiceSelection => Role::ChoiceSelection,
        }
    }
}
enum RequestKind<'a> {
    ActionReceive {
        owner: ExprId,
        channel: &'a RuntimeNormalizedType,
        payload: &'a RuntimeNormalizedType,
    },
    Fanout {
        owner: ExprId,
        contract: crate::semantic_facts::RuntimeProgramFanoutContract<'a>,
    },
    TransformFrame {
        owner: ExprId,
        receiver: &'a RuntimeNormalizedType,
        result: &'a RuntimeNormalizedType,
    },
    Value {
        owner: ExprId,
        role: ValueRole,
        ty: &'a RuntimeNormalizedType,
    },
    Try {
        owner: ExprId,
        success: &'a RuntimeNormalizedType,
        residual: Option<&'a RuntimeNormalizedType>,
    },
    Transform {
        owner: ExprId,
        callable: &'a RuntimeNormalizedType,
        input: &'a RuntimeNormalizedType,
        output: &'a RuntimeNormalizedType,
        iterator: Option<&'a RuntimeNormalizedType>,
        accumulator: Option<&'a RuntimeNormalizedType>,
        residual: Option<&'a RuntimeNormalizedType>,
    },
    Scope {
        owner: RuntimeScopeOwner,
        carrier: &'a RuntimeNormalizedType,
        success: &'a RuntimeNormalizedType,
        residual: Option<&'a RuntimeNormalizedType>,
    },
}
struct LocalRequest<'a> {
    coordinate: &'a CheckedSemanticPath,
    kind: RequestKind<'a>,
}
impl LocalRequest<'_> {
    const fn owner(&self) -> RuntimeScopeOwner {
        match &self.kind {
            RequestKind::ActionReceive { owner, .. }
            | RequestKind::Value { owner, .. }
            | RequestKind::Try { owner, .. }
            | RequestKind::Transform { owner, .. } => RuntimeScopeOwner::Expression(*owner),
            RequestKind::TransformFrame { owner, .. } => RuntimeScopeOwner::Expression(*owner),
            RequestKind::Fanout { owner, .. } => RuntimeScopeOwner::Expression(*owner),
            RequestKind::Scope { owner, .. } => *owner,
        }
    }
    const fn first_role(&self) -> Role {
        match &self.kind {
            RequestKind::ActionReceive { .. } => Role::ActionChannel,
            RequestKind::Value { role, .. } => role.semantic_role(),
            RequestKind::Try { .. } => Role::TrySuccess,
            RequestKind::Transform { .. } => Role::TransformCallable,
            RequestKind::TransformFrame { .. } => Role::TransformOutput,
            RequestKind::Fanout { .. } => Role::FanoutSource,
            RequestKind::Scope { .. } => Role::ScopeCarrier,
        }
    }
    fn count(&self) -> u64 {
        match &self.kind {
            RequestKind::ActionReceive { .. } => 2,
            RequestKind::Value { .. } => 1,
            RequestKind::Fanout { .. } => 6,
            RequestKind::TransformFrame { .. } => 2,
            RequestKind::Try { residual, .. } => 1 + u64::from(residual.is_some()),
            RequestKind::Scope { residual, .. } => 2 + u64::from(residual.is_some()),
            RequestKind::Transform {
                iterator,
                accumulator,
                residual,
                ..
            } => {
                3 + 2 * u64::from(iterator.is_some())
                    + u64::from(accumulator.is_some())
                    + u64::from(residual.is_some())
            }
        }
    }
    fn visit_declarations(
        &self,
        visit: &mut impl FnMut(
            &RuntimeNormalizedType,
            arcweft_core::plan::RuntimeLocalDeclarationSource,
        ) -> Result<(), RuntimePlanLowerError>,
    ) -> Result<(), RuntimePlanLowerError> {
        if let RequestKind::TransformFrame {
            receiver, result, ..
        } = &self.kind
        {
            let definition = self
                .coordinate
                .runtime_function_definition()
                .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?
                .generated_child(
                    arcweft_core::plan::RuntimeGeneratedFunctionRole::StandardTransformContinuation,
                );
            visit(
                receiver,
                arcweft_core::plan::RuntimeLocalDeclarationSource::Parameter(
                    definition.generated_parameter(0),
                ),
            )?;
            visit(
                result,
                self.coordinate
                    .runtime_generated_local_source(Role::TransformOutput)
                    .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?,
            )?;
            return Ok(());
        }
        let mut visit = |ty: &RuntimeNormalizedType, role| {
            visit(
                ty,
                self.coordinate
                    .runtime_generated_local_source(role)
                    .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?,
            )
        };
        match &self.kind {
            RequestKind::ActionReceive {
                channel, payload, ..
            } => {
                visit(channel, Role::ActionChannel)?;
                visit(payload, Role::ActionPayload)?;
            }
            RequestKind::TransformFrame { .. } => {
                unreachable!("frame declarations were emitted above")
            }
            RequestKind::Fanout { contract, .. } => {
                visit(contract.source, Role::FanoutSource)?;
                visit(contract.limit, Role::FanoutLimit)?;
                visit(contract.mapping, Role::FanoutCallable)?;
                visit(contract.item, Role::FanoutItem)?;
                visit(contract.need, Role::FanoutNeed)?;
                visit(contract.result, Role::FanoutResult)?;
            }
            RequestKind::Value { role, ty, .. } => visit(ty, role.semantic_role())?,
            RequestKind::Try {
                success, residual, ..
            } => {
                visit(success, Role::TrySuccess)?;
                if let Some(ty) = residual {
                    visit(ty, Role::TryResidual)?;
                }
            }
            RequestKind::Transform {
                callable,
                input,
                output,
                iterator,
                accumulator,
                residual,
                ..
            } => {
                visit(callable, Role::TransformCallable)?;
                visit(input, Role::TransformItem { ordinal: 0 })?;
                visit(output, Role::TransformResult { ordinal: 0 })?;
                if let Some(ty) = iterator {
                    visit(ty, Role::TransformIterator)?;
                    visit(ty, Role::TransformNextIterator)?;
                }
                if let Some(ty) = accumulator {
                    visit(ty, Role::TransformAccumulator)?;
                }
                if let Some(ty) = residual {
                    visit(ty, Role::TransformResidual)?;
                }
            }
            RequestKind::Scope {
                carrier,
                success,
                residual,
                ..
            } => {
                visit(carrier, Role::ScopeCarrier)?;
                visit(success, Role::ScopeSuccess)?;
                if let Some(ty) = residual {
                    visit(ty, Role::ScopeResidual)?;
                }
            }
        }
        Ok(())
    }
    fn bind(
        &self,
        result: &mut ControlLocals,
        admitted: &mut impl Iterator<Item = RuntimeLocalSeedId>,
    ) -> Result<(), RuntimePlanLowerError> {
        let mut next = || {
            admitted.next().ok_or_else(|| {
                RuntimePlanLowerError::new("control temporary admission omitted a local")
            })
        };
        match &self.kind {
            RequestKind::ActionReceive { owner, .. } => {
                result.action_receivers.insert(*owner, (next()?, next()?));
            }
            RequestKind::Fanout { owner, .. } => {
                result.fanouts.insert(
                    *owner,
                    FanoutLocalSeeds {
                        source: next()?,
                        limit: next()?,
                        callable: next()?,
                        item: next()?,
                        need: next()?,
                        result: next()?,
                    },
                );
            }
            RequestKind::TransformFrame { owner, .. } => {
                result.transform_frames.insert(
                    *owner,
                    TransformFrameLocalSeeds {
                        source: next()?,
                        result: next()?,
                    },
                );
            }
            RequestKind::Value { owner, role, .. } => {
                let local = next()?;
                match role {
                    ValueRole::Await => {
                        result
                            .awaits
                            .insert(*owner, AwaitLocalSeeds { payload: local });
                    }
                    ValueRole::Pipe(binding) => {
                        if result.pipes.insert(*binding, local).is_some() {
                            return Err(RuntimePlanLowerError::new(
                                "repeated pipe binding in one executable scope",
                            ));
                        }
                    }
                    ValueRole::Expression | ValueRole::ImplicitBodyResult => {
                        result.expression_values.insert(*owner, local);
                    }
                    ValueRole::FinalExpression => {
                        result.expression_final_values.insert(*owner, local);
                    }
                    ValueRole::ExtensionReceiver => {
                        result.extension_receivers.insert(*owner, local);
                    }
                    ValueRole::ExtensionPrefix => {
                        result.extension_prefixes.insert(*owner, local);
                    }
                    ValueRole::ChoiceSelection => {
                        result.choice_selections.insert(*owner, local);
                    }
                    ValueRole::ChoicePredicate => {
                        result.choice_predicates.insert(*owner, local);
                    }
                    ValueRole::ChoiceAlternative => {
                        result.choice_alternatives.insert(*owner, local);
                    }
                    ValueRole::Guard => {
                        result.guard_values.insert(*owner, local);
                    }
                }
            }
            RequestKind::Try {
                owner, residual, ..
            } => {
                result.tries.insert(
                    *owner,
                    TryLocalSeeds {
                        success: next()?,
                        residual: residual.is_some().then(&mut next).transpose()?,
                    },
                );
            }
            RequestKind::Transform {
                owner,
                iterator,
                accumulator,
                residual,
                ..
            } => {
                let map = TransformLocalSeeds {
                    callable: next()?,
                    item: next()?,
                    callback_result: next()?,
                    iterator: iterator.is_some().then(&mut next).transpose()?,
                    next_iterator: iterator.is_some().then(&mut next).transpose()?,
                    accumulator: accumulator.is_some().then(&mut next).transpose()?,
                    residual: residual.is_some().then(&mut next).transpose()?,
                };
                result.transforms.insert(*owner, map);
            }
            RequestKind::Scope {
                owner, residual, ..
            } => {
                result.scopes.insert(
                    *owner,
                    ScopeLocalSeeds {
                        carrier: next()?,
                        success: next()?,
                        residual: residual.is_some().then(&mut next).transpose()?,
                    },
                );
            }
        }
        Ok(())
    }
}
/// A compact, unique inventory; only admitted requests may expand into seeds.
struct ControlLocalInventory<'a> {
    requests: Vec<LocalRequest<'a>>,
    count: u64,
}
impl<'a> ControlLocalInventory<'a> {
    fn from_facts(
        facts: RuntimeExecutableSemanticFactView<'a>,
        implicit_body: Option<ExprId>,
    ) -> Result<Self, RuntimePlanLowerError> {
        let mut inventory = Self {
            requests: Vec::new(),
            count: 0,
        };
        let mut checked = Ok(());
        facts.visit_runtime_expression_types(&mut |owner, ty| {
            if checked.is_ok() {
                checked = inventory.expression(facts, owner, ty, implicit_body == Some(owner));
            }
        });
        checked?;
        let mut checked = Ok(());
        facts.visit_untyped_evaluated_effect_pipes(&mut |owner, pipe| {
            if checked.is_err() {
                return;
            }
            checked = (|| {
                let left = facts.expression_type(pipe.left()).ok_or_else(|| {
                    RuntimePlanLowerError::new(format!(
                        "pipe {owner:?} has no closed left operand type"
                    ))
                })?;
                inventory.value(facts, owner, left, ValueRole::Pipe(pipe.binding_identity()))
            })();
        });
        checked?;
        let mut checked = Ok(());
        facts.visit_scope_continuations(&mut |owner, continuation| {
            if checked.is_err() {
                return;
            }
            checked = (|| {
                let coordinate = match owner {
                    RuntimeScopeOwner::Expression(owner) => facts.expression_scope(owner),
                    RuntimeScopeOwner::Statement(owner) => facts.statement_scope(owner),
                }
                .map(|fact| fact.origin().coordinate())
                .ok_or_else(|| {
                    RuntimePlanLowerError::new(
                        "scope continuation has no accepted structural coordinate",
                    )
                })?;
                inventory.requests.push(LocalRequest {
                    coordinate,
                    kind: RequestKind::Scope {
                        owner,
                        carrier: continuation.carrier_type(),
                        success: continuation.value_type(),
                        residual: continuation.residual_type(),
                    },
                });
                Ok(())
            })();
        });
        checked?;
        let mut owners = BTreeMap::<RuntimeScopeOwner, Vec<Role>>::new();
        for request in &inventory.requests {
            let roles = owners.entry(request.owner()).or_default();
            let role = request.first_role();
            if roles.contains(&role) {
                return Err(RuntimePlanLowerError::new(
                    "control temporary has more than one owner",
                ));
            }
            roles.push(role);
            inventory.count = inventory
                .count
                .checked_add(request.count())
                .ok_or_else(|| {
                    RuntimePlanLowerError::new("control temporary inventory count overflow")
                })?;
        }
        Ok(inventory)
    }
    fn value(
        &mut self,
        facts: RuntimeExecutableSemanticFactView<'a>,
        owner: ExprId,
        ty: &'a RuntimeNormalizedType,
        role: ValueRole,
    ) -> Result<(), RuntimePlanLowerError> {
        let coordinate = facts.expression_coordinate(owner).ok_or_else(|| {
            RuntimePlanLowerError::new("generated local has no accepted structural coordinate")
        })?;
        self.requests.push(LocalRequest {
            coordinate,
            kind: RequestKind::Value { owner, role, ty },
        });
        Ok(())
    }
    fn expression(
        &mut self,
        facts: RuntimeExecutableSemanticFactView<'a>,
        owner: ExprId,
        ty: &'a RuntimeNormalizedType,
        implicit_body: bool,
    ) -> Result<(), RuntimePlanLowerError> {
        let (ty, source, role) = if implicit_body {
            let result = facts
                .implicit_callable(owner)
                .ok_or_else(|| {
                    RuntimePlanLowerError::new("implicit body has no admitted callable definition")
                })?
                .body_result();
            (result, result, ValueRole::ImplicitBodyResult)
        } else {
            (
                ty,
                facts.expression_source_type(owner).unwrap_or(ty),
                ValueRole::Expression,
            )
        };
        self.value(facts, owner, source, role)?;
        if source.identity() != ty.identity() {
            self.value(facts, owner, ty, ValueRole::FinalExpression)?;
        }
        if let Some((prefix, receiver)) = facts
            .call(owner)
            .and_then(|call| call.project_function())
            .and_then(|plan| plan.receiver_application())
        {
            self.value(facts, owner, receiver, ValueRole::ExtensionReceiver)?;
            self.value(facts, owner, prefix, ValueRole::ExtensionPrefix)?;
        }
        // The resume register carries a public option ID. Only the selected
        // arm evaluates its authored expression, whose result may have any type.
        if let Some(choice) = facts.choice(owner)
            && let Some(row) = choice.options().iter().find(|row| row.target().is_none())
        {
            let string = facts.expression_type(row.label()).ok_or_else(|| {
                RuntimePlanLowerError::new("choice label has no admitted string type")
            })?;
            self.value(facts, owner, string, ValueRole::ChoiceSelection)?;
        }
        if facts
            .expression_coordinate(owner)
            .is_some_and(CheckedSemanticPath::is_choice_predicate)
        {
            self.value(facts, owner, ty, ValueRole::ChoicePredicate)?;
        }
        if facts
            .expression_coordinate(owner)
            .is_some_and(CheckedSemanticPath::is_choice_branch_test)
        {
            self.value(facts, owner, ty, ValueRole::ChoiceAlternative)?;
        }
        if facts.is_pattern_guard(owner)
            && !matches!(ty.shape(), crate::semantic_facts::RuntimeTypeShape::Never)
        {
            self.value(facts, owner, ty, ValueRole::Guard)?;
        }
        if facts.awaited(owner).is_some() {
            self.value(facts, owner, ty, ValueRole::Await)?;
        }
        let coordinate = facts.expression_coordinate(owner).ok_or_else(|| {
            RuntimePlanLowerError::new("generated local has no accepted structural coordinate")
        })?;
        if let Some(tried) = facts.tried(owner) {
            self.requests.push(LocalRequest {
                coordinate,
                kind: RequestKind::Try {
                    owner,
                    success: tried.carrier().success(),
                    residual: tried.carrier().residual(),
                },
            });
        }
        if let Some(pipe) = facts.pipe(owner) {
            let left = facts.expression_type(pipe.left()).ok_or_else(|| {
                RuntimePlanLowerError::new(format!(
                    "pipe {owner:?} has no closed left operand type"
                ))
            })?;
            self.value(facts, owner, left, ValueRole::Pipe(pipe.binding_identity()))?;
        }
        if let Some(call) = facts.call(owner)
            && let crate::semantic_facts::RuntimeResolvedCallDispatch::Static(
                crate::semantic_facts::RuntimeResolvedStaticCallTarget::TransformPrefix(map),
            ) = call.dispatch()
        {
            let crate::semantic_facts::RuntimeTypeShape::Function {
                parameters, result, ..
            } = ty.shape()
            else {
                return Err(RuntimePlanLowerError::new(
                    "Transformation prefix has no function signature",
                ));
            };
            let [receiver] = parameters.as_ref() else {
                return Err(RuntimePlanLowerError::new(
                    "Transformation prefix must retain one receiver formal",
                ));
            };
            let callable = facts.expression_type(map.callback()).ok_or_else(|| {
                RuntimePlanLowerError::new("Transformation prefix mapping type is absent")
            })?;
            self.requests.push(LocalRequest {
                coordinate,
                kind: RequestKind::TransformFrame {
                    owner,
                    receiver,
                    result,
                },
            });
            self.transform_request(
                coordinate,
                owner,
                map.transform(),
                callable,
                receiver,
                result,
            )?;
        }
        if let Some(call) = facts.call(owner)
            && let Some(contract) = call.program_fanout()
        {
            self.requests.push(LocalRequest {
                coordinate,
                kind: RequestKind::Fanout { owner, contract },
            });
        }
        if let Some(call) = facts.call(owner)
            && let Some((channel, payload)) = call.action_receive()
        {
            self.requests.push(LocalRequest {
                coordinate,
                kind: RequestKind::ActionReceive {
                    owner,
                    channel,
                    payload,
                },
            });
        }
        if let Some(call) = facts.call(owner)
            && let crate::semantic_facts::RuntimeResolvedCallDispatch::Static(
                crate::semantic_facts::RuntimeResolvedStaticCallTarget::StandardTransform(map),
            ) = call.dispatch()
        {
            let receiver = facts
                .expression_source_type(map.receiver())
                .ok_or_else(|| {
                    RuntimePlanLowerError::new("Transformation receiver has no checked type")
                })?;
            let callable = facts
                .expression_source_type(map.callback())
                .ok_or_else(|| {
                    RuntimePlanLowerError::new("Transformation callback has no checked type")
                })?;
            self.transform_request(
                coordinate,
                owner,
                map.transform(),
                callable,
                receiver,
                source,
            )?;
        }
        Ok(())
    }
    fn transform_request(
        &mut self,
        coordinate: &'a CheckedSemanticPath,
        owner: ExprId,
        transform: &'a RuntimeStandardTransform,
        callable: &'a RuntimeNormalizedType,
        receiver: &'a RuntimeNormalizedType,
        result: &'a RuntimeNormalizedType,
    ) -> Result<(), RuntimePlanLowerError> {
        let (input, output) = transform
            .callback_types(callable, receiver, result)
            .ok_or_else(|| RuntimePlanLowerError::new("inconsistent transformation types"))?;
        let collection = transform.collection();
        let accumulator = collection
            .filter(|sequence| sequence.needs_array_seal())
            .map(crate::semantic_facts::RuntimeSequenceTransform::accumulator);
        let residual = match receiver.shape() {
            crate::semantic_facts::RuntimeTypeShape::Result { error, .. } => Some(error.as_ref()),
            _ => None,
        };
        self.requests.push(LocalRequest {
            coordinate,
            kind: RequestKind::Transform {
                owner,
                callable,
                input,
                output,
                iterator: collection.map(|collection| collection.iteration().iterator()),
                accumulator,
                residual,
            },
        });
        Ok(())
    }
    fn declarations(
        &self,
        function: Option<&RuntimeNormalizedType>,
    ) -> Result<Vec<RuntimeLocalDeclarationSeed>, RuntimePlanLowerError> {
        let mut seeds = Vec::new();
        let count = usize::try_from(self.count).map_err(|_| {
            RuntimePlanLowerError::new(
                "admitted control temporary count does not fit allocation sizes",
            )
        })?;
        seeds.try_reserve_exact(count).map_err(|error| {
            RuntimePlanLowerError::new(format!(
                "control temporary storage admission failed: {error}"
            ))
        })?;
        for request in &self.requests {
            request.visit_declarations(&mut |ty, origin| {
                seeds.push(match function.filter(|_| !ty.scope().is_root()) {
                    Some(function) => RuntimeLocalDeclarationSeed::in_function(
                        origin,
                        ty.identity(),
                        function.identity(),
                    ),
                    None => RuntimeLocalDeclarationSeed::new(origin, ty.identity()),
                });
                Ok(())
            })?;
        }
        if seeds.len() != count {
            return Err(RuntimePlanLowerError::new(
                "control temporary declaration count disagrees with its inventory",
            ));
        }
        Ok(seeds)
    }
}
impl ControlLocals {
    pub(super) fn admit(
        facts: RuntimeExecutableSemanticFactView<'_>,
        function: Option<&RuntimeNormalizedType>,
        implicit_body: Option<ExprId>,
        builder: &mut RuntimePlanBuilder,
    ) -> Result<Self, RuntimePlanLowerError> {
        let inventory = ControlLocalInventory::from_facts(facts, implicit_body)?;
        builder
            .check_local_request_capacity(inventory.count)
            .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
        let declarations = inventory.declarations(function)?;
        let admission = builder
            .admit_type_batch(
                [arcweft_core::plan::RuntimePlanTypeSeed::new(
                    arcweft_core::pattern::RuntimeCheckedType::Unit.semantic_identity_digest(),
                    arcweft_core::plan::RuntimePlanTypeProjection::Unit,
                )],
                declarations,
            )
            .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
        let mut admitted = admission.local_ids().iter().cloned();
        let mut result = Self::default();
        for request in &inventory.requests {
            request.bind(&mut result, &mut admitted)?;
        }
        if admitted.next().is_some() {
            return Err(RuntimePlanLowerError::new(
                "control temporary admission retained an extra local",
            ));
        }
        result.transform_functions =
            super::standard_transform::admit_prefix_functions(facts, &result, builder)?;
        Ok(result)
    }
}
