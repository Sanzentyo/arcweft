//! Classify the stored parts of a promotion receiver's type.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use arcweft_lang_hir::{
    identity::TypeId,
    symbol::{
        ProjectSymbolTable,
        nominal::{
            ProjectNominalBody, ProjectNominalDeclaration, ProjectNominalDeclarationId,
            ProjectNominalVariantPayload,
        },
    },
};
use arcweft_source::SourceSpan;

use crate::{
    env::{
        EnumVariantPayload,
        nominal::AcceptedNominalId,
        rust_metadata::{
            AcceptedRustStructShape, AcceptedRustTypeMetadataCatalog, AcceptedRustTypeMetadataKind,
        },
    },
    final_analysis::{FinalSemanticAnalysisControl, FinalSemanticAnalysisError},
    nominal::NominalResolutionLimits,
    types::{
        ArrayLength, GenericParameterOwnerId, GenericTypeReference, ScopedType, TypeEffectDomain,
        TypeKind, TypeProjectionControl, TypeProjectionNodeKind,
    },
};

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::final_analysis::analyzer::lifetime_promotion) enum TypeStorage {
    #[default]
    Ordinary,
    /// The stored value can contain a callable. Its capture types come from
    /// the checked producer, outside the callable's signature.
    Callable,
    Borrowed,
}

/// A declaration may store a borrow or callable itself and may retain certain
/// type parameters. The summary stays finite as recursive arguments grow.
#[derive(Debug, Default, Eq, PartialEq)]
struct StoredType {
    direct: TypeStorage,
    parameters: BTreeSet<u16>,
}

impl StoredType {
    fn include(&mut self, other: Self) {
        self.direct = self.direct.max(other.direct);
        if self.direct == TypeStorage::Borrowed {
            self.parameters.clear();
        } else {
            self.parameters.extend(other.parameters);
        }
    }
}

#[derive(Default)]
struct DeclarationStorage {
    stored: StoredType,
    dependents: BTreeSet<NominalStorageOwner>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum NominalStorageOwner {
    Project(ProjectNominalDeclarationId),
    Rust(AcceptedNominalId),
}

/// Only type parameters and array lengths can change a body's stored shape.
/// Callable signatures are leaves here; their captured values have their own owners.
pub(super) trait BodyStorageSubstitution {
    fn project_reference(
        &self,
        reference: &GenericTypeReference,
        query: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<Option<ScopedType>, FinalSemanticAnalysisError>;

    fn is_empty_array(
        &self,
        length: &ArrayLength,
        query: &mut ReceiverBorrowQuery<'_>,
    ) -> Result<bool, FinalSemanticAnalysisError>;
}

#[derive(Clone, Copy)]
enum StorageScope<'a> {
    Value,
    Declaration(&'a NominalStorageOwner),
    Body(&'a dyn BodyStorageSubstitution),
}

pub(super) struct ReceiverBorrowQuery<'a> {
    symbols: &'a ProjectSymbolTable,
    rust_metadata: &'a AcceptedRustTypeMetadataCatalog,
    control: FinalSemanticAnalysisControl<'a>,
    source_span: &'a SourceSpan,
    remaining: u64,
    declarations: BTreeMap<NominalStorageOwner, DeclarationStorage>,
    pending: BTreeSet<NominalStorageOwner>,
}

impl TypeProjectionControl for ReceiverBorrowQuery<'_> {
    type Error = FinalSemanticAnalysisError;

    fn check(&mut self) -> Result<(), Self::Error> {
        self.control.check()
    }

    fn visit_node(&mut self, _: TypeProjectionNodeKind, depth: u64) -> Result<(), Self::Error> {
        if depth > u64::from(NominalResolutionLimits::PRODUCTION.recursive_type_depth()) {
            return Err(self.limit());
        }
        self.charge(1)
    }

    fn visit_binding(&mut self) -> Result<(), Self::Error> {
        self.charge(1)
    }
}

impl<'a> ReceiverBorrowQuery<'a> {
    pub(super) fn new(
        symbols: &'a ProjectSymbolTable,
        rust_metadata: &'a AcceptedRustTypeMetadataCatalog,
        control: FinalSemanticAnalysisControl<'a>,
        source_span: &'a SourceSpan,
    ) -> Self {
        Self {
            symbols,
            rust_metadata,
            control,
            source_span,
            remaining: NominalResolutionLimits::PRODUCTION.work_per_reference(),
            declarations: BTreeMap::new(),
            pending: BTreeSet::new(),
        }
    }

    pub(super) fn storage<D: TypeEffectDomain>(
        &mut self,
        root: &TypeKind<D>,
        types: &BTreeMap<TypeId, TypeKind>,
        substitution: Option<&dyn BodyStorageSubstitution>,
    ) -> Result<TypeStorage, FinalSemanticAnalysisError> {
        let scope = substitution.map_or(StorageScope::Value, StorageScope::Body);
        loop {
            let direct = self.inspect(root, scope, 1)?.direct;
            if direct == TypeStorage::Borrowed || self.pending.is_empty() {
                return Ok(direct);
            }
            // Each summary grows toward more retained parameters or a direct
            // borrow. Revisit only declarations that consumed a changed summary.
            // Reevaluating the root can discover newly retained arguments.
            while let Some(id) = self.pending.pop_first() {
                self.update_declaration(&id, types)?;
            }
        }
    }

    fn update_declaration(
        &mut self,
        id: &NominalStorageOwner,
        types: &BTreeMap<TypeId, TypeKind>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        self.charge(1)?;
        let computed = match id {
            NominalStorageOwner::Project(project) => {
                let declaration = self
                    .symbols
                    .nominal(project)
                    .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                self.inspect_project_declaration(id, declaration, types)?
            }
            NominalStorageOwner::Rust(rust) => {
                let declaration = self
                    .rust_metadata
                    .get(rust)
                    .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                self.inspect_rust_declaration(id, declaration.kind())?
            }
        };
        let row = self
            .declarations
            .get_mut(id)
            .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
        if row.stored != computed {
            row.stored = computed;
            let edges = u64::try_from(row.dependents.len()).map_err(|_| self.limit())?;
            self.charge(edges)?;
            self.pending
                .extend(self.declarations[id].dependents.iter().cloned());
        }
        Ok(())
    }

    pub(super) fn charge(&mut self, work: u64) -> Result<(), FinalSemanticAnalysisError> {
        self.control.check()?;
        self.remaining = self
            .remaining
            .checked_sub(work)
            .ok_or_else(|| self.limit())?;
        Ok(())
    }

    fn limit(&self) -> FinalSemanticAnalysisError {
        FinalSemanticAnalysisError::LifetimePromotionReceiverLimit {
            source_span: self.source_span.clone(),
        }
    }

    fn inspect_project_declaration(
        &mut self,
        owner: &NominalStorageOwner,
        declaration: &ProjectNominalDeclaration,
        types: &BTreeMap<TypeId, TypeKind>,
    ) -> Result<StoredType, FinalSemanticAnalysisError> {
        let mut stored = StoredType::default();
        match declaration.body() {
            ProjectNominalBody::Struct { fields } => {
                for field in fields {
                    self.include_member(&mut stored, owner, field.ty(), types)?;
                }
            }
            ProjectNominalBody::Enum { variants } => {
                for variant in variants {
                    self.charge(1)?;
                    match variant.payload() {
                        ProjectNominalVariantPayload::Unit => {}
                        ProjectNominalVariantPayload::Tuple(ty) => {
                            self.include_member(&mut stored, owner, *ty, types)?;
                        }
                        ProjectNominalVariantPayload::Record(fields) => {
                            for field in fields {
                                self.include_member(&mut stored, owner, field.ty(), types)?;
                            }
                        }
                    }
                }
            }
            ProjectNominalBody::TypeAlias { .. } => {
                return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
            }
        }
        Ok(stored)
    }

    fn include_member(
        &mut self,
        stored: &mut StoredType,
        owner: &NominalStorageOwner,
        ty: TypeId,
        types: &BTreeMap<TypeId, TypeKind>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        self.charge(1)?;
        if stored.direct != TypeStorage::Borrowed {
            let ty = types
                .get(&ty)
                .ok_or(FinalSemanticAnalysisError::TypeResolutionFailed { owner: ty })?;
            stored.include(self.inspect(ty, StorageScope::Declaration(owner), 1)?);
        }
        Ok(())
    }

    fn inspect_rust_declaration(
        &mut self,
        owner: &NominalStorageOwner,
        shape: &AcceptedRustTypeMetadataKind,
    ) -> Result<StoredType, FinalSemanticAnalysisError> {
        let scope = StorageScope::Declaration(owner);
        let mut stored = StoredType::default();
        let mut include = |this: &mut Self, ty| -> Result<(), FinalSemanticAnalysisError> {
            if stored.direct != TypeStorage::Borrowed {
                stored.include(this.inspect(ty, scope, 1)?);
            }
            Ok(())
        };
        match shape {
            AcceptedRustTypeMetadataKind::Struct { shape } => match shape {
                AcceptedRustStructShape::Unit => {}
                AcceptedRustStructShape::Tuple(items) => {
                    for ty in items {
                        include(self, ty)?;
                    }
                }
                AcceptedRustStructShape::Record(fields) => {
                    for field in fields {
                        include(self, field.ty())?;
                    }
                }
            },
            AcceptedRustTypeMetadataKind::Enum { variants } => {
                for variant in variants {
                    self.charge(1)?;
                    match variant.payload() {
                        EnumVariantPayload::Unit => {}
                        EnumVariantPayload::Tuple(items) => {
                            for ty in items {
                                include(self, ty)?;
                            }
                        }
                        EnumVariantPayload::Record(fields) => {
                            for field in fields {
                                include(self, field.ty())?;
                            }
                        }
                    }
                }
            }
            AcceptedRustTypeMetadataKind::Newtype { inner } => include(self, inner)?,
        }
        Ok(stored)
    }

    fn inspect_nominal_arguments<D: TypeEffectDomain>(
        &mut self,
        id: NominalStorageOwner,
        arguments: &[TypeKind<D>],
        scope: StorageScope<'_>,
        depth: u16,
    ) -> Result<StoredType, FinalSemanticAnalysisError> {
        let row = match self.declarations.entry(id.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                self.pending.insert(id);
                entry.insert(DeclarationStorage::default())
            }
        };
        if let StorageScope::Declaration(owner) = scope {
            row.dependents.insert(owner.clone());
        }
        let mut stored = StoredType {
            direct: row.stored.direct,
            ..StoredType::default()
        };
        if stored.direct != TypeStorage::Borrowed {
            let parameters = row.stored.parameters.iter().copied().collect::<Vec<_>>();
            for ordinal in parameters {
                let argument = arguments
                    .get(usize::from(ordinal))
                    .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                stored.include(self.inspect(argument, scope, depth)?);
                if stored.direct == TypeStorage::Borrowed {
                    break;
                }
            }
        }
        Ok(stored)
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive type storage projection"
    )]
    fn inspect<D: TypeEffectDomain>(
        &mut self,
        ty: &TypeKind<D>,
        scope: StorageScope<'_>,
        depth: u16,
    ) -> Result<StoredType, FinalSemanticAnalysisError> {
        self.charge(1)?;
        if depth > NominalResolutionLimits::PRODUCTION.recursive_type_depth() {
            return Err(self.limit());
        }
        let child = depth + 1;
        let mut stored = StoredType::default();
        match ty {
            TypeKind::BorrowRef { .. } | TypeKind::Slice(_) => {
                stored.direct = TypeStorage::Borrowed
            }
            TypeKind::Function { .. } => stored.direct = TypeStorage::Callable,
            TypeKind::GenericParam(reference) => match scope {
                StorageScope::Value => {}
                StorageScope::Declaration(owner) => {
                    if let Some(parameter) = reference.free_parameter()
                        && match (parameter.owner(), owner) {
                            (
                                GenericParameterOwnerId::Nominal(id),
                                NominalStorageOwner::Project(owner),
                            ) => id == owner,
                            (
                                GenericParameterOwnerId::AcceptedNominal(id),
                                NominalStorageOwner::Rust(owner),
                            ) => id == owner,
                            _ => false,
                        }
                    {
                        stored.parameters.insert(parameter.ordinal());
                    }
                }
                StorageScope::Body(substitution) => {
                    if let Some(projected) = substitution.project_reference(reference, self)? {
                        stored =
                            self.inspect(projected.view().value(), StorageScope::Value, depth)?;
                    }
                }
            },
            TypeKind::ProjectNominal(nominal) => {
                stored = self.inspect_nominal_arguments(
                    NominalStorageOwner::Project(nominal.declaration().clone()),
                    nominal.arguments(),
                    scope,
                    child,
                )?;
            }
            TypeKind::AcceptedNominal(nominal)
                if self.rust_metadata.get(nominal.declaration()).is_some() =>
            {
                stored = self.inspect_nominal_arguments(
                    NominalStorageOwner::Rust(nominal.declaration().clone()),
                    nominal.arguments(),
                    scope,
                    child,
                )?;
            }
            TypeKind::Array { item, len } => {
                let empty = match (len, scope) {
                    (ArrayLength::Const(0), _) => true,
                    (ArrayLength::Generic(_), StorageScope::Body(substitution)) => {
                        substitution.is_empty_array(len, self)?
                    }
                    _ => false,
                };
                if !empty {
                    stored = self.inspect(item, scope, child)?;
                }
            }
            TypeKind::Option(item)
            | TypeKind::Range(item)
            | TypeKind::Shared(item)
            | TypeKind::Traversal { source: item, .. }
            | TypeKind::Vec(item) => stored = self.inspect(item, scope, child)?,
            TypeKind::FixedVector(vector) => {
                stored = self.inspect(vector.component(), scope, child)?;
            }
            TypeKind::Map {
                key: first,
                value: second,
                ..
            }
            | TypeKind::Result {
                ok: first,
                error: second,
            } => {
                stored = self.inspect(first, scope, child)?;
                if stored.direct != TypeStorage::Borrowed {
                    stored.include(self.inspect(second, scope, child)?);
                }
            }
            TypeKind::Choice(items) | TypeKind::Tuple(items) => {
                for item in items {
                    stored.include(self.inspect(item, scope, child)?);
                    if stored.direct == TypeStorage::Borrowed {
                        break;
                    }
                }
            }
            TypeKind::VariantPayload(payload) => {
                for field in payload.stored_fields() {
                    stored.include(self.inspect(field, scope, child)?);
                    if stored.direct == TypeStorage::Borrowed {
                        break;
                    }
                }
            }
            // Result/signature types, handles and opaque types do not describe
            // their stored captures or resources. Their owner must supply that
            // evidence before an executable promotion can be admitted.
            TypeKind::Seq(_)
            | TypeKind::Stream { .. }
            | TypeKind::Parser { .. }
            | TypeKind::Need(_)
            | TypeKind::ThreadHandle(_)
            | TypeKind::Probe(_)
            | TypeKind::Handle { .. }
            | TypeKind::IteratorState { .. }
            | TypeKind::AcceptedNominal(_)
            | TypeKind::OpenNominal(_)
            | TypeKind::Named(_)
            | TypeKind::Projection { .. }
            | TypeKind::DialogueLine(_)
            | TypeKind::SlotRef(_)
            | TypeKind::Ref(_)
            | TypeKind::MetaType(_)
            | TypeKind::DataShape(_)
            | TypeKind::Error(_)
            | TypeKind::Bool
            | TypeKind::I8
            | TypeKind::I16
            | TypeKind::I32
            | TypeKind::I64
            | TypeKind::I128
            | TypeKind::ISize
            | TypeKind::U8
            | TypeKind::U16
            | TypeKind::U32
            | TypeKind::U64
            | TypeKind::U128
            | TypeKind::USize
            | TypeKind::F32
            | TypeKind::F64
            | TypeKind::String
            | TypeKind::Char
            | TypeKind::Bytes
            | TypeKind::TextCluster
            | TypeKind::Duration
            | TypeKind::Progress
            | TypeKind::DenseNumeric(_)
            | TypeKind::StageApi(_)
            | TypeKind::LineContext
            | TypeKind::StageActorHandle(_)
            | TypeKind::CueHandle
            | TypeKind::VoiceHandle
            | TypeKind::StatementIngress(_)
            | TypeKind::DisplayContext
            | TypeKind::DisplayError
            | TypeKind::DebugStatePath
            | TypeKind::ObservationFieldPath
            | TypeKind::Predicate
            | TypeKind::Observation
            | TypeKind::ObservedObject
            | TypeKind::AgentBBox
            | TypeKind::ActionName
            | TypeKind::ActionTarget
            | TypeKind::ActionResult
            | TypeKind::AgentValue
            | TypeKind::DataFormat
            | TypeKind::DataValue
            | TypeKind::DataError
            | TypeKind::DataErrorKind
            | TypeKind::DataPath
            | TypeKind::DataPathSegment
            | TypeKind::DataMapKind
            | TypeKind::AgentEntityMetadata
            | TypeKind::AgentSourceAnchor
            | TypeKind::AgentProjectGraphNeighborhood
            | TypeKind::AgentProjectGraphSymbol
            | TypeKind::AgentProjectGraphEdge
            | TypeKind::CaptureTarget
            | TypeKind::CaptureRef
            | TypeKind::AgentResource
            | TypeKind::AgentResourceBody
            | TypeKind::RagContextPack
            | TypeKind::AgentBuiltin(_)
            | TypeKind::PresentationResource(_)
            | TypeKind::CompileTimeCallable(_)
            | TypeKind::CompileTimeScalar(_)
            | TypeKind::CompileTimeStyle(_)
            | TypeKind::CompileTimeEnum(_)
            | TypeKind::CompileTimeFx(_)
            | TypeKind::CharacterPatch(_)
            | TypeKind::FocusPatch
            | TypeKind::CharacterDialogue(_)
            | TypeKind::ViewValue
            | TypeKind::CharacterNominal(_)
            | TypeKind::Unit
            | TypeKind::Never => {}
        }
        Ok(stored)
    }
}
