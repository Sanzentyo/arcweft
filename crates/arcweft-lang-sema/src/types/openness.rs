//! Queries on the complete semantic type, including nested nominal and
//! variant arguments. Constructor coverage belongs to the shared shape.

use super::{TypeEffectDomain, TypeKind};

impl<D: TypeEffectDomain> TypeKind<D> {
    /// A line operation may be consumed during line lowering, but must not
    /// escape through a container, capture, callable, or host payload.
    pub(crate) fn contains_dialogue_line_operation(&self) -> bool {
        self.structural_types()
            .any(|ty| matches!(ty, Self::DialogueLine(_)))
    }

    /// Suppress a dependent comparison only for an authoritative nominal
    /// resolution failure anywhere in the semantic type.
    pub(crate) fn contains_nominal_poison(&self) -> bool {
        self.structural_types()
            .any(|ty| matches!(ty, Self::Error(_)))
    }
}
