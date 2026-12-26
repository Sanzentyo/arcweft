//! Measured adapters for one compiler-owned checked function root.
//! All execution stays on Core/AOT/JIT/accelerator boundaries.

use super::super::options::ScriptBenchOptions;
use super::BenchRuntimeContext;
use crate::app::jit::{
    JitBuiltinCase, JitCheckOptions, JitCheckTarget, PureMeasurementError, jit_check_input_array,
    per_iteration_ns, run_jit_check, speedup_x, timing_samples,
};
use crate::output::{
    RuntimePureCallStatsSummary, ScriptBenchPureHelperMeasurementSummary,
    ScriptBenchPureHelperRuntimeBatchSummary, ScriptBenchPureHelperTimingSamples,
    ScriptBenchSectionRunSummary,
    script_diagnostic::{PureHelperFailure, ScriptDiagnostic, ScriptIssue},
};
use arcweft_core::pure::RuntimePureCallBackend;
use arcweft_core::step::RuntimeStepBudget;
use arcweft_runtime_accelerator::RuntimePureAccelerator;
use arcweft_test::BenchSection;
use std::time::Instant;

#[derive(Debug, thiserror::Error)]
enum PureBenchMeasurementError {
    #[error(transparent)]
    Selection(#[from] arcweft_compiler::project::DeterministicFunctionCompileError),
    #[error(transparent)]
    Measurement(#[from] PureMeasurementError),
}

impl PureBenchMeasurementError {
    fn into_diagnostic(self, helper: &str) -> ScriptDiagnostic {
        use PureHelperFailure as Failure;
        use arcweft_compiler::project::DeterministicFunctionCompileError as Selection;
        use arcweft_core::value::RuntimeEvalError;
        use arcweft_lang_sema::final_analysis::CheckedProgramAdmissionError as Admission;
        let message = format!("pure helper {helper} measurement failed: {self}");
        let failure = match self {
            Self::Selection(error) => match error {
                Selection::Missing { .. } => Failure::Missing,
                Selection::Ambiguous { .. } => Failure::Ambiguous,
                Selection::Hir(_) | Selection::Context(_) => Failure::Context,
                Selection::Admission(reason) => match reason {
                    Admission::Context(_) => Failure::Context,
                    Admission::Effects { .. } => Failure::ExternalEffects,
                    Admission::Suspension => Failure::Suspension,
                    Admission::ExternalPlace { .. } => Failure::ExternalPlace,
                    Admission::ExternalControl { .. } => Failure::ExternalControl,
                    Admission::ExternalTry { .. } => Failure::ExternalTry,
                },
                Selection::Callable { .. } => Failure::Callable,
                Selection::Compile(_) => Failure::Compile,
            },
            Self::Measurement(error) => match error {
                PureMeasurementError::InvalidWorkload(_) => Failure::InvalidWorkload,
                PureMeasurementError::UnsupportedAbi { .. } => Failure::UnsupportedAbi,
                PureMeasurementError::ConformanceMismatch => Failure::ConformanceMismatch,
                PureMeasurementError::UnexpectedResult => Failure::UnexpectedResult,
                PureMeasurementError::ProgramBinding(_) => Failure::ProgramBinding,
                PureMeasurementError::Runtime(RuntimeEvalError::PureBudgetExhausted {
                    max_ops,
                    ..
                }) => Failure::BudgetExhausted { max_ops },
                PureMeasurementError::Runtime(error) => Failure::Runtime {
                    diagnostic: Box::new(error.into()),
                },
                PureMeasurementError::Native(_) => Failure::Native,
                PureMeasurementError::ExternalBaseline(_) => Failure::ExternalBaseline,
            },
        };
        ScriptIssue::PureHelper {
            helper: helper.to_owned(),
            failure,
        }
        .report(message)
    }
}

pub(super) fn run(
    section: &BenchSection,
    helper: &str,
    validated: ScriptBenchSectionRunSummary,
    iterations: usize,
    options: &ScriptBenchOptions,
    runtime: BenchRuntimeContext<'_>,
) -> ScriptBenchSectionRunSummary {
    match measure(helper, iterations, options, runtime) {
        Ok(measurement) => ScriptBenchSectionRunSummary::measured_pure(
            &section.name,
            validated.diagnostics,
            measurement,
        ),
        Err(error) => validated.failed(error.into_diagnostic(helper)),
    }
}

fn measure(
    helper: &str,
    iterations: usize,
    options: &ScriptBenchOptions,
    runtime: BenchRuntimeContext<'_>,
) -> Result<ScriptBenchPureHelperMeasurementSummary, PureBenchMeasurementError> {
    let selected = runtime.analysis.compile_deterministic_function(
        Some(helper),
        &arcweft_compiler::lower::ProjectInstantiationControl::default(),
    )?;
    let target = JitCheckTarget::from_program(
        selected.name().to_owned(),
        selected.program(),
        selected.input_labels().to_vec(),
        None,
    )?;
    let buffers =
        RuntimeBatchBuffers::reserve(iterations, target.inputs().len(), options.samples.get())?;
    let measurement_options = JitCheckOptions {
        path: None,
        helper: Some(helper.to_owned()),
        case: JitBuiltinCase::Score,
        julia: false,
        iterations,
        warmup: options.warmup,
        samples: options.samples.get(),
        input_seed: options.input_seed,
        vm_max_ops: options.max_ops,
        json: false,
    };
    let report = run_jit_check(&measurement_options, &target)?;
    if !report.matches_vm {
        return Err(PureMeasurementError::ConformanceMismatch.into());
    }
    let runtime_batch = measure_runtime_batch(
        &target,
        buffers,
        options,
        runtime,
        report.timings.vm,
        report.deterministic.vm,
    )?;
    if !runtime_batch.matches_vm {
        return Err(PureMeasurementError::ConformanceMismatch.into());
    }
    let mut result = ScriptBenchPureHelperMeasurementSummary::from(&report);
    result.runtime_batch = Some(runtime_batch);
    Ok(result)
}

struct RuntimeBatchBuffers {
    iterations: usize,
    inputs: Vec<i64>,
    out: Vec<i64>,
    elapsed: Vec<u128>,
}

impl RuntimeBatchBuffers {
    fn reserve(
        iterations: usize,
        arity: usize,
        samples: usize,
    ) -> Result<Self, PureMeasurementError> {
        let input_count =
            iterations
                .checked_mul(arity)
                .ok_or(PureMeasurementError::InvalidWorkload(
                    "flat input series size overflow",
                ))?;
        let capacity_error = |_| {
            PureMeasurementError::InvalidWorkload("could not reserve the requested batch samples")
        };
        Ok(Self {
            iterations,
            inputs: super::samples::sample_buffer(input_count).map_err(capacity_error)?,
            out: super::samples::sample_buffer(iterations).map_err(capacity_error)?,
            elapsed: super::samples::sample_buffer(samples).map_err(capacity_error)?,
        })
    }
}

fn measure_runtime_batch(
    target: &JitCheckTarget,
    buffers: RuntimeBatchBuffers,
    options: &ScriptBenchOptions,
    runtime: BenchRuntimeContext<'_>,
    vm_elapsed_ns: u128,
    vm_accumulator: i64,
) -> Result<ScriptBenchPureHelperRuntimeBatchSummary, PureMeasurementError> {
    let RuntimeBatchBuffers {
        iterations,
        mut inputs,
        mut out,
        mut elapsed,
    } = buffers;
    let arity = target.inputs().len();
    let mut accelerator = RuntimePureAccelerator::with_config(runtime.pure_config, target.plan());
    let function = target.helper();
    let budget = RuntimeStepBudget {
        max_ops: options.max_ops,
    };
    for iteration in 0..options.warmup {
        let input = jit_check_input_array(options.input_seed, 0, iteration, arity);
        let mut out = [0_i64; 1];
        accelerator.call_i64_flat_batch_invocations(
            function,
            &input[..arity],
            arity,
            &mut out,
            budget,
        )?;
    }
    accelerator.reset_runtime_counters();
    out.resize(iterations, 0_i64);
    let mut accumulator = 0_i64;
    for sample in 0..options.samples.get() {
        inputs.clear();
        for iteration in 0..iterations {
            let row = jit_check_input_array(options.input_seed, sample, iteration, arity);
            inputs.extend_from_slice(&row[..arity]);
        }
        let started = Instant::now();
        accelerator.call_i64_flat_batch_invocations(function, &inputs, arity, &mut out, budget)?;
        accumulator = out
            .iter()
            .fold(accumulator, |sum, value| sum.saturating_add(*value));
        elapsed.push(started.elapsed().as_nanos());
    }
    let samples = timing_samples(elapsed);
    let executor = arcweft_runtime_host::runtime_executor_stats(0, &accelerator);
    Ok(ScriptBenchPureHelperRuntimeBatchSummary {
        matches_vm: accumulator == vm_accumulator,
        accumulator,
        elapsed_ns: samples.median,
        per_iteration_ns: per_iteration_ns(samples.median, iterations),
        speedup_x: speedup_x(vm_elapsed_ns, samples.median),
        samples: ScriptBenchPureHelperTimingSamples::from(samples),
        config: executor.pure_config,
        compile: executor.pure_compile,
        stats: RuntimePureCallStatsSummary::from(accelerator.stats()),
    })
}
