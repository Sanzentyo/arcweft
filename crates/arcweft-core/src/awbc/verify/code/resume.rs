//! Resume obligations are a projection of the converged verifier state.
//! The final walk visits each block in table order, then each instruction in
//! execution order, including the position immediately before the terminator.

use super::{AwbcFrameLayout, AwbcScopeId, AwbcVerifyError, CopyProof, FlowState};
use crate::awbc::fiber::{FiberCursor, FiberScope};
use crate::awbc::verify::RetainedScopeContour;
use std::collections::BTreeMap;

/// Includes the block even for adjacent empty blocks sharing an instruction range.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Position {
    block: usize,
    offset: u32,
}

impl From<FiberCursor> for Position {
    fn from(cursor: FiberCursor) -> Self {
        Self {
            block: cursor.block.index(),
            offset: cursor.instruction_offset,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LexicalScope {
    depth: usize,
    innermost: AwbcScopeId,
}

#[derive(Clone, Debug)]
struct Changes<T>(Vec<(Position, Option<T>)>);

impl<T> Default for Changes<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Changes<T> {
    fn at(&self, position: Position) -> Option<&T> {
        let end = self.0.partition_point(|(start, _)| *start <= position);
        self.0[..end].last()?.1.as_ref()
    }
}

impl<T: Clone + PartialEq> Changes<T> {
    fn observe(
        &mut self,
        position: Position,
        value: Option<&T>,
        remaining: &mut ResumeBudget,
        descendants: impl FnOnce(&T, &mut ResumeBudget) -> Result<(), AwbcVerifyError>,
    ) -> Result<(), AwbcVerifyError> {
        if self.0.last().and_then(|(_, prior)| prior.as_ref()) == value {
            return Ok(());
        }
        remaining.consume()?;
        if let Some(value) = value {
            descendants(value, remaining)?;
        }
        self.0.push((position, value.cloned()));
        Ok(())
    }
}

/// Bounds the whole executable before retaining any changes or nested shapes.
/// Repeated observations of the same obligation do not consume an entry.
pub(in crate::awbc::verify) struct ResumeBudget(pub(in crate::awbc::verify) usize);

impl ResumeBudget {
    fn consume(&mut self) -> Result<(), AwbcVerifyError> {
        self.0 = self
            .0
            .checked_sub(1)
            .ok_or(AwbcVerifyError::BudgetExceeded {
                budget: "resume_proof_nodes",
            })?;
        Ok(())
    }
}

impl CopyProof {
    fn charge_descendants(&self, remaining: &mut ResumeBudget) -> Result<(), AwbcVerifyError> {
        let children = match self {
            Self::Copyable | Self::Affine | Self::Variant { payload: None, .. } => return Ok(()),
            Self::Tuple(children)
            | Self::Record(children)
            | Self::Sequence(children)
            | Self::Function(children) => children.as_slice(),
            Self::Variant {
                payload: Some(child),
                ..
            }
            | Self::UniformSequence(child) => std::slice::from_ref(child.as_ref()),
        };
        for child in children {
            remaining.consume()?;
            child.charge_descendants(remaining)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::awbc::verify) struct FunctionResume {
    copies: BTreeMap<usize, Changes<CopyProof>>,
    scopes: Changes<LexicalScope>,
}

impl FunctionResume {
    pub(super) fn observe(
        &mut self,
        block: usize,
        offset: u32,
        state: &mut FlowState,
        static_copy: &[bool],
        remaining: &mut ResumeBudget,
    ) -> Result<(), AwbcVerifyError> {
        let position = Position { block, offset };
        let scope = state.scopes.last().map(|&innermost| LexicalScope {
            depth: state.scopes.len(),
            innermost,
        });
        self.scopes
            .observe(position, scope.as_ref(), remaining, |_, _| Ok(()))?;
        state.copy_proofs.visit_writes(|slot, proof| {
            if static_copy[slot] {
                return Ok(());
            }
            let retained = proof.requires_retained_check().then_some(proof);
            let changes = if retained.is_some() {
                self.copies.entry(slot).or_default()
            } else if let Some(changes) = self.copies.get_mut(&slot) {
                changes
            } else {
                return Ok(());
            };
            changes.observe(position, retained, remaining, CopyProof::charge_descendants)
        })
    }

    pub(in crate::awbc::verify) fn copy_at(
        &self,
        cursor: FiberCursor,
        slot: usize,
    ) -> Option<&CopyProof> {
        self.copies.get(&slot)?.at(cursor.into())
    }

    pub(in crate::awbc::verify) fn matches_scopes<V, G>(
        &self,
        cursor: FiberCursor,
        layout: &AwbcFrameLayout,
        scopes: &[FiberScope<V, G>],
        contour: RetainedScopeContour,
    ) -> bool {
        // Every entered scope has one verified lexical parent. Following that
        // chain checks the full stack without retaining every prefix separately.
        let Some(expected) = self.scopes.at(cursor.into()) else {
            return scopes.is_empty();
        };
        if scopes.len() > expected.depth
            || (contour == RetainedScopeContour::Executing && scopes.len() != expected.depth)
        {
            return false;
        }
        let mut next = Some(expected.innermost);
        for depth in (0..expected.depth).rev() {
            let Some(id) = next else { return false };
            if scopes.get(depth).is_some_and(|actual| actual.id != id) {
                return false;
            }
            next = layout.scopes[id.index()].parent;
        }
        next.is_none()
    }
}
