//! Immutable accepted View-program authority derived from complete-product typestate.

use std::collections::BTreeMap;

use arcweft_bundle::resource_codec::view::{
    ValidatedViewProduct, ValidatedViewProgramResource, ViewDefinitionResource,
    ViewProgramInstruction, ViewProgramResource,
};
use arcweft_bundle::resource_codec::{SectionCodecError, SourceSetRevision};
use arcweft_core::awbc::schema::{AwbcFunctionId, AwbcProgram};
use arcweft_id::PublicId;
use arcweft_id::view::ViewId;
use arcweft_view::{
    AcceptedViewProgramRevision, BindEvent, BindHandler, CustomElementId, HandlerId, ImageId,
    SemanticSpecId, TextSourceId, ViewBranch, ViewCall, ViewCallArgument, ViewCustomSpec,
    ViewElementSpec, ViewEvaluationSiteId, ViewExecutionInput, ViewFxApplicationInstruction,
    ViewFxArgumentSource, ViewFxCallArgument, ViewHandlerProgramId, ViewHandlerResult,
    ViewImageSpec, ViewInstruction, ViewPartId, ViewPartStaticReachability, ViewProgram,
    ViewProgramBuildError, ViewProgramBuilder, ViewProgramId, ViewRepeat, ViewSemanticSpec,
    ViewStableKey, ViewTextSpec, ViewValueInventoryError, ViewValueProgramInventory,
};
use thiserror::Error;

use super::part::ViewPartRuntimeCatalog;

mod fingerprint;
use fingerprint::ViewDefinitionFingerprints;

/// Dense definition position private to one immutable accepted catalog.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ViewDefinitionIndex(u32);

#[derive(Clone, Debug)]
pub(super) struct RuntimeViewDefinition {
    pub(super) view: ViewId,
    pub(super) semantic: ViewProgram,
    fingerprints: ViewDefinitionFingerprints,
    execution: ViewDefinitionResource,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct ViewCatalogSemanticDiff {
    pub(super) owners: std::collections::BTreeSet<ViewId>,
    pub(super) export_owners: std::collections::BTreeSet<ViewId>,
    pub(super) direct_callers: std::collections::BTreeSet<ViewId>,
}

/// Canonically ordered typed View definitions accepted by the runtime.
#[derive(Clone, Debug)]
pub struct ViewProgramCatalog {
    program: ValidatedViewProgramResource,
    definitions: Vec<RuntimeViewDefinition>,
    by_view: BTreeMap<ViewId, ViewDefinitionIndex>,
    parts: ViewPartRuntimeCatalog,
    handlers: BTreeMap<ViewHandlerProgramId, AcceptedViewHandlerRuntime>,
}

/// Runtime-private execution evidence derived from the bundle/AWBC cross-join.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct AcceptedViewHandlerRuntime {
    program: ViewHandlerProgramId,
    function: AwbcFunctionId,
    captures: Box<[ViewExecutionInput]>,
    result: ViewHandlerResult,
}

/// Failure to adapt an already validated product into the immutable runtime catalog.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum ViewProgramCatalogError {
    #[error("View definition count cannot be represented by the private catalog index")]
    DefinitionIndexOverflow,
    #[error("View program repeats public definition {0}")]
    DuplicateDefinition(ViewId),
    #[error("View definition {view} has an invalid instruction span")]
    InvalidDefinitionSpan { view: ViewId },
    #[error("View semantic target `{target}` is not a valid public identity")]
    InvalidSemanticTarget { target: String },
    #[error("View instruction table index cannot be represented")]
    InstructionIndexOverflow,
    #[error("View semantic fingerprint transcript could not be encoded")]
    FingerprintEncoding,
    #[error(transparent)]
    ValueInventory(#[from] ViewValueInventoryError),
    #[error(transparent)]
    Program(#[from] ViewProgramBuildError),
    #[error("View expression programs require an exact validated AWBC program")]
    MissingProgramRuntime,
    #[error(transparent)]
    HandlerRuntime(#[from] SectionCodecError),
}

impl ViewDefinitionIndex {
    fn try_from_index(index: usize) -> Result<Self, ViewProgramCatalogError> {
        u32::try_from(index)
            .map(Self)
            .map_err(|_| ViewProgramCatalogError::DefinitionIndexOverflow)
    }

    pub(crate) fn index(self) -> usize {
        usize::try_from(self.0).expect("u32 View definition indexes fit the target usize")
    }
}

impl ViewProgramCatalog {
    pub(crate) fn try_from_validated(
        product: &ValidatedViewProduct,
        text: Option<&arcweft_bundle::resource_codec::ViewTextResource>,
    ) -> Result<Option<Self>, ViewProgramCatalogError> {
        if text.is_some_and(|text| text.requires_program_runtime())
            || product
                .program()
                .is_some_and(|program| program.resource().requires_program_runtime())
        {
            return Err(ViewProgramCatalogError::MissingProgramRuntime);
        }
        Self::build(product, BTreeMap::new())
    }

    pub(crate) fn try_from_validated_with_awbc(
        product: &ValidatedViewProduct,
        awbc: &AwbcProgram,
        text: Option<&arcweft_bundle::resource_codec::ViewTextResource>,
    ) -> Result<Option<Self>, ViewProgramCatalogError> {
        if product.program().is_none() && text.is_some_and(|text| text.requires_program_runtime()) {
            return Err(SectionCodecError::NonCanonicalTable("view_expression_text_owner").into());
        }
        let handlers = match product.program() {
            Some(program) => {
                program.resource().validate_awbc_programs(awbc, text)?;
                program
                    .resource()
                    .handlers
                    .iter()
                    .map(|handler| {
                        let binding = awbc
                            .pure_program_binding(handler.program)
                            .expect("validated View/AWBC cross-join retains every handler binding");
                        (
                            handler.program,
                            AcceptedViewHandlerRuntime {
                                program: handler.program,
                                function: binding.function,
                                captures: handler.captures.clone().into_boxed_slice(),
                                result: handler.result.clone(),
                            },
                        )
                    })
                    .collect()
            }
            None => BTreeMap::new(),
        };
        Self::build(product, handlers)
    }

    fn build(
        product: &ValidatedViewProduct,
        handlers: BTreeMap<ViewHandlerProgramId, AcceptedViewHandlerRuntime>,
    ) -> Result<Option<Self>, ViewProgramCatalogError> {
        let Some(validated) = product.program() else {
            return Ok(None);
        };
        let resource = validated.resource();
        let inventory = ViewValueProgramInventory::from_programs(resource.value_programs.clone())?;
        let mut candidates = resource.definitions.clone();
        candidates.sort_by_key(|definition| definition.public_id.view_id().clone());

        let mut definitions = Vec::with_capacity(candidates.len());
        let mut by_view = BTreeMap::new();
        for definition in candidates {
            let view = definition.public_id.view_id().clone();
            let index = ViewDefinitionIndex::try_from_index(definitions.len())?;
            if by_view.insert(view.clone(), index).is_some() {
                return Err(ViewProgramCatalogError::DuplicateDefinition(view));
            }
            let semantic = build_definition(
                resource,
                &definition,
                validated.program_id().clone(),
                &view,
                inventory.clone(),
            )?;
            let fingerprints = ViewDefinitionFingerprints::try_new(resource, &definition, &view)?;
            definitions.push(RuntimeViewDefinition {
                view,
                semantic,
                fingerprints,
                execution: definition,
            });
        }
        let parts = ViewPartRuntimeCatalog::from_programs(&definitions);
        Ok(Some(Self {
            program: validated.clone(),
            definitions,
            by_view,
            parts,
            handlers,
        }))
    }

    pub const fn program_id(&self) -> &ViewProgramId {
        self.program.program_id()
    }

    pub const fn revision(&self) -> AcceptedViewProgramRevision {
        self.program.accepted_revision()
    }

    pub const fn source_revision(&self) -> SourceSetRevision {
        self.program.source_set_revision()
    }

    pub fn definition(&self, view: &ViewId) -> Option<&ViewProgram> {
        self.definition_index(view)
            .map(|index| &self.definitions[index.index()].semantic)
    }

    pub fn definitions(&self) -> impl ExactSizeIterator<Item = (&ViewId, &ViewProgram)> {
        self.definitions
            .iter()
            .map(|definition| (&definition.view, &definition.semantic))
    }

    pub(crate) fn definition_index(&self, view: &ViewId) -> Option<ViewDefinitionIndex> {
        self.by_view.get(view).copied()
    }

    pub(crate) fn accepts_dialogue_input(&self, view: &ViewId) -> bool {
        self.definition_index(view)
            .is_some_and(|index| self.execution_definition(index).accepts_dialogue_input())
    }

    pub(crate) fn execution_definition(
        &self,
        index: ViewDefinitionIndex,
    ) -> &ViewDefinitionResource {
        &self.definitions[index.index()].execution
    }

    pub(crate) fn resource(&self) -> &ViewProgramResource {
        self.program.resource()
    }

    fn retained_instruction(
        &self,
        body: arcweft_bundle::resource_codec::view::ViewInstructionSpan,
        enclosing_repeat: Option<ViewEvaluationSiteId>,
        site: ViewEvaluationSiteId,
    ) -> Option<(u32, &ViewProgramInstruction)> {
        let index = self
            .program
            .retained_instruction_index(site, enclosing_repeat)?;
        if index < body.start_instruction || index >= body.end_instruction {
            return None;
        }
        Some((index, self.resource().instructions.get(index as usize)?))
    }

    pub(super) fn resolve_occurrence(
        &self,
        root: &ViewId,
        path: &super::BundleViewInstancePath,
    ) -> Option<&ViewDefinitionResource> {
        use super::BundleViewInstancePathSegment;
        use arcweft_bundle::resource_codec::view::ViewInstructionSpan;

        if matches!(
            path.segments().last(),
            Some(BundleViewInstancePathSegment::Repeat { .. })
        ) {
            return None;
        }
        let mut definition = self.execution_definition(self.definition_index(root)?);
        let mut body = definition.body;
        let mut enclosing_repeat = None;
        for segment in path.segments() {
            let (index, instruction) =
                self.retained_instruction(body, enclosing_repeat, segment.evaluation_site())?;
            match (segment, instruction) {
                (
                    BundleViewInstancePathSegment::Repeat { site, key },
                    ViewProgramInstruction::RepeatKeyed { program, .. },
                ) if key.value_type() == program.key.result_type => {
                    let range = program.body_range(index, body.end_instruction)?;
                    body = ViewInstructionSpan::new(range.start, range.end);
                    enclosing_repeat = Some(*site);
                }
                (
                    BundleViewInstancePathSegment::Call { authored_key, .. },
                    ViewProgramInstruction::CallView { view, key, .. },
                ) if authored_key == key => {
                    definition = self.execution_definition(self.definition_index(view.view_id())?);
                    body = definition.body;
                    enclosing_repeat = None;
                }
                _ => return None,
            }
        }
        Some(definition)
    }

    pub(super) fn state_field_type(
        &self,
        definition: &ViewDefinitionResource,
        mount_path: &super::BundleViewInstancePath,
        path: &super::BundleViewInstancePath,
        field: arcweft_view::ViewStateFieldId,
    ) -> Option<arcweft_id::RuntimeSemanticTypeId> {
        if path.segments().len() > super::MAX_VIEW_INSTANCE_PATH_DEPTH {
            return None;
        }
        let relative = path.segments().strip_prefix(mount_path.segments())?;
        let mut span = definition.body;
        let mut enclosing_repeat = None;
        for segment in relative {
            let super::BundleViewInstancePathSegment::Repeat { site, key } = segment else {
                return None;
            };
            let (instruction, ViewProgramInstruction::RepeatKeyed { program, .. }) =
                self.retained_instruction(span, enclosing_repeat, *site)?
            else {
                return None;
            };
            if key.value_type() != program.key.result_type {
                return None;
            }
            let range = program.body_range(instruction, span.end_instruction)?;
            span = arcweft_bundle::resource_codec::view::ViewInstructionSpan::new(
                range.start,
                range.end,
            );
            enclosing_repeat = Some(*site);
        }
        let mut cursor = span.start_instruction;
        while cursor < span.end_instruction {
            match self.resource().instructions.get(cursor as usize)? {
                ViewProgramInstruction::RepeatKeyed { program, .. } => {
                    cursor = program.body_range(cursor, span.end_instruction)?.end;
                    continue;
                }
                ViewProgramInstruction::BindLocal { program, .. } => {
                    if let arcweft_view::ViewBindingLifetime::Retained { fields } =
                        &program.lifetime
                    {
                        if let Some(value_type) =
                            fields
                                .iter()
                                .zip(&program.outputs)
                                .find_map(|(declaration, output)| {
                                    (declaration.field == field).then_some(output.value_type)
                                })
                        {
                            return Some(value_type);
                        }
                    }
                }
                _ => {}
            }
            cursor += 1;
        }
        None
    }

    pub(crate) const fn parts(&self) -> &ViewPartRuntimeCatalog {
        &self.parts
    }

    pub(super) fn program_runtime(
        &self,
        program: ViewHandlerProgramId,
    ) -> Option<&AcceptedViewHandlerRuntime> {
        self.handlers.get(&program)
    }

    pub(crate) fn view_ids(&self) -> impl Iterator<Item = &ViewId> {
        self.by_view.keys()
    }

    pub(super) fn runtime_definition(&self, view: &ViewId) -> Option<&RuntimeViewDefinition> {
        self.definition_index(view)
            .map(|index| &self.definitions[index.index()])
    }

    pub(super) fn semantic_diff(&self, candidate: &Self) -> ViewCatalogSemanticDiff {
        let views = self
            .view_ids()
            .chain(candidate.view_ids())
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        let mut diff = ViewCatalogSemanticDiff::default();
        for view in views {
            match (
                self.runtime_definition(&view),
                candidate.runtime_definition(&view),
            ) {
                (Some(previous), Some(next)) => {
                    if previous.fingerprints.local_changed(&next.fingerprints) {
                        diff.owners.insert(view.clone());
                    }
                    if previous.fingerprints.exports_changed(&next.fingerprints) {
                        diff.owners.insert(view.clone());
                        diff.export_owners.insert(view);
                    }
                }
                (Some(_), None) | (None, Some(_)) => {
                    diff.owners.insert(view.clone());
                    diff.export_owners.insert(view);
                }
                (None, None) => unreachable!("the union contains only catalog owners"),
            }
        }
        for catalog in [self, candidate] {
            for definition in &catalog.definitions {
                if definition
                    .fingerprints
                    .direct_calls()
                    .iter()
                    .any(|target| diff.export_owners.contains(target))
                {
                    diff.direct_callers.insert(definition.view.clone());
                }
            }
        }
        if diff.owners.is_empty() && self.revision() != candidate.revision() {
            diff.owners
                .extend(self.view_ids().chain(candidate.view_ids()).cloned());
        }
        diff
    }
}

impl AcceptedViewHandlerRuntime {
    pub(super) const fn program(&self) -> ViewHandlerProgramId {
        self.program
    }

    pub(super) const fn function(&self) -> AwbcFunctionId {
        self.function
    }

    pub(super) const fn captures(&self) -> &[ViewExecutionInput] {
        &self.captures
    }

    pub(super) const fn result(&self) -> &ViewHandlerResult {
        &self.result
    }
}

fn build_definition(
    resource: &ViewProgramResource,
    definition: &ViewDefinitionResource,
    program_id: ViewProgramId,
    view: &ViewId,
    inventory: ViewValueProgramInventory,
) -> Result<ViewProgram, ViewProgramCatalogError> {
    let start = usize::try_from(definition.body.start_instruction)
        .map_err(|_| ViewProgramCatalogError::InvalidDefinitionSpan { view: view.clone() })?;
    let end = usize::try_from(definition.body.end_instruction)
        .map_err(|_| ViewProgramCatalogError::InvalidDefinitionSpan { view: view.clone() })?;
    let body = resource
        .instructions
        .get(start..end)
        .ok_or_else(|| ViewProgramCatalogError::InvalidDefinitionSpan { view: view.clone() })?;

    let text_ids = canonical_ids(body.iter().filter_map(|instruction| match instruction {
        ViewProgramInstruction::EmitText { text_source, .. } => Some(text_source.as_str()),
        ViewProgramInstruction::AttachSemantic {
            label_text_source: Some(label),
            ..
        } => Some(label.as_str()),
        _ => None,
    }))?;
    let image_ids = canonical_ids(body.iter().filter_map(|instruction| match instruction {
        ViewProgramInstruction::EmitImage { image, .. } => Some(image.as_str()),
        _ => None,
    }))?;
    let custom_ids = canonical_ids(body.iter().filter_map(|instruction| match instruction {
        ViewProgramInstruction::EmitCustom { element, .. } => Some(element.as_str()),
        _ => None,
    }))?;
    let semantic_ids = canonical_ids(body.iter().filter_map(|instruction| match instruction {
        ViewProgramInstruction::AttachSemantic { target, .. } => Some(target.as_str()),
        _ => None,
    }))?;
    let handler_ids = body
        .iter()
        .filter_map(|instruction| match instruction {
            ViewProgramInstruction::BindHandler { handler, .. } => Some(*handler),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .enumerate()
        .map(|(index, program)| {
            u32::try_from(index)
                .map(|index| (program, index))
                .map_err(|_| ViewProgramCatalogError::InstructionIndexOverflow)
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;

    let mut builder =
        ViewProgramBuilder::new(program_id, view.clone(), definition.state_schema_hash);
    builder.set_value_programs(inventory);
    let mut authored_parts = Vec::new();
    for (local_index, instruction) in body.iter().enumerate() {
        let mapped = map_instruction(
            instruction,
            local_index,
            &text_ids,
            &image_ids,
            &custom_ids,
            &semantic_ids,
            &handler_ids,
        )?;
        let index = builder.push(mapped)?;
        if let Some(local) = instruction.part() {
            authored_parts.push((local.clone(), index));
        }
    }
    for (program, dense) in &handler_ids {
        let specification = resource
            .handler_ref(*program)
            .expect("validated View handler instruction retains its exact specification");
        builder.push_handler(BindHandler {
            handler: HandlerId(*dense),
            program: *program,
            captures: specification.captures.clone().into_boxed_slice(),
            result: specification.result.clone(),
        })?;
    }
    authored_parts.sort_by(|left, right| left.0.cmp(&right.0));
    let mut part_ids = BTreeMap::new();
    for (local, instruction) in authored_parts {
        let kind = match &body[instruction.index()] {
            ViewProgramInstruction::OpenElement { .. }
            | ViewProgramInstruction::OpenScroll { .. } => {
                arcweft_view::ViewPartInstructionKind::OpenElement
            }
            ViewProgramInstruction::EmitText { .. } => {
                arcweft_view::ViewPartInstructionKind::EmitText
            }
            ViewProgramInstruction::EmitImage { .. } => {
                arcweft_view::ViewPartInstructionKind::EmitImage
            }
            ViewProgramInstruction::EmitCustom { .. } => {
                arcweft_view::ViewPartInstructionKind::EmitCustom
            }
            ViewProgramInstruction::CallView { .. } => {
                arcweft_view::ViewPartInstructionKind::CallView
            }
            _ => unreachable!("only node-producing instructions carry parts"),
        };
        let site = ViewEvaluationSiteId::from_part(view, &local, kind);
        let id = builder.register_part(
            local.clone(),
            instruction,
            ViewPartStaticReachability::Reachable,
            site,
        )?;
        part_ids.insert(local, id);
    }
    let mut exports = resource
        .exported_parts
        .iter()
        .filter(|export| export.target.view == definition.public_id)
        .collect::<Vec<_>>();
    exports.sort_by(|left, right| left.public_name.cmp(&right.public_name));
    for export in exports {
        let part = part_ids.get(&export.target.part).copied().ok_or(
            ViewProgramBuildError::UnknownPart {
                part: ViewPartId::try_from_index(part_ids.len())
                    .map_err(|_| ViewProgramCatalogError::InstructionIndexOverflow)?,
            },
        )?;
        builder.export_part(part, export.public_name.clone())?;
    }
    builder.finish().map_err(Into::into)
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "this exhaustive adapter keeps every product instruction variant visibly mapped to its semantic View instruction; Increment 6 splits fingerprint and replacement responsibilities into sibling modules"
)]
fn map_instruction(
    instruction: &ViewProgramInstruction,
    local_index: usize,
    text_ids: &BTreeMap<String, u32>,
    image_ids: &BTreeMap<String, u32>,
    custom_ids: &BTreeMap<String, u32>,
    semantic_ids: &BTreeMap<String, u32>,
    handler_ids: &BTreeMap<ViewHandlerProgramId, u32>,
) -> Result<ViewInstruction, ViewProgramCatalogError> {
    Ok(match instruction {
        ViewProgramInstruction::OpenElement {
            element,
            styles,
            key,
            ..
        } => ViewInstruction::OpenElement(ViewElementSpec {
            kind: *element,
            styles: styles.clone(),
            part: None,
            key: key.map(ViewStableKey),
        }),
        ViewProgramInstruction::OpenScroll { styles, .. } => {
            ViewInstruction::OpenElement(ViewElementSpec {
                kind: arcweft_view::ViewElementKind::Scroll,
                styles: styles.clone(),
                part: None,
                key: None,
            })
        }
        ViewProgramInstruction::CloseElement => ViewInstruction::CloseElement,
        ViewProgramInstruction::EmitText {
            text_source,
            styles,
            ..
        } => ViewInstruction::EmitText(ViewTextSpec {
            source: TextSourceId(text_ids[text_source]),
            styles: styles.clone(),
            part: None,
        }),
        ViewProgramInstruction::EmitImage { image, styles, .. } => {
            ViewInstruction::EmitImage(ViewImageSpec {
                image: ImageId(image_ids[image]),
                styles: styles.clone(),
                part: None,
            })
        }
        ViewProgramInstruction::EmitCustom {
            element, styles, ..
        } => ViewInstruction::EmitCustom(ViewCustomSpec {
            element: CustomElementId(custom_ids[element]),
            styles: styles.clone(),
            part: None,
        }),
        ViewProgramInstruction::CallView {
            view: target,
            arguments,
            styles,
            key,
            ..
        } => ViewInstruction::CallView(ViewCall {
            view: target.view_id().clone(),
            arguments: arguments
                .iter()
                .map(|argument| ViewCallArgument {
                    ordinal: argument.ordinal,
                    name: argument.name.clone(),
                    value: argument.value.clone(),
                })
                .collect(),
            styles: styles.clone(),
            part: None,
            key: key.map(ViewStableKey),
        }),
        ViewProgramInstruction::Match { program, .. } => ViewInstruction::Match(program.clone()),
        ViewProgramInstruction::Branch {
            condition,
            then_span,
            else_span,
            ..
        } => {
            let ranges = arcweft_view::ViewBranchRanges::try_from_spans(
                u32::try_from(local_index)
                    .map_err(|_| ViewProgramCatalogError::InstructionIndexOverflow)?,
                *then_span,
                *else_span,
                u32::MAX,
            )
            .ok_or(ViewProgramCatalogError::InstructionIndexOverflow)?;
            ViewInstruction::Branch(ViewBranch {
                condition: condition.clone(),
                then_range: ranges.then_range(),
                else_range: ranges.else_range(),
            })
        }
        ViewProgramInstruction::RepeatKeyed { program, .. } => {
            let body = program
                .body_range(
                    u32::try_from(local_index)
                        .map_err(|_| ViewProgramCatalogError::InstructionIndexOverflow)?,
                    u32::MAX,
                )
                .ok_or(ViewProgramCatalogError::InstructionIndexOverflow)?;
            ViewInstruction::RepeatKeyed(ViewRepeat {
                source: program.source.clone(),
                key: program.key.clone(),
                body,
            })
        }
        ViewProgramInstruction::BeginScope => ViewInstruction::BeginScope,
        ViewProgramInstruction::EndScope => ViewInstruction::EndScope,
        ViewProgramInstruction::BindLocal { program, .. } => {
            ViewInstruction::BindLocal(program.clone())
        }
        ViewProgramInstruction::BindTextInput {
            value,
            text,
            purpose,
            enter_key,
            ..
        } => ViewInstruction::BindTextInput {
            value: *value,
            text: text.clone(),
            purpose: *purpose,
            enter_key: *enter_key,
        },
        ViewProgramInstruction::ApplyFx {
            fx,
            parameter_layout,
            arguments,
            key_program,
            application_ordinal,
            ..
        } => ViewInstruction::ApplyFx(ViewFxApplicationInstruction {
            fx: fx.clone(),
            parameter_layout: *parameter_layout,
            arguments: arguments
                .iter()
                .map(|argument| ViewFxCallArgument {
                    parameter: argument.parameter,
                    source: match &argument.source {
                        arcweft_bundle::resource_codec::view::ViewFxArgumentSourceRef::Reactive(
                            program,
                        ) => ViewFxArgumentSource::Reactive(*program),
                        arcweft_bundle::resource_codec::view::ViewFxArgumentSourceRef::Closed(
                            value,
                        ) => ViewFxArgumentSource::Closed(value.clone()),
                    },
                })
                .collect(),
            key: *key_program,
            application_ordinal: *application_ordinal,
        }),
        ViewProgramInstruction::BindHandler { event, handler, .. } => {
            ViewInstruction::BindEvent(BindEvent {
                event: *event,
                handler: HandlerId(handler_ids[handler]),
            })
        }
        ViewProgramInstruction::AttachSemantic {
            target,
            label_text_source,
            ..
        } => ViewInstruction::AttachSemantic(ViewSemanticSpec {
            semantic: SemanticSpecId(semantic_ids[target]),
            target: PublicId::try_new(target.clone()).map_err(|_| {
                ViewProgramCatalogError::InvalidSemanticTarget {
                    target: target.clone(),
                }
            })?,
            label: label_text_source
                .as_ref()
                .map(|label| TextSourceId(text_ids[label])),
        }),
    })
}

fn canonical_ids<'a>(
    values: impl Iterator<Item = &'a str>,
) -> Result<BTreeMap<String, u32>, ViewProgramCatalogError> {
    let mut values = values.map(str::to_owned).collect::<Vec<_>>();
    values.sort();
    values.dedup();
    values
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            u32::try_from(index)
                .map(|index| (value, index))
                .map_err(|_| ViewProgramCatalogError::InstructionIndexOverflow)
        })
        .collect()
}
