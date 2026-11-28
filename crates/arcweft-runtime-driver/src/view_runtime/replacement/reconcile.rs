//! Scratch reconciliation of retained View occurrences.

use std::collections::{BTreeMap, BTreeSet};

use arcweft_bundle::resource_codec::view::{
    DialogueViewContractError, ViewInstructionSpan, ViewProgramInstruction,
};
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
use super::super::{
    BundleViewInstancePath, BundleViewInstancePathSegment, MountedView, ViewOccurrenceKey,
};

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
        let expected_view = resolve_candidate_path(mounts, key, candidate);
        if expected_view.as_ref() != Some(mounted.view()) {
            retired.insert(mounted.state.mount());
            continue;
        }
        let view = mounted.view().clone();
        let Some(definition_index) = candidate.definition_index(&view) else {
            retired.insert(mounted.state.mount());
            continue;
        };
        let definition = candidate.execution_definition(definition_index);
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

fn resolve_candidate_path(
    mounts: &BTreeMap<ViewOccurrenceKey, MountedView>,
    key: &ViewOccurrenceKey,
    candidate: &ViewProgramCatalog,
) -> Option<ViewId> {
    let root_key = ViewOccurrenceKey {
        handle: key.handle.clone(),
        path: BundleViewInstancePath::default(),
    };
    let mut view = mounts.get(&root_key)?.view().clone();
    let mut definition = candidate
        .definition_index(&view)
        .map(|index| candidate.execution_definition(index))?;
    let mut allowed = definition.body;
    for segment in key.path.segments() {
        let instruction_index = match segment {
            BundleViewInstancePathSegment::Call { instruction, .. }
            | BundleViewInstancePathSegment::Repeat { instruction, .. } => *instruction,
        };
        if instruction_index < allowed.start_instruction
            || instruction_index >= allowed.end_instruction
        {
            return None;
        }
        let instruction = candidate
            .resource()
            .instructions
            .get(usize::try_from(instruction_index).ok()?)?;
        match (segment, instruction) {
            (
                BundleViewInstancePathSegment::Repeat { key, .. },
                ViewProgramInstruction::RepeatKeyed { program, .. },
            ) if key.value_type() == program.key.result_type => {
                let range = program.body_range(instruction_index, allowed.end_instruction)?;
                allowed = ViewInstructionSpan::new(range.start, range.end);
            }
            (
                BundleViewInstancePathSegment::Call { authored_key, .. },
                ViewProgramInstruction::CallView {
                    view: target, key, ..
                },
            ) if authored_key == key => {
                view = target.view_id().clone();
                definition = candidate
                    .definition_index(&view)
                    .map(|index| candidate.execution_definition(index))?;
                allowed = definition.body;
            }
            _ => return None,
        }
    }
    Some(view)
}
