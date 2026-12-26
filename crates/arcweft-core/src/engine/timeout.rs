//! Structured construction of a derived Need at its genuine typed Source.

use super::thread::ProgramTaskPreparationError;
use super::{Engine, code_cursor::NativeSourceOperation};
use crate::entry::RuntimeSchemaLimits;
use crate::plan::task_source::RuntimeTaskSourceProgram;
use crate::plan::{FlowOp, RuntimeNeedTimeoutOperandOrder, RuntimeTaskPlanSealLimits};
use crate::pure::RuntimeCallBackend;
use crate::step::RuntimeStepOutput;
use crate::task::RuntimeNeedHandle;
use crate::value::{RuntimeRetainedValueAdmission, RuntimeValue};
use std::sync::Arc;

impl Engine {
    pub(crate) fn cancel_need_timeouts(
        &mut self,
        target: &crate::task::RuntimeTaskCancelTarget,
    ) -> crate::task::RuntimeTaskCancelOutcome {
        self.need_producers.cancel_timeouts(target)
    }

    pub(super) fn start_need_timeout(
        &mut self,
        operation: &NativeSourceOperation,
        next_op_index: Option<usize>,
        output: &mut RuntimeStepOutput,
        pure_backend: &mut impl RuntimeCallBackend,
    ) {
        if self.task_request_quota_remaining == 0 {
            self.fail_task_request_quota(
                "timeout construction exceeds the remaining task quota",
                output,
            );
            return;
        }
        let result = self.construct_need_timeout(operation, pure_backend);
        if let Err(error) = result {
            self.fail_eval(error, output);
            return;
        }
        self.task_request_quota_remaining -= 1;
        self.advance_if_needed(next_op_index);
    }

    fn construct_need_timeout(
        &mut self,
        operation: &NativeSourceOperation,
        pure_backend: &mut impl RuntimeCallBackend,
    ) -> Result<(), ProgramTaskPreparationError> {
        self.need_producers.preflight_timeout_launch()?;
        let plan = Arc::clone(&self.plan);
        let Some(FlowOp::NeedTimeout { binding, target }) = operation.operation(&plan) else {
            return Err(ProgramTaskPreparationError::TimeoutSource);
        };
        let program = RuntimeTaskSourceProgram::native(Arc::clone(&plan));
        let mut admission = RuntimeRetainedValueAdmission::for_program(
            program.program_owner(),
            RuntimeSchemaLimits::engine_default(),
        );
        let limits = RuntimeTaskPlanSealLimits::default();
        let mut meter = admission.task_source_meter(limits)?;
        let source = program
            .original()
            .task_source(&target.producer().plan, limits, &mut meter)?;
        let [(_, first), (_, second)] = target.operands();
        let first = self.evaluate_expr_with_backend(first, pure_backend)?;
        let second = self.evaluate_expr_with_backend(second, pure_backend)?;
        let (input, duration) = match target.order() {
            RuntimeNeedTimeoutOperandOrder::SourceThenAfter => (first, second),
            RuntimeNeedTimeoutOperandOrder::AfterThenSource => (second, first),
        };
        let spec = source.timeout_task_spec(
            &program,
            self.generation,
            &input,
            &duration,
            self.fiber.frame.env.function_instantiation(),
            &mut admission,
        )?;
        let (RuntimeValue::NeedHandle(source), RuntimeValue::Duration(limit)) = (input, duration)
        else {
            unreachable!("the original timeout operand admission proved both roles");
        };
        let bindings = self
            .need_producers
            .ensure_timeout_with_binding::<_, ProgramTaskPreparationError>(
                spec,
                &source,
                limit,
                |receipt| {
                    let handle = RuntimeNeedHandle::try_from(receipt.clone())?;
                    crate::pattern::match_runtime_pattern_owned(
                        &plan,
                        binding,
                        RuntimeValue::NeedHandle(handle),
                        self.fiber.frame.env.function_instantiation(),
                    )?
                    .ok_or(ProgramTaskPreparationError::BindingMismatch)
                },
            )?;
        self.fiber.frame.env.bind_all(bindings);
        Ok(())
    }
}
