//! Each deferred expression owns its lexical context and its position in a body.
//! Conditions, match arms and formatter operands may be prepared in a different
//! order from the order in which their enclosing operation uses them.

use super::{
    BTreeMap, ExprId, FinalFlowLowerer, RuntimeExprSeed, RuntimeFlowMatchArmSeed,
    RuntimeFlowMatchGuardSeed, RuntimeFlowOpSeed, RuntimeFlowTail, RuntimeFlowValueContinuation,
    RuntimePatternSeed, RuntimePlanLowerError, scopes::ScopeContinuationFrame,
};

type Body = Vec<RuntimeFlowOpSeed>;

struct Continuation {
    tail: RuntimeFlowTail,
    scopes: Vec<ScopeContinuationFrame>,
    carriers: BTreeMap<ExprId, RuntimeFlowValueContinuation>,
}

impl Continuation {
    fn lower(self, flow: &mut FinalFlowLowerer<'_>) -> Result<FlowSequence, RuntimePlanLowerError> {
        let previous_scopes = std::mem::replace(&mut flow.scope_continuations, self.scopes);
        let previous_carriers = std::mem::replace(&mut flow.carrier_continuations, self.carriers);
        let lowered = flow.lower_flow_tail_inline(self.tail);
        flow.scope_continuations = previous_scopes;
        flow.carrier_continuations = previous_carriers;
        lowered
    }
}

enum Step {
    Emit(Body),
    Resume(Box<Continuation>),
    StartBody,
    Finish {
        count: usize,
        build: Box<dyn FnOnce(Vec<Body>) -> RuntimeFlowOpSeed>,
    },
}

/// A source-ordered sequence under construction. Only the work stack holds
/// deferred jobs. Completed bodies contain ordinary, fully assembled seeds.
#[derive(Default)]
pub(super) struct FlowSequence {
    steps: Vec<Step>,
}

impl From<Body> for FlowSequence {
    fn from(ops: Body) -> Self {
        if ops.is_empty() {
            Self::default()
        } else {
            Self {
                steps: vec![Step::Emit(ops)],
            }
        }
    }
}

impl From<RuntimeFlowOpSeed> for FlowSequence {
    fn from(op: RuntimeFlowOpSeed) -> Self {
        Self::from(vec![op])
    }
}

impl FlowSequence {
    pub(super) fn push(&mut self, op: RuntimeFlowOpSeed) {
        match self.steps.last_mut() {
            Some(Step::Emit(ops)) => ops.push(op),
            _ => self.steps.push(Step::Emit(vec![op])),
        }
    }

    pub(super) fn extend(&mut self, next: Self) {
        self.steps.extend(next.steps);
    }

    pub(super) fn then(mut self, next: Self) -> Self {
        self.extend(next);
        self
    }

    fn nested(
        bodies: impl IntoIterator<Item = Self>,
        build: impl FnOnce(Vec<Body>) -> RuntimeFlowOpSeed + 'static,
    ) -> Self {
        let mut steps = Vec::new();
        let mut count = 0;
        for body in bodies {
            steps.push(Step::StartBody);
            steps.extend(body.steps);
            count += 1;
        }
        steps.push(Step::Finish {
            count,
            build: Box::new(build),
        });
        Self { steps }
    }

    pub(super) fn wrap(self, build: impl FnOnce(Body) -> RuntimeFlowOpSeed + 'static) -> Self {
        Self::nested([self], move |mut bodies| {
            build(bodies.pop().expect("one nested body"))
        })
    }

    pub(super) fn branch(
        then_ops: Self,
        else_ops: Self,
        build: impl FnOnce(Body, Body) -> RuntimeFlowOpSeed + 'static,
    ) -> Self {
        Self::nested([then_ops, else_ops], move |mut bodies| {
            let otherwise = bodies.pop().expect("else body");
            build(bodies.pop().expect("then body"), otherwise)
        })
    }

    pub(super) fn conditional(condition: RuntimeExprSeed, then_ops: Self, else_ops: Self) -> Self {
        Self::branch(then_ops, else_ops, move |then_ops, else_ops| {
            RuntimeFlowOpSeed::If {
                condition,
                then_ops,
                else_ops,
            }
        })
    }

    pub(super) fn matching(
        scrutinee: RuntimeExprSeed,
        arms: impl IntoIterator<Item = (RuntimePatternSeed, Option<RuntimeFlowMatchGuardSeed>, Self)>,
    ) -> Self {
        let (patterns, bodies): (Vec<_>, Vec<_>) = arms
            .into_iter()
            .map(|(pattern, guard, ops)| ((pattern, guard), ops))
            .unzip();
        Self::nested(bodies, move |bodies| RuntimeFlowOpSeed::Match {
            scrutinee,
            arms: patterns
                .into_iter()
                .zip(bodies)
                .map(|((pattern, guard), ops)| RuntimeFlowMatchArmSeed {
                    pattern,
                    guard,
                    ops,
                })
                .collect(),
        })
    }

    /// Expand depth first into the current body. A linear continuation
    /// chain grows one output vector, without re-copying completed suffixes.
    pub(super) fn resolve(
        self,
        flow: &mut FinalFlowLowerer<'_>,
    ) -> Result<Body, RuntimePlanLowerError> {
        let mut stack = self.steps;
        stack.reverse();
        let mut bodies = vec![Body::new()];
        while let Some(step) = stack.pop() {
            match step {
                Step::Emit(ops) => {
                    let body = bodies.last_mut().expect("root body");
                    if body.is_empty() {
                        *body = ops;
                    } else {
                        body.extend(ops);
                    }
                }
                Step::Resume(job) => {
                    let sequence = job.lower(flow)?;
                    stack.extend(sequence.steps.into_iter().rev());
                }
                Step::StartBody => bodies.push(Body::new()),
                Step::Finish { count, build } => {
                    let children = bodies.split_off(bodies.len() - count);
                    bodies
                        .last_mut()
                        .expect("enclosing body")
                        .push(build(children));
                }
            }
        }
        debug_assert_eq!(bodies.len(), 1);
        Ok(bodies.pop().expect("root body"))
    }
}

impl FinalFlowLowerer<'_> {
    pub(super) fn schedule_tail(&self, tail: RuntimeFlowTail) -> FlowSequence {
        match tail {
            RuntimeFlowTail::None => FlowSequence::default(),
            RuntimeFlowTail::PreparedOps(ops) => ops.into_vec().into(),
            tail => FlowSequence {
                steps: vec![Step::Resume(Box::new(Continuation {
                    tail,
                    scopes: self.scope_continuations.clone(),
                    carriers: self.carrier_continuations.clone(),
                }))],
            },
        }
    }
}
