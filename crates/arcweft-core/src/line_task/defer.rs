use crate::runtime_id::{RuntimeDeferRegistrationId, RuntimeDeferSiteId};
use crate::scope::{RuntimeDeferOutcomeFilter, ScopeExit};
use crate::value::{AwbcRuntimeValueSnapshotError, RuntimeValue, RuntimeValueView};
use serde::{Deserialize, Serialize};

/// One dynamic defer registration retained by its dialogue activation.
///
/// The site identifies the executable body, while repeated registrations of
/// the same site remain distinct stack entries with their own captured values.
/// Live capture custody cannot be cloned.
///
/// ```compile_fail
/// use arcweft_core::line_task::RuntimeLineDeferredRegistration;
/// fn duplicate(value: &RuntimeLineDeferredRegistration) {
///     let _: RuntimeLineDeferredRegistration = value.clone();
/// }
/// ```
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "V: crate::value::InertRuntimeValueStorage",
        deserialize = "V: crate::value::InertRuntimeValueStorage"
    )
)]
pub struct RuntimeLineDeferredRegistration<V = RuntimeValue> {
    id: RuntimeDeferRegistrationId,
    site: RuntimeDeferSiteId,
    outcome_filter: RuntimeDeferOutcomeFilter,
    captures: Vec<V>,
}

impl<V> RuntimeLineDeferredRegistration<V> {
    /// Physical custody of received handles in this sole packet. Local handles
    /// keep the activation ledger's LineScope/ScopedDefer authority.
    pub(crate) fn received_handle_slots(
        &self,
        execution: crate::runtime_id::ExecutionInstanceId,
        activation: &crate::runtime_id::DialogueActivationId,
    ) -> Result<
        std::collections::BTreeMap<
            crate::runtime_id::RuntimeLineHandleToken,
            crate::value::ownership::RuntimeOwnedSlotId,
        >,
        super::LineRuntimeError,
    >
    where
        V: crate::value::RuntimeStoredValue,
    {
        let mut slots = std::collections::BTreeMap::new();
        for (ordinal, value) in self.captures.iter().enumerate() {
            let slot = crate::value::ownership::RuntimeOwnedSlotId::LineDeferCapture {
                execution,
                activation: *activation,
                registration: self.id,
                ordinal: u32::try_from(ordinal)
                    .map_err(|_| super::LineRuntimeError::OwnedSlotOverflow)?,
            };
            for handle in value
                .borrowed_view()
                .line_handle_projection()
                .map_err(|_| super::LineRuntimeError::InvalidHandlePayload)?
            {
                if handle.token().activation() != activation
                    && slots.insert(handle.token().clone(), slot).is_some()
                {
                    return Err(super::LineRuntimeError::DuplicateHandleOccurrence);
                }
            }
        }
        Ok(slots)
    }

    pub(crate) fn admit_retained(
        &self,
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
    ) -> Result<(), crate::value::AwbcRuntimeValueSnapshotError>
    where
        V: crate::value::RuntimeStoredValue,
    {
        Self::admit_retained_header(
            admission,
            self.id,
            self.site,
            self.outcome_filter,
            self.captures.len(),
        )?;
        for capture in &self.captures {
            admission.validate_owned_borrowed(capture.borrowed_value())?;
        }
        admission.admit_composite(V::admission_origin(), |owner, resources| {
            if let Some(owner) = owner {
                self.admit_original_capture_types(owner, resources)?;
            }
            Ok(())
        })
    }

    pub(crate) fn admit_retained_header(
        admission: &mut crate::value::RuntimeRetainedValueAdmission,
        id: RuntimeDeferRegistrationId,
        site: RuntimeDeferSiteId,
        outcome_filter: RuntimeDeferOutcomeFilter,
        capture_count: usize,
    ) -> Result<(), crate::value::AwbcRuntimeValueSnapshotError> {
        admission.validate_metadata(&(id, site, outcome_filter))?;
        admission.validate_metadata_collection(capture_count)
    }

    /// Checks the retained packet against the original deferred body's ABI
    /// while all values are still borrowed and share their enclosing bank.
    pub(crate) fn admit_original_capture_types(
        &self,
        owner: &crate::task::RuntimeProgramOwner,
        resources: &crate::entry::schema::value_encoding::ValueResourceAdmission,
    ) -> Result<(), crate::value::AwbcRuntimeValueSnapshotError>
    where
        V: crate::value::RuntimeStoredValue,
    {
        Self::admit_original_capture_views(
            self.site,
            self.captures.iter().map(V::borrowed_view),
            V::admission_origin(),
            owner,
            resources,
        )
    }

    pub(crate) fn admit_original_capture_views<'value>(
        site: RuntimeDeferSiteId,
        captures: impl ExactSizeIterator<Item = RuntimeValueView<'value>>,
        origin: crate::entry::schema::value_encoding::ValueAdmissionOrigin,
        owner: &crate::task::RuntimeProgramOwner,
        resources: &crate::entry::schema::value_encoding::ValueResourceAdmission,
    ) -> Result<(), AwbcRuntimeValueSnapshotError> {
        let invalid = || crate::value::AwbcRuntimeValueSnapshotError::Message {
            message: super::LineRuntimeError::InvalidRestoredDeferredState.to_string(),
        };
        let missing = || crate::value::AwbcRuntimeValueSnapshotError::Message {
            message: super::LineRuntimeError::UnknownDeferredSite { site }.to_string(),
        };
        match owner {
            crate::task::RuntimeProgramOwner::Plan(plan) => {
                let site = plan.defer_function_site(site).ok_or_else(missing)?;
                let function = plan.function_sites().get(site).ok_or_else(invalid)?;
                if function.inputs().len() != captures.len()
                    || !plan.type_table().get(function.result()).is_some_and(|ty| {
                        matches!(
                            ty.projection(),
                            crate::plan::RuntimePlanTypeProjection::Unit
                        )
                    })
                {
                    return Err(invalid());
                }
                for (value, input) in captures.zip(function.inputs()) {
                    crate::program_types::RuntimeProgramValueType::Plan {
                        program: &plan.inventory,
                        ty: input.pattern().ty(),
                    }
                    .validate_snapshot_storage(
                        value,
                        &resources.work(),
                        origin,
                    )?;
                }
            }
            crate::task::RuntimeProgramOwner::Awbc(program) => {
                let function_id = program.defer_sites.get(site.index()).ok_or_else(missing)?;
                let function = program
                    .functions
                    .get(function_id.index())
                    .ok_or_else(invalid)?;
                let signature = program
                    .signatures
                    .get(function.signature.index())
                    .ok_or_else(invalid)?;
                if signature.params.len() != captures.len()
                    || !signature.result.is_some_and(|result| {
                        program.runtime_types.get(result.index()).is_some_and(|ty| {
                            matches!(ty.shape(), crate::awbc::schema::AwbcRuntimeTypeShape::Unit)
                        })
                    })
                {
                    return Err(invalid());
                }
                for (value, expected) in captures.zip(&signature.params) {
                    crate::program_types::RuntimeProgramValueType::Awbc {
                        program,
                        ty: *expected,
                    }
                    .validate_snapshot_storage(
                        value,
                        &resources.work(),
                        origin,
                    )?;
                }
            }
        }
        Ok(())
    }

    #[must_use]
    pub(crate) fn new(
        id: RuntimeDeferRegistrationId,
        site: RuntimeDeferSiteId,
        outcome_filter: RuntimeDeferOutcomeFilter,
        captures: Vec<V>,
    ) -> Self {
        Self {
            id,
            site,
            outcome_filter,
            captures,
        }
    }

    #[must_use]
    pub const fn id(&self) -> RuntimeDeferRegistrationId {
        self.id
    }

    #[must_use]
    pub const fn site(&self) -> RuntimeDeferSiteId {
        self.site
    }

    #[must_use]
    pub const fn outcome_filter(&self) -> RuntimeDeferOutcomeFilter {
        self.outcome_filter
    }

    #[must_use]
    pub fn captures(&self) -> &[V] {
        &self.captures
    }

    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        RuntimeDeferRegistrationId,
        RuntimeDeferSiteId,
        RuntimeDeferOutcomeFilter,
        Vec<V>,
    ) {
        (self.id, self.site, self.outcome_filter, self.captures)
    }
}

/// One executor-owned child currently running a line-root defer body.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RuntimeDeferInFlight {
    pub(crate) id: RuntimeDeferRegistrationId,
    pub(crate) site: RuntimeDeferSiteId,
}

/// The fixed exit reason and at most one active deferred body for one line.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RuntimeDeferUnwindState {
    pub(crate) exit: ScopeExit,
    pub(crate) inflight: Option<RuntimeDeferInFlight>,
}

/// One atomic LIFO transition selected by the shared activation.
pub(crate) enum RuntimeDeferUnwindStep {
    Run(RuntimeLineDeferredRegistration),
    Skipped(RuntimeDeferRegistrationId),
}

/// A lexical defer keeps its capture packet in the owning frame until the
/// shared line ledger has accepted the transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RuntimeScopedDeferDecision {
    Run,
    Skipped,
}

pub(crate) type AwbcRuntimeDeferredRegistrationSnapshot =
    RuntimeLineDeferredRegistration<crate::value::AwbcRuntimeValueSnapshot>;

impl Clone for AwbcRuntimeDeferredRegistrationSnapshot {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            site: self.site,
            outcome_filter: self.outcome_filter,
            captures: self.captures.clone(),
        }
    }
}

impl AwbcRuntimeDeferredRegistrationSnapshot {
    pub(crate) fn from_admitted_live(
        registration: &RuntimeLineDeferredRegistration,
        owner: Option<&crate::task::RuntimeProgramOwner>,
    ) -> Result<Self, crate::value::AwbcRuntimeValueSnapshotError> {
        Ok(Self {
            id: registration.id,
            site: registration.site,
            outcome_filter: registration.outcome_filter,
            captures: registration
                .captures
                .iter()
                .map(|value| {
                    crate::value::AwbcRuntimeValueSnapshot::from_admitted_storage(value, owner)
                })
                .collect::<Result<_, _>>()?,
        })
    }

    pub(crate) fn into_admitted_live<'a>(
        self,
        owner: impl Into<crate::value::RuntimeValueRestoreContext<'a>>,
    ) -> Result<RuntimeLineDeferredRegistration, crate::value::AwbcRuntimeValueSnapshotError> {
        let owner = owner.into();
        Ok(RuntimeLineDeferredRegistration::new(
            self.id,
            self.site,
            self.outcome_filter,
            self.captures
                .into_iter()
                .map(|capture| capture.into_admitted_runtime_value(owner))
                .collect::<Result<_, _>>()?,
        ))
    }
}
