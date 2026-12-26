use super::{
    RuntimeExternalCallBackend, RuntimeExternalCallContext, RuntimeFloatBatch, RuntimeI32Args,
    RuntimeI64Args, RuntimeMathCallBackend, RuntimePureCallBackend, RuntimePureFunctionRef,
    RuntimePureRepeatedI64Batch, RuntimePureScalarInteger, VmRuntimePureCallBackend,
};
use crate::pattern::RuntimeSemanticTypeId;
use crate::plan::RuntimePureOutputType;
use crate::step::RuntimePureCallStats;
use crate::task::RuntimeProgramOwner;
use crate::value::{
    RuntimeCallTarget, RuntimeEvalError, RuntimeExactInteger, RuntimeValue, runtime_value_label,
};
use arcweft_interaction_model::dialogue::{
    CharacterDialogueOperation, CharacterDialoguePatchField,
};

impl<E: RuntimeExternalCallBackend> RuntimePureCallBackend for VmRuntimePureCallBackend<E> {
    fn record_interpreted_function_call(&mut self, _: RuntimePureFunctionRef<'_>) {
        self.stats.pure_calls = self.stats.pure_calls.saturating_add(1);
        self.stats.vm_calls = self.stats.vm_calls.saturating_add(1);
    }

    fn record_awbc_pure_program_call(&mut self) {
        self.stats.awbc_pure_program_calls = self.stats.awbc_pure_program_calls.saturating_add(1);
    }

    fn call_i8_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[i8],
    ) -> Result<Option<i8>, RuntimeEvalError> {
        self.call_exact_int_slice(helper, args)
    }

    fn call_i8_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i8],
        arity: usize,
        out: &mut [i8],
    ) -> Result<(), RuntimeEvalError> {
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_i8_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i8],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_i16_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[i16],
    ) -> Result<Option<i16>, RuntimeEvalError> {
        self.call_exact_int_slice(helper, args)
    }

    fn call_i16_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i16],
        arity: usize,
        out: &mut [i16],
    ) -> Result<(), RuntimeEvalError> {
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_i16_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i16],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_i128_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i128],
        arity: usize,
        out: &mut [i128],
    ) -> Result<(), RuntimeEvalError> {
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_i128_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i128],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_i32(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: RuntimeI32Args,
    ) -> Result<Option<i32>, RuntimeEvalError> {
        if helper.body.is_executable() {
            return Ok(None);
        }
        helper.validate_numeric_call(RuntimePureOutputType::I32, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.vm_calls += 1;
        self.stats.arg_stack_packs += 1;
        self.stats.arg_bytes_copied += args.len() * std::mem::size_of::<i32>();
        let value = self
            .scratch
            .evaluate_i32_args(helper.plan(), helper.id(), args)?;
        runtime_value_into_i32_result(helper, value).map(Some)
    }

    fn call_i32_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[i32],
    ) -> Result<Option<i32>, RuntimeEvalError> {
        if helper.body.is_executable() {
            return Ok(None);
        }
        helper.validate_numeric_call(RuntimePureOutputType::I32, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.vm_calls += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
        let value = self
            .scratch
            .evaluate_i32_slice(helper.plan(), helper.id(), args)?;
        runtime_value_into_i32_result(helper, value).map(Some)
    }

    fn call_i32_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i32],
        arity: usize,
        out: &mut [i32],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::I32,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        self.stats.batch_calls += 1;
        self.stats.batch_items += out.len();
        self.stats.flat_batch_calls += 1;
        self.stats.flat_batch_items += out.len();
        self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.pure_calls += out.len();
        self.stats.vm_calls += out.len();
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.result_bytes_copied += std::mem::size_of_val(out);
        if arity == 0 {
            return out.iter_mut().try_for_each(|slot| {
                let value = self
                    .scratch
                    .evaluate_i32_slice(helper.plan(), helper.id(), &[])?;
                *slot = runtime_value_into_i32_result(helper, value)?;
                Ok(())
            });
        }
        flat_inputs
            .chunks_exact(arity)
            .zip(out.iter_mut())
            .try_for_each(|(row, slot)| {
                let value = self
                    .scratch
                    .evaluate_i32_slice(helper.plan(), helper.id(), row)?;
                *slot = runtime_value_into_i32_result(helper, value)?;
                Ok(())
            })
    }

    fn call_i32_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i32],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::I32,
            flat_inputs.len(),
            arity,
            rows,
        )?;
        self.stats.batch_calls += 1;
        self.stats.batch_items += rows;
        self.stats.flat_batch_calls += 1;
        self.stats.flat_batch_items += rows;
        self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.pure_calls += rows;
        self.stats.vm_calls += rows;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        let mut sum = 0_i64;
        if arity == 0 {
            for _ in 0..rows {
                let value = self
                    .scratch
                    .evaluate_i32_slice(helper.plan(), helper.id(), &[])?;
                sum = sum.wrapping_add(i64::from(runtime_value_into_i32_result(helper, value)?));
            }
            return Ok(sum);
        }
        for row in flat_inputs.chunks_exact(arity) {
            let value = self
                .scratch
                .evaluate_i32_slice(helper.plan(), helper.id(), row)?;
            sum = sum.wrapping_add(i64::from(runtime_value_into_i32_result(helper, value)?));
        }
        Ok(sum)
    }

    fn call_u32_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[u32],
    ) -> Result<Option<u32>, RuntimeEvalError> {
        self.call_exact_int_slice(helper, args)
    }

    fn call_u8_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[u8],
    ) -> Result<Option<u8>, RuntimeEvalError> {
        self.call_exact_int_slice(helper, args)
    }

    fn call_u8_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u8],
        arity: usize,
        out: &mut [u8],
    ) -> Result<(), RuntimeEvalError> {
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_u8_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u8],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_u16_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[u16],
    ) -> Result<Option<u16>, RuntimeEvalError> {
        self.call_exact_int_slice(helper, args)
    }

    fn call_u16_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u16],
        arity: usize,
        out: &mut [u16],
    ) -> Result<(), RuntimeEvalError> {
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_u16_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u16],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_u128_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u128],
        arity: usize,
        out: &mut [u128],
    ) -> Result<(), RuntimeEvalError> {
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_u128_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u128],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_u32_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u32],
        arity: usize,
        out: &mut [u32],
    ) -> Result<(), RuntimeEvalError> {
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_u32_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u32],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_u64_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[u64],
    ) -> Result<Option<u64>, RuntimeEvalError> {
        self.call_exact_int_slice(helper, args)
    }

    fn call_u64_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u64],
        arity: usize,
        out: &mut [u64],
    ) -> Result<(), RuntimeEvalError> {
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_u64_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u64],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_exact_int_slice<T: RuntimePureScalarInteger>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[T],
    ) -> Result<Option<T>, RuntimeEvalError> {
        if helper.body.is_executable() {
            return Ok(None);
        }
        helper.validate_numeric_call(T::OUTPUT_TYPE, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.vm_calls += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
        let value = self
            .scratch
            .evaluate_exact_int_slice::<T>(helper.plan(), helper.id(), args)?;
        T::try_from_runtime_value(helper.name, value).map(Some)
    }

    fn call_exact_int_flat_batch<T: RuntimePureScalarInteger>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[T],
        arity: usize,
        out: &mut [T],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(T::OUTPUT_TYPE, flat_inputs.len(), arity, out.len())?;
        self.stats.batch_calls += 1;
        self.stats.batch_items += out.len();
        self.stats.flat_batch_calls += 1;
        self.stats.flat_batch_items += out.len();
        self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.pure_calls += out.len();
        self.stats.vm_calls += out.len();
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.result_bytes_copied += std::mem::size_of_val(out);
        if arity == 0 {
            return out.iter_mut().try_for_each(|slot| {
                let value =
                    self.scratch
                        .evaluate_exact_int_slice::<T>(helper.plan(), helper.id(), &[])?;
                *slot = T::try_from_runtime_value(helper.name, value)?;
                Ok(())
            });
        }
        flat_inputs
            .chunks_exact(arity)
            .zip(out.iter_mut())
            .try_for_each(|(row, slot)| {
                let value =
                    self.scratch
                        .evaluate_exact_int_slice::<T>(helper.plan(), helper.id(), row)?;
                *slot = T::try_from_runtime_value(helper.name, value)?;
                Ok(())
            })
    }

    fn call_exact_int_flat_batch_sum<T: RuntimePureScalarInteger>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[T],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(T::OUTPUT_TYPE, flat_inputs.len(), arity, rows)?;
        self.stats.batch_calls += 1;
        self.stats.batch_items += rows;
        self.stats.flat_batch_calls += 1;
        self.stats.flat_batch_items += rows;
        self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.pure_calls += rows;
        self.stats.vm_calls += rows;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        let mut sum = 0_i64;
        if arity == 0 {
            for _ in 0..rows {
                let value =
                    self.scratch
                        .evaluate_exact_int_slice::<T>(helper.plan(), helper.id(), &[])?;
                sum = sum
                    .wrapping_add(T::try_from_runtime_value(helper.name, value)?.try_sum_as_i64()?);
            }
            return Ok(sum);
        }
        for row in flat_inputs.chunks_exact(arity) {
            let value =
                self.scratch
                    .evaluate_exact_int_slice::<T>(helper.plan(), helper.id(), row)?;
            sum =
                sum.wrapping_add(T::try_from_runtime_value(helper.name, value)?.try_sum_as_i64()?);
        }
        Ok(sum)
    }

    fn call_i64(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: RuntimeI64Args,
    ) -> Result<Option<i64>, RuntimeEvalError> {
        if helper.body.is_executable() {
            return Ok(None);
        }
        helper.validate_numeric_call(RuntimePureOutputType::I64, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.vm_calls += 1;
        self.stats.arg_stack_packs += 1;
        self.stats.arg_bytes_copied += args.len() * std::mem::size_of::<i64>();
        let value = self
            .scratch
            .evaluate_i64_args(helper.plan(), helper.id(), args)?;
        match value {
            RuntimeValue::Int(value) => value.exact_i64().map(Some).ok_or_else(|| {
                RuntimeEvalError::ExpectedInt(runtime_value_label(&RuntimeValue::Int(value)))
            }),
            value => Err(RuntimeEvalError::ExpectedInt(runtime_value_label(&value))),
        }
    }

    fn call_i64_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[i64],
    ) -> Result<Option<i64>, RuntimeEvalError> {
        if helper.body.is_executable() {
            return Ok(None);
        }
        helper.validate_numeric_call(RuntimePureOutputType::I64, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.vm_calls += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
        let value = self
            .scratch
            .evaluate_i64_slice(helper.plan(), helper.id(), args)?;
        match value {
            RuntimeValue::Int(value) => value.exact_i64().map(Some).ok_or_else(|| {
                RuntimeEvalError::ExpectedInt(runtime_value_label(&RuntimeValue::Int(value)))
            }),
            value => Err(RuntimeEvalError::ExpectedInt(runtime_value_label(&value))),
        }
    }

    fn call_i64_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        rows: &[RuntimeI64Args],
        out: &mut [i64],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_i64_rows(rows, out.len())?;
        self.stats.batch_calls += 1;
        self.stats.batch_items += rows.len();
        self.stats.pure_calls += rows.len();
        self.stats.vm_calls += rows.len();
        self.stats.arg_stack_packs += rows.len();
        self.stats.arg_bytes_copied += rows
            .iter()
            .map(|row| row.len() * std::mem::size_of::<i64>())
            .sum::<usize>();
        self.stats.result_bytes_copied += std::mem::size_of_val(out);
        rows.iter().zip(out.iter_mut()).try_for_each(|(row, slot)| {
            let value = self
                .scratch
                .evaluate_i64_args(helper.plan(), helper.id(), *row)?;
            match value {
                RuntimeValue::Int(value) => {
                    *slot = value.exact_i64().ok_or_else(|| {
                        RuntimeEvalError::ExpectedInt(runtime_value_label(&RuntimeValue::Int(
                            value,
                        )))
                    })?;
                    Ok(())
                }
                value => Err(RuntimeEvalError::ExpectedInt(runtime_value_label(&value))),
            }
        })
    }

    fn call_i64_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i64],
        arity: usize,
        out: &mut [i64],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::I64,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        self.stats.batch_calls += 1;
        self.stats.batch_items += out.len();
        self.stats.flat_batch_calls += 1;
        self.stats.flat_batch_items += out.len();
        self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.pure_calls += out.len();
        self.stats.vm_calls += out.len();
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.result_bytes_copied += std::mem::size_of_val(out);
        if arity == 0 {
            return out.iter_mut().try_for_each(|slot| {
                let value = self
                    .scratch
                    .evaluate_i64_slice(helper.plan(), helper.id(), &[])?;
                match value {
                    RuntimeValue::Int(value) => {
                        *slot = value.exact_i64().ok_or_else(|| {
                            RuntimeEvalError::ExpectedInt(runtime_value_label(&RuntimeValue::Int(
                                value,
                            )))
                        })?;
                        Ok(())
                    }
                    value => Err(RuntimeEvalError::ExpectedInt(runtime_value_label(&value))),
                }
            });
        }
        flat_inputs
            .chunks_exact(arity)
            .zip(out.iter_mut())
            .try_for_each(|(row, slot)| {
                let value = self
                    .scratch
                    .evaluate_i64_slice(helper.plan(), helper.id(), row)?;
                match value {
                    RuntimeValue::Int(value) => {
                        *slot = value.exact_i64().ok_or_else(|| {
                            RuntimeEvalError::ExpectedInt(runtime_value_label(&RuntimeValue::Int(
                                value,
                            )))
                        })?;
                        Ok(())
                    }
                    value => Err(RuntimeEvalError::ExpectedInt(runtime_value_label(&value))),
                }
            })
    }

    fn call_i64_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i64],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::I64,
            flat_inputs.len(),
            arity,
            rows,
        )?;
        self.stats.batch_calls += 1;
        self.stats.batch_items += rows;
        self.stats.flat_batch_calls += 1;
        self.stats.flat_batch_items += rows;
        self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.pure_calls += rows;
        self.stats.vm_calls += rows;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        let mut sum = 0i64;
        if arity == 0 {
            for _ in 0..rows {
                match self
                    .scratch
                    .evaluate_i64_slice(helper.plan(), helper.id(), &[])?
                {
                    RuntimeValue::Int(value) => {
                        sum = sum.wrapping_add(value.exact_i64().ok_or_else(|| {
                            RuntimeEvalError::ExpectedInt(runtime_value_label(&RuntimeValue::Int(
                                value,
                            )))
                        })?);
                    }
                    value => {
                        return Err(RuntimeEvalError::ExpectedInt(runtime_value_label(&value)));
                    }
                }
            }
            return Ok(sum);
        }
        for row in flat_inputs.chunks_exact(arity) {
            match self
                .scratch
                .evaluate_i64_slice(helper.plan(), helper.id(), row)?
            {
                RuntimeValue::Int(value) => {
                    sum = sum.wrapping_add(value.exact_i64().ok_or_else(|| {
                        RuntimeEvalError::ExpectedInt(runtime_value_label(&RuntimeValue::Int(
                            value,
                        )))
                    })?);
                }
                value => return Err(RuntimeEvalError::ExpectedInt(runtime_value_label(&value))),
            }
        }
        Ok(sum)
    }

    fn call_i64_repeated_flat_batch_sum(
        &mut self,
        batch: RuntimePureRepeatedI64Batch<'_, '_>,
    ) -> Result<i64, RuntimeEvalError> {
        if batch.rows() == 0 {
            return Ok(0);
        }
        self.stats.batch_calls += 1;
        self.stats.batch_items += batch.rows();
        self.stats.flat_batch_calls += 1;
        self.stats.flat_batch_items += batch.rows();
        self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(batch.row());
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(batch.row());
        let mut sum = 0_i64;
        for _ in 0..batch.rows() {
            self.stats.pure_calls += 1;
            self.stats.vm_calls += 1;
            sum = sum.wrapping_add(batch.evaluate_vm_row(&mut self.scratch)?);
        }
        Ok(sum)
    }

    fn call_float_slice<T: crate::pure::RuntimePureFloat>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[T],
    ) -> Result<Option<T>, RuntimeEvalError> {
        if helper.body.is_executable() {
            return Ok(None);
        }
        helper.validate_numeric_call(T::OUTPUT, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.vm_calls += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
        self.scratch.evaluate_float_slice(helper, args).map(Some)
    }

    fn call_float_flat_batch<T: crate::pure::RuntimePureFloat>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[T],
        arity: usize,
        out: &mut [T],
    ) -> Result<(), RuntimeEvalError> {
        let bytes = std::mem::size_of_val(out);
        let rows = out.len();
        let batch = RuntimeFloatBatch::new(helper, flat_inputs, arity, out)?;
        self.stats.batch_calls += 1;
        self.stats.batch_items += rows;
        self.stats.flat_batch_calls += 1;
        self.stats.flat_batch_items += rows;
        self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.pure_calls += rows;
        self.stats.vm_calls += rows;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
        self.stats.result_bytes_copied += bytes;
        batch.evaluate(|args| self.scratch.evaluate_float_slice(helper, args))
    }

    fn call_values(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: Vec<RuntimeValue>,
    ) -> Result<RuntimeValue, RuntimeEvalError> {
        if args.len() != helper.inputs.len() {
            return Err(RuntimeEvalError::TooManyPureArgs {
                helper: helper.name.to_owned(),
                max: helper.inputs.len(),
                found: args.len(),
            });
        }
        self.stats.pure_calls += 1;
        self.stats.vm_calls += 1;
        self.stats.fallbacks += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args.as_slice());
        self.scratch.evaluate_values_with_external(
            helper.plan(),
            helper.id(),
            args,
            &mut self.external,
        )
    }

    fn stats(&self) -> RuntimePureCallStats {
        self.stats
    }
}

impl<E> RuntimeMathCallBackend for VmRuntimePureCallBackend<E> {
    fn record_scalar_math(&mut self, _: usize, _: usize) {
        self.stats.math_calls += 1;
    }
}

impl<E: RuntimeExternalCallBackend> RuntimeExternalCallBackend for VmRuntimePureCallBackend<E> {
    fn call_external(
        &mut self,
        context: &RuntimeExternalCallContext,
        callee: &RuntimeCallTarget,
        args: &[RuntimeValue],
    ) -> Option<Result<RuntimeValue, RuntimeEvalError>> {
        self.external.call_external(context, callee, args)
    }

    fn produce_character_dialogue(
        &mut self,
        owner: &RuntimeProgramOwner,
        operation: CharacterDialogueOperation,
        target: RuntimeValue,
        fields: &[CharacterDialoguePatchField<RuntimeValue>],
        result_type: RuntimeSemanticTypeId,
    ) -> Result<RuntimeValue, RuntimeEvalError> {
        self.external
            .produce_character_dialogue(owner, operation, target, fields, result_type)
    }

    fn resolve_dialogue_voice(
        &mut self,
        owner: &RuntimeProgramOwner,
        application: &crate::plan::RuntimeDialogueContentApplicationKey,
        target: &crate::value::RuntimeOpaqueValue,
    ) -> Result<Option<crate::presentation::RuntimeVoiceStartTicket>, RuntimeEvalError> {
        self.external
            .resolve_dialogue_voice(owner, application, target)
    }
}

fn runtime_value_into_i32_result(
    helper: RuntimePureFunctionRef<'_>,
    value: RuntimeValue,
) -> Result<i32, RuntimeEvalError> {
    i32::try_from_runtime_value(helper.name, value)
}
