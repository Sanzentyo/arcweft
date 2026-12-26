use crate::audio::RuntimeAudioCommand;
use crate::line_task::LineOutRequest;
use crate::time::LogicalDuration;
use crate::value::{RuntimeExpr, RuntimeValue, runtime_value_label};
use serde::{Deserialize, Serialize};
use thiserror::Error;

mod assertion_identity;
mod registry;

pub use assertion_identity::{
    RuntimeArtifactFingerprint, RuntimeAssertionGuardId, RuntimeIdentityDecodeError,
};
pub(crate) use registry::{
    RuntimePreparedRegistryDrop, RuntimePreparedRegistryMutation, RuntimeRegistryLineChange,
    RuntimeRegistrySourceValidator, RuntimeRegistryWritePreparation,
};
pub use registry::{
    RuntimeRegistryDropTarget, RuntimeRegistryError, RuntimeRegistryReadKind,
    RuntimeRegistryStateUpdate,
};
pub(crate) use registry::{RuntimeRegistryOwner, RuntimeRegistryWriteSource, RuntimeScopeRegistry};

#[derive(Clone, Debug, PartialEq)]
pub enum LineEffectRequest {
    Wait(RuntimeWaitTarget),
    Audio(Box<RuntimeAudioCommand>),
    Call(RuntimeCall),
    Log(RuntimeLog),
    SignalWrite(RuntimeAssignment),
    MetricWrite(RuntimeAssignment),
    EmitEvent(RuntimeEvent),
    Out(LineOutRequest),
    Return(String),
    Panic(String),
    Fail(String),
    Bail(String),
    Ensure {
        condition: String,
        message: String,
    },
    Assert(RuntimeAssertion),
    Close(String),
    Select(String),
    Break {
        label: Option<String>,
        value: Option<String>,
    },
    Continue {
        label: Option<String>,
    },
}

/// Control carried by one evaluated request. Both engines honor the same
/// distinction between diagnostic assertions and mandatory contract guards.
pub(crate) enum EffectControl {
    Return(String),
    Failed(String),
}

impl LineEffectRequest {
    pub(crate) fn failure_message(&self) -> Option<&str> {
        match self {
            Self::Panic(message) | Self::Fail(message) | Self::Bail(message) => Some(message),
            Self::Assert(assertion) if assertion.profile().terminates_on_failure() => {
                Some(assertion.message())
            }
            _ => None,
        }
    }

    pub(crate) fn control(&self) -> Option<EffectControl> {
        match self {
            Self::Return(value) => Some(EffectControl::Return(value.clone())),
            _ => self
                .failure_message()
                .map(|message| EffectControl::Failed(message.to_owned())),
        }
    }

    /// A materialized assertion in the line effect stream denotes a failed
    /// condition. Its profile decides separately whether execution terminates.
    #[must_use]
    pub fn assertion_failure(&self) -> Option<RuntimeAssertionFailure> {
        match self {
            Self::Assert(assertion) => Some(RuntimeAssertionFailure::new(assertion.clone())),
            _ => None,
        }
    }

    /// Compact display shared by source and bundle run reports. Values and
    /// diagnostic identities travel separately through their typed fields.
    #[must_use]
    pub fn summary_label(&self) -> String {
        match self {
            Self::Wait(RuntimeWaitTarget::Duration(duration)) => {
                format!("wait({}ns)", duration.as_nanos())
            }
            Self::Call(call) => format!("call {}", call.callee),
            Self::Log(log) => format!("log.{}", log.level),
            Self::SignalWrite(write) => format!("signal.set {}", write.target),
            Self::MetricWrite(write) => format!("metric.set {}", write.target),
            Self::EmitEvent(event) => format!("event.emit {}", event.event),
            Self::Out(_) => "out".to_owned(),
            Self::Return(_) => "return".to_owned(),
            Self::Panic(_) => "panic".to_owned(),
            Self::Fail(_) => "fail".to_owned(),
            Self::Bail(_) => "bail".to_owned(),
            Self::Ensure { .. } => "ensure".to_owned(),
            Self::Assert(assertion) => assertion.profile().effect_label().to_owned(),
            Self::Close(_) => "close".to_owned(),
            Self::Select(_) => "select".to_owned(),
            Self::Break { .. } => "break".to_owned(),
            Self::Continue { .. } => "continue".to_owned(),
            Self::Audio(command) => format!("audio.{}", command.operation_name()),
        }
    }

    pub const fn is_audio(&self) -> bool {
        matches!(self, Self::Audio(_))
    }

    pub fn audio(&self) -> Option<&RuntimeAudioCommand> {
        match self {
            Self::Audio(command) => Some(command.as_ref()),
            _ => None,
        }
    }
}

/// Effect request whose value arguments are evaluated at the owning runtime
/// instruction instead of being preserved as source-text labels.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeEffectExpr<Expression = RuntimeExpr> {
    /// A logical-clock wait whose Duration is evaluated exactly once.
    Wait(Expression),
    Log {
        level: String,
        message: Expression,
        fields: Vec<RuntimeEffectFieldExpr<Expression>>,
    },
    SignalWrite {
        target: Expression,
        value: Expression,
    },
    MetricWrite {
        target: Expression,
        value: Expression,
    },
    RegistryWrite {
        key: arcweft_id::LifetimeRegistryKey,
        value: Expression,
    },
    RegistryDrop {
        target: RuntimeRegistryDropTarget<crate::pattern::RuntimeSemanticTypeId>,
        policy: RuntimeDropPolicyExpr<Expression>,
    },
    EmitEvent {
        event: Expression,
        fields: Vec<RuntimeEffectFieldExpr<Expression>>,
    },
    EmitAction {
        payload: Expression,
    },
    Panic(Expression),
    Fail(Expression),
    Bail(Expression),
    Ensure {
        condition: Expression,
        message: Expression,
    },
    Drop {
        target: Expression,
        policy: RuntimeDropPolicyExpr<Expression>,
    },
    Assert {
        guard: RuntimeAssertionGuardId,
        condition: Expression,
        message: String,
        profile: RuntimeAssertionProfile,
    },
}

/// Named value argument of a typed log or event effect.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeEffectFieldExpr<Expression = RuntimeExpr> {
    pub name: String,
    pub value: Expression,
}

/// Failure to materialize a typed effect from evaluated runtime values.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimeEffectMaterializeError {
    #[error("runtime effect expected {expected} evaluated arguments, found {actual}")]
    ArgumentCount { expected: usize, actual: usize },
    #[error("runtime assertion condition must evaluate to Bool")]
    AssertionConditionNotBool,
    #[error("runtime wait target must evaluate to Duration")]
    WaitTargetNotDuration,
    #[error("registry mutations require their original program and owning execution context")]
    RegistryContextRequired,
    #[error("the original function does not authorize registry effect `{effect}`")]
    RegistryWriteNotAuthorized { effect: arcweft_id::EffectId },
    #[error("Action delivery requires its original program and owning execution context")]
    ActionContextRequired,
    #[error(transparent)]
    Assignment(#[from] RuntimeAssignmentError),
}

/// Materialized policy applied to every affine handle leaf in one dropped
/// value graph.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeDropPolicy {
    Default,
    Cancel,
    Stop { fade: LogicalDuration },
    Finish,
    Release,
    Detach,
}

impl RuntimeDropPolicy {
    #[must_use]
    pub const fn kind(self) -> RuntimeDropPolicyKind {
        match self {
            Self::Default => RuntimeDropPolicyKind::Default,
            Self::Cancel => RuntimeDropPolicyKind::Cancel,
            Self::Stop { .. } => RuntimeDropPolicyKind::Stop,
            Self::Finish => RuntimeDropPolicyKind::Finish,
            Self::Release => RuntimeDropPolicyKind::Release,
            Self::Detach => RuntimeDropPolicyKind::Detach,
        }
    }

    pub const fn kind_label(self) -> &'static str {
        self.kind().label()
    }
}

/// Payload-independent identity used for typed drop-policy projections.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum RuntimeDropPolicyKind {
    Default,
    Cancel,
    Stop,
    Finish,
    Release,
    Detach,
}

impl RuntimeDropPolicyKind {
    pub(crate) const fn materialize(
        self,
        fade: Option<LogicalDuration>,
    ) -> Option<RuntimeDropPolicy> {
        Some(match (self, fade) {
            (Self::Stop, Some(fade)) => RuntimeDropPolicy::Stop { fade },
            (_, Some(_)) | (Self::Stop, None) => return None,
            (Self::Default, None) => RuntimeDropPolicy::Default,
            (Self::Cancel, None) => RuntimeDropPolicy::Cancel,
            (Self::Finish, None) => RuntimeDropPolicy::Finish,
            (Self::Release, None) => RuntimeDropPolicy::Release,
            (Self::Detach, None) => RuntimeDropPolicy::Detach,
        })
    }

    pub(crate) const fn wire_tag(self) -> u8 {
        match self {
            Self::Default => 0,
            Self::Cancel => 1,
            Self::Stop => 2,
            Self::Finish => 3,
            Self::Release => 4,
            Self::Detach => 5,
        }
    }

    pub(crate) const fn from_wire_tag(tag: u8) -> Option<Self> {
        Some(match tag {
            0 => Self::Default,
            1 => Self::Cancel,
            2 => Self::Stop,
            3 => Self::Finish,
            4 => Self::Release,
            5 => Self::Detach,
            _ => return None,
        })
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Cancel => "cancel",
            Self::Stop => "stop",
            Self::Finish => "finish",
            Self::Release => "release",
            Self::Detach => "detach",
        }
    }
}

/// Evaluated policy form retained in a runtime plan before a dynamic Stop fade
/// is materialized.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeDropPolicyExpr<Expression = RuntimeExpr> {
    Default,
    Cancel,
    Stop { fade: Expression },
    Finish,
    Release,
    Detach,
}

impl<Expression> RuntimeDropPolicyExpr<Expression> {
    fn try_map_expression<Target, Error>(
        self,
        map: &mut impl FnMut(Expression) -> Result<Target, Error>,
    ) -> Result<RuntimeDropPolicyExpr<Target>, Error> {
        Ok(match self {
            Self::Default => RuntimeDropPolicyExpr::Default,
            Self::Cancel => RuntimeDropPolicyExpr::Cancel,
            Self::Stop { fade } => RuntimeDropPolicyExpr::Stop { fade: map(fade)? },
            Self::Finish => RuntimeDropPolicyExpr::Finish,
            Self::Release => RuntimeDropPolicyExpr::Release,
            Self::Detach => RuntimeDropPolicyExpr::Detach,
        })
    }

    #[must_use]
    pub const fn kind(&self) -> RuntimeDropPolicyKind {
        match self {
            Self::Default => RuntimeDropPolicyKind::Default,
            Self::Cancel => RuntimeDropPolicyKind::Cancel,
            Self::Stop { .. } => RuntimeDropPolicyKind::Stop,
            Self::Finish => RuntimeDropPolicyKind::Finish,
            Self::Release => RuntimeDropPolicyKind::Release,
            Self::Detach => RuntimeDropPolicyKind::Detach,
        }
    }

    pub const fn kind_label(&self) -> &'static str {
        self.kind().label()
    }
}

impl<Expression> RuntimeEffectExpr<Expression> {
    pub fn registry_mutation_key(&self) -> Option<&arcweft_id::LifetimeRegistryKey> {
        match self {
            Self::RegistryWrite { key, .. } => Some(key),
            Self::RegistryDrop { target, .. } => Some(target.key()),
            _ => None,
        }
    }

    /// Returns value expressions in the stable ABI order consumed by
    /// `materialize` and AWBC `EmitEffect.args`.
    pub fn argument_exprs(&self) -> Vec<&Expression> {
        let mut expressions = Vec::new();
        self.visit_argument_exprs(|expression| expressions.push(expression));
        expressions
    }

    /// Visits borrowed operands in source order without allocating an argument
    /// list. Construction preflight can inspect a seed before granting storage.
    pub fn visit_argument_exprs<'expression>(
        &'expression self,
        mut visit: impl FnMut(&'expression Expression),
    ) {
        match self {
            Self::Wait(duration) => visit(duration),
            Self::Log {
                message, fields, ..
            } => {
                visit(message);
                for field in fields {
                    visit(&field.value);
                }
            }
            Self::SignalWrite { target, value } | Self::MetricWrite { target, value } => {
                visit(target);
                visit(value);
            }
            Self::RegistryWrite { value, .. } => visit(value),
            Self::EmitAction { payload } => visit(payload),
            Self::EmitEvent { event, fields } => {
                visit(event);
                for field in fields {
                    visit(&field.value);
                }
            }
            Self::Panic(message) | Self::Fail(message) | Self::Bail(message) => visit(message),
            Self::Ensure { condition, message } => {
                visit(condition);
                visit(message);
            }
            Self::Drop { target, policy } => {
                visit(target);
                if let RuntimeDropPolicyExpr::Stop { fade } = policy {
                    visit(fade);
                }
            }
            Self::RegistryDrop { policy, .. } => {
                if let RuntimeDropPolicyExpr::Stop { fade } = policy {
                    visit(fade);
                }
            }
            Self::Assert { condition, .. } => visit(condition),
        }
    }

    /// Mutable counterpart of `argument_exprs`, preserving the same ABI order.
    pub fn argument_exprs_mut(&mut self) -> Vec<&mut Expression> {
        match self {
            Self::Wait(duration) => vec![duration],
            Self::Log {
                message, fields, ..
            } => {
                let mut expressions = Vec::with_capacity(fields.len().saturating_add(1));
                expressions.push(message);
                expressions.extend(fields.iter_mut().map(|field| &mut field.value));
                expressions
            }
            Self::SignalWrite { target, value } | Self::MetricWrite { target, value } => {
                vec![target, value]
            }
            Self::RegistryWrite { value, .. } => vec![value],
            Self::EmitAction { payload } => vec![payload],
            Self::EmitEvent { event, fields } => {
                let mut expressions = Vec::with_capacity(fields.len().saturating_add(1));
                expressions.push(event);
                expressions.extend(fields.iter_mut().map(|field| &mut field.value));
                expressions
            }
            Self::Panic(message) | Self::Fail(message) | Self::Bail(message) => vec![message],
            Self::Ensure { condition, message } => vec![condition, message],
            Self::Drop { target, policy } => {
                let mut expressions = vec![target];
                if let RuntimeDropPolicyExpr::Stop { fade } = policy {
                    expressions.push(fade);
                }
                expressions
            }
            Self::RegistryDrop { policy, .. } => match policy {
                RuntimeDropPolicyExpr::Stop { fade } => vec![fade],
                _ => Vec::new(),
            },
            Self::Assert { condition, .. } => vec![condition],
        }
    }

    /// Maps the one effect grammar into another expression phase in ABI/source
    /// order. Static identities and payloads are moved, never reconstructed.
    pub fn try_map_expressions<Target, Error>(
        self,
        mut map: impl FnMut(Expression) -> Result<Target, Error>,
    ) -> Result<RuntimeEffectExpr<Target>, Error> {
        Ok(match self {
            Self::Wait(duration) => RuntimeEffectExpr::Wait(map(duration)?),
            Self::Log {
                level,
                message,
                fields,
            } => RuntimeEffectExpr::Log {
                level,
                message: map(message)?,
                fields: fields
                    .into_iter()
                    .map(|field| field.try_map_expression(&mut map))
                    .collect::<Result<_, _>>()?,
            },
            Self::SignalWrite { target, value } => RuntimeEffectExpr::SignalWrite {
                target: map(target)?,
                value: map(value)?,
            },
            Self::MetricWrite { target, value } => RuntimeEffectExpr::MetricWrite {
                target: map(target)?,
                value: map(value)?,
            },
            Self::RegistryWrite { key, value } => RuntimeEffectExpr::RegistryWrite {
                key,
                value: map(value)?,
            },
            Self::EmitAction { payload } => RuntimeEffectExpr::EmitAction {
                payload: map(payload)?,
            },
            Self::EmitEvent { event, fields } => RuntimeEffectExpr::EmitEvent {
                event: map(event)?,
                fields: fields
                    .into_iter()
                    .map(|field| field.try_map_expression(&mut map))
                    .collect::<Result<_, _>>()?,
            },
            Self::Panic(value) => RuntimeEffectExpr::Panic(map(value)?),
            Self::Fail(value) => RuntimeEffectExpr::Fail(map(value)?),
            Self::Bail(value) => RuntimeEffectExpr::Bail(map(value)?),
            Self::Ensure { condition, message } => RuntimeEffectExpr::Ensure {
                condition: map(condition)?,
                message: map(message)?,
            },
            Self::Drop { target, policy } => RuntimeEffectExpr::Drop {
                target: map(target)?,
                policy: policy.try_map_expression(&mut map)?,
            },
            Self::RegistryDrop { target, policy } => RuntimeEffectExpr::RegistryDrop {
                target,
                policy: policy.try_map_expression(&mut map)?,
            },

            Self::Assert {
                guard,
                condition,
                message,
                profile,
            } => RuntimeEffectExpr::Assert {
                guard,
                condition: map(condition)?,
                message,
                profile,
            },
        })
    }
}

impl<Expression> RuntimeEffectFieldExpr<Expression> {
    fn try_map_expression<Target, Error>(
        self,
        map: &mut impl FnMut(Expression) -> Result<Target, Error>,
    ) -> Result<RuntimeEffectFieldExpr<Target>, Error> {
        Ok(RuntimeEffectFieldExpr {
            name: self.name,
            value: map(self.value)?,
        })
    }
}

impl RuntimeEffectExpr {
    /// Returns the host-effect descriptor for expressions that use the host
    /// request ABI. Logical-clock `Wait` has an evaluated Duration input rather
    /// than a static host descriptor. Typed `Drop` and registry writes require
    /// their owning execution context.
    pub fn host_descriptor(&self) -> Option<LineEffectRequest> {
        let descriptor = match self {
            Self::Wait(_)
            | Self::Drop { .. }
            | Self::RegistryWrite { .. }
            | Self::RegistryDrop { .. }
            | Self::EmitAction { .. } => return None,
            Self::Log { level, fields, .. } => LineEffectRequest::Log(RuntimeLog {
                level: level.clone(),
                message: String::new(),
                fields: empty_runtime_fields(fields),
            }),
            Self::SignalWrite { .. } => LineEffectRequest::SignalWrite(empty_runtime_assignment()),
            Self::MetricWrite { .. } => LineEffectRequest::MetricWrite(empty_runtime_assignment()),
            Self::EmitEvent { fields, .. } => LineEffectRequest::EmitEvent(RuntimeEvent {
                event: String::new(),
                fields: empty_runtime_fields(fields),
            }),
            Self::Panic(_) => LineEffectRequest::Panic(String::new()),
            Self::Fail(_) => LineEffectRequest::Fail(String::new()),
            Self::Bail(_) => LineEffectRequest::Bail(String::new()),
            Self::Ensure { .. } => LineEffectRequest::Ensure {
                condition: String::new(),
                message: String::new(),
            },
            Self::Assert {
                guard,
                message,
                profile,
                ..
            } => LineEffectRequest::Assert(RuntimeAssertion::new(
                *guard,
                String::new(),
                message.clone(),
                *profile,
            )),
        };
        Some(descriptor)
    }

    /// Materializes the host-facing effect after its arguments have been
    /// evaluated by the current fiber.
    ///
    /// Typed `Drop` expressions produce no host request because their owning
    /// instruction performs the drop. A successful assertion likewise
    /// produces no host request. A failed assertion is the only path that
    /// materializes `LineEffectRequest::Assert`; hosts can therefore
    /// construct failure data without parsing the condition label.
    pub fn materialize(
        &self,
        values: &[RuntimeValue],
    ) -> Result<Option<LineEffectRequest>, RuntimeEffectMaterializeError> {
        self.require_context_free()?;
        if matches!(self, Self::Drop { .. }) {
            return Ok(None);
        }
        let expected = self.argument_exprs().len();
        if values.len() != expected {
            return Err(RuntimeEffectMaterializeError::ArgumentCount {
                expected,
                actual: values.len(),
            });
        }
        if matches!(self, Self::Assert { .. }) {
            let RuntimeValue::Bool(condition) = &values[0] else {
                return Err(RuntimeEffectMaterializeError::AssertionConditionNotBool);
            };
            if *condition {
                return Ok(None);
            }
        }
        let labels = if matches!(self, Self::Wait(_)) {
            Vec::new()
        } else {
            values.iter().map(runtime_value_label).collect::<Vec<_>>()
        };
        Ok(Some(match self {
            Self::Wait(_) => LineEffectRequest::Wait(RuntimeWaitTarget::try_from(&values[0])?),
            Self::Log { level, fields, .. } => LineEffectRequest::Log(RuntimeLog {
                level: level.clone(),
                message: labels[0].clone(),
                fields: materialized_fields(fields, &labels[1..]),
            }),
            Self::SignalWrite { .. } => LineEffectRequest::SignalWrite(
                RuntimeAssignment::try_copy(labels[0].clone(), &values[1])?,
            ),
            Self::MetricWrite { .. } => LineEffectRequest::MetricWrite(
                RuntimeAssignment::try_copy(labels[0].clone(), &values[1])?,
            ),
            Self::EmitEvent { fields, .. } => LineEffectRequest::EmitEvent(RuntimeEvent {
                event: labels[0].clone(),
                fields: materialized_fields(fields, &labels[1..]),
            }),
            Self::Panic(_) => LineEffectRequest::Panic(labels[0].clone()),
            Self::Fail(_) => LineEffectRequest::Fail(labels[0].clone()),
            Self::Bail(_) => LineEffectRequest::Bail(labels[0].clone()),
            Self::Ensure { .. } => LineEffectRequest::Ensure {
                condition: labels[0].clone(),
                message: labels[1].clone(),
            },
            Self::Drop { .. } => return Ok(None),
            Self::RegistryWrite { .. } | Self::RegistryDrop { .. } => {
                return Err(RuntimeEffectMaterializeError::RegistryContextRequired);
            }
            Self::EmitAction { .. } => {
                return Err(RuntimeEffectMaterializeError::ActionContextRequired);
            }
            Self::Assert {
                guard,
                message,
                profile,
                ..
            } => LineEffectRequest::Assert(RuntimeAssertion::new(
                *guard,
                labels[0].clone(),
                message.clone(),
                *profile,
            )),
        }))
    }

    /// Rejects a context-dependent effect before its caller evaluates or moves
    /// any operand. A static key does not grant an active registry scope.
    pub(crate) fn require_context_free(&self) -> Result<(), RuntimeEffectMaterializeError> {
        match self {
            Self::RegistryWrite { .. } | Self::RegistryDrop { .. } => {
                Err(RuntimeEffectMaterializeError::RegistryContextRequired)
            }
            Self::EmitAction { .. } => Err(RuntimeEffectMaterializeError::ActionContextRequired),
            Self::Wait(_)
            | Self::Log { .. }
            | Self::SignalWrite { .. }
            | Self::MetricWrite { .. }
            | Self::EmitEvent { .. }
            | Self::Panic(_)
            | Self::Fail(_)
            | Self::Bail(_)
            | Self::Ensure { .. }
            | Self::Drop { .. }
            | Self::Assert { .. } => Ok(()),
        }
    }
}

fn empty_runtime_assignment() -> RuntimeAssignment {
    RuntimeAssignment::try_new(String::new(), RuntimeValue::Unit)
        .expect("an empty effect descriptor has an unrestricted Unit value")
}

fn empty_runtime_fields(fields: &[RuntimeEffectFieldExpr]) -> Vec<RuntimeField> {
    fields
        .iter()
        .map(|field| RuntimeField {
            name: field.name.clone(),
            value: String::new(),
        })
        .collect()
}

fn materialized_fields(fields: &[RuntimeEffectFieldExpr], labels: &[String]) -> Vec<RuntimeField> {
    fields
        .iter()
        .zip(labels)
        .map(|(field, value)| RuntimeField {
            name: field.name.clone(),
            value: value.clone(),
        })
        .collect()
}

/// Failed runtime assertion request emitted by ordinary `assert(...)` calls.
///
/// Typed condition evaluation happens before this host boundary. The core
/// remains Sans I/O, while the host/test runner chooses how the failure is
/// logged, traced, or surfaced.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RuntimeAssertion {
    guard: RuntimeAssertionGuardId,
    condition: String,
    message: String,
    profile: RuntimeAssertionProfile,
}

impl RuntimeAssertion {
    pub fn new(
        guard: RuntimeAssertionGuardId,
        condition: String,
        message: String,
        profile: RuntimeAssertionProfile,
    ) -> Self {
        Self {
            guard,
            condition,
            message,
            profile,
        }
    }

    pub const fn guard(&self) -> RuntimeAssertionGuardId {
        self.guard
    }

    pub fn condition(&self) -> &str {
        &self.condition
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub const fn profile(&self) -> RuntimeAssertionProfile {
        self.profile
    }
}

/// Persistable assertion failure produced by a runtime host.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RuntimeAssertionFailure {
    assertion: RuntimeAssertion,
}

impl RuntimeAssertionFailure {
    pub const fn new(assertion: RuntimeAssertion) -> Self {
        Self { assertion }
    }

    pub const fn assertion(&self) -> &RuntimeAssertion {
        &self.assertion
    }

    pub fn into_assertion(self) -> RuntimeAssertion {
        self.assertion
    }
}

/// Profile policy for runtime assertions.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[repr(u8)]
pub enum RuntimeAssertionProfile {
    Always = 0,
    DebugOnly = 1,
    Contract = 2,
    DebugContract = 3,
}

impl RuntimeAssertionProfile {
    pub const ALL: [Self; 4] = [
        Self::Always,
        Self::DebugOnly,
        Self::Contract,
        Self::DebugContract,
    ];

    pub const fn tag(self) -> u8 {
        self as u8
    }

    pub fn from_tag(tag: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|profile| profile.tag() == tag)
    }

    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::DebugOnly => "debug_only",
            Self::Contract => "contract",
            Self::DebugContract => "debug_contract",
        }
    }

    pub fn from_wire_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|profile| profile.wire_name() == name)
    }

    pub const fn effect_label(self) -> &'static str {
        match self {
            Self::Always => "assert",
            Self::DebugOnly => "debug_assert",
            Self::Contract => "contract",
            Self::DebugContract => "debug_contract",
        }
    }

    pub const fn terminates_on_failure(self) -> bool {
        matches!(self, Self::Contract | Self::DebugContract)
    }
}

/// Access information used by static conflict checks for parallel regions.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ResourceAccess {
    pub key: String,
    pub mode: ResourceAccessMode,
    pub policy: ConflictPolicy,
}

/// Resource access kind.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum ResourceAccessMode {
    Read,
    Write,
    Drop,
    Append,
    Control,
}

/// Conflict resolution policy for resource accesses in a parallel region.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum ConflictPolicy {
    Error,
    Append,
    LastWriterWins { priority: i32 },
    MergePatch,
    Reduce { op: ReduceOp },
}

/// Deterministic reduce operator for mergeable parallel writes.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum ReduceOp {
    Sum,
    Min,
    Max,
    And,
    Or,
}

/// Input event placeholder kept as Sans I/O data.

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RuntimeCall {
    pub callee: String,
    pub args: Vec<String>,
}

/// Structured target for an ordinary `wait(...)` effect.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum RuntimeWaitTarget {
    Duration(LogicalDuration),
}

impl TryFrom<&RuntimeValue> for RuntimeWaitTarget {
    type Error = RuntimeEffectMaterializeError;

    fn try_from(value: &RuntimeValue) -> Result<Self, Self::Error> {
        match value {
            RuntimeValue::Duration(duration) => Ok(Self::Duration(*duration)),
            _ => Err(RuntimeEffectMaterializeError::WaitTargetNotDuration),
        }
    }
}

/// Structured log request preserved for defmt-style template interning later.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RuntimeLog {
    pub level: String,
    pub message: String,
    pub fields: Vec<RuntimeField>,
}

/// Assignment-like runtime request used by signal and metric updates.
/// Observations borrow evaluated unrestricted data and never acquire a second
/// owner for an affine resource.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(try_from = "RuntimeAssignmentParts")]
pub struct RuntimeAssignment {
    pub target: String,
    value: crate::value::RuntimePayload,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeAssignmentParts {
    target: String,
    value: crate::value::RuntimePayload,
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum RuntimeAssignmentError {
    #[error("signal and metric observations require an unrestricted value")]
    AffineValue,
}

impl RuntimeAssignment {
    pub fn try_new(target: String, value: RuntimeValue) -> Result<Self, RuntimeAssignmentError> {
        if !value.ownership().permits_copy() {
            return Err(RuntimeAssignmentError::AffineValue);
        }
        Ok(Self {
            target,
            value: crate::value::RuntimePayload::new(value),
        })
    }

    /// Validates the complete borrowed graph before making an observation copy.
    pub fn try_copy(target: String, value: &RuntimeValue) -> Result<Self, RuntimeAssignmentError> {
        if !value.ownership().permits_copy() {
            return Err(RuntimeAssignmentError::AffineValue);
        }
        Ok(Self {
            target,
            value: crate::value::RuntimePayload::new(value.clone()),
        })
    }

    #[must_use]
    pub const fn value(&self) -> &RuntimeValue {
        self.value.value()
    }

    pub(crate) fn payload(&self) -> &crate::value::RuntimePayload {
        &self.value
    }
}

impl TryFrom<RuntimeAssignmentParts> for RuntimeAssignment {
    type Error = RuntimeAssignmentError;

    fn try_from(parts: RuntimeAssignmentParts) -> Result<Self, Self::Error> {
        Self::try_new(parts.target, parts.value.into_value())
    }
}

/// Structured event emission request.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RuntimeEvent {
    pub event: String,
    pub fields: Vec<RuntimeField>,
}

/// Named expression payload preserved in runtime IR without performing I/O.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RuntimeField {
    pub name: String,
    pub value: String,
}

impl RuntimeEffectExpr {
    pub(crate) fn encode_body_metadata(
        &self,
        encoder: &mut crate::task::semantic::TaskSemanticEncoder<'_>,
    ) {
        encoder.tag(match self {
            Self::Wait(_) => 11,
            Self::Log { .. } => 0,
            Self::SignalWrite { .. } => 1,
            Self::MetricWrite { .. } => 2,
            Self::EmitEvent { .. } => 3,
            Self::Panic(_) => 4,
            Self::Fail(_) => 5,
            Self::Bail(_) => 6,
            Self::Ensure { .. } => 7,
            Self::Drop { .. } => 8,
            Self::Assert { .. } => 9,
            Self::RegistryWrite { .. } => 10,
            Self::EmitAction { .. } => 12,
            Self::RegistryDrop { .. } => 13,
        });
        match self {
            Self::Log { level, fields, .. } => {
                encoder.string(level);
                encoder.count(fields.len());
                for field in fields {
                    encoder.enter_element();
                    encoder.string(&field.name);
                }
            }
            Self::EmitEvent { fields, .. } => {
                encoder.count(fields.len());
                for field in fields {
                    encoder.enter_element();
                    encoder.string(&field.name);
                }
            }
            Self::RegistryWrite { key, .. } => {
                encoder.lifetime_registry_key(key);
            }
            Self::Drop { policy, .. } => encoder.tag(policy.kind().wire_tag()),
            Self::RegistryDrop { target, policy } => {
                encoder.lifetime_registry_key(target.key());
                encoder.tag(match target.presence() {
                    RuntimeRegistryReadKind::Required => 0,
                    RuntimeRegistryReadKind::Optional => 1,
                });
                encoder.digest(target.item_type().as_bytes());
                encoder.tag(policy.kind().wire_tag());
            }

            Self::Assert {
                guard,
                message,
                profile,
                ..
            } => {
                encoder.identity_128(guard.as_bytes());
                encoder.string(message);
                encoder.tag(profile.tag());
            }
            Self::Wait(_)
            | Self::EmitAction { .. }
            | Self::SignalWrite { .. }
            | Self::MetricWrite { .. }
            | Self::Panic(_)
            | Self::Fail(_)
            | Self::Bail(_)
            | Self::Ensure { .. } => {}
        }
    }
}

impl LineEffectRequest {
    pub(crate) fn encode_body_metadata(
        &self,
        encoder: &mut crate::task::semantic::TaskSemanticEncoder<'_>,
    ) -> Result<(), crate::plan::body_semantic::RuntimeBodySemanticError> {
        encoder.tag(match self {
            Self::Wait(_) => 0,
            Self::Audio(_) => 1,
            Self::Call(_) => 2,
            Self::Log(_) => 3,
            Self::SignalWrite(_) => 4,
            Self::MetricWrite(_) => 5,
            Self::EmitEvent(_) => 6,
            Self::Out(_) => 7,
            Self::Return(_) => 8,
            Self::Panic(_) => 10,
            Self::Fail(_) => 11,
            Self::Bail(_) => 12,
            Self::Ensure { .. } => 13,
            Self::Assert(_) => 14,
            Self::Close(_) => 15,
            Self::Select(_) => 16,
            Self::Break { .. } => 17,
            Self::Continue { .. } => 18,
        });
        match self {
            Self::Wait(RuntimeWaitTarget::Duration(value)) => encoder.scalar_u64(value.as_nanos()),
            Self::Audio(command) => command.encode_body_metadata(encoder),
            Self::Call(call) => {
                encoder.string(&call.callee);
                encoder.count(call.args.len());
                for argument in &call.args {
                    encoder.enter_element();
                    encoder.string(argument);
                }
            }
            Self::Log(log) => {
                encoder.string(&log.level);
                encoder.string(&log.message);
                encoder.count(log.fields.len());
                for field in &log.fields {
                    encoder.enter_element();
                    encoder.string(&field.name);
                    encoder.string(&field.value);
                }
            }
            Self::SignalWrite(value) | Self::MetricWrite(value) => {
                encoder.string(&value.target);
                value.value().encode_static_literal(encoder)?;
            }
            Self::EmitEvent(event) => {
                encoder.string(&event.event);
                encoder.count(event.fields.len());
                for field in &event.fields {
                    encoder.enter_element();
                    encoder.string(&field.name);
                    encoder.string(&field.value);
                }
            }
            Self::Out(out) => {
                encoder.tag(u8::from(out.label.is_some()));
                if let Some(label) = &out.label {
                    encoder.string(label);
                }
                encoder.string(&out.value);
            }
            Self::Return(value)
            | Self::Panic(value)
            | Self::Fail(value)
            | Self::Bail(value)
            | Self::Close(value)
            | Self::Select(value) => encoder.string(value),
            Self::Ensure { condition, message } => {
                encoder.string(condition);
                encoder.string(message);
            }
            Self::Assert(assertion) => {
                encoder.identity_128(assertion.guard().as_bytes());
                encoder.string(assertion.condition());
                encoder.string(assertion.message());
                encoder.tag(assertion.profile().tag());
            }
            Self::Break { label, value } => {
                encoder.tag(u8::from(label.is_some()));
                if let Some(label) = label {
                    encoder.string(label);
                }
                encoder.tag(u8::from(value.is_some()));
                if let Some(value) = value {
                    encoder.string(value);
                }
            }
            Self::Continue { label } => {
                encoder.tag(u8::from(label.is_some()));
                if let Some(label) = label {
                    encoder.string(label);
                }
            }
        }
        encoder.status().map_err(Into::into)
    }
}

#[cfg(test)]
mod typed_assignment_tests {
    use super::*;
    use crate::plan::FlowRuntimeId;
    use crate::task::semantic::{TaskSemanticEncoder, TaskSemanticMeter};
    use crate::value::RuntimeEntityReference;

    fn digest(value: RuntimeValue) -> blake3::Hash {
        let mut meter = TaskSemanticMeter::new(1024, 16_384);
        let mut encoder =
            TaskSemanticEncoder::new(b"typed-observation-effect-test.v1\0", &mut meter);
        LineEffectRequest::SignalWrite(
            RuntimeAssignment::try_new("signal.current".to_owned(), value).unwrap(),
        )
        .encode_body_metadata(&mut encoder)
        .unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn static_assignment_semantics_distinguish_value_types_and_exact_flow_owners() {
        assert_ne!(
            digest(RuntimeValue::Bool(true)),
            digest(RuntimeValue::String("true".to_owned()))
        );
        assert_ne!(
            digest(RuntimeValue::i64(42)),
            digest(RuntimeValue::String("42".to_owned()))
        );
        let first =
            FlowRuntimeId::from_checked_declaration_digest([7; 32], "flow.opening").unwrap();
        let second =
            FlowRuntimeId::from_checked_declaration_digest([8; 32], "flow.opening").unwrap();
        assert_eq!(first.public_label(), second.public_label());
        assert_ne!(
            digest(RuntimeValue::EntityRef(
                RuntimeEntityReference::StructuralFlow(first)
            )),
            digest(RuntimeValue::EntityRef(
                RuntimeEntityReference::StructuralFlow(second)
            )),
        );
    }
}
