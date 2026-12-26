//! Source transformation callbacks enter the ordinary same-fiber callable continuation.
//! Operands and iteration values stay in admitted environment locals, so the
//! existing ownership, rollback, operation budget and cleanup rules apply.

use super::{
    BTreeMap, ExprId, FinalFlowLowerer, FlowSequence, RuntimeCallArgumentMode, RuntimeEffectSet,
    RuntimeExprSeed, RuntimeExprSeedKind, RuntimeExpressionOverrides, RuntimeFlowMatchArmSeed,
    RuntimeFlowOpSeed, RuntimeFlowValueContinuation, RuntimeIntrinsic, RuntimeLocalReadMode,
    RuntimeLocalSeedId, RuntimeNormalizedType, RuntimePatternSeed, RuntimePatternSeedKind,
    RuntimePlanLowerError, RuntimeResolvedCallDispatch, RuntimeResolvedStaticCallTarget,
    RuntimeTypeShape, bind_seed, local_seed, normalized_variant_binding_pattern_seed,
    normalized_variant_expression_seed,
};
#[path = "standard_transform/function.rs"]
mod function;
use crate::semantic_facts::{
    RuntimeSequenceTransform, RuntimeStandardTransform, RuntimeTransformCall,
    RuntimeTransformOperandOrder,
};
use arcweft_core::plan::{RuntimeAssignmentSeed, RuntimeCallArgumentSeed, RuntimeMutablePlaceSeed};
use arcweft_core::value::{
    RuntimeCallTarget, RuntimePlaceDisplacement, RuntimePlaceInitialization,
};
pub(super) use function::admit_prefix_functions;

struct TransformFlowInput<'a> {
    transform: &'a RuntimeStandardTransform,
    receiver: &'a RuntimeNormalizedType,
    result: &'a RuntimeNormalizedType,
    mapping: &'a RuntimeNormalizedType,
    input: &'a RuntimeNormalizedType,
    output: &'a RuntimeNormalizedType,
    locals: &'a super::control_locals::TransformLocalSeeds,
    source: RuntimeLocalSeedId,
}

impl TransformFlowInput<'_> {
    fn source_value(&self) -> RuntimeExprSeed {
        local_seed(
            self.receiver,
            self.source.clone(),
            RuntimeLocalReadMode::Move,
        )
    }

    fn callback(
        &self,
        item: RuntimeLocalSeedId,
        callback_result: RuntimeLocalSeedId,
        access: RuntimeLocalReadMode,
    ) -> RuntimeFlowOpSeed {
        RuntimeFlowOpSeed::ApplyFunction {
            callee: local_seed(
                self.mapping,
                self.locals.callable.clone(),
                RuntimeLocalReadMode::Copy,
            ),
            args: Box::new([RuntimeCallArgumentSeed::new(
                local_seed(self.input, item, access),
                RuntimeCallArgumentMode::Value,
                0,
            )]),
            result: bind_seed(self.output, callback_result),
        }
    }
}

impl FinalFlowLowerer<'_> {
    pub(super) fn lower_standard_transform(
        &mut self,
        owner: ExprId,
        map: &RuntimeTransformCall,
        continuation: RuntimeFlowValueContinuation,
        mut overrides: RuntimeExpressionOverrides,
    ) -> Result<FlowSequence, RuntimePlanLowerError> {
        let operands = match map.order() {
            RuntimeTransformOperandOrder::CallbackThenReceiver => [map.callback(), map.receiver()],
            RuntimeTransformOperandOrder::ReceiverThenCallback => [map.receiver(), map.callback()],
        };
        for child in operands {
            if !overrides.contains_key(&child) {
                return Ok(self.schedule_value_with_overrides(
                    child,
                    RuntimeFlowValueContinuation::Compose {
                        owner,
                        child,
                        overrides,
                        outer: Box::new(continuation),
                    },
                    RuntimeExpressionOverrides::default(),
                ));
            }
        }
        let receiver = self.expression_source_type(map.receiver())?;
        let result = self.expression_source_type(owner)?;
        let mapping = self.expression_source_type(map.callback())?;
        let (input, output) = map
            .transform()
            .callback_types(mapping, receiver, result)
            .ok_or_else(|| {
                RuntimePlanLowerError::new(
                    "Transformation source/result do not match the accepted family",
                )
            })?;
        let locals = self.control.transforms.get(&owner).ok_or_else(|| {
            RuntimePlanLowerError::new("Transformation has no admitted invocation temporaries")
        })?;
        let mapping_value = overrides.take_value(map.callback()).ok_or_else(|| {
            RuntimePlanLowerError::new("Transformation callback operand was not retained")
        })?;
        let source = overrides.take_value(map.receiver()).ok_or_else(|| {
            RuntimePlanLowerError::new("Transformation receiver operand was not retained")
        })?;
        let source_local = self
            .control
            .expression_values
            .get(&map.receiver())
            .cloned()
            .ok_or_else(|| RuntimePlanLowerError::new("Transformation source local is absent"))?;
        let result_local = self
            .control
            .expression_values
            .get(&owner)
            .cloned()
            .ok_or_else(|| RuntimePlanLowerError::new("Transformation result local is absent"))?;
        let prepare_mapping = RuntimeFlowOpSeed::Let {
            pattern: bind_seed(mapping, locals.callable.clone()),
            expr: mapping_value,
        };
        // A control-transferring receiver may already have published precisely
        // this admitted value slot. Preserve that declaration and its ownership.
        let prepare_source = (source
            != local_seed(receiver, source_local.clone(), RuntimeLocalReadMode::Move))
        .then(|| RuntimeFlowOpSeed::Let {
            pattern: bind_seed(receiver, source_local.clone()),
            expr: source,
        });
        let mut ops = match map.order() {
            RuntimeTransformOperandOrder::CallbackThenReceiver => std::iter::once(prepare_mapping)
                .chain(prepare_source)
                .collect::<Vec<_>>(),
            RuntimeTransformOperandOrder::ReceiverThenCallback => prepare_source
                .into_iter()
                .chain(std::iter::once(prepare_mapping))
                .collect::<Vec<_>>(),
        };
        let input = TransformFlowInput {
            transform: map.transform(),
            receiver,
            result,
            mapping,
            input,
            output,
            locals,
            source: source_local,
        };
        ops.extend(lower_transform_body(input, result_local.clone())?);
        Ok(FlowSequence::from(ops).then(self.schedule_continuation(
            local_seed(result, result_local, RuntimeLocalReadMode::Move),
            continuation,
        )))
    }
}

fn lower_transform_body(
    input: TransformFlowInput<'_>,
    result: RuntimeLocalSeedId,
) -> Result<Vec<RuntimeFlowOpSeed>, RuntimePlanLowerError> {
    let transform = input.transform;
    let family = transform.control_kind().ok_or_else(|| {
        RuntimePlanLowerError::new("transform source does not have an admitted iterator family")
    })?;
    let callback = input.locals.callable.clone();
    let body = match transform {
        RuntimeStandardTransform::Sequence(collection) => {
            lower_sequence_transform(collection, &input, result.clone())?
        }
        RuntimeStandardTransform::OptionMap | RuntimeStandardTransform::ResultMap => {
            lower_variant_map_value(&input, result.clone())?
        }
    };
    Ok(vec![RuntimeFlowOpSeed::StandardTransform(
        arcweft_core::plan::RuntimeTransformControlSeed::collection(
            family,
            input.source,
            callback,
            result,
            body,
        ),
    )])
}

fn lower_sequence_transform(
    collection: &RuntimeSequenceTransform,
    input: &TransformFlowInput<'_>,
    result_local: RuntimeLocalSeedId,
) -> Result<Vec<RuntimeFlowOpSeed>, RuntimePlanLowerError> {
    use arcweft_lang_sema::types::TransformOperation;
    let TransformFlowInput {
        result,
        output,
        locals,
        ..
    } = *input;
    let mut ops = Vec::new();
    let iteration = collection.iteration();
    let accumulator_type = collection.accumulator();
    let accumulator = locals
        .accumulator
        .clone()
        .unwrap_or_else(|| result_local.clone());
    let iterator = locals
        .iterator
        .clone()
        .ok_or_else(|| RuntimePlanLowerError::new("Transformation iterator local is absent"))?;
    let next_iterator = locals.next_iterator.clone().ok_or_else(|| {
        RuntimePlanLowerError::new("Transformation next iterator local is absent")
    })?;
    let item = locals.item.clone();
    let callback_result = locals.callback_result.clone();
    ops.extend([
        RuntimeFlowOpSeed::Let {
            pattern: RuntimePatternSeed::new(
                accumulator_type.identity(),
                RuntimePatternSeedKind::Bind {
                    local: accumulator.clone(),
                    mutable: true,
                },
            ),
            expr: RuntimeExprSeed::new(
                accumulator_type.identity(),
                RuntimeExprSeedKind::BracketSeq(Box::new([])),
            ),
        },
        RuntimeFlowOpSeed::Let {
            pattern: RuntimePatternSeed::new(
                iteration.iterator().identity(),
                RuntimePatternSeedKind::Bind {
                    local: iterator.clone(),
                    mutable: true,
                },
            ),
            expr: map_intrinsic(
                iteration.iterator(),
                RuntimeIntrinsic::builtin_iterator_into_iter(iteration.family()),
                input.source_value(),
            ),
        },
    ]);
    let pattern = RuntimePatternSeed::new(
        iteration.step().identity(),
        RuntimePatternSeedKind::Tuple(Box::new([
            bind_seed(iteration.iterator(), next_iterator.clone()),
            normalized_variant_binding_pattern_seed(iteration.next_value(), 0, Some(item.clone()))
                .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?,
        ])),
    );
    let unit = arcweft_core::pattern::RuntimeCheckedType::Unit.semantic_identity_digest();
    let push = |value| RuntimeFlowOpSeed::Let {
        pattern: RuntimePatternSeed::new(unit, RuntimePatternSeedKind::Discard),
        expr: RuntimeExprSeed::new(
            unit,
            RuntimeExprSeedKind::SequencePush {
                place: RuntimeMutablePlaceSeed::Local(accumulator.clone()),
                value: Box::new(value),
            },
        ),
    };
    let (invoke, emit) = match collection.operation() {
        TransformOperation::Map => (
            input.callback(item, callback_result.clone(), RuntimeLocalReadMode::Move),
            push(local_seed(
                output,
                callback_result,
                RuntimeLocalReadMode::Move,
            )),
        ),
        TransformOperation::Filter => {
            // The predicate receives one unrestricted copy. Exactly one arm
            // then consumes the original item, including the discarded case.
            let invoke = input.callback(
                item.clone(),
                callback_result.clone(),
                RuntimeLocalReadMode::Copy,
            );
            let original = local_seed(input.input, item, RuntimeLocalReadMode::Move);
            (
                invoke,
                RuntimeFlowOpSeed::If {
                    condition: local_seed(output, callback_result, RuntimeLocalReadMode::Move),
                    then_ops: vec![push(original.clone())],
                    else_ops: vec![RuntimeFlowOpSeed::Let {
                        pattern: RuntimePatternSeed::new(
                            input.input.identity(),
                            RuntimePatternSeedKind::Discard,
                        ),
                        expr: original,
                    }],
                },
            )
        }
    };
    ops.push(RuntimeFlowOpSeed::WhileLet {
        pattern,
        expr: map_intrinsic(
            iteration.step(),
            RuntimeIntrinsic::CoreIterNext,
            local_seed(
                iteration.iterator(),
                iterator.clone(),
                RuntimeLocalReadMode::Move,
            ),
        ),
        guard: None,
        body: vec![
            RuntimeFlowOpSeed::Assign {
                place: RuntimeAssignmentSeed {
                    place: RuntimeMutablePlaceSeed::Local(iterator),
                    displacement: RuntimePlaceDisplacement::Reachable {
                        initialization: RuntimePlaceInitialization::Uninitialized,
                        fields: Box::new([]),
                    },
                },
                value: local_seed(
                    iteration.iterator(),
                    next_iterator,
                    RuntimeLocalReadMode::Move,
                ),
            },
            invoke,
            emit,
        ],
    });
    if locals.accumulator.is_some() {
        ops.push(RuntimeFlowOpSeed::Let {
            pattern: bind_seed(result, result_local),
            expr: RuntimeExprSeed::new(
                result.identity(),
                RuntimeExprSeedKind::ArrayFromVec {
                    value: Box::new(local_seed(
                        accumulator_type,
                        accumulator,
                        RuntimeLocalReadMode::Move,
                    )),
                },
            ),
        });
    }
    Ok(ops)
}

fn lower_variant_map_value(
    input: &TransformFlowInput<'_>,
    result_local: RuntimeLocalSeedId,
) -> Result<Vec<RuntimeFlowOpSeed>, RuntimePlanLowerError> {
    let TransformFlowInput {
        receiver,
        result,
        output,
        locals,
        ..
    } = *input;
    let mut ops = Vec::new();
    let item = locals.item.clone();
    let callback_result = locals.callback_result.clone();
    let mut success = vec![input.callback(
        item.clone(),
        callback_result.clone(),
        RuntimeLocalReadMode::Move,
    )];
    let value = normalized_variant_expression_seed(
        result,
        0,
        Some(local_seed(
            output,
            callback_result,
            RuntimeLocalReadMode::Move,
        )),
    )
    .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
    success.push(RuntimeFlowOpSeed::Break {
        depth: 0,
        value: Some(value),
    });
    let (residual_pattern, residual_value) = match receiver.shape() {
        RuntimeTypeShape::Option { .. } => (
            normalized_variant_binding_pattern_seed(receiver, 1, None),
            normalized_variant_expression_seed(result, 1, None),
        ),
        RuntimeTypeShape::Result { error, .. } => {
            let residual = locals
                .residual
                .clone()
                .ok_or_else(|| RuntimePlanLowerError::new("Result Map residual local is absent"))?;
            (
                normalized_variant_binding_pattern_seed(receiver, 1, Some(residual.clone())),
                normalized_variant_expression_seed(
                    result,
                    1,
                    Some(local_seed(error, residual, RuntimeLocalReadMode::Move)),
                ),
            )
        }
        _ => {
            return Err(RuntimePlanLowerError::new(
                "variant Transformation source has a different family",
            ));
        }
    };
    ops.push(RuntimeFlowOpSeed::Match {
        scrutinee: input.source_value(),
        arms: vec![
            RuntimeFlowMatchArmSeed {
                pattern: normalized_variant_binding_pattern_seed(receiver, 0, Some(item))
                    .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?,
                guard: None,
                ops: success,
            },
            RuntimeFlowMatchArmSeed {
                pattern: residual_pattern
                    .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?,
                guard: None,
                ops: vec![RuntimeFlowOpSeed::Break {
                    depth: 0,
                    value: Some(
                        residual_value
                            .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?,
                    ),
                }],
            },
        ],
    });
    // The existing value-producing loop owns the join. Each selected
    // variant transfers its value through Break before its branch scope
    // is destroyed; no branch-local result escapes its lifetime.
    Ok(vec![RuntimeFlowOpSeed::Loop {
        result: Some(bind_seed(result, result_local)),
        body: ops,
    }])
}

fn map_intrinsic(
    result: &RuntimeNormalizedType,
    intrinsic: RuntimeIntrinsic,
    value: RuntimeExprSeed,
) -> RuntimeExprSeed {
    RuntimeExprSeed::new(
        result.identity(),
        RuntimeExprSeedKind::Call {
            callee: RuntimeCallTarget::Intrinsic(intrinsic),
            args: Box::new([RuntimeCallArgumentSeed::new(
                value,
                RuntimeCallArgumentMode::Value,
                0,
            )]),
        },
    )
}
