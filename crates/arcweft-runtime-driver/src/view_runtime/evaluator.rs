//! Deterministic View instruction evaluation and mount reconciliation.

mod support;
mod text;
mod text_input;

use arcweft_id::presentation::PresentationHandleId;
use arcweft_interaction_model::presentation::PresentationResourceKind;
use support::{
    branch_bounds, control_flow_failure, derive_fx_instance, instruction_ordinal, resolve_path,
};

use super::style_scope::{
    BundleViewStyleNodeKind, ViewStyleNodeInput, ViewStyleScopeAllocator, ViewStyleScopeError,
    ViewStyleScopeRuntime, ViewStyleScopeStack,
};

use super::catalog::{ViewDefinitionIndex, ViewProgramCatalog};
use super::owner::{AcceptedViewProgramGeneration, ResolvedMountedViewOwner};
use super::part::ViewPartRuntimeCatalog;
use super::value::{fx_placeholder, runtime_to_fx};
use super::{
    BundleViewActionButtonOutput, BundleViewDiagnostic, BundleViewDiagnosticCode,
    BundleViewEventBinding, BundleViewFrame, BundleViewFxApplication, BundleViewFxArgument,
    BundleViewInstancePath, BundleViewInstancePathSegment, BundleViewMountOutput,
    BundleViewPaintItem, BundleViewRootInput, BundleViewRuntime, BundleViewStyleNodeId,
    BundleViewTextOrigin, BundleViewTextOutput, BundleViewTextOutputIndex, MountedView,
    MountedViewExecutionLocal, MountedViewHandlerInput, MountedViewHandlerKey,
    MountedViewHandlerPublication, MountedViewHandlerSeal, PublishedViewEventToken,
    RuntimeDialogueActionToken, ViewOccurrenceKey, ViewProgramRuntimeAuthority,
    deterministic_mount_seed, mount_scoped_interaction_target,
};
use crate::dialogue::DialogueViewInput;
use crate::presentation_handles::{PresentationHandleRecord, PresentationResourceState};
use arcweft_bundle::resource_codec::view::{ViewParameterRole, ViewProgramInstruction};
use arcweft_bundle::resource_codec::{
    ViewDefinitionResource, ViewProgramResource, ViewTextResource, ViewValueInputNamespace,
    ViewValueInputSource,
};
use arcweft_core::{
    pure::{RuntimeCallBackend, RuntimeProgramExecutionContext, VmRuntimePureCallBackend},
    task::RuntimeProgramOwner,
    value::{
        AwbcRuntimeValueSnapshot, RuntimeBinding, RuntimeDialogueOpaqueRole,
        RuntimeDialogueViewValue, RuntimeEntityReference, RuntimeFormatContext, RuntimeValue,
    },
};
use arcweft_id::view::ViewId;
use arcweft_presentation::fx::{
    FxEvaluationBudget, FxEvaluationError, FxGraphChildPath, FxRuntimeValue, FxSampleContext,
};
use arcweft_presentation::input::InteractionTarget;
use arcweft_view::{
    EventKind, ViewHandlerProgramId, ViewHandlerRouteId, ViewMountId, ViewMountState, ViewRegistry,
    ViewStyleApplicationTarget, ViewValueEvaluationError, ViewValueProgramId,
    ViewValueProgramInventory,
};
use std::collections::{BTreeMap, BTreeSet};

const VIEW_FRAME_OPERATION_BUDGET: u32 = 65_536;
const VIEW_VALUE_OPERATION_BUDGET: u32 = 65_536;
const VIEW_REPEAT_LIMIT: i32 = 4_096;
const VIEW_RECURSION_LIMIT: usize = 64;

#[derive(Debug)]
struct EvaluationFailure {
    cause: Option<super::BundleViewDiagnosticCause>,
    code: BundleViewDiagnosticCode,
    instruction: Option<u32>,
    message: String,
}

impl EvaluationFailure {
    fn new(
        code: BundleViewDiagnosticCode,
        instruction: Option<usize>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code,
            cause: None,
            instruction: instruction.and_then(|value| u32::try_from(value).ok()),
            message: message.into(),
        }
    }

    fn in_expression(
        mut self,
        expression: &arcweft_view::ViewExpressionProgram,
        trap: Option<arcweft_core::awbc::schema::AwbcTrapCode>,
    ) -> Self {
        self.cause = Some(super::BundleViewDiagnosticCause::Expression {
            program: expression.program,
            trap,
        });
        self
    }

    fn value(instruction: Option<usize>, error: &ViewValueEvaluationError) -> Self {
        let code = match error {
            ViewValueEvaluationError::Program(FxEvaluationError::BudgetExceeded { .. }) => {
                BundleViewDiagnosticCode::EvaluationBudgetExceeded
            }
            ViewValueEvaluationError::UnknownProgram { .. }
            | ViewValueEvaluationError::InputCount { .. }
            | ViewValueEvaluationError::InputType { .. }
            | ViewValueEvaluationError::SlotOutOfBounds { .. }
            | ViewValueEvaluationError::RevisionExhausted { .. }
            | ViewValueEvaluationError::ProgramMismatch { .. }
            | ViewValueEvaluationError::StateSchemaMismatch { .. }
            | ViewValueEvaluationError::Program(_) => BundleViewDiagnosticCode::InvalidValueProgram,
        };
        Self::new(code, instruction, error.to_string())
    }

    fn style_scope(instruction: Option<usize>, error: ViewStyleScopeError) -> Self {
        Self {
            cause: Some(super::BundleViewDiagnosticCause::StyleScope { reason: error }),
            ..Self::new(
                BundleViewDiagnosticCode::InvalidControlFlow,
                instruction,
                error.to_string(),
            )
        }
    }
}

struct MountRenderBuilder {
    mount: ViewMountId,
    targets: BTreeSet<String>,
    images: BTreeSet<String>,
    text: Vec<BundleViewTextOutput>,
    action_buttons: Vec<BundleViewActionButtonOutput>,
    text_inputs: Vec<arcweft_bundle::resource_codec::ViewRuntimeTextControl>,
    text_input_seals: BTreeSet<(BundleViewInstancePath, u32)>,
    paint: Vec<BundleViewPaintItem>,
    fx: Vec<BundleViewFxApplication>,
    style_scopes: ViewStyleScopeRuntime,
    element_targets: Vec<Option<String>>,
    last_target: Option<String>,
    last_node: Option<RetainedNode>,
    events: Vec<BundleViewEventBinding>,
    event_tokens: BTreeMap<ViewHandlerRouteId, PublishedViewEventToken>,
    handler_seals: BTreeSet<MountedViewHandlerKey>,
    /// Current finite source domains, issued by the existing key preflight.
    repeat_keys: BTreeMap<
        (BundleViewInstancePath, arcweft_view::ViewEvaluationSiteId),
        BTreeSet<arcweft_view::ViewRepeatKey>,
    >,
}

#[derive(Clone)]
struct RetainedNode {
    id: BundleViewStyleNodeId,
    target: Option<String>,
    button: Option<usize>,
}

impl MountRenderBuilder {
    fn new(mount: ViewMountId, style_scopes: ViewStyleScopeStack) -> Self {
        Self {
            mount,
            targets: BTreeSet::new(),
            images: BTreeSet::new(),
            text: Vec::new(),
            action_buttons: Vec::new(),
            text_inputs: Vec::new(),
            text_input_seals: BTreeSet::new(),
            paint: Vec::new(),
            fx: Vec::new(),
            style_scopes: ViewStyleScopeRuntime::new(style_scopes),
            element_targets: Vec::new(),
            last_target: None,
            last_node: None,
            events: Vec::new(),
            event_tokens: BTreeMap::new(),
            handler_seals: BTreeSet::new(),
            repeat_keys: BTreeMap::new(),
        }
    }

    fn is_root_node(&self) -> bool {
        self.element_targets.is_empty()
    }

    /// One pass after successful evaluation; inactive source scopes retain
    /// their fields, while removed keys retire all descendant occurrences.
    fn retire_absent_repeat_state(&self, mounted: &mut MountedView) {
        mounted.local_state.retain(|_, field| {
            let mut prefix = BundleViewInstancePath::default();
            for segment in field.path.segments() {
                if let BundleViewInstancePathSegment::Repeat { site, key } = segment {
                    if self
                        .repeat_keys
                        .get(&(prefix.clone(), *site))
                        .is_some_and(|keys| !keys.contains(key))
                    {
                        return false;
                    }
                }
                let Ok(next) = prefix.with_segment(segment.clone()) else {
                    return false;
                };
                prefix = next;
            }
            true
        });
    }

    fn retain_target(&mut self, target: &str) {
        self.targets.insert(target.to_owned());
        self.last_target = Some(target.to_owned());
    }

    fn retain_node(
        &mut self,
        path: &BundleViewInstancePath,
        instruction: u32,
        target: Option<&str>,
    ) {
        self.last_node = Some(RetainedNode {
            id: BundleViewStyleNodeId {
                path: path.clone(),
                instruction,
            },
            target: target.map(str::to_owned),
            button: None,
        });
    }

    fn attach_semantic_target(&mut self, target: &str) {
        if let Some(node) = &mut self.last_node {
            node.target = Some(target.to_owned());
        }
    }

    fn fx_target(&self, definition: &str) -> String {
        self.element_targets
            .iter()
            .rev()
            .flatten()
            .next()
            .cloned()
            .or_else(|| self.last_target.clone())
            .unwrap_or_else(|| definition.to_owned())
    }
}

struct ViewEvaluator<'a, B> {
    catalog: &'a ViewProgramCatalog,
    registry: &'a ViewRegistry,
    generation: AcceptedViewProgramGeneration,
    program: &'a ViewProgramResource,
    program_id: &'a arcweft_view::ViewProgramId,
    parts: &'a ViewPartRuntimeCatalog,
    text: Option<&'a ViewTextResource>,
    inventory: &'a ViewValueProgramInventory,
    logical_time: arcweft_presentation::fx::FxLogicalTime,
    allocator: &'a mut arcweft_view::ViewMountAllocator,
    view_root_bindings: &'a BTreeMap<String, RuntimeValue>,
    dialogue_inputs:
        BTreeMap<arcweft_id::presentation::PresentationHandleId, DialogueTextInput<'a>>,
    mounts: &'a mut BTreeMap<ViewOccurrenceKey, MountedView>,
    axis_seeds: &'a mut super::axis_seed::BundleViewAxisSeedRegistry,
    reduce_motion: bool,
    instruction_budget: u32,
    value_budget: FxEvaluationBudget,
    style_scope_allocator: ViewStyleScopeAllocator,
    visited: BTreeSet<ViewOccurrenceKey>,
    diagnostics: Vec<BundleViewDiagnostic>,
    program_runtime: &'a ViewProgramRuntimeAuthority,
    dialogue_schema: Option<&'a arcweft_dialogue::CharacterDialogueRuntimeSchema>,
    format_context: &'a RuntimeFormatContext,
    pure_backend: &'a mut B,
    staged_event_tokens: BTreeMap<ViewHandlerRouteId, PublishedViewEventToken>,
}

struct DialogueTextInput<'a> {
    frame: &'a arcweft_text_model::LineDisplayFrame,
    state: crate::dialogue::DialogueViewState,
}

fn dialogue_view_runtime_value(
    semantic_type: arcweft_id::RuntimeSemanticTypeId,
    input: &DialogueTextInput<'_>,
) -> Result<RuntimeValue, String> {
    if semantic_type != RuntimeDialogueOpaqueRole::View.semantic_identity() {
        return Err(
            "dialogue View parameter is not the exact standard DialogueView type".to_owned(),
        );
    }
    let wrap = |role: RuntimeDialogueOpaqueRole, payload: RuntimeValue| {
        role.exact_owner()
            .try_wrap(payload)
            .map_err(|error| error.to_string())
    };
    let character = wrap(
        RuntimeDialogueOpaqueRole::Character,
        RuntimeValue::Tuple(vec![
            RuntimeValue::EntityRef(RuntimeEntityReference::Project {
                family: arcweft_id::DeclarationIdentityFamily::Character,
                public_id: input.frame.character.id.as_public_id(),
            }),
            RuntimeValue::String(input.frame.character.display_name.clone()),
        ]),
    )?;
    let content = input.frame.content.clone().into_runtime_value();
    let occurrence = wrap(
        RuntimeDialogueOpaqueRole::Occurrence,
        RuntimeValue::Tuple(vec![
            RuntimeValue::u64(input.state.occurrence.presentation.get()),
            RuntimeValue::u64(input.state.occurrence.entry.get()),
            RuntimeValue::u64(input.state.occurrence.instance.get()),
        ]),
    )?;
    let stage = wrap(
        RuntimeDialogueOpaqueRole::Stage,
        RuntimeValue::Tuple(vec![
            RuntimeValue::u32(input.state.stage.index.get()),
            RuntimeValue::u32(input.state.stage.page.get()),
            RuntimeValue::u64(input.state.stage.stage_count),
            RuntimeValue::u64(input.state.stage.page_count),
        ]),
    )?;
    let reveal = wrap(
        RuntimeDialogueOpaqueRole::Reveal,
        RuntimeValue::Tuple(vec![
            RuntimeValue::u16(input.state.reveal.progress_milli),
            RuntimeValue::Bool(input.state.reveal.complete),
        ]),
    )?;
    let action =
        RuntimeDialogueActionToken::from_target(input.state.primary_action.target).runtime_value();
    RuntimeDialogueViewValue::try_new(
        character,
        content,
        occurrence,
        stage,
        reveal,
        action,
        input.state.read,
    )
    .map(RuntimeDialogueViewValue::into_runtime_value)
    .map_err(|error| error.to_string())
}

fn derive_handler_route_id(
    mount: ViewMountId,
    key: &MountedViewHandlerKey,
    target: &InteractionTarget,
    revision: u64,
) -> ViewHandlerRouteId {
    let mut transcript = Vec::new();
    transcript.extend_from_slice(b"arcweft.view-handler-route.v1\0");
    transcript.extend_from_slice(&mount.get().to_le_bytes());
    let path = key.path.style_path_words();
    transcript.extend_from_slice(
        &u32::try_from(path.len())
            .expect("accepted View paths fit the route transcript")
            .to_le_bytes(),
    );
    for word in path {
        transcript.extend_from_slice(&word.to_le_bytes());
    }
    transcript.extend_from_slice(&key.instruction.to_le_bytes());
    transcript.push(key.event.semantic_tag());
    transcript.extend_from_slice(&key.program.as_bytes());
    let target = target.id().as_str().as_bytes();
    transcript.extend_from_slice(
        &u32::try_from(target.len())
            .expect("accepted interaction targets fit the route transcript")
            .to_le_bytes(),
    );
    transcript.extend_from_slice(target);
    transcript.extend_from_slice(&revision.to_le_bytes());
    ViewHandlerRouteId::from_digest(*blake3::hash(&transcript).as_bytes())
}

type ReconciledRootHandles<'a> = (
    Vec<PresentationHandleRecord>,
    BTreeMap<PresentationHandleId, DialogueTextInput<'a>>,
    Vec<BundleViewDiagnostic>,
);

fn reconcile_root_handles<'a>(
    handles: &[PresentationHandleRecord],
    dialogue: &'a [DialogueViewInput<'a>],
) -> ReconciledRootHandles<'a> {
    let dialogue_handles = dialogue
        .iter()
        .map(|input| {
            PresentationHandleRecord::new(
                input.handle.clone(),
                PresentationResourceKind::View,
                input.view.as_str().to_owned(),
                Some("dialogue".to_owned()),
                PresentationResourceState::Mounted,
                None,
                0,
            )
        })
        .collect::<Vec<_>>();
    let dialogue_handle_ids = dialogue_handles
        .iter()
        .map(|handle| handle.id.clone())
        .collect::<BTreeSet<_>>();
    let diagnostics = handles
        .iter()
        .filter(|handle| dialogue_handle_ids.contains(&handle.id))
        .map(|handle| BundleViewDiagnostic {
            code: BundleViewDiagnosticCode::InvalidControlFlow,
            handle: Some(handle.id.clone()),
            mount: None,
            view: Some(handle.resource_id.clone()),
            instruction: None,
            cause: None,
            message: format!(
                "presentation handle `{}` collides with a retained dialogue occurrence",
                handle.id
            ),
        })
        .collect();
    let handles = handles
        .iter()
        .filter(|handle| !dialogue_handle_ids.contains(&handle.id))
        .cloned()
        .chain(dialogue_handles)
        .collect();
    let inputs = dialogue
        .iter()
        .map(|input| {
            (
                input.handle.clone(),
                DialogueTextInput {
                    frame: input.frame,
                    state: input.state,
                },
            )
        })
        .collect();
    (handles, inputs, diagnostics)
}

impl BundleViewRuntime {
    /// Reconciles live presentation handles and evaluates every visible View occurrence.
    ///
    /// Bindings update persistent projections by name. A later frame that omits a
    /// binding retains its last typed value; an input that has never been supplied
    /// fails with a structured diagnostic if an executed program consumes it.
    pub fn evaluate(
        &mut self,
        handles: &[PresentationHandleRecord],
        bindings: &[RuntimeBinding],
        reduce_motion: bool,
    ) -> BundleViewFrame {
        let mut backend = VmRuntimePureCallBackend::default();
        self.evaluate_with_dialogue_and_backend(
            BundleViewRootInput::Descriptions(handles),
            &[],
            bindings,
            reduce_motion,
            &RuntimeFormatContext::default(),
            &mut backend,
        )
    }

    /// Reconciles ordinary handles together with typed dialogue View occurrences.
    pub fn evaluate_with_dialogue<'a>(
        &mut self,
        handles: &[PresentationHandleRecord],
        dialogue: &'a [DialogueViewInput<'a>],
        bindings: &[RuntimeBinding],
        reduce_motion: bool,
    ) -> BundleViewFrame {
        let mut backend = VmRuntimePureCallBackend::default();
        self.evaluate_with_dialogue_and_backend(
            BundleViewRootInput::Descriptions(handles),
            dialogue,
            bindings,
            reduce_motion,
            &RuntimeFormatContext::default(),
            &mut backend,
        )
    }

    /// Reconciles Views while sharing the session's exact pure-call backend.
    #[expect(
        clippy::too_many_lines,
        reason = "frame reconciliation keeps ordered handle lifecycle, retained mounts, dialogue roots, and handler-token publication in one atomic orchestration"
    )]
    pub fn evaluate_with_dialogue_and_backend<'a, B: RuntimeCallBackend>(
        &mut self,
        roots: BundleViewRootInput<'_>,
        dialogue: &'a [DialogueViewInput<'a>],
        bindings: &[RuntimeBinding],
        reduce_motion: bool,
        format_context: &RuntimeFormatContext,
        pure_backend: &mut B,
    ) -> BundleViewFrame {
        let handles = match roots.handles() {
            Ok(handles) => handles,
            Err(error) => {
                return BundleViewFrame {
                    mounts: Vec::new(),
                    diagnostics: vec![BundleViewDiagnostic {
                        code: BundleViewDiagnosticCode::InputType,
                        handle: None,
                        mount: None,
                        view: None,
                        instruction: None,
                        cause: None,
                        message: error.to_string(),
                    }],
                };
            }
        };
        let handles = handles.as_ref();
        let ingress = (|| {
            let mut admission = self.retained_value_admission();
            roots.admit(&mut admission, self.catalog.as_ref())?;
            self.admit_retained_metadata(&mut admission)?;
            admission.validate_metadata_string(format_context.active_locale().as_str())?;
            admission.validate_metadata_collection(bindings.len())?;
            for binding in bindings {
                admission.validate_metadata_string(&binding.name)?;
            }
            for value in self
                .retained_runtime_values()
                .chain(bindings.iter().map(|binding| &binding.value))
            {
                admission.validate(value)?;
            }
            Ok::<(), crate::presentation_projection::PresentationProjectionError>(())
        })();
        if let Err(error) = ingress {
            let cause = match &error {
                crate::presentation_projection::PresentationProjectionError::Resource(
                    arcweft_core::value::AwbcRuntimeValueSnapshotError::Resource(
                        arcweft_core::entry::RuntimeSchemaError::BudgetExceeded { budget },
                    ),
                ) => Some(super::BundleViewDiagnosticCause::InputBudget {
                    budget: (*budget).to_owned(),
                }),
                _ => None,
            };
            return BundleViewFrame {
                mounts: Vec::new(),
                diagnostics: vec![BundleViewDiagnostic {
                    code: BundleViewDiagnosticCode::InputType,
                    handle: None,
                    mount: None,
                    view: None,
                    instruction: None,
                    cause,
                    message: error.to_string(),
                }],
            };
        }
        if let Err(error) = self.validate_dialogue_inputs(dialogue) {
            return BundleViewFrame {
                mounts: Vec::new(),
                diagnostics: vec![BundleViewDiagnostic::invalid_dialogue_view_owner(&error)],
            };
        }
        let active_required_dialogue_views =
            dialogue.iter().map(|input| input.view.clone()).collect();
        for binding in bindings {
            self.view_root_bindings
                .insert(binding.name.clone(), binding.value.clone());
        }
        let mut axis_diagnostics = self.discard_invalid_axis_seed_reservations(handles);
        let Some(catalog) = self.catalog.as_ref() else {
            self.mounts.clear();
            self.axis_seeds.retain_mounts(&BTreeSet::new());
            return BundleViewFrame {
                mounts: Vec::new(),
                diagnostics: axis_diagnostics,
            };
        };
        let program = catalog.resource();

        let (all_handles, dialogue_inputs, collisions) = reconcile_root_handles(handles, dialogue);
        let live_handles = all_handles
            .iter()
            .filter(|handle| !handle.is_terminal())
            .filter(|handle| {
                ViewId::parse_public(handle.resource_id.clone())
                    .ok()
                    .and_then(|view| catalog.definition_index(&view))
                    .is_some()
            })
            .map(|handle| handle.id.clone())
            .collect::<BTreeSet<_>>();
        self.mounts
            .retain(|key, _| live_handles.contains(&key.handle));
        let live_root_mounts = self
            .mounts
            .iter()
            .filter(|(key, _)| key.path.segments().is_empty())
            .map(|(_, mounted)| mounted.state.mount())
            .collect::<BTreeSet<_>>();
        self.axis_seeds.retain_mounts(&live_root_mounts);

        let mut evaluator = ViewEvaluator {
            catalog,
            registry: &self.registry,
            generation: self.generation,
            program,
            program_id: catalog.program_id(),
            parts: catalog.parts(),
            text: self.text.as_ref(),
            inventory: &self.inventory,
            logical_time: self.logical_time,
            allocator: &mut self.allocator,
            view_root_bindings: &self.view_root_bindings,
            dialogue_inputs,
            mounts: &mut self.mounts,
            axis_seeds: &mut self.axis_seeds,
            reduce_motion,
            instruction_budget: VIEW_FRAME_OPERATION_BUDGET,
            value_budget: FxEvaluationBudget::new(VIEW_VALUE_OPERATION_BUDGET),
            style_scope_allocator: ViewStyleScopeAllocator::default(),
            visited: BTreeSet::new(),
            diagnostics: {
                axis_diagnostics.extend(collisions);
                axis_diagnostics
            },
            program_runtime: &self.program_runtime,
            dialogue_schema: self.dialogue_schema.as_deref(),
            format_context,
            pure_backend,
            staged_event_tokens: BTreeMap::new(),
        };
        let mut output = Vec::new();
        let mut evaluated_handles = BTreeSet::new();

        for handle in &all_handles {
            if handle.is_terminal() {
                continue;
            }
            let Ok(view) = ViewId::parse_public(handle.resource_id.clone()) else {
                if handle.kind == PresentationResourceKind::View
                    && handle.state == PresentationResourceState::Mounted
                {
                    evaluator.diagnostics.push(BundleViewDiagnostic {
                        code: BundleViewDiagnosticCode::MissingDefinition,
                        handle: Some(handle.id.clone()),
                        mount: None,
                        view: Some(handle.resource_id.clone()),
                        instruction: None,
                        cause: None,
                        message: format!(
                            "presentation handle `{}` references missing View definition `{}`",
                            handle.id, handle.resource_id
                        ),
                    });
                }
                continue;
            };
            let Some(definition_index) = evaluator.catalog.definition_index(&view) else {
                if handle.kind == PresentationResourceKind::View
                    && handle.state == PresentationResourceState::Mounted
                {
                    evaluator.diagnostics.push(BundleViewDiagnostic {
                        code: BundleViewDiagnosticCode::MissingDefinition,
                        handle: Some(handle.id.clone()),
                        mount: None,
                        view: Some(handle.resource_id.clone()),
                        instruction: None,
                        cause: None,
                        message: format!(
                            "presentation handle `{}` references missing View definition `{}`",
                            handle.id, handle.resource_id
                        ),
                    });
                }
                continue;
            };
            let key = ViewOccurrenceKey {
                handle: handle.id.clone(),
                path: BundleViewInstancePath::default(),
            };
            let arguments = match roots.arguments(&handle.id) {
                Ok(arguments) => arguments,
                Err(error) => {
                    evaluator.record_failure(
                        &key,
                        &view,
                        None,
                        EvaluationFailure::new(
                            BundleViewDiagnosticCode::InputType,
                            None,
                            error.to_string(),
                        ),
                    );
                    continue;
                }
            };
            match evaluator.prepare_occurrence(&key, definition_index, arguments) {
                Ok(()) => {
                    evaluator.visited.insert(key.clone());
                }
                Err(error) => {
                    evaluator.record_failure(&key, &view, None, error);
                    continue;
                }
            }
            if handle.is_render_visible() {
                let root_output = evaluator.evaluate_occurrence(
                    key,
                    definition_index,
                    0,
                    ViewStyleScopeStack::default(),
                );
                if !root_output.is_empty() {
                    evaluated_handles.insert(handle.id.clone());
                }
                output.extend(root_output);
            }
        }

        evaluator.mounts.retain(|key, _| {
            !evaluated_handles.contains(&key.handle) || evaluator.visited.contains(key)
        });
        output.sort_by(|left, right| {
            (&left.handle, &left.path, left.mount).cmp(&(&right.handle, &right.path, right.mount))
        });
        let diagnostics = std::mem::take(&mut evaluator.diagnostics);
        let active_routes = output
            .iter()
            .flat_map(|mount| mount.events.iter())
            .map(BundleViewEventBinding::route)
            .collect::<BTreeSet<_>>();
        self.event_tokens = evaluator
            .staged_event_tokens
            .into_iter()
            .filter(|(route, _)| active_routes.contains(route))
            .collect();
        self.required_dialogue_views = active_required_dialogue_views;
        BundleViewFrame {
            mounts: output,
            diagnostics,
        }
    }

    fn discard_invalid_axis_seed_reservations(
        &mut self,
        handles: &[PresentationHandleRecord],
    ) -> Vec<BundleViewDiagnostic> {
        self.axis_seeds
            .cleanup_known_handles(handles)
            .into_iter()
            .map(|handle| BundleViewDiagnostic {
                code: BundleViewDiagnosticCode::InvalidControlFlow,
                handle: Some(handle.clone()),
                mount: None,
                view: None,
                instruction: None,
            cause: None,
                message: format!(
                    "pending View axis seed for `{handle}` was discarded because the handle resolved to a non-View resource"
                ),
            })
            .collect()
    }
}

impl<B: RuntimeCallBackend> ViewEvaluator<'_, B> {
    fn prepare_occurrence(
        &mut self,
        key: &ViewOccurrenceKey,
        definition_index: ViewDefinitionIndex,
        call_arguments: Option<BTreeMap<u16, RuntimeValue>>,
    ) -> Result<(), EvaluationFailure> {
        let definition = self.definition(definition_index).clone();
        let definition_view = definition.public_id.view_id().clone();
        if let Some(existing) = self.mounts.get(key)
            && existing.view() != &definition_view
        {
            return Err(EvaluationFailure::new(
                BundleViewDiagnosticCode::InvalidControlFlow,
                None,
                format!(
                    "retained occurrence changed definition from `{}` to `{}`",
                    existing.view(),
                    definition.public_id
                ),
            ));
        }
        if !self.mounts.contains_key(key) {
            self.create_occurrence(key, definition_index, &definition, &definition_view)?;
        }

        let mut mounted = self
            .mounts
            .remove(key)
            .expect("prepared occurrence was inserted above");
        let result = self
            .refresh_projected_state(&definition, &mut mounted)
            .and_then(|()| self.refresh_parameters(key, &definition, &mut mounted, call_arguments));
        self.mounts.insert(key.clone(), mounted);
        result
    }

    fn create_occurrence(
        &mut self,
        key: &ViewOccurrenceKey,
        definition_index: ViewDefinitionIndex,
        definition: &ViewDefinitionResource,
        definition_view: &ViewId,
    ) -> Result<(), EvaluationFailure> {
        let registry = self.registry.resolve(definition_view).ok_or_else(|| {
            EvaluationFailure::new(
                BundleViewDiagnosticCode::MissingDefinition,
                None,
                format!("View `{definition_view}` is absent from the accepted registry"),
            )
        })?;
        let mount = self.allocator.allocate().map_err(|error| {
            EvaluationFailure::new(
                BundleViewDiagnosticCode::EvaluationBudgetExceeded,
                None,
                error.to_string(),
            )
        })?;
        let root_axis_seed = key
            .path
            .segments()
            .is_empty()
            .then(|| self.axis_seeds.prepare_root_mount(&key.handle, mount))
            .transpose()
            .map_err(|error| {
                EvaluationFailure::new(
                    BundleViewDiagnosticCode::InvalidControlFlow,
                    None,
                    error.to_string(),
                )
            })?;
        let parameters = self
            .inventory
            .parameter_types()
            .iter()
            .copied()
            .map(fx_placeholder)
            .collect();
        let state = self
            .inventory
            .state_types()
            .iter()
            .copied()
            .map(fx_placeholder)
            .collect();
        let mount_state = ViewMountState::new(
            mount,
            self.program_id.clone(),
            definition.state_schema_hash,
            parameters,
            state,
            self.inventory,
        )
        .map_err(|error| EvaluationFailure::value(None, &error))?;
        self.mounts.insert(
            key.clone(),
            MountedView {
                owner: ResolvedMountedViewOwner::Arcweft {
                    view: definition_view.clone(),
                    registry,
                    definition: definition_index,
                    program: self.program_id.clone(),
                    revision: self.catalog.revision(),
                    generation: self.generation,
                },
                activation_logical_time: self.logical_time,
                deterministic_seed: deterministic_mount_seed(
                    &key.handle,
                    &key.path,
                    definition_view,
                ),
                state: mount_state,
                initialized_parameters: BTreeSet::new(),
                initialized_state: BTreeSet::new(),
                runtime_parameters: BTreeMap::new(),
                local_state: BTreeMap::new(),
                execution_locals: Vec::new(),
                expression_evaluations: BTreeMap::new(),
                handler_seals: BTreeMap::new(),
                text_input_seals: BTreeMap::new(),
                next_handler_seal_revision: 1,
            },
        );
        if let Some(plan) = root_axis_seed
            && let Err(error) = self.axis_seeds.commit_root_mount(plan)
        {
            self.mounts.remove(key);
            return Err(EvaluationFailure::new(
                BundleViewDiagnosticCode::InvalidControlFlow,
                None,
                error.to_string(),
            ));
        }
        Ok(())
    }

    fn refresh_projected_state(
        &self,
        definition: &ViewDefinitionResource,
        mounted: &mut MountedView,
    ) -> Result<(), EvaluationFailure> {
        for input in self.program.value_inputs.iter().filter(|input| {
            input.namespace == ViewValueInputNamespace::State
                && matches!(
                    input.source,
                    ViewValueInputSource::Projection { .. }
                        | ViewValueInputSource::LifetimeProjection { .. }
                )
        }) {
            let path = match &input.source {
                ViewValueInputSource::Projection { path } => path.clone(),
                ViewValueInputSource::LifetimeProjection { scope, path } => {
                    std::iter::once(scope.clone())
                        .chain(path.iter().cloned())
                        .collect()
                }
                ViewValueInputSource::DefinitionParameter { .. } => unreachable!(),
            };
            let Some(value) = resolve_path(self.view_root_bindings, &path) else {
                continue;
            };
            let converted = runtime_to_fx(value, input.value_type).map_err(|error| {
                EvaluationFailure::new(
                    BundleViewDiagnosticCode::InputType,
                    None,
                    format!(
                        "View `{}` state projection `{}` cannot initialize slot {}: {error}",
                        definition.public_id,
                        path.join("."),
                        input.slot
                    ),
                )
            })?;
            mounted
                .state
                .set_state(input.slot, converted, self.inventory)
                .map_err(|error| EvaluationFailure::value(None, &error))?;
            mounted.initialized_state.insert(input.slot);
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "supplied values, ordered defaults, and required-parameter validation form one atomic mount hydration rule"
    )]
    fn refresh_parameters(
        &mut self,
        key: &ViewOccurrenceKey,
        definition: &ViewDefinitionResource,
        mounted: &mut MountedView,
        mut call_arguments: Option<BTreeMap<u16, RuntimeValue>>,
    ) -> Result<(), EvaluationFailure> {
        if let ViewProgramRuntimeAuthority::Awbc(program) = self.program_runtime {
            let supplied = definition.parameters.iter().filter_map(|parameter| {
                let value = match &call_arguments {
                    Some(arguments) => arguments.get(&parameter.ordinal),
                    None => self.view_root_bindings.get(&parameter.name),
                }?;
                Some((parameter, value))
            });
            let failure = |message| {
                EvaluationFailure::new(BundleViewDiagnosticCode::InputType, None, message)
            };
            if let Some(contract) = definition.parameter_contract {
                let contract = program
                    .semantic_type_id(contract)
                    .ok_or_else(|| failure("missing View input contract".to_owned()))?;
                program
                    .program_arc()
                    .validate_parameter_contract_values(
                        contract,
                        supplied.map(|(parameter, value)| (usize::from(parameter.ordinal), value)),
                        arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                    )
                    .map_err(|error| failure(error.to_string()))?;
            } else {
                let owner = RuntimeProgramOwner::Awbc(program.program_arc());
                for (parameter, value) in supplied {
                    value
                        .validate_unrestricted_typed_for_program_with_limits(
                            &owner,
                            parameter.semantic_type,
                            arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                        )
                        .map_err(|error| failure(error.to_string()))?;
                }
            }
        }
        let mut supplied_parameters = BTreeSet::new();
        for parameter in &definition.parameters {
            if parameter.role == ViewParameterRole::Dialogue
                && self.dialogue_inputs.contains_key(&key.handle)
            {
                supplied_parameters.insert(parameter.ordinal);
                if let Some(default) = &parameter.default_program {
                    mounted.expression_evaluations.remove(&default.program);
                }
            }
            let supplied_runtime = match call_arguments.as_mut() {
                Some(arguments) => arguments.remove(&parameter.ordinal),
                None => self.view_root_bindings.get(&parameter.name).cloned(),
            };
            if let Some(value) = supplied_runtime {
                supplied_parameters.insert(parameter.ordinal);
                if let Some(default) = &parameter.default_program {
                    mounted.expression_evaluations.remove(&default.program);
                }
                if let (Some(value_type), Some(slot)) = (parameter.value_type, parameter.value_slot)
                {
                    let converted = runtime_to_fx(&value, value_type).map_err(|error| {
                        EvaluationFailure::new(
                            BundleViewDiagnosticCode::InputType,
                            None,
                            format!(
                                "View `{}` parameter `{}` cannot initialize slot {slot}: {error}",
                                definition.public_id, parameter.name
                            ),
                        )
                    })?;
                    mounted
                        .state
                        .set_parameter(slot, converted, self.inventory)
                        .map_err(|error| EvaluationFailure::value(None, &error))?;
                    mounted.initialized_parameters.insert(slot);
                }
                mounted
                    .runtime_parameters
                    .insert(parameter.name.clone(), value);
            }
        }

        for parameter in &definition.parameters {
            let Some(default_program) = &parameter.default_program else {
                continue;
            };
            if supplied_parameters.contains(&parameter.ordinal) {
                continue;
            }
            self.evaluate_parameter_default(key, definition, mounted, parameter, default_program)?;
            if let (Some(slot), Some(value_type)) = (parameter.value_slot, parameter.value_type) {
                let value = runtime_to_fx(
                    mounted
                        .runtime_parameters
                        .get(&parameter.name)
                        .expect("default evaluation publishes its only result owner"),
                    value_type,
                )
                .map_err(|error| {
                    EvaluationFailure::new(
                        BundleViewDiagnosticCode::InputType,
                        None,
                        error.to_string(),
                    )
                })?;
                mounted
                    .state
                    .set_parameter(slot, value, self.inventory)
                    .map_err(|error| EvaluationFailure::value(None, &error))?;
                mounted.initialized_parameters.insert(slot);
            }
        }

        for parameter in &definition.parameters {
            let initialized = parameter
                .value_slot
                .is_some_and(|slot| mounted.initialized_parameters.contains(&slot))
                || mounted.runtime_parameters.contains_key(&parameter.name)
                || (parameter.role == ViewParameterRole::Dialogue
                    && self.dialogue_inputs.contains_key(&key.handle));
            if !initialized && parameter.default_program.is_none() {
                return Err(EvaluationFailure::new(
                    BundleViewDiagnosticCode::MissingInput,
                    None,
                    format!(
                        "View `{}` requires parameter `{}`",
                        definition.public_id, parameter.name
                    ),
                ));
            }
        }
        if let Some(contract) = definition.parameter_contract {
            let ViewProgramRuntimeAuthority::Awbc(program) = self.program_runtime else {
                return Err(EvaluationFailure::new(
                    BundleViewDiagnosticCode::InputType,
                    None,
                    "generic View inputs have no admitted program type authority",
                ));
            };
            let contract = program.semantic_type_id(contract).ok_or_else(|| {
                EvaluationFailure::new(
                    BundleViewDiagnosticCode::InputType,
                    None,
                    "missing View input contract",
                )
            })?;
            let dialogue_values = definition
                .parameters
                .iter()
                .filter(|parameter| {
                    parameter.role == ViewParameterRole::Dialogue
                        && !mounted.runtime_parameters.contains_key(&parameter.name)
                })
                .map(|parameter| {
                    let input = self.dialogue_inputs.get(&key.handle).ok_or_else(|| {
                        EvaluationFailure::new(
                            BundleViewDiagnosticCode::MissingInput,
                            None,
                            "missing dialogue input",
                        )
                    })?;
                    dialogue_view_runtime_value(parameter.semantic_type, input)
                        .map(|value| (usize::from(parameter.ordinal), value))
                        .map_err(|error| {
                            EvaluationFailure::new(BundleViewDiagnosticCode::InputType, None, error)
                        })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let values = definition
                .parameters
                .iter()
                .filter_map(|parameter| {
                    mounted
                        .runtime_parameters
                        .get(&parameter.name)
                        .map(|value| (usize::from(parameter.ordinal), value))
                })
                .chain(
                    dialogue_values
                        .iter()
                        .map(|(ordinal, value)| (*ordinal, value)),
                );
            if program
                .program_arc()
                .validate_parameter_contract_values(
                    contract,
                    values,
                    arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                )
                .is_err()
            {
                return Err(EvaluationFailure::new(
                    BundleViewDiagnosticCode::InputType,
                    None,
                    "View inputs violate their joint generic parameter contract",
                ));
            }
        }
        Ok(())
    }

    fn resolve_execution_input<'value>(
        &'value self,
        handle: &PresentationHandleId,
        definition: &ViewDefinitionResource,
        mounted: &'value MountedView,
        instruction: usize,
        input: arcweft_view::ViewExecutionInput,
        diagnostic: BundleViewDiagnosticCode,
    ) -> Result<std::borrow::Cow<'value, RuntimeValue>, EvaluationFailure> {
        let failure =
            |message: String| EvaluationFailure::new(diagnostic, Some(instruction), message);
        let ViewProgramRuntimeAuthority::Awbc(_) = self.program_runtime else {
            return Err(failure(
                "execution input has no accepted Core authority".to_owned(),
            ));
        };
        let value = match input.source {
            arcweft_view::ViewExecutionInputSource::Parameter(parameter) => {
                let source = definition
                    .parameters
                    .get(parameter.index())
                    .filter(|source| source.semantic_type == input.value_type())
                    .ok_or_else(|| failure("stale parameter input".to_owned()))?;
                if source.role == ViewParameterRole::Dialogue {
                    dialogue_view_runtime_value(
                        source.semantic_type,
                        self.dialogue_inputs
                            .get(handle)
                            .ok_or_else(|| failure("missing dialogue input".to_owned()))?,
                    )
                    .map(std::borrow::Cow::Owned)
                    .map_err(failure)?
                } else {
                    let value = mounted
                        .runtime_parameters
                        .get(&source.name)
                        .ok_or_else(|| {
                            EvaluationFailure::new(
                                BundleViewDiagnosticCode::MissingInput,
                                Some(instruction),
                                format!("parameter '{}' is uninitialized", source.name),
                            )
                        })?;
                    std::borrow::Cow::Borrowed(value)
                }
            }
            arcweft_view::ViewExecutionInputSource::Local(coordinate) => {
                let value = mounted
                    .execution_locals
                    .iter()
                    .rev()
                    .find_map(|scope| scope.get(&coordinate))
                    .ok_or_else(|| {
                        failure("local input is outside its initialized lexical scope".to_owned())
                    })?;
                std::borrow::Cow::Borrowed(&value.value)
            }
        };

        Ok(value)
    }

    fn admit_execution_input(
        definition: &ViewDefinitionResource,
        input: arcweft_view::ViewExecutionInput,
        value: &RuntimeValue,
        admission: &mut arcweft_core::value::RuntimeRetainedValueAdmission,
    ) -> Result<(), arcweft_core::value::AwbcRuntimeValueSnapshotError> {
        let generic_parameter = definition.parameter_contract.is_some()
            && matches!(input.source, arcweft_view::ViewExecutionInputSource::Parameter(parameter)
                if definition.parameters[parameter.index()].role == ViewParameterRole::Value);
        if generic_parameter {
            admission.validate(value)
        } else {
            admission.validate_typed(value, input.value_type())
        }
    }

    fn evaluate_expression_program(
        &mut self,
        handle: &PresentationHandleId,
        definition: &ViewDefinitionResource,
        mounted: &mut MountedView,
        instruction: usize,
        expression: &arcweft_view::ViewExpressionProgram,
    ) -> Result<RuntimeValue, EvaluationFailure> {
        let expression_failure = |message: String, trap| {
            EvaluationFailure::new(
                BundleViewDiagnosticCode::InvalidValueProgram,
                None,
                format!(
                    "View `{}` expression {}: {message}",
                    definition.public_id, expression.program
                ),
            )
            .in_expression(expression, trap)
        };
        let failure = |message| expression_failure(message, None);
        let ViewProgramRuntimeAuthority::Awbc(program) = self.program_runtime else {
            return Err(failure("no admitted Core program authority".to_owned()));
        };
        let owner = RuntimeProgramOwner::Awbc(program.program_arc());
        let mut admission = arcweft_core::value::RuntimeRetainedValueAdmission::for_program(
            owner.clone(),
            arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
        );
        let mut candidates = Vec::with_capacity(expression.inputs.len());
        for input in expression.inputs.iter() {
            let value = self
                .resolve_execution_input(
                    handle,
                    definition,
                    mounted,
                    instruction,
                    *input,
                    BundleViewDiagnosticCode::InvalidValueProgram,
                )
                .map_err(|error| error.in_expression(expression, None))?;
            Self::admit_execution_input(definition, *input, &value, &mut admission)
                .map_err(|error| failure(error.to_string()))?;
            candidates.push(value);
        }
        let mut inputs = Vec::with_capacity(expression.inputs.len());
        let mut snapshots = Vec::with_capacity(expression.inputs.len());
        for value in candidates {
            let value = value.into_owned();
            snapshots.push(
                AwbcRuntimeValueSnapshot::from_runtime_value_for_program(&value, &owner)
                    .map_err(|error| failure(error.to_string()))?,
            );
            inputs.push(value);
        }
        let budget_failure = || {
            EvaluationFailure::new(
                BundleViewDiagnosticCode::EvaluationBudgetExceeded,
                None,
                "View expression exhausted its shared frame value budget",
            )
            .in_expression(expression, None)
        };
        if let Some(cached) = mounted.expression_evaluations.get(&expression.program)
            && std::sync::Arc::ptr_eq(&cached.owner, &program.program_arc())
            && cached.program == expression.program
            && cached.inputs.as_ref() == snapshots.as_slice()
            && &cached.format_context == self.format_context
        {
            admission
                .validate_typed_snapshot_in_invocation(
                    &cached.result,
                    expression.result_type,
                    cached.type_instantiation.as_deref(),
                )
                .map_err(|error| failure(error.to_string()))?;
            self.value_budget
                .charge_operations(cached.operations, instruction)
                .map_err(|_| budget_failure())?;
            return cached
                .result
                .copy_unrestricted_runtime_value_for_program_with_limits(
                    &owner,
                    arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                )
                .map_err(|error| failure(error.to_string()));
        }
        let limit = self.value_budget.remaining();
        if limit == 0 {
            self.value_budget
                .charge_operations(1, instruction)
                .map_err(|_| budget_failure())?;
        }
        let mut executor =
            arcweft_core::awbc::product_step::AwbcProductStepExecutor::for_admitted_program_invocation(
                program.clone(),
                expression.program,
                inputs,
                arcweft_core::task::GenerationId::new(0),
                u64::from(limit),
            )
            .map_err(|error| failure(error.into_parts().0.to_string()))?;
        executor.set_format_context(self.format_context.clone());
        let output = executor.step_with_pure_backend(
            Default::default(),
            arcweft_core::step::RuntimeStepOptions {
                mode: arcweft_core::step::RuntimeStepMode::Drain,
                budget: arcweft_core::step::RuntimeStepBudget {
                    max_ops: limit as usize,
                },
                max_new_task_requests: 0,
            },
            self.pure_backend,
        );
        let operations = u32::try_from(output.stats.executed_ops)
            .map_err(|_| failure("evaluation operation count overflows".to_owned()))?;
        self.value_budget
            .charge_operations(operations, instruction)
            .map_err(|_| budget_failure())?;
        if output.stop_reason == arcweft_core::step::RuntimeStepStopReason::BudgetExhausted {
            return Err(budget_failure());
        }
        if let Some(arcweft_core::awbc::fiber::FiberTerminalValue::Trapped(trap)) =
            &executor.compact_fiber().terminal
        {
            let message = trap
                .message
                .clone()
                .unwrap_or_else(|| format!("AWBC trap {:?}", trap.code));
            return Err(expression_failure(message, Some(trap.code)));
        }
        if !output.output.diagnostics.is_empty()
            || output.output.requests != Default::default()
            || output.output.effects != Default::default()
            || output
                .output
                .flow_events
                .iter()
                .any(|event| !matches!(event, arcweft_core::plan::FlowEvent::Return { .. }))
            || !output.output.root_transitions.is_empty()
            || !output.output.root_commands.is_empty()
        {
            let message = output.output.diagnostics.first().map_or_else(
                || "expression produced a non-value result".to_owned(),
                |diagnostic| diagnostic.message.clone(),
            );
            return Err(failure(message));
        }
        let type_instantiation = executor
            .compact_fiber()
            .frames
            .first()
            .ok_or_else(|| failure("program has no original invocation frame".to_owned()))?
            .type_instantiation
            .as_ref()
            .map(std::sync::Arc::clone);
        let (_, value) = executor
            .take_program_result()
            .map_err(|error| failure(error.to_string()))?
            .ok_or_else(|| failure("program returned no value".to_owned()))?;
        admission
            .validate_typed_in_invocation(
                &value,
                expression.result_type,
                type_instantiation.as_deref(),
            )
            .map_err(|error| failure(error.to_string()))?;
        let result = AwbcRuntimeValueSnapshot::from_runtime_value_for_program(&value, &owner)
            .map_err(|error| failure(error.to_string()))?;
        mounted.expression_evaluations.insert(
            expression.program,
            super::MountedViewExpressionEvaluation {
                owner: program.program_arc(),
                program: expression.program,
                inputs: snapshots.into_boxed_slice(),
                format_context: self.format_context.clone(),
                type_instantiation,
                result,
                operations,
            },
        );
        Ok(value)
    }

    fn evaluate_parameter_default(
        &mut self,
        key: &ViewOccurrenceKey,
        definition: &ViewDefinitionResource,
        mounted: &mut MountedView,
        parameter: &arcweft_bundle::resource_codec::ViewParameterResource,
        default: &arcweft_view::ViewExpressionProgram,
    ) -> Result<(), EvaluationFailure> {
        let value = self.evaluate_expression_program(
            &key.handle,
            definition,
            mounted,
            usize::from(parameter.ordinal),
            default,
        )?;
        let ViewProgramRuntimeAuthority::Awbc(program) = self.program_runtime else {
            unreachable!("expression evaluator requires Core authority")
        };
        let failure = |message| {
            EvaluationFailure::new(BundleViewDiagnosticCode::InvalidValueProgram, None, message)
        };
        let compatible = match definition.parameter_contract {
            Some(contract) => program.semantic_type_id(contract).is_some_and(|contract| {
                program
                    .program_arc()
                    .validate_parameter_contract_values(
                        contract,
                        definition.parameters.iter().filter_map(|source| {
                            if source.ordinal == parameter.ordinal {
                                Some((usize::from(source.ordinal), &value))
                            } else {
                                mounted
                                    .runtime_parameters
                                    .get(&source.name)
                                    .map(|value| (usize::from(source.ordinal), value))
                            }
                        }),
                        arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                    )
                    .is_ok()
            }),
            None => value
                .validate_unrestricted_typed_for_program_with_limits(
                    &RuntimeProgramOwner::Awbc(program.program_arc()),
                    parameter.semantic_type,
                    arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                )
                .is_ok(),
        };
        if !compatible {
            return Err(failure(
                "result violates the declared parameter type".to_owned(),
            ));
        }
        mounted
            .runtime_parameters
            .insert(parameter.name.clone(), value);
        Ok(())
    }

    fn evaluate_occurrence(
        &mut self,
        key: ViewOccurrenceKey,
        definition_index: ViewDefinitionIndex,
        depth: usize,
        style_scopes: ViewStyleScopeStack,
    ) -> Vec<BundleViewMountOutput> {
        let definition = self.definition(definition_index).clone();
        if depth >= VIEW_RECURSION_LIMIT {
            self.record_failure(
                &key,
                definition.public_id.view_id(),
                None,
                EvaluationFailure::new(
                    BundleViewDiagnosticCode::RecursionLimitExceeded,
                    None,
                    format!("View call depth exceeds {VIEW_RECURSION_LIMIT}"),
                ),
            );
            return Vec::new();
        }
        self.visited.insert(key.clone());
        let mut mounted = self
            .mounts
            .remove(&key)
            .expect("visible occurrence was prepared before evaluation");
        let rollback = mounted.clone();
        mounted.execution_locals = vec![BTreeMap::new()];
        let mut style_scopes = style_scopes;
        let root_style_result = style_scopes
            .enter_definition(&definition.styles, &mut self.style_scope_allocator)
            .and_then(|()| {
                if key.path.segments().is_empty()
                    && let Some(sheet) = self
                        .dialogue_inputs
                        .get(&key.handle)
                        .and_then(|input| input.frame.effective.style_sheet())
                {
                    style_scopes.enter_definition(
                        &[ViewStyleApplicationTarget::Named {
                            sheet: sheet.clone(),
                        }],
                        &mut self.style_scope_allocator,
                    )?;
                }
                Ok(())
            })
            .map_err(|error| EvaluationFailure::style_scope(None, error));
        let mount_id = mounted.state.mount();
        let mut builder = MountRenderBuilder::new(mount_id, style_scopes);
        let mut descendants = Vec::new();
        let start = definition.body.start_instruction as usize;
        let end = definition.body.end_instruction as usize;
        let result = root_style_result.and_then(|()| {
            self.execute_span(
                &key,
                &definition,
                &mut mounted,
                &key.path,
                start,
                end,
                depth,
                &mut builder,
                &mut descendants,
            )
        });
        mounted.execution_locals.clear();
        match result {
            Ok(()) => {
                let host_axis_seed = if key.path.segments().is_empty() {
                    let Some(seed) = self.axis_seeds.mounted_seed(mount_id) else {
                        self.mounts.insert(key.clone(), mounted);
                        self.record_failure(
                            &key,
                            definition.public_id.view_id(),
                            Some(mount_id),
                            EvaluationFailure::new(
                                BundleViewDiagnosticCode::InvalidControlFlow,
                                None,
                                "root View mount has no host axis seed",
                            ),
                        );
                        return Vec::new();
                    };
                    Some(seed)
                } else {
                    None
                };
                let dialogue = self
                    .dialogue_inputs
                    .get(&key.handle)
                    .map(|input| input.state);
                if builder
                    .event_tokens
                    .keys()
                    .any(|binding| self.staged_event_tokens.contains_key(binding))
                {
                    self.mounts.insert(key.clone(), rollback);
                    self.record_failure(
                        &key,
                        definition.public_id.view_id(),
                        Some(mount_id),
                        EvaluationFailure::new(
                            BundleViewDiagnosticCode::InvalidHandler,
                            None,
                            "View frame repeats a sealed handler event route",
                        ),
                    );
                    return Vec::new();
                }
                self.staged_event_tokens
                    .extend(builder.event_tokens.clone());
                builder.retire_absent_repeat_state(&mut mounted);
                mounted
                    .handler_seals
                    .retain(|key, _| builder.handler_seals.contains(key));
                mounted
                    .text_input_seals
                    .retain(|key, _| builder.text_input_seals.contains(key));
                self.mounts.insert(key.clone(), mounted);
                let mut output = vec![BundleViewMountOutput {
                    handle: key.handle,
                    mount: mount_id,
                    view: definition.public_id.view_id().clone(),
                    path: key.path,
                    host_axis_seed,
                    dialogue,
                    active_targets: builder.targets.into_iter().collect(),
                    active_images: builder.images.into_iter().collect(),
                    action_buttons: builder.action_buttons,
                    text_inputs: builder.text_inputs,
                    paint: builder.paint,
                    text: builder.text,
                    fx: builder.fx,
                    events: builder.events,
                    style_nodes: builder.style_scopes.into_nodes(),
                }];
                output.extend(descendants);
                output
            }
            Err(error) => {
                let mount = rollback.state.mount();
                self.mounts.insert(key.clone(), rollback);
                self.record_failure(&key, definition.public_id.view_id(), Some(mount), error);
                Vec::new()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_span(
        &mut self,
        key: &ViewOccurrenceKey,
        definition: &ViewDefinitionResource,
        mounted: &mut MountedView,
        structural_path: &BundleViewInstancePath,
        start: usize,
        end: usize,
        depth: usize,
        builder: &mut MountRenderBuilder,
        descendants: &mut Vec<BundleViewMountOutput>,
    ) -> Result<(), EvaluationFailure> {
        let prior_depth = mounted.execution_locals.len();
        mounted.execution_locals.push(BTreeMap::new());
        let result = self.execute_span_body(
            key,
            definition,
            mounted,
            structural_path,
            start,
            end,
            depth,
            builder,
            descendants,
        );
        mounted.execution_locals.truncate(prior_depth);
        result
    }

    #[allow(clippy::too_many_arguments)]
    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive retained instruction dispatch keeps its state transitions together"
    )]
    fn execute_span_body(
        &mut self,
        key: &ViewOccurrenceKey,
        definition: &ViewDefinitionResource,
        mounted: &mut MountedView,
        structural_path: &BundleViewInstancePath,
        start: usize,
        end: usize,
        depth: usize,
        builder: &mut MountRenderBuilder,
        descendants: &mut Vec<BundleViewMountOutput>,
    ) -> Result<(), EvaluationFailure> {
        let scope_floor = mounted.execution_locals.len();
        let mut cursor = start;
        while cursor < end {
            self.charge_instruction(cursor)?;
            let instruction = self.program.instructions.get(cursor).ok_or_else(|| {
                EvaluationFailure::new(
                    BundleViewDiagnosticCode::InvalidControlFlow,
                    Some(cursor),
                    "View instruction index is out of bounds",
                )
            })?;
            match instruction {
                ViewProgramInstruction::Match { program, .. } => {
                    let failure = || {
                        EvaluationFailure::new(
                            BundleViewDiagnosticCode::InvalidValueProgram,
                            Some(cursor),
                            "Match selector result disagrees with its arm output contract",
                        )
                    };
                    let ranges = program
                        .ranges(
                            u32::try_from(cursor).map_err(|_| failure())?,
                            u32::try_from(end).map_err(|_| failure())?,
                        )
                        .ok_or_else(failure)?;
                    let result = self.evaluate_expression_program(
                        &key.handle,
                        definition,
                        mounted,
                        cursor,
                        &program.execution,
                    )?;
                    let RuntimeValue::Tuple(result) = result else {
                        return Err(failure());
                    };
                    let [tag, value]: [RuntimeValue; 2] =
                        result.try_into().map_err(|_| failure())?;
                    let RuntimeValue::UInt(arcweft_core::value::RuntimeUInt::U32(index)) = tag
                    else {
                        return Err(failure());
                    };
                    let index = usize::try_from(index).map_err(|_| failure())?;
                    if index >= program.arms.len() {
                        return Err(failure());
                    }
                    let outputs = &program.arms[index].outputs;
                    let values = match value {
                        RuntimeValue::Unit if outputs.is_empty() => Vec::new(),
                        RuntimeValue::Tuple(values) if values.len() == outputs.len() => values,
                        _ => return Err(failure()),
                    };
                    let ViewProgramRuntimeAuthority::Awbc(owner) = self.program_runtime else {
                        return Err(failure());
                    };
                    for (output, value) in outputs.iter().zip(&values) {
                        if !owner
                            .semantic_type_id(output.value_type)
                            .is_some_and(|ty| owner.value_matches_type(value, ty))
                        {
                            return Err(failure());
                        }
                    }
                    let prior_depth = mounted.execution_locals.len();
                    mounted.execution_locals.push(
                        outputs
                            .iter()
                            .zip(values)
                            .map(|(output, value)| {
                                (output.coordinate, MountedViewExecutionLocal::derived(value))
                            })
                            .collect(),
                    );
                    let range = ranges.arms()[index];
                    let result = self.execute_span(
                        key,
                        definition,
                        mounted,
                        structural_path,
                        range.start as usize,
                        range.end as usize,
                        depth,
                        builder,
                        descendants,
                    );
                    mounted.execution_locals.truncate(prior_depth);
                    result?;
                    cursor = ranges.continuation() as usize;
                }
                ViewProgramInstruction::Branch {
                    condition: program,
                    then_span,
                    else_span,
                    ..
                } => {
                    let (then_start, then_end, else_end) =
                        branch_bounds(cursor, *then_span, *else_span, end)?;
                    let condition = self.evaluate_expression_program(
                        &key.handle,
                        definition,
                        mounted,
                        cursor,
                        program,
                    )?;
                    match condition {
                        RuntimeValue::Bool(true) => self.execute_span(
                            key,
                            definition,
                            mounted,
                            structural_path,
                            then_start,
                            then_end,
                            depth,
                            builder,
                            descendants,
                        )?,
                        RuntimeValue::Bool(false) if else_span.is_some() => self.execute_span(
                            key,
                            definition,
                            mounted,
                            structural_path,
                            then_end,
                            else_end,
                            depth,
                            builder,
                            descendants,
                        )?,
                        RuntimeValue::Bool(false) => {}
                        value => {
                            return Err(EvaluationFailure::new(
                                BundleViewDiagnosticCode::InvalidValueProgram,
                                Some(cursor),
                                format!("branch program returned {:?}, expected Bool", value),
                            ));
                        }
                    }
                    cursor = else_end;
                }
                ViewProgramInstruction::RepeatKeyed { site, program, .. } => {
                    let invalid = || {
                        control_flow_failure(
                            cursor,
                            "repeat source or item output disagrees with its checked contract",
                        )
                    };
                    let range = program
                        .body_range(instruction_ordinal(cursor)?, instruction_ordinal(end)?)
                        .ok_or_else(invalid)?;
                    let source = self.evaluate_expression_program(
                        &key.handle,
                        definition,
                        mounted,
                        cursor,
                        &program.source.execution,
                    )?;
                    let RuntimeValue::Seq(sequence) = source else {
                        return Err(invalid());
                    };
                    if sequence.len() > VIEW_REPEAT_LIMIT as usize {
                        return Err(EvaluationFailure::new(
                            BundleViewDiagnosticCode::RepeatLimitExceeded,
                            Some(cursor),
                            format!(
                                "repeat length {} exceeds {VIEW_REPEAT_LIMIT}",
                                sequence.len()
                            ),
                        ));
                    }
                    let ViewProgramRuntimeAuthority::Awbc(owner) = self.program_runtime else {
                        return Err(invalid());
                    };
                    let mut keys = BTreeSet::new();
                    let mut items = Vec::new();
                    for value in sequence.into_values() {
                        let values = match value {
                            RuntimeValue::Unit if program.source.outputs.is_empty() => Vec::new(),
                            RuntimeValue::Tuple(values)
                                if values.len() == program.source.outputs.len() =>
                            {
                                values
                            }
                            _ => return Err(invalid()),
                        };
                        for (output, value) in program.source.outputs.iter().zip(&values) {
                            if !owner
                                .semantic_type_id(output.value_type)
                                .is_some_and(|ty| owner.value_matches_type(value, ty))
                            {
                                return Err(invalid());
                            }
                        }
                        let prior_depth = mounted.execution_locals.len();
                        mounted.execution_locals.push(
                            program
                                .source
                                .outputs
                                .iter()
                                .zip(values)
                                .map(|(output, value)| {
                                    (output.coordinate, MountedViewExecutionLocal::derived(value))
                                })
                                .collect(),
                        );
                        let result = self.evaluate_expression_program(
                            &key.handle,
                            definition,
                            mounted,
                            cursor,
                            &program.key,
                        );
                        let item = mounted.execution_locals.pop().ok_or_else(invalid)?;
                        mounted.execution_locals.truncate(prior_depth);
                        let value = result?;
                        let ty = owner
                            .semantic_type_id(program.key.result_type)
                            .ok_or_else(invalid)?;
                        let digest = owner
                            .accepts_value(
                                ty,
                                &value,
                                arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                            )
                            .map_err(|error| {
                                EvaluationFailure::new(
                                    BundleViewDiagnosticCode::InvalidValueProgram,
                                    Some(cursor),
                                    error.to_string(),
                                )
                            })?;
                        let item_key = arcweft_view::ViewRepeatKey::from_checked_digest(
                            program.key.result_type,
                            *digest.as_bytes(),
                        );
                        if !keys.insert(item_key) {
                            return Err(EvaluationFailure::new(
                                BundleViewDiagnosticCode::DuplicateRepeatKey,
                                Some(cursor),
                                "repeat source contains a duplicate key",
                            ));
                        }
                        items.push((item_key, item));
                    }
                    builder
                        .repeat_keys
                        .insert((structural_path.clone(), *site), keys);
                    for (item_key, item) in items {
                        let repeated_path = structural_path
                            .with_segment(BundleViewInstancePathSegment::Repeat {
                                site: *site,
                                key: item_key,
                            })
                            .map_err(|error| {
                                EvaluationFailure::new(
                                    BundleViewDiagnosticCode::RecursionLimitExceeded,
                                    Some(cursor),
                                    error.to_string(),
                                )
                            })?;
                        let prior_depth = mounted.execution_locals.len();
                        mounted.execution_locals.push(item);
                        let result = self.execute_span(
                            key,
                            definition,
                            mounted,
                            &repeated_path,
                            range.start as usize,
                            range.end as usize,
                            depth,
                            builder,
                            descendants,
                        );
                        mounted.execution_locals.truncate(prior_depth);
                        result?;
                    }
                    cursor = range.end as usize;
                }
                ViewProgramInstruction::CallView {
                    site,
                    view,
                    arguments,
                    styles,
                    part,
                    key: authored_key,
                    ..
                } => {
                    builder.retain_node(structural_path, instruction_ordinal(cursor)?, None);
                    let root = builder.is_root_node();
                    let local_styles = builder
                        .style_scopes
                        .retain_node(
                            ViewStyleNodeInput {
                                parts: self.parts,
                                owner: &mounted.owner,
                                path: structural_path,
                                instruction: instruction_ordinal(cursor)?,
                                kind: BundleViewStyleNodeKind::CallView {
                                    view: view.view_id().clone(),
                                    site: *site,
                                },
                                part: part.as_ref(),
                                local: styles,
                                root,
                            },
                            &mut self.style_scope_allocator,
                        )
                        .map_err(|error| EvaluationFailure::style_scope(Some(cursor), error))?;
                    let child_style_scopes = builder
                        .style_scopes
                        .for_nested_view(&local_styles)
                        .map_err(|error| EvaluationFailure::style_scope(Some(cursor), error))?;
                    let child_view = view.view_id().clone();
                    let Some(child_index) = self.catalog.definition_index(&child_view) else {
                        return Err(EvaluationFailure::new(
                            BundleViewDiagnosticCode::MissingDefinition,
                            Some(cursor),
                            format!("nested View definition `{view}` does not exist"),
                        ));
                    };
                    let mut evaluated_arguments = BTreeMap::new();
                    for argument in arguments {
                        let value = self.evaluate_expression_program(
                            &key.handle,
                            definition,
                            mounted,
                            cursor,
                            &argument.value,
                        )?;
                        if evaluated_arguments
                            .insert(argument.ordinal, value)
                            .is_some()
                        {
                            return Err(EvaluationFailure::new(
                                BundleViewDiagnosticCode::InvalidControlFlow,
                                Some(cursor),
                                format!(
                                    "nested View `{view}` repeats argument ordinal {}",
                                    argument.ordinal
                                ),
                            ));
                        }
                    }
                    let child_path = structural_path
                        .with_segment(BundleViewInstancePathSegment::Call {
                            site: *site,
                            authored_key: *authored_key,
                        })
                        .map_err(|error| {
                            EvaluationFailure::new(
                                BundleViewDiagnosticCode::RecursionLimitExceeded,
                                Some(cursor),
                                error.to_string(),
                            )
                        })?;
                    let child_key = ViewOccurrenceKey {
                        handle: key.handle.clone(),
                        path: child_path,
                    };
                    match self.prepare_occurrence(
                        &child_key,
                        child_index,
                        Some(evaluated_arguments),
                    ) {
                        Ok(()) => {
                            self.visited.insert(child_key.clone());
                            let child_output = self.evaluate_occurrence(
                                child_key,
                                child_index,
                                depth + 1,
                                child_style_scopes,
                            );
                            if child_output.is_empty() {
                                return Err(control_flow_failure(
                                    cursor,
                                    "nested View evaluation failed",
                                ));
                            }
                            if let Some(child) = child_output.first() {
                                builder
                                    .paint
                                    .push(BundleViewPaintItem::Mount { mount: child.mount });
                            }
                            descendants.extend(child_output);
                        }
                        Err(error) => {
                            return Err(error);
                        }
                    }
                    cursor += 1;
                }
                ViewProgramInstruction::BeginScope => {
                    mounted.execution_locals.push(BTreeMap::new());
                    cursor += 1;
                }
                ViewProgramInstruction::EndScope => {
                    if mounted.execution_locals.len() <= scope_floor {
                        return Err(EvaluationFailure::new(
                            BundleViewDiagnosticCode::InvalidControlFlow,
                            Some(cursor),
                            "unbalanced local scope",
                        ));
                    }
                    mounted.execution_locals.pop();
                    cursor += 1;
                }
                ViewProgramInstruction::BindLocal {
                    program: binding, ..
                } => {
                    let fields = match &binding.lifetime {
                        arcweft_view::ViewBindingLifetime::Derived => None,
                        arcweft_view::ViewBindingLifetime::Retained { fields } => Some(fields),
                    };
                    let program_runtime = self.program_runtime;
                    let copy_retained = |value: &RuntimeValue, expected| {
                        let ViewProgramRuntimeAuthority::Awbc(program) = program_runtime else {
                            return Err(control_flow_failure(
                                cursor,
                                "retained state has no admitted Core program authority",
                            ));
                        };
                        value
                            .copy_unrestricted_typed_for_program_with_limits(
                                &RuntimeProgramOwner::Awbc(program.program_arc()),
                                expected,
                                arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                            )
                            .map_err(|error| {
                                EvaluationFailure::new(
                                    BundleViewDiagnosticCode::InvalidValueProgram,
                                    Some(cursor),
                                    error.to_string(),
                                )
                            })
                    };
                    let saved = fields.map(|fields| {
                        fields
                            .iter()
                            .map(|field| {
                                mounted
                                    .local_state
                                    .get(&(structural_path.clone(), field.field))
                            })
                            .collect::<Vec<_>>()
                    });
                    let initialized = saved
                        .as_ref()
                        .is_some_and(|values| values.iter().all(|value| value.is_some()));
                    let value = if initialized {
                        RuntimeValue::Tuple(
                            saved
                                .expect("retained values checked")
                                .into_iter()
                                .zip(&binding.outputs)
                                .map(|(value, output)| {
                                    let value = value.expect("all fields initialized");
                                    if value.value_type != output.value_type {
                                        return Err(control_flow_failure(
                                            cursor,
                                            "retained field type changed",
                                        ));
                                    }
                                    copy_retained(&value.value, output.value_type)
                                })
                                .collect::<Result<Vec<_>, _>>()?,
                        )
                    } else {
                        self.evaluate_expression_program(
                            &key.handle,
                            definition,
                            mounted,
                            cursor,
                            &binding.execution,
                        )?
                    };
                    let mut values = match value {
                        RuntimeValue::Unit if binding.outputs.is_empty() => Vec::new(),
                        RuntimeValue::Tuple(values) if values.len() == binding.outputs.len() => {
                            values
                        }
                        _ => {
                            return Err(EvaluationFailure::new(
                                BundleViewDiagnosticCode::InvalidValueProgram,
                                Some(cursor),
                                "binding output does not match its transport contract",
                            ));
                        }
                    };
                    if let Some(fields) = fields {
                        for ((field, output), value) in
                            fields.iter().zip(&binding.outputs).zip(&mut values)
                        {
                            if let Some(saved) = mounted
                                .local_state
                                .get(&(structural_path.clone(), field.field))
                            {
                                if saved.value_type != output.value_type {
                                    return Err(EvaluationFailure::new(
                                        BundleViewDiagnosticCode::InvalidValueProgram,
                                        Some(cursor),
                                        "retained field type changed",
                                    ));
                                }
                                if !initialized {
                                    *value = copy_retained(&saved.value, output.value_type)?;
                                }
                            }
                            if !mounted
                                .local_state
                                .contains_key(&(structural_path.clone(), field.field))
                            {
                                mounted.local_state.insert(
                                    (structural_path.clone(), field.field),
                                    super::BundleViewStateFieldSnapshot {
                                        path: structural_path.clone(),
                                        field: field.field,
                                        value_type: output.value_type,
                                        value: copy_retained(value, output.value_type)?,
                                    },
                                );
                            }
                        }
                    }
                    let scope = mounted.execution_locals.last_mut().ok_or_else(|| {
                        EvaluationFailure::new(
                            BundleViewDiagnosticCode::InvalidControlFlow,
                            Some(cursor),
                            "binding has no lexical scope",
                        )
                    })?;
                    for (index, (output, value)) in binding.outputs.iter().zip(values).enumerate() {
                        let retained =
                            fields.map(|fields| (structural_path.clone(), fields[index].field));
                        if scope
                            .insert(
                                output.coordinate,
                                MountedViewExecutionLocal { value, retained },
                            )
                            .is_some()
                        {
                            return Err(EvaluationFailure::new(
                                BundleViewDiagnosticCode::InvalidControlFlow,
                                Some(cursor),
                                "binding output is declared twice",
                            ));
                        }
                    }
                    cursor += 1;
                }
                ViewProgramInstruction::BindTextInput {
                    value,
                    text,
                    purpose,
                    enter_key,
                    ..
                } => {
                    self.bind_text_input(
                        key, definition, mounted, cursor, *value, text, *purpose, *enter_key,
                        builder,
                    )?;
                    cursor += 1;
                }
                ViewProgramInstruction::ApplyFx {
                    fx,
                    parameter_layout,
                    arguments,
                    key_program,
                    application_ordinal,
                    ..
                } => {
                    let mut evaluated_arguments = Vec::with_capacity(arguments.len());
                    for argument in arguments {
                        let value = match &argument.source {
                            arcweft_bundle::resource_codec::view::ViewFxArgumentSourceRef::Reactive(program) => {
                                let context = self.sample_context(mounted, instruction_ordinal(cursor)?)?;
                                arcweft_presentation::fx::FxDefinitionArgumentValue::Runtime(evaluate_value(
                                    mounted,
                                    *program,
                                    self.inventory,
                                    context,
                                    &mut self.value_budget,
                                    Some(cursor),
                                )?)
                            }
                            arcweft_bundle::resource_codec::view::ViewFxArgumentSourceRef::Closed(value) => value.clone(),
                        };
                        evaluated_arguments.push(BundleViewFxArgument {
                            parameter: argument.parameter,
                            value,
                        });
                    }
                    let reactive_key = match key_program {
                        Some(program) => {
                            let context =
                                self.sample_context(mounted, instruction_ordinal(cursor)?)?;
                            match evaluate_value(
                                mounted,
                                *program,
                                self.inventory,
                                context,
                                &mut self.value_budget,
                                Some(cursor),
                            )? {
                                FxRuntimeValue::I32(value) => Some(value),
                                _ => {
                                    return Err(EvaluationFailure::new(
                                        BundleViewDiagnosticCode::InvalidFxApplication,
                                        Some(cursor),
                                        "Fx application key must return I32",
                                    ));
                                }
                            }
                        }
                        None => None,
                    };
                    let target = builder.fx_target(definition.public_id.as_str());
                    let identity = derive_fx_instance(
                        fx,
                        key,
                        structural_path,
                        instruction_ordinal(cursor)?,
                        *application_ordinal,
                        reactive_key,
                    );
                    let child_path = FxGraphChildPath::try_new(vec![*application_ordinal])
                        .map_err(|error| {
                            EvaluationFailure::new(
                                BundleViewDiagnosticCode::InvalidFxApplication,
                                Some(cursor),
                                error.to_string(),
                            )
                        })?;
                    builder.fx.push(BundleViewFxApplication {
                        identity,
                        parameter_layout: *parameter_layout,
                        target,
                        arguments: evaluated_arguments,
                        child_path,
                    });
                    cursor += 1;
                }
                ViewProgramInstruction::OpenElement {
                    element,
                    target: declaration_target,
                    styles,
                    part,
                    ..
                } => {
                    let target = declaration_target.as_deref().map(|target| {
                        if element.is_text_input() {
                            structural_path.qualify_target(target)
                        } else {
                            structural_path.qualify_repeated_target(target)
                        }
                    });
                    let instruction = instruction_ordinal(cursor)?;
                    builder.retain_node(structural_path, instruction, target.as_deref());
                    let root = builder.is_root_node();
                    let mut local_styles = builder
                        .style_scopes
                        .retain_node(
                            ViewStyleNodeInput {
                                parts: self.parts,
                                owner: &mounted.owner,
                                path: structural_path,
                                instruction,
                                kind: BundleViewStyleNodeKind::Element {
                                    element: *element,
                                    target: target.clone(),
                                },
                                part: part.as_ref(),
                                local: styles,
                                root,
                            },
                            &mut self.style_scope_allocator,
                        )
                        .map_err(|error| EvaluationFailure::style_scope(Some(cursor), error))?;
                    builder.style_scopes.enter_element(&mut local_styles);
                    if let Some(target) = &target {
                        builder.retain_target(target);
                    }
                    if element.paints_surface() {
                        builder.paint.push(BundleViewPaintItem::Surface {
                            node: BundleViewStyleNodeId {
                                path: structural_path.clone(),
                                instruction,
                            },
                        });
                    }
                    if element.is_action_control()
                        && let (Some(declaration), Some(target)) = (declaration_target, &target)
                    {
                        let button = self
                            .program
                            .action_buttons
                            .iter()
                            .find(|button| {
                                button.public_id == *declaration
                                    && button.view.as_deref() == Some(definition.public_id.as_str())
                            })
                            .ok_or_else(|| {
                                EvaluationFailure::new(
                                    BundleViewDiagnosticCode::InvalidControlFlow,
                                    Some(cursor),
                                    "action control has no exact resource owner",
                                )
                            })?;
                        let mut label = None;
                        let mut enabled = None;
                        for input in button.inputs.iter() {
                            match input {
                                arcweft_bundle::resource_codec::view::ViewActionButtonInput::Label { text_source } => {
                                    let text = self.resolve_text(&key.handle, definition, mounted, text_source, cursor)?;
                                    let super::BundleViewTextValue::Plain { value } = text else { return Err(EvaluationFailure::new(BundleViewDiagnosticCode::UnsupportedTextValue, Some(cursor), "button label is not plain String text")); };
                                    label = Some(value);
                                }
                                arcweft_bundle::resource_codec::view::ViewActionButtonInput::Enabled { value } => {
                                    enabled = Some(match value {
                                        arcweft_view::ViewExpressionValue::Constant { value } => *value,
                                        arcweft_view::ViewExpressionValue::Program { program } => {
                                            let RuntimeValue::Bool(value) = self.evaluate_expression_program(&key.handle, definition, mounted, cursor, program)? else { return Err(EvaluationFailure::new(BundleViewDiagnosticCode::InputType, Some(cursor), "button enabled expression is not bool")); };
                                            value
                                        }
                                    });
                                }
                            }
                        }
                        let (Some(label), Some(enabled)) = (label, enabled) else {
                            return Err(EvaluationFailure::new(
                                BundleViewDiagnosticCode::InvalidControlFlow,
                                Some(cursor),
                                "button input inventory is incomplete",
                            ));
                        };
                        let button = button.runtime_value(label, enabled);
                        let node = builder
                            .last_node
                            .as_mut()
                            .expect("action control was retained");
                        node.button = Some(builder.action_buttons.len());
                        builder
                            .action_buttons
                            .push(BundleViewActionButtonOutput::new(
                                node.id.clone(),
                                button,
                                target,
                            ));
                    }
                    builder.element_targets.push(target);
                    cursor += 1;
                }
                ViewProgramInstruction::OpenScroll {
                    target,
                    policy,
                    styles,
                    part,
                    ..
                } => {
                    let local_target = structural_path.qualify_target(target);
                    let target = mount_scoped_interaction_target(builder.mount, &local_target)
                        .map_err(|error| {
                            EvaluationFailure::new(
                                BundleViewDiagnosticCode::InvalidControlFlow,
                                Some(cursor),
                                error.to_string(),
                            )
                        })?;
                    let instruction = instruction_ordinal(cursor)?;
                    builder.retain_node(structural_path, instruction, Some(&local_target));
                    let root = builder.is_root_node();
                    let mut local_styles = builder
                        .style_scopes
                        .retain_node(
                            ViewStyleNodeInput {
                                parts: self.parts,
                                owner: &mounted.owner,
                                path: structural_path,
                                instruction,
                                kind: BundleViewStyleNodeKind::Scroll {
                                    target,
                                    policy: *policy,
                                },
                                part: part.as_ref(),
                                local: styles,
                                root,
                            },
                            &mut self.style_scope_allocator,
                        )
                        .map_err(|error| EvaluationFailure::style_scope(Some(cursor), error))?;
                    builder.style_scopes.enter_element(&mut local_styles);
                    builder.retain_target(&local_target);
                    builder.element_targets.push(Some(local_target));
                    cursor += 1;
                }
                ViewProgramInstruction::CloseElement => {
                    if builder.element_targets.pop().is_none() {
                        return Err(EvaluationFailure::new(
                            BundleViewDiagnosticCode::InvalidControlFlow,
                            Some(cursor),
                            "CloseElement has no matching OpenElement",
                        ));
                    }
                    builder
                        .style_scopes
                        .leave_element()
                        .map_err(|error| EvaluationFailure::style_scope(Some(cursor), error))?;
                    cursor += 1;
                }
                ViewProgramInstruction::EmitText {
                    text_source,
                    text_block,
                    styles,
                    part,
                    ..
                } => {
                    let instruction = instruction_ordinal(cursor)?;
                    let node = BundleViewStyleNodeId {
                        path: structural_path.clone(),
                        instruction,
                    };
                    let origin =
                        self.retain_text_block(node, definition, text_source, text_block)?;
                    let BundleViewTextOrigin::Block { target, .. } = &origin else {
                        unreachable!("EmitText only retains blocks");
                    };
                    builder.retain_node(structural_path, instruction, None);
                    let root = builder.is_root_node();
                    let value =
                        self.resolve_text(&key.handle, definition, mounted, text_source, cursor)?;
                    let output =
                        BundleViewTextOutputIndex::new(instruction_ordinal(builder.text.len())?);
                    let kind = match value.style_target_kind() {
                        arcweft_view::ViewStyleTargetKind::Text => {
                            BundleViewStyleNodeKind::Text { output }
                        }
                        arcweft_view::ViewStyleTargetKind::RichText => {
                            BundleViewStyleNodeKind::RichText { output }
                        }
                        _ => {
                            return Err(EvaluationFailure::new(
                                BundleViewDiagnosticCode::UnsupportedTextValue,
                                Some(cursor),
                                "resolved text has a non-text Style target",
                            ));
                        }
                    };
                    let _local_styles = builder
                        .style_scopes
                        .retain_node(
                            ViewStyleNodeInput {
                                parts: self.parts,
                                owner: &mounted.owner,
                                path: structural_path,
                                instruction,
                                kind,
                                part: part.as_ref(),
                                local: styles,
                                root,
                            },
                            &mut self.style_scope_allocator,
                        )
                        .map_err(|error| EvaluationFailure::style_scope(Some(cursor), error))?;
                    builder.retain_target(&target.public_id);
                    builder.paint.push(BundleViewPaintItem::Text { output });
                    builder
                        .text
                        .push(self.retain_text_output(text_source, origin, value));
                    cursor += 1;
                }
                ViewProgramInstruction::EmitImage {
                    image,
                    target,
                    styles,
                    part,
                    ..
                } => {
                    builder.retain_node(
                        structural_path,
                        instruction_ordinal(cursor)?,
                        target.as_deref(),
                    );
                    let root = builder.is_root_node();
                    let _local_styles = builder
                        .style_scopes
                        .retain_node(
                            ViewStyleNodeInput {
                                parts: self.parts,
                                owner: &mounted.owner,
                                path: structural_path,
                                instruction: instruction_ordinal(cursor)?,
                                kind: BundleViewStyleNodeKind::Image {
                                    image: image.clone(),
                                    target: target.clone(),
                                },
                                part: part.as_ref(),
                                local: styles,
                                root,
                            },
                            &mut self.style_scope_allocator,
                        )
                        .map_err(|error| EvaluationFailure::style_scope(Some(cursor), error))?;
                    if let Some(target) = target {
                        builder.images.insert(target.clone());
                        builder.retain_target(target);
                        builder.paint.push(BundleViewPaintItem::Image {
                            target: target.clone(),
                        });
                    }
                    cursor += 1;
                }
                ViewProgramInstruction::AttachSemantic {
                    target,
                    label_text_source,
                    ..
                } => {
                    let target = structural_path.qualify_repeated_target(target);
                    builder.retain_target(&target);
                    builder.attach_semantic_target(&target);
                    if let Some(source) = label_text_source {
                        let value =
                            self.resolve_text(&key.handle, definition, mounted, source, cursor)?;
                        let instruction = BundleViewStyleNodeId {
                            path: structural_path.clone(),
                            instruction: instruction_ordinal(cursor)?,
                        };
                        builder.text.push(self.retain_text_output(
                            source,
                            BundleViewTextOrigin::SemanticLabel { instruction },
                            value,
                        ));
                    }
                    cursor += 1;
                }
                ViewProgramInstruction::EmitCustom {
                    element,
                    styles,
                    part,
                    ..
                } => {
                    builder.retain_node(structural_path, instruction_ordinal(cursor)?, None);
                    let root = builder.is_root_node();
                    let _local_styles = builder
                        .style_scopes
                        .retain_node(
                            ViewStyleNodeInput {
                                parts: self.parts,
                                owner: &mounted.owner,
                                path: structural_path,
                                instruction: instruction_ordinal(cursor)?,
                                kind: BundleViewStyleNodeKind::Custom {
                                    element: element.clone(),
                                },
                                part: part.as_ref(),
                                local: styles,
                                root,
                            },
                            &mut self.style_scope_allocator,
                        )
                        .map_err(|error| EvaluationFailure::style_scope(Some(cursor), error))?;
                    builder.last_target = Some(element.clone());
                    cursor += 1;
                }
                ViewProgramInstruction::BindHandler { event, handler, .. } => {
                    self.seal_handler(key, definition, mounted, builder, cursor, *event, *handler)?;
                    cursor += 1;
                }
            }
        }
        if mounted.execution_locals.len() != scope_floor {
            return Err(control_flow_failure(
                end,
                "unbalanced local scope at region exit",
            ));
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the handler seal joins one instruction, definition schema, capture snapshot, AWBC binding, and result token atomically"
    )]
    fn seal_handler(
        &mut self,
        key: &ViewOccurrenceKey,
        definition: &ViewDefinitionResource,
        mounted: &mut MountedView,
        builder: &mut MountRenderBuilder,
        instruction: usize,
        event: EventKind,
        program_id: ViewHandlerProgramId,
    ) -> Result<(), EvaluationFailure> {
        let failure = |message: String| {
            EvaluationFailure::new(
                BundleViewDiagnosticCode::InvalidHandler,
                Some(instruction),
                message,
            )
        };
        let accepted = self
            .catalog
            .program_runtime(program_id)
            .ok_or_else(|| failure(format!("unknown View handler program {program_id}")))?;
        if accepted.program() != program_id {
            return Err(failure(
                "accepted View handler identity is stale".to_owned(),
            ));
        }
        let awbc = match self.program_runtime {
            ViewProgramRuntimeAuthority::Awbc(program) => program,
            ViewProgramRuntimeAuthority::CoreProgramFree => {
                return Err(failure(
                    "View handler has no accepted AWBC runtime authority".to_owned(),
                ));
            }
        };
        let binding = awbc
            .pure_program_binding(program_id)
            .ok_or_else(|| failure("View handler pure-program binding is stale".to_owned()))?;
        if binding.function != accepted.function()
            || binding.input_types.len() != accepted.captures().len()
            || binding
                .input_types
                .iter()
                .zip(accepted.captures())
                .any(|(expected, capture)| *expected != capture.value_type())
            || binding.result_type != accepted.result().value_type()
        {
            return Err(failure(
                "View handler runtime ABI differs from the accepted catalog".to_owned(),
            ));
        }

        let program_owner = RuntimeProgramOwner::Awbc(awbc.program_arc());
        let mut admission = arcweft_core::value::RuntimeRetainedValueAdmission::for_program(
            program_owner.clone(),
            arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
        );
        let mut candidates = Vec::with_capacity(accepted.captures().len());
        for capture in accepted.captures() {
            let value = self.resolve_execution_input(
                &key.handle,
                definition,
                mounted,
                instruction,
                *capture,
                BundleViewDiagnosticCode::InvalidHandler,
            )?;
            Self::admit_execution_input(definition, *capture, &value, &mut admission)
                .map_err(|error| failure(error.to_string()))?;
            candidates.push(value);
        }
        let mut capture_snapshots = Vec::with_capacity(accepted.captures().len());
        for (capture, value) in accepted.captures().iter().zip(candidates) {
            let retained = match capture.source {
                arcweft_view::ViewExecutionInputSource::Parameter(_) => None,
                arcweft_view::ViewExecutionInputSource::Local(coordinate) => mounted
                    .execution_locals
                    .iter()
                    .rev()
                    .find_map(|scope| scope.get(&coordinate))
                    .and_then(|local| local.retained.clone()),
            };
            capture_snapshots.push(MountedViewHandlerInput {
                snapshot: AwbcRuntimeValueSnapshot::from_runtime_value_for_program(
                    &value,
                    &program_owner,
                )
                .map_err(|error| failure(error.to_string()))?,
                retained,
            });
        }
        let RetainedNode {
            id:
                BundleViewStyleNodeId {
                    path,
                    instruction: target_instruction,
                },
            target: authored_target,
            button,
        } = builder
            .last_node
            .clone()
            .ok_or_else(|| failure("View handler has no retained node target".to_owned()))?;
        if event == EventKind::Activate
            && let Some(button) = button
            && !builder.action_buttons[button].value.enabled
        {
            return Ok(());
        }
        let authored_target = authored_target.ok_or_else(|| {
            failure("View handler target node has no authored interaction target".to_owned())
        })?;
        let target = mount_scoped_interaction_target(builder.mount, &authored_target)
            .map_err(|error| failure(format!("View handler target is not canonical: {error}")))?;
        let seal_key = MountedViewHandlerKey {
            path: path.clone(),
            instruction: target_instruction,
            event,
            program: program_id,
        };
        let revision = match mounted.handler_seals.get(&seal_key) {
            Some(seal)
                if seal.captures.as_ref() == capture_snapshots.as_slice()
                    && &seal.format_context == self.format_context =>
            {
                seal.revision
            }
            _ => {
                let revision = mounted.next_handler_seal_revision;
                mounted.next_handler_seal_revision = revision
                    .checked_add(1)
                    .ok_or_else(|| failure("View handler seal revision is exhausted".to_owned()))?;
                let publication = match accepted.result().role() {
                    arcweft_view::ViewHandlerResultRole::DialogueAction => {
                        let program_owner = RuntimeProgramOwner::Awbc(awbc.program_arc());
                        let arguments = capture_snapshots
                            .iter()
                            .map(|input| {
                                input
                                    .snapshot
                                    .copy_unrestricted_runtime_value_for_program_with_limits(
                                        &program_owner,
                                        arcweft_core::entry::RuntimeSchemaLimits::engine_default(),
                                    )
                            })
                            .collect::<Result<Vec<_>, _>>()
                            .map_err(|error| failure(error.to_string()))?;
                        let value = RuntimeProgramExecutionContext::awbc(
                            awbc.clone(),
                            self.format_context.clone(),
                        )
                        .evaluate_pure_program(program_id, &arguments, self.pure_backend)
                        .map_err(|error| failure(error.to_string()))?;
                        MountedViewHandlerPublication::DialogueAction(
                            RuntimeDialogueActionToken::try_from_runtime_value(value)
                                .map_err(|error| failure(error.to_string()))?,
                        )
                    }
                    arcweft_view::ViewHandlerResultRole::StateTransition { writes, .. } => {
                        if writes.iter().any(|write| {
                            capture_snapshots.get(write.input()).is_none_or(|input| {
                                input
                                    .retained
                                    .as_ref()
                                    .is_none_or(|(_, field)| *field != write.field())
                            })
                        }) {
                            return Err(failure(
                                "View state write is outside its retained capture owner".to_owned(),
                            ));
                        }
                        MountedViewHandlerPublication::StateTransition
                    }
                };
                mounted.handler_seals.insert(
                    seal_key.clone(),
                    MountedViewHandlerSeal {
                        format_context: self.format_context.clone(),
                        captures: capture_snapshots.into_boxed_slice(),
                        publication,
                        revision,
                    },
                );
                revision
            }
        };
        let route_id = derive_handler_route_id(builder.mount, &seal_key, &target, revision);
        builder.handler_seals.insert(seal_key.clone());
        let route = BundleViewEventBinding {
            route: route_id,
            target: target.clone(),
            mount: builder.mount,
            path,
            instruction: target_instruction,
            event,
            program: program_id,
        };
        if builder
            .event_tokens
            .insert(
                route_id,
                PublishedViewEventToken {
                    event,
                    target,
                    owner: key.clone(),
                    seal: seal_key,
                    revision,
                },
            )
            .is_some()
        {
            return Err(failure(
                "View node repeats an event handler route".to_owned(),
            ));
        }
        builder.events.push(route);
        Ok(())
    }

    fn sample_context(
        &self,
        mounted: &MountedView,
        ordinal: u32,
    ) -> Result<FxSampleContext, EvaluationFailure> {
        FxSampleContext::from_logical_times(
            self.logical_time,
            mounted.activation_logical_time,
            ordinal,
            mounted.deterministic_seed,
            self.reduce_motion,
        )
        .map_err(|error| {
            EvaluationFailure::new(
                BundleViewDiagnosticCode::InvalidValueProgram,
                None,
                error.to_string(),
            )
        })
    }

    fn charge_instruction(&mut self, instruction: usize) -> Result<(), EvaluationFailure> {
        if self.instruction_budget == 0 {
            Err(EvaluationFailure::new(
                BundleViewDiagnosticCode::EvaluationBudgetExceeded,
                Some(instruction),
                format!("View frame exceeded its {VIEW_FRAME_OPERATION_BUDGET} instruction budget"),
            ))
        } else {
            self.instruction_budget -= 1;
            Ok(())
        }
    }

    fn definition(&self, index: ViewDefinitionIndex) -> &ViewDefinitionResource {
        self.catalog.execution_definition(index)
    }

    fn record_failure(
        &mut self,
        key: &ViewOccurrenceKey,
        view: &ViewId,
        mount: Option<arcweft_view::ViewMountId>,
        failure: EvaluationFailure,
    ) {
        self.diagnostics.push(BundleViewDiagnostic {
            code: failure.code,
            handle: Some(key.handle.clone()),
            mount,
            view: Some(view.as_str().to_owned()),
            instruction: failure.instruction,
            cause: failure.cause,
            message: failure.message,
        });
    }
}

fn evaluate_value(
    mounted: &mut MountedView,
    program_id: ViewValueProgramId,
    inventory: &ViewValueProgramInventory,
    context: FxSampleContext,
    budget: &mut FxEvaluationBudget,
    instruction: Option<usize>,
) -> Result<FxRuntimeValue, EvaluationFailure> {
    let program = inventory.get(program_id).ok_or_else(|| {
        EvaluationFailure::new(
            BundleViewDiagnosticCode::InvalidValueProgram,
            instruction,
            format!("unknown View value program {program_id:?}"),
        )
    })?;
    if let Some(slot) = program
        .parameter_dependencies()
        .iter()
        .find(|slot| !mounted.initialized_parameters.contains(slot))
    {
        return Err(EvaluationFailure::new(
            BundleViewDiagnosticCode::MissingInput,
            instruction,
            format!("parameter slot {slot} is not initialized"),
        ));
    }
    if let Some(slot) = program
        .state_dependencies()
        .iter()
        .find(|slot| !mounted.initialized_state.contains(slot))
    {
        return Err(EvaluationFailure::new(
            BundleViewDiagnosticCode::MissingInput,
            instruction,
            format!("state slot {slot} is not initialized"),
        ));
    }
    mounted
        .state
        .evaluate(program_id, inventory, context, budget)
        .map(arcweft_view::ViewValueEvaluation::value)
        .map_err(|error| EvaluationFailure::value(instruction, &error))
}
