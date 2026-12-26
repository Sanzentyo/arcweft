//! Executable transformations selected by the checked standard overload.
//! Fully applied calls and retained prefixes own the same typed operation.

use super::{
    ExprId, RuntimeBuiltinIteratorFact, RuntimeCallParameterCoordinate, RuntimeCallResultShape,
    RuntimeNormalizedType, RuntimeResolvedCall, RuntimeResolvedCallOperandOrigin,
    RuntimeResolvedCallOperandProjection, RuntimeResolvedCallOperandSource, RuntimeSequenceKind,
    RuntimeTypeShape,
};
use arcweft_core::{
    plan::RuntimeBuiltinIteratorFamily as IteratorFamily, value::RuntimeTransformKind,
};
use arcweft_lang_sema::types::TransformOperation;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeStandardTransform {
    Sequence(Box<RuntimeSequenceTransform>),
    OptionMap,
    ResultMap,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeSequenceTransform {
    operation: TransformOperation,
    iteration: RuntimeBuiltinIteratorFact,
    accumulator: RuntimeNormalizedType,
}

impl RuntimeSequenceTransform {
    pub const fn iteration(&self) -> &RuntimeBuiltinIteratorFact {
        &self.iteration
    }
    pub const fn accumulator(&self) -> &RuntimeNormalizedType {
        &self.accumulator
    }
    pub const fn operation(&self) -> TransformOperation {
        self.operation
    }

    fn accepts(
        &self,
        receiver: &RuntimeNormalizedType,
        result: &RuntimeNormalizedType,
        input: &RuntimeNormalizedType,
        output: &RuntimeNormalizedType,
    ) -> bool {
        use RuntimeSequenceKind::{Seq, Slice, Vec};
        use RuntimeTypeShape::{Array, Sequence};
        let family = self.iteration.family();
        let source_item = match (family, receiver.shape()) {
            (IteratorFamily::Vec, Sequence { kind: Vec, item })
            | (IteratorFamily::Seq, Sequence { kind: Seq, item })
            | (IteratorFamily::Slice, Sequence { kind: Slice, item })
            | (IteratorFamily::Array, Array { item, .. }) => item.as_ref(),
            _ => return false,
        };
        if self.iteration.item() != source_item || input != source_item {
            return false;
        }
        let emitted = match self.operation {
            TransformOperation::Map => output,
            TransformOperation::Filter if matches!(output.shape(), RuntimeTypeShape::Bool) => input,
            TransformOperation::Filter => return false,
        };
        let expected_kind = if family == IteratorFamily::Seq {
            Seq
        } else {
            Vec
        };
        if !matches!(self.accumulator.shape(), Sequence{kind,item} if *kind==expected_kind && item.as_ref()==emitted)
        {
            return false;
        }
        if self.needs_array_seal() {
            matches!((receiver.shape(),result.shape()),(Array{length:a,..},Array{item,length:b}) if a==b && item.as_ref()==emitted)
        } else {
            &self.accumulator == result
        }
    }

    pub(crate) fn needs_array_seal(&self) -> bool {
        self.operation == TransformOperation::Map
            && self.iteration.family() == IteratorFamily::Array
    }
}

impl RuntimeStandardTransform {
    pub fn sequence(
        operation: TransformOperation,
        iteration: RuntimeBuiltinIteratorFact,
        accumulator: RuntimeNormalizedType,
    ) -> Self {
        Self::Sequence(Box::new(RuntimeSequenceTransform {
            operation,
            iteration,
            accumulator,
        }))
    }

    pub(crate) fn collection(&self) -> Option<&RuntimeSequenceTransform> {
        match self {
            Self::Sequence(sequence) => Some(sequence),
            Self::OptionMap | Self::ResultMap => None,
        }
    }

    /// A numeric map candidate preserves cardinality. A predicate always
    /// executes the conditional source body, including for numeric input.
    pub(crate) fn control_kind(&self) -> Option<RuntimeTransformKind> {
        use RuntimeTransformKind as Family;
        Some(match self {
            Self::OptionMap => Family::OptionMap,
            Self::ResultMap => Family::ResultMap,
            Self::Sequence(sequence) if sequence.operation == TransformOperation::Map => {
                match sequence.iteration.family() {
                    IteratorFamily::Vec => Family::VecMap,
                    IteratorFamily::Seq => Family::SeqMap,
                    IteratorFamily::Array => Family::ArrayMap,
                    IteratorFamily::Slice => Family::SliceMap,
                    _ => return None,
                }
            }
            Self::Sequence(_) => Family::Filter,
        })
    }

    /// The retained callback's output is the predicate result for filter.
    /// Its emitted element is the original input in that case.
    pub(crate) fn callback_types<'a>(
        &self,
        callback: &'a RuntimeNormalizedType,
        receiver: &RuntimeNormalizedType,
        result: &RuntimeNormalizedType,
    ) -> Option<(&'a RuntimeNormalizedType, &'a RuntimeNormalizedType)> {
        let RuntimeTypeShape::Function {
            parameters,
            result: output,
            ..
        } = callback.shape()
        else {
            return None;
        };
        let [input] = parameters.as_ref() else {
            return None;
        };
        let output = output.as_ref();
        let ok = match (self, receiver.shape(), result.shape()) {
            (Self::Sequence(collection), _, _) => {
                collection.accepts(receiver, result, input, output)
            }
            (
                Self::OptionMap,
                RuntimeTypeShape::Option { item: source, .. },
                RuntimeTypeShape::Option { item: target, .. },
            ) => source.as_ref() == input && target.as_ref() == output,
            (
                Self::ResultMap,
                RuntimeTypeShape::Result {
                    value: source,
                    error: source_error,
                    ..
                },
                RuntimeTypeShape::Result {
                    value: target,
                    error: target_error,
                    ..
                },
            ) => {
                source.as_ref() == input
                    && target.as_ref() == output
                    && source_error == target_error
            }
            _ => false,
        };
        ok.then_some((input, output))
    }
}

/// The first group binds the callback and leaves the receiver open.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeTransformPrefix {
    transform: RuntimeStandardTransform,
    callback: ExprId,
}

impl RuntimeTransformPrefix {
    pub const fn new(transform: RuntimeStandardTransform, callback: ExprId) -> Self {
        Self {
            transform,
            callback,
        }
    }
    pub const fn transform(&self) -> &RuntimeStandardTransform {
        &self.transform
    }
    pub const fn callback(&self) -> ExprId {
        self.callback
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuntimeTransformOperandOrder {
    CallbackThenReceiver,
    ReceiverThenCallback,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeTransformCall {
    prefix: RuntimeTransformPrefix,
    receiver: ExprId,
    order: RuntimeTransformOperandOrder,
}

impl RuntimeTransformCall {
    pub const fn new(
        prefix: RuntimeTransformPrefix,
        receiver: ExprId,
        order: RuntimeTransformOperandOrder,
    ) -> Self {
        Self {
            prefix,
            receiver,
            order,
        }
    }
    pub const fn transform(&self) -> &RuntimeStandardTransform {
        self.prefix.transform()
    }
    pub const fn callback(&self) -> ExprId {
        self.prefix.callback()
    }
    pub const fn receiver(&self) -> ExprId {
        self.receiver
    }
    pub const fn order(&self) -> RuntimeTransformOperandOrder {
        self.order
    }
}

pub(super) fn runtime_transform_matches_operands(
    call: &RuntimeResolvedCall,
    map: &RuntimeTransformCall,
    result: Option<&RuntimeNormalizedType>,
) -> bool {
    if call.result() != RuntimeCallResultShape::Value {
        return false;
    }
    let mut callbacks = call
        .operands()
        .iter()
        .filter(|operand| operand.parameter() == Some(RuntimeCallParameterCoordinate::new(0, 0)));
    let Some(callback) = callbacks.next() else {
        return false;
    };
    if callbacks.next().is_some()
        || callback.source() != RuntimeResolvedCallOperandSource::Expression(map.callback())
        || !matches!(
            callback.projection(),
            RuntimeResolvedCallOperandProjection::Scalar
        )
    {
        return false;
    }
    let mut receivers = call.operands().iter().filter(|operand| {
        matches!(operand.origin(), RuntimeResolvedCallOperandOrigin::Receiver)
            || operand.parameter() == Some(RuntimeCallParameterCoordinate::new(1, 0))
    });
    let Some(receiver) = receivers.next() else {
        return false;
    };
    if receivers.next().is_some()
        || receiver.source() != RuntimeResolvedCallOperandSource::Expression(map.receiver())
        || !matches!(
            receiver.projection(),
            RuntimeResolvedCallOperandProjection::Scalar
        )
    {
        return false;
    }
    match map.order() {
        RuntimeTransformOperandOrder::ReceiverThenCallback
            if !matches!(
                receiver.origin(),
                RuntimeResolvedCallOperandOrigin::Receiver
            ) =>
        {
            return false;
        }
        RuntimeTransformOperandOrder::CallbackThenReceiver
            if matches!(
                receiver.origin(),
                RuntimeResolvedCallOperandOrigin::Receiver
            ) =>
        {
            return false;
        }
        RuntimeTransformOperandOrder::CallbackThenReceiver
        | RuntimeTransformOperandOrder::ReceiverThenCallback => {}
    }
    let Some(result) = result else {
        return false;
    };
    map.transform()
        .callback_types(callback.ty(), receiver.ty(), result)
        .is_some()
}

pub(super) fn runtime_transform_prefix_matches_operands(
    call: &RuntimeResolvedCall,
    map: &RuntimeTransformPrefix,
    function: Option<&RuntimeNormalizedType>,
) -> bool {
    if call.result() != RuntimeCallResultShape::PartialFunction {
        return false;
    }
    let [callback] = call.operands() else {
        return false;
    };
    if callback.parameter() != Some(RuntimeCallParameterCoordinate::new(0, 0))
        || callback.source() != RuntimeResolvedCallOperandSource::Expression(map.callback())
        || !matches!(
            callback.projection(),
            RuntimeResolvedCallOperandProjection::Scalar
        )
    {
        return false;
    }
    let Some(RuntimeTypeShape::Function {
        parameters, result, ..
    }) = function.map(RuntimeNormalizedType::shape)
    else {
        return false;
    };
    let [receiver] = parameters.as_ref() else {
        return false;
    };
    map.transform()
        .callback_types(callback.ty(), receiver, result)
        .is_some()
}
