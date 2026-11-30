//! Monotone storage witnesses for checked expression and application states.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque, btree_map::Entry},
    rc::Rc,
};

use arcweft_lang_hir::{
    identity::{ExprId, ItemId, PatternId},
    symbol::{ProjectSymbolTable, nominal::ProjectNominalDeclarationId},
};

use crate::{
    callable::{
        CallableGenericParameterIssuer, CallableParameterCoordinate, CheckedCallSite,
        EnumVariantSignatureId, SpecializedDeclarationProjection,
    },
    final_analysis::CheckedTryCarrier,
    types::{
        GenericScope, PreparedEffects, TypeEffectDomain, TypeKind, TypeProjectionControl,
        TypeProjectionNodeKind, VariantPayloadType,
    },
};

use super::{
    FinalSemanticAnalysisError, ReceiverBorrowQuery, TypeStorage,
    localization::RetainedBodyProjection,
};

#[derive(Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ApplicationStorage {
    pub(super) site: CheckedCallSite,
    pub(super) prefix: Option<CheckedCallSite>,
    pub(super) item: ItemId,
    pub(super) types: Box<[TypeStorage]>,
    pub(super) zero_lengths: Box<[bool]>,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct StorageFrameId(usize);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum FrameOwner {
    Root,
    Function(ItemId),
    Closure {
        producer: ExprId,
        creator: StorageFrameId,
        kind: ClosureKind,
    },
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum ClosureKind {
    Explicit,
    Implicit,
}

impl FrameOwner {
    pub(super) fn executes_implicit_body(self, expression: ExprId) -> bool {
        matches!(self, Self::Closure { producer, kind: ClosureKind::Implicit, .. } if producer == expression)
    }
}

#[derive(Clone)]
pub(super) struct StorageFrame {
    pub(super) owner: FrameOwner,
    pub(super) projections: Rc<[BodyProjection]>,
}

#[derive(Clone)]
pub(super) enum BodyProjection {
    SelectedCall(CheckedCallSite),
    SpecializedValue(Rc<SpecializedDeclarationProjection>),
    RetainedPrefix(Rc<RetainedBodyProjection>),
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct InvocationId(usize);

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Observation {
    Stored,
    Invoke(InvokedValue),
    Project(StorageProjectionId),
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct StorageProjectionId(usize);

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum StorageProjection {
    Element {
        family: PositionalStorage,
        ordinal: u32,
    },
    SequenceTail(u32),
    Field {
        nominal: ProjectNominalDeclarationId,
        ordinal: u32,
    },
    Carrier(CarrierStorage),
    VariantPayload(EnumVariantSignatureId),
    VariantField {
        case: EnumVariantSignatureId,
        ordinal: u32,
    },
}

impl StorageProjection {
    pub(super) fn enum_payload_case(
        pattern: PatternId,
        payload: &VariantPayloadType<PreparedEffects>,
        symbols: &ProjectSymbolTable,
        query: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<EnumVariantSignatureId, FinalSemanticAnalysisError> {
        let (_, template) = CallableGenericParameterIssuer::for_enum_constructor_type(
            payload.owner_type(),
            symbols,
        )
        .map_err(|_| FinalSemanticAnalysisError::InvalidNominalOwner)?;
        // The case belongs to the constructor template, independent of the
        // actual arguments and the effects in its payload fields.
        let template = template
            .project_effect_annotations(&GenericScope::default(), query)
            .map_err(|error| {
                FinalSemanticAnalysisError::source_type_effect_projection(pattern.into(), error)
            })?
            .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
        Ok(EnumVariantSignatureId::new(
            template.semantic_identity_digest()?,
            payload.case_ordinal(),
        ))
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum PositionalStorage {
    Tuple,
    Sequence,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum CarrierStorage {
    OptionItem,
    ResultOk,
    ResultErr,
}

impl CarrierStorage {
    pub(super) const fn for_case<D: TypeEffectDomain>(
        ty: &TypeKind<D>,
        ordinal: u32,
    ) -> Option<Self> {
        match (ty, ordinal) {
            (TypeKind::Option(_), 0) => Some(Self::OptionItem),
            (TypeKind::Result { .. }, 0) => Some(Self::ResultOk),
            (TypeKind::Result { .. }, 1) => Some(Self::ResultErr),
            _ => None,
        }
    }

    pub(super) const fn success(
        carrier: &CheckedTryCarrier<crate::types::PreparedEffects>,
    ) -> Self {
        match carrier {
            CheckedTryCarrier::Option { .. } => Self::OptionItem,
            CheckedTryCarrier::Result { .. } => Self::ResultOk,
        }
    }
}

struct ProjectedObservation {
    selection: StorageProjection,
    remaining: Observation,
    depth: u64,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct InvokedValue {
    pub(super) id: InvocationId,
    pub(super) specialization: Option<ValueSpecialization>,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ValueSpecialization {
    pub(super) owner: ExprId,
    pub(super) frame: StorageFrameId,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Invocation {
    pub(super) site: CheckedCallSite,
    pub(super) caller: StorageFrameId,
    pub(super) result: Observation,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ValueOrigin {
    pub(super) expression: ExprId,
    pub(super) frame: StorageFrameId,
    pub(super) observation: Observation,
}

/// An invocation caller may share the same recursive state as a producer.
/// Preserve the formal's role until that invocation returns to its caller.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ParameterDemand {
    pub(super) frame: StorageFrameId,
    pub(super) coordinate: CallableParameterCoordinate,
    pub(super) observation: Observation,
    pub(super) invocation_caller: Option<InvocationId>,
}

#[derive(Clone)]
pub(super) enum BorrowDependencies {
    Borrowed,
    Conditional {
        parameters: BTreeSet<ParameterDemand>,
        unresolved: bool,
    },
}

impl Default for BorrowDependencies {
    fn default() -> Self {
        Self::parameters(BTreeSet::new())
    }
}

impl BorrowDependencies {
    pub(super) const fn parameters(parameters: BTreeSet<ParameterDemand>) -> Self {
        Self::Conditional {
            parameters,
            unresolved: false,
        }
    }

    pub(super) fn unresolved() -> Self {
        Self::Conditional {
            parameters: BTreeSet::new(),
            unresolved: true,
        }
    }

    pub(super) const fn is_borrowed(&self) -> bool {
        matches!(self, Self::Borrowed)
    }

    pub(super) fn map_parameters(self, map: impl Fn(ParameterDemand) -> ParameterDemand) -> Self {
        match self {
            Self::Borrowed => Self::Borrowed,
            Self::Conditional {
                parameters,
                unresolved,
            } => Self::Conditional {
                parameters: parameters.into_iter().map(map).collect(),
                unresolved,
            },
        }
    }

    pub(super) fn include(&mut self, other: Self) -> bool {
        let Self::Conditional {
            parameters,
            unresolved,
        } = self
        else {
            return false;
        };
        match other {
            Self::Borrowed => {
                *self = Self::Borrowed;
                true
            }
            Self::Conditional {
                parameters: other,
                unresolved: other_unresolved,
            } => {
                let previous = parameters.len();
                let newly_unresolved = other_unresolved && !*unresolved;
                *unresolved |= other_unresolved;
                parameters.extend(other);
                newly_unresolved || parameters.len() != previous
            }
        }
    }
}

#[derive(Default)]
struct Witness {
    dependencies: BorrowDependencies,
    queued: bool,
    consumers: BTreeSet<ValueOrigin>,
}

pub(super) struct CaptureWorklist {
    root: ValueOrigin,
    witnesses: BTreeMap<ValueOrigin, Witness>,
    frames: Vec<StorageFrame>,
    applications: BTreeMap<ApplicationStorage, StorageFrameId>,
    closures: BTreeMap<(ExprId, StorageFrameId), StorageFrameId>,
    invocation_ids: BTreeMap<Invocation, InvocationId>,
    invocations: Vec<Invocation>,
    projection_ids: BTreeMap<(StorageProjection, Observation), StorageProjectionId>,
    projections: Vec<ProjectedObservation>,
    queue: VecDeque<ValueOrigin>,
}

impl CaptureWorklist {
    pub(super) fn new(root: ExprId) -> Self {
        let root = ValueOrigin {
            expression: root,
            frame: StorageFrameId(0),
            observation: Observation::Stored,
        };
        Self {
            root,
            witnesses: BTreeMap::from([(
                root,
                Witness {
                    queued: true,
                    ..Witness::default()
                },
            )]),
            frames: vec![StorageFrame {
                owner: FrameOwner::Root,
                projections: Rc::from([]),
            }],
            applications: BTreeMap::new(),
            closures: BTreeMap::new(),
            invocation_ids: BTreeMap::new(),
            invocations: Vec::new(),
            projection_ids: BTreeMap::new(),
            projections: Vec::new(),
            queue: VecDeque::from([root]),
        }
    }

    pub(super) fn is_root(&self, origin: ValueOrigin) -> bool {
        self.root == origin
    }

    pub(super) fn frame(
        &self,
        id: StorageFrameId,
    ) -> Result<StorageFrame, FinalSemanticAnalysisError> {
        self.frames
            .get(id.0)
            .cloned()
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)
    }

    pub(super) fn intern(
        &mut self,
        key: ApplicationStorage,
        parent: &[BodyProjection],
        projection: BodyProjection,
        receiver: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<StorageFrameId, FinalSemanticAnalysisError> {
        let entry = match self.applications.entry(key) {
            Entry::Occupied(entry) => return Ok(*entry.get()),
            Entry::Vacant(entry) => entry,
        };
        receiver.charge(
            u64::try_from(parent.len())
                .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?
                + 1,
        )?;
        let mut projections = parent.to_vec();
        projections.push(projection);
        let frame = StorageFrameId(self.frames.len());
        // The first path supplies the exact projection for this storage shape.
        self.frames.push(StorageFrame {
            owner: FrameOwner::Function(entry.key().item),
            projections: Rc::from(projections),
        });
        entry.insert(frame);
        Ok(frame)
    }

    pub(super) fn intern_closure(
        &mut self,
        producer: ExprId,
        creator: StorageFrameId,
        kind: ClosureKind,
        receiver: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<StorageFrameId, FinalSemanticAnalysisError> {
        let entry = match self.closures.entry((producer, creator)) {
            Entry::Occupied(entry) => return Ok(*entry.get()),
            Entry::Vacant(entry) => entry,
        };
        receiver.charge(1)?;
        let projections = Rc::clone(
            &self
                .frames
                .get(creator.0)
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?
                .projections,
        );
        let frame = StorageFrameId(self.frames.len());
        self.frames.push(StorageFrame {
            owner: FrameOwner::Closure {
                producer,
                creator,
                kind,
            },
            projections,
        });
        entry.insert(frame);
        Ok(frame)
    }

    pub(super) fn intern_invocation(
        &mut self,
        invocation: Invocation,
        receiver: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<InvocationId, FinalSemanticAnalysisError> {
        let entry = match self.invocation_ids.entry(invocation) {
            Entry::Occupied(entry) => return Ok(*entry.get()),
            Entry::Vacant(entry) => entry,
        };
        receiver.charge(1)?;
        let id = InvocationId(self.invocations.len());
        self.invocations.push(invocation);
        entry.insert(id);
        Ok(id)
    }

    pub(super) fn invocation(
        &self,
        id: InvocationId,
    ) -> Result<Invocation, FinalSemanticAnalysisError> {
        self.invocations
            .get(id.0)
            .copied()
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)
    }

    pub(super) fn project(
        &mut self,
        selection: StorageProjection,
        remaining: Observation,
        receiver: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<Observation, FinalSemanticAnalysisError> {
        let depth = self.projection(remaining)?.map_or(1, |row| row.depth + 1);
        receiver.visit_node(TypeProjectionNodeKind::Type, depth)?;
        let key = (selection, remaining);
        if let Some(&id) = self.projection_ids.get(&key) {
            return Ok(Observation::Project(id));
        }
        let id = StorageProjectionId(self.projections.len());
        self.projections.push(ProjectedObservation {
            selection: key.0.clone(),
            remaining,
            depth,
        });
        self.projection_ids.insert(key, id);
        Ok(Observation::Project(id))
    }

    fn projection(
        &self,
        observation: Observation,
    ) -> Result<Option<&ProjectedObservation>, FinalSemanticAnalysisError> {
        match observation {
            Observation::Project(id) => self
                .projections
                .get(id.0)
                .map(Some)
                .ok_or(FinalSemanticAnalysisError::InvalidOwner),
            Observation::Stored | Observation::Invoke(_) => Ok(None),
        }
    }

    pub(super) fn selected_storage(
        &self,
        observation: Observation,
    ) -> Result<Option<(&StorageProjection, Observation)>, FinalSemanticAnalysisError> {
        Ok(self
            .projection(observation)?
            .map(|row| (&row.selection, row.remaining)))
    }

    pub(super) fn project_sequence_tail(
        &mut self,
        from: u32,
        observation: Observation,
        receiver: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<Option<Observation>, FinalSemanticAnalysisError> {
        let offset = |ordinal: u32| {
            from.checked_add(ordinal)
                .ok_or(FinalSemanticAnalysisError::AccountingOverflow)
        };
        let (selection, remaining) = match self.selected_storage(observation)? {
            Some((
                StorageProjection::Element {
                    family: PositionalStorage::Sequence,
                    ordinal,
                },
                remaining,
            )) => (
                StorageProjection::Element {
                    family: PositionalStorage::Sequence,
                    ordinal: offset(*ordinal)?,
                },
                remaining,
            ),
            Some((StorageProjection::SequenceTail(start), remaining)) => {
                (StorageProjection::SequenceTail(offset(*start)?), remaining)
            }
            None if observation == Observation::Stored => {
                (StorageProjection::SequenceTail(from), observation)
            }
            _ => return Ok(None),
        };
        self.project(selection, remaining, receiver).map(Some)
    }

    pub(super) fn carrier_payload(
        &self,
        observation: Observation,
        payload: CarrierStorage,
    ) -> Result<Option<Observation>, FinalSemanticAnalysisError> {
        Ok(match self.selected_storage(observation)? {
            Some((StorageProjection::Carrier(selected), remaining)) if *selected == payload => {
                Some(remaining)
            }
            None if observation == Observation::Stored => Some(Observation::Stored),
            _ => None,
        })
    }

    /// A carrier pattern exposes a one-field tuple, while the carrier stores
    /// the field itself. Apply the outer case after removing that tuple step.
    pub(super) fn carrier_pattern_payload(
        &self,
        observation: Observation,
    ) -> Result<Option<Observation>, FinalSemanticAnalysisError> {
        Ok(match self.selected_storage(observation)? {
            Some((
                StorageProjection::Element {
                    family: PositionalStorage::Tuple,
                    ordinal: 0,
                },
                remaining,
            )) => Some(remaining),
            None if observation == Observation::Stored => Some(observation),
            _ => None,
        })
    }

    pub(super) fn next(&mut self) -> Result<Option<ValueOrigin>, FinalSemanticAnalysisError> {
        let Some(origin) = self.queue.pop_front() else {
            return Ok(None);
        };
        let witness = self
            .witnesses
            .get_mut(&origin)
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        witness.queued = false;
        Ok(Some(origin))
    }

    /// Returns the dependencies known so far and subscribes the consumer to
    /// new dependencies. A direct borrow supersedes every formal dependency.
    pub(super) fn demand(
        &mut self,
        provider: ValueOrigin,
        consumer: ValueOrigin,
        receiver: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<BorrowDependencies, FinalSemanticAnalysisError> {
        receiver.charge(1)?;
        let witness = match self.witnesses.entry(provider) {
            Entry::Vacant(entry) => {
                self.queue.push_back(provider);
                entry.insert(Witness {
                    queued: true,
                    ..Witness::default()
                })
            }
            Entry::Occupied(entry) => entry.into_mut(),
        };
        if let BorrowDependencies::Conditional { parameters, .. } = &witness.dependencies {
            receiver.charge(
                u64::try_from(parameters.len())
                    .map_err(|_| FinalSemanticAnalysisError::AccountingOverflow)?,
            )?;
            witness.consumers.insert(consumer);
        }
        Ok(witness.dependencies.clone())
    }

    pub(super) fn root_dependencies(&self) -> &BorrowDependencies {
        &self.witnesses[&self.root].dependencies
    }

    pub(super) fn record(
        &mut self,
        origin: ValueOrigin,
        dependencies: BorrowDependencies,
        receiver: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let witness = self
            .witnesses
            .get_mut(&origin)
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        if !witness.dependencies.include(dependencies) {
            return Ok(());
        }
        let borrowed = witness.dependencies.is_borrowed();
        let consumers = std::mem::take(&mut witness.consumers);
        for &consumer in &consumers {
            receiver.charge(1)?;
            let downstream = self
                .witnesses
                .get_mut(&consumer)
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            if !downstream.dependencies.is_borrowed() && !downstream.queued {
                downstream.queued = true;
                self.queue.push_back(consumer);
            }
        }
        if !borrowed {
            self.witnesses
                .get_mut(&origin)
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?
                .consumers = consumers;
        }
        Ok(())
    }
}
