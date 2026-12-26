//! Homogeneous float calls share the same ABI across VM, AOT and native dispatch.
use super::{RuntimePureFunctionRef, RuntimePureScalar};
use crate::{
    plan::{RuntimePureInputType, RuntimePureOutputType},
    value::{BF16, F16, F128, RuntimeEvalError, RuntimeFloatSlice, RuntimeValue},
};

mod sealed {
    pub trait Float {}
}

/// The scalar type fixes the checked input and output ABI and the live storage.
/// The closed set prevents a custom type from claiming another width's ABI.
pub trait RuntimePureFloat: sealed::Float + Copy + Default {
    const INPUT: RuntimePureInputType;
    const OUTPUT: RuntimePureOutputType;
    fn scalar(self) -> RuntimePureScalar;
    fn from_value(name: &str, value: RuntimeValue) -> Result<Self, RuntimeEvalError>;
    fn slice(values: &[Self]) -> RuntimeFloatSlice<'_>;
    fn buffers<'a>(inputs: &'a [Self], output: &'a mut [Self]) -> RuntimeFloatBuffers<'a>;
}

/// Native backends may select kernels by width after shape validation.
/// Input and output can only be borrowed together at the same width.
pub enum RuntimeFloatBuffers<'a> {
    F16(&'a [F16], &'a mut [F16]),
    BF16(&'a [BF16], &'a mut [BF16]),
    F128(&'a [F128], &'a mut [F128]),
    F32(&'a [f32], &'a mut [f32]),
    F64(&'a [f64], &'a mut [f64]),
}

macro_rules! float_abi {
    ($scalar:ty,$variant:ident) => {
        impl sealed::Float for $scalar {}
        impl RuntimePureFloat for $scalar {
            const INPUT: RuntimePureInputType =
                RuntimePureInputType::Float(arcweft_primitives::float::FloatFormat::$variant);
            const OUTPUT: RuntimePureOutputType =
                RuntimePureOutputType::Float(arcweft_primitives::float::FloatFormat::$variant);
            fn scalar(self) -> RuntimePureScalar {
                RuntimePureScalar::$variant(self)
            }
            fn from_value(name: &str, value: RuntimeValue) -> Result<Self, RuntimeEvalError> {
                if let RuntimeValue::$variant(scalar) = value {
                    Ok(scalar)
                } else {
                    Err(RuntimeEvalError::UnsupportedPure {
                        name: name.to_owned(),
                        reason: format!(
                            "expected {:?} float result, got {}",
                            Self::OUTPUT,
                            value.label()
                        ),
                    })
                }
            }
            fn slice(values: &[Self]) -> RuntimeFloatSlice<'_> {
                RuntimeFloatSlice::$variant(values)
            }
            fn buffers<'a>(inputs: &'a [Self], output: &'a mut [Self]) -> RuntimeFloatBuffers<'a> {
                RuntimeFloatBuffers::$variant(inputs, output)
            }
        }
    };
}

float_abi!(F16, F16);
float_abi!(BF16, BF16);
float_abi!(F128, F128);
float_abi!(f32, F32);
float_abi!(f64, F64);

/// A validated rectangular batch. Zero-arity functions still execute once
/// per requested result, with an empty input slice.
pub struct RuntimeFloatBatch<'a, T> {
    inputs: &'a [T],
    arity: usize,
    output: &'a mut [T],
}

impl<'a, T: RuntimePureFloat> RuntimeFloatBatch<'a, T> {
    pub fn new(
        helper: RuntimePureFunctionRef<'_>,
        inputs: &'a [T],
        arity: usize,
        output: &'a mut [T],
    ) -> Result<Self, RuntimeEvalError> {
        helper.validate_numeric_batch(T::OUTPUT, inputs.len(), arity, output.len())?;
        Ok(Self {
            inputs,
            arity,
            output,
        })
    }
    pub fn buffers(&mut self) -> RuntimeFloatBuffers<'_> {
        T::buffers(self.inputs, self.output)
    }

    pub fn evaluate(
        self,
        mut evaluate: impl FnMut(&[T]) -> Result<T, RuntimeEvalError>,
    ) -> Result<(), RuntimeEvalError> {
        for (index, result) in self.output.iter_mut().enumerate() {
            let start = index * self.arity;
            *result = evaluate(&self.inputs[start..start + self.arity])?;
        }
        Ok(())
    }
}
