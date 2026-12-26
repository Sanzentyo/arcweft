//! Bounded projection of immutable scalar return paths. A branch receives
//! its lexical suffix, so an explicit return never evaluates that suffix.

use arcweft_lang_hir::{
    expr::HirThreadBody,
    stmt::{HirConditionalElseBranch, HirContextualStmtBody},
};

use super::{
    ExprId, HirBindingStorage, HirStmtKind, LocalId, MAX_NODES, ProofExpr, ScalarProjection, StmtId,
};

#[derive(Clone, Copy)]
enum Step {
    Statement(StmtId),
    Tail(ExprId),
    Unit,
}

fn append_thread(steps: &mut Vec<Step>, body: &HirThreadBody) -> Option<()> {
    if steps.len().checked_add(body.items().len())? > MAX_NODES {
        return None;
    }
    for item in body.items().iter().rev() {
        steps.push(Step::Statement(item.statement()?));
    }
    Some(())
}

fn append_block(steps: &mut Vec<Step>, block: &HirContextualStmtBody) -> Option<()> {
    match block {
        HirContextualStmtBody::Ordinary { statements, .. } => {
            if steps.len().checked_add(statements.len())? > MAX_NODES {
                return None;
            }
            steps.extend(statements.iter().rev().copied().map(Step::Statement));
            Some(())
        }
        HirContextualStmtBody::Thread(body) => append_thread(steps, body),
    }
}

impl ScalarProjection<'_> {
    pub(super) fn returning_block(
        &mut self,
        statements: &[StmtId],
        tail: ExprId,
        depth: usize,
    ) -> Option<ProofExpr> {
        if statements.len() > self.remaining {
            return None;
        }
        let mut steps = vec![Step::Tail(tail)];
        steps.extend(statements.iter().rev().copied().map(Step::Statement));
        self.path(steps, depth)
    }

    pub(super) fn returning_flow(
        &mut self,
        body: &HirThreadBody,
        depth: usize,
    ) -> Option<ProofExpr> {
        let mut steps = vec![Step::Unit];
        append_thread(&mut steps, body)?;
        self.path(steps, depth)
    }

    fn path(&mut self, mut steps: Vec<Step>, depth: usize) -> Option<ProofExpr> {
        let mut locals = Vec::new();
        let value = self.path_value(&mut steps, depth, &mut locals);
        for local in locals {
            self.bindings.remove(&local);
        }
        value
    }

    fn path_value(
        &mut self,
        steps: &mut Vec<Step>,
        depth: usize,
        bound: &mut Vec<LocalId>,
    ) -> Option<ProofExpr> {
        let child_depth = depth.checked_sub(1)?;
        loop {
            let statement = match steps.pop()? {
                Step::Tail(expression) => return self.expression(expression, depth),
                Step::Unit => return Some(ProofExpr::bool(true)),
                Step::Statement(statement) => statement,
            };
            self.remaining = self.remaining.checked_sub(1)?;
            let stmt = self.module.resolve_stmt(statement).ok()?;
            match stmt.kind() {
                HirStmtKind::Return { value } => return self.expression(*value, depth),
                HirStmtKind::Let {
                    storage: HirBindingStorage::Derived,
                    pattern,
                    initializer,
                    locals,
                    ..
                } => {
                    let value = self.expression(*initializer, depth)?;
                    if let Some(local) = self.bind_pattern(*pattern, locals, value)? {
                        bound.push(local);
                    }
                }
                HirStmtKind::If(branch) => {
                    let condition = self.expression(branch.condition(), child_depth)?;
                    self.remaining = self.remaining.checked_sub(steps.len())?;
                    let mut yes = steps.clone();
                    append_block(&mut yes, branch.then_body())?;
                    match branch.else_branch() {
                        Some(HirConditionalElseBranch::Body(body)) => append_block(steps, body)?,
                        Some(HirConditionalElseBranch::ElseIf(owner)) => {
                            steps.push(Step::Statement(*owner));
                        }
                        None => {}
                    }
                    let no = std::mem::take(steps);
                    return match condition {
                        ProofExpr::Bool(true) => self.path(yes, child_depth),
                        ProofExpr::Bool(false) => self.path(no, child_depth),
                        _ => {
                            let left = self
                                .guarded(&condition, false, |this| this.path(yes, child_depth))?;
                            let right =
                                self.guarded(&condition, true, |this| this.path(no, child_depth))?;
                            Some(ProofExpr::if_then_else(condition, left, right))
                        }
                    };
                }
                // Unsupported control or mutation must leave a mandatory proof unresolved.
                _ => return None,
            }
        }
    }
}
