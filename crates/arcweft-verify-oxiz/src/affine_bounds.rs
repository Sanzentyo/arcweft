//! Exact affine bounds used before `OxiZ` enters its fixed-width theory.

use std::collections::{BTreeMap, BTreeSet};

use arcweft_verify::smt::{ProofExpr, SmtSymbolId};
use num_bigint::{BigInt, Sign};

use super::theory_cases::Predicate;

#[derive(Default)]
struct Affine<'a> {
    terms: BTreeMap<&'a SmtSymbolId, BigInt>,
    offset: BigInt,
}

impl<'a> Affine<'a> {
    fn read(expression: &'a ProofExpr) -> Option<Self> {
        Some(match expression {
            ProofExpr::Int(value) => Self {
                terms: BTreeMap::new(),
                offset: value.as_str().parse().ok()?,
            },
            ProofExpr::Var(id) => Self {
                terms: BTreeMap::from([(id, BigInt::from(1))]),
                offset: BigInt::default(),
            },
            ProofExpr::Neg { expr } => Self::read(expr)?.scale(&BigInt::from(-1)),
            ProofExpr::Add { terms } => terms.iter().try_fold(Self::default(), |sum, term| {
                Some(sum.add(Self::read(term)?))
            })?,
            ProofExpr::Sub { lhs, rhs } => {
                Self::read(lhs)?.add(Self::read(rhs)?.scale(&BigInt::from(-1)))
            }
            ProofExpr::Mul { lhs, rhs } => {
                let left = Self::read(lhs)?;
                let right = Self::read(rhs)?;
                if left.terms.is_empty() {
                    right.scale(&left.offset)
                } else if right.terms.is_empty() {
                    left.scale(&right.offset)
                } else {
                    return None;
                }
            }
            _ => return None,
        })
    }

    fn add(mut self, right: Self) -> Self {
        self.offset += right.offset;
        for (symbol, coefficient) in right.terms {
            *self.terms.entry(symbol).or_default() += coefficient;
        }
        self.terms
            .retain(|_, coefficient| coefficient.sign() != Sign::NoSign);
        self
    }

    fn scale(mut self, factor: &BigInt) -> Self {
        self.offset *= factor;
        if factor.sign() == Sign::NoSign {
            self.terms.clear();
        } else {
            for coefficient in self.terms.values_mut() {
                *coefficient *= factor;
            }
        }
        self
    }
}

#[derive(Clone, Copy)]
enum Relation {
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Equal,
    Unequal,
}

impl Relation {
    fn negate(self) -> Self {
        match self {
            Self::Less => Self::GreaterEqual,
            Self::LessEqual => Self::Greater,
            Self::Greater => Self::LessEqual,
            Self::GreaterEqual => Self::Less,
            Self::Equal => Self::Unequal,
            Self::Unequal => Self::Equal,
        }
    }

    fn holds(self, sign: Sign) -> bool {
        match self {
            Self::Less => sign == Sign::Minus,
            Self::LessEqual => sign != Sign::Plus,
            Self::Greater => sign == Sign::Plus,
            Self::GreaterEqual => sign != Sign::Minus,
            Self::Equal => sign == Sign::NoSign,
            Self::Unequal => sign != Sign::NoSign,
        }
    }
}

#[derive(Default)]
struct Bounds {
    min: Option<BigInt>,
    max: Option<BigInt>,
    excluded: BTreeSet<BigInt>,
}

impl Bounds {
    fn tighten_lower(&mut self, min: BigInt) {
        if self.min.as_ref().is_none_or(|existing| &min > existing) {
            self.min = Some(min);
        }
    }

    fn tighten_upper(&mut self, max: BigInt) {
        if self.max.as_ref().is_none_or(|existing| &max < existing) {
            self.max = Some(max);
        }
    }

    fn impossible(&self) -> bool {
        let (Some(min), Some(max)) = (&self.min, &self.max) else {
            return false;
        };
        if min > max {
            return true;
        }
        let width = max - min + 1u8;
        width <= BigInt::from(self.excluded.range::<BigInt, _>(min..=max).count())
    }
}

pub(super) fn contradicts(case: &[Predicate<'_>]) -> bool {
    let mut expressions = BTreeMap::<_, Bounds>::new();
    for predicate in case {
        let Some((difference, relation)) = comparison(*predicate) else {
            continue;
        };
        if !constrain(difference, relation, &mut expressions) {
            return true;
        }
    }
    if expressions.values().any(Bounds::impossible) {
        return true;
    }

    let symbol_bounds = expressions
        .iter()
        .filter(|(terms, _)| terms.len() == 1)
        .filter_map(|(terms, bounds)| terms.first_key_value().map(|(id, _)| (*id, bounds)))
        .collect::<BTreeMap<_, _>>();
    expressions
        .iter()
        .filter(|(terms, _)| terms.len() > 1)
        .any(|(terms, bounds)| {
            bounds.max.as_ref().is_some_and(|max| {
                independent_bound(terms, &symbol_bounds, true).is_some_and(|min| &min > max)
            }) || bounds.min.as_ref().is_some_and(|min| {
                independent_bound(terms, &symbol_bounds, false).is_some_and(|max| &max < min)
            })
        })
}

fn independent_bound(
    terms: &BTreeMap<&SmtSymbolId, BigInt>,
    symbols: &BTreeMap<&SmtSymbolId, &Bounds>,
    lower: bool,
) -> Option<BigInt> {
    terms
        .iter()
        .try_fold(BigInt::default(), |sum, (id, coefficient)| {
            let bounds = symbols.get(id)?;
            let bound = if lower == (coefficient.sign() == Sign::Plus) {
                bounds.min.as_ref()?
            } else {
                bounds.max.as_ref()?
            };
            Some(sum + coefficient * bound)
        })
}

pub(super) fn constant_comparison(predicate: Predicate<'_>) -> Option<bool> {
    let (difference, relation) = comparison(predicate)?;
    difference
        .terms
        .is_empty()
        .then(|| relation.holds(difference.offset.sign()))
}

fn comparison(predicate: Predicate<'_>) -> Option<(Affine<'_>, Relation)> {
    let (left, right, relation) = match predicate.expression {
        ProofExpr::Le { lhs, rhs } => (lhs, rhs, Relation::LessEqual),
        ProofExpr::Lt { lhs, rhs } => (lhs, rhs, Relation::Less),
        ProofExpr::Ge { lhs, rhs } => (lhs, rhs, Relation::GreaterEqual),
        ProofExpr::Gt { lhs, rhs } => (lhs, rhs, Relation::Greater),
        ProofExpr::Eq { lhs, rhs } => (lhs, rhs, Relation::Equal),
        _ => return None,
    };
    let relation = if predicate.negated {
        relation.negate()
    } else {
        relation
    };
    let difference = Affine::read(left)?.add(Affine::read(right)?.scale(&BigInt::from(-1)));
    Some((difference, relation))
}

fn constrain<'a>(
    mut difference: Affine<'a>,
    relation: Relation,
    expressions: &mut BTreeMap<BTreeMap<&'a SmtSymbolId, BigInt>, Bounds>,
) -> bool {
    if difference.terms.is_empty() {
        return relation.holds(difference.offset.sign());
    }
    if matches!(relation, Relation::Greater | Relation::GreaterEqual) {
        difference = difference.scale(&BigInt::from(-1));
    }
    if matches!(relation, Relation::Less | Relation::Greater) {
        difference.offset += 1;
    }
    let first = difference
        .terms
        .values()
        .next()
        .expect("a nonconstant affine expression has a coefficient");
    // Bounds on equal integer expressions share a row, even when written
    // with different term order or opposite signs. Preserve the stronger
    // normalization of scaled single-variable bounds.
    let coefficient = if difference.terms.len() == 1 {
        first.clone()
    } else {
        BigInt::from(if first.sign() == Sign::Minus { -1 } else { 1 })
    };
    for value in difference.terms.values_mut() {
        *value /= &coefficient;
    }
    let bounds = expressions.entry(difference.terms).or_default();
    let offset = difference.offset;
    match relation {
        Relation::Equal | Relation::Unequal => {
            let numerator = -offset;
            let exact = (&numerator % &coefficient).sign() == Sign::NoSign;
            if !exact {
                return matches!(relation, Relation::Unequal);
            }
            let value = numerator / coefficient;
            if matches!(relation, Relation::Equal) {
                bounds.tighten_lower(value.clone());
                bounds.tighten_upper(value);
            } else {
                bounds.excluded.insert(value);
            }
        }
        _ if coefficient.sign() == Sign::Plus => {
            let numerator = -offset;
            let mut upper = &numerator / &coefficient;
            if (numerator % coefficient).sign() == Sign::Minus {
                upper -= 1;
            }
            bounds.tighten_upper(upper);
        }
        _ => {
            let denominator = -coefficient;
            let mut lower = &offset / &denominator;
            if (offset % denominator).sign() == Sign::Plus {
                lower += 1;
            }
            bounds.tighten_lower(lower);
        }
    }
    true
}
