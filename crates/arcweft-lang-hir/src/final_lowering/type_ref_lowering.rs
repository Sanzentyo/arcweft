//! Direct attached `TypeRef` lowering into the final qualified type arena.

use std::collections::BTreeMap;
use std::ops::ControlFlow;

use arcweft_lang_syntax::attachment::{AttachedTypeChild, AttachedTypeRefNode};
use arcweft_lang_syntax::reference::{BorrowKind, ReferenceType, RegionSyntax};
use arcweft_lang_syntax::types::{
    TraitBound, TypeEffectRow, TypeRef, TypeRefComponentRole, TypeRefNodeStep, TypeRefRegionPart,
};

use crate::arena::ArenaReservation;
use crate::diagnostic::{HirRecoveryDiagnostic, HirRecoveryPrimary};
use crate::expr::{HirBorrowKind, HirPoisonState, HirRecoveryIssue};
use crate::identity::{HirLimit, ScopeId, SyntheticKey, SyntheticOwner, SyntheticRole, TypeId};
use crate::leaf::{HirElidedRegion, HirName, HirRegionName, HirTypeRegion, HirTypeRegionIssue};
use crate::lowering::{HirInvariantFailure, HirLowerFailure};
use crate::source_index::{
    HirSourceQuery, HirSourceSite, HirTypeRegionSourcePart, HirTypeSourceRole,
};
use crate::type_ref::{
    HirAssociatedTypeBinding, HirEffectName, HirFunctionType, HirGenericType, HirGenericTypeIssue,
    HirProjectionType, HirReferenceType, HirTraitBoundType, HirType, HirTypeEffectRow,
    HirTypeError, HirTypeKind,
};

use super::path_projection::project_type_path;
use super::{StagedHirModuleTransaction, require_limit};

/// Source-backed and candidate-only types share the same traversal and arena
/// semantics. Only identity allocation, syntax edges and evidence differ.
pub(super) trait TypeTreeNode: Sized {
    type Keys;

    fn reserve(
        &self,
        tx: &mut StagedHirModuleTransaction<'_>,
        keys: &mut Self::Keys,
    ) -> Result<ArenaReservation<TypeId>, HirLowerFailure>;

    fn edges(&self) -> Result<Vec<(TypeRefNodeStep, Self)>, HirLowerFailure>;

    fn semantic_type(&self) -> Result<&TypeRef, HirLowerFailure>;

    fn stage_source(
        &self,
        tx: &mut StagedHirModuleTransaction<'_>,
        owner: TypeId,
        payload: &HirType,
    ) -> Result<(), HirLowerFailure>;
}

impl TypeTreeNode for AttachedTypeRefNode {
    type Keys = ();

    fn reserve(
        &self,
        tx: &mut StagedHirModuleTransaction<'_>,
        _keys: &mut (),
    ) -> Result<ArenaReservation<TypeId>, HirLowerFailure> {
        if self.snapshot_id() != tx.request.source().snapshot_id() {
            return Err(HirLowerFailure::StaleSource {
                current: tx.request.source().snapshot_id().clone(),
                supplied: self.snapshot_id().clone(),
            });
        }
        let source_span = self.whole_source_span();
        if source_span.source() != tx.request.source().document().identity() {
            return Err(HirLowerFailure::SourceIdentityMismatch {
                expected: tx.request.source().document().identity().clone(),
                actual: source_span.source().clone(),
            });
        }
        Ok(tx.arenas.types().reserve_source(
            &mut tx.slots,
            self.id(),
            HirSourceSite::Span(source_span),
        )?)
    }

    fn edges(&self) -> Result<Vec<(TypeRefNodeStep, Self)>, HirLowerFailure> {
        let children = self
            .children()
            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
        Ok(children
            .into_iter()
            .map(AttachedTypeChild::into_parts)
            .collect())
    }

    fn semantic_type(&self) -> Result<&TypeRef, HirLowerFailure> {
        Ok(self.value())
    }

    fn stage_source(
        &self,
        tx: &mut StagedHirModuleTransaction<'_>,
        owner: TypeId,
        payload: &HirType,
    ) -> Result<(), HirLowerFailure> {
        tx.source_components
            .stage_attached_type(tx.request.source(), owner, self)?;
        if let HirPoisonState::Poisoned(recovery) = payload.state() {
            let (component, role) = match recovery {
                HirRecoveryIssue::InvalidType(_) => {
                    (TypeRefComponentRole::Recovery, HirTypeSourceRole::Recovery)
                }
                HirRecoveryIssue::InvalidTypeRegion(HirTypeRegionIssue::InvalidNamedRegion) => (
                    TypeRefComponentRole::Region(TypeRefRegionPart::NamedName),
                    HirTypeSourceRole::Region(HirTypeRegionSourcePart::NamedName),
                ),
                _ => return Err(HirInvariantFailure::InvalidArenaCommit.into()),
            };
            let primary_span = self
                .component(component)
                .ok_or(HirInvariantFailure::InvalidSourceIndex)?;
            let primary_site =
                HirSourceSite::from_attached_span(tx.request.source().document(), &primary_span)
                    .map_err(|_| HirInvariantFailure::InvalidSourceIndex)?;
            tx.stage_recovery_diagnostic(HirRecoveryDiagnostic::new(
                SyntheticOwner::Type(owner),
                HirRecoveryPrimary::query(HirSourceQuery::Type { owner, role }),
                primary_site,
            ));
        }

        Ok(())
    }
}

struct PendingType<N> {
    node: N,
    reservation: ArenaReservation<TypeId>,
    remaining: std::vec::IntoIter<(TypeRefNodeStep, N)>,
    children: BTreeMap<TypeRefNodeStep, TypeId>,
}

impl<N> PendingType<N> {
    fn record(&mut self, step: TypeRefNodeStep, id: TypeId) -> Result<(), HirLowerFailure> {
        if self.children.insert(step, id).is_some() {
            return Err(HirInvariantFailure::InvalidArenaCommit.into());
        }
        Ok(())
    }
}

impl StagedHirModuleTransaction<'_> {
    /// Lowers the attached type with every nested ID, source role and elided
    /// region in this transaction. Failure invalidates all staged slots.
    pub(crate) fn lower_attached_type(
        &mut self,
        attached: &AttachedTypeRefNode,
        scope: ScopeId,
    ) -> Result<TypeId, HirLowerFailure> {
        self.lower_type_tree(attached.clone(), scope, &mut ())
            .inspect_err(|_| self.slots.poison())
    }

    /// Reserve owners in source preorder and finalize them after the last child.
    /// A retained type already has a checked payload and needs no traversal frame.
    pub(super) fn lower_type_tree<N: TypeTreeNode>(
        &mut self,
        root: N,
        scope: ScopeId,
        keys: &mut N::Keys,
    ) -> Result<TypeId, HirLowerFailure> {
        let mut current = match self.begin_type(root, scope, keys)? {
            ControlFlow::Break(retained) => return Ok(retained),
            ControlFlow::Continue(frame) => frame,
        };
        let mut parents = Vec::new();
        loop {
            if let Some((step, child)) = current.remaining.next() {
                match self.begin_type(child, scope, keys)? {
                    ControlFlow::Break(retained) => current.record(step, retained)?,
                    ControlFlow::Continue(next) => {
                        parents.push((current, step));
                        current = next;
                    }
                }
                continue;
            }
            let owner = current.reservation.id();
            let (kind, state) =
                self.project_type(owner, current.node.semantic_type()?, &current.children)?;
            let payload = HirType::try_new(owner, kind, scope, state, self)
                .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
            current.node.stage_source(self, owner, &payload)?;
            let id = self
                .arenas
                .types()
                .finalize(&mut self.slots, current.reservation, payload)?;
            let Some((mut parent, step)) = parents.pop() else {
                return Ok(id);
            };
            parent.record(step, id)?;
            current = parent;
        }
    }

    fn begin_type<N: TypeTreeNode>(
        &mut self,
        node: N,
        scope: ScopeId,
        keys: &mut N::Keys,
    ) -> Result<ControlFlow<TypeId, PendingType<N>>, HirLowerFailure> {
        let reservation = node.reserve(self, keys)?;
        if !reservation.is_first_touch() {
            let owner = reservation.id();
            let retained = self.arenas.types().resolve_staged(&self.slots, owner)?;
            if retained.scope() != scope {
                return Err(HirInvariantFailure::InvalidArenaCommit.into());
            }
            return Ok(ControlFlow::Break(owner));
        }
        let remaining = node.edges()?.into_iter();
        Ok(ControlFlow::Continue(PendingType {
            node,
            reservation,
            remaining,
            children: BTreeMap::new(),
        }))
    }

    fn project_type(
        &mut self,
        owner: TypeId,
        value: &TypeRef,
        children: &BTreeMap<TypeRefNodeStep, TypeId>,
    ) -> Result<(HirTypeKind, HirPoisonState), HirLowerFailure> {
        let clean = HirPoisonState::Clean;
        let kind = match value {
            TypeRef::Never => HirTypeKind::Never,
            TypeRef::ConstInt(value) => HirTypeKind::ConstInt(*value),
            TypeRef::Path(path) => HirTypeKind::Path(project_type_path(path)?),
            TypeRef::Tuple(elements) => HirTypeKind::Tuple(Self::indexed_children(
                children,
                elements.len(),
                TypeRefNodeStep::TupleItem,
            )?),
            TypeRef::Function {
                params, effects, ..
            } => HirTypeKind::Function(Self::project_function_type(
                params.len(),
                effects.as_ref(),
                children,
            )?),
            TypeRef::Choice(alternatives) => HirTypeKind::Choice(Self::indexed_children(
                children,
                alternatives.len(),
                TypeRefNodeStep::ChoiceAlternative,
            )?),
            TypeRef::Generic { base, args } => HirTypeKind::Generic(HirGenericType::new(
                project_type_path(base)?,
                Self::indexed_children(children, args.len(), TypeRefNodeStep::GenericArgument)?,
            )),
            TypeRef::TraitBound(bound) => {
                HirTypeKind::TraitBound(Self::project_trait_bound(bound, children)?)
            }
            TypeRef::Projection { assoc, .. } => HirTypeKind::Projection(HirProjectionType::new(
                Self::required_child(children, TypeRefNodeStep::ProjectionSubject)?,
                Self::project_name(assoc.as_str())?,
            )),
            TypeRef::Reference(reference) => {
                let (reference, state) = self.project_reference_type(owner, reference, children)?;
                return Ok((HirTypeKind::Reference(reference), state));
            }
            TypeRef::Slice(_) => {
                HirTypeKind::Slice(Self::required_child(children, TypeRefNodeStep::SliceItem)?)
            }
            TypeRef::Recovery(_) => {
                let issue = HirGenericTypeIssue::UnclassifiedSyntax;
                return Ok((
                    HirTypeKind::Recovery(HirTypeError::new(issue)),
                    HirPoisonState::Poisoned(HirRecoveryIssue::InvalidType(issue)),
                ));
            }
        };
        Ok((kind, clean))
    }

    fn project_function_type(
        parameter_count: usize,
        effects: Option<&TypeEffectRow>,
        children: &BTreeMap<TypeRefNodeStep, TypeId>,
    ) -> Result<HirFunctionType, HirLowerFailure> {
        let parameters = Self::indexed_children(
            children,
            parameter_count,
            TypeRefNodeStep::FunctionParameter,
        )?;
        let return_type = Self::required_child(children, TypeRefNodeStep::FunctionReturn)?;
        let effects = effects
            .map(|row| {
                row.effects()
                    .iter()
                    .map(|effect| Self::project_effect_name(effect.as_str()))
                    .collect::<Result<Vec<_>, HirLowerFailure>>()
                    .map(HirTypeEffectRow::new)
            })
            .transpose()?;
        Ok(HirFunctionType::new(parameters, return_type, effects))
    }

    fn project_trait_bound(
        bound: &TraitBound,
        children: &BTreeMap<TypeRefNodeStep, TypeId>,
    ) -> Result<HirTraitBoundType, HirLowerFailure> {
        let arguments =
            Self::indexed_children(children, bound.args().len(), TypeRefNodeStep::TraitArgument)?;
        let associated = bound
            .associated()
            .iter()
            .enumerate()
            .map(|(index, binding)| {
                let ordinal =
                    u16::try_from(index).map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
                Ok(HirAssociatedTypeBinding::new(
                    Self::project_name(binding.name().as_str())?,
                    Self::required_child(children, TypeRefNodeStep::AssociatedBinding(ordinal))?,
                ))
            })
            .collect::<Result<Vec<_>, HirLowerFailure>>()?
            .into_boxed_slice();
        Ok(HirTraitBoundType::new(
            project_type_path(bound.path())?,
            arguments,
            associated,
        ))
    }

    fn project_reference_type(
        &mut self,
        owner: TypeId,
        reference: &ReferenceType,
        children: &BTreeMap<TypeRefNodeStep, TypeId>,
    ) -> Result<(HirReferenceType, HirPoisonState), HirLowerFailure> {
        let referent = Self::required_child(children, TypeRefNodeStep::ReferenceReferent)?;
        let (region, state) = match reference.region() {
            RegionSyntax::Named { name, .. } => {
                require_limit(HirLimit::NameBytes, name.name().len())?;
                match HirName::try_new(name.name().into()) {
                    Ok(name) => (
                        Some(HirTypeRegion::named(HirRegionName::new(name))),
                        HirPoisonState::Clean,
                    ),
                    Err(_) => (
                        None,
                        HirPoisonState::Poisoned(HirRecoveryIssue::InvalidTypeRegion(
                            HirTypeRegionIssue::InvalidNamedRegion,
                        )),
                    ),
                }
            }
            RegionSyntax::Elided { .. } => {
                let key = SyntheticKey::try_new(
                    SyntheticOwner::Type(owner),
                    SyntheticRole::ElidedRegion,
                    0,
                )
                .map_err(|_| HirInvariantFailure::InvalidSlotCommit)?;
                self.slots.stage_elided_region_key(key)?;
                (
                    Some(HirTypeRegion::elided(
                        HirElidedRegion::try_new(owner, key)
                            .map_err(|_| HirInvariantFailure::InvalidArenaCommit)?,
                    )),
                    HirPoisonState::Clean,
                )
            }
        };
        let kind = match reference.kind() {
            BorrowKind::Shared => HirBorrowKind::Shared,
            BorrowKind::Mutable => HirBorrowKind::Mutable,
        };
        Ok((HirReferenceType::new(kind, region, referent), state))
    }

    fn project_name(value: &str) -> Result<HirName, HirLowerFailure> {
        require_limit(HirLimit::NameBytes, value.len())?;
        HirName::try_new(value.into()).map_err(|_| HirInvariantFailure::InvalidArenaCommit.into())
    }

    fn project_effect_name(value: &str) -> Result<HirEffectName, HirLowerFailure> {
        require_limit(HirLimit::NameBytes, value.len())?;
        HirEffectName::try_new(value).map_err(|_| HirInvariantFailure::InvalidArenaCommit.into())
    }

    fn indexed_children(
        children: &BTreeMap<TypeRefNodeStep, TypeId>,
        len: usize,
        step: fn(u16) -> TypeRefNodeStep,
    ) -> Result<Box<[TypeId]>, HirLowerFailure> {
        (0..len)
            .map(|index| {
                let index =
                    u16::try_from(index).map_err(|_| HirInvariantFailure::InvalidArenaCommit)?;
                Self::required_child(children, step(index))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Vec::into_boxed_slice)
    }

    fn required_child(
        children: &BTreeMap<TypeRefNodeStep, TypeId>,
        step: TypeRefNodeStep,
    ) -> Result<TypeId, HirLowerFailure> {
        children
            .get(&step)
            .copied()
            .ok_or_else(|| HirInvariantFailure::InvalidArenaCommit.into())
    }
}

#[cfg(test)]
#[path = "type_ref_lowering/tests.rs"]
mod tests;
