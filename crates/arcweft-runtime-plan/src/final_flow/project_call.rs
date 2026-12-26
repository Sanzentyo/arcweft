//! Materialize source-ordered operands into the checked declaration groups.

use super::{
    ExprId, FinalFlowLowerer, RuntimeCallArgumentMode, RuntimeExprSeed, RuntimeExpressionOverrides,
    RuntimeFlowOpSeed, RuntimeLocalReadMode, RuntimePatternSeed, RuntimePlanLowerError,
    RuntimeProjectCallAttachedMaterializationSeed, RuntimeProjectCallAttachedPresenceSeed,
    RuntimeProjectCallFixedMaterializationSeed, RuntimeProjectCallOperandSeed,
    RuntimeProjectCallOrdinaryMaterializationSeed, RuntimeProjectCallPlanSeed,
    RuntimeProjectCallRestMaterializationSeed, RuntimeResolvedAttachedContent, RuntimeResolvedCall,
    RuntimeResolvedCallOperandProjection, bind_seed, local_seed,
};

impl FinalFlowLowerer<'_> {
    pub(super) fn lower_project_call(
        &self,
        expression: ExprId,
        call: &RuntimeResolvedCall,
        overrides: RuntimeExpressionOverrides,
        result: RuntimePatternSeed,
        before: &mut Vec<RuntimeFlowOpSeed>,
    ) -> Result<RuntimeFlowOpSeed, RuntimePlanLowerError> {
        let checked = call.project_function().ok_or_else(|| {
            RuntimePlanLowerError::new(format!(
                "project call {expression:?} has no checked project-function plan"
            ))
        })?;
        let lowerer = self.expr_lowerer().with_overrides(overrides);
        let state = if let Some(specialization) = checked.input_specialization() {
            self.callable_specialization_targets
                .get(&(specialization.key().clone(), specialization.source_digest()))
                .cloned()
        } else if let crate::semantic_facts::RuntimeProjectFunctionCallInput::Continuation {
            source,
            ..
        } = checked.input()
        {
            self.callable_sources.get(source).cloned()
        } else if let Some(instance) = checked.outcome().callable_instance() {
            self.project_callable_states
                .get(instance)
                .and_then(|states| states.get(call.completed_group().get()))
                .cloned()
        } else if let crate::semantic_facts::RuntimeProjectFunctionCallOutcome::Continue {
            target: crate::semantic_facts::RuntimeProjectCallableValueTarget::Source(source),
            ..
        } = checked.outcome()
        {
            self.callable_applications
                .get(&(source.clone(), checked.application_type().identity()))
                .cloned()
        } else {
            None
        }
        .ok_or_else(|| {
            RuntimePlanLowerError::new(format!(
                "project callable {expression:?} has no admitted group state"
            ))
        })?;
        let callee = match checked.input() {
            crate::semantic_facts::RuntimeProjectFunctionCallInput::Direct => RuntimeExprSeed::new(
                checked.application_type().identity(),
                arcweft_core::plan::RuntimeExprSeedKind::MakeCallable {
                    state: state.clone(),
                    captures: Box::new([]),
                },
            ),
            crate::semantic_facts::RuntimeProjectFunctionCallInput::Value { callee }
            | crate::semantic_facts::RuntimeProjectFunctionCallInput::Continuation {
                callee, ..
            } => lowerer
                .lower_project_function_callee(*callee, checked)
                .map_err(RuntimePlanLowerError::new)?,
        };
        let mut operands = call
            .operands()
            .iter()
            .map(|operand| {
                let value = lowerer
                    .lower_scalar_operand_source(operand.source(), operand.ty())
                    .map_err(RuntimePlanLowerError::new)?;
                let mode = match operand.projection() {
                    RuntimeResolvedCallOperandProjection::Scalar => RuntimeCallArgumentMode::Value,
                    RuntimeResolvedCallOperandProjection::SpreadContainer(_) => {
                        RuntimeCallArgumentMode::Spread
                    }
                };
                Ok(RuntimeProjectCallOperandSeed { value, mode })
            })
            .collect::<Result<Vec<_>, RuntimePlanLowerError>>()?;
        // A curried extension spells its final operand first. Evaluate that
        // operand once before any written argument and retain it across the
        // ordinary prefix application.
        let receiver = if let Some((arrow, ty)) = checked.receiver_application() {
            let local = self
                .control
                .extension_receivers
                .get(&expression)
                .ok_or_else(|| RuntimePlanLowerError::new("missing checked receiver binding"))?;
            let receiver = operands.remove(0);
            before.push(RuntimeFlowOpSeed::Let {
                pattern: bind_seed(ty, local.clone()),
                expr: receiver.value,
            });
            Some((
                arrow,
                ty,
                local_seed(ty, local.clone(), RuntimeLocalReadMode::Move),
            ))
        } else {
            None
        };
        let source_offset = u32::from(receiver.is_some());
        let attached = call
            .positioned_attached_content()
            .map(|positioned| {
                let descriptor = checked
                    .callable()
                    .attached_content_abi()
                    .ok_or_else(|| {
                        RuntimePlanLowerError::new(format!(
                            "project call {expression:?} has an attached row without a callable descriptor"
                        ))
                    })?;
                if descriptor.group() != call.completed_group() {
                    return Err(RuntimePlanLowerError::new(format!(
                        "project call {expression:?} attached row disagrees with its checked callable group/position"
                    )));
                }
                let source_index = if let Some(source) = positioned.content().source() {
                    let source_index = u32::try_from(operands.len()).map_err(|_| {
                        RuntimePlanLowerError::new(format!(
                            "project call {expression:?} operand count exceeds checked limits"
                        ))
                    })?;
                    let value = lowerer
                        .lower_attached_content_source(source)
                        .map_err(RuntimePlanLowerError::new)?;
                    operands.push(RuntimeProjectCallOperandSeed {
                        value,
                        mode: RuntimeCallArgumentMode::Value,
                    });
                    Some(source_index)
                } else {
                    None
                };
                let presence = match positioned.content() {
                    RuntimeResolvedAttachedContent::Required { .. } => {
                        RuntimeProjectCallAttachedPresenceSeed::RequiredPresent
                    }
                    RuntimeResolvedAttachedContent::OptionalPresent { .. } => {
                        RuntimeProjectCallAttachedPresenceSeed::OptionalPresent
                    }
                    RuntimeResolvedAttachedContent::OptionalOmitted { .. } => {
                        RuntimeProjectCallAttachedPresenceSeed::OptionalOmitted
                    }
                    RuntimeResolvedAttachedContent::DefaultedPresent { .. } => {
                        RuntimeProjectCallAttachedPresenceSeed::DefaultedPresent
                    }
                    RuntimeResolvedAttachedContent::DefaultedOmitted { .. } => RuntimeProjectCallAttachedPresenceSeed::DefaultedOmitted,
                };
                Ok(RuntimeProjectCallAttachedMaterializationSeed {
                    abi_ty: descriptor.abi_ty().identity(),
                    binding_ty: descriptor.binding_ty().identity(),
                    source_index,
                    presence,
                })
            })
            .transpose()?;
        let ordinary = checked
            .current_group_materialization()
            .iter()
            .map(|materialization| {
                let parameter = materialization.parameter();
                let abi_ty = materialization.abi_ty().identity();
                let binding_ty = materialization.binding_ty().identity();
                let indices = materialization.operand_indices().iter().map(|index| {
                    index.checked_sub(source_offset).ok_or_else(|| RuntimePlanLowerError::new(
                        "ordinary parameter overlaps the extension receiver",
                    ))
                }).collect::<Result<Box<[_]>, _>>()?;
                Ok(match materialization.kind() {
                    crate::semantic_facts::RuntimeProjectParameterKind::Fixed
                    | crate::semantic_facts::RuntimeProjectParameterKind::Receiver => {
                        RuntimeProjectCallOrdinaryMaterializationSeed::Fixed(
                            RuntimeProjectCallFixedMaterializationSeed {
                                parameter,
                                abi_ty,
                                binding_ty,
                                source_index: indices.first().copied().ok_or_else(|| {
                                    RuntimePlanLowerError::new(format!(
                                        "project call {expression:?} fixed parameter {parameter} has no source operand"
                                    ))
                                })?,
                            },
                        )
                    }
                    crate::semantic_facts::RuntimeProjectParameterKind::RestPositional => {
                        RuntimeProjectCallOrdinaryMaterializationSeed::Rest(
                            RuntimeProjectCallRestMaterializationSeed {
                                parameter,
                                abi_ty,
                                binding_ty,
                                source_indices: indices,
                            },
                        )
                    }
                })
            })
            .collect::<Result<Vec<_>, RuntimePlanLowerError>>()?
            .into_boxed_slice();
        let plan = RuntimeProjectCallPlanSeed {
            binding: arcweft_core::plan::RuntimeCallableGroupBinding::Materialized,
            placement: arcweft_core::plan::RuntimeProjectCallSitePlacementSeed::Allocate,
            callee,
            state,
            completed_group: u32::try_from(call.completed_group().get()).map_err(|_| {
                RuntimePlanLowerError::new(format!(
                    "project call {expression:?} group exceeds checked limits"
                ))
            })?,
            operands: operands.into_boxed_slice(),
            ordinary,
            attached,
        };
        let Some((arrow, ty, receiver)) = receiver else {
            return Ok(RuntimeFlowOpSeed::ProjectCall { plan, result });
        };
        let prefix = self
            .control
            .extension_prefixes
            .get(&expression)
            .ok_or_else(|| RuntimePlanLowerError::new("missing checked extension prefix"))?;
        let instance = checked
            .outcome()
            .instance()
            .ok_or_else(|| RuntimePlanLowerError::new("missing terminal receiver instance"))?;
        let state = self
            .project_callable_states
            .get(instance)
            .and_then(|states| states.get(instance.group().get()))
            .ok_or_else(|| RuntimePlanLowerError::new("missing terminal receiver state"))?;
        before.push(RuntimeFlowOpSeed::ProjectCall {
            plan,
            result: bind_seed(arrow, prefix.clone()),
        });
        Ok(RuntimeFlowOpSeed::ProjectCall {
            plan: RuntimeProjectCallPlanSeed {
                binding: arcweft_core::plan::RuntimeCallableGroupBinding::Materialized,
                placement: arcweft_core::plan::RuntimeProjectCallSitePlacementSeed::Allocate,
                callee: local_seed(arrow, prefix.clone(), RuntimeLocalReadMode::Move),
                state: state.clone(),
                completed_group: u32::try_from(instance.group().get())
                    .map_err(|_| RuntimePlanLowerError::new("receiver group exceeds u32"))?,
                operands: Box::new([RuntimeProjectCallOperandSeed {
                    value: receiver,
                    mode: RuntimeCallArgumentMode::Value,
                }]),
                ordinary: Box::new([RuntimeProjectCallOrdinaryMaterializationSeed::Fixed(
                    RuntimeProjectCallFixedMaterializationSeed {
                        parameter: 0,
                        source_index: 0,
                        abi_ty: ty.identity(),
                        binding_ty: ty.identity(),
                    },
                )]),
                attached: None,
            },
            result,
        })
    }
}
