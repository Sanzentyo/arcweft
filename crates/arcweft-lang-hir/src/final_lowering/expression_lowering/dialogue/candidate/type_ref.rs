//! Candidate-only typed `TypeRef` lowering for E34 interpretations.

use arcweft_lang_syntax::attachment::AttachedCandidateNode;
use arcweft_lang_syntax::types::{TypeRef, TypeRefNodeStep};

use crate::arena::ArenaReservation;
use crate::final_lowering::{StagedHirModuleTransaction, type_ref_lowering::TypeTreeNode};
use crate::identity::{ScopeId, SyntheticOwner, TypeId};
use crate::lowering::{HirInvariantFailure, HirLowerFailure};
use crate::source_index::HirSourceSite;
use crate::type_ref::HirType;

use super::CandidateCursor;

impl StagedHirModuleTransaction<'_> {
    /// Lowers one parser-retained candidate type without assigning a syntax ID.
    ///
    /// Type ordinals are an independent preorder for the interpretation's
    /// `(SyntheticKey, HirIdKind::Type)` entries. The source-backed E34 owner
    /// and interpretation role stay identical to the candidate expressions.
    pub(crate) fn lower_candidate_type(
        &mut self,
        node: AttachedCandidateNode<'_>,
        scope: ScopeId,
        cursor: &mut CandidateCursor,
    ) -> Result<TypeId, HirLowerFailure> {
        self.lower_type_tree(node, scope, cursor)
    }
}

impl TypeTreeNode for AttachedCandidateNode<'_> {
    type Keys = CandidateCursor;

    fn reserve(
        &self,
        tx: &mut StagedHirModuleTransaction<'_>,
        cursor: &mut CandidateCursor,
    ) -> Result<ArenaReservation<TypeId>, HirLowerFailure> {
        let key = cursor.take_type_key()?;
        let source =
            HirSourceSite::from_attached_span(tx.request.source().document(), &self.source_span())
                .map_err(|_| HirInvariantFailure::InvalidSourceSpan)?;
        Ok(tx
            .arenas
            .types()
            .reserve_synthetic(&mut tx.slots, key, source)?)
    }

    fn edges(&self) -> Result<Vec<(TypeRefNodeStep, Self)>, HirLowerFailure> {
        Ok(self
            .direct_semantic_type_children()
            .map(|child| (child.step(), child.node()))
            .collect())
    }

    fn semantic_type(&self) -> Result<&TypeRef, HirLowerFailure> {
        Ok(self
            .type_projection()
            .ok_or(HirInvariantFailure::InvalidArenaCommit)?
            .value())
    }

    fn stage_source(
        &self,
        tx: &mut StagedHirModuleTransaction<'_>,
        owner: TypeId,
        payload: &HirType,
    ) -> Result<(), HirLowerFailure> {
        if payload.is_poisoned() {
            let site = HirSourceSite::from_attached_span(
                tx.request.source().document(),
                &self.source_span(),
            )
            .map_err(|_| HirInvariantFailure::InvalidSourceSpan)?;
            tx.stage_candidate_recovery_diagnostic(SyntheticOwner::Type(owner), site);
        }
        Ok(())
    }
}
