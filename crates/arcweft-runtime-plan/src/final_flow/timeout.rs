//! Projects the selected timeout call from its checked source and limit roles.

use super::*;
use crate::semantic_facts::RuntimeTypeShape;
use arcweft_core::plan::{RuntimeNeedTimeoutOperandOrder, RuntimeNeedTimeoutTarget};
use arcweft_core::task::{
    CancelScopeId, NeedProducerContractDigest, NeedProducerDefinition, NeedProducerFamily,
    RuntimeTimeoutContract, RuntimeTypeSemanticDigest, TaskClass, TaskHandleType, TaskPolicy,
    TaskPriority,
};

impl FinalFlowLowerer<'_> {
    pub(super) fn lower_timeout_value(
        &mut self,
        owner: ExprId,
        call: &RuntimeResolvedCall,
        continuation: RuntimeFlowValueContinuation,
        overrides: RuntimeExpressionOverrides,
    ) -> Result<Vec<RuntimeFlowOpSeed>, RuntimePlanLowerError> {
        let producer = call
            .need_producer()
            .ok_or_else(|| RuntimePlanLowerError::new("timeout has no checked producer"))?;
        let need = producer.need_type();
        let (source, after) = call
            .program_timeout_operands(need)
            .ok_or_else(|| RuntimePlanLowerError::new("timeout lost its checked argument roles"))?;
        let (RuntimeTypeShape::Need(source_payload), RuntimeTypeShape::Need(result)) =
            (source.ty().shape(), need.shape())
        else {
            return Err(RuntimePlanLowerError::new(
                "timeout lost its checked Need types",
            ));
        };
        let admission = self.semantic_facts.call_producer(owner).ok_or_else(|| {
            RuntimePlanLowerError::new("timeout has no original checked producer site")
        })?;
        let function = self
            .semantic_facts
            .expression_coordinate(owner)
            .ok_or_else(|| {
                RuntimePlanLowerError::new("timeout has no accepted function coordinate")
            })?
            .runtime_function_definition()
            .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
        let local = self
            .control
            .expression_values
            .get(&owner)
            .cloned()
            .ok_or_else(|| RuntimePlanLowerError::new("timeout has no admitted output local"))?;
        let lowerer = self.expr_lowerer().with_overrides(overrides);
        let mut operands = call.operands().iter().map(|operand| {
            lowerer
                .lower_scalar_operand_source(operand.source(), operand.ty())
                .map_err(RuntimePlanLowerError::new)
        });
        let first = operands.next().expect("two checked timeout operands")?;
        let second = operands.next().expect("two checked timeout operands")?;
        let (source_expr, after_expr, order) = if std::ptr::eq(&call.operands()[0], source) {
            (
                first,
                second,
                RuntimeNeedTimeoutOperandOrder::SourceThenAfter,
            )
        } else {
            debug_assert!(std::ptr::eq(&call.operands()[0], after));
            (
                second,
                first,
                RuntimeNeedTimeoutOperandOrder::AfterThenSource,
            )
        };
        let plan = self
            .task_plans
            .reserve_original_source()
            .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
        let contract = RuntimeTimeoutContract::digest(source_payload.identity(), result.identity());
        let target = RuntimeNeedTimeoutTarget::try_new(
            NeedProducerDefinition {
                function,
                family: NeedProducerFamily::Timeout,
                contract: NeedProducerContractDigest::from_bytes(*contract.as_bytes()),
                plan,
                producer_site: admission.site(),
                handle_type: TaskHandleType::Need {
                    payload: RuntimeTypeSemanticDigest::from_bytes(*result.identity().as_bytes()),
                },
                class: TaskClass::Cpu,
                priority: TaskPriority(0),
                cancel_scope: CancelScopeId("flow".into()),
                policy: TaskPolicy::AlwaysStart,
                debug_label: "std.need.timeout".into(),
            },
            source_expr,
            after_expr,
            order,
        )
        .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
        let mut ops = vec![RuntimeFlowOpSeed::NeedTimeout {
            binding: bind_seed(need, local.clone()),
            target,
        }];
        ops.extend(self.apply_value_continuation(
            local_seed(need, local, RuntimeLocalReadMode::Move),
            continuation,
        )?);
        Ok(ops)
    }
}
