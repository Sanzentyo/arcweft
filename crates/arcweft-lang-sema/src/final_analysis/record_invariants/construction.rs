//! Proof of each constrained field before publishing a record construction.

use std::collections::BTreeMap;

use arcweft_core::entry::RuntimeRecordLengthInvariant;
use arcweft_lang_hir::{
    body_edges::{HirBodyChild, HirBodyChildEdge, HirBodyChildRole},
    expr::{HirBinaryOp, HirCallCallee, HirExprKind},
    identity::{ExprId, LocalId, StmtId},
    module::HirModule,
    pattern::HirPatternKind,
    project::{HirDeclarationBodyRootRole, HirProjectEvaluationTopology},
    stmt::{HirBindingStorage, HirStmtKind},
    symbol::{ProjectSymbolTable, nominal::ProjectNominalBody},
};

use crate::callable::{
    CallAnalysisOutcome, CallTargetFacts, CallableCandidateId, CallableValidator,
    CheckedCapacityOperation, CollectionMethodId, StandardTransform, TransformOperation,
};
use crate::effect_row::{DecisionControl, DecisionWork};
use crate::final_analysis::{
    CheckedExpressionResolution, CheckedValueResolution, FinalSemanticAnalysisError,
    HirAnalysisProjectView, PreparedExpressionFact, PreparedRecordValueSource,
};
use crate::types::TypeKind;

use super::{
    CheckedRecordInvariants, comparison_terms, dotted_method, expression_source, kind,
    length_receiver, natural_literal,
};

#[derive(Clone, Copy)]
enum StatementPrefix<'hir> {
    Block(&'hir [StmtId]),
    Declaration(&'hir [HirBodyChildEdge]),
}

impl<'hir> StatementPrefix<'hir> {
    fn statements(self) -> impl DoubleEndedIterator<Item = StmtId> + 'hir {
        let (statements, edges) = match self {
            Self::Block(statements) => (statements, &[][..]),
            Self::Declaration(edges) => (&[][..], edges),
        };
        statements
            .iter()
            .copied()
            .chain(edges.iter().map(|edge| match edge.child() {
                HirBodyChild::Statement(statement) => statement,
                HirBodyChild::Expression(_) => unreachable!("checked ordinary statement prefix"),
            }))
    }

    fn before(self, index: usize) -> Self {
        match self {
            Self::Block(statements) => Self::Block(&statements[..index]),
            Self::Declaration(edges) => Self::Declaration(&edges[..index]),
        }
    }
}

impl CheckedRecordInvariants {
    /// Checks each selected constructor after its operand and guard calls have
    /// their final semantic identities. An admitted guard directly dominates
    /// the constructor with no intervening statements or operand effects.
    pub(in crate::final_analysis) fn check_constructions(
        &self,
        project: HirAnalysisProjectView<'_>,
        topology: &HirProjectEvaluationTopology,
        symbols: &ProjectSymbolTable,
        expressions: &[(ExprId, PreparedExpressionFact)],
        calls: &BTreeMap<ExprId, CallTargetFacts>,
        work: &mut impl DecisionControl<Error = FinalSemanticAnalysisError>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        if self.by_declaration.is_empty() {
            return Ok(());
        }
        let mut expression_index = BTreeMap::new();
        for (owner, fact) in expressions {
            work.charge(DecisionWork::Node)?;
            expression_index.insert(*owner, fact);
        }
        let expressions = expression_index;
        for inventory in topology.modules() {
            let module = project
                .module(inventory.generation().canonical_path())
                .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
            let mut tails = BTreeMap::new();
            for entry in inventory.entries() {
                work.charge(DecisionWork::Visit)?;
                let Some(body) = entry.body() else { continue };
                for root in body.roots() {
                    if matches!(
                        root.role(),
                        HirDeclarationBodyRootRole::FunctionBody
                            | HirDeclarationBodyRootRole::ImplFunctionBody
                    ) && let Some((tail, prefix)) = root.projection().children().split_last()
                        && tail.role() == HirBodyChildRole::Tail
                        && let HirBodyChild::Expression(tail) = tail.child()
                    {
                        index_body_constructions(
                            module,
                            StatementPrefix::Declaration(prefix),
                            tail,
                            &expressions,
                            &mut tails,
                            work,
                        )?;
                    }
                }
            }
            let mut guards = BTreeMap::new();
            for (owner, expression) in module.expressions() {
                if !expressions.contains_key(&owner) {
                    continue;
                }
                work.charge(DecisionWork::Visit)?;
                if let HirExprKind::If(branch) = expression.kind()
                    && let Some(record) =
                        directly_guarded_record(module, branch.then_branch(), work)?
                {
                    guards.insert(record, branch.condition());
                }
                if let HirExprKind::Block(block) = expression.kind() {
                    index_body_constructions(
                        module,
                        StatementPrefix::Block(block.statements()),
                        block.tail(),
                        &expressions,
                        &mut tails,
                        work,
                    )?;
                }
            }
            for (owner, _) in module.expressions() {
                work.charge(DecisionWork::Visit)?;
                let Some(PreparedExpressionFact::ProjectRecord(record)) =
                    expressions.get(&owner).copied()
                else {
                    continue;
                };
                let id = record.nominal().declaration();
                let checks = self.get(id);
                if checks.is_empty() {
                    continue;
                }
                let declaration = symbols
                    .nominal(id)
                    .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                let ProjectNominalBody::Struct { fields } = declaration.body() else {
                    return Err(FinalSemanticAnalysisError::InvalidNominalOwner);
                };
                let mut selected_fields = BTreeMap::new();
                let mut first_effectful = None;
                for field in record.fields() {
                    work.charge(DecisionWork::Node)?;
                    selected_fields.insert(field.declaration_ordinal(), field);
                    if first_effectful.is_none() && !simple_value_source(field.source(), module) {
                        first_effectful = Some(field.source_ordinal());
                    }
                }
                for invariant in checks {
                    work.charge(DecisionWork::Visit)?;
                    let ordinal = invariant.field().zero_based();
                    let field = selected_fields
                        .get(&ordinal)
                        .ok_or(FinalSemanticAnalysisError::InvalidNominalOwner)?;
                    let source = field.source();
                    if let PreparedRecordValueSource::Expression(value) = source
                        && self.value_establishes(
                            module,
                            value,
                            *invariant,
                            0,
                            &expressions,
                            calls,
                            work,
                        )?
                    {
                        continue;
                    }
                    let stable_prefix =
                        first_effectful.is_none_or(|first| field.source_ordinal() <= first);
                    if stable_prefix && let Some(local) = source_local(source, &expressions) {
                        if let Some(&condition) = guards.get(&owner)
                            && guard_establishes(
                                module,
                                condition,
                                *invariant,
                                local,
                                &expressions,
                                calls,
                                work,
                            )?
                        {
                            continue;
                        }
                        if let Some(&statements) = tails.get(&owner)
                            && let Some((initial, added)) = trace_local_length(
                                module,
                                statements.statements().rev(),
                                local,
                                &expressions,
                                calls,
                                work,
                            )?
                            && self.value_establishes(
                                module,
                                initial,
                                *invariant,
                                added,
                                &expressions,
                                calls,
                                work,
                            )?
                        {
                            continue;
                        }
                    }
                    let field = &fields[ordinal as usize];
                    return Err(FinalSemanticAnalysisError::UnprovedRecordInvariant {
                        owner,
                        field: field.name().as_str().to_owned(),
                        source_span: expression_source(module, owner)?,
                    });
                }
            }
        }
        Ok(())
    }

    fn value_establishes(
        &self,
        module: &HirModule,
        mut value: ExprId,
        expected: RuntimeRecordLengthInvariant,
        added: u64,
        expressions: &BTreeMap<ExprId, &PreparedExpressionFact>,
        calls: &BTreeMap<ExprId, CallTargetFacts>,
        work: &mut impl DecisionControl<Error = FinalSemanticAnalysisError>,
    ) -> Result<bool, FinalSemanticAnalysisError> {
        while let Some(receiver) = length_preserving_map_receiver(module, value, expressions, calls)
        {
            work.charge(DecisionWork::Visit)?;
            value = receiver;
        }
        if let Some(length) = literal_sequence_length(module, value) {
            return Ok(length
                .checked_add(added)
                .is_some_and(|length| expected.accepts_length(length)));
        }
        let Some(PreparedExpressionFact::ProjectField(path)) = expressions.get(&value).copied()
        else {
            return Ok(false);
        };
        let Some((declaration, ordinal)) = path.declaration_fields().next_back() else {
            return Ok(false);
        };
        for &before in self.get(declaration) {
            work.charge(DecisionWork::Visit)?;
            if before.field().zero_based() == ordinal
                && expected.follows_after_append(before, added)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn index_body_constructions<'hir>(
    module: &HirModule,
    prefix: StatementPrefix<'hir>,
    tail: ExprId,
    expressions: &BTreeMap<ExprId, &PreparedExpressionFact>,
    constructions: &mut BTreeMap<ExprId, StatementPrefix<'hir>>,
    work: &mut impl DecisionControl<Error = FinalSemanticAnalysisError>,
) -> Result<(), FinalSemanticAnalysisError> {
    if let Some(record) = directly_guarded_record(module, tail, work)?
        && expressions.contains_key(&record)
    {
        constructions.insert(record, prefix);
    }
    for (index, statement) in prefix.statements().enumerate() {
        work.charge(DecisionWork::Visit)?;
        let statement = module
            .resolve_stmt(statement)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        if let HirStmtKind::Return { value } = statement.kind()
            && let Some(record) = directly_guarded_record(module, *value, work)?
            && expressions.contains_key(&record)
        {
            constructions.insert(record, prefix.before(index));
        }
    }
    Ok(())
}

fn length_preserving_map_receiver(
    module: &HirModule,
    value: ExprId,
    expressions: &BTreeMap<ExprId, &PreparedExpressionFact>,
    calls: &BTreeMap<ExprId, CallTargetFacts>,
) -> Option<ExprId> {
    if !matches!(
        expressions.get(&value)?.value_type()?,
        TypeKind::Vec(_) | TypeKind::Seq(_) | TypeKind::Array { .. }
    ) {
        return None;
    }
    let validator = calls
        .get(&value)?
        .selected_application()?
        .core()
        .candidates()
        .selected()
        .schema()
        .validator();
    if !matches!(
        validator,
        CallableValidator::StandardTransform(
            StandardTransform::Vec(TransformOperation::Map)
                | StandardTransform::Seq(TransformOperation::Map)
                | StandardTransform::Array(TransformOperation::Map)
                | StandardTransform::Slice(TransformOperation::Map)
        )
    ) {
        return None;
    }
    let HirExprKind::Call(call) = kind(module, value)? else {
        return None;
    };
    dotted_method(module, call).map(|(receiver, _)| receiver)
}

/// Finds a straight-line length transfer from a local initializer through
/// successful single-item appends. Any other operation ends the proof so an
/// intervening mutation cannot stale the length.
fn trace_local_length(
    module: &HirModule,
    statements: impl Iterator<Item = StmtId>,
    local: LocalId,
    expressions: &BTreeMap<ExprId, &PreparedExpressionFact>,
    calls: &BTreeMap<ExprId, CallTargetFacts>,
    work: &mut impl DecisionControl<Error = FinalSemanticAnalysisError>,
) -> Result<Option<(ExprId, u64)>, FinalSemanticAnalysisError> {
    let mut added = 0u64;
    for statement in statements {
        work.charge(DecisionWork::Visit)?;
        let statement = module
            .resolve_stmt(statement)
            .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
        match statement.kind() {
            HirStmtKind::Let {
                storage: HirBindingStorage::Derived,
                pattern,
                initializer,
                locals,
                ..
            } if locals.as_ref() == [local]
                && module.resolve_pattern(*pattern).is_ok_and(|pattern| {
                    matches!(
                        pattern.kind(),
                        HirPatternKind::Binding(_) | HirPatternKind::MutableBinding(_)
                    )
                }) =>
            {
                return Ok(Some((*initializer, added)));
            }
            HirStmtKind::Expression { expression }
                if calls
                    .get(expression)
                    .and_then(CallTargetFacts::selected_application)
                    .and_then(|application| {
                        application
                            .core()
                            .candidates()
                            .selected()
                            .capacity_operation()
                    })
                    == Some(CheckedCapacityOperation::Push) =>
            {
                let Some(HirExprKind::Call(call)) = kind(module, *expression) else {
                    return Ok(None);
                };
                let Some(receiver) = call.callee().value_expression() else {
                    return Ok(None);
                };
                if source_local(PreparedRecordValueSource::Expression(receiver), expressions)
                    != Some(local)
                    || !call.arguments().iter().all(|argument| {
                        simple_value_source(
                            PreparedRecordValueSource::Expression(argument.value()),
                            module,
                        )
                    })
                {
                    return Ok(None);
                }
                added = added
                    .checked_add(1)
                    .ok_or(FinalSemanticAnalysisError::AccountingOverflow)?;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

fn directly_guarded_record(
    module: &HirModule,
    mut owner: ExprId,
    work: &mut impl DecisionControl<Error = FinalSemanticAnalysisError>,
) -> Result<Option<ExprId>, FinalSemanticAnalysisError> {
    loop {
        work.charge(DecisionWork::Visit)?;
        let Some(expression) = kind(module, owner) else {
            return Ok(None);
        };
        owner = match expression {
            HirExprKind::Block(block) if block.statements().is_empty() => block.tail(),
            HirExprKind::Call(call) if matches!(call.callee(), HirCallCallee::Value { value } if matches!(kind(module, *value), Some(HirExprKind::ShortVariant(_)))) =>
            {
                let [argument] = call.arguments() else {
                    return Ok(None);
                };
                argument.value()
            }
            HirExprKind::Record(_) | HirExprKind::RecordLiteral(_) => return Ok(Some(owner)),
            _ => return Ok(None),
        };
    }
}

fn source_local(
    source: PreparedRecordValueSource,
    expressions: &BTreeMap<ExprId, &PreparedExpressionFact>,
) -> Option<LocalId> {
    match source {
        PreparedRecordValueSource::Local(local) => Some(local),
        PreparedRecordValueSource::Expression(owner) => {
            let CheckedExpressionResolution::Value(CheckedValueResolution::Local(local)) =
                expressions.get(&owner)?.checked_resolution()?
            else {
                return None;
            };
            Some(*local)
        }
    }
}

fn simple_value_source(source: PreparedRecordValueSource, module: &HirModule) -> bool {
    match source {
        PreparedRecordValueSource::Local(_) => true,
        PreparedRecordValueSource::Expression(owner) => matches!(
            kind(module, owner),
            Some(HirExprKind::Path(_) | HirExprKind::Literal(_) | HirExprKind::Unit)
        ),
    }
}

fn guard_establishes(
    module: &HirModule,
    condition: ExprId,
    invariant: RuntimeRecordLengthInvariant,
    local: LocalId,
    expressions: &BTreeMap<ExprId, &PreparedExpressionFact>,
    calls: &BTreeMap<ExprId, CallTargetFacts>,
    work: &mut impl DecisionControl<Error = FinalSemanticAnalysisError>,
) -> Result<bool, FinalSemanticAnalysisError> {
    let mut pending = vec![condition];
    let mut established = false;
    while let Some(owner) = pending.pop() {
        work.charge(DecisionWork::Visit)?;
        if let Some(HirExprKind::Binary(binary)) = kind(module, owner)
            && binary.operator() == HirBinaryOp::And
        {
            pending.push(binary.right());
            pending.push(binary.left());
            continue;
        }
        let Some((length, divisor, comparison, constant)) = comparison_terms(module, owner) else {
            return Ok(false);
        };
        let Some((call, receiver)) = length_receiver(module, length) else {
            return Ok(false);
        };
        if !calls.get(&call).is_some_and(|fact| {
            matches!(fact.outcome(), CallAnalysisOutcome::Selected(_))
                && matches!(
                    fact.outcome().primary_candidate_id(),
                    Some(CallableCandidateId::CollectionMethod(
                        CollectionMethodId::Len
                    ))
                )
        }) || !matches!(kind(module, receiver), Some(HirExprKind::Path(_)))
        {
            return Ok(false);
        }
        established |= source_local(PreparedRecordValueSource::Expression(receiver), expressions)
            == Some(local)
            && invariant
                == RuntimeRecordLengthInvariant::new(
                    invariant.field(),
                    divisor,
                    comparison,
                    constant,
                );
    }
    Ok(established)
}

fn literal_sequence_length(module: &HirModule, owner: ExprId) -> Option<u64> {
    match kind(module, owner)? {
        HirExprKind::BracketSequence(sequence) => u64::try_from(sequence.elements().len()).ok(),
        HirExprKind::NumericBracketSequence(sequence) => {
            u64::try_from(sequence.elements().len()).ok()
        }
        HirExprKind::ArrayRepeat(array) => natural_literal(module, array.length()),
        _ => None,
    }
}
