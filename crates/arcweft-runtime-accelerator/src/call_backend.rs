use super::compile::{
    cache_entry, call_aot_exact_int_flat_batch, call_aot_exact_int_flat_batch_sum,
    call_vm_exact_int_flat_batch, call_vm_exact_int_flat_batch_sum, call_vm_i32_flat_batch,
    call_vm_i32_flat_batch_sum,
};
use super::external::infer_runtime_error;
use super::{
    DenseMatrixF32, DenseMatrixF64, DenseTensorF32, DenseTensorF64, RuntimeEvalError,
    RuntimeExactInteger, RuntimeI32Args, RuntimeI64Args, RuntimeMathCallBackend,
    RuntimePureAccelerator, RuntimePureBackendMode, RuntimePureCacheEntry, RuntimePureCallBackend,
    RuntimePureCallStats, RuntimePureFloat, RuntimePureFunctionRef, RuntimePureOutputType,
    RuntimePureRepeatedI64Batch, RuntimePureScalarInteger, RuntimeValue,
    call_jit_exact_int_flat_batch, call_jit_exact_int_flat_batch_sum, call_jit_exact_int_slice,
    inference,
};
use arcweft_core::math::{FloatFormat, MathCallableId};
use arcweft_core::{
    pure::{RuntimeFloatBatch, RuntimeFloatBuffers},
    value::RuntimeFloatSlice,
};

impl RuntimePureAccelerator {
    /// Only a compiled scalar capability on this same retained Arc may replace
    /// an executable Engine frame. Wide integer entries provide this capability
    /// through their pointer-based one-row call. VM/foreign slots decline so the
    /// caller retains its normal operation budget, return and cleanup owner.
    fn admits_executable_scalar(&self, function: RuntimePureFunctionRef<'_>) -> bool {
        if !function.body.is_executable() {
            return true;
        }
        match cache_entry(&self.cache, function) {
            Some(
                RuntimePureCacheEntry::Jit(_)
                | RuntimePureCacheEntry::JitI8(_)
                | RuntimePureCacheEntry::JitI16(_)
                | RuntimePureCacheEntry::JitI128Batch(_)
                | RuntimePureCacheEntry::JitI32(_)
                | RuntimePureCacheEntry::JitISize(_)
                | RuntimePureCacheEntry::JitU8(_)
                | RuntimePureCacheEntry::JitU16(_)
                | RuntimePureCacheEntry::JitU32(_)
                | RuntimePureCacheEntry::JitU64(_)
                | RuntimePureCacheEntry::JitU128Batch(_)
                | RuntimePureCacheEntry::JitUSize(_)
                | RuntimePureCacheEntry::JitF32(_)
                | RuntimePureCacheEntry::JitF64(_)
                | RuntimePureCacheEntry::Aot(_)
                | RuntimePureCacheEntry::AutoAot { .. },
            ) => true,
            Some(RuntimePureCacheEntry::Vm) | None => false,
        }
    }
}

impl RuntimePureCallBackend for RuntimePureAccelerator {
    fn prepare_total_numeric_batch(
        &mut self,
        function: RuntimePureFunctionRef<'_>,
        rows: usize,
    ) -> Option<()> {
        if !self.cache.owns_function(function) || !function.supports_total_numeric_completion() {
            return None;
        }
        super::helper_native_kind(function)?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(function, rows);
        }
        match cache_entry(&self.cache, function)? {
            RuntimePureCacheEntry::Vm => None,
            RuntimePureCacheEntry::Jit(_)
            | RuntimePureCacheEntry::JitI8(_)
            | RuntimePureCacheEntry::JitI16(_)
            | RuntimePureCacheEntry::JitI128Batch(_)
            | RuntimePureCacheEntry::JitI32(_)
            | RuntimePureCacheEntry::JitISize(_)
            | RuntimePureCacheEntry::JitU8(_)
            | RuntimePureCacheEntry::JitU16(_)
            | RuntimePureCacheEntry::JitU32(_)
            | RuntimePureCacheEntry::JitU64(_)
            | RuntimePureCacheEntry::JitU128Batch(_)
            | RuntimePureCacheEntry::JitUSize(_)
            | RuntimePureCacheEntry::JitF32(_)
            | RuntimePureCacheEntry::JitF64(_)
            | RuntimePureCacheEntry::Aot(_)
            | RuntimePureCacheEntry::AutoAot { .. } => Some(()),
        }
    }
    fn record_interpreted_function_call(&mut self, _: RuntimePureFunctionRef<'_>) {
        self.stats.pure_calls = self.stats.pure_calls.saturating_add(1);
        self.stats.vm_calls = self.stats.vm_calls.saturating_add(1);
        if self.config.backend != RuntimePureBackendMode::Vm {
            self.stats.fallbacks = self.stats.fallbacks.saturating_add(1);
        }
    }

    fn record_awbc_pure_program_call(&mut self) {
        self.stats.awbc_pure_program_calls = self.stats.awbc_pure_program_calls.saturating_add(1);
    }

    fn call_i8_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[i8],
    ) -> Result<Option<i8>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        if let Some(RuntimePureCacheEntry::JitI8(compiled)) = cache_entry(&self.cache, helper) {
            helper.validate_numeric_call(RuntimePureOutputType::I8, args.len())?;
            self.stats.pure_calls += 1;
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += 1;
            return compiled
                .call(args)
                .map(Some)
                .map_err(|error| self.native_execution_error(error, helper.name, 1, 0));
        }
        self.call_exact_int_slice(helper, args)
    }

    fn call_i8_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i8],
        arity: usize,
        out: &mut [i8],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::I8,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        if let Some(RuntimePureCacheEntry::JitI8(compiled)) = cache_entry(&self.cache, helper) {
            self.stats.batch_calls += 1;
            self.stats.batch_items += out.len();
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += out.len();
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += out.len();
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.result_bytes_copied += std::mem::size_of_val(out);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += out.len();
            return compiled.call_flat_batch(flat_inputs, out).map_err(|error| {
                self.native_execution_error(
                    error,
                    helper.name,
                    out.len(),
                    std::mem::size_of_val(out),
                )
            });
        }
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_i8_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i8],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(RuntimePureOutputType::I8, flat_inputs.len(), arity, rows)?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        if let Some(RuntimePureCacheEntry::JitI8(compiled)) = cache_entry(&self.cache, helper) {
            self.stats.batch_calls += 1;
            self.stats.batch_items += rows;
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += rows;
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += rows;
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += rows;
            return compiled
                .call_flat_batch_sum(flat_inputs, rows)
                .map_err(|error| self.native_execution_error(error, helper.name, rows, 0));
        }
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_i16_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[i16],
    ) -> Result<Option<i16>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        if let Some(RuntimePureCacheEntry::JitI16(compiled)) = cache_entry(&self.cache, helper) {
            helper.validate_numeric_call(RuntimePureOutputType::I16, args.len())?;
            self.stats.pure_calls += 1;
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += 1;
            return compiled
                .call(args)
                .map(Some)
                .map_err(|error| self.native_execution_error(error, helper.name, 1, 0));
        }
        self.call_exact_int_slice(helper, args)
    }

    fn call_i16_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i16],
        arity: usize,
        out: &mut [i16],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::I16,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        if let Some(RuntimePureCacheEntry::JitI16(compiled)) = cache_entry(&self.cache, helper) {
            self.stats.batch_calls += 1;
            self.stats.batch_items += out.len();
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += out.len();
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += out.len();
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.result_bytes_copied += std::mem::size_of_val(out);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += out.len();
            return compiled.call_flat_batch(flat_inputs, out).map_err(|error| {
                self.native_execution_error(
                    error,
                    helper.name,
                    out.len(),
                    std::mem::size_of_val(out),
                )
            });
        }
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_i16_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i16],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::I16,
            flat_inputs.len(),
            arity,
            rows,
        )?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        if let Some(RuntimePureCacheEntry::JitI16(compiled)) = cache_entry(&self.cache, helper) {
            self.stats.batch_calls += 1;
            self.stats.batch_items += rows;
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += rows;
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += rows;
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += rows;
            return compiled
                .call_flat_batch_sum(flat_inputs, rows)
                .map_err(|error| self.native_execution_error(error, helper.name, rows, 0));
        }
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_i128_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i128],
        arity: usize,
        out: &mut [i128],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::I128,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        if let Some(RuntimePureCacheEntry::JitI128Batch(compiled)) =
            cache_entry(&self.cache, helper)
        {
            self.stats.batch_calls += 1;
            self.stats.batch_items += out.len();
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += out.len();
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += out.len();
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.result_bytes_copied += std::mem::size_of_val(out);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += out.len();
            return compiled.call_flat_batch(flat_inputs, out).map_err(|error| {
                self.native_execution_error(
                    error,
                    helper.name,
                    out.len(),
                    std::mem::size_of_val(out),
                )
            });
        }
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_i128_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i128],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::I128,
            flat_inputs.len(),
            arity,
            rows,
        )?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        if let Some(RuntimePureCacheEntry::JitI128Batch(compiled)) =
            cache_entry(&self.cache, helper)
        {
            self.stats.batch_calls += 1;
            self.stats.batch_items += rows;
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += rows;
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += rows;
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += rows;
            return compiled
                .call_flat_batch_sum(flat_inputs, rows)
                .map_err(|error| self.native_execution_error(error, helper.name, rows, 0));
        }
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_i32(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: RuntimeI32Args,
    ) -> Result<Option<i32>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        self.stats.arg_stack_packs += 1;
        self.stats.arg_bytes_copied += args.len() * std::mem::size_of::<i32>();
        self.call_i32_slice_with_accounting(helper, args.as_slice(), false)
    }

    fn call_i32_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[i32],
    ) -> Result<Option<i32>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        self.call_i32_slice_with_accounting(helper, args, true)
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
        self.record_flat_batch_stats(flat_inputs, out.len(), true);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitI32(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += out.len();
                compiled.call_flat_batch(flat_inputs, out).map_err(|error| {
                    self.native_execution_error(
                        error,
                        helper.name,
                        out.len(),
                        std::mem::size_of_val(out),
                    )
                })
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += out.len();
                call_aot_exact_int_flat_batch(
                    compiled,
                    flat_inputs,
                    arity,
                    out,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_i32_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_i32_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
        }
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
        self.record_flat_batch_stats(flat_inputs, rows, false);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitI32(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += rows;
                compiled
                    .call_flat_batch_sum(flat_inputs, rows)
                    .map_err(|error| self.native_execution_error(error, helper.name, rows, 0))
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += rows;
                call_aot_exact_int_flat_batch_sum(
                    compiled,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_i32_flat_batch_sum(helper, flat_inputs, arity, rows, &mut self.vm_scratch)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_i32_flat_batch_sum(helper, flat_inputs, arity, rows, &mut self.vm_scratch)
            }
        }
    }

    fn call_u32_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[u32],
    ) -> Result<Option<u32>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        helper.validate_numeric_call(RuntimePureOutputType::U32, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_scalar_call(helper);
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitU32(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += 1;
                compiled
                    .call(args)
                    .map(Some)
                    .map_err(|error| self.native_execution_error(error, helper.name, 1, 0))
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += 1;
                compiled
                    .call_exact_int_with_inputs_scratch(args, &mut self.aot_scalar_slots)
                    .map(|(value, _)| Some(value))
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                let value = self.vm_scratch.evaluate_exact_int_slice::<u32>(
                    helper.plan(),
                    helper.id(),
                    args,
                )?;
                u32::try_from_runtime_value(helper.name, value).map(Some)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                let value = self.vm_scratch.evaluate_exact_int_slice::<u32>(
                    helper.plan(),
                    helper.id(),
                    args,
                )?;
                u32::try_from_runtime_value(helper.name, value).map(Some)
            }
        }
    }

    fn call_u8_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[u8],
    ) -> Result<Option<u8>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        if let Some(RuntimePureCacheEntry::JitU8(compiled)) = cache_entry(&self.cache, helper) {
            helper.validate_numeric_call(RuntimePureOutputType::U8, args.len())?;
            self.stats.pure_calls += 1;
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += 1;
            return compiled
                .call(args)
                .map(Some)
                .map_err(|error| self.native_execution_error(error, helper.name, 1, 0));
        }
        self.call_exact_int_slice(helper, args)
    }

    fn call_u8_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u8],
        arity: usize,
        out: &mut [u8],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::U8,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        if let Some(RuntimePureCacheEntry::JitU8(compiled)) = cache_entry(&self.cache, helper) {
            self.stats.batch_calls += 1;
            self.stats.batch_items += out.len();
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += out.len();
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += out.len();
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.result_bytes_copied += std::mem::size_of_val(out);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += out.len();
            return compiled.call_flat_batch(flat_inputs, out).map_err(|error| {
                self.native_execution_error(
                    error,
                    helper.name,
                    out.len(),
                    std::mem::size_of_val(out),
                )
            });
        }
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_u8_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u8],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(RuntimePureOutputType::U8, flat_inputs.len(), arity, rows)?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        if let Some(RuntimePureCacheEntry::JitU8(compiled)) = cache_entry(&self.cache, helper) {
            self.stats.batch_calls += 1;
            self.stats.batch_items += rows;
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += rows;
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += rows;
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += rows;
            return compiled
                .call_flat_batch_sum(flat_inputs, rows)
                .map_err(|error| self.native_execution_error(error, helper.name, rows, 0));
        }
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_u16_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[u16],
    ) -> Result<Option<u16>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        if let Some(RuntimePureCacheEntry::JitU16(compiled)) = cache_entry(&self.cache, helper) {
            helper.validate_numeric_call(RuntimePureOutputType::U16, args.len())?;
            self.stats.pure_calls += 1;
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += 1;
            return compiled
                .call(args)
                .map(Some)
                .map_err(|error| self.native_execution_error(error, helper.name, 1, 0));
        }
        self.call_exact_int_slice(helper, args)
    }

    fn call_u16_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u16],
        arity: usize,
        out: &mut [u16],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::U16,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        if let Some(RuntimePureCacheEntry::JitU16(compiled)) = cache_entry(&self.cache, helper) {
            self.stats.batch_calls += 1;
            self.stats.batch_items += out.len();
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += out.len();
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += out.len();
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.result_bytes_copied += std::mem::size_of_val(out);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += out.len();
            return compiled.call_flat_batch(flat_inputs, out).map_err(|error| {
                self.native_execution_error(
                    error,
                    helper.name,
                    out.len(),
                    std::mem::size_of_val(out),
                )
            });
        }
        self.call_exact_int_flat_batch(helper, flat_inputs, arity, out)
    }

    fn call_u16_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u16],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::U16,
            flat_inputs.len(),
            arity,
            rows,
        )?;
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        if let Some(RuntimePureCacheEntry::JitU16(compiled)) = cache_entry(&self.cache, helper) {
            self.stats.batch_calls += 1;
            self.stats.batch_items += rows;
            self.stats.flat_batch_calls += 1;
            self.stats.flat_batch_items += rows;
            self.stats.flat_batch_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.stats.pure_calls += rows;
            self.stats.arg_bytes_borrowed += std::mem::size_of_val(flat_inputs);
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += rows;
            return compiled
                .call_flat_batch_sum(flat_inputs, rows)
                .map_err(|error| self.native_execution_error(error, helper.name, rows, 0));
        }
        self.call_exact_int_flat_batch_sum(helper, flat_inputs, arity, rows)
    }

    fn call_u32_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u32],
        arity: usize,
        out: &mut [u32],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::U32,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        self.record_flat_batch_stats(flat_inputs, out.len(), true);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitU32(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += out.len();
                compiled.call_flat_batch(flat_inputs, out).map_err(|error| {
                    self.native_execution_error(
                        error,
                        helper.name,
                        out.len(),
                        std::mem::size_of_val(out),
                    )
                })
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += out.len();
                call_aot_exact_int_flat_batch(
                    compiled,
                    flat_inputs,
                    arity,
                    out,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_exact_int_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_exact_int_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
        }
    }

    fn call_u32_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u32],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::U32,
            flat_inputs.len(),
            arity,
            rows,
        )?;
        self.record_flat_batch_stats(flat_inputs, rows, false);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitU32(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += rows;
                compiled
                    .call_flat_batch_sum(flat_inputs, rows)
                    .map_err(|error| self.native_execution_error(error, helper.name, rows, 0))
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += rows;
                call_aot_exact_int_flat_batch_sum(
                    compiled,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_exact_int_flat_batch_sum(
                    helper,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.vm_scratch,
                )
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_exact_int_flat_batch_sum(
                    helper,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.vm_scratch,
                )
            }
        }
    }

    fn call_u64_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[u64],
    ) -> Result<Option<u64>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        helper.validate_numeric_call(RuntimePureOutputType::U64, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_scalar_call(helper);
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitU64(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += 1;
                compiled
                    .call(args)
                    .map(Some)
                    .map_err(|error| self.native_execution_error(error, helper.name, 1, 0))
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += 1;
                compiled
                    .call_exact_int_with_inputs_scratch(args, &mut self.aot_scalar_slots)
                    .map(|(value, _)| Some(value))
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                let value = self.vm_scratch.evaluate_exact_int_slice::<u64>(
                    helper.plan(),
                    helper.id(),
                    args,
                )?;
                u64::try_from_runtime_value(helper.name, value).map(Some)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                let value = self.vm_scratch.evaluate_exact_int_slice::<u64>(
                    helper.plan(),
                    helper.id(),
                    args,
                )?;
                u64::try_from_runtime_value(helper.name, value).map(Some)
            }
        }
    }

    fn call_u64_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u64],
        arity: usize,
        out: &mut [u64],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::U64,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        self.record_flat_batch_stats(flat_inputs, out.len(), true);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitU64(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += out.len();
                compiled.call_flat_batch(flat_inputs, out).map_err(|error| {
                    self.native_execution_error(
                        error,
                        helper.name,
                        out.len(),
                        std::mem::size_of_val(out),
                    )
                })
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += out.len();
                call_aot_exact_int_flat_batch(
                    compiled,
                    flat_inputs,
                    arity,
                    out,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_exact_int_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_exact_int_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
        }
    }

    fn call_u64_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u64],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::U64,
            flat_inputs.len(),
            arity,
            rows,
        )?;
        self.record_flat_batch_stats(flat_inputs, rows, false);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitU64(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += rows;
                compiled
                    .call_flat_batch_sum(flat_inputs, rows)
                    .map_err(|error| self.native_execution_error(error, helper.name, rows, 0))
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += rows;
                call_aot_exact_int_flat_batch_sum(
                    compiled,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_exact_int_flat_batch_sum(
                    helper,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.vm_scratch,
                )
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_exact_int_flat_batch_sum(
                    helper,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.vm_scratch,
                )
            }
        }
    }

    fn call_u128_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u128],
        arity: usize,
        out: &mut [u128],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::U128,
            flat_inputs.len(),
            arity,
            out.len(),
        )?;
        self.record_flat_batch_stats(flat_inputs, out.len(), true);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitU128Batch(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += out.len();
                compiled.call_flat_batch(flat_inputs, out).map_err(|error| {
                    self.native_execution_error(
                        error,
                        helper.name,
                        out.len(),
                        std::mem::size_of_val(out),
                    )
                })
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += out.len();
                call_aot_exact_int_flat_batch(
                    compiled,
                    flat_inputs,
                    arity,
                    out,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_exact_int_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_exact_int_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
        }
    }

    fn call_u128_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[u128],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(
            RuntimePureOutputType::U128,
            flat_inputs.len(),
            arity,
            rows,
        )?;
        self.record_flat_batch_stats(flat_inputs, rows, false);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::JitU128Batch(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += rows;
                compiled
                    .call_flat_batch_sum(flat_inputs, rows)
                    .map_err(|error| self.native_execution_error(error, helper.name, rows, 0))
            }
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += rows;
                call_aot_exact_int_flat_batch_sum(
                    compiled,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_exact_int_flat_batch_sum(
                    helper,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.vm_scratch,
                )
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_exact_int_flat_batch_sum(
                    helper,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.vm_scratch,
                )
            }
        }
    }

    fn call_exact_int_flat_batch_sum<T: RuntimePureScalarInteger>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[T],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        helper.validate_numeric_batch(T::OUTPUT_TYPE, flat_inputs.len(), arity, rows)?;
        self.record_flat_batch_stats(flat_inputs, rows, false);
        if rows == 0 {
            return Ok(0);
        }
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        let entry = cache_entry(&self.cache, helper);
        if let Some(entry) = entry
            && let Some(result) = call_jit_exact_int_flat_batch_sum(entry, flat_inputs, rows)
        {
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += rows;
            return result
                .map_err(|error| self.native_execution_error(error, helper.name, rows, 0));
        }
        match entry {
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += rows;
                call_aot_exact_int_flat_batch_sum(
                    compiled,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_exact_int_flat_batch_sum(
                    helper,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.vm_scratch,
                )
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                call_vm_exact_int_flat_batch_sum(
                    helper,
                    flat_inputs,
                    arity,
                    rows,
                    &mut self.vm_scratch,
                )
            }
        }
    }

    fn call_exact_int_slice<T: RuntimePureScalarInteger>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[T],
    ) -> Result<Option<T>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        helper.validate_numeric_call(T::OUTPUT_TYPE, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_scalar_call(helper);
        }
        let entry = cache_entry(&self.cache, helper);
        if let Some(entry) = entry
            && let Some(result) = call_jit_exact_int_slice(entry, args)
        {
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += 1;
            return result
                .map_err(|error| self.native_execution_error(error, helper.name, 1, 0))
                .and_then(|value| T::try_from_runtime_value(helper.name, value).map(Some));
        }
        match entry {
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += 1;
                compiled
                    .call_exact_int_with_inputs_scratch(args, &mut self.aot_scalar_slots)
                    .map(|(value, _)| Some(value))
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                let value = self.vm_scratch.evaluate_exact_int_slice::<T>(
                    helper.plan(),
                    helper.id(),
                    args,
                )?;
                T::try_from_runtime_value(helper.name, value).map(Some)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                let value = self.vm_scratch.evaluate_exact_int_slice::<T>(
                    helper.plan(),
                    helper.id(),
                    args,
                )?;
                T::try_from_runtime_value(helper.name, value).map(Some)
            }
        }
    }

    fn call_exact_int_flat_batch<T: RuntimePureScalarInteger>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[T],
        arity: usize,
        out: &mut [T],
    ) -> Result<(), RuntimeEvalError> {
        helper.validate_numeric_batch(T::OUTPUT_TYPE, flat_inputs.len(), arity, out.len())?;
        self.record_flat_batch_stats(flat_inputs, out.len(), true);
        if out.is_empty() {
            return Ok(());
        }
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, out.len());
        }
        let entry = cache_entry(&self.cache, helper);
        if let Some(entry) = entry
            && let Some(result) = call_jit_exact_int_flat_batch(entry, flat_inputs, out)
        {
            self.compile_stats.cache_hits += 1;
            self.stats.jit_calls += out.len();
            return result.map_err(|error| {
                self.native_execution_error(
                    error,
                    helper.name,
                    out.len(),
                    std::mem::size_of_val(out),
                )
            });
        }
        match entry {
            Some(
                RuntimePureCacheEntry::Aot(compiled)
                | RuntimePureCacheEntry::AutoAot {
                    aot: compiled,
                    jit: None,
                    ..
                },
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += out.len();
                call_aot_exact_int_flat_batch(
                    compiled,
                    flat_inputs,
                    arity,
                    out,
                    &mut self.aot_scalar_slots,
                )
            }
            Some(_) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_exact_int_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += out.len();
                self.stats.fallbacks += out.len();
                call_vm_exact_int_flat_batch(helper, flat_inputs, arity, out, &mut self.vm_scratch)
            }
        }
    }

    fn call_i64(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: RuntimeI64Args,
    ) -> Result<Option<i64>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        helper.validate_numeric_call(RuntimePureOutputType::I64, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.arg_stack_packs += 1;
        self.stats.arg_bytes_copied += args.len() * std::mem::size_of::<i64>();
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_scalar_call(helper);
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::Jit(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += 1;
                compiled
                    .call_i64_args(args)
                    .map(Some)
                    .map_err(|error| self.native_execution_error(error, helper.name, 1, 0))
            }
            Some(RuntimePureCacheEntry::Aot(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += 1;
                compiled
                    .call_i64_with_inputs_scratch(args.as_slice(), &mut self.aot_i64_slots)
                    .map(|(value, _)| Some(value))
            }
            Some(RuntimePureCacheEntry::AutoAot { aot, jit, .. }) => {
                self.compile_stats.cache_hits += 1;
                if let Some(compiled) = jit {
                    self.stats.jit_calls += 1;
                    compiled
                        .call_i64_args(args)
                        .map(Some)
                        .map_err(|error| self.native_execution_error(error, helper.name, 1, 0))
                } else {
                    self.stats.aot_calls += 1;
                    aot.call_i64_with_inputs_scratch(args.as_slice(), &mut self.aot_i64_slots)
                        .map(|(value, _)| Some(value))
                }
            }
            Some(
                RuntimePureCacheEntry::JitI8(_)
                | RuntimePureCacheEntry::JitI16(_)
                | RuntimePureCacheEntry::JitI128Batch(_)
                | RuntimePureCacheEntry::JitI32(_)
                | RuntimePureCacheEntry::JitISize(_)
                | RuntimePureCacheEntry::JitU8(_)
                | RuntimePureCacheEntry::JitU16(_)
                | RuntimePureCacheEntry::JitU32(_)
                | RuntimePureCacheEntry::JitU64(_)
                | RuntimePureCacheEntry::JitU128Batch(_)
                | RuntimePureCacheEntry::JitUSize(_)
                | RuntimePureCacheEntry::JitF32(_)
                | RuntimePureCacheEntry::JitF64(_)
                | RuntimePureCacheEntry::Vm,
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                Self::call_vm_i64(helper, args, &mut self.vm_scratch).map(Some)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                Self::call_vm_i64(helper, args, &mut self.vm_scratch).map(Some)
            }
        }
    }

    fn call_i64_slice(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[i64],
    ) -> Result<Option<i64>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        helper.validate_numeric_call(RuntimePureOutputType::I64, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_scalar_call(helper);
        }
        match cache_entry(&self.cache, helper) {
            Some(RuntimePureCacheEntry::Jit(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.jit_calls += 1;
                compiled
                    .call(args)
                    .map(Some)
                    .map_err(|error| self.native_execution_error(error, helper.name, 1, 0))
            }
            Some(RuntimePureCacheEntry::Aot(compiled)) => {
                self.compile_stats.cache_hits += 1;
                self.stats.aot_calls += 1;
                compiled
                    .call_i64_with_inputs_scratch(args, &mut self.aot_i64_slots)
                    .map(|(value, _)| Some(value))
            }
            Some(RuntimePureCacheEntry::AutoAot { aot, jit, .. }) => {
                self.compile_stats.cache_hits += 1;
                if let Some(compiled) = jit {
                    self.stats.jit_calls += 1;
                    compiled
                        .call(args)
                        .map(Some)
                        .map_err(|error| self.native_execution_error(error, helper.name, 1, 0))
                } else {
                    self.stats.aot_calls += 1;
                    aot.call_i64_with_inputs_scratch(args, &mut self.aot_i64_slots)
                        .map(|(value, _)| Some(value))
                }
            }
            Some(
                RuntimePureCacheEntry::JitI8(_)
                | RuntimePureCacheEntry::JitI16(_)
                | RuntimePureCacheEntry::JitI128Batch(_)
                | RuntimePureCacheEntry::JitI32(_)
                | RuntimePureCacheEntry::JitISize(_)
                | RuntimePureCacheEntry::JitU8(_)
                | RuntimePureCacheEntry::JitU16(_)
                | RuntimePureCacheEntry::JitU32(_)
                | RuntimePureCacheEntry::JitU64(_)
                | RuntimePureCacheEntry::JitU128Batch(_)
                | RuntimePureCacheEntry::JitUSize(_)
                | RuntimePureCacheEntry::JitF32(_)
                | RuntimePureCacheEntry::JitF64(_)
                | RuntimePureCacheEntry::Vm,
            ) => {
                self.compile_stats.cache_hits += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                Self::call_vm_i64_slice(helper, args, &mut self.vm_scratch).map(Some)
            }
            None => {
                self.compile_stats.cache_misses += 1;
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                Self::call_vm_i64_slice(helper, args, &mut self.vm_scratch).map(Some)
            }
        }
    }

    fn call_i64_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        rows: &[RuntimeI64Args],
        out: &mut [i64],
    ) -> Result<(), RuntimeEvalError> {
        Self::call_i64_batch(self, helper, rows, out)
    }

    fn call_i64_flat_batch(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i64],
        arity: usize,
        out: &mut [i64],
    ) -> Result<(), RuntimeEvalError> {
        Self::call_i64_flat_batch(self, helper, flat_inputs, arity, out)
    }

    fn call_i64_flat_batch_sum(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[i64],
        arity: usize,
        rows: usize,
    ) -> Result<i64, RuntimeEvalError> {
        Self::call_i64_flat_batch_sum(self, helper, flat_inputs, arity, rows)
    }

    fn call_i64_repeated_flat_batch_sum(
        &mut self,
        batch: RuntimePureRepeatedI64Batch<'_, '_>,
    ) -> Result<i64, RuntimeEvalError> {
        Self::call_i64_repeated_flat_batch_sum(self, batch)
    }

    fn call_float_slice<T: RuntimePureFloat>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: &[T],
    ) -> Result<Option<T>, RuntimeEvalError> {
        if !self.admits_executable_scalar(helper) {
            return Ok(None);
        }
        helper.validate_numeric_call(T::OUTPUT, args.len())?;
        self.stats.pure_calls += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_scalar_call(helper);
        }
        let entry = cache_entry(&self.cache, helper);
        if entry.is_some() {
            self.compile_stats.cache_hits += 1;
        } else {
            self.compile_stats.cache_misses += 1;
        }
        let result = match (entry, T::slice(args)) {
            (Some(RuntimePureCacheEntry::JitF32(compiled)), RuntimeFloatSlice::F32(values)) => {
                compiled.call(values).map(RuntimeValue::F32)
            }
            (Some(RuntimePureCacheEntry::JitF64(compiled)), RuntimeFloatSlice::F64(values)) => {
                compiled.call(values).map(RuntimeValue::F64)
            }
            (
                Some(
                    RuntimePureCacheEntry::Aot(compiled)
                    | RuntimePureCacheEntry::AutoAot {
                        aot: compiled,
                        jit: None,
                        ..
                    },
                ),
                _,
            ) => {
                self.stats.aot_calls += 1;
                return compiled
                    .call_float_with_inputs_scratch(args, &mut self.aot_scalar_slots)
                    .map(|(value, _)| Some(value));
            }
            _ => {
                self.stats.vm_calls += 1;
                self.stats.fallbacks += 1;
                return self.vm_scratch.evaluate_float_slice(helper, args).map(Some);
            }
        };
        self.stats.jit_calls += 1;
        let value =
            result.map_err(|error| self.native_execution_error(error, helper.name, 1, 0))?;
        T::from_value(helper.name, value).map(Some)
    }

    fn call_float_flat_batch<T: RuntimePureFloat>(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        flat_inputs: &[T],
        arity: usize,
        out: &mut [T],
    ) -> Result<(), RuntimeEvalError> {
        let rows = out.len();
        let bytes = std::mem::size_of_val(out);
        let mut batch = RuntimeFloatBatch::new(helper, flat_inputs, arity, out)?;
        self.record_flat_batch_stats(flat_inputs, rows, true);
        if self.config.backend == RuntimePureBackendMode::Auto {
            self.promote_auto_jit_for_flat_batch(helper, rows);
        }
        let entry = cache_entry(&self.cache, helper);
        if entry.is_some() {
            self.compile_stats.cache_hits += 1;
        } else {
            self.compile_stats.cache_misses += 1;
        }
        let result = match (entry, batch.buffers()) {
            (
                Some(RuntimePureCacheEntry::JitF32(compiled)),
                RuntimeFloatBuffers::F32(values, output),
            ) => compiled.call_flat_batch(values, output),
            (
                Some(RuntimePureCacheEntry::JitF64(compiled)),
                RuntimeFloatBuffers::F64(values, output),
            ) => compiled.call_flat_batch(values, output),
            (
                Some(
                    RuntimePureCacheEntry::Aot(compiled)
                    | RuntimePureCacheEntry::AutoAot {
                        aot: compiled,
                        jit: None,
                        ..
                    },
                ),
                _,
            ) => {
                self.stats.aot_calls += rows;
                return batch.evaluate(|row| {
                    compiled
                        .call_float_with_inputs_scratch(row, &mut self.aot_scalar_slots)
                        .map(|(value, _)| value)
                });
            }
            _ => {
                self.stats.vm_calls += rows;
                self.stats.fallbacks += rows;
                return batch.evaluate(|row| self.vm_scratch.evaluate_float_slice(helper, row));
            }
        };
        self.stats.jit_calls += rows;
        result.map_err(|error| self.native_execution_error(error, helper.name, rows, bytes))
    }

    fn call_values(
        &mut self,
        helper: RuntimePureFunctionRef<'_>,
        args: Vec<RuntimeValue>,
    ) -> Result<RuntimeValue, RuntimeEvalError> {
        self.stats.pure_calls += 1;
        self.stats.vm_calls += 1;
        self.stats.fallbacks += 1;
        self.stats.arg_bytes_borrowed += std::mem::size_of_val(args.as_slice());
        self.vm_scratch
            .evaluate_values(helper.plan(), helper.id(), args)
    }

    fn stats(&self) -> RuntimePureCallStats {
        self.stats
    }
}

impl RuntimeMathCallBackend for RuntimePureAccelerator {
    fn record_scalar_math(&mut self, inputs: usize, result: usize) {
        self.math.record_reference_kernel(inputs);
        self.stats.math_calls += 1;
        self.stats.arg_bytes_borrowed += inputs;
        self.stats.result_bytes_copied += result;
    }

    fn call_math_matmul_f32(
        &mut self,
        lhs: &DenseMatrixF32,
        rhs: &DenseMatrixF32,
    ) -> Result<DenseMatrixF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(lhs.values().len(), rhs.values().len());
        let result = self
            .call_runtime_math_matmul_f32(lhs, rhs)
            .map_err(|error| RuntimeEvalError::UnsupportedPure {
                name: MathCallableId::MatMul(FloatFormat::F32)
                    .as_label()
                    .to_owned(),
                reason: error.to_string(),
            })?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    fn call_math_matrix_add_f32(
        &mut self,
        lhs: &DenseMatrixF32,
        rhs: &DenseMatrixF32,
    ) -> Result<DenseMatrixF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(lhs.values().len(), rhs.values().len());
        let result = self
            .call_runtime_math_matrix_add_f32(lhs, rhs)
            .map_err(|error| RuntimeEvalError::UnsupportedPure {
                name: MathCallableId::MatrixAdd(FloatFormat::F32)
                    .as_label()
                    .to_owned(),
                reason: error.to_string(),
            })?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    fn call_math_tensor_add_f32(
        &mut self,
        lhs: &DenseTensorF32,
        rhs: &DenseTensorF32,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(lhs.values().len(), rhs.values().len());
        let result = self
            .call_runtime_math_tensor_add_f32(lhs, rhs)
            .map_err(|error| RuntimeEvalError::UnsupportedPure {
                name: MathCallableId::TensorAdd(FloatFormat::F32)
                    .as_label()
                    .to_owned(),
                reason: error.to_string(),
            })?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    fn call_math_matmul_f64(
        &mut self,
        lhs: &DenseMatrixF64,
        rhs: &DenseMatrixF64,
    ) -> Result<DenseMatrixF64, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f64>(lhs.values().len(), rhs.values().len());
        let result =
            self.math
                .matmul_f64(lhs, rhs)
                .map_err(|error| RuntimeEvalError::UnsupportedPure {
                    name: MathCallableId::MatMul(FloatFormat::F64)
                        .as_label()
                        .to_owned(),
                    reason: error.to_string(),
                })?;
        self.record_math_result::<f64>(result.values().len());
        Ok(result)
    }

    fn call_math_matrix_add_f64(
        &mut self,
        lhs: &DenseMatrixF64,
        rhs: &DenseMatrixF64,
    ) -> Result<DenseMatrixF64, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f64>(lhs.values().len(), rhs.values().len());
        let result = self.math.matrix_add_f64(lhs, rhs).map_err(|error| {
            RuntimeEvalError::UnsupportedPure {
                name: MathCallableId::MatrixAdd(FloatFormat::F64)
                    .as_label()
                    .to_owned(),
                reason: error.to_string(),
            }
        })?;
        self.record_math_result::<f64>(result.values().len());
        Ok(result)
    }

    fn call_math_tensor_add_f64(
        &mut self,
        lhs: &DenseTensorF64,
        rhs: &DenseTensorF64,
    ) -> Result<DenseTensorF64, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f64>(lhs.values().len(), rhs.values().len());
        let result = self.math.tensor_add_f64(lhs, rhs).map_err(|error| {
            RuntimeEvalError::UnsupportedPure {
                name: MathCallableId::TensorAdd(FloatFormat::F64)
                    .as_label()
                    .to_owned(),
                reason: error.to_string(),
            }
        })?;
        self.record_math_result::<f64>(result.values().len());
        Ok(result)
    }
}

impl RuntimePureAccelerator {
    pub(super) fn call_infer_matmul_f32(
        &mut self,
        lhs: &DenseTensorF32,
        rhs: &DenseTensorF32,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(lhs.values().len(), rhs.values().len());
        let lhs = lhs
            .as_matrix()
            .ok_or_else(|| infer_runtime_error("infer.matmul_f32", "expected rank-2 lhs tensor"))?;
        let rhs = rhs
            .as_matrix()
            .ok_or_else(|| infer_runtime_error("infer.matmul_f32", "expected rank-2 rhs tensor"))?;
        let result = self
            .call_runtime_math_matmul_f32(&lhs, &rhs)
            .map(DenseTensorF32::from_matrix)
            .map_err(|error| infer_runtime_error("infer.matmul_f32", error))?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    pub(super) fn call_infer_add_f32(
        &mut self,
        lhs: &DenseTensorF32,
        rhs: &DenseTensorF32,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(lhs.values().len(), rhs.values().len());
        let result = lhs
            .add_scalar(rhs)
            .map_err(|error| infer_runtime_error("infer.add_f32", error))?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    pub(super) fn call_infer_bias_add_f32(
        &mut self,
        tensor: &DenseTensorF32,
        bias: &DenseTensorF32,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(tensor.values().len(), bias.values().len());
        let result = inference::bias_add(tensor, bias)
            .map_err(|error| infer_runtime_error("infer.bias_add_f32", error))?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    pub(super) fn call_infer_matmul_bias_add_f32(
        &mut self,
        lhs: &DenseTensorF32,
        rhs: &DenseTensorF32,
        bias: &DenseTensorF32,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(
            lhs.values().len().saturating_add(rhs.values().len()),
            bias.values().len(),
        );
        let lhs = lhs.as_matrix().ok_or_else(|| {
            infer_runtime_error("infer.matmul_bias_add_f32", "expected rank-2 lhs tensor")
        })?;
        let rhs = rhs.as_matrix().ok_or_else(|| {
            infer_runtime_error("infer.matmul_bias_add_f32", "expected rank-2 rhs tensor")
        })?;
        let result = self
            .call_runtime_math_matmul_bias_add_f32(&lhs, &rhs, bias)
            .map(DenseTensorF32::from_matrix)
            .map_err(|error| infer_runtime_error("infer.matmul_bias_add_f32", error))?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    pub(super) fn call_conv2d_valid_f32(
        &mut self,
        input: &DenseTensorF32,
        kernel: &DenseTensorF32,
        stride_y: usize,
        stride_x: usize,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(input.values().len(), kernel.values().len());
        let result = inference::conv2d_valid_nchw(input, kernel, stride_y, stride_x)
            .map_err(|error| infer_runtime_error("conv2d.valid_f32", error))?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    pub(super) fn call_infer_relu_f32(
        &mut self,
        input: &DenseTensorF32,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(input.values().len(), 0);
        let result = inference::map_tensor(input, |value| value.max(0.0))
            .map_err(|error| infer_runtime_error("infer.relu_f32", error))?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    pub(super) fn call_infer_max_pool2d_f32(
        &mut self,
        input: &DenseTensorF32,
        kernel_y: usize,
        kernel_x: usize,
        stride_y: usize,
        stride_x: usize,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(input.values().len(), 0);
        let result = inference::max_pool2d_nchw(input, kernel_y, kernel_x, stride_y, stride_x)
            .map_err(|error| infer_runtime_error("infer.max_pool2d_f32", error))?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    pub(super) fn call_infer_softmax_last_dim_f32(
        &mut self,
        input: &DenseTensorF32,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(input.values().len(), 0);
        let result = inference::softmax_last_dim(input)
            .map_err(|error| infer_runtime_error("infer.softmax_last_dim_f32", error))?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }

    pub(super) fn call_infer_argmax_last_dim_f32(&mut self, input: &DenseTensorF32) -> Vec<usize> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(input.values().len(), 0);
        inference::argmax_last_dim(input)
    }

    pub(super) fn call_infer_flatten_outer_f32(
        &mut self,
        input: &DenseTensorF32,
    ) -> Result<DenseTensorF32, RuntimeEvalError> {
        self.stats.math_calls += 1;
        self.record_math_inputs::<f32>(input.values().len(), 0);
        let result = inference::flatten_outer(input)
            .map_err(|error| infer_runtime_error("infer.flatten_outer_f32", error))?;
        self.record_math_result::<f32>(result.values().len());
        Ok(result)
    }
}
