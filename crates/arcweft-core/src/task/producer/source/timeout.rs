//! Admits the checked timeout operands against the same original task Source.

use super::*;
use crate::task::{GenerationId, NeedProducerInstance, TaskRequest, TaskSpec};
use crate::value::RuntimeValue;

impl RuntimeTaskSourceRef<'_> {
    pub(crate) fn timeout_task_spec(
        &self,
        program: &RuntimeTaskSourceProgram,
        generation: GenerationId,
        source: &RuntimeValue,
        duration: &RuntimeValue,
        binding: Option<&RuntimeFunctionEffectInstantiation>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<TaskSpec, RuntimeTaskProducerSourceError> {
        self.admit_invocation_binding(program, binding, admission)?;
        let Some(RuntimeBodyTaskSource::Timeout(target)) = self.request_endpoint().task_source()
        else {
            return Err(RuntimeTaskProducerSourceError::RequestKind);
        };
        let (RuntimeValue::NeedHandle(handle), RuntimeValue::Duration(limit)) = (source, duration)
        else {
            return Err(RuntimeTaskProducerSourceError::ArgumentRole { index: 0 });
        };
        let types = program.original().type_table();
        for (role, operand) in target.operands() {
            let value = match role {
                crate::plan::RuntimeNeedTimeoutOperand::Source => source,
                crate::plan::RuntimeNeedTimeoutOperand::Limit => duration,
            };
            let ty = types
                .get(operand.ty())
                .ok_or(RuntimeTaskProducerSourceError::OriginalProgram)?;
            admission.validate_owned_typed_borrowed_in_invocation(
                value.borrowed_value(),
                ty.semantic_identity(),
                binding,
            )?;
        }
        let definition = target.producer();
        admission.validate_metadata_string(&definition.debug_label)?;
        admission.validate_metadata(&definition.cancel_scope)?;
        let task_source = RuntimeTaskSource::from_borrowed(
            self,
            program,
            admission
                .program_owner()
                .ok_or(RuntimeTaskProducerSourceError::OriginalProgram)?,
        )
        .ok_or(RuntimeTaskProducerSourceError::OriginalProgram)?;
        let arguments =
            super::super::timeout::RuntimeTimeoutNeed::arguments(handle.correlation(), *limit);
        let checked = NeedProducerSpec {
            family: task_source.task_plan().definition().family(),
            contract: definition.contract,
            plan: task_source,
            producer_site: definition.producer_site,
            handle_type: definition.handle_type,
            arguments,
            binding: binding.cloned(),
        };
        let spec = TaskSpec {
            generation,
            producer: NeedProducerInstance::try_from(&checked)?,
            class: definition.class.clone(),
            priority: definition.priority,
            cancel_scope: definition.cancel_scope.clone(),
            policy: definition.policy,
            outcome: definition.outcome(),
            request: TaskRequest::Program(checked.source().clone()),
            debug_label: definition.debug_label.clone(),
        };
        spec.validate_outcome()?;
        Ok(spec)
    }
}
