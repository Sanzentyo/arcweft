//! Accepted producer definitions. Dynamic argument values enter the canonical
//! value visitor before the sole producer-instance issuer constructs a spec.

use super::*;
use crate::step::RuntimeHostCallId;
use crate::value::{LiveRuntimeValueView, RuntimePayload, RuntimeStoredValue, RuntimeValueView};

const HOST_CALL_CANCEL_SCOPE: &str = "runtime-host-call";

/// Static call producer seal emitted from the accepted semantic expression.
#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize,
)]
#[serde(deny_unknown_fields)]
pub struct HostCallProducerDefinition<Plan = TaskPlanSemanticDigest> {
    pub contract: NeedProducerContractDigest,
    pub plan: Plan,
    pub site: NeedProducerSiteDigest,
}

impl HostCallProducerDefinition<crate::plan::RuntimeTaskPlanBuildCoordinate> {
    pub(crate) fn sealed_definition(
        &self,
    ) -> Result<HostCallProducerDefinition, NeedProducerAdmissionError> {
        let plan = self
            .plan
            .sealed_plan()
            .ok_or(NeedProducerAdmissionError::UnsealedTaskPlan)?
            .key();
        Ok(HostCallProducerDefinition {
            contract: self.contract,
            plan,
            site: self.site,
        })
    }
}

impl HostCallProducerDefinition {
    pub(crate) fn instantiate(
        self,
        id: &RuntimeHostCallId,
        generation: GenerationId,
        result: crate::pattern::RuntimeSemanticTypeId,
        request: HostTaskRequest,
    ) -> Result<TaskSpec, NeedProducerAdmissionError> {
        self.instantiate_with_view(
            id,
            generation,
            result,
            request,
            RuntimePayload::borrowed_view,
        )
    }

    pub(crate) fn instantiate_copy(
        self,
        id: &RuntimeHostCallId,
        generation: GenerationId,
        result: crate::pattern::RuntimeSemanticTypeId,
        request: HostTaskRequest<LiveRuntimeValueView<'_>>,
    ) -> Result<TaskSpec, NeedProducerAdmissionError> {
        let limits = crate::entry::RuntimeSchemaLimits::engine_default();
        let spec =
            self.instantiate_with_view(id, generation, result, request, |view| view.inspect())?;
        let mut resources =
            crate::entry::schema::value_encoding::ValueResourceAdmission::live(limits);
        spec.validate_descriptor_inputs(&mut resources, 0, |view| view.inspect())
            .map_err(|_| NeedProducerAdmissionError::InvalidProducerArguments)?;
        spec.map_storage_admitted(
            |value| {
                value
                    .copy_unrestricted()
                    .map(RuntimePayload::from)
                    .ok_or(NeedProducerAdmissionError::InvalidProducerArguments)
            },
            Ok,
        )
    }

    fn instantiate_with_view<P>(
        self,
        id: &RuntimeHostCallId,
        generation: GenerationId,
        result: crate::pattern::RuntimeSemanticTypeId,
        request: HostTaskRequest<P>,
        view: impl for<'v> Fn(&'v P) -> RuntimeValueView<'v>,
    ) -> Result<TaskSpec<P>, NeedProducerAdmissionError> {
        if !matches!(request, HostTaskRequest::Custom { .. }) {
            return Err(NeedProducerAdmissionError::InvalidProducerArguments);
        }
        Ok(TaskSpec {
            generation,
            producer: self.issued_producer(
                id,
                result,
                &request,
                crate::entry::RuntimeSchemaLimits::engine_default().max_encoded_bytes,
                view,
            )?,
            class: TaskClass::Background,
            priority: TaskPriority(0),
            cancel_scope: CancelScopeId(HOST_CALL_CANCEL_SCOPE.to_owned()),
            policy: TaskPolicy::AlwaysStart,
            outcome: TaskOutcomeContract::program(result),
            debug_label: request.descriptor_host_call_id(),
            request: request.into(),
        })
    }

    pub(crate) fn matches_issued<P: RuntimeStoredValue>(
        self,
        id: &RuntimeHostCallId,
        result: crate::pattern::RuntimeSemanticTypeId,
        spec: &TaskSpec<P>,
        max_encoded_bytes: u64,
    ) -> bool {
        let Some(request @ HostTaskRequest::Custom { .. }) = spec.request.as_host() else {
            return false;
        };
        spec.class == TaskClass::Background
            && spec.priority == TaskPriority(0)
            && spec.cancel_scope.0 == HOST_CALL_CANCEL_SCOPE
            && spec.policy == TaskPolicy::AlwaysStart
            && spec.outcome == TaskOutcomeContract::program(result)
            && self
                .issued_producer(id, result, request, max_encoded_bytes, P::borrowed_view)
                .is_ok_and(|expected| expected == spec.producer)
    }

    pub(crate) fn issued_producer<'v, P: 'v>(
        self,
        id: &RuntimeHostCallId,
        result: crate::pattern::RuntimeSemanticTypeId,
        request: &'v HostTaskRequest<P>,
        max_encoded_bytes: u64,
        view: impl Fn(&'v P) -> RuntimeValueView<'v>,
    ) -> Result<NeedProducerInstance, NeedProducerAdmissionError> {
        let arguments = crate::entry::schema::value_encoding::retained_host_call_digest(
            id,
            request,
            max_encoded_bytes,
            view,
        )
        .map_err(|_| NeedProducerAdmissionError::InvalidProducerArguments)?;
        Ok(NeedProducerInstance::try_from(&NeedProducerSpec::new(
            NeedProducerFamily::HostAdapterTask,
            self.contract,
            self.plan,
            self.site,
            TaskHandleType::Need {
                payload: RuntimeTypeSemanticDigest::from_bytes(*result.as_bytes()),
            },
            arguments,
        ))?)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NeedProducerDefinition<Plan = crate::plan::RuntimeTaskPlanBuildCoordinate> {
    pub function: crate::plan::RuntimeFunctionDefinitionIdentity,
    pub family: NeedProducerFamily,
    pub contract: NeedProducerContractDigest,
    pub plan: Plan,
    pub producer_site: NeedProducerSiteDigest,
    /// Sole language carrier and payload declaration. Every launch derives its
    /// outcome from this same original-program type.
    pub handle_type: super::TaskHandleType,
    pub class: TaskClass,
    pub priority: TaskPriority,
    pub cancel_scope: CancelScopeId,
    pub policy: TaskPolicy,
    pub debug_label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NeedProducerTemplate<
    Plan = crate::plan::RuntimeTaskPlanBuildCoordinate,
    Request = HostTaskRequestTemplate,
> {
    pub definition: NeedProducerDefinition<Plan>,
    pub request: Request,
}

impl<Plan> NeedProducerDefinition<Plan> {
    #[must_use]
    pub const fn outcome(&self) -> TaskOutcomeContract {
        TaskOutcomeContract::Program {
            payload: crate::pattern::RuntimeSemanticTypeId::from_bytes(
                *self.handle_type.payload_type().as_bytes(),
            ),
        }
    }
}

impl NeedProducerDefinition {
    /// Definition emitted for the executable body of this Program producer.
    pub fn program_body_definition(&self) -> crate::plan::RuntimeFunctionDefinitionIdentity {
        self.function
            .generated_child(crate::plan::RuntimeGeneratedFunctionRole::TaskBody)
    }

    pub(crate) fn encode_control_metadata(
        &self,
        encoder: &mut super::semantic::TaskSemanticEncoder<'_>,
    ) {
        encoder.digest(self.function.as_bytes());
        encoder.tag(self.family.semantic_tag());
        encoder.digest(self.contract.as_bytes());
        encoder.digest(self.producer_site.as_bytes());
        encoder.tag(self.handle_type.semantic_tag());
        encoder.digest(self.handle_type.payload_type().as_bytes());
        encoder.tag(self.class.semantic_tag());
        encoder.ordinal(self.priority.0.cast_unsigned());
        encoder.string(&self.cancel_scope.0);
        encoder.tag(self.policy.semantic_tag());
    }
}

impl<Plan, Request> NeedProducerTemplate<Plan, Request> {
    #[must_use]
    pub const fn outcome(&self) -> TaskOutcomeContract {
        self.definition.outcome()
    }
}

impl NeedProducerTemplate {
    pub(crate) fn encode_control_metadata(
        &self,
        encoder: &mut super::semantic::TaskSemanticEncoder<'_>,
    ) {
        self.definition.encode_control_metadata(encoder);
        self.request.operation.encode_control(encoder);
        encoder.count(self.request.captures.len());
        for capture in &self.request.captures {
            if encoder.status().is_err() {
                return;
            }
            encoder.enter_role();
            encoder.ordinal(capture.get().get());
        }
    }
}

impl AwaitManyTarget {
    /// Visits the first occurrence in source order before the union retains
    /// its ID. The caller bounds/charges each slot before either owner grows.
    pub(crate) fn try_visit_captures<E>(
        &self,
        mut visit: impl FnMut(crate::runtime_id::RuntimeLocalDeclarationId) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut seen = std::collections::BTreeSet::new();
        for local in self
            .base
            .request
            .captures()
            .iter()
            .chain(self.child.request.captures())
        {
            if !seen.contains(local) {
                visit(*local)?;
                seen.insert(*local);
            }
        }
        Ok(())
    }

    pub fn captures(
        &self,
    ) -> impl Iterator<Item = crate::runtime_id::RuntimeLocalDeclarationId> + '_ {
        let mut seen = std::collections::BTreeSet::new();
        self.base
            .request
            .captures()
            .iter()
            .chain(self.child.request.captures())
            .copied()
            .filter(move |local| seen.insert(*local))
    }
}
