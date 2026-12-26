//! Execution failures shared by Native and bytecode status, saves and step output.
use crate::entry::RuntimeSchemaError;
use crate::presentation::RuntimePresentationError;
use crate::value::{AwbcRuntimeValueSnapshotError, RuntimeEvalError, RuntimeExpressionFailure};

/// The shared execution engines use the same numeric trap identities.
pub use crate::awbc::schema::AwbcTrapCode as RuntimeTrapCode;

/// A presentation refusal may leave the current operation pending for retry.
/// It must not be reported as a terminal VM trap.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeDiagnosticReason {
    Trap(#[serde(with = "trap_name")] RuntimeTrapCode),
    Presentation(RuntimePresentationError),
}

// AWBC uses compact numeric tags. Host diagnostics publish stable names.
mod trap_name {
    use super::RuntimeTrapCode;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        code: &RuntimeTrapCode,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(code.as_str())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<RuntimeTrapCode, D::Error> {
        let name = String::deserialize(deserializer)?;
        RuntimeTrapCode::ALL
            .iter()
            .copied()
            .find(|code| code.as_str() == name)
            .ok_or_else(|| serde::de::Error::custom("unknown runtime trap"))
    }
}

/// A failed execution retains the same reason through suspension and cleanup.
/// Presentation text may include context and is never used to recover a code.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeDiagnostic {
    pub reason: Option<RuntimeDiagnosticReason>,
    pub message: String,
    pub category: RuntimeDiagnosticCategory,
    pub source: Option<RuntimeDiagnosticSource>,
}

impl std::fmt::Display for RuntimeDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RuntimeDiagnostic {}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeDiagnosticCategory {
    #[default]
    Runtime,
    Input,
    Type,
    Pattern,
    Host,
    Capability,
    Budget,
    Internal,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeDiagnosticSource {
    pub label: String,
    pub start: u32,
    pub end: u32,
    pub anchor: Option<String>,
}

impl RuntimeTrapCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TypeMismatch => "type_mismatch",
            Self::UninitializedRegister => "uninitialized_register",
            Self::InvalidIndex => "invalid_index",
            Self::DivisionByZero => "division_by_zero",
            Self::PatternMismatch => "pattern_mismatch",
            Self::MissingDynamicTarget => "missing_dynamic_target",
            Self::MissingRegistryValue => "missing_registry_value",
            Self::HostAbiMismatch => "host_abi_mismatch",
            Self::CapabilityDenied => "capability_denied",
            Self::ExplicitPanic => "explicit_panic",
            Self::InternalInvariant => "internal_invariant",
            Self::RetainedSessionLimit => "retained_session_limit",
            Self::NoSelectableOption => "no_selectable_option",
            Self::FunctionFallthrough => "function_fallthrough",
            Self::ArgumentCount => "argument_count",
            Self::InvalidFanoutLimit => "invalid_fanout_limit",
            Self::CopyOfAffineValue => "copy_of_affine_value",
            Self::FiberIdentityOverflow => "fiber_identity_overflow",
            Self::IntegerSumOutOfRange => "integer_sum_out_of_range",
        }
    }

    #[must_use]
    pub const fn category(self) -> RuntimeDiagnosticCategory {
        match self {
            Self::TypeMismatch
            | Self::NoSelectableOption
            | Self::ArgumentCount
            | Self::InvalidFanoutLimit
            | Self::CopyOfAffineValue => RuntimeDiagnosticCategory::Type,
            Self::PatternMismatch => RuntimeDiagnosticCategory::Pattern,
            Self::HostAbiMismatch => RuntimeDiagnosticCategory::Host,
            Self::CapabilityDenied => RuntimeDiagnosticCategory::Capability,
            Self::DivisionByZero
            | Self::IntegerSumOutOfRange
            | Self::InvalidIndex
            | Self::MissingDynamicTarget
            | Self::MissingRegistryValue
            | Self::ExplicitPanic
            | Self::UninitializedRegister => RuntimeDiagnosticCategory::Runtime,
            Self::InternalInvariant | Self::FunctionFallthrough => {
                RuntimeDiagnosticCategory::Internal
            }
            Self::RetainedSessionLimit | Self::FiberIdentityOverflow => {
                RuntimeDiagnosticCategory::Budget
            }
        }
    }
}

impl RuntimeDiagnostic {
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self::categorized(RuntimeDiagnosticCategory::Runtime, message)
    }

    #[must_use]
    pub fn categorized(category: RuntimeDiagnosticCategory, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            category,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn trapped(code: RuntimeTrapCode, message: impl Into<String>) -> Self {
        Self::categorized(code.category(), message).with_trap(code)
    }

    #[must_use]
    pub const fn with_trap(mut self, code: RuntimeTrapCode) -> Self {
        self.reason = Some(RuntimeDiagnosticReason::Trap(code));
        self
    }

    #[must_use]
    pub const fn trap_code(&self) -> Option<RuntimeTrapCode> {
        match self.reason {
            Some(RuntimeDiagnosticReason::Trap(code)) => Some(code),
            _ => None,
        }
    }

    #[must_use]
    pub const fn presentation_error(&self) -> Option<RuntimePresentationError> {
        match self.reason {
            Some(RuntimeDiagnosticReason::Presentation(error)) => Some(error),
            _ => None,
        }
    }

    #[must_use]
    pub fn with_source(mut self, source: RuntimeDiagnosticSource) -> Self {
        self.source = Some(source);
        self
    }
}

impl From<String> for RuntimeDiagnostic {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for RuntimeDiagnostic {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

impl RuntimeEvalError {
    pub(crate) fn trap_code(&self) -> Option<RuntimeTrapCode> {
        use crate::value::ownership::RuntimeValueOwnershipAdmissionError;
        use RuntimeTrapCode as Code;
        match self {
            Self::PureInvocationFailed { source, .. } => source.trap_code(),
            Self::RecoverableExpression(reason) => Some(match reason {
                RuntimeExpressionFailure::DivisionByZero => Code::DivisionByZero,
                RuntimeExpressionFailure::OptionUnwrapNone => Code::ExplicitPanic,
                RuntimeExpressionFailure::IndexOutOfBounds { .. } => Code::InvalidIndex,
            }),
            Self::SignedSumOutOfRange(_) | Self::UnsignedSumOutOfRange(_) => {
                Some(Code::IntegerSumOutOfRange)
            }
            Self::FunctionFallthrough { .. } => Some(Code::FunctionFallthrough),
            Self::FlowInvocation(reason) => Some(match reason.as_ref() {
                crate::plan::RuntimeFlowInvocationError::BindingCount { .. } => Code::ArgumentCount,
                crate::plan::RuntimeFlowInvocationError::UnknownFlow { .. } => {
                    Code::MissingDynamicTarget
                }
                _ => Code::TypeMismatch,
            }),
            Self::FiberIdentityOverflow => Some(Code::FiberIdentityOverflow),
            Self::NativeWorkAdmission { source } | Self::RegistryReadAdmission(source) => {
                source.trap_code()
            }
            Self::ValueOwnership(RuntimeValueOwnershipAdmissionError::AffineValue) => {
                Some(Code::CopyOfAffineValue)
            }
            Self::ValueOwnership(RuntimeValueOwnershipAdmissionError::Resource(error)) => {
                error.retained_limit_code()
            }
            Self::PatternMismatch(_) | Self::Pattern(_) => Some(Code::PatternMismatch),
            Self::PlanValueType(_) => Some(Code::TypeMismatch),
            _ => None,
        }
    }
}

impl RuntimeSchemaError {
    pub(crate) const fn retained_limit_code(&self) -> Option<RuntimeTrapCode> {
        match self {
            Self::ValueNesting(_)
            | Self::ValidationWork { .. }
            | Self::ValidationDepth { .. }
            | Self::BudgetExceeded { .. } => Some(RuntimeTrapCode::RetainedSessionLimit),
            _ => None,
        }
    }
}

impl AwbcRuntimeValueSnapshotError {
    pub(crate) fn trap_code(&self) -> Option<RuntimeTrapCode> {
        use crate::program_types::RuntimeProgramTypeError;
        use RuntimeTrapCode as Code;
        match self {
            Self::NoSelectableOption => Some(Code::NoSelectableOption),
            Self::AffineValue => Some(Code::CopyOfAffineValue),
            Self::Registry(crate::effect::RuntimeRegistryError::MissingValue) => {
                Some(Code::MissingRegistryValue)
            }
            Self::Observation { source, .. } => source.trap_code(),
            Self::Nesting(_) => Some(Code::RetainedSessionLimit),
            Self::ProgramType(error) | Self::LocalStorage { source: error, .. }
                if matches!(
                    error.as_ref(),
                    RuntimeProgramTypeError::UnrestrictedValueRequired
                ) =>
            {
                Some(Code::CopyOfAffineValue)
            }
            _ => self
                .schema_error()
                .and_then(RuntimeSchemaError::retained_limit_code),
        }
    }
}

impl From<RuntimePresentationError> for RuntimeDiagnostic {
    fn from(error: RuntimePresentationError) -> Self {
        use RuntimePresentationError as Error;
        let category = match error {
            Error::Capacity
            | Error::ScopeCapacity
            | Error::RetirementCapacity
            | Error::Identity(_) => RuntimeDiagnosticCategory::Budget,
            Error::SlotReferenceArguments
            | Error::SlotReferenceInput { .. }
            | Error::SlotReferenceRole { .. }
            | Error::Address(_) => RuntimeDiagnosticCategory::Type,
            _ => RuntimeDiagnosticCategory::Internal,
        };
        Self {
            reason: Some(RuntimeDiagnosticReason::Presentation(error)),
            ..Self::categorized(category, error.to_string())
        }
    }
}

impl From<RuntimeEvalError> for RuntimeDiagnostic {
    fn from(error: RuntimeEvalError) -> Self {
        match error {
            RuntimeEvalError::Presentation(source) => return source.into(),
            RuntimeEvalError::PureInvocationFailed { source, .. } => return *source,
            RuntimeEvalError::PureBudgetExhausted { .. } => {
                return Self::categorized(RuntimeDiagnosticCategory::Budget, error.to_string());
            }
            _ => {}
        }
        match error.trap_code() {
            Some(code) => Self::trapped(code, error.to_string()),
            None => Self::new(error.to_string()),
        }
    }
}

impl From<AwbcRuntimeValueSnapshotError> for RuntimeDiagnostic {
    fn from(error: AwbcRuntimeValueSnapshotError) -> Self {
        if let AwbcRuntimeValueSnapshotError::Presentation(source) = error {
            return source.into();
        }
        match error.trap_code() {
            Some(code) => Self::trapped(code, error.to_string()),
            None => Self::categorized(RuntimeDiagnosticCategory::Internal, error.to_string()),
        }
    }
}

impl crate::task::RuntimeTaskProducerSourceError {
    pub(crate) fn trap_code(&self) -> Option<RuntimeTrapCode> {
        match self {
            Self::FanoutLimit => Some(RuntimeTrapCode::InvalidFanoutLimit),
            Self::Task(source) => source.trap_code(),
            Self::Admission(source) => source.trap_code(),
            Self::ArgumentCount { .. } | Self::CaptureCount { .. } => {
                Some(RuntimeTrapCode::ArgumentCount)
            }
            _ => None,
        }
    }
}

impl From<crate::task::RuntimeTaskFailure> for RuntimeDiagnostic {
    fn from(failure: crate::task::RuntimeTaskFailure) -> Self {
        Self::categorized(RuntimeDiagnosticCategory::Host, failure.to_string())
    }
}

impl From<crate::line_task::LineRuntimeError> for RuntimeDiagnostic {
    fn from(error: crate::line_task::LineRuntimeError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<crate::scope::RuntimeScopeExitError> for RuntimeDiagnostic {
    fn from(error: crate::scope::RuntimeScopeExitError) -> Self {
        Self::trapped(RuntimeTrapCode::InternalInvariant, error.to_string())
    }
}

impl From<crate::value::RuntimeCallableValueError> for RuntimeDiagnostic {
    fn from(error: crate::value::RuntimeCallableValueError) -> Self {
        Self::trapped(RuntimeTrapCode::TypeMismatch, error.to_string())
    }
}

impl From<crate::pattern::RuntimePatternMatchError> for RuntimeDiagnostic {
    fn from(error: crate::pattern::RuntimePatternMatchError) -> Self {
        RuntimeEvalError::from(error).into()
    }
}

impl From<crate::plan::RuntimePlanValueTypeError> for RuntimeDiagnostic {
    fn from(error: crate::plan::RuntimePlanValueTypeError) -> Self {
        RuntimeEvalError::from(error).into()
    }
}

impl From<crate::plan::RuntimeTaskSourceError> for RuntimeDiagnostic {
    fn from(error: crate::plan::RuntimeTaskSourceError) -> Self {
        Self::trapped(RuntimeTrapCode::InternalInvariant, error.to_string())
    }
}

impl From<crate::task::RuntimeTaskProducerSourceError> for RuntimeDiagnostic {
    fn from(error: crate::task::RuntimeTaskProducerSourceError) -> Self {
        Self::trapped(
            error
                .trap_code()
                .unwrap_or(RuntimeTrapCode::InternalInvariant),
            error.to_string(),
        )
    }
}

impl crate::task::TaskEnsureError {
    pub(crate) fn trap_code(&self) -> Option<RuntimeTrapCode> {
        match self {
            Self::Descriptor(source) => source.retained_limit_code(),
            Self::OutcomeContractMismatch => Some(RuntimeTrapCode::TypeMismatch),
            _ => None,
        }
    }
}

impl From<crate::task::TaskEnsureError> for RuntimeDiagnostic {
    fn from(error: crate::task::TaskEnsureError) -> Self {
        Self::trapped(
            error
                .trap_code()
                .unwrap_or(RuntimeTrapCode::InternalInvariant),
            error.to_string(),
        )
    }
}

impl From<crate::task::NeedProducerAdmissionError> for RuntimeDiagnostic {
    fn from(error: crate::task::NeedProducerAdmissionError) -> Self {
        use crate::task::NeedProducerAdmissionError as Cause;
        match error {
            Cause::Admission(source) => source.into(),
            Cause::TaskEnsure(source) => source.into(),
            Cause::AffineHostProducerArgument | Cause::AffineJoinedReadyPublication => {
                Self::trapped(RuntimeTrapCode::CopyOfAffineValue, error.to_string())
            }
            _ => Self::new(error.to_string()),
        }
    }
}
