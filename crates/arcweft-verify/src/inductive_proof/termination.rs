//! Structural descent of definitions before their equations may be unfolded.

use std::collections::{BTreeMap, BTreeSet};

use arcweft_lang_hir::identity::{ItemId, LocalId};

use super::term::{Depth, Exhausted, Expression, MAX_DEPTH, Pattern, Work, descend};

pub(super) fn calls(
    expression: &Expression,
    work: &mut Work,
) -> Result<BTreeSet<ItemId>, Exhausted> {
    let mut pending = vec![expression];
    let mut calls = BTreeSet::new();
    while let Some(expression) = pending.pop() {
        work.spend(1)?;
        match expression {
            Expression::Call(declaration, arguments) => {
                calls.insert(*declaration);
                pending.extend(arguments);
            }
            Expression::Construct(_, items) | Expression::Apply(_, items) => {
                pending.extend(items);
            }
            Expression::If(condition, yes, no) => {
                pending.extend([condition.as_ref(), yes.as_ref(), no.as_ref()]);
            }
            Expression::Match(scrutinee, arms) => {
                pending.push(scrutinee);
                pending.extend(arms.iter().map(|(_, value)| value));
            }
            Expression::Bool(_)
            | Expression::Unit
            | Expression::Local(_)
            | Expression::Integer(..) => {}
        }
    }
    Ok(calls)
}

#[derive(Clone, Copy)]
enum Origin {
    Original,
    Child,
}

pub(super) fn decreases(
    owner: ItemId,
    parameters: &[(LocalId, super::term::SortId)],
    body: &Expression,
    work: &mut Work,
) -> Result<bool, Exhausted> {
    for (ordinal, &(parameter, _)) in parameters.iter().enumerate() {
        let mut origins = BTreeMap::from([(parameter, Origin::Original)]);
        if checked(owner, ordinal, body, &mut origins, work, MAX_DEPTH)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn checked(
    owner: ItemId,
    ordinal: usize,
    expression: &Expression,
    origins: &mut BTreeMap<LocalId, Origin>,
    work: &mut Work,
    depth: Depth,
) -> Result<bool, Exhausted> {
    work.spend(1)?;
    let child = descend(depth)?;
    match expression {
        Expression::Call(declaration, operands) => {
            if *declaration == owner
                && !matches!(operands.get(ordinal), Some(Expression::Local(local))
                    if matches!(origins.get(local), Some(Origin::Child)))
            {
                return Ok(false);
            }
            for operand in operands {
                if !checked(owner, ordinal, operand, origins, work, child)? {
                    return Ok(false);
                }
            }
        }
        Expression::Construct(_, items) | Expression::Apply(_, items) => {
            for item in items {
                if !checked(owner, ordinal, item, origins, work, child)? {
                    return Ok(false);
                }
            }
        }
        Expression::If(condition, yes, no) => {
            for operand in [condition, yes, no] {
                if !checked(owner, ordinal, operand, origins, work, child)? {
                    return Ok(false);
                }
            }
        }
        Expression::Match(scrutinee, arms) => {
            if !checked(owner, ordinal, scrutinee, origins, work, child)? {
                return Ok(false);
            }
            let origin = match scrutinee.as_ref() {
                Expression::Local(local) => origins.get(local).copied(),
                _ => None,
            };
            for (pattern, value) in arms {
                let mut bound = Vec::new();
                if let Some(origin) = origin {
                    bind_origins(pattern, origin, origins, &mut bound, work, child)?;
                }
                let valid = checked(owner, ordinal, value, origins, work, child)?;
                for local in bound {
                    origins.remove(&local);
                }
                if !valid {
                    return Ok(false);
                }
            }
        }
        Expression::Local(_) | Expression::Unit | Expression::Bool(_) | Expression::Integer(..) => {
        }
    }
    Ok(true)
}

fn bind_origins(
    pattern: &Pattern,
    origin: Origin,
    origins: &mut BTreeMap<LocalId, Origin>,
    bound: &mut Vec<LocalId>,
    work: &mut Work,
    depth: Depth,
) -> Result<(), Exhausted> {
    work.spend(1)?;
    match pattern {
        Pattern::Discard => {}
        Pattern::Bind(local) => {
            if origins.insert(*local, origin).is_some() {
                return Err(Exhausted);
            }
            bound.push(*local);
        }
        Pattern::Construct(_, children) => {
            let child = descend(depth)?;
            for pattern in children {
                bind_origins(pattern, Origin::Child, origins, bound, work, child)?;
            }
        }
    }
    Ok(())
}
