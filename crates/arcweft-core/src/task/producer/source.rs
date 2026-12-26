//! Source-bound producer specifications, before registry publication.

use crate::plan::body_semantic::flow::RuntimeBodyTaskSource;
use crate::plan::task_source::{RuntimeTaskSource, RuntimeTaskSourceProgram, RuntimeTaskSourceRef};
use crate::program_types::RuntimeFunctionEffectInstantiation;
use crate::task::{NeedProducerRuntimeArgument, NeedProducerSpec, RuntimeHostArgumentTemplate};
use crate::value::{
    AwbcRuntimeValueSnapshotError, RuntimeRetainedValueAdmission, RuntimeStoredValue,
};

mod template;
mod timeout;
pub(crate) use template::RuntimeTaskTemplateArguments;

#[derive(Debug, thiserror::Error)]
pub(crate) enum RuntimeTaskProducerSourceError {
    #[error("the completed source has a different producer request kind")]
    RequestKind,
    #[error("producer argument admission must select the exact original source program")]
    OriginalProgram,
    #[error("producer arguments have {actual} values; original request requires {expected}")]
    ArgumentCount { actual: usize, expected: usize },
    #[error("producer argument {index} differs from its original binding name")]
    ArgumentName { index: usize },
    #[error("producer argument {index} differs from its original role or spread")]
    ArgumentRole { index: usize },
    #[error("producer capture count is {actual}; original source requires {expected}")]
    CaptureCount { actual: usize, expected: usize },
    #[error("AwaitMany source is not its original sequence or homogeneous tuple")]
    SourceShape,
    #[error("AwaitMany source length {actual} exceeds the u32 child-index domain")]
    SourceCount { actual: usize },
    #[error("Program fanout limit must be a positive u32")]
    FanoutLimit,
    #[error(transparent)]
    Admission(#[from] AwbcRuntimeValueSnapshotError),
    #[error(transparent)]
    Request(#[from] crate::task::NeedProducerRequestError),
    #[error("original Host template rejected its evaluated arguments: {0}")]
    TemplateRequest(String),
    #[error(transparent)]
    Identity(#[from] crate::task::TaskIdentityError),
    #[error(transparent)]
    Task(#[from] crate::task::TaskEnsureError),
    #[error("stored task specification differs from its admitted original producer")]
    Specification,
}

impl From<RuntimeTaskProducerSourceError> for AwbcRuntimeValueSnapshotError {
    fn from(error: RuntimeTaskProducerSourceError) -> Self {
        match error {
            RuntimeTaskProducerSourceError::Admission(error) => error,
            error => Self::Message {
                message: error.to_string(),
            },
        }
    }
}

impl NeedProducerSpec<RuntimeTaskSource> {
    /// Finish an admitted Program request without cloning its original Source.
    /// Only this module can associate the declaration with its checked operands.
    fn into_program_request(
        self,
        generation: crate::task::GenerationId,
        definition: &crate::task::NeedProducerDefinition,
    ) -> Result<crate::task::TaskSpec, RuntimeTaskProducerSourceError> {
        let spec = crate::task::TaskSpec {
            generation,
            producer: crate::task::NeedProducerInstance::try_from(&self)?,
            class: definition.class.clone(),
            priority: definition.priority,
            cancel_scope: definition.cancel_scope.clone(),
            policy: definition.policy,
            outcome: definition.outcome(),
            request: crate::task::TaskRequest::Program(self.plan),
            debug_label: definition.debug_label.clone(),
        };
        spec.validate_outcome()?;
        Ok(spec)
    }
}

pub(crate) struct PreparedRuntimeSelectedProducer<'source, 'bank> {
    pub(super) source: &'source RuntimeTaskSourceRef<'source>,
    pub(super) program: &'source RuntimeTaskSourceProgram,
    pub(super) metadata: &'source crate::task::NeedProducerTaskPlan,
    arguments: &'source [RuntimeHostArgumentTemplate],
    pub(super) admission: &'bank mut RuntimeRetainedValueAdmission,
}

impl PreparedRuntimeSelectedProducer<'_, '_> {
    pub(crate) fn arguments(&self) -> &[RuntimeHostArgumentTemplate] {
        self.arguments
    }

    pub(crate) fn argument_types(&self) -> &[crate::pattern::RuntimeSemanticTypeId] {
        self.metadata.argument_types()
    }

    pub(crate) fn argument_name(&self, index: usize) -> Option<&str> {
        self.metadata
            .argument_name(index)
            .expect("prepared source has its exact binding count")
    }

    pub(super) fn producer_spec<V: RuntimeStoredValue>(
        &mut self,
        arguments: &[NeedProducerRuntimeArgument<V>],
        binding: Option<&RuntimeFunctionEffectInstantiation>,
    ) -> Result<NeedProducerSpec<RuntimeTaskSource>, RuntimeTaskProducerSourceError> {
        let admission = &mut self.admission;
        admission.status()?;
        admission.validate_metadata_collection(arguments.len())?;
        if arguments.len() != self.metadata.argument_types().len() {
            return Err(RuntimeTaskProducerSourceError::ArgumentCount {
                actual: arguments.len(),
                expected: self.metadata.argument_types().len(),
            });
        }
        for (index, argument) in arguments.iter().enumerate() {
            admission.validate_metadata(&argument.name)?;
            if self.metadata.argument_name(index) != Some(argument.name.as_deref()) {
                return Err(RuntimeTaskProducerSourceError::ArgumentName { index });
            }
        }
        self.source
            .admit_invocation_binding(self.program, binding, admission)?;
        for (argument, expected) in arguments.iter().zip(self.metadata.argument_types()) {
            admission.validate_typed_borrowed_in_invocation(
                argument.value.borrowed_value(),
                *expected,
                binding,
            )?;
        }
        let arguments = crate::entry::schema::canonical_runtime_tuple_digest(
            arguments.iter().map(|argument| &argument.value),
            admission.work().limits().platform_encoded_bytes(),
        )
        .map_err(|error| {
            let error = AwbcRuntimeValueSnapshotError::from(error);
            admission.retain_failure(error.clone());
            RuntimeTaskProducerSourceError::Admission(error)
        })?;
        let source = RuntimeTaskSource::from_borrowed(
            self.source,
            self.program,
            admission
                .program_owner()
                .ok_or(RuntimeTaskProducerSourceError::OriginalProgram)?,
        )
        .ok_or(RuntimeTaskProducerSourceError::OriginalProgram)?;
        Ok(NeedProducerSpec {
            family: source.task_plan().definition().family(),
            contract: self.metadata.contract(),
            plan: source,
            producer_site: self.metadata.site(),
            handle_type: crate::task::TaskHandleType::Need {
                payload: crate::task::RuntimeTypeSemanticDigest::from_bytes(
                    *self.metadata.payload_type().as_bytes(),
                ),
            },
            arguments,
            binding: binding.cloned(),
        })
    }
}

impl RuntimeTaskSourceRef<'_> {
    /// The declaration, the actual backend and every operand share one bank.
    /// In particular, an empty argument tuple is not evidence for a binding.
    fn admit_invocation_binding(
        &self,
        program: &RuntimeTaskSourceProgram,
        binding: Option<&RuntimeFunctionEffectInstantiation>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<(), RuntimeTaskProducerSourceError> {
        if !admission
            .program_owner()
            .is_some_and(|owner| program.owns_source_for(self, owner))
        {
            return Err(RuntimeTaskProducerSourceError::OriginalProgram);
        }
        admission.admit_composite(
            crate::entry::schema::value_encoding::ValueAdmissionOrigin::Live,
            |owner, resources| {
                let Some(site) = self.request_endpoint().function_id() else {
                    return if binding.is_none() {
                        Ok(())
                    } else {
                        Err(AwbcRuntimeValueSnapshotError::Message {
                            message: "line task source has no function instantiation".into(),
                        })
                    };
                };
                if let Some(binding) = binding {
                    resources.function_instantiation(
                        binding,
                        crate::entry::schema::value_budget::ResourceByteKind::Metadata,
                    )?;
                }
                program
                    .original()
                    .validate_function_instantiation(site, binding, &resources.work())
                    .map_err(|error| {
                        resources.work().failure().map_or_else(
                            || AwbcRuntimeValueSnapshotError::from(error),
                            AwbcRuntimeValueSnapshotError::from,
                        )
                    })?;
                if let (Some(crate::task::RuntimeProgramOwner::Awbc(executable)), Some(binding)) =
                    (owner, binding)
                    && !binding.is_valid_with_work(executable.as_ref(), &resources.work())
                {
                    return Err(resources.work().failure().map_or_else(
                        || {
                            crate::value::RuntimeFunctionApplyError::InvalidEffectInstantiation {
                                site,
                            }
                            .into()
                        },
                        Into::into,
                    ));
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Bounds the original operand grammar before evaluation allocates argument
    /// storage or copies a binding name. This token borrows the same value bank.
    pub(crate) fn prepare_selected_producer<'source, 'bank>(
        &'source self,
        program: &'source RuntimeTaskSourceProgram,
        admission: &'bank mut RuntimeRetainedValueAdmission,
    ) -> Result<PreparedRuntimeSelectedProducer<'source, 'bank>, RuntimeTaskProducerSourceError>
    {
        admission.status()?;
        let Some(RuntimeBodyTaskSource::Start(target)) = self.request_endpoint().task_source()
        else {
            return Err(RuntimeTaskProducerSourceError::RequestKind);
        };
        if !admission
            .program_owner()
            .is_some_and(|owner| program.owns_source_for(self, owner))
        {
            return Err(RuntimeTaskProducerSourceError::OriginalProgram);
        }
        let metadata = target.plan();
        metadata.admit_retained_metadata(admission)?;
        admission.validate_metadata_collection(target.arguments().len())?;
        if target.arguments().len() != metadata.argument_types().len() {
            return Err(RuntimeTaskProducerSourceError::ArgumentCount {
                actual: target.arguments().len(),
                expected: metadata.argument_types().len(),
            });
        }
        for (index, argument) in target.arguments().iter().enumerate() {
            admission.validate_metadata(&argument.name())?;
            if !metadata
                .request()
                .argument_binding(index)
                .is_some_and(|binding| binding.accepts_source_name(argument.name()))
            {
                return Err(RuntimeTaskProducerSourceError::ArgumentName { index });
            }
            if argument.is_spread() {
                return Err(RuntimeTaskProducerSourceError::ArgumentRole { index });
            }
        }
        Ok(PreparedRuntimeSelectedProducer {
            source: self,
            program,
            metadata,
            arguments: target.arguments(),
            admission,
        })
    }

    #[cfg(test)]
    /// Uses the original issued row, canonical request and existing value bank.
    pub(crate) fn selected_producer_spec<V: RuntimeStoredValue>(
        &self,
        program: &RuntimeTaskSourceProgram,
        arguments: &[NeedProducerRuntimeArgument<V>],
        binding: Option<&RuntimeFunctionEffectInstantiation>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<NeedProducerSpec<RuntimeTaskSource>, RuntimeTaskProducerSourceError> {
        self.prepare_selected_producer(program, admission)?
            .producer_spec(arguments, binding)
    }
    /// Admits source operands before host argument expansion or request
    /// projection. The original operand grammar and the actual backend's value
    /// authority remain distinct, including for a compiled AWBC execution.
    #[cfg(test)]
    pub(crate) fn host_producer_spec<V: RuntimeStoredValue>(
        &self,
        program: &RuntimeTaskSourceProgram,
        arguments: &[RuntimeHostArgumentTemplate<V>],
        binding: Option<&RuntimeFunctionEffectInstantiation>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<NeedProducerSpec<RuntimeTaskSource>, RuntimeTaskProducerSourceError> {
        admission.status()?;
        admission.validate_metadata_collection(arguments.len())?;
        let Some(RuntimeBodyTaskSource::Host(target)) = self.request_endpoint().task_source()
        else {
            return Err(RuntimeTaskProducerSourceError::RequestKind);
        };
        let Some(owner) = admission.program_owner() else {
            return Err(RuntimeTaskProducerSourceError::OriginalProgram);
        };
        if !program.owns_source_for(self, owner) {
            return Err(RuntimeTaskProducerSourceError::OriginalProgram);
        }
        admission.validate_metadata(&(
            target.producer.contract,
            target.producer.site,
            &target.public_id,
            &target.capability,
            &target.operation,
            target.contract,
            target.deterministic,
        ))?;
        if arguments.len() != target.args.len() {
            return Err(RuntimeTaskProducerSourceError::ArgumentCount {
                actual: arguments.len(),
                expected: target.args.len(),
            });
        }
        // Check the complete operand shape before the first value projection.
        for (index, (argument, expected)) in arguments.iter().zip(&target.args).enumerate() {
            admission.validate_metadata(&argument.name())?;
            if argument.name() != expected.name() {
                return Err(RuntimeTaskProducerSourceError::ArgumentName { index });
            }
            if argument.identity() != expected.identity()
                || argument.semantic_tag() != expected.semantic_tag()
            {
                return Err(RuntimeTaskProducerSourceError::ArgumentRole { index });
            }
        }
        self.admit_invocation_binding(program, binding, admission)?;
        for (argument, expected) in arguments.iter().zip(&target.args) {
            let ty = program
                .original()
                .type_table()
                .get(expected.value().ty())
                .expect("the common seal admitted every original host operand type")
                .semantic_identity();
            admission.validate_typed_borrowed_in_invocation(
                argument.value().borrowed_value(),
                ty,
                binding,
            )?;
        }
        let arguments = crate::entry::schema::canonical_runtime_tuple_digest(
            arguments.iter().map(RuntimeHostArgumentTemplate::value),
            admission.work().limits().platform_encoded_bytes(),
        )
        .map_err(|error| {
            let error = AwbcRuntimeValueSnapshotError::from(error);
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
        let payload = program
            .original()
            .type_table()
            .get(target.result)
            .expect("the common seal admitted the original host result type")
            .semantic_identity();
        Ok(NeedProducerSpec {
            family: source.task_plan().definition().family(),
            contract: target.producer.contract,
            plan: source,
            producer_site: target.producer.site,
            handle_type: crate::task::TaskHandleType::Need {
                payload: crate::task::RuntimeTypeSemanticDigest::from_bytes(*payload.as_bytes()),
            },
            arguments,
            binding: binding.cloned(),
        })
    }
}
