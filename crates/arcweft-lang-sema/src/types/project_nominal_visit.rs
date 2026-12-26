//! Exhaustive traversal of project-nominal occurrences in semantic types.

use super::{ProjectNominalType, ScopedTypeView, TypeKind, structural_projection::TypeStep};

/// Visits every project nominal and all nested type arguments in source-owned
/// semantic order. The caller supplies only the operation performed at an
/// accepted nominal occurrence; recursion remains owned by the `TypeKind`
/// algebra so new constructors cannot silently escape the C2 inventory.
pub(crate) fn visit_project_nominals<E>(
    ty: ScopedTypeView<'_>,
    visitor: &mut impl FnMut(ScopedTypeView<'_>, &ProjectNominalType) -> Result<(), E>,
) -> Result<(), E> {
    let mut scopes = Vec::new();
    for step in ty.value().structural_steps() {
        match step {
            TypeStep::Enter(current) => {
                let scope = scopes.last().unwrap_or(ty.scope());
                if let TypeKind::ProjectNominal(nominal) = current {
                    visitor(ScopedTypeView::sealed(current, scope), nominal)?;
                }
                if let TypeKind::Function { binder, .. } = current
                    && !binder.is_empty()
                {
                    scopes.push(scope.with_binder(*binder));
                }
            }
            TypeStep::Leave {
                ty: TypeKind::Function { binder, .. },
                ..
            } if !binder.is_empty() => {
                scopes.pop();
            }
            TypeStep::Leave { .. } => {}
        }
    }
    Ok(())
}
