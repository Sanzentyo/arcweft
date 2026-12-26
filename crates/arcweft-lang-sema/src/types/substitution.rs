//! Declaration-owned generic substitution for semantic types.

use std::collections::BTreeMap;

use super::{
    GenericTypeParameterId, GenericTypeReference, TypeKind,
    constraints::TypeConstraintShape as Shape, structural_projection::TypeStep,
};

/// One call-site instantiation of declaration-owned generic type parameters.
///
/// Inference observes already checked argument types and only commits a set of
/// bindings when every repeated generic identity remains consistent. Source
/// spellings never participate in the lookup.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct TypeParameterSubstitutions {
    bindings: BTreeMap<GenericTypeParameterId, TypeKind>,
}

impl TypeParameterSubstitutions {
    /// Closed declaration bindings selected for one project impl instance.
    pub(crate) fn bindings(&self) -> impl Iterator<Item = (&GenericTypeParameterId, &TypeKind)> {
        self.bindings.iter()
    }
    /// Infer only comparable arguments. Unrelated outer constructors and
    /// unresolved inputs are diagnosed by compatibility, not by inference.
    /// A disagreement cannot publish a partial binding.
    pub(crate) fn observe(&mut self, declared: &TypeKind, actual: &TypeKind) -> bool {
        let mut pending = vec![(declared, actual)];
        let mut additions = BTreeMap::new();
        while let Some((declared, actual)) = pending.pop() {
            if declared.is_unresolved_for_compatibility()
                || actual.is_unresolved_for_compatibility()
            {
                continue;
            }
            if let TypeKind::GenericParam(parameter) = declared {
                if let GenericTypeReference::Free(parameter) = parameter {
                    if let Some(bound) = self
                        .bindings
                        .get(parameter)
                        .or_else(|| additions.get(parameter))
                    {
                        if bound != actual {
                            return false;
                        }
                    } else {
                        additions.insert(parameter.clone(), actual.clone());
                    }
                } else if declared != actual {
                    return false;
                }
                continue;
            }
            let lhs = declared.constraint_shape();
            let rhs = actual.constraint_shape();
            match (lhs, rhs) {
                // Element inference is independent of array length and callable
                // effect arguments. Their own constraints are checked separately.
                (Shape::Array { .. }, Shape::Array { .. }) => {}
                (Shape::Function { params: left, .. }, Shape::Function { params: right, .. })
                | (Shape::Tuple(left), Shape::Tuple(right))
                | (Shape::Choice(left), Shape::Choice(right)) => {
                    if left.len() != right.len() {
                        return false;
                    }
                }
                (
                    Shape::Nominal {
                        nominal: left,
                        arguments: a,
                    },
                    Shape::Nominal {
                        nominal: right,
                        arguments: b,
                    },
                ) if left.same_owner(right) => {
                    if a.len() != b.len() {
                        return false;
                    }
                }
                (Shape::Payload(left), Shape::Payload(right)) => {
                    if !left.has_same_header(right) {
                        return false;
                    }
                }
                (Shape::Unresolved(_), Shape::Unresolved(_)) => {
                    if !matches!((declared,actual),
                        (TypeKind::Projection{trait_name:left,assoc:a,..}, TypeKind::Projection{trait_name:right,assoc:b,..})
                        if left==right && a==b
                    ) {
                        continue;
                    }
                }
                _ if !lhs.same_header(rhs) => continue,
                _ => {}
            }
            let start = pending.len();
            pending.extend(lhs.children().zip(rhs.children()));
            pending[start..].reverse();
        }
        self.bindings.extend(additions);
        true
    }

    /// Applies all call-site bindings to a semantic type.
    pub(crate) fn apply(&self, ty: &TypeKind) -> TypeKind {
        ty.substitute_type_parameters(&self.bindings)
    }

    /// Applies the known bindings only when the resulting type is concrete.
    ///
    /// Contextual expression checking must not treat an unbound declaration
    /// parameter as a value type. Once every parameter in the shape is bound,
    /// however, the specialized declaration type is the authoritative expected
    /// type for literals and other context-sensitive expressions.
    pub(crate) fn apply_resolved(&self, ty: &TypeKind) -> Option<TypeKind> {
        let applied = self.apply(ty);
        (!contains_generic_parameter(&applied)).then_some(applied)
    }
}

pub(crate) fn contains_generic_parameter(ty: &TypeKind) -> bool {
    ty.structural_types()
        .any(|node| matches!(node, TypeKind::GenericParam(GenericTypeReference::Free(_))))
}

impl TypeKind {
    /// Substitute declaration identities once. A replacement's own generic
    /// references belong to the input of a subsequent substitution.
    pub(crate) fn substitute_type_parameters(
        &self,
        substitutions: &BTreeMap<GenericTypeParameterId, TypeKind>,
    ) -> Self {
        let mut completed = Vec::new();
        for step in self.structural_steps() {
            let TypeStep::Leave { ty, arity } = step else {
                continue;
            };
            if let Self::GenericParam(GenericTypeReference::Free(parameter)) = ty
                && let Some(bound) = substitutions.get(parameter)
            {
                completed.push(bound.clone());
                continue;
            }
            let children = completed.split_off(completed.len() - arity);
            completed.push(ty.constraint_shape().rebuild(children));
        }
        completed.pop().expect("one root in a structural traversal")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DetachedGenericOwnerId, GenericParameterOwnerId};

    #[test]
    fn presentation_items_participate_in_inference_without_losing_handle_ownership() {
        use crate::types::{HandleState, LifetimeScopeKind, TypeGenericUseCollector};
        use arcweft_interaction_model::presentation::PresentationResourceKind;

        let parameter = GenericTypeParameterId::new(
            GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(72)),
            0,
        );
        let wrap = |item| TypeKind::Handle {
            item: Box::new(TypeKind::SlotRef(Box::new(item))),
            lifetime: LifetimeScopeKind::parse("presentation_scope").unwrap(),
            state: HandleState::Live,
            must_drop: true,
        };
        let declared = wrap(TypeKind::generic_parameter(parameter.clone()));
        let actual = wrap(TypeKind::PresentationResource(
            PresentationResourceKind::Background,
        ));
        assert_eq!(
            TypeGenericUseCollector::collect(&declared)
                .unwrap()
                .types()
                .len(),
            1
        );
        let mut substitutions = TypeParameterSubstitutions::default();
        assert_eq!(substitutions.apply_resolved(&declared), None);
        assert!(substitutions.observe(&declared, &actual));
        assert_eq!(
            substitutions.apply_resolved(&declared),
            Some(actual.clone())
        );
        assert_eq!(
            substitutions.apply(&TypeKind::generic_parameter(parameter)),
            TypeKind::PresentationResource(PresentationResourceKind::Background)
        );
        assert!(
            TypeGenericUseCollector::collect(&actual)
                .unwrap()
                .types()
                .is_empty()
        );
    }

    #[test]
    fn data_shape_and_vector_bind_the_same_type_without_partial_publication() {
        use crate::{callable::VectorDimensions, types::FixedVectorType};
        let owner = GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(12));
        let variable = TypeKind::generic_parameter(GenericTypeParameterId::new(owner, 0));
        let nested = |data, component| {
            TypeKind::Tuple(vec![
                TypeKind::DataShape(Box::new(TypeKind::Probe(Box::new(data)))),
                TypeKind::FixedVector(FixedVectorType::new(VectorDimensions::Two, component)),
            ])
        };
        let declared = nested(variable.clone(), variable);
        let actual = nested(
            TypeKind::Float(arcweft_primitives::float::FloatFormat::F16),
            TypeKind::Float(arcweft_primitives::float::FloatFormat::F16),
        );
        let mut substitutions = TypeParameterSubstitutions::default();
        assert!(!substitutions.observe(
            &declared,
            &nested(
                TypeKind::Float(arcweft_primitives::float::FloatFormat::F16),
                TypeKind::Float(arcweft_primitives::float::FloatFormat::F32)
            )
        ));
        assert_eq!(substitutions.bindings().count(), 0);
        assert!(substitutions.observe(&declared, &actual));
        assert_eq!(substitutions.apply_resolved(&declared), Some(actual));
    }

    #[test]
    fn typed_identity_controls_recursive_substitution() {
        let owner = GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(7));
        let selected = GenericTypeParameterId::new(owner.clone(), 0);
        let untouched = GenericTypeParameterId::new(owner, 1);
        let ty = TypeKind::Result {
            ok: Box::new(TypeKind::Vec(Box::new(TypeKind::generic_parameter(
                selected.clone(),
            )))),
            error: Box::new(TypeKind::generic_parameter(untouched.clone())),
        };
        let substitutions = BTreeMap::from([(selected, TypeKind::String)]);

        assert_eq!(
            ty.substitute_type_parameters(&substitutions),
            TypeKind::Result {
                ok: Box::new(TypeKind::Vec(Box::new(TypeKind::String))),
                error: Box::new(TypeKind::generic_parameter(untouched)),
            }
        );
    }

    #[test]
    fn observation_specializes_a_nested_result_error() {
        let owner = GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(11));
        let error = GenericTypeParameterId::new(owner, 0);
        let declared = TypeKind::Result {
            ok: Box::new(TypeKind::I64),
            error: Box::new(TypeKind::generic_parameter(error.clone())),
        };
        let actual = TypeKind::Result {
            ok: Box::new(TypeKind::I64),
            error: Box::new(TypeKind::String),
        };
        let mut substitutions = TypeParameterSubstitutions::default();

        assert!(substitutions.observe(&declared, &actual));
        assert_eq!(
            substitutions.apply(&TypeKind::generic_parameter(error)),
            TypeKind::String
        );
    }

    #[test]
    fn conflicting_observation_does_not_commit_partial_bindings() {
        let owner = GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(12));
        let item = GenericTypeParameterId::new(owner.clone(), 0);
        let error = GenericTypeParameterId::new(owner, 1);
        let mut substitutions = TypeParameterSubstitutions::default();
        assert!(substitutions.observe(&TypeKind::generic_parameter(item.clone()), &TypeKind::I64));

        let declared = TypeKind::Tuple(vec![
            TypeKind::generic_parameter(error.clone()),
            TypeKind::generic_parameter(item.clone()),
        ]);
        let actual = TypeKind::Tuple(vec![TypeKind::Bool, TypeKind::String]);
        assert!(!substitutions.observe(&declared, &actual));

        assert_eq!(
            substitutions.apply(&TypeKind::generic_parameter(item)),
            TypeKind::I64
        );
        assert_eq!(
            substitutions.apply(&TypeKind::generic_parameter(error.clone())),
            TypeKind::generic_parameter(error)
        );
    }

    #[test]
    fn resolved_application_only_exposes_concrete_expected_types() {
        let owner = GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(13));
        let item = GenericTypeParameterId::new(owner, 0);
        let declared = TypeKind::Option(Box::new(TypeKind::generic_parameter(item.clone())));
        let mut substitutions = TypeParameterSubstitutions::default();

        assert_eq!(
            substitutions.apply_resolved(&TypeKind::I64),
            Some(TypeKind::I64)
        );
        assert_eq!(substitutions.apply_resolved(&declared), None);
        assert!(substitutions.observe(&TypeKind::generic_parameter(item), &TypeKind::I64));
        assert_eq!(
            substitutions.apply_resolved(&declared),
            Some(TypeKind::Option(Box::new(TypeKind::I64)))
        );
    }
}
