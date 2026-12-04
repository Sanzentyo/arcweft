//! Pure-Rust `OxiZ` adapter for Arcweft verification.
//!
//! All expression typing and SMT-LIB construction belongs to
//! `arcweft-verify::smt::SmtProblem`; this crate only executes the declared
//! problem through `OxiZ` and normalizes the result.

use arcweft_verify::smt::{
    ProofExpr, SMT_PROOF_WORK_LIMIT, SmtBackend, SmtCheck, SmtError, SmtLogic, SmtOutcome,
    SmtProblem, SmtSort, SmtSymbolId,
};
use oxiz_core::ast::TermId;
use oxiz_core::smtlib::parse_term;
use oxiz_solver::{Context, SolverResult};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

mod affine_bounds;
mod model;
mod theory_cases;
use theory_cases::{Predicate, TheoryCases};

/// Errors specific to the `OxiZ` adapter.
#[derive(Debug, Error)]
pub enum OxizAdapterError {
    #[error("invalid SMT problem `{problem}`: {message}")]
    InvalidProblem { problem: String, message: String },
    #[error("OxiZ failed to execute SMT-LIB for `{problem}`: {message}")]
    Execute { problem: String, message: String },
    #[error("cannot lower SMT problem `{problem}` to OxiZ terms: {message}")]
    Lower { problem: String, message: String },
    #[error("OxiZ did not return sat/unsat/unknown for `{problem}`: {output}")]
    MissingOutcome { problem: String, output: String },
}

/// Pure-Rust solver adapter using the `OxiZ` context API.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OxizBackend;

impl OxizBackend {
    pub fn check_problem(&self, problem: &SmtProblem) -> Result<SmtCheck, OxizAdapterError> {
        let solver_problem = problem.split_ite_assertions();
        solver_problem
            .validate()
            .map_err(|error| OxizAdapterError::InvalidProblem {
                problem: problem.name.clone(),
                message: error.to_string(),
            })?;
        if solver_problem.logic == SmtLogic::QfUf {
            let conjunction = solver_problem
                .assertions
                .iter()
                .map(|expr| Predicate::new(expr, false))
                .collect::<Vec<_>>();
            return check_conjunction(&solver_problem, &conjunction);
        }
        // OxiZ can return a model that violates a common arithmetic constraint
        // when a disjunction is in the same context. Give its theory solver
        // each exact conjunctive case, and prove the query only if all close.
        let mut cases = TheoryCases::new(&solver_problem.assertions, &solver_problem.symbols);
        let mut remaining = SMT_PROOF_WORK_LIMIT;
        let mut unknown = None;
        loop {
            match cases.next(&mut remaining) {
                Ok(Some(case)) => {
                    let checked = check_conjunction(&solver_problem, &case)?;
                    match checked.outcome {
                        SmtOutcome::Sat => return Ok(checked),
                        SmtOutcome::Unknown => unknown = Some(checked),
                        SmtOutcome::Unsat => {}
                    }
                }
                Ok(None) => {
                    return Ok(unknown.unwrap_or_else(|| {
                        SmtCheck::new(SmtOutcome::Unsat).with_raw_output("unsat")
                    }));
                }
                Err(()) => {
                    return Ok(SmtCheck::new(SmtOutcome::Unknown)
                        .with_raw_output("arithmetic proof case work limit reached"));
                }
            }
        }
    }
}

fn check_conjunction(
    problem: &SmtProblem,
    assertions: &[Predicate<'_>],
) -> Result<SmtCheck, OxizAdapterError> {
    if affine_bounds::contradicts(assertions) {
        return Ok(SmtCheck::new(SmtOutcome::Unsat).with_raw_output("unsat"));
    }
    if assertions
        .iter()
        .any(|predicate| has_wide_integer(predicate.expression))
    {
        return Ok(SmtCheck::new(SmtOutcome::Unknown)
            .with_raw_output("OxiZ arithmetic cannot lower an integer outside its signed range"));
    }
    let mut context = Context::new();
    context.set_logic(problem.logic.as_smt_lib());
    let symbols = declare_symbols(&mut context, problem);
    let solve = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for predicate in assertions {
            let term =
                lower_expr(&mut context, &symbols, predicate.expression).map_err(|message| {
                    OxizAdapterError::Lower {
                        problem: problem.name.clone(),
                        message,
                    }
                })?;
            let term = if predicate.negated {
                context.terms.mk_not(term)
            } else {
                term
            };
            context.assert(term);
        }
        Ok::<_, OxizAdapterError>(context.check_sat())
    }))
    .map_err(|panic| OxizAdapterError::Execute {
        problem: problem.name.clone(),
        message: panic
            .downcast_ref::<&str>()
            .map(|message| (*message).to_owned())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "the embedded solver aborted the check".to_owned()),
    })??;
    let outcome = match solve {
        SolverResult::Sat => SmtOutcome::Sat,
        SolverResult::Unsat => SmtOutcome::Unsat,
        SolverResult::Unknown => SmtOutcome::Unknown,
    };
    let model = if outcome.is_counterexample() {
        let Some(model) = collect_model(&context, problem, assertions) else {
            return Ok(SmtCheck::new(SmtOutcome::Unknown)
                .with_raw_output("OxiZ model does not establish the counterexample"));
        };
        model
    } else {
        BTreeMap::new()
    };
    Ok(SmtCheck::new(outcome)
        .with_model(model)
        .with_raw_output(outcome.as_str()))
}

impl SmtBackend for OxizBackend {
    fn name(&self) -> &'static str {
        "oxiz"
    }

    fn check(&self, problem: &SmtProblem) -> Result<SmtCheck, SmtError> {
        self.check_problem(problem)
            .map_err(|error| SmtError::new(error.to_string()))
    }
}

fn collect_model(
    context: &Context,
    problem: &SmtProblem,
    assertions: &[Predicate<'_>],
) -> Option<BTreeMap<String, String>> {
    let model = context
        .get_model()?
        .into_iter()
        .map(|(name, _, value)| (name, value))
        .collect::<BTreeMap<_, _>>();
    if !model::satisfies(&problem.symbols, assertions, &model) {
        return None;
    }
    let requested = problem
        .model_symbols
        .iter()
        .map(SmtSymbolId::as_str)
        .collect::<BTreeSet<_>>();
    Some(
        model
            .into_iter()
            .filter(|(name, _)| requested.contains(name.as_str()))
            .collect(),
    )
}

fn has_wide_integer(expr: &ProofExpr) -> bool {
    match expr {
        ProofExpr::Int(value) => match value.as_str().parse::<i64>() {
            Ok(value) => value == i64::MIN,
            Err(_) => true,
        },
        ProofExpr::Bool(_) | ProofExpr::Var(_) => false,
        ProofExpr::Not { expr } | ProofExpr::Neg { expr } => has_wide_integer(expr),
        ProofExpr::And { exprs } | ProofExpr::Or { exprs } | ProofExpr::Add { terms: exprs } => {
            exprs.iter().any(has_wide_integer)
        }
        ProofExpr::Implies {
            premise: lhs,
            consequence: rhs,
        }
        | ProofExpr::Eq { lhs, rhs }
        | ProofExpr::Le { lhs, rhs }
        | ProofExpr::Lt { lhs, rhs }
        | ProofExpr::Ge { lhs, rhs }
        | ProofExpr::Gt { lhs, rhs }
        | ProofExpr::Sub { lhs, rhs }
        | ProofExpr::Mul { lhs, rhs } => has_wide_integer(lhs) || has_wide_integer(rhs),
        ProofExpr::Ite {
            condition,
            then_expr,
            else_expr,
        } => {
            has_wide_integer(condition)
                || has_wide_integer(then_expr)
                || has_wide_integer(else_expr)
        }
    }
}

fn declare_symbols(context: &mut Context, problem: &SmtProblem) -> BTreeMap<SmtSymbolId, TermId> {
    problem
        .symbols
        .iter()
        .map(|symbol| {
            let sort = match symbol.sort {
                SmtSort::Bool => context.terms.sorts.bool_sort,
                SmtSort::Int => context.terms.sorts.int_sort,
            };
            let term = context.declare_const(symbol.id.as_str(), sort);
            (symbol.id.clone(), term)
        })
        .collect()
}

fn lower_expr(
    context: &mut Context,
    symbols: &BTreeMap<SmtSymbolId, TermId>,
    expr: &ProofExpr,
) -> Result<TermId, String> {
    if let Some(value) = affine_bounds::constant_comparison(Predicate::new(expr, false)) {
        return Ok(context.terms.mk_bool(value));
    }
    Ok(match expr {
        ProofExpr::Bool(value) => context.terms.mk_bool(*value),
        ProofExpr::Int(value) => {
            parse_term(value.as_str(), &mut context.terms).map_err(|error| {
                format!(
                    "OxiZ rejected canonical SMT integer `{}`: {error}",
                    value.as_str()
                )
            })?
        }
        ProofExpr::Var(id) => *symbols
            .get(id)
            .ok_or_else(|| format!("undeclared symbol `{id}`"))?,
        ProofExpr::Not { expr } => {
            let expr = lower_expr(context, symbols, expr)?;
            context.terms.mk_not(expr)
        }
        ProofExpr::Neg { expr } => {
            let expr = lower_expr(context, symbols, expr)?;
            let zero = context.terms.mk_int(0);
            context.terms.mk_sub(zero, expr)
        }
        ProofExpr::And { exprs } => {
            let terms = lower_exprs(context, symbols, exprs)?;
            context.terms.mk_and(terms)
        }
        ProofExpr::Or { exprs } => {
            let terms = lower_exprs(context, symbols, exprs)?;
            context.terms.mk_or(terms)
        }
        ProofExpr::Implies {
            premise,
            consequence,
        } => {
            let premise = lower_expr(context, symbols, premise)?;
            let consequence = lower_expr(context, symbols, consequence)?;
            context.terms.mk_implies(premise, consequence)
        }
        ProofExpr::Eq { lhs, rhs } => {
            let lhs = lower_expr(context, symbols, lhs)?;
            let rhs = lower_expr(context, symbols, rhs)?;
            context.terms.mk_eq(lhs, rhs)
        }
        ProofExpr::Le { lhs, rhs } => {
            let lhs = lower_expr(context, symbols, lhs)?;
            let rhs = lower_expr(context, symbols, rhs)?;
            context.terms.mk_le(lhs, rhs)
        }
        ProofExpr::Lt { lhs, rhs } => {
            let lhs = lower_expr(context, symbols, lhs)?;
            let rhs = lower_expr(context, symbols, rhs)?;
            context.terms.mk_lt(lhs, rhs)
        }
        ProofExpr::Ge { lhs, rhs } => {
            let lhs = lower_expr(context, symbols, lhs)?;
            let rhs = lower_expr(context, symbols, rhs)?;
            context.terms.mk_ge(lhs, rhs)
        }
        ProofExpr::Gt { lhs, rhs } => {
            let lhs = lower_expr(context, symbols, lhs)?;
            let rhs = lower_expr(context, symbols, rhs)?;
            context.terms.mk_gt(lhs, rhs)
        }
        ProofExpr::Add { terms } => {
            let terms = lower_exprs(context, symbols, terms)?;
            context.terms.mk_add(terms)
        }
        ProofExpr::Sub { lhs, rhs } => {
            let lhs = lower_expr(context, symbols, lhs)?;
            let rhs = lower_expr(context, symbols, rhs)?;
            context.terms.mk_sub(lhs, rhs)
        }
        ProofExpr::Mul { lhs, rhs } => {
            let lhs = lower_expr(context, symbols, lhs)?;
            let rhs = lower_expr(context, symbols, rhs)?;
            context.terms.mk_mul([lhs, rhs])
        }
        ProofExpr::Ite {
            condition,
            then_expr,
            else_expr,
        } => {
            let condition = lower_expr(context, symbols, condition)?;
            let then_expr = lower_expr(context, symbols, then_expr)?;
            let else_expr = lower_expr(context, symbols, else_expr)?;
            context.terms.mk_ite(condition, then_expr, else_expr)
        }
    })
}

fn lower_exprs(
    context: &mut Context,
    symbols: &BTreeMap<SmtSymbolId, TermId>,
    exprs: &[ProofExpr],
) -> Result<Vec<TermId>, String> {
    exprs
        .iter()
        .map(|expr| lower_expr(context, symbols, expr))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_verify::smt::SmtSymbol;
    use oxiz_core::smtlib::Printer;

    #[test]
    fn boolean_identity_is_proven() {
        let problem = SmtProblem::counterexample(
            "identity",
            vec![SmtSymbol::new("p", SmtSort::Bool)],
            [ProofExpr::var("p")],
            ProofExpr::var("p"),
            Vec::new(),
        );
        let check = OxizBackend
            .check_problem(&problem)
            .expect("OxiZ checks declared Boolean problem");
        assert!(check.proves_claim());
    }

    #[test]
    fn integer_bug_returns_a_counterexample_model() {
        let problem = SmtProblem::counterexample(
            "bad_debit",
            vec![
                SmtSymbol::new("balance", SmtSort::Int),
                SmtSymbol::new("price", SmtSort::Int),
                SmtSymbol::new("result", SmtSort::Int),
            ],
            [
                ProofExpr::greater_equal(ProofExpr::var("price"), ProofExpr::int(0)),
                ProofExpr::greater_equal(ProofExpr::var("balance"), ProofExpr::var("price")),
                ProofExpr::equal(
                    ProofExpr::var("result"),
                    ProofExpr::subtract(
                        ProofExpr::subtract(ProofExpr::var("balance"), ProofExpr::var("price")),
                        ProofExpr::int(1),
                    ),
                ),
            ],
            ProofExpr::greater_equal(ProofExpr::var("result"), ProofExpr::int(0)),
            ["balance", "price", "result"]
                .into_iter()
                .map(SmtSymbolId::from)
                .collect(),
        );
        let check = OxizBackend
            .check_problem(&problem)
            .expect("OxiZ checks LIA problem");
        assert_eq!(check.outcome, SmtOutcome::Sat);
        assert!(!check.model.is_empty());
    }

    #[test]
    fn u128_max_literal_is_lowered_without_narrowing() {
        let mut context = Context::new();
        let term = lower_expr(
            &mut context,
            &BTreeMap::new(),
            &ProofExpr::natural(u128::MAX),
        )
        .expect("OxiZ accepts the exact arbitrary-precision numeral");

        assert_eq!(
            Printer::new(&context.terms).print_term(term),
            u128::MAX.to_string()
        );
    }

    #[test]
    fn ite_body_relation_is_proven_after_core_split() {
        let result = ProofExpr::var("result");
        let value = ProofExpr::var("value");
        let problem = SmtProblem::counterexample(
            "clamp_lower_bound",
            vec![
                SmtSymbol::new("value", SmtSort::Int),
                SmtSymbol::new("result", SmtSort::Int),
            ],
            [ProofExpr::equal(
                result.clone(),
                ProofExpr::if_then_else(
                    ProofExpr::less_than(value.clone(), ProofExpr::int(0)),
                    ProofExpr::int(0),
                    value,
                ),
            )],
            ProofExpr::greater_equal(result, ProofExpr::int(0)),
            Vec::new(),
        );
        let check = OxizBackend
            .check_problem(&problem)
            .expect("OxiZ checks split ITE body relation");
        assert!(check.proves_claim());
    }

    #[test]
    fn monotone_addition_is_proven() {
        let result = ProofExpr::var("result");
        let progress = ProofExpr::var("progress");
        let step = ProofExpr::var("step");
        let problem = SmtProblem::counterexample(
            "monotone_addition",
            vec![
                SmtSymbol::new("progress", SmtSort::Int),
                SmtSymbol::new("step", SmtSort::Int),
                SmtSymbol::new("result", SmtSort::Int),
            ],
            [
                ProofExpr::greater_equal(progress.clone(), ProofExpr::int(0)),
                ProofExpr::greater_equal(step.clone(), ProofExpr::int(0)),
                ProofExpr::equal(result.clone(), ProofExpr::add([progress.clone(), step])),
            ],
            ProofExpr::greater_equal(result, progress),
            Vec::new(),
        );
        let check = OxizBackend
            .check_problem(&problem)
            .expect("OxiZ checks monotone addition");
        assert!(check.proves_claim(), "{check:?}");
    }

    #[test]
    fn integer_proof_preserves_domains_and_folds_wide_closed_comparisons() {
        let value = ProofExpr::var("value");
        let incremented = ProofExpr::add([value.clone(), ProofExpr::int(1)]);
        let increment = SmtProblem::counterexample(
            "increment_u8",
            vec![SmtSymbol::new("value", SmtSort::Int)],
            [
                ProofExpr::greater_equal(value.clone(), ProofExpr::int(0)),
                ProofExpr::less_equal(value.clone(), ProofExpr::int(255)),
            ],
            ProofExpr::implies(
                ProofExpr::less_than(value.clone(), ProofExpr::int(255)),
                ProofExpr::conjunction([
                    ProofExpr::greater_than(incremented.clone(), value),
                    ProofExpr::greater_equal(incremented.clone(), ProofExpr::int(0)),
                    ProofExpr::less_equal(incremented, ProofExpr::int(255)),
                ]),
            ),
            vec![SmtSymbolId::from("value")],
        );
        let ground = SmtProblem::counterexample(
            "closed_integer_sum",
            Vec::new(),
            [],
            ProofExpr::conjunction([
                ProofExpr::equal(
                    ProofExpr::add([ProofExpr::natural(u128::MAX - 1), ProofExpr::int(1)]),
                    ProofExpr::natural(u128::MAX),
                ),
                ProofExpr::greater_equal(ProofExpr::int(42), ProofExpr::int(i64::MIN)),
            ]),
            Vec::new(),
        );
        for problem in [increment, ground] {
            let check = OxizBackend.check_problem(&problem).unwrap();
            assert!(check.proves_claim(), "{}: {check:?}", problem.name);
        }
    }

    #[test]
    fn wide_reordered_sum_bounds_close_the_same_affine_expression() {
        let a = ProofExpr::var("a");
        let b = ProofExpr::var("b");
        let maximum = ProofExpr::natural(u64::MAX.into());
        let problem = SmtProblem::counterexample(
            "wide_sum",
            vec![
                SmtSymbol::new("a", SmtSort::Int),
                SmtSymbol::new("b", SmtSort::Int),
            ],
            [ProofExpr::less_equal(
                a.clone(),
                ProofExpr::subtract(maximum.clone(), b.clone()),
            )],
            ProofExpr::less_equal(ProofExpr::add([b, a]), maximum),
            Vec::new(),
        );
        assert_eq!(
            OxizBackend.check_problem(&problem).unwrap().outcome,
            SmtOutcome::Unsat
        );
    }

    #[test]
    fn wide_arithmetic_without_exact_discharge_has_no_counterexample_claim() {
        let a = ProofExpr::var("a");
        let problem = SmtProblem::counterexample(
            "wide_model",
            vec![SmtSymbol::new("a", SmtSort::Int)],
            [],
            ProofExpr::less_equal(a, ProofExpr::natural(u64::MAX.into())),
            vec![SmtSymbolId::from("a")],
        );
        let check = OxizBackend.check_problem(&problem).unwrap();
        assert_eq!(check.outcome, SmtOutcome::Unknown);
        assert!(check.model.is_empty());
    }
}
