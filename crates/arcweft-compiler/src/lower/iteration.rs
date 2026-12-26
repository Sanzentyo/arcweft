//! The same iterator state, optional item, and next-step tuple are used
//! by source for loops and standard collection transformations.

use super::{
    CheckedCallApplication, CheckedCallReceiverProjection, ExprId, FinalSemanticAnalysis,
    ProjectSymbolTable, RegisteredSemanticWorld, RuntimeExecutableInstantiation,
    RuntimeResolvedStaticCallTarget, checked_call_parameter_expression,
    checked_call_receiver_expression,
};
use super::{
    IteratorStateKind, RuntimeBuiltinIteratorFact, RuntimeBuiltinIteratorFamily,
    RuntimeNormalizedType, RuntimeSemanticProjectionError, TypeKind,
};
use arcweft_lang_sema::callable::{CheckedCallResult, StandardTransform, TransformOperation};
use arcweft_runtime_plan::semantic_facts::{
    RuntimeStandardTransform, RuntimeTransformCall, RuntimeTransformOperandOrder,
    RuntimeTransformPrefix,
};

pub(super) fn builtin(
    family: IteratorStateKind,
    item: &TypeKind,
    mut project: impl FnMut(&TypeKind) -> Result<RuntimeNormalizedType, RuntimeSemanticProjectionError>,
) -> Result<RuntimeBuiltinIteratorFact, RuntimeSemanticProjectionError> {
    let runtime = match family {
        IteratorStateKind::Range => RuntimeBuiltinIteratorFamily::Range,
        IteratorStateKind::Seq => RuntimeBuiltinIteratorFamily::Seq,
        IteratorStateKind::Stream => RuntimeBuiltinIteratorFamily::Stream,
        IteratorStateKind::Vec => RuntimeBuiltinIteratorFamily::Vec,
        IteratorStateKind::Array => RuntimeBuiltinIteratorFamily::Array,
        IteratorStateKind::Slice => RuntimeBuiltinIteratorFamily::Slice,
    };
    let state = TypeKind::IteratorState {
        family,
        item: Box::new(item.clone()),
    };
    let next = TypeKind::Option(Box::new(item.clone()));
    let item = project(item)?;
    let iterator = project(&state)?;
    let next_value = project(&next)?;
    let step = project(&TypeKind::Tuple(vec![state, next]))?;
    Ok(RuntimeBuiltinIteratorFact::new(
        runtime, item, iterator, next_value, step,
    ))
}

pub(super) fn transform(
    owner: ExprId,
    application: &CheckedCallApplication,
    family: StandardTransform,
    symbols: &ProjectSymbolTable,
    world: &RegisteredSemanticWorld,
    analysis: &FinalSemanticAnalysis,
    lexical: RuntimeExecutableInstantiation<'_>,
) -> Result<RuntimeResolvedStaticCallTarget, RuntimeSemanticProjectionError> {
    let callback = checked_call_parameter_expression(owner, application, 0, 0)?;
    let error = |reason: &str| RuntimeSemanticProjectionError::Call {
        owner,
        reason: reason.to_owned(),
    };
    let sequence =
        |state, operation| -> Result<RuntimeStandardTransform, RuntimeSemanticProjectionError> {
            let operand = application
                .core()
                .runtime_operands()
                .into_vec()
                .into_iter()
                .find(|operand| {
                    operand
                        .execution_source()
                        .is_some_and(|source| source.owner() == callback)
                })
                .ok_or_else(|| error("missing checked callback operand"))?;
            let TypeKind::Function {
                params,
                return_type,
                ..
            } = operand.inferred()
            else {
                return Err(error("expected a function as the transformation callback"));
            };
            let [item] = params.as_slice() else {
                return Err(error("a transformation callback takes one argument"));
            };
            let emitted = match operation {
                TransformOperation::Map => return_type.as_ref(),
                TransformOperation::Filter => {
                    let ty = lexical.instantiate_type(item)?;
                    let capability = analysis
                        .type_copy_capability(&ty, &lexical.type_scope())
                        .map_err(|cause| error(&cause.to_string()))?;
                    if !capability.may_admit_unrestricted() {
                        return Err(error(
                            "filter must retain an element while passing it to its predicate",
                        ));
                    }
                    item
                }
            };
            let accumulator = if state == IteratorStateKind::Seq {
                TypeKind::Seq(Box::new(emitted.clone()))
            } else {
                TypeKind::Vec(Box::new(emitted.clone()))
            };
            let iteration = builtin(state, item, |ty| {
                lexical.runtime_type(ty, symbols, world, analysis)
            })?;
            Ok(RuntimeStandardTransform::sequence(
                operation,
                iteration,
                lexical.runtime_type(&accumulator, symbols, world, analysis)?,
            ))
        };
    let transform = match family {
        StandardTransform::OptionMap => RuntimeStandardTransform::OptionMap,
        StandardTransform::ResultMap => RuntimeStandardTransform::ResultMap,
        StandardTransform::NeedMap
        | StandardTransform::ParserMap
        | StandardTransform::StreamMap => {
            return Err(error("latent transformation requires a producer"));
        }
        StandardTransform::Vec(operation) => sequence(IteratorStateKind::Vec, operation)?,
        StandardTransform::Seq(operation) => sequence(IteratorStateKind::Seq, operation)?,
        StandardTransform::Slice(operation) => sequence(IteratorStateKind::Slice, operation)?,
        StandardTransform::Array(operation) => sequence(IteratorStateKind::Array, operation)?,
    };
    let prefix = RuntimeTransformPrefix::new(transform, callback);
    if matches!(application.result(), CheckedCallResult::Continuation(_)) {
        return Ok(RuntimeResolvedStaticCallTarget::TransformPrefix(prefix));
    }
    let (receiver, order) = match application.core().execution().receiver() {
        CheckedCallReceiverProjection::Operand { .. } => (
            checked_call_receiver_expression(owner, application)?,
            RuntimeTransformOperandOrder::ReceiverThenCallback,
        ),
        CheckedCallReceiverProjection::None => (
            checked_call_parameter_expression(owner, application, 1, 0)?,
            RuntimeTransformOperandOrder::CallbackThenReceiver,
        ),
        CheckedCallReceiverProjection::SemanticOnly { .. }
        | CheckedCallReceiverProjection::Contextual { .. } => {
            return Err(error("a transformation requires a value receiver"));
        }
    };
    Ok(RuntimeResolvedStaticCallTarget::StandardTransform(
        RuntimeTransformCall::new(prefix, receiver, order),
    ))
}
