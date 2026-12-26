//! A suspended choice projects the visible rows of an immutable operation.
//! Executable targets, effects and output requests stay with the issuing plan.

use arcweft_interaction_model::choice::{ChoiceInstanceId, PresentedChoiceOption};
use std::sync::Arc;

use super::code_cursor::NativeSourceOperation;
use crate::plan::{ChoiceActivation, ChoiceAvailability, ChoiceRuntimeOption, FlowOp, RuntimePlan};
use crate::task::RuntimeProgramOwner;
use crate::value::{
    AwbcRuntimeValueSnapshotError, RuntimeEnv, RuntimeRetainedValueAdmission, RuntimeScalarView,
    RuntimeStoredValue, RuntimeValueView,
};

#[derive(Clone)]
pub struct ChoiceState {
    id: Option<String>,
    options: Arc<[PresentedChoiceOption]>,
    native: Option<NativeChoice>,
}

#[derive(Clone)]
struct NativeChoice {
    plan: Arc<RuntimePlan>,
    continuation: NativeChoiceContinuation,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NativeChoiceContinuation {
    pub(super) operation: NativeSourceOperation,
    pub(super) activation: ChoiceActivation,
    /// Index into the source operation, never a translated or filtered position.
    pub(super) selected: Option<usize>,
}

impl ChoiceState {
    /// An observation carries no executable continuation or restoration authority.
    pub fn observed(id: Option<String>, options: Vec<PresentedChoiceOption>) -> Self {
        Self {
            id,
            options: options.into(),
            native: None,
        }
    }

    pub(super) fn native(
        plan: Arc<RuntimePlan>,
        operation: NativeSourceOperation,
        instance: ChoiceInstanceId,
        env: &RuntimeEnv,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<Self, AwbcRuntimeValueSnapshotError> {
        let Some(FlowOp::Choice { options, .. }) = operation.operation(&plan) else {
            return Err(invalid_choice());
        };
        let availability = options
            .iter()
            .map(|option| availability(option, env))
            .collect::<Result<_, _>>()?;
        let activation = ChoiceActivation {
            instance,
            availability,
        };
        if !activation.has_selection() {
            return Err(AwbcRuntimeValueSnapshotError::NoSelectableOption);
        }
        let continuation = NativeChoiceContinuation {
            operation,
            activation,
            selected: None,
        };
        continuation.admit_retained(admission)?;
        Self::from_operation(plan, continuation)
    }

    fn from_operation(
        plan: Arc<RuntimePlan>,
        continuation: NativeChoiceContinuation,
    ) -> Result<Self, AwbcRuntimeValueSnapshotError> {
        let Some(FlowOp::Choice { id, options, .. }) = continuation.operation.operation(&plan)
        else {
            return Err(invalid_choice());
        };
        let mut state = Self::observed(
            id.clone(),
            continuation.activation.presented(options, |item| {
                Ok::<_, AwbcRuntimeValueSnapshotError>((item.id.clone(), item.label.as_str()))
            })?,
        );
        state.native = Some(NativeChoice { plan, continuation });
        Ok(state)
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// Visible options in source order, with a target for this occurrence.
    pub fn options(&self) -> &[PresentedChoiceOption] {
        &self.options
    }

    pub(super) fn source_options(&self) -> Option<&[ChoiceRuntimeOption]> {
        let native = self.native.as_ref()?;
        match native.continuation.operation.operation(&native.plan)? {
            FlowOp::Choice { options, .. } => Some(options),
            _ => None,
        }
    }

    pub(super) fn selected(&self) -> Option<usize> {
        self.continuation()?.selected
    }

    pub(super) fn select(&mut self, position: usize) {
        let choice = self.native.as_mut().expect("admitted Native choice");
        let activation = &choice.continuation.activation;
        let index = activation
            .source_position(position)
            .expect("verified visible option position");
        debug_assert!(activation.is_enabled(index));
        choice.continuation.selected = Some(index);
    }

    pub(super) fn selected_option(&self) -> Option<&ChoiceRuntimeOption> {
        self.source_options()?.get(self.selected()?)
    }

    pub(super) fn selection_destination(
        &self,
    ) -> Option<crate::runtime_id::RuntimeLocalDeclarationId> {
        let native = self.native.as_ref()?;
        let FlowOp::Choice { selection, .. } =
            native.continuation.operation.operation(&native.plan)?
        else {
            return None;
        };
        *selection
    }

    pub(super) fn selected_goto(&self) -> Option<super::defer::NativeGotoOrigin> {
        let continuation = self.continuation()?;
        self.selected_option()?.target.as_ref()?;
        Some(super::defer::NativeGotoOrigin::Choice {
            source: continuation.operation.clone(),
            option: continuation.selected?,
        })
    }

    pub(super) fn selected_has_target(&self) -> bool {
        self.selected_option()
            .is_some_and(|option| option.target.is_some())
    }

    pub(super) fn admit_native(
        &self,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<(), AwbcRuntimeValueSnapshotError> {
        let native = self.native.as_ref().ok_or_else(invalid_choice)?;
        if !admission.program_owner().is_some_and(|owner| {
            owner.same_program(&RuntimeProgramOwner::Plan(Arc::clone(&native.plan)))
        }) {
            return Err(invalid_choice());
        }
        native.continuation.admit_retained(admission)
    }

    pub(super) fn continuation(&self) -> Option<&NativeChoiceContinuation> {
        self.native.as_ref().map(|choice| &choice.continuation)
    }
}

fn invalid_choice() -> AwbcRuntimeValueSnapshotError {
    AwbcRuntimeValueSnapshotError::Message {
        message: "Native Choice requires its original Plan operation, eligibility and ordinal"
            .into(),
    }
}

fn availability<V: RuntimeStoredValue, G>(
    option: &ChoiceRuntimeOption,
    env: &RuntimeEnv<V, G>,
) -> Result<ChoiceAvailability, AwbcRuntimeValueSnapshotError> {
    option
        .conditions
        .evaluate(|local| match env.get_stored(*local).map(V::borrowed_view) {
            Some(RuntimeValueView::Scalar(RuntimeScalarView::Bool(value))) => Ok(value),
            _ => Err(invalid_choice()),
        })
}

impl NativeChoiceContinuation {
    pub(super) fn admit_conditions<V: RuntimeStoredValue, G>(
        &self,
        env: &RuntimeEnv<V, G>,
        admission: &RuntimeRetainedValueAdmission,
    ) -> Result<(), AwbcRuntimeValueSnapshotError> {
        let Some(RuntimeProgramOwner::Plan(plan)) = admission.program_owner() else {
            return Err(invalid_choice());
        };
        let Some(FlowOp::Choice { options, .. }) = self.operation.operation(plan) else {
            return Err(invalid_choice());
        };
        if options.len() != self.activation.availability.len() {
            return Err(invalid_choice());
        }
        for (option, state) in options.iter().zip(&self.activation.availability) {
            if availability(option, env)? != *state {
                return Err(invalid_choice());
            }
        }
        Ok(())
    }

    pub(super) fn admit_retained(
        &self,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<(), AwbcRuntimeValueSnapshotError> {
        self.operation.admit_retained(admission)?;
        admission.validate_metadata(&(&self.activation, self.selected))?;
        let Some(RuntimeProgramOwner::Plan(plan)) = admission.program_owner().cloned() else {
            return Err(invalid_choice());
        };
        let Some(FlowOp::Choice { id, options, .. }) = self.operation.operation(&plan) else {
            return Err(invalid_choice());
        };
        if !self.activation.has_selection()
            || options.len() != self.activation.availability.len()
            || self
                .selected
                .is_some_and(|index| !self.activation.is_enabled(index))
        {
            return Err(invalid_choice());
        }
        admission.validate_metadata(id)?;
        admission.validate_metadata_collection(options.len())?;
        for (option, state) in options.iter().zip(&self.activation.availability) {
            if !option.conditions.permits(*state) {
                return Err(invalid_choice());
            }
            admission.validate_metadata(&(
                option.id.as_str(),
                &option.label,
                &option.target,
                &option.out,
            ))?;
            admission.validate_metadata_collection(option.effects.len())?;
        }
        Ok(())
    }

    pub(super) fn into_admitted_live(
        self,
        owner: &RuntimeProgramOwner,
    ) -> Result<ChoiceState, AwbcRuntimeValueSnapshotError> {
        let RuntimeProgramOwner::Plan(plan) = owner else {
            return Err(invalid_choice());
        };
        ChoiceState::from_operation(Arc::clone(plan), self)
    }
}

impl std::fmt::Debug for ChoiceState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ChoiceState")
            .field("id", &self.id())
            .field("options", &self.options())
            .field("selected", &self.selected())
            .finish()
    }
}

impl PartialEq for ChoiceState {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
            && self.options() == other.options()
            && self.selected() == other.selected()
    }
}
