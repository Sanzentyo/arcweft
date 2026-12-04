//! Extraction from the accepted HIR, callable, and constructor authorities.

use std::collections::{BTreeMap, BTreeSet};

use arcweft_lang_hir::{
    expr::{HirBinaryExpr, HirBinaryOp, HirExprKind, HirUnaryOp},
    identity::{ExprId, HirModuleId, ItemId, LocalId, PatternId},
    item::{
        HirFunctionBody, HirItemKind, HirParameter, HirParameterKind, HirProof, HirProofBody,
        ProofTrust,
    },
    leaf::{HirIntegerLiteral, HirLiteral},
    module::HirModule,
    pattern::{HirPatternBinding, HirPatternKind, HirVariantPatternPayload},
    project::HirAnalysisProjectView,
    symbol::{CallableDeclarationKey, CallableDeclarationOwner, ProjectSymbolTable},
};
use arcweft_lang_sema::{
    callable::{
        CallableCandidateId, CheckedCallArgumentSlotSource, CheckedCallCalleeExecution,
        CheckedCallOperandDestination, CheckedCallReceiverProjection, CheckedCallResult,
    },
    final_analysis::{
        CheckedExpressionResolution, CheckedMatchLimitKind, CheckedMatchLimits,
        CheckedPatternResolution, CheckedVariantResolution, FinalSemanticAnalysis,
    },
    types::{TypeKind, VariantPayloadShape},
};

use super::{
    term::{
        Constructor, Depth, Expression, Function, Integer, MAX_DEPTH, Operation, Pattern, Shape,
        SortId, Theorem, Work,
    },
    termination,
};

pub(super) struct Project<'p, 's> {
    source: HirAnalysisProjectView<'p>,
    symbols: &'s ProjectSymbolTable,
    semantics: &'s FinalSemanticAnalysis,
    modules: BTreeMap<HirModuleId, &'p HirModule>,
    types: Vec<(TypeKind, Shape)>,
    functions: BTreeMap<ItemId, Function>,
}

impl<'p, 's> Project<'p, 's> {
    pub(super) fn new(
        source: HirAnalysisProjectView<'p>,
        symbols: &'s ProjectSymbolTable,
        semantics: &'s FinalSemanticAnalysis,
    ) -> Self {
        Self {
            source,
            symbols,
            semantics,
            modules: source
                .modules()
                .map(|(_, module)| (module.module_id(), module.as_ref()))
                .collect(),
            types: Vec::new(),
            functions: BTreeMap::new(),
        }
    }

    pub(super) fn function(&self, item: ItemId) -> Option<&Function> {
        self.functions.get(&item)
    }

    pub(super) fn shape(&self, sort: SortId) -> &Shape {
        &self.types[sort.0].1
    }

    pub(super) fn is_bool(&self, sort: SortId) -> bool {
        self.types[sort.0].0 == TypeKind::Bool
    }

    pub(super) fn is_unit(&self, sort: SortId) -> bool {
        self.types[sort.0].0 == TypeKind::Unit
    }

    pub(super) fn is_candidate(semantics: &FinalSemanticAnalysis, proof: &HirProof) -> bool {
        matches!(proof.trust(), ProofTrust::Verified)
            && proof.generic_parameters().is_empty()
            && matches!(semantics.ty(proof.return_type()), Some(TypeKind::Unit))
            && !proof.ensures().is_empty()
            && proof
                .parameters()
                .iter()
                .any(|param| matches!(semantics.ty(param.ty()), Some(TypeKind::ProjectNominal(_))))
    }

    pub(super) fn theorem(&mut self, proof: &HirProof, work: &mut Work) -> Option<Theorem> {
        let unit = match proof.body() {
            HirProofBody::Expression { expression, .. } => *expression,
            HirProofBody::Block {
                statements, tail, ..
            } if statements.is_empty() => *tail,
            _ => return None,
        };
        if !matches!(
            self.module(unit.module())?.resolve_expr(unit).ok()?.kind(),
            HirExprKind::Unit
        ) {
            return None;
        }

        let parameters = self.parameters(proof.parameters(), work)?;
        let premises = self.conditions(proof.requires(), work)?;
        let conclusions = self.conditions(proof.ensures(), work)?;
        let mut callees = BTreeSet::new();
        for expression in premises.iter().chain(conclusions.iter()) {
            for callee in termination::calls(expression, work).ok()? {
                self.admit_function(callee, &mut BTreeSet::new(), work, MAX_DEPTH)?;
                callees.insert(callee);
            }
        }
        self.check_value_domain(&parameters, callees, work)?;
        Some(Theorem {
            parameters,
            premises,
            conclusions,
        })
    }

    fn check_value_domain(
        &mut self,
        parameters: &[(LocalId, SortId)],
        callees: BTreeSet<ItemId>,
        work: &mut Work,
    ) -> Option<()> {
        let mut sorts = parameters.iter().map(|&(_, sort)| sort).collect::<Vec<_>>();
        let mut pending = callees.into_iter().collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        while let Some(callee) = pending.pop() {
            work.spend(1).ok()?;
            if seen.insert(callee) {
                let function = self.functions.get(&callee)?;
                sorts.push(function.result);
                sorts.extend(function.parameters.iter().map(|&(_, sort)| sort));
                pending.extend(termination::calls(&function.body, work).ok()?);
            }
        }
        let mut checked = BTreeSet::new();
        while let Some(sort) = sorts.pop() {
            work.spend(1).ok()?;
            if !checked.insert(sort) {
                continue;
            }
            if matches!(self.types[sort.0].0, TypeKind::ProjectNominal(_)) {
                self.seal_variant_shape(sort, work)?;
            }
            match self.shape(sort) {
                Shape::Atom => {}
                Shape::Tuple(fields) => sorts.extend(fields.iter().copied()),
                Shape::Variant(cases) => {
                    for fields in cases.values() {
                        work.spend(fields.len().saturating_add(1)).ok()?;
                        sorts.extend(fields.iter().copied());
                    }
                }
            }
        }
        Some(())
    }

    fn module(&self, id: HirModuleId) -> Option<&'p HirModule> {
        self.modules.get(&id).copied()
    }

    fn conditions(&mut self, ids: &[ExprId], work: &mut Work) -> Option<Box<[Expression]>> {
        ids.iter()
            .map(|&id| self.expression(id, work, MAX_DEPTH, false))
            .collect()
    }

    fn parameters(
        &mut self,
        input: &[HirParameter],
        work: &mut Work,
    ) -> Option<Box<[(LocalId, SortId)]>> {
        input.iter().map(|parameter| {
            let [local] = parameter.locals() else { return None; };
            if parameter.kind() != HirParameterKind::Fixed || parameter.default().is_some() {
                return None;
            }
            let module = self.module(parameter.pattern().module())?;
            if !matches!(module.resolve_pattern(parameter.pattern()).ok()?.kind(),
                HirPatternKind::Binding(HirPatternBinding::Bound { local: bound, .. }) if bound == local)
            {
                return None;
            }
            let ty = self.semantics.pattern(parameter.pattern())?.ty();
            Some((*local, self.sort(ty, work, MAX_DEPTH)?))
        }).collect()
    }

    fn admit_function(
        &mut self,
        owner: ItemId,
        active: &mut BTreeSet<ItemId>,
        work: &mut Work,
        depth: Depth,
    ) -> Option<()> {
        work.spend(1).ok()?;
        if self.functions.contains_key(&owner) {
            return Some(());
        }
        if !active.insert(owner) {
            return None;
        }
        let projected = self.check_function(owner, active, work, depth);
        active.remove(&owner);
        self.functions.insert(owner, projected?);
        Some(())
    }

    fn check_function(
        &mut self,
        owner: ItemId,
        active: &mut BTreeSet<ItemId>,
        work: &mut Work,
        depth: Depth,
    ) -> Option<Function> {
        let child = depth.checked_sub(1)?;
        let module = self.module(owner.module())?;
        let HirItemKind::Function(function) = module.resolve_item(owner).ok()?.kind() else {
            return None;
        };
        let [group] = function.parameter_groups() else {
            return None;
        };
        if !function.generic_parameters().is_empty()
            || function.attached_content().is_some()
            || !function.requires().is_empty()
            || !function.ensures().is_empty()
        {
            return None;
        }
        let HirFunctionBody::Block {
            statements, tail, ..
        } = function.body()
        else {
            return None;
        };
        if !statements.is_empty() {
            return None;
        }
        let parameters = self.parameters(group.parameters(), work)?;
        let result = self.sort(
            self.semantics.expression(*tail)?.value_type()?,
            work,
            MAX_DEPTH,
        )?;
        let body = self.expression(*tail, work, MAX_DEPTH, true)?;
        for callee in termination::calls(&body, work).ok()? {
            if callee == owner {
                if !termination::decreases(owner, &parameters, &body, work).ok()? {
                    return None;
                }
            } else {
                self.admit_function(callee, active, work, child)?;
            }
        }
        Some(Function {
            parameters,
            result,
            body,
        })
    }

    fn sort(&mut self, ty: &TypeKind, work: &mut Work, depth: Depth) -> Option<SortId> {
        work.spend(self.types.len().saturating_add(1)).ok()?;
        if let Some(index) = self.types.iter().position(|(known, _)| known == ty) {
            return Some(SortId(index));
        }
        let shape = match ty {
            TypeKind::Bool
            | TypeKind::Unit
            | TypeKind::I8
            | TypeKind::I16
            | TypeKind::I32
            | TypeKind::I64
            | TypeKind::I128
            | TypeKind::U8
            | TypeKind::U16
            | TypeKind::U32
            | TypeKind::U64
            | TypeKind::U128 => Shape::Atom,
            TypeKind::ProjectNominal(nominal) if nominal.arguments().is_empty() => Shape::Atom,
            TypeKind::Tuple(items) => {
                let child = depth.checked_sub(1)?;
                Shape::Tuple(
                    items
                        .iter()
                        .map(|ty| self.sort(ty, work, child))
                        .collect::<Option<_>>()?,
                )
            }
            _ => return None,
        };
        let id = SortId(self.types.len());
        self.types.push((ty.clone(), shape));
        Some(id)
    }

    fn constructor(
        &mut self,
        variant: &CheckedVariantResolution,
        work: &mut Work,
    ) -> Option<Constructor> {
        let owner = variant.owner();
        owner.project()?;
        let sort = self.sort(&owner.ty(), work, MAX_DEPTH)?;
        self.seal_variant_shape(sort, work)?;
        Some(Constructor {
            sort,
            ordinal: variant.ordinal(),
        })
    }

    fn seal_variant_shape(&mut self, sort: SortId, work: &mut Work) -> Option<()> {
        if matches!(self.shape(sort), Shape::Atom) {
            let identity = self.types[sort.0].0.semantic_identity_digest().ok()?;
            let owner = self.semantics.project_variant_owner(identity).ok()??;
            let cases = owner
                .cases()
                .iter()
                .map(|case| {
                    work.spend(1).ok()?;
                    let fields = match case.payload() {
                        VariantPayloadShape::Unit => Box::new([]) as Box<[_]>,
                        payload => payload
                            .tuple_fields()?
                            .iter()
                            .map(|field| self.sort(field.ty(), work, MAX_DEPTH))
                            .collect::<Option<_>>()?,
                    };
                    Some((case.ordinal(), fields))
                })
                .collect::<Option<BTreeMap<_, _>>>()?;
            self.types[sort.0].1 = Shape::Variant(cases);
        }
        Some(())
    }

    fn expression(
        &mut self,
        id: ExprId,
        work: &mut Work,
        depth: Depth,
        runtime: bool,
    ) -> Option<Expression> {
        work.spend(1).ok()?;
        let child = depth.checked_sub(1)?;
        let module = self.module(id.module())?;
        let checked = self.semantics.expression(id)?;
        if !checked.effects().is_empty() {
            return None;
        }
        let ty = checked.value_type()?;
        let sort = self.sort(ty, work, MAX_DEPTH)?;
        let kind = module.resolve_expr(id).ok()?.kind();
        Some(match (kind, checked.resolution()) {
            (HirExprKind::Unit, _) => Expression::Unit,
            (HirExprKind::Literal(HirLiteral::Boolean(value)), _) => Expression::Bool(*value),
            (HirExprKind::Literal(HirLiteral::Integer(literal)), _) => {
                Expression::Integer(integer(ty, literal)?, sort)
            }
            (
                HirExprKind::Path(_) | HirExprKind::ShortVariant(_),
                CheckedExpressionResolution::Variant(variant),
            ) if matches!(variant.selected().payload(), VariantPayloadShape::Unit) => {
                Expression::Construct(self.constructor(variant, work)?, Box::new([]))
            }
            (HirExprKind::Path(_), _) => Expression::Local(checked.execution_local_use()?),
            (HirExprKind::Tuple(tuple), CheckedExpressionResolution::Structural) => {
                let elements = tuple
                    .elements()
                    .iter()
                    .map(|&element| self.expression(element, work, child, runtime))
                    .collect::<Option<_>>()?;
                Expression::Construct(Constructor { sort, ordinal: 0 }, elements)
            }
            (HirExprKind::Binary(binary), CheckedExpressionResolution::Structural) => {
                self.binary(binary, work, child, runtime)?
            }
            (HirExprKind::Unary(unary), CheckedExpressionResolution::Structural)
                if unary.operator() == HirUnaryOp::Not =>
            {
                Expression::Apply(
                    Operation::Not,
                    Box::new([self.expression(unary.operand(), work, child, runtime)?]),
                )
            }
            (HirExprKind::If(branch), CheckedExpressionResolution::Structural) => Expression::If(
                Box::new(self.expression(branch.condition(), work, child, runtime)?),
                Box::new(self.expression(branch.then_branch(), work, child, runtime)?),
                Box::new(self.expression(branch.else_branch(), work, child, runtime)?),
            ),
            (HirExprKind::Block(block), CheckedExpressionResolution::Structural)
                if block.statements().is_empty() =>
            {
                self.expression(block.tail(), work, child, runtime)?
            }
            (HirExprKind::Match(matched), CheckedExpressionResolution::Structural) if runtime => {
                if !self.exhaustive_match(id, work)? {
                    return None;
                }
                let value = Box::new(self.expression(matched.scrutinee(), work, child, runtime)?);
                let arms = matched
                    .arms()
                    .iter()
                    .map(|arm| {
                        if arm.guard().is_some() {
                            return None;
                        }
                        Some((
                            self.pattern(arm.pattern(), work, child)?,
                            self.expression(arm.value(), work, child, runtime)?,
                        ))
                    })
                    .collect::<Option<_>>()?;
                Expression::Match(value, arms)
            }
            (HirExprKind::Call(_), _) => self.call(id, work, child, runtime)?,
            _ => return None,
        })
    }

    fn binary(
        &mut self,
        binary: &HirBinaryExpr,
        work: &mut Work,
        depth: Depth,
        runtime: bool,
    ) -> Option<Expression> {
        let left_ty = self.semantics.expression(binary.left())?.value_type()?;
        let right_ty = self.semantics.expression(binary.right())?.value_type()?;
        if left_ty != right_ty {
            return None;
        }
        let operator = binary.operator();
        let needs_integer = matches!(
            operator,
            HirBinaryOp::LessOrEqual
                | HirBinaryOp::GreaterOrEqual
                | HirBinaryOp::Less
                | HirBinaryOp::Greater
                | HirBinaryOp::Add
                | HirBinaryOp::Subtract
                | HirBinaryOp::Multiply
        );
        if needs_integer
            && !matches!(
                left_ty,
                TypeKind::I8
                    | TypeKind::I16
                    | TypeKind::I32
                    | TypeKind::I64
                    | TypeKind::I128
                    | TypeKind::U8
                    | TypeKind::U16
                    | TypeKind::U32
                    | TypeKind::U64
                    | TypeKind::U128
            )
        {
            return None;
        }
        let left = self.expression(binary.left(), work, depth, runtime)?;
        let right = self.expression(binary.right(), work, depth, runtime)?;
        binary_expression(operator, left, right, runtime)
    }

    fn exhaustive_match(&self, id: ExprId, work: &mut Work) -> Option<bool> {
        // The existing coverage transaction checks its limits before materializing
        // rows. Reserve a share for each work family before starting it.
        let per_family = u64::try_from(work.0 / CheckedMatchLimitKind::COUNT).ok()?;
        let limits = CheckedMatchLimitKind::ALL
            .into_iter()
            .fold(CheckedMatchLimits::default(), |limits, kind| {
                limits.with_limit(kind, limits.limit(kind).min(per_family))
            });
        let Ok(matched) = self
            .semantics
            .checked_match(self.source, self.symbols, id, limits)
        else {
            work.0 = 0;
            return None;
        };
        for kind in CheckedMatchLimitKind::ALL {
            work.spend(usize::try_from(matched.coverage().observed_work(kind)).ok()?)
                .ok()?;
        }
        Some(matched.coverage().exhaustive())
    }

    fn pattern(&mut self, id: PatternId, work: &mut Work, depth: Depth) -> Option<Pattern> {
        work.spend(1).ok()?;
        let child = depth.checked_sub(1)?;
        let module = self.module(id.module())?;
        let checked = self.semantics.pattern(id)?;
        Some(
            match (
                module.resolve_pattern(id).ok()?.kind(),
                checked.resolution(),
            ) {
                (HirPatternKind::Discard, _) => Pattern::Discard,
                (HirPatternKind::Binding(HirPatternBinding::Bound { local, .. }), _) => {
                    Pattern::Bind(*local)
                }
                (HirPatternKind::Tuple { elements }, CheckedPatternResolution::Structural) => {
                    let sort = self.sort(checked.ty(), work, MAX_DEPTH)?;
                    let items = elements
                        .iter()
                        .map(|&pattern| self.pattern(pattern, work, child))
                        .collect::<Option<_>>()?;
                    Pattern::Construct(Constructor { sort, ordinal: 0 }, items)
                }
                (HirPatternKind::Variant(pattern), CheckedPatternResolution::Variant(variant)) => {
                    let constructor = self.constructor(variant, work)?;
                    let fields = match pattern.payload() {
                        HirVariantPatternPayload::Absent => Box::new([]) as Box<[_]>,
                        HirVariantPatternPayload::Pattern(payload) => {
                            let HirPatternKind::Tuple { elements } =
                                module.resolve_pattern(*payload).ok()?.kind()
                            else {
                                return None;
                            };
                            elements
                                .iter()
                                .map(|&pattern| self.pattern(pattern, work, child))
                                .collect::<Option<_>>()?
                        }
                        HirVariantPatternPayload::Recovered { .. } => return None,
                    };
                    Pattern::Construct(constructor, fields)
                }
                _ => return None,
            },
        )
    }

    fn call(
        &mut self,
        id: ExprId,
        work: &mut Work,
        depth: Depth,
        runtime: bool,
    ) -> Option<Expression> {
        let selected = self.semantics.call(id)?.selected_application()?;
        let core = selected.core();
        let execution = core.execution();
        if !core.effects().is_empty()
            || !matches!(selected.result(), CheckedCallResult::Value(_))
            || !matches!(core.callee(), CheckedCallCalleeExecution::Direct)
            || !matches!(execution.receiver(), CheckedCallReceiverProjection::None)
            || execution.attached_content().is_some()
        {
            return None;
        }
        let mut arguments = BTreeMap::new();
        for argument in execution.arguments() {
            let [slot] = argument.slots() else {
                return None;
            };
            let CheckedCallOperandDestination::Parameter(coordinate) = slot.destination() else {
                return None;
            };
            let CheckedCallArgumentSlotSource::Expression(source) = slot.source().raw() else {
                return None;
            };
            if coordinate.group().get() != 0
                || arguments
                    .insert(coordinate.parameter().get(), source)
                    .is_some()
            {
                return None;
            }
        }
        let arguments = arguments
            .into_iter()
            .enumerate()
            .map(|(index, (slot, source))| {
                if index != slot {
                    return None;
                }
                self.expression(source, work, depth, runtime)
            })
            .collect::<Option<Box<[_]>>>()?;
        if let Some(variant) = self
            .semantics
            .execution_projection()
            .variant_constructor(self.source, selected)
            .ok()?
        {
            let constructor = self.constructor(&variant, work)?;
            return Some(Expression::Construct(constructor, arguments));
        }
        let CallableCandidateId::Project(key @ CallableDeclarationKey::Existing(declaration)) =
            core.candidates().selected().id()
        else {
            return None;
        };
        let symbol = self.symbols.callable(key)?;
        if symbol.owner() != CallableDeclarationOwner::Function
            || self
                .source
                .project_view()
                .module(declaration.module())?
                .snapshot_id()
                != symbol.source_snapshot()
        {
            return None;
        }
        Some(Expression::Call(symbol.source_item(), arguments))
    }
}

fn binary_expression(
    operator: HirBinaryOp,
    left: Expression,
    right: Expression,
    runtime: bool,
) -> Option<Expression> {
    let apply = |op, left, right| Expression::Apply(op, Box::new([left, right]));
    let not = |value| Expression::Apply(Operation::Not, Box::new([value]));
    Some(match operator {
        HirBinaryOp::Equal => apply(Operation::Equal, left, right),
        HirBinaryOp::NotEqual => not(apply(Operation::Equal, left, right)),
        HirBinaryOp::LessOrEqual => apply(Operation::LessEqual, left, right),
        HirBinaryOp::GreaterOrEqual => apply(Operation::LessEqual, right, left),
        HirBinaryOp::Less => not(apply(Operation::LessEqual, right, left)),
        HirBinaryOp::Greater => not(apply(Operation::LessEqual, left, right)),
        HirBinaryOp::And => apply(Operation::And, left, right),
        HirBinaryOp::Or => apply(Operation::Or, left, right),
        HirBinaryOp::Implies => apply(Operation::Or, not(left), right),
        HirBinaryOp::Add if runtime => apply(Operation::Add, left, right),
        HirBinaryOp::Subtract if runtime => apply(Operation::Subtract, left, right),
        HirBinaryOp::Multiply if runtime => apply(Operation::Multiply, left, right),
        _ => return None,
    })
}

fn integer(ty: &TypeKind, literal: &HirIntegerLiteral) -> Option<Integer> {
    let HirIntegerLiteral::Value { magnitude, .. } = literal else {
        return None;
    };
    let limbs = magnitude.limbs_le();
    if limbs.len() > 4 {
        return None;
    }
    let value = limbs
        .iter()
        .rev()
        .fold(0_u128, |value, limb| (value << 32) | u128::from(*limb));
    match ty {
        TypeKind::I8 | TypeKind::I16 | TypeKind::I32 | TypeKind::I64 | TypeKind::I128 => {
            Some(Integer::Signed(i128::try_from(value).ok()?))
        }
        TypeKind::U8 | TypeKind::U16 | TypeKind::U32 | TypeKind::U64 | TypeKind::U128 => {
            Some(Integer::Unsigned(value))
        }
        _ => None,
    }
}
