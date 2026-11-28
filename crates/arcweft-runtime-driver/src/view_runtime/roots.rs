//! Root inputs preserve the distinction between inert host descriptions and
//! resources borrowed from the original execution custody.

use super::{BundleViewRuntime, ViewProgramRuntimeAuthority, catalog::ViewProgramCatalog};
use crate::{
    presentation_handles::PresentationHandleRecord,
    presentation_projection::{PresentationProjection, PresentationProjectionError},
};
use arcweft_core::{
    entry::RuntimeSchemaLimits,
    presentation::{RuntimePresentationFrame, RuntimePresentationResourceValue},
    task::RuntimeProgramOwner,
    value::{RuntimeRetainedValueAdmission, RuntimeValue},
};
use arcweft_id::presentation::PresentationHandleId;
use arcweft_interaction_model::presentation::PresentationArgumentRole;
use std::{borrow::Cow, collections::BTreeMap};

/// Render roots supplied by a host, or borrowed from the actual executable.
/// Descriptions grant no Core access. Session execution always selects its
/// complete borrowed frame, including original supplied View inputs.
#[derive(Clone, Copy, Debug)]
pub enum BundleViewRootInput<'a> {
    Descriptions(&'a [PresentationHandleRecord]),
    Execution(RuntimePresentationFrame<'a>),
    #[doc(hidden)]
    Generational(GenerationalViewRoots<'a>),
}

/// Exact execution roots and the product that originally issued them.
#[derive(Clone, Copy, Debug)]
pub struct GenerationalViewRoots<'a> {
    frame: RuntimePresentationFrame<'a>,
    origin: &'a BundleViewRuntime,
}

impl<'a> BundleViewRootInput<'a> {
    pub(crate) fn from_session_execution(
        frame: RuntimePresentationFrame<'a>,
        origin: Option<&'a BundleViewRuntime>,
    ) -> Self {
        match origin {
            Some(origin) => Self::Generational(GenerationalViewRoots { frame, origin }),
            None => Self::Execution(frame),
        }
    }

    fn execution(self) -> Option<(RuntimePresentationFrame<'a>, Option<&'a BundleViewRuntime>)> {
        match self {
            Self::Descriptions(_) => None,
            Self::Execution(frame) => Some((frame, None)),
            Self::Generational(roots) => Some((roots.frame, Some(roots.origin))),
        }
    }

    pub(super) fn handles(
        self,
    ) -> Result<Cow<'a, [PresentationHandleRecord]>, PresentationProjectionError> {
        match self {
            Self::Descriptions(handles) => Ok(Cow::Borrowed(handles)),
            Self::Execution(frame) | Self::Generational(GenerationalViewRoots { frame, .. }) => {
                PresentationProjection::try_new(frame, RuntimeSchemaLimits::engine_default())
                    .map(|projection| Cow::Owned(projection.handles))
            }
        }
    }

    /// A shared allowance covers every Source root before the first copied
    /// input or mount mutation. Original Source admission traverses real
    /// function captures and rejects affine descendants.
    pub(super) fn admit(
        self,
        admission: &mut RuntimeRetainedValueAdmission,
        catalog: Option<&ViewProgramCatalog>,
    ) -> Result<(), PresentationProjectionError> {
        let Some((frame, origin)) = self.execution() else {
            return Ok(());
        };
        for resource in frame.resources() {
            let Some(value) = Self::view_value(resource.value()) else {
                continue;
            };
            admission.validate_presentation_body(value)?;
            let call = value.layout().view().expect("View producer selected");
            let definition = catalog
                .and_then(|catalog| {
                    catalog
                        .definition_index(call.view())
                        .map(|index| catalog.execution_definition(index))
                })
                .ok_or_else(|| Self::error(resource.token().presentation_id()))?;
            let exact = definition.construction_identity == Some(call.definition())
                && definition.parameters.len() == call.parameters() as usize;
            let compatible_origin = || {
                let origin = origin?;
                let ViewProgramRuntimeAuthority::Awbc(program) = &origin.program_runtime else {
                    return None;
                };
                if !value
                    .program_owner()
                    .same_program(&RuntimeProgramOwner::Awbc(program.program_arc()))
                {
                    return None;
                }
                let catalog = origin.catalog.as_ref()?;
                let original = catalog.execution_definition(catalog.definition_index(call.view())?);
                (original.construction_identity == Some(call.definition())
                    && original.parameters.len() == call.parameters() as usize
                    && definition.construction_identity.is_some()
                    && same_construction_parameters(original, definition))
                .then_some(())
            };
            if !exact && compatible_origin().is_none() {
                return Err(Self::error(resource.token().presentation_id()));
            }
        }
        Ok(())
    }

    pub(super) fn arguments(
        self,
        handle: &PresentationHandleId,
    ) -> Result<Option<BTreeMap<u16, RuntimeValue>>, PresentationProjectionError> {
        let Some((frame, _)) = self.execution() else {
            return Ok(None);
        };
        let Some(resource) = frame
            .resources()
            .find(|resource| resource.token().presentation_id() == *handle)
        else {
            // Dialogue roots are owned by the separate dialogue occurrence.
            return Ok(None);
        };
        let Some(value) = Self::view_value(resource.value()) else {
            return Ok(None);
        };
        let call = value.layout().view().expect("View producer selected");
        let RuntimeValue::Tuple(values) =
            value.copy_unrestricted_body(RuntimeSchemaLimits::engine_default())?
        else {
            return Err(Self::error(handle.clone()));
        };
        if values.len() != call.supplied().len() {
            return Err(Self::error(handle.clone()));
        }
        call.supplied()
            .iter()
            .zip(values)
            .map(|(ordinal, value)| {
                u16::try_from(*ordinal)
                    .map(|ordinal| (ordinal, value))
                    .map_err(|_| Self::error(handle.clone()))
            })
            .collect::<Result<BTreeMap<_, _>, _>>()
            .map(Some)
    }

    fn view_value(
        value: &RuntimePresentationResourceValue,
    ) -> Option<&RuntimePresentationResourceValue> {
        if value.layout().view().is_some() {
            return Some(value);
        }
        let call = value.layout().factory()?;
        let RuntimeValue::Tuple(values) = value.body() else {
            return None;
        };
        call.body_inputs()
            .zip(values)
            .find_map(|((_, key), value)| {
                if key.role() != PresentationArgumentRole::ViewValue {
                    return None;
                }
                match value {
                    RuntimeValue::PresentationResource(value)
                        if value.layout().view().is_some() =>
                    {
                        Some(value.as_ref())
                    }
                    _ => None,
                }
            })
    }

    fn error(handle: PresentationHandleId) -> PresentationProjectionError {
        PresentationProjectionError::Argument {
            handle,
            role: PresentationArgumentRole::ViewValue,
            expected: "the original checked View construction ABI in the accepted product",
        }
    }
}

fn same_construction_parameters(
    original: &arcweft_bundle::resource_codec::view::ViewDefinitionResource,
    candidate: &arcweft_bundle::resource_codec::view::ViewDefinitionResource,
) -> bool {
    original.parameter_contract == candidate.parameter_contract
        && original.parameters.len() == candidate.parameters.len()
        && original
            .parameters
            .iter()
            .zip(&candidate.parameters)
            .all(|(left, right)| {
                left.ordinal == right.ordinal
                    && left.name == right.name
                    && left.role == right.role
                    && left.semantic_type == right.semantic_type
                    && left.default_program.is_some() == right.default_program.is_some()
            })
}
