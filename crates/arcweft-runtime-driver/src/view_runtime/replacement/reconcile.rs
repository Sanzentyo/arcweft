//! Scratch reconciliation of retained View occurrences.

use std::collections::{BTreeMap, BTreeSet};

use arcweft_bundle::resource_codec::view::DialogueViewContractError;
use arcweft_core::value::{AwbcRuntimeValueSnapshotError, RuntimeRetainedValueAdmission};
use arcweft_id::view::ViewId;
use arcweft_presentation::fx::FxRuntimeValue;
use arcweft_view::{
    ViewMountId, ViewMountState, ViewProgramId, ViewRegistry, ViewValueEvaluationError,
    ViewValueProgramInventory,
};
use thiserror::Error;

use super::super::catalog::ViewProgramCatalog;
use super::super::owner::{AcceptedViewProgramGeneration, ResolvedMountedViewOwner};
use super::super::value::fx_placeholder;
use super::super::{BundleViewInstancePath, MountedView, ViewOccurrenceKey};

/// Failure while preserving or resetting retained mount state.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum ViewMountReconcileError {
    #[error("replacement View value-program inventory is invalid")]
    Inventory(#[from] arcweft_view::ViewValueInventoryError),
    #[error("replacement View mount state could not be constructed")]
    State(#[from] ViewValueEvaluationError),
    #[error("replacement View registry has no accepted owner {0}")]
    MissingRegistryOwner(ViewId),
    #[error(transparent)]
    DialogueContract(#[from] DialogueViewContractError),
    #[error("replacement changes a retained local state field's semantic type")]
    LocalStateTypeChanged,
    #[error(transparent)]
    RetainedValue(#[from] AwbcRuntimeValueSnapshotError),
}

pub(super) fn reconcile_mounts(
    mounts: &BTreeMap<ViewOccurrenceKey, MountedView>,
    candidate: &ViewProgramCatalog,
    registry: &ViewRegistry,
    generation: AcceptedViewProgramGeneration,
    inventory: &ViewValueProgramInventory,
    admission: &mut RuntimeRetainedValueAdmission,
) -> Result<
    (
        BTreeMap<ViewOccurrenceKey, MountedView>,
        BTreeSet<ViewMountId>,
    ),
    ViewMountReconcileError,
> {
    let mut reconciled = BTreeMap::new();
    let mut retired = BTreeSet::new();
    let mut surviving = Vec::new();
    for (key, mounted) in mounts {
        let root_key = ViewOccurrenceKey {
            handle: key.handle.clone(),
            path: BundleViewInstancePath::default(),
        };
        let definition = mounts
            .get(&root_key)
            .and_then(|root| candidate.resolve_occurrence(root.view(), &key.path));
        let Some(definition) =
            definition.filter(|definition| definition.public_id.view_id() == mounted.view())
        else {
            retired.insert(mounted.state.mount());
            continue;
        };
        let view = mounted.view().clone();
        let definition_index = candidate
            .definition_index(&view)
            .expect("resolved occurrence has an accepted definition");
        let registry_id = registry
            .resolve(&view)
            .ok_or_else(|| ViewMountReconcileError::MissingRegistryOwner(view.clone()))?;
        for field in mounted.local_state.values() {
            if let Some(ty) =
                candidate.state_field_type(definition, &key.path, &field.path, field.field)
            {
                if ty != field.value_type {
                    return Err(ViewMountReconcileError::LocalStateTypeChanged);
                }
                admission.validate_typed(&field.value, ty)?;
            }
        }
        for parameter in &definition.parameters {
            if let Some(value) = mounted.runtime_parameters.get(&parameter.name) {
                admission.validate_typed(value, parameter.semantic_type)?;
            }
        }
        surviving.push((
            key,
            mounted,
            view,
            definition_index,
            definition,
            registry_id,
        ));
    }
    for (key, mounted, view, definition_index, definition, registry_id) in surviving {
        let snapshot = mounted.state.snapshot();
        let (state, preserved) = match ViewMountState::from_snapshot(
            &snapshot,
            candidate.program_id(),
            definition.state_schema_hash,
            inventory,
        ) {
            Ok(state) => (state, true),
            Err(
                ViewValueEvaluationError::StateSchemaMismatch { .. }
                | ViewValueEvaluationError::InputCount { .. }
                | ViewValueEvaluationError::InputType { .. },
            ) => (
                fresh_mount_state(
                    mounted.state.mount(),
                    candidate.program_id(),
                    definition.state_schema_hash,
                    inventory,
                )?,
                false,
            ),
            Err(error) => return Err(error.into()),
        };
        let next = MountedView {
            owner: ResolvedMountedViewOwner::Arcweft {
                view,
                registry: registry_id,
                definition: definition_index,
                program: candidate.program_id().clone(),
                revision: candidate.revision(),
                generation,
            },
            activation_logical_time: mounted.activation_logical_time,
            deterministic_seed: mounted.deterministic_seed,
            state,
            initialized_parameters: preserved
                .then(|| mounted.initialized_parameters.clone())
                .unwrap_or_default(),
            initialized_state: preserved
                .then(|| mounted.initialized_state.clone())
                .unwrap_or_default(),
            runtime_parameters: if preserved {
                definition
                    .parameters
                    .iter()
                    .filter_map(|parameter| {
                        let value = mounted.runtime_parameters.get(&parameter.name)?;
                        Some((parameter.name.clone(), value.clone()))
                    })
                    .collect()
            } else {
                BTreeMap::new()
            },
            local_state: mounted
                .local_state
                .iter()
                .filter(|(_, field)| {
                    candidate.state_field_type(definition, &key.path, &field.path, field.field)
                        == Some(field.value_type)
                })
                .map(|(address, field)| (address.clone(), field.clone()))
                .collect(),
            execution_locals: Vec::new(),
            expression_evaluations: BTreeMap::new(),
            handler_seals: BTreeMap::new(),
            text_input_seals: BTreeMap::new(),
            next_handler_seal_revision: mounted.next_handler_seal_revision,
        };
        reconciled.insert(key.clone(), next);
    }
    Ok((reconciled, retired))
}

fn fresh_mount_state(
    mount: ViewMountId,
    program: &ViewProgramId,
    state_schema_hash: u64,
    inventory: &ViewValueProgramInventory,
) -> Result<ViewMountState, ViewValueEvaluationError> {
    let parameters = inventory
        .parameter_types()
        .iter()
        .copied()
        .map(fx_placeholder)
        .collect::<Vec<FxRuntimeValue>>();
    let state = inventory
        .state_types()
        .iter()
        .copied()
        .map(fx_placeholder)
        .collect::<Vec<FxRuntimeValue>>();
    ViewMountState::new(
        mount,
        program.clone(),
        state_schema_hash,
        parameters,
        state,
        inventory,
    )
}
