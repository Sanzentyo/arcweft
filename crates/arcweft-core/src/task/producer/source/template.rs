//! Original capture and fanout argument grammar, before retaining a Source.

use super::{
    RuntimeTaskProducerSourceError, RuntimeTaskSource, RuntimeTaskSourceProgram,
    RuntimeTaskSourceRef,
};
use crate::plan::FlowOp;
use crate::plan::body_semantic::flow::RuntimeBodyTaskSource;
use crate::plan::body_semantic::function::EndpointKind;
use crate::program_types::RuntimeFunctionEffectInstantiation;
use crate::task::{NeedProducerInstance, NeedProducerSpec};
use crate::value::{
    AwbcRuntimeValueSnapshotError, RuntimeRetainedValueAdmission, RuntimeStoredValue,
    RuntimeTupleView, RuntimeValueSource, RuntimeValueView,
};

/// These are borrowed logical operands, not an already copied request or an
/// untyped caller-built tuple. Each role is admitted against its original AST.
pub(crate) enum RuntimeTaskTemplateArguments<'value, V> {
    ProgramTask {
        captures: &'value [V],
    },
    FanoutProgramWorker {
        captures: &'value [V],
        index: u32,
    },
    AwaitManyBase {
        captures: &'value [V],
        source: RuntimeValueSource<'value>,
    },
    AwaitManyBaseItems {
        captures: &'value [V],
        items: &'value [V],
    },
    AwaitManyChild {
        captures: &'value [V],
        index: u32,
        item: RuntimeValueSource<'value>,
    },
}

impl<'value, V: RuntimeStoredValue> RuntimeTaskTemplateArguments<'value, V> {
    fn captures(&self) -> &'value [V] {
        match self {
            Self::ProgramTask { captures }
            | Self::FanoutProgramWorker { captures, .. }
            | Self::AwaitManyBase { captures, .. }
            | Self::AwaitManyBaseItems { captures, .. }
            | Self::AwaitManyChild { captures, .. } => captures,
        }
    }

    fn capture_locals(
        &self,
        target: &crate::task::AwaitManyTarget,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<Vec<crate::runtime_id::RuntimeLocalDeclarationId>, RuntimeTaskProducerSourceError>
    {
        admission.validate_metadata_collection(target.base.request.captures.len())?;
        admission.validate_metadata_collection(target.child.request.captures.len())?;
        let mut locals = Vec::new();
        target.try_visit_captures(|local| {
            admission.admit_composite(V::admission_origin(), |_, resources| {
                let next = locals.len().checked_add(1).ok_or(
                    crate::entry::RuntimeSchemaError::Encoding {
                        message: "capture count overflow".into(),
                    },
                )?;
                resources.work().collection(next)?;
                resources.work().charge(0)?;
                Ok(())
            })?;
            locals.push(local);
            Ok::<(), RuntimeTaskProducerSourceError>(())
        })?;
        if locals.len() != self.captures().len() {
            return Err(RuntimeTaskProducerSourceError::CaptureCount {
                actual: self.captures().len(),
                expected: locals.len(),
            });
        }
        Ok(locals)
    }
}

fn await_many_base_digest(
    admission: &RuntimeRetainedValueAdmission,
    captures: RuntimeValueView<'_>,
    items: &[RuntimeValueView<'_>],
) -> Result<crate::entry::RuntimeValueDigest, AwbcRuntimeValueSnapshotError> {
    let fields = [
        captures,
        RuntimeValueView::Tuple(RuntimeTupleView::Views(items)),
    ];
    admission.admitted_arguments_digest(RuntimeValueView::Tuple(RuntimeTupleView::Views(&fields)))
}

impl RuntimeTaskSourceRef<'_> {
    /// Checks a retained handle against the original template and admitted
    /// operand and request identity without reconstructing a `TaskSpec`.
    pub(crate) fn validate_template_handle(
        &self,
        checked: &NeedProducerSpec<RuntimeTaskSource>,
        handle: crate::value::RuntimeNeedView<'_>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<(), RuntimeTaskProducerSourceError> {
        admission.status()?;
        let Some(owner) = admission.program_owner() else {
            return Err(RuntimeTaskProducerSourceError::OriginalProgram);
        };
        if !checked.source().program().owns_source_for(self, owner)
            || self.task_plan() != checked.source().task_plan()
        {
            return Err(RuntimeTaskProducerSourceError::OriginalProgram);
        }
        let Some(RuntimeBodyTaskSource::Producer(template)) = self.request_endpoint().task_source()
        else {
            return Err(RuntimeTaskProducerSourceError::RequestKind);
        };
        let definition = &template.definition;
        if handle.class() != &definition.class
            || handle.priority() != definition.priority
            || handle.cancel_scope() != &definition.cancel_scope
            || handle.policy() != definition.policy
            || handle.outcome() != &definition.outcome()
        {
            return Err(RuntimeTaskProducerSourceError::Specification);
        }
        let Some(arguments) = handle.admitted_host_template_arguments(
            &template.request.operation,
            checked.arguments(),
            admission,
        )?
        else {
            return Err(RuntimeTaskProducerSourceError::Specification);
        };
        if handle.producer()
            != &NeedProducerInstance::from_admitted_source_arguments(checked, arguments)?
        {
            return Err(RuntimeTaskProducerSourceError::Specification);
        }
        Ok(())
    }

    /// Both executors evaluate the original argument expressions and hand the
    /// values back to the same sealed template for request construction.
    pub(crate) fn template_task_spec(
        &self,
        checked: &NeedProducerSpec<RuntimeTaskSource>,
        generation: crate::task::GenerationId,
        values: Vec<crate::value::RuntimeValue>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<crate::task::TaskSpec, RuntimeTaskProducerSourceError> {
        admission.status()?;
        let Some(owner) = admission.program_owner() else {
            return Err(RuntimeTaskProducerSourceError::OriginalProgram);
        };
        if !checked.source().program().owns_source_for(self, owner)
            || self.task_plan() != checked.source().task_plan()
        {
            return Err(RuntimeTaskProducerSourceError::OriginalProgram);
        }
        let Some(RuntimeBodyTaskSource::Producer(template)) = self.request_endpoint().task_source()
        else {
            return Err(RuntimeTaskProducerSourceError::RequestKind);
        };
        let definition = &template.definition;
        admission.validate_metadata_string(&definition.debug_label)?;
        let arguments = &template.request.args;
        admission.validate_metadata_collection(values.len())?;
        if arguments.len() != values.len() {
            return Err(RuntimeTaskProducerSourceError::ArgumentCount {
                actual: values.len(),
                expected: arguments.len(),
            });
        }
        let types = checked.source().program().original().type_table();
        for (argument, value) in arguments.iter().zip(&values) {
            let ty = types
                .get(argument.value().ty())
                .ok_or(RuntimeTaskProducerSourceError::OriginalProgram)?;
            admission.validate_typed_borrowed_in_invocation(
                value.borrowed_value(),
                ty.semantic_identity(),
                checked.binding(),
            )?;
        }
        let request = template.request.project_evaluated(values, admission)?;
        let arguments =
            admission.admitted_host_template_arguments(checked.arguments(), &request)?;
        let spec = crate::task::TaskSpec {
            generation,
            producer: NeedProducerInstance::from_admitted_source_arguments(checked, arguments)?,
            class: definition.class.clone(),
            priority: definition.priority,
            cancel_scope: definition.cancel_scope.clone(),
            policy: definition.policy,
            outcome: definition.outcome(),
            request: request.into(),
            debug_label: definition.debug_label.clone(),
        };
        spec.validate_outcome()?;
        Ok(spec)
    }

    /// Admit the same original operation and captured arguments in either engine.
    pub(crate) fn program_task_spec<V: RuntimeStoredValue>(
        &self,
        program: &RuntimeTaskSourceProgram,
        generation: crate::task::GenerationId,
        arguments: RuntimeTaskTemplateArguments<'_, V>,
        binding: Option<&RuntimeFunctionEffectInstantiation>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<crate::task::TaskSpec, RuntimeTaskProducerSourceError> {
        let template = self
            .request_endpoint()
            .program_template()
            .ok_or(RuntimeTaskProducerSourceError::RequestKind)?;
        let checked = self.template_producer_spec(program, arguments, binding, admission)?;
        let producer = template.producer();
        admission.validate_metadata_string(&producer.debug_label)?;
        admission.validate_metadata(&checked.source().assertion())?;
        checked.into_program_request(generation, producer)
    }

    /// Validates the complete capture grammar and actual source/item types on
    /// the caller's existing bank. Borrowed views hash the existing tuple ABI;
    /// no argument value, request definition or lease is copied before success.
    pub(crate) fn template_producer_spec<V: RuntimeStoredValue>(
        &self,
        program: &RuntimeTaskSourceProgram,
        arguments: RuntimeTaskTemplateArguments<'_, V>,
        binding: Option<&RuntimeFunctionEffectInstantiation>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<NeedProducerSpec<RuntimeTaskSource>, RuntimeTaskProducerSourceError> {
        self.template_producer_spec_with_admission(program, arguments, binding, admission, false)
    }

    /// The enclosing retained grammar has already charged each value and
    /// checked its custody. Original type relations, metadata, binding and
    /// Source identity still run on the very same allowance.
    pub(crate) fn template_producer_spec_after_value_admission<V: RuntimeStoredValue>(
        &self,
        program: &RuntimeTaskSourceProgram,
        arguments: RuntimeTaskTemplateArguments<'_, V>,
        binding: Option<&RuntimeFunctionEffectInstantiation>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<NeedProducerSpec<RuntimeTaskSource>, RuntimeTaskProducerSourceError> {
        self.template_producer_spec_with_admission(program, arguments, binding, admission, true)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one closed Thread/AwaitMany input algebra preserves preflight, ownership, type and canonical argument order"
    )]
    fn template_producer_spec_with_admission<V: RuntimeStoredValue>(
        &self,
        program: &RuntimeTaskSourceProgram,
        arguments: RuntimeTaskTemplateArguments<'_, V>,
        binding: Option<&RuntimeFunctionEffectInstantiation>,
        admission: &mut RuntimeRetainedValueAdmission,
        values_admitted: bool,
    ) -> Result<NeedProducerSpec<RuntimeTaskSource>, RuntimeTaskProducerSourceError> {
        admission.status()?;
        let captures = arguments.captures();
        admission.validate_metadata_collection(captures.len())?;
        let task_source = self
            .request_endpoint()
            .task_source()
            .ok_or(RuntimeTaskProducerSourceError::RequestKind)?;
        let producer = task_source
            .producer_definition()
            .ok_or(RuntimeTaskProducerSourceError::RequestKind)?;
        if !admission
            .program_owner()
            .is_some_and(|owner| program.owns_source_for(self, owner))
        {
            return Err(RuntimeTaskProducerSourceError::OriginalProgram);
        }
        self.admit_invocation_binding(program, binding, admission)?;
        let mut locals = Vec::new();
        match (
            self.request_endpoint().program_template(),
            self.request_endpoint().operation(),
            &arguments,
        ) {
            (Some(template), _, RuntimeTaskTemplateArguments::ProgramTask { .. })
                if self.request_endpoint().kind() == EndpointKind::ProgramTask =>
            {
                admission.validate_metadata_collection(template.captures().len())?;
                locals.extend(template.captures().iter().map(|capture| capture.local));
            }
            (Some(template), _, RuntimeTaskTemplateArguments::FanoutProgramWorker { .. })
                if self.request_endpoint().kind() == EndpointKind::AwaitManyChild =>
            {
                admission.validate_metadata_collection(template.captures().len())?;
                locals.extend(template.captures().iter().map(|capture| capture.local));
            }
            (
                None,
                Some(FlowOp::AwaitMany { target, .. }),
                RuntimeTaskTemplateArguments::AwaitManyBase { .. },
            ) if self.request_endpoint().kind() == EndpointKind::AwaitManyBase => {
                locals = arguments.capture_locals(target, admission)?;
            }
            (
                None,
                Some(FlowOp::AwaitMany { target, .. }),
                RuntimeTaskTemplateArguments::AwaitManyBaseItems { items, .. },
            ) if values_admitted
                && self.request_endpoint().kind() == EndpointKind::AwaitManyBase =>
            {
                admission.validate_metadata_collection(items.len())?;
                locals = arguments.capture_locals(target, admission)?;
            }
            (
                None,
                Some(FlowOp::AwaitMany { target, .. }),
                RuntimeTaskTemplateArguments::AwaitManyChild { .. },
            ) if self.request_endpoint().kind() == EndpointKind::AwaitManyChild => {
                locals = arguments.capture_locals(target, admission)?;
            }
            _ => return Err(RuntimeTaskProducerSourceError::RequestKind),
        }
        if locals.len() != captures.len() {
            return Err(RuntimeTaskProducerSourceError::CaptureCount {
                actual: captures.len(),
                expected: locals.len(),
            });
        }
        admission.validate_metadata(&(
            producer.family,
            producer.contract,
            producer.producer_site,
            producer.handle_type,
            &producer.class,
            producer.priority,
            &producer.cancel_scope,
            producer.policy,
        ))?;
        if let RuntimeBodyTaskSource::Producer(template) = task_source {
            use crate::task::HostTaskTemplateOperation as Operation;
            let operation = &template.request.operation;
            admission.validate_metadata(&(
                operation.kind().semantic_tag(),
                &template.definition.debug_label,
            ))?;
            match operation {
                Operation::AssetLoad(kind) => admission.validate_metadata(&kind.semantic_tag())?,
                Operation::SystemInfo(kind) => admission.validate_metadata(&kind.semantic_tag())?,
                Operation::Custom {
                    capability,
                    operation,
                } => {
                    admission.validate_metadata(&(capability, operation))?;
                }
                _ => {}
            }
        }
        // Inspect only the source container header before any capture value is
        // projected. Children stay borrowed until its complete role preflight.
        let source_view =
            if let RuntimeTaskTemplateArguments::AwaitManyBase { source, .. } = &arguments {
                let view = source.view();
                let count = match view {
                    RuntimeValueView::Tuple(items) => items.len(),
                    RuntimeValueView::Sequence(items) => items.len().map_err(|error| {
                        let error = AwbcRuntimeValueSnapshotError::from(error);
                        admission.retain_failure(error.clone());
                        error
                    })?,
                    _ => return Err(RuntimeTaskProducerSourceError::SourceShape),
                };
                if u32::try_from(count).is_err() {
                    return Err(RuntimeTaskProducerSourceError::SourceCount { actual: count });
                }
                admission.validate_metadata_collection(count)?;
                Some((view, count))
            } else {
                None
            };
        for (index, (local, value)) in locals.iter().zip(captures).enumerate() {
            let ty = program
                .original()
                .local_declarations()
                .get(*local)
                .expect("the common seal admitted the original capture")
                .ty();
            let identity = program
                .original()
                .type_table()
                .get(ty)
                .expect("the common seal admitted the capture type")
                .semantic_identity();
            // The original Program owns its transfer request. Fanout capture
            // packets retain their existing Copy contract; no backend or type
            // identity grants a different custody requirement.
            let mode = match (
                self.request_endpoint().program_template(),
                self.request_endpoint().operation(),
            ) {
                (Some(template), _) => template.captures()[index].mode,
                (None, Some(FlowOp::AwaitMany { .. })) => crate::value::RuntimeLocalReadMode::Copy,
                _ => unreachable!("the complete operand grammar was checked"),
            };
            if values_admitted {
                admission.validate_admitted_typed_borrowed_in_invocation(
                    value.borrowed_value(),
                    identity,
                    binding,
                )?;
            } else if mode == crate::value::RuntimeLocalReadMode::Move {
                admission.validate_owned_typed_borrowed_in_invocation(
                    value.borrowed_value(),
                    identity,
                    binding,
                )?;
            } else {
                admission.validate_typed_borrowed_in_invocation(
                    value.borrowed_value(),
                    identity,
                    binding,
                )?;
            }
        }
        if let Some(template) = self.request_endpoint().program_template()
            && let crate::plan::RuntimeProgramTaskKernelRef::Fanout(fanout) = template.kernel()
        {
            let operand = |local| {
                let position = locals
                    .iter()
                    .position(|candidate| *candidate == local)
                    .expect("the admitted fanout declares its control captures");
                &captures[position]
            };
            let limit = operand(fanout.limit).borrowed_view();
            if !matches!(limit, RuntimeValueView::Scalar(crate::value::RuntimeScalarView::UInt(
                crate::value::RuntimeUInt::U32(limit))) if limit != 0)
            {
                return Err(RuntimeTaskProducerSourceError::FanoutLimit);
            }
            let RuntimeValueView::Sequence(items) = operand(fanout.source).borrowed_view() else {
                return Err(RuntimeTaskProducerSourceError::SourceShape);
            };
            let count = items.len().map_err(AwbcRuntimeValueSnapshotError::from)?;
            u32::try_from(count)
                .map_err(|_| RuntimeTaskProducerSourceError::SourceCount { actual: count })?;
            admission.validate_metadata_collection(count)?;
            if count > 1 {
                for capture in &fanout.worker.captures {
                    if capture.local != fanout.item {
                        admission.validate_borrowed(operand(capture.local).borrowed_value())?;
                    }
                }
            }
        }
        let captured: Vec<_> = captures.iter().map(V::borrowed_view).collect();
        let captured = RuntimeValueView::Tuple(RuntimeTupleView::Views(&captured));
        let digest = match arguments {
            RuntimeTaskTemplateArguments::ProgramTask { .. } => {
                admission.admitted_arguments_digest(captured)
            }
            RuntimeTaskTemplateArguments::FanoutProgramWorker { index, .. } => {
                admission.validate_metadata(&index)?;
                let fields = [
                    captured,
                    RuntimeValueView::Scalar(crate::value::RuntimeScalarView::UInt(
                        crate::value::RuntimeUInt::U32(index),
                    )),
                ];
                admission.admitted_arguments_digest(RuntimeValueView::Tuple(
                    RuntimeTupleView::Views(&fields),
                ))
            }
            RuntimeTaskTemplateArguments::AwaitManyBase { source, .. } => {
                let Some(FlowOp::AwaitMany { target, .. }) = self.request_endpoint().operation()
                else {
                    unreachable!("the complete operand grammar was checked")
                };
                let (view, count) = source_view.expect("the source header was preflighted");
                let ty = program
                    .original()
                    .type_table()
                    .get(target.source.ty())
                    .expect("the common seal admitted the original source container")
                    .semantic_identity();
                // Fanout takes custody of its evaluated source; this grants no Copy.
                if values_admitted {
                    admission.validate_admitted_typed_borrowed_in_invocation(
                        source.borrowed_value(),
                        ty,
                        binding,
                    )?;
                } else {
                    admission.validate_owned_typed_borrowed_in_invocation(
                        source.borrowed_value(),
                        ty,
                        binding,
                    )?;
                }
                let source: Vec<_> = match view {
                    RuntimeValueView::Tuple(items) => items.iter().collect(),
                    RuntimeValueView::Sequence(items) => (0..count)
                        .map(|index| {
                            items
                                .value_view(index)
                                .expect("admitted sequence owns every indexed item")
                        })
                        .collect(),
                    _ => unreachable!("source shape was checked"),
                };
                await_many_base_digest(admission, captured, &source)
            }
            RuntimeTaskTemplateArguments::AwaitManyBaseItems { items, .. } => {
                // The suspended owner already checked item types and custody.
                // The launch normalized a tuple or sequence to these same ordered fields.
                let items: Vec<_> = items.iter().map(V::borrowed_view).collect();
                await_many_base_digest(admission, captured, &items)
            }
            RuntimeTaskTemplateArguments::AwaitManyChild { index, item, .. } => {
                let Some(FlowOp::AwaitMany { target, .. }) = self.request_endpoint().operation()
                else {
                    unreachable!("the complete operand grammar was checked")
                };
                admission.validate_metadata(&index)?;
                let ty = program
                    .original()
                    .local_declarations()
                    .get(target.item_binding)
                    .expect("the common seal admitted the original item local")
                    .ty();
                let identity = program
                    .original()
                    .type_table()
                    .get(ty)
                    .expect("the common seal admitted the original item type")
                    .semantic_identity();
                if values_admitted {
                    admission.validate_admitted_typed_borrowed_in_invocation(
                        item.borrowed_value(),
                        identity,
                        binding,
                    )?;
                } else {
                    admission.validate_owned_typed_borrowed_in_invocation(
                        item.borrowed_value(),
                        identity,
                        binding,
                    )?;
                }
                let index = RuntimeValueView::Scalar(crate::value::RuntimeScalarView::UInt(
                    crate::value::RuntimeUInt::U32(index),
                ));
                let fields = [captured, index, item.view()];
                admission.admitted_arguments_digest(RuntimeValueView::Tuple(
                    RuntimeTupleView::Views(&fields),
                ))
            }
        }
        .map_err(|error| {
            let error = error;
            admission.retain_failure(error.clone());
            RuntimeTaskProducerSourceError::Admission(error)
        })?;
        let source = RuntimeTaskSource::from_borrowed(
            self,
            program,
            admission
                .program_owner()
                .ok_or(RuntimeTaskProducerSourceError::OriginalProgram)?,
        )
        .ok_or(RuntimeTaskProducerSourceError::OriginalProgram)?;
        Ok(NeedProducerSpec {
            family: source.task_plan().definition().family(),
            contract: producer.contract,
            plan: source,
            producer_site: producer.producer_site,
            handle_type: producer.handle_type,
            arguments: digest,
            binding: binding.cloned(),
        })
    }
}
