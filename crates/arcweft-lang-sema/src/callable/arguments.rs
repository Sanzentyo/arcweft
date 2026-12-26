//! Shared argument coordinates used by schemas, facts, and query results.

use std::collections::BTreeSet;

use arcweft_id::dialogue::{DialogueLineId, DialogueTextKey};
use arcweft_lang_hir::{
    dialogue_application::{HirDialogueApplicationMetadataProjection, HirDialogueCoordinateKind},
    expr::{HirCallArgument, HirCallArgumentOrdinal, HirExprKind},
    identity::ExprId,
    module::HirModule,
};
use arcweft_lang_syntax::name::CallArgumentName;

use super::{
    CallableArgumentSlotIndex, CallableCandidateId, CallableGroupIndex, CallableParameter,
    CallableParameterConsumer, CallableParameterIndex, CallableParameterPassing,
    CallableParameterPresence, CallableSignatureSchema, CallableValidator,
    CheckedCallArgumentSlotSource, DialogueApplicationMetadataCoordinate, FmtParameterId,
    OpenArgumentId, ResolvedCallable, ResolvedCallableBaseInstantiation, SpreadArgumentPolicy,
    UnknownNamedArgumentPolicy,
};
use crate::types::TypeKind;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CallableParameterCoordinate {
    group: CallableGroupIndex,
    parameter: CallableParameterIndex,
}

/// Mapper-owned source shape before the candidate-wide type solution is
/// sealed. It describes how one authored expression projects into a logical
/// callable slot; it never claims the expression already has the parameter's
/// item type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreparedArgumentSourceProjection {
    Scalar,
    InferSpreadContainer { policy: CallableRestContainerPolicy },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CallableRestContainerPolicy {
    Positional,
    Named,
}

impl CallableParameterCoordinate {
    pub const fn group_start(group: CallableGroupIndex) -> Self {
        Self::new(group, CallableParameterIndex::ZERO)
    }

    pub const fn new(group: CallableGroupIndex, parameter: CallableParameterIndex) -> Self {
        Self { group, parameter }
    }
    pub const fn group(self) -> CallableGroupIndex {
        self.group
    }
    pub const fn parameter(self) -> CallableParameterIndex {
        self.parameter
    }
}

/// Candidate-specific, source-ordered mapping of one authored argument.
///
/// This carrier contains final-HIR expression identities and schema
/// coordinates only. It never reconstructs argument text or creates a second
/// call AST.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MappedCallArgument {
    source: ExprId,
    passing: MappedCallArgumentPassing,
    slots: Vec<MappedCallArgumentSlot>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MappedCallArgumentPassing {
    Positional,
    Named,
    Spread,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MappedCallArgumentSlot {
    slot: CallableArgumentSlotIndex,
    source: CheckedCallArgumentSlotSource,
    coordinate: Option<CallableParameterCoordinate>,
    open: Option<OpenArgumentId>,
    source_projection: PreparedArgumentSourceProjection,
    expected: Option<TypeKind>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedCallArgumentMapping {
    candidate: Option<CallableCandidateId>,
    schema: super::CallableSignatureSchemaDigest,
    position: CallableParameterCoordinate,
    first_unbound: Option<CallableParameterIndex>,
    arguments: Vec<MappedCallArgument>,
    dialogue_application: Option<ExprId>,
    dialogue_application_metadata: Box<[PreparedDialogueApplicationMetadataArgument]>,
    omitted_parameters: usize,
    unchecked_or_open_slots: usize,
}

/// Accepted identity carried by one immediate Dialogue application metadata
/// coordinate.  The variants deliberately retain the domain identity rather
/// than a string spelling, so an `id` row can never be replayed as a
/// `text_key` row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PreparedDialogueApplicationMetadataEvidence {
    Id(DialogueLineId),
    TextKey(DialogueTextKey),
}

/// Application-owner-issued semantic source for one authored metadata
/// argument. The argument ordinal and unchanged expression identity are
/// paired before candidate mapping; the mapper may consume the row only when
/// the selected schema parameter has the exact metadata consumer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedDialogueApplicationMetadataArgument {
    argument: HirCallArgumentOrdinal,
    source: ExprId,
    coordinate: DialogueApplicationMetadataCoordinate,
    actual: TypeKind<crate::types::PreparedEffects>,
    evidence: PreparedDialogueApplicationMetadataEvidence,
}

/// Complete semantic metadata inventory issued by one outer Dialogue
/// application for its exact inner target Call. It is empty when the
/// application authored no `id`/`text_key` coordinates, but it is never
/// synthesized for an ordinary reusable call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PreparedDialogueApplicationMetadataInventory {
    application: ExprId,
    target_call: ExprId,
    arguments: Box<[PreparedDialogueApplicationMetadataArgument]>,
}

impl MappedCallArgument {
    /// Returns the one authored HIR expression represented by this mapper
    /// row.  The source remains present even when a fixed empty spread maps to
    /// zero logical slots, so semantic child inventories never reconstruct it
    /// from the expanded slot list.
    pub(crate) const fn source(&self) -> ExprId {
        self.source
    }

    pub(crate) const fn passing(&self) -> MappedCallArgumentPassing {
        self.passing
    }

    pub(crate) fn slots(&self) -> &[MappedCallArgumentSlot] {
        &self.slots
    }

    /// Physical expression continuations of one accepted finite spread.
    /// Compact numeric elements have no expression IDs or control transfers.
    pub(crate) fn expanded_expression_sources(&self, source: ExprId) -> Option<Box<[ExprId]>> {
        (self.source == source
            && self.passing == MappedCallArgumentPassing::Spread
            && self
                .slots
                .iter()
                .all(|slot| slot.source_projection == PreparedArgumentSourceProjection::Scalar))
        .then(|| {
            self.slots
                .iter()
                .filter_map(|slot| match slot.source() {
                    CheckedCallArgumentSlotSource::Expression(source) => Some(source),
                    CheckedCallArgumentSlotSource::CompactNumericElement { .. } => None,
                })
                .collect()
        })
    }
}

impl MappedCallArgumentSlot {
    pub(crate) const fn slot(&self) -> CallableArgumentSlotIndex {
        self.slot
    }

    pub(crate) const fn source(&self) -> CheckedCallArgumentSlotSource {
        self.source
    }

    pub(crate) const fn coordinate(&self) -> Option<CallableParameterCoordinate> {
        self.coordinate
    }

    pub(crate) const fn source_projection(&self) -> PreparedArgumentSourceProjection {
        self.source_projection
    }

    pub(crate) const fn declared_expected(&self) -> Option<&TypeKind> {
        self.expected.as_ref()
    }

    pub(crate) const fn open_argument(&self) -> Option<&OpenArgumentId> {
        self.open.as_ref()
    }
}

impl PreparedCallArgumentMapping {
    pub(crate) fn empty(
        candidate: CallableCandidateId,
        schema: super::CallableSignatureSchemaDigest,
        group: CallableGroupIndex,
        omitted_parameters: usize,
    ) -> Self {
        Self {
            candidate: Some(candidate),
            schema,
            position: CallableParameterCoordinate::group_start(group),
            first_unbound: None,
            arguments: Vec::new(),
            dialogue_application: None,
            dialogue_application_metadata: Box::new([]),
            omitted_parameters,
            unchecked_or_open_slots: 0,
        }
    }

    pub(crate) fn candidate(&self) -> Option<&CallableCandidateId> {
        self.candidate.as_ref()
    }

    pub(crate) const fn schema(&self) -> super::CallableSignatureSchemaDigest {
        self.schema
    }

    pub(crate) const fn group(&self) -> CallableGroupIndex {
        self.position.group()
    }

    pub(crate) const fn position(&self) -> CallableParameterCoordinate {
        self.position
    }

    pub(crate) const fn first_unbound(&self) -> Option<CallableParameterIndex> {
        self.first_unbound
    }

    pub(crate) fn arguments(&self) -> &[MappedCallArgument] {
        &self.arguments
    }

    pub(crate) fn dialogue_application_metadata(
        &self,
    ) -> &[PreparedDialogueApplicationMetadataArgument] {
        &self.dialogue_application_metadata
    }

    pub(crate) const fn dialogue_application(&self) -> Option<ExprId> {
        self.dialogue_application
    }

    /// Returns the expression children owned by the inner Call after the
    /// enclosing Dialogue application has retained its metadata coordinates.
    /// Raw HIR topology remains authoritative for whether each row owns or
    /// references evaluation; this filter is only the mapper's execution view.
    pub(crate) fn owned_expression_sources(&self) -> Box<[ExprId]> {
        self.arguments
            .iter()
            .filter(|argument| {
                !self
                    .dialogue_application_metadata
                    .iter()
                    .any(|metadata| metadata.source == argument.source)
            })
            .map(MappedCallArgument::source)
            .collect::<Vec<_>>()
            .into_boxed_slice()
    }

    pub(crate) fn expanded_argument_expression_sources(
        &self,
        ordinal: u32,
        source: ExprId,
    ) -> Option<Box<[ExprId]>> {
        usize::try_from(ordinal)
            .ok()
            .and_then(|ordinal| self.arguments.get(ordinal))
            .and_then(|argument| argument.expanded_expression_sources(source))
    }

    /// Classifies every authored argument for selected-HIR traversal. The
    /// mapper retains source order while attaching Dialogue metadata to its
    /// enclosing semantic owner. Raw HIR topology still controls evaluation.
    pub(crate) fn selected_expression_arguments(
        &self,
    ) -> Option<Box<[arcweft_lang_hir::project::HirSelectedCallArgument]>> {
        self.arguments
            .iter()
            .map(|argument| {
                if self
                    .dialogue_application_metadata
                    .iter()
                    .any(|metadata| metadata.source == argument.source)
                {
                    Some(
                        arcweft_lang_hir::project::HirSelectedCallArgument::with_semantic_owner(
                            argument.source(),
                            self.dialogue_application?,
                        ),
                    )
                } else {
                    Some(arcweft_lang_hir::project::HirSelectedCallArgument::new(
                        argument.source(),
                    ))
                }
            })
            .collect::<Option<Vec<_>>>()
            .map(Vec::into_boxed_slice)
    }

    /// Consumes the one outer-application metadata inventory into the
    /// candidate mapper seal. Every row must name the exact authored argument
    /// and the exact schema consumer selected for that slot; metadata
    /// consumers without issued rows and issued rows without consumers both
    /// fail closed.
    pub(crate) fn seal_dialogue_application_metadata(
        mut self,
        call: ExprId,
        schema: &CallableSignatureSchema,
        inventory: Option<&PreparedDialogueApplicationMetadataInventory>,
    ) -> Result<Self, super::CallConstraintInvariant> {
        if schema.semantic_digest() != self.schema {
            return Err(super::CallConstraintInvariant::MalformedMapperSeal);
        }
        let supplied = inventory.map_or(
            &[][..],
            PreparedDialogueApplicationMetadataInventory::arguments,
        );
        if inventory.is_some_and(|inventory| {
            inventory.target_call != call
                || inventory.application == call
                || inventory.application.module() != call.module()
        }) {
            return Err(super::CallConstraintInvariant::MalformedMapperSeal);
        }
        let group = schema
            .group(self.group())
            .ok_or(super::CallConstraintInvariant::MalformedSchemaInventory)?;
        let mut consumed = vec![false; supplied.len()];
        let mut metadata = Vec::new();
        for (argument_index, argument) in self.arguments.iter().enumerate() {
            let ordinal = HirCallArgumentOrdinal::try_from_usize(argument_index)
                .map_err(|_| super::CallConstraintInvariant::MalformedMapperSeal)?;
            for slot in &argument.slots {
                let Some(coordinate) = slot.coordinate else {
                    continue;
                };
                let parameter = group
                    .parameter(coordinate.parameter())
                    .filter(|_| coordinate.group() == group.index())
                    .ok_or(super::CallConstraintInvariant::MalformedSchemaInventory)?;
                let CallableParameterConsumer::DialogueApplicationMetadata(expected) =
                    parameter.consumer()
                else {
                    continue;
                };
                if argument.slots.len() != 1
                    || argument.passing != MappedCallArgumentPassing::Named
                    || slot.slot.get() != 0
                    || slot.source_projection != PreparedArgumentSourceProjection::Scalar
                    || slot.source != CheckedCallArgumentSlotSource::Expression(argument.source)
                {
                    return Err(super::CallConstraintInvariant::MalformedMapperSeal);
                }
                let mut matches = supplied.iter().enumerate().filter(|(_, row)| {
                    row.argument == ordinal
                        && row.source == argument.source
                        && row.coordinate == *expected
                });
                let (row_index, row) = matches
                    .next()
                    .ok_or(super::CallConstraintInvariant::MalformedMapperSeal)?;
                if matches.next().is_some() || consumed[row_index] {
                    return Err(super::CallConstraintInvariant::MalformedMapperSeal);
                }
                consumed[row_index] = true;
                metadata.push(row.clone());
            }
        }
        if consumed.iter().any(|consumed| !consumed) {
            return Err(super::CallConstraintInvariant::MalformedMapperSeal);
        }
        self.dialogue_application =
            inventory.map(PreparedDialogueApplicationMetadataInventory::application);
        self.dialogue_application_metadata = metadata.into_boxed_slice();
        Ok(self)
    }

    pub(crate) const fn omitted_parameters(&self) -> usize {
        self.omitted_parameters
    }

    pub(crate) const fn unchecked_or_open_slots(&self) -> usize {
        self.unchecked_or_open_slots
    }
}

impl PreparedDialogueApplicationMetadataArgument {
    pub(crate) fn seal(
        argument: HirCallArgumentOrdinal,
        source: ExprId,
        coordinate: DialogueApplicationMetadataCoordinate,
        evidence: PreparedDialogueApplicationMetadataEvidence,
    ) -> Result<Self, super::CallConstraintInvariant> {
        let kind = match (&coordinate, &evidence) {
            (
                DialogueApplicationMetadataCoordinate::Id,
                PreparedDialogueApplicationMetadataEvidence::Id(_),
            ) => crate::types::EntityKind::DialogueLine,
            (
                DialogueApplicationMetadataCoordinate::TextKey,
                PreparedDialogueApplicationMetadataEvidence::TextKey(_),
            ) => crate::types::EntityKind::Text,
            _ => return Err(super::CallConstraintInvariant::MalformedMapperSeal),
        };
        Ok(Self {
            argument,
            source,
            coordinate,
            actual: TypeKind::Ref(crate::types::EntityType::new(kind, None)),
            evidence,
        })
    }

    pub(crate) const fn argument(&self) -> HirCallArgumentOrdinal {
        self.argument
    }

    pub(crate) const fn source(&self) -> ExprId {
        self.source
    }

    pub(crate) const fn coordinate(&self) -> DialogueApplicationMetadataCoordinate {
        self.coordinate
    }

    pub(crate) const fn actual(&self) -> &TypeKind<crate::types::PreparedEffects> {
        &self.actual
    }

    pub(crate) const fn evidence(&self) -> &PreparedDialogueApplicationMetadataEvidence {
        &self.evidence
    }
}

impl PreparedDialogueApplicationMetadataInventory {
    pub(crate) const fn application(&self) -> ExprId {
        self.application
    }

    pub(crate) fn seal(
        projection: &HirDialogueApplicationMetadataProjection,
        arguments: Box<[PreparedDialogueApplicationMetadataArgument]>,
    ) -> Result<Self, super::CallConstraintInvariant> {
        let application = projection.application();
        let target_call = projection.target_call();
        let mut sources = BTreeSet::new();
        let mut coordinates = BTreeSet::new();
        if application.module() != target_call.module()
            || projection.coordinates().len() != arguments.len()
            || projection
                .coordinates()
                .iter()
                .zip(arguments.iter())
                .any(|(projected, prepared)| {
                    projected.argument() != prepared.argument
                        || projected.value() != prepared.source
                        || !matches!(
                            (projected.kind(), prepared.coordinate),
                            (
                                HirDialogueCoordinateKind::Id,
                                DialogueApplicationMetadataCoordinate::Id,
                            ) | (
                                HirDialogueCoordinateKind::TextKey,
                                DialogueApplicationMetadataCoordinate::TextKey,
                            )
                        )
                })
            || arguments
                .iter()
                .any(|row| row.source.module() != application.module())
            || arguments
                .windows(2)
                .any(|rows| rows[0].argument >= rows[1].argument)
            || arguments
                .iter()
                .any(|row| !sources.insert(row.source) || !coordinates.insert(row.coordinate))
        {
            return Err(super::CallConstraintInvariant::MalformedMapperSeal);
        }
        Ok(Self {
            application,
            target_call,
            arguments,
        })
    }

    pub(crate) fn arguments(&self) -> &[PreparedDialogueApplicationMetadataArgument] {
        &self.arguments
    }
}

/// One candidate group's assignment state. A successful prefix does not
/// imply that the full call can be admitted.
struct ArgumentBinder<'a> {
    schema: &'a CallableSignatureSchema,
    group: CallableGroupIndex,
    parameters: &'a [CallableParameter],
    provided: Vec<bool>,
    positional: usize,
}

enum SlotBinding<'a> {
    Parameter(&'a CallableParameter),
    Open(&'a CallArgumentName),
    SpreadContainer {
        parameter: Option<&'a CallableParameter>,
        policy: CallableRestContainerPolicy,
    },
}

impl SlotBinding<'_> {
    fn coordinate(&self, group: CallableGroupIndex) -> Option<CallableParameterCoordinate> {
        let parameter = match self {
            Self::Parameter(parameter)
            | Self::SpreadContainer {
                parameter: Some(parameter),
                ..
            } => parameter,
            Self::Open(_)
            | Self::SpreadContainer {
                parameter: None, ..
            } => return None,
        };
        Some(CallableParameterCoordinate::new(group, parameter.index()))
    }
}

impl<'a> ArgumentBinder<'a> {
    fn new(
        schema: &'a CallableSignatureSchema,
        position: CallableParameterCoordinate,
        implicit: Option<CallableParameterIndex>,
    ) -> Option<Self> {
        let group = schema.group(position.group())?;
        let parameters = group.parameters();
        let positional = position.parameter().get();
        if positional > 0 && positional >= parameters.len() {
            return None;
        }
        let mut provided = vec![false; parameters.len()];
        provided[..positional].fill(true);
        if let Some(implicit) = implicit {
            let slot = provided.get_mut(implicit.get())?;
            if *slot {
                return None;
            }
            *slot = true;
        }
        Some(Self {
            schema,
            group: group.index(),
            parameters,
            provided,
            positional,
        })
    }

    fn next(&mut self) -> Option<CallableParameterCoordinate> {
        let parameter =
            next_positional_parameter(self.parameters, &self.provided, &mut self.positional)?;
        Some(CallableParameterCoordinate::new(
            self.group,
            parameter.index(),
        ))
    }

    fn positional(&mut self) -> Option<&'a CallableParameter> {
        take_positional_parameter(self.parameters, &mut self.provided, &mut self.positional)
    }

    /// Stop on the first invalid argument. A consumer must discard this
    /// transaction on failure, including partially supplied literal spreads.
    fn bind(
        &mut self,
        module: &HirModule,
        argument: &HirCallArgument,
        last: bool,
        mut emit: impl FnMut(CheckedCallArgumentSlotSource, SlotBinding<'_>) -> Option<()>,
    ) -> Option<MappedCallArgumentPassing> {
        let source = CheckedCallArgumentSlotSource::Expression(argument.value());
        match argument {
            HirCallArgument::Positional { .. } => {
                emit(source, SlotBinding::Parameter(self.positional()?))?;
                Some(MappedCallArgumentPassing::Positional)
            }
            HirCallArgument::Named { .. } => {
                let name = argument.resolved_name()?;
                let binding = if let Some(parameter) = named_parameter(self.parameters, name) {
                    if parameter.passing() != CallableParameterPassing::RestNamed
                        && std::mem::replace(&mut self.provided[parameter.index().get()], true)
                    {
                        return None;
                    }
                    SlotBinding::Parameter(parameter)
                } else if self.schema.allows_open_name(name)
                    && self.schema.argument_policy().unknown_named()
                        == UnknownNamedArgumentPolicy::OpenSupply
                {
                    SlotBinding::Open(name)
                } else {
                    return None;
                };
                emit(source, binding)?;
                Some(MappedCallArgumentPassing::Named)
            }
            HirCallArgument::Spread { .. } => {
                let policy = self.schema.argument_policy().spread();
                if policy == SpreadArgumentPolicy::Reject {
                    return None;
                }
                if policy != SpreadArgumentPolicy::Unchecked
                    && let Some(elements) = literal_elements(module, argument.value())
                {
                    for element in elements {
                        emit(element, SlotBinding::Parameter(self.positional()?))?;
                    }
                } else {
                    if !last {
                        return None;
                    }
                    let (parameter, policy) = match policy {
                        SpreadArgumentPolicy::Unchecked => (
                            self.parameters.iter().find(|parameter| {
                                parameter.passing() == CallableParameterPassing::RestPositional
                            }),
                            CallableRestContainerPolicy::Positional,
                        ),
                        SpreadArgumentPolicy::TypedRest => {
                            let parameter = typed_rest_parameter(self.parameters)?;
                            let container =
                                if parameter.passing() == CallableParameterPassing::RestNamed {
                                    CallableRestContainerPolicy::Named
                                } else {
                                    CallableRestContainerPolicy::Positional
                                };
                            (Some(parameter), container)
                        }
                        SpreadArgumentPolicy::FixedLiteralOnly | SpreadArgumentPolicy::Reject => {
                            return None;
                        }
                    };
                    emit(source, SlotBinding::SpreadContainer { parameter, policy })?;
                }
                Some(MappedCallArgumentPassing::Spread)
            }
        }
    }
}

impl ResolvedCallable {
    /// Use the same argument assignments as the checker for the focused
    /// prefix. Never infer a new overload selection or issue execution slots.
    pub(crate) fn parameter_for_prefix<E>(
        &self,
        module: &HirModule,
        arguments: &[HirCallArgument],
        active: usize,
        mut charge: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<CallableParameterCoordinate>, E> {
        let group = self.call_group();
        let implicit = match self.instantiation() {
            ResolvedCallableBaseInstantiation::Extension {
                group: receiver,
                parameter,
                ..
            } if *receiver == group => Some(*parameter),
            _ => None,
        };
        let Some(mut binder) = ArgumentBinder::new(self.schema(), self.position(), implicit) else {
            return Ok(None);
        };
        for (ordinal, argument) in arguments.iter().enumerate() {
            charge()?;
            let mut first = true;
            let mut focus = None;
            let mut work = Ok(());
            let mapped = binder.bind(
                module,
                argument,
                ordinal + 1 == arguments.len(),
                |_, target| {
                    if first {
                        focus = target.coordinate(group);
                        first = false;
                    } else {
                        work = charge();
                        if work.is_err() {
                            return None;
                        }
                        if focus != target.coordinate(group) {
                            focus = None;
                        }
                    }
                    Some(())
                },
            );
            work?;
            if mapped.is_none() {
                return Ok(None);
            }
            if ordinal == active {
                return Ok(focus);
            }
        }
        Ok(binder.next())
    }
}

/// Map the whole authored argument list to a candidate without checking
/// expression types. The caller rejects the candidate if any shape fails.
pub(crate) fn map_call_arguments(
    module: &HirModule,
    schema: &CallableSignatureSchema,
    candidate: &CallableCandidateId,
    position: CallableParameterCoordinate,
    arguments: &[HirCallArgument],
    implicit: Option<CallableParameterIndex>,
) -> Option<PreparedCallArgumentMapping> {
    let mut binder = ArgumentBinder::new(schema, position, implicit)?;
    let schema_digest = schema.semantic_digest();
    let mut unchecked_or_open_slots = 0usize;
    let mut mapped_arguments = Vec::with_capacity(arguments.len());
    for (ordinal, argument) in arguments.iter().enumerate() {
        let mut slots = Vec::new();
        let passing = binder.bind(
            module,
            argument,
            ordinal + 1 == arguments.len(),
            |source, target| {
                let coordinate = target.coordinate(position.group());
                let (open, source_projection, expected) = match target {
                    SlotBinding::Parameter(parameter) => {
                        let expected = parameter.declared_type().and_then(|ty| {
                            if parameter.passing() == CallableParameterPassing::RestNamed {
                                match ty {
                                    TypeKind::Map { value, .. } => Some(value.as_ref().clone()),
                                    _ => None,
                                }
                            } else {
                                Some(ty.clone())
                            }
                        });
                        (None, PreparedArgumentSourceProjection::Scalar, expected)
                    }
                    SlotBinding::Open(name) => (
                        Some(OpenArgumentId::new(schema_digest, name.clone())),
                        PreparedArgumentSourceProjection::Scalar,
                        None,
                    ),
                    SlotBinding::SpreadContainer { policy, .. } => (
                        None,
                        PreparedArgumentSourceProjection::InferSpreadContainer { policy },
                        None,
                    ),
                };
                if expected.is_none() {
                    unchecked_or_open_slots = unchecked_or_open_slots.checked_add(1)?;
                }
                slots.push(MappedCallArgumentSlot {
                    slot: CallableArgumentSlotIndex::try_from_usize(slots.len()).ok()?,
                    source,
                    coordinate,
                    open,
                    source_projection,
                    expected,
                });
                Some(())
            },
        )?;
        mapped_arguments.push(MappedCallArgument {
            source: argument.value(),
            passing,
            slots,
        });
    }
    let ArgumentBinder {
        parameters,
        provided,
        ..
    } = binder;

    if matches!(schema.validator(), CallableValidator::Format)
        && [
            FmtParameterId::OnError,
            FmtParameterId::Fallback,
            FmtParameterId::DiscardError,
        ]
        .into_iter()
        .filter(|parameter| provided.get(parameter.index()).copied().unwrap_or(false))
        .count()
            > 1
    {
        return None;
    }

    let first_unbound = if required_fixed_parameter_is_missing(parameters, &provided) {
        let first = provided.iter().position(|supplied| !supplied)?;
        if provided[first..].iter().any(|supplied| *supplied)
            || implicit.is_some()
            || mapped_arguments
                .iter()
                .any(|argument| argument.passing == MappedCallArgumentPassing::Named)
        {
            return None;
        }
        let first = CallableParameterIndex::try_from_usize(first).ok()?;
        schema.partial_value_group(candidate, position, first)?;
        Some(first)
    } else {
        None
    };
    let omitted_parameters = parameters
        .iter()
        .filter(|parameter| {
            !provided[parameter.index().get()]
                && !matches!(
                    parameter.passing(),
                    CallableParameterPassing::RestPositional | CallableParameterPassing::RestNamed
                )
        })
        .count();
    Some(PreparedCallArgumentMapping {
        candidate: Some(candidate.clone()),
        schema: schema_digest,
        position,
        first_unbound,
        arguments: mapped_arguments,
        dialogue_application: None,
        dialogue_application_metadata: Box::new([]),
        omitted_parameters,
        unchecked_or_open_slots,
    })
}

fn take_positional_parameter<'a>(
    parameters: &'a [CallableParameter],
    provided: &mut [bool],
    positional: &mut usize,
) -> Option<&'a CallableParameter> {
    let parameter = next_positional_parameter(parameters, provided, positional)?;
    if parameter.passing() != CallableParameterPassing::RestPositional {
        let index = parameter.index().get();
        provided[index] = true;
        *positional = index.checked_add(1)?;
    }
    Some(parameter)
}

fn next_positional_parameter<'a>(
    parameters: &'a [CallableParameter],
    provided: &[bool],
    positional: &mut usize,
) -> Option<&'a CallableParameter> {
    while let Some(parameter) = parameters.get(*positional) {
        if provided[*positional]
            || matches!(
                parameter.passing(),
                CallableParameterPassing::NamedOnly | CallableParameterPassing::RestNamed
            )
        {
            *positional += 1;
        } else {
            break;
        }
    }
    parameters.get(*positional).or_else(|| {
        parameters
            .iter()
            .find(|parameter| parameter.passing() == CallableParameterPassing::RestPositional)
    })
}

fn named_parameter<'a>(
    parameters: &'a [CallableParameter],
    name: &CallArgumentName,
) -> Option<&'a CallableParameter> {
    parameters
        .iter()
        .find(|parameter| {
            parameter.name().is_some_and(|candidate| candidate == name)
                && matches!(
                    parameter.passing(),
                    CallableParameterPassing::PositionalOrNamed
                        | CallableParameterPassing::NamedOnly
                )
        })
        .or_else(|| {
            parameters
                .iter()
                .find(|parameter| parameter.passing() == CallableParameterPassing::RestNamed)
        })
}

fn typed_rest_parameter(parameters: &[CallableParameter]) -> Option<&CallableParameter> {
    let mut rest = parameters.iter().filter(|parameter| {
        matches!(
            parameter.passing(),
            CallableParameterPassing::RestPositional | CallableParameterPassing::RestNamed
        )
    });
    let parameter = rest.next()?;
    rest.next().is_none().then_some(parameter)
}

fn required_fixed_parameter_is_missing(
    parameters: &[CallableParameter],
    provided: &[bool],
) -> bool {
    parameters.iter().any(|parameter| {
        parameter.presence() == CallableParameterPresence::Required
            && !matches!(
                parameter.passing(),
                CallableParameterPassing::RestPositional | CallableParameterPassing::RestNamed
            )
            && !provided[parameter.index().get()]
    })
}

/// Borrow physical sources directly. Compact numeric elements retain their
/// authored ordinals without constructing a temporary list of all elements.
fn literal_elements(
    module: &HirModule,
    value: ExprId,
) -> Option<impl Iterator<Item = CheckedCallArgumentSlotSource> + '_> {
    let (items, count) = match module.resolve_expr(value).ok()?.kind() {
        HirExprKind::BracketSequence(sequence) => (sequence.elements(), 0u32),
        HirExprKind::NumericBracketSequence(sequence) => {
            (&[][..], u32::try_from(sequence.elements().len()).ok()?)
        }
        _ => return None,
    };
    Some(
        items
            .iter()
            .copied()
            .map(CheckedCallArgumentSlotSource::Expression)
            .chain((0..count).map(move |ordinal| {
                CheckedCallArgumentSlotSource::CompactNumericElement {
                    sequence: value,
                    ordinal,
                }
            })),
    )
}

impl From<ExprId> for CheckedCallArgumentSlotSource {
    fn from(value: ExprId) -> Self {
        Self::Expression(value)
    }
}
