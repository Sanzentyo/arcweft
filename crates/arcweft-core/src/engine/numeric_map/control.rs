//! A closed total source Map can execute as its owning control operation.
//! The original ordinary body remains authoritative and is checked in full.

use super::*;
use crate::plan::RuntimeTransformControl;
use crate::value::RuntimeTransformKind as Family;

fn project_body<'a>(
    plan: &RuntimePlan,
    control: &'a RuntimeTransformControl,
) -> Option<&'a RuntimePattern> {
    let intrinsic = match control.family() {
        Family::ArrayMap => RuntimeIntrinsic::CoreArrayIntoIter,
        Family::VecMap => RuntimeIntrinsic::CoreVecIntoIter,
        Family::SeqMap => RuntimeIntrinsic::CoreSeqIntoIter,
        Family::SliceMap => RuntimeIntrinsic::CoreSliceIntoIter,
        Family::OptionMap | Family::ResultMap | Family::Filter => return None,
    };
    let [
        FlowOp::Let {
            pattern: accumulator,
            expr: empty,
        },
        FlowOp::Let {
            pattern: iterator,
            expr: into,
        },
        gate,
        rest @ ..,
    ] = control.mapping_body()
    else {
        return None;
    };
    let RuntimeExprKind::BracketSeq(items) = empty.kind() else {
        return None;
    };
    let RuntimeExprKind::Call { callee, args } = into.kind() else {
        return None;
    };
    let [argument] = args.as_slice() else {
        return None;
    };
    let selected = project_loop(plan, gate)?;
    if !items.is_empty()
        || binder(accumulator) != Some(selected.result.local())
        || empty.ty() != accumulator.ty()
        || selected.callable != control.mapping()
        || binder(iterator) != Some(selected.iterator)
        || iterator.ty() != into.ty()
        || callee.as_intrinsic() != Some(intrinsic)
        || argument.mode() != RuntimeCallArgumentMode::Value
        || argument.abi_position() != 0
        || local(argument.value(), RuntimeLocalReadMode::Move) != Some(control.source())
    {
        return None;
    }
    match control.family() {
        Family::ArrayMap => {
            let [FlowOp::Let { pattern, expr }] = rest else {
                return None;
            };
            let RuntimeExprKind::ArrayFromVec { value } = expr.kind() else {
                return None;
            };
            let RuntimePlanTypeProjection::Array {
                item: input,
                length: source_length,
            } = plan.type_table().get(argument.value().ty())?.projection()
            else {
                return None;
            };
            let RuntimePlanTypeProjection::Array {
                item: output,
                length: result_length,
            } = plan.type_table().get(pattern.ty())?.projection()
            else {
                return None;
            };
            if binder(pattern) != Some(control.result())
                || local(value, RuntimeLocalReadMode::Move) != Some(selected.result.local())
                || value.ty() != accumulator.ty()
                || expr.ty() != pattern.ty()
                || *input != selected.item_ty
                || *output != selected.output_ty
                || source_length != result_length
            {
                return None;
            }
            Some(pattern)
        }
        Family::VecMap | Family::SeqMap | Family::SliceMap
            if rest.is_empty() && binder(accumulator) == Some(control.result()) =>
        {
            Some(accumulator)
        }
        _ => None,
    }
}

impl Engine {
    pub(in crate::engine) fn try_step_numeric_map_control(
        &mut self,
        remaining_ops: usize,
        mode: RuntimeStepMode,
        output: &mut RuntimeStepOutput,
        backend: &mut impl RuntimeCallBackend,
    ) -> Option<usize> {
        if remaining_ops == 0
            || mode != RuntimeStepMode::Drain
            || self.has_executor_work()
            || self.has_joined_work()
            || self.fiber.frame.scope_defer_exit_pending()
            || !matches!(self.fiber.frame.status, FlowFiberStatus::Running)
            || self.fiber.frame.await_observer.is_some()
        {
            return None;
        }
        let owner = Arc::clone(&self.plan);
        self.fiber.frame.normalize_pending_source_ranges(&owner);
        let position = self.fiber.frame.pending_ops.front()?.position()?;
        let source_operation = position.source_operation(&owner)?;
        let Some(FlowOp::StandardTransform(control)) = source_operation.operation(&owner) else {
            return None;
        };
        let ops = self.active_flow_operations().collect::<Vec<_>>();
        let result_pattern = project_body(&owner, control)?;
        let value = self.fiber.frame.env.get(control.mapping())?;
        control.admit_mapping(value).ok()?;
        let RuntimeValue::Callable(mapping) = value else {
            return None;
        };
        // Captured or partially bound callbacks preserve their original
        // per-application continuation and its operation budget.
        if !mapping.retained().is_empty() {
            return None;
        }
        let projection = project_numeric_map(&owner, mapping).ok()??;
        if !projection.function.supports_total_numeric_completion() {
            return None;
        }
        let source = self.fiber.frame.env.get(control.source())?;
        let source_type = owner.local_declarations().get(control.source())?.ty();
        if !source.ownership().permits_copy()
            || !owner.value_matches_type(source_type, source).ok()?
        {
            return None;
        }
        let RuntimeValue::Seq(items) = source else {
            return None;
        };
        if items.is_empty() || self.fiber.frame.env.get(control.result()).is_some() {
            return None;
        }
        let result_type = owner.local_declarations().get(control.result())?.ty();
        let output_type = match owner.type_table().get(result_type)?.projection() {
            RuntimePlanTypeProjection::Array { item, .. }
            | RuntimePlanTypeProjection::Sequence { item, .. } => *item,
            _ => return None,
        };
        if projection.function.result_type() != output_type {
            return None;
        }
        let consuming_ops = control
            .consuming_body()
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        let sum = project_numeric_sum(&owner, &consuming_ops, control.result()).filter(|sum| {
            sum.admits_array_construction(&owner, output_type, items.len())
                && sum
                    .aliases
                    .iter()
                    .all(|local| self.fiber.frame.env.get(*local).is_none())
                && match sum.target {
                    SumTarget::Bind(pattern) => binder(pattern)
                        .is_some_and(|local| self.fiber.frame.env.get(local).is_none()),
                    SumTarget::Return => true,
                }
                && self.numeric_elision_has_no_later_observer(&owner, &ops[1..], &sum.elided)
        });
        let admission = projection.admit_sequence(items, sum.is_some())?;
        let sum = sum.filter(|_| admission.is_sum());
        let consumed = if sum.is_some() {
            control.completion_operation_cost()
        } else {
            1
        };
        if consumed > remaining_ops {
            return None;
        }
        let source = control.source();
        let continuation = if sum.is_none() {
            match control.completion() {
                crate::plan::RuntimeTransformCompletion::Collection => None,
                crate::plan::RuntimeTransformCompletion::Sum { map_operations } => {
                    let mut position = self
                        .original_body_range(
                            &source_operation,
                            crate::plan::RuntimeFlowBodyRole::Body,
                        )
                        .ok()?;
                    if !position.set_operation(map_operations) {
                        return None;
                    }
                    (position.remaining_operation_count()? != 0).then(|| {
                        super::super::work::NativePendingWork::source(
                            position,
                            super::super::work::NativeSourceRangeRole::NestedBody,
                        )
                    })
                }
            }
        } else {
            None
        };
        let continuation = [continuation];
        self.prepare_native_work(&continuation).ok()?;
        let sum = match sum {
            Some(sum) => Some(match sum.target {
                SumTarget::Bind(pattern) => OwnedSumTarget::Bind(pattern.clone()),
                SumTarget::Return => {
                    let body = self
                        .original_body_range(
                            &source_operation,
                            crate::plan::RuntimeFlowBodyRole::Body,
                        )
                        .ok()?;
                    let offset = control
                        .mapping_body()
                        .len()
                        .checked_add(sum.skipped_ops)?
                        .checked_sub(1)?;
                    OwnedSumTarget::Return(body.source_operation_at_offset(&owner, offset)?)
                }
            }),
            None => None,
        };
        let batch = admission.materialize();
        backend.prepare_total_numeric_batch(batch.function(), batch.rows())?;
        let result_pattern = result_pattern.clone();
        Some(self.with_main_flow_transaction(
            output,
            backend,
            move |candidate, staged, backend, _| {
                match batch.execute(backend) {
                    Ok(result) => {
                        let _source = candidate
                            .fiber
                            .frame
                            .env
                            .take(source)
                            .expect("admitted Map source is consumed once at commit");
                        candidate.consume_projected_ops(1);
                        candidate.run_child_next = true;
                        match result {
                            RuntimeNumericBatchResult::Values(values) => {
                                candidate.bind_value(
                                    &result_pattern,
                                    crate::value::runtime_sequence_from_literal_values(values),
                                    staged,
                                );
                                candidate.prepend_admitted_native_work(continuation);
                            }
                            RuntimeNumericBatchResult::Sum(value) => {
                                let value = RuntimeValue::i64(value);
                                match sum.expect("fused Map retains its original consuming Sum") {
                                    OwnedSumTarget::Bind(pattern) => {
                                        candidate.bind_value(&pattern, value, staged);
                                    }
                                    OwnedSumTarget::Return(source) => {
                                        candidate
                                            .return_from_source(source, value, staged, backend);
                                    }
                                }
                            }
                        }
                    }
                    Err(error) => candidate.fail_eval(error, staged),
                }
                consumed
            },
        ))
    }
}
