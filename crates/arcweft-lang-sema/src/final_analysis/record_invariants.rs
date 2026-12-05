//! Checks declaration-owned invariants against the record's field types.

use std::{collections::BTreeMap, num::NonZeroU64, sync::Arc};

use arcweft_core::{
    entry::{RuntimeLengthComparison, RuntimeRecordLengthInvariant},
    value::RuntimeRecordFieldId,
};
use arcweft_lang_hir::{
    expr::{HirBinaryOp, HirCallCallee, HirCallTypeApplication, HirExprKind, HirSelectedMember},
    identity::{ExprId, TypeId},
    leaf::{HirIntegerLiteral, HirIntegerSuffix, HirLiteral, HirPathRoot, HirPathSegment},
    module::HirModule,
    source_index::{HirExprSourceRole, HirSourceQuery},
    symbol::{
        ProjectSymbolTable,
        nominal::{ProjectNominalBody, ProjectNominalDeclarationId, ProjectNominalField},
    },
};

use super::{FinalSemanticAnalysisError, HirAnalysisProjectView, PreparedProjectFieldExpression};
use crate::effect_row::{DecisionControl, DecisionWork};
use crate::types::TypeKind;

mod construction;

/// The generation's checked invariant declarations, available before record
/// expressions are evaluated. Instantiated schemas retain these same terms.
#[derive(Debug, Default)]
pub(super) struct CheckedRecordInvariants {
    by_declaration: BTreeMap<ProjectNominalDeclarationId, Arc<[RuntimeRecordLengthInvariant]>>,
}

impl CheckedRecordInvariants {
    pub(super) fn build(
        project: HirAnalysisProjectView<'_>,
        symbols: &ProjectSymbolTable,
        types: &BTreeMap<TypeId, TypeKind>,
        work: &mut impl DecisionControl<Error = FinalSemanticAnalysisError>,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let mut by_declaration = BTreeMap::new();
        for declaration in symbols.nominal_symbols() {
            let Some(invariant) = declaration.invariant() else {
                continue;
            };
            let Some(module) = project.module(declaration.id().module()) else {
                return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
            };
            let ProjectNominalBody::Struct { fields } = declaration.body() else {
                return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
            };
            let mut field_index = BTreeMap::new();
            for (ordinal, field) in fields.iter().enumerate() {
                work.charge(DecisionWork::Node)?;
                if field_index
                    .insert(field.name().as_str(), (ordinal, field))
                    .is_some()
                {
                    return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
                }
            }
            let mut constraints = Vec::new();
            let mut pending = vec![invariant];
            while let Some(owner) = pending.pop() {
                work.charge(DecisionWork::Visit)?;
                if let Some(HirExprKind::Binary(binary)) = kind(module, owner)
                    && binary.operator() == HirBinaryOp::And
                {
                    pending.push(binary.right());
                    pending.push(binary.left());
                    continue;
                }
                let Some(invariant) = check_length_comparison(module, owner, &field_index, types)
                else {
                    return Err(FinalSemanticAnalysisError::InvalidRecordInvariant {
                        owner,
                        source_span: expression_source(module, owner)?,
                    });
                };
                work.charge(DecisionWork::Node)?;
                constraints.push(invariant);
            }
            by_declaration.insert(declaration.id().clone(), Arc::from(constraints));
        }
        Ok(Self { by_declaration })
    }

    pub(super) fn get(
        &self,
        declaration: &ProjectNominalDeclarationId,
    ) -> &[RuntimeRecordLengthInvariant] {
        self.by_declaration
            .get(declaration)
            .map_or(&[], Arc::as_ref)
    }

    pub(super) fn protects(&self, path: &PreparedProjectFieldExpression) -> bool {
        path.declaration_fields().any(|(declaration, ordinal)| {
            self.get(declaration)
                .iter()
                .any(|invariant| invariant.field().zero_based() == ordinal)
        })
    }
}

fn check_length_comparison(
    module: &HirModule,
    owner: ExprId,
    fields: &BTreeMap<&str, (usize, &ProjectNominalField)>,
    types: &BTreeMap<TypeId, TypeKind>,
) -> Option<RuntimeRecordLengthInvariant> {
    let (length, divisor, comparison, constant) = comparison_terms(module, owner)?;
    let (_, receiver) = length_receiver(module, length)?;
    let name = length_field(module, receiver)?;
    let &(ordinal, field) = fields.get(name)?;
    if !matches!(
        types.get(&field.ty())?,
        TypeKind::Vec(_) | TypeKind::Seq(_) | TypeKind::Array { .. }
    ) {
        return None;
    }
    Some(RuntimeRecordLengthInvariant::new(
        RuntimeRecordFieldId::try_from_zero_based_ordinal(ordinal).ok()?,
        divisor,
        comparison,
        constant,
    ))
}

fn comparison_terms(
    module: &HirModule,
    owner: ExprId,
) -> Option<(ExprId, Option<NonZeroU64>, RuntimeLengthComparison, u64)> {
    let HirExprKind::Binary(binary) = kind(module, owner)? else {
        return None;
    };
    let comparison = match binary.operator() {
        HirBinaryOp::Equal => RuntimeLengthComparison::Equal,
        HirBinaryOp::NotEqual => RuntimeLengthComparison::NotEqual,
        HirBinaryOp::Less => RuntimeLengthComparison::Less,
        HirBinaryOp::LessOrEqual => RuntimeLengthComparison::LessOrEqual,
        HirBinaryOp::Greater => RuntimeLengthComparison::Greater,
        HirBinaryOp::GreaterOrEqual => RuntimeLengthComparison::GreaterOrEqual,
        _ => return None,
    };
    let (length, divisor) = match kind(module, binary.left())? {
        HirExprKind::Binary(term) if term.operator() == HirBinaryOp::Remainder => (
            term.left(),
            Some(NonZeroU64::new(natural_literal(module, term.right())?)?),
        ),
        _ => (binary.left(), None),
    };
    Some((
        length,
        divisor,
        comparison,
        natural_literal(module, binary.right())?,
    ))
}

fn length_receiver(module: &HirModule, owner: ExprId) -> Option<(ExprId, ExprId)> {
    let HirExprKind::Call(call) = kind(module, owner)? else {
        return None;
    };
    if !call.arguments().is_empty()
        || !matches!(
            call.explicit_type_application(),
            HirCallTypeApplication::Absent
        )
    {
        return None;
    }
    let HirCallCallee::UnresolvedDot {
        value_receiver,
        member,
        ..
    } = call.callee()
    else {
        return None;
    };
    if member.resolved()?.as_str() != "len" {
        return None;
    }
    Some((owner, *value_receiver))
}

fn length_field(module: &HirModule, owner: ExprId) -> Option<&str> {
    match kind(module, owner)? {
        HirExprKind::Select(select) => {
            let HirSelectedMember::Name(field) = select.member() else {
                return None;
            };
            let HirExprKind::Path(receiver) = kind(module, select.target())? else {
                return None;
            };
            (receiver.as_resolved()?.lexical_name()? == "self").then_some(field.as_str())
        }
        HirExprKind::Path(path) => {
            let path = path.as_resolved()?;
            match (path.root(), path.segments()) {
                (HirPathRoot::ImplicitCrate, [receiver, HirPathSegment::Identifier(field)]) => {
                    let receiver = match receiver {
                        HirPathSegment::Identifier(name) => name.as_str(),
                        HirPathSegment::ProjectSymbol(symbol) => symbol.as_str(),
                    };
                    (receiver == "self").then_some(field.as_str())
                }
                (HirPathRoot::SelfModule, [HirPathSegment::Identifier(field)]) => {
                    Some(field.as_str())
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn natural_literal(module: &HirModule, owner: ExprId) -> Option<u64> {
    let HirExprKind::Literal(HirLiteral::Integer(HirIntegerLiteral::Value {
        magnitude,
        suffix,
        ..
    })) = kind(module, owner)?
    else {
        return None;
    };
    if !matches!(suffix, None | Some(HirIntegerSuffix::USize)) {
        return None;
    }
    match magnitude.limbs_le() {
        [] => Some(0),
        [low] => Some(u64::from(*low)),
        [low, high] => Some((u64::from(*high) << 32) | u64::from(*low)),
        _ => None,
    }
}

fn kind(module: &HirModule, owner: ExprId) -> Option<&HirExprKind> {
    let expression = module.resolve_expr(owner).ok()?;
    (!expression.is_poisoned()).then_some(expression.kind())
}

fn expression_source(
    module: &HirModule,
    owner: ExprId,
) -> Result<arcweft_source::SourceSpan, FinalSemanticAnalysisError> {
    module
        .source_anchor(HirSourceQuery::Expr {
            owner,
            role: HirExprSourceRole::Whole,
        })
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?
        .ok_or(FinalSemanticAnalysisError::RecoveredOwner)
}
