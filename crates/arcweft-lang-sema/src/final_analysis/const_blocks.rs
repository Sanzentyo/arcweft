//! Closed phase boundaries over selected expressions and lexical bindings.

use super::CheckedStatement;
use std::collections::{BTreeMap, BTreeSet};

use arcweft_lang_hir::{
    expr::{HirComputationBlockKind, HirExprKind},
    identity::{ExprId, LocalId, ScopeId},
    module::HirModule,
    project::HirAnalysisProjectView,
    source_index::{HirExprSourceRole, HirSourceQuery},
    stmt::{HirBindingStorage, HirStmtKind},
};
use arcweft_source::SourceSpan;

use super::{
    CheckedStatementPayload, CheckedSuspensionRole, FinalSemanticAnalysis,
    FinalSemanticAnalysisControl, FinalSemanticAnalysisError as Error, TypeKind,
};
use crate::semantic_coordinate::SemanticCoordinateIndex;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ConstAdmissionError {
    #[error("const requires a closed durable value type, including all variant payloads")]
    Type,
    #[error(
        "const cannot read a runtime binding or a mutated value. Bind the input with let name = const {{ ... }}"
    )]
    Capture,
    #[error("const cannot suspend, use a capability, or perform a runtime effect")]
    Operation,
    #[error("control cannot leave a const block. Use a tail expression for the result")]
    ControlEscape,
    #[error(
        "a residual cannot cross a const boundary. Catch it with result {{ ... }} or option {{ ... }} inside const"
    )]
    ResidualEscape,
    #[error("cyclic dependency between const evaluations")]
    Cycle,
}

impl ConstAdmissionError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Type => "sema.const.type",
            Self::Capture => "sema.const.runtime_capture",
            Self::Operation => "sema.const.operation",
            Self::ControlEscape => "sema.const.control_escape",
            Self::ResidualEscape => "sema.const.residual_escape",
            Self::Cycle => "sema.const.cycle",
        }
    }
}

#[derive(Clone, Debug)]
pub struct CheckedConstBlock {
    owner: ExprId,
    source: SourceSpan,
    captures: BTreeMap<LocalId, ExprId>,
    dependencies: BTreeSet<ExprId>,
}

impl CheckedConstBlock {
    pub const fn owner(&self) -> ExprId {
        self.owner
    }
    pub const fn source(&self) -> &SourceSpan {
        &self.source
    }
    pub const fn captures(&self) -> &BTreeMap<LocalId, ExprId> {
        &self.captures
    }
    pub const fn dependencies(&self) -> &BTreeSet<ExprId> {
        &self.dependencies
    }

    fn invalid(&self, reason: ConstAdmissionError) -> Error {
        Error::InvalidConstBlock {
            source_span: self.source.clone(),
            reason,
        }
    }
}

fn internal_local(module: &HirModule, root: ScopeId, local: LocalId) -> Result<bool, Error> {
    let mut next = Some(
        module
            .resolve_local(local)
            .map_err(|_| Error::InvalidOwner)?
            .scope(),
    );
    while let Some(scope) = next {
        if scope == root {
            return Ok(true);
        }
        next = module
            .resolve_scope(scope)
            .map_err(|_| Error::InvalidOwner)?
            .parent();
    }
    Ok(false)
}

fn admissible(ty: &TypeKind) -> bool {
    use TypeKind as T;
    let mut pending = vec![ty];
    while let Some(ty) = pending.pop() {
        match ty {
            // Nominal fields and cases are checked against the closed runtime layout.
            T::Unit
            | T::Bool
            | T::I8
            | T::I16
            | T::I32
            | T::I64
            | T::I128
            | T::ISize
            | T::U8
            | T::U16
            | T::U32
            | T::U64
            | T::U128
            | T::USize
            | T::Float(_)
            | T::String
            | T::Char
            | T::Bytes
            | T::Duration
            | T::Ref(_)
            | T::DenseNumeric(_)
            | T::FixedVector(_)
            | T::CharacterNominal(_)
            | T::ProjectNominal(_)
            | T::AcceptedNominal(_) => {}
            T::Vec(item)
            | T::Seq(item)
            | T::Range(item)
            | T::Option(item)
            | T::Array {
                item,
                len: crate::types::ArrayLength::Const(_),
            } => pending.push(item),
            T::Tuple(items) => pending.extend(items),
            T::Result { ok, error } => pending.extend([ok.as_ref(), error.as_ref()]),
            _ => return false,
        }
    }
    true
}

pub(super) fn seal(
    project: HirAnalysisProjectView<'_>,
    analysis: &FinalSemanticAnalysis,
    control: FinalSemanticAnalysisControl<'_>,
) -> Result<Box<[CheckedConstBlock]>, Error> {
    let mut blocks = BTreeMap::new();
    let coordinates = SemanticCoordinateIndex::new(analysis.accepted_root_catalog(), analysis);
    for (_, module) in project.modules() {
        let mut roots = BTreeMap::new();
        for (owner, expression) in module.expressions() {
            if let HirExprKind::ComputationBlock(block) = expression.kind()
                && block.kind() == HirComputationBlockKind::Const
                && analysis.expression(owner).is_some()
            {
                roots.insert(owner, block.scope());
            }
        }
        if roots.is_empty() {
            continue;
        }
        let mut constants = BTreeMap::new();
        let mut mutations = BTreeSet::new();
        for (id, statement) in module.statements() {
            control.check()?;
            if let HirStmtKind::Let {
                storage: HirBindingStorage::Derived,
                initializer,
                locals,
                ..
            } = statement.kind()
                && let [local] = locals.as_ref()
                && roots.contains_key(initializer)
            {
                constants.insert(*local, *initializer);
            }
            if let Some(CheckedStatementPayload::Assignment(assignment)) =
                analysis.statement(id).map(CheckedStatement::payload)
            {
                mutations.insert(assignment.place().local());
            }
        }
        for (&owner, &scope) in &roots {
            control.check()?;
            let source = module
                .source_anchor(HirSourceQuery::Expr {
                    owner,
                    role: HirExprSourceRole::Whole,
                })
                .map_err(|_| Error::InvalidOwner)?
                .ok_or(Error::RecoveredOwner)?;
            let mut block = CheckedConstBlock {
                owner,
                source,
                captures: BTreeMap::new(),
                dependencies: BTreeSet::new(),
            };
            let fact = analysis.expression(owner).ok_or(Error::InvalidOwner)?;
            let region = analysis
                .expression_execution_region(owner)
                .ok_or(Error::InvalidOwner)?;
            if !fact.effects().is_empty()
                || region.suspension() != CheckedSuspensionRole::NonSuspending
            {
                return Err(block.invalid(ConstAdmissionError::Operation));
            }
            let root = coordinates
                .expression(owner)
                .map_err(|_| Error::InvalidOwner)?;
            for &statement in region.statements() {
                let checked = analysis.statement(statement).ok_or(Error::InvalidOwner)?;
                if let CheckedStatementPayload::ControlTransfer(target) = checked.payload() {
                    let Some(target) = target.loop_target() else {
                        return Err(block.invalid(ConstAdmissionError::ControlEscape));
                    };
                    let path = target.body().path();
                    if path.root() != root.root() || !path.steps().starts_with(root.steps()) {
                        return Err(block.invalid(ConstAdmissionError::ControlEscape));
                    }
                }
            }
            if !fact.value_type().is_some_and(admissible) {
                return Err(block.invalid(ConstAdmissionError::Type));
            }
            for &id in region.expressions() {
                control.check()?;
                if id != owner && roots.contains_key(&id) {
                    block.dependencies.insert(id);
                }
                let expr = analysis.expression(id).ok_or(Error::InvalidOwner)?;
                if let Some(local) = expr.execution_local_use()
                    && !internal_local(module, scope, local)?
                {
                    let Some(&initializer) = constants
                        .get(&local)
                        .filter(|_| !mutations.contains(&local))
                    else {
                        return Err(block.invalid(ConstAdmissionError::Capture));
                    };
                    block.captures.insert(local, initializer);
                    block.dependencies.insert(initializer);
                }
            }
            blocks.insert(owner, block);
        }
    }
    sorted(blocks, control)
}

fn sorted(
    mut blocks: BTreeMap<ExprId, CheckedConstBlock>,
    control: FinalSemanticAnalysisControl<'_>,
) -> Result<Box<[CheckedConstBlock]>, Error> {
    let mut remaining = BTreeMap::new();
    let mut dependents = BTreeMap::<_, Vec<_>>::new();
    let mut ready = BTreeSet::new();
    for (&owner, block) in &blocks {
        if block.dependencies.is_empty() {
            ready.insert(owner);
        }
        remaining.insert(owner, block.dependencies.len());
        for &dependency in &block.dependencies {
            dependents.entry(dependency).or_default().push(owner);
        }
    }
    let mut result = Vec::with_capacity(blocks.len());
    while let Some(owner) = ready.pop_first() {
        control.check()?;
        result.push(blocks.remove(&owner).ok_or(Error::InvalidOwner)?);
        for dependent in dependents.remove(&owner).unwrap_or_default() {
            let count = remaining.get_mut(&dependent).ok_or(Error::InvalidOwner)?;
            *count = count.checked_sub(1).ok_or(Error::InvalidOwner)?;
            if *count == 0 {
                ready.insert(dependent);
            }
        }
    }
    if let Some((_, block)) = blocks.first_key_value() {
        return Err(block.invalid(ConstAdmissionError::Cycle));
    }
    Ok(result.into_boxed_slice())
}
