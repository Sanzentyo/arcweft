//! Immutable callable values leased to one program-owned state definition.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

use crate::entry::RuntimeSchemaLimits;
use crate::pattern::RuntimeSemanticTypeId;
use crate::plan::{
    RuntimeCallableInputSource, RuntimeCallableParameterKind, RuntimeCallableRetainedRole,
};
use crate::runtime_id::RuntimeCallableStateId;
use crate::task::RuntimeProgramOwner;

use super::RuntimeValue;

mod application;
mod input_order;
mod specialization;
#[cfg(test)]
mod tests;
pub(crate) use application::{
    RuntimeCallableApplication, RuntimeCallableBodyReference, RuntimeCallableInvocation,
    RuntimeCallableMaterializedArgument, RuntimeCallableZeroArgInvocationProof,
};
pub use application::{RuntimeCallablePendingGroup, RuntimeCallablePendingSnapshot};
pub use input_order::{RuntimeInputOrder, RuntimeInputOrderError};

/// A rejected application retains every evaluated input for the caller's
/// failure/cleanup transaction. It is deliberately not Clone.
#[derive(Debug)]
pub(crate) struct RuntimeCallableOwnedInputError<T> {
    reason: RuntimeCallableValueError,
    owned: T,
}

impl<T> RuntimeCallableOwnedInputError<T> {
    pub(crate) const fn new(reason: RuntimeCallableValueError, owned: T) -> Self {
        Self { reason, owned }
    }

    #[cfg(test)]
    pub(crate) const fn reason(&self) -> &RuntimeCallableValueError {
        &self.reason
    }

    pub(crate) fn into_parts(self) -> (RuntimeCallableValueError, T) {
        (self.reason, self.owned)
    }
}

impl<T> std::fmt::Display for RuntimeCallableOwnedInputError<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.reason.fmt(formatter)
    }
}

/// A callable retains values, never a second copy of its ABI or code contract.
#[derive(Clone)]
pub struct RuntimeCallableValue {
    owner: RuntimeProgramOwner,
    state: RuntimeCallableStateId,
    retained: Box<[RuntimeValue]>,
    retained_order: RuntimeInputOrder,
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimeCallableValueError {
    #[error(transparent)]
    InputOrder(#[from] RuntimeInputOrderError),
    #[error("pending callable {state} resource admission failed: {source}")]
    PendingResource {
        state: RuntimeCallableStateId,
        source: Box<crate::entry::RuntimeSchemaError>,
    },
    #[error("callable state {state} requires a checked type specialization before application")]
    RequiresSpecialization { state: RuntimeCallableStateId },
    #[error("callable state {state} is absent from its program")]
    MissingState { state: RuntimeCallableStateId },
    #[error("callable state {state} refers to an absent type")]
    MissingType { state: RuntimeCallableStateId },
    #[error("callable value belongs to another executable program")]
    ForeignProgram,
    #[error("callable specialization {specialization} is absent from its program")]
    MissingSpecialization {
        specialization: crate::runtime_id::RuntimeCallableSpecializationId,
    },
    #[error("callable state {state} is not a source of specialization {specialization}")]
    SpecializationSource {
        specialization: crate::runtime_id::RuntimeCallableSpecializationId,
        state: RuntimeCallableStateId,
    },
    #[error("callable state {actual} does not match checked input state {expected}")]
    UnexpectedState {
        expected: RuntimeCallableStateId,
        actual: RuntimeCallableStateId,
    },
    #[error("callable state {state} retains {actual} values, expected {expected}")]
    RetainedCount {
        state: RuntimeCallableStateId,
        expected: usize,
        actual: usize,
    },
    #[error("callable state {state} retained value {position} is invalid: {error}")]
    RetainedType {
        state: RuntimeCallableStateId,
        position: usize,
        error: Box<crate::program_types::RuntimeProgramTypeError>,
    },
    #[error("callable state {state} argument count is {actual}, expected {expected}")]
    ArgumentCount {
        state: RuntimeCallableStateId,
        expected: usize,
        actual: usize,
    },
    #[error("callable state {state} argument {position} is invalid: {error}")]
    ArgumentType {
        state: RuntimeCallableStateId,
        position: usize,
        error: Box<crate::program_types::RuntimeProgramTypeError>,
    },
    #[error("callable state {state} requires an attached argument")]
    RequiredAttached { state: RuntimeCallableStateId },
    #[error("callable state {state} has an invalid input projection")]
    InputProjection { state: RuntimeCallableStateId },
    #[error("callable state {state} would duplicate an affine input {input:?}")]
    AffineInputProjection {
        state: RuntimeCallableStateId,
        input: RuntimeCallableInputSource,
    },
    #[error("callable state {state} retains an affine value and cannot be copied")]
    AffineCallableCopy { state: RuntimeCallableStateId },
    #[error("callable state {state} cannot be evaluated by a pure-expression consumer")]
    RequiresControlTransfer { state: RuntimeCallableStateId },
    #[error("callable state {state} has no admitted partial application for {arguments} arguments")]
    MissingPartial {
        state: RuntimeCallableStateId,
        arguments: usize,
    },
}

impl RuntimeCallableValue {
    /// Validates the complete retained layout before publishing a value.
    pub fn try_new(
        owner: RuntimeProgramOwner,
        state: RuntimeCallableStateId,
        retained: impl IntoIterator<Item = RuntimeValue>,
    ) -> Result<Self, RuntimeCallableValueError> {
        let retained = retained.into_iter().collect::<Box<[_]>>();
        let order = RuntimeInputOrder::for_arity(retained.len())?;
        Self::try_new_ordered(owner, state, retained, order)
    }

    /// Restores or transfers retained values with their original application
    /// provenance. Captures created for a new callable use `try_new` instead.
    pub fn try_new_ordered(
        owner: RuntimeProgramOwner,
        state: RuntimeCallableStateId,
        retained: impl IntoIterator<Item = RuntimeValue>,
        retained_order: RuntimeInputOrder,
    ) -> Result<Self, RuntimeCallableValueError> {
        let value = Self {
            owner,
            state,
            retained: retained.into_iter().collect(),
            retained_order,
        };
        value.validate_retained()?;
        Ok(value)
    }

    #[must_use]
    pub const fn owner(&self) -> &RuntimeProgramOwner {
        &self.owner
    }

    #[must_use]
    pub const fn state(&self) -> RuntimeCallableStateId {
        self.state
    }

    #[must_use]
    pub const fn retained(&self) -> &[RuntimeValue] {
        &self.retained
    }

    #[must_use]
    pub const fn retained_order(&self) -> &RuntimeInputOrder {
        &self.retained_order
    }

    /// Duplicates a callable only after its complete retained graph is proven
    /// unrestricted. Repeated callback consumers use this explicit boundary.
    #[cfg(test)]
    pub(crate) fn try_duplicate_unrestricted(&self) -> Result<Self, RuntimeCallableValueError> {
        if !self.ownership().permits_copy() {
            return Err(RuntimeCallableValueError::AffineCallableCopy { state: self.state });
        }
        Ok(self.clone())
    }

    /// Lexical captures are distinguished from parameters already retained by
    /// earlier applications. Content effect admission uses this exact layout.
    pub(crate) fn capture_count(&self) -> usize {
        match &self.owner {
            RuntimeProgramOwner::Plan(plan) => {
                plan.callable_states().get(self.state).map(|state| {
                    state
                        .retained
                        .iter()
                        .filter(|row| {
                            matches!(row.role, RuntimeCallableRetainedRole::Capture { .. })
                        })
                        .count()
                })
            }
            RuntimeProgramOwner::Awbc(program) => program
                .callable_states
                .get(self.state.index())
                .map(|state| {
                    state
                        .retained
                        .iter()
                        .filter(|row| {
                            matches!(row.role, RuntimeCallableRetainedRole::Capture { .. })
                        })
                        .count()
                }),
        }
        .expect("a live callable leases its admitted immutable program state")
    }

    /// Selects a sealed positional prefix row. No type or executable state is
    /// synthesized at runtime; every retained coordinate was admitted with the
    /// program. Named applications use their checked formal projection before
    /// reaching this positional callable-arrow operation.
    pub fn function_type(&self) -> Result<RuntimeSemanticTypeId, RuntimeCallableValueError> {
        let absent = || RuntimeCallableValueError::MissingState { state: self.state };
        let missing_type = || RuntimeCallableValueError::MissingType { state: self.state };
        match &self.owner {
            RuntimeProgramOwner::Plan(plan) => {
                let state = plan.callable_states().get(self.state).ok_or_else(absent)?;
                plan.type_table()
                    .get(state.function_type)
                    .map(crate::plan::RuntimePlanTypeDeclaration::semantic_identity)
                    .ok_or_else(missing_type)
            }
            RuntimeProgramOwner::Awbc(program) => {
                let state = program
                    .callable_states
                    .get(self.state.index())
                    .ok_or_else(absent)?;
                program
                    .runtime_types
                    .get(state.function_type.index())
                    .map(crate::awbc::schema::AwbcRuntimeType::semantic_identity)
                    .ok_or_else(missing_type)
            }
        }
    }

    /// Number of ordinary inputs exposed by this callable arrow.
    /// Attached content is supplied through the separate group-application ABI.
    pub fn remaining_arity(&self) -> Result<usize, RuntimeCallableValueError> {
        super::RuntimeCallableView::Live(self).remaining_arity(None)
    }
    pub fn validate_for_owner(
        &self,
        owner: &RuntimeProgramOwner,
    ) -> Result<(), RuntimeCallableValueError> {
        if !self.owner.same_program(owner) {
            return Err(RuntimeCallableValueError::ForeignProgram);
        }
        self.validate_retained()
    }

    /// Materializes one positional callable arrow into the declaration's
    /// logical bindings. Rest inputs become singleton packs; optional inputs
    /// become `Some`. Checked group application supplies omitted bindings.
    /// Attached content is not an arrow input; ordinary application omits it.
    pub(crate) fn materialize_arrow_arguments(
        &self,
        values: Vec<RuntimeValue>,
    ) -> Result<Vec<RuntimeValue>, RuntimeCallableOwnedInputError<Vec<RuntimeValue>>> {
        let inputs = match self.ordinary_abi_inputs() {
            Ok(inputs) => inputs,
            Err(error) => return Err(RuntimeCallableOwnedInputError::new(error, values)),
        };
        let arity = inputs.len();
        if values.len() != arity {
            return Err(RuntimeCallableOwnedInputError::new(
                RuntimeCallableValueError::ArgumentCount {
                    state: self.state,
                    expected: arity,
                    actual: values.len(),
                },
                values,
            ));
        }
        if let Err(error) = self.validate_ordinary_inputs(&inputs, &values) {
            return Err(RuntimeCallableOwnedInputError::new(error, values));
        }
        Ok(Self::materialize_ordinary_inputs_owned(&inputs, values))
    }

    /// Preflights a raw positional arrow before its register owners are taken.
    /// A rest input's eventual one-element pack has its source's ownership.
    pub(crate) fn inspect_arrow_arguments(
        &self,
        values: &[&RuntimeValue],
    ) -> Result<(), RuntimeCallableValueError> {
        let inputs = self.ordinary_abi_inputs()?;
        if values.len() > inputs.len() {
            return Err(RuntimeCallableValueError::ArgumentCount {
                state: self.state,
                expected: inputs.len(),
                actual: values.len(),
            });
        }
        for (position, ((_, ty), value)) in inputs.iter().zip(values).enumerate() {
            self.owner
                .types()
                .validate_live_value(*ty, value, RuntimeSchemaLimits::engine_default())
                .map_err(|error| RuntimeCallableValueError::ArgumentType {
                    state: self.state,
                    position,
                    error: Box::new(error),
                })?;
        }
        self.inspect_arrow_projection_ownership(values)
    }

    fn ordinary_abi_inputs(
        &self,
    ) -> Result<Vec<(RuntimeCallableParameterKind, RuntimeSemanticTypeId)>, RuntimeCallableValueError>
    {
        Self::ordinary_abi_inputs_for(&self.owner, self.state)
    }

    fn ordinary_abi_inputs_for(
        owner: &RuntimeProgramOwner,
        state_id: RuntimeCallableStateId,
    ) -> Result<Vec<(RuntimeCallableParameterKind, RuntimeSemanticTypeId)>, RuntimeCallableValueError>
    {
        let absent = || RuntimeCallableValueError::MissingState { state: state_id };
        let missing = || RuntimeCallableValueError::MissingType { state: state_id };
        match owner {
            RuntimeProgramOwner::Plan(plan) => plan
                .callable_states()
                .get(state_id)
                .ok_or_else(absent)?
                .parameters
                .iter()
                .map(|input| {
                    Ok((
                        input.kind,
                        plan.type_table()
                            .get(input.abi_ty)
                            .ok_or_else(missing)?
                            .semantic_identity(),
                    ))
                })
                .collect(),
            RuntimeProgramOwner::Awbc(program) => program
                .callable_states
                .get(state_id.index())
                .ok_or_else(absent)?
                .parameters
                .iter()
                .map(|input| {
                    Ok((
                        input.kind,
                        program
                            .runtime_types
                            .get(input.abi_ty.index())
                            .ok_or_else(missing)?
                            .semantic_identity(),
                    ))
                })
                .collect(),
        }
    }

    /// Prefix and complete applications retain the same logical binding ABI.
    fn validate_ordinary_inputs(
        &self,
        inputs: &[(RuntimeCallableParameterKind, RuntimeSemanticTypeId)],
        values: &[RuntimeValue],
    ) -> Result<(), RuntimeCallableValueError> {
        if values.len() > inputs.len() {
            return Err(RuntimeCallableValueError::ArgumentCount {
                state: self.state,
                expected: inputs.len(),
                actual: values.len(),
            });
        }
        inputs
            .iter()
            .zip(values)
            .enumerate()
            .try_for_each(|(position, ((_, ty), value))| {
                self.owner
                    .types()
                    .validate_live_value(*ty, value, RuntimeSchemaLimits::engine_default())
                    .map_err(|error| RuntimeCallableValueError::ArgumentType {
                        state: self.state,
                        position,
                        error: Box::new(error),
                    })?;
                Ok(())
            })
    }

    fn materialize_ordinary_inputs_owned(
        inputs: &[(RuntimeCallableParameterKind, RuntimeSemanticTypeId)],
        values: Vec<RuntimeValue>,
    ) -> Vec<RuntimeValue> {
        inputs
            .iter()
            .zip(values)
            .map(|((kind, _), value)| match kind {
                RuntimeCallableParameterKind::Fixed => value,
                RuntimeCallableParameterKind::Rest => super::runtime_sequence_values(vec![value]),
                RuntimeCallableParameterKind::Optional => RuntimeValue::option_some(value),
            })
            .collect()
    }

    pub(crate) fn validate_retained(&self) -> Result<(), RuntimeCallableValueError> {
        self.retained_order.validate_arity(self.retained.len())?;
        let absent = || RuntimeCallableValueError::MissingState { state: self.state };
        let missing_type = || RuntimeCallableValueError::MissingType { state: self.state };
        let types = match &self.owner {
            RuntimeProgramOwner::Plan(plan) => plan
                .callable_states()
                .get(self.state)
                .ok_or_else(absent)?
                .retained
                .iter()
                .map(|input| {
                    plan.type_table()
                        .get(input.ty)
                        .map(crate::plan::RuntimePlanTypeDeclaration::semantic_identity)
                        .ok_or_else(missing_type)
                })
                .collect::<Result<Vec<_>, _>>()?,
            RuntimeProgramOwner::Awbc(program) => program
                .callable_states
                .get(self.state.index())
                .ok_or_else(absent)?
                .retained
                .iter()
                .map(|input| {
                    program
                        .runtime_types
                        .get(input.ty.index())
                        .map(crate::awbc::schema::AwbcRuntimeType::semantic_identity)
                        .ok_or_else(missing_type)
                })
                .collect::<Result<Vec<_>, _>>()?,
        };
        if types.len() != self.retained.len() {
            return Err(RuntimeCallableValueError::RetainedCount {
                state: self.state,
                expected: types.len(),
                actual: self.retained.len(),
            });
        }
        for (position, (ty, value)) in types.into_iter().zip(&self.retained).enumerate() {
            self.owner
                .types()
                .validate_live_value(ty, value, RuntimeSchemaLimits::engine_default())
                .map_err(|error| RuntimeCallableValueError::RetainedType {
                    state: self.state,
                    position,
                    error: Box::new(error),
                })?;
        }
        Ok(())
    }

    #[must_use]
    pub fn is_structured_executable_callback(&self) -> bool {
        let RuntimeProgramOwner::Plan(plan) = &self.owner else {
            return false;
        };
        plan.callable_states().get(self.state).is_some_and(|state| {
            state.zero_argument_invocation().is_some_and(|invocation| {
                matches!(
                    plan.checked_type(state.result),
                    Ok(Some(crate::pattern::RuntimeCheckedType::Unit))
                ) && plan
                    .function_sites()
                    .get(*invocation.function())
                    .is_some_and(|site| site.body().executable().is_some())
            })
        })
    }
}

impl PartialEq for RuntimeCallableValue {
    fn eq(&self, other: &Self) -> bool {
        self.owner.same_program(&other.owner)
            && self.state == other.state
            && self.retained == other.retained
            && self.retained_order == other.retained_order
    }
}

impl fmt::Debug for RuntimeCallableValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeCallableValue")
            .field("state", &self.state)
            .field("retained", &self.retained)
            .field("retained_order", &self.retained_order)
            .finish_non_exhaustive()
    }
}

impl Serialize for RuntimeCallableValue {
    fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom(
            "callable values require a program-bound snapshot",
        ))
    }
}

impl<'de> Deserialize<'de> for RuntimeCallableValue {
    fn deserialize<D: Deserializer<'de>>(_: D) -> Result<Self, D::Error> {
        Err(serde::de::Error::custom(
            "callable values require a program-bound snapshot",
        ))
    }
}
