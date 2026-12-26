//! Machine-readable outcomes shared by scenario tests and script benchmarks.
//! Messages are for the human report. Callers inspect the typed cause.

use arcweft_core::step::RuntimeDiagnostic;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize, thiserror::Error)]
#[error("{message}")]
pub(crate) struct ScriptDiagnostic {
    #[serde(flatten)]
    pub(crate) issue: ScriptIssue,
    message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub(crate) enum ScriptIssue {
    UnsupportedCommand {
        name: String,
    },
    UnsupportedExpectation {
        method: Option<String>,
    },
    UnsupportedTestKind,
    ScenarioPureHelper {
        helper: String,
    },
    MissingGoto,
    UnresolvedFlow {
        target: String,
    },
    EntryBinding {
        target: String,
    },
    FlowInputs,
    Runtime {
        diagnostic: Box<RuntimeDiagnostic>,
    },
    Assertion {
        assertion_code: String,
    },
    StepLimit {
        step_limit: usize,
    },
    ExpectationMismatch {
        expectation: Box<arcweft_test::ScriptExpectation>,
    },
    FileRead {
        path: String,
    },
    MissingMeasure,
    UnknownSection,
    AdapterRequired {
        adapter: String,
    },
    PureFlowInputs,
    MissingMeasuredFlow,
    InvalidAssertion,
    IterationLimit,
    SampleCapacity {
        iterations: usize,
    },
    BackendSetup,
    EntryStart,
    BenchIteration {
        phase: BenchPhase,
        iteration: usize,
        failure: BenchIterationFailure,
    },
    PureHelper {
        helper: String,
        failure: PureHelperFailure,
    },
}

impl ScriptIssue {
    pub(crate) fn report(self, message: impl Into<String>) -> ScriptDiagnostic {
        ScriptDiagnostic {
            issue: self,
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum BenchIterationFailure {
    Step,
    Failed {
        steps_run: usize,
        diagnostic: Box<RuntimeDiagnostic>,
    },
    StepLimit {
        step_limit: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum PureHelperFailure {
    Missing,
    Ambiguous,
    Context,
    ExternalEffects,
    Suspension,
    ExternalPlace,
    ExternalControl,
    ExternalTry,
    Callable,
    Compile,
    InvalidWorkload,
    UnsupportedAbi,
    ConformanceMismatch,
    UnexpectedResult,
    ProgramBinding,
    BudgetExhausted { max_ops: usize },
    Runtime { diagnostic: Box<RuntimeDiagnostic> },
    Native,
    ExternalBaseline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BenchPhase {
    Warmup,
    Measured,
}

impl std::fmt::Display for BenchPhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Warmup => "warmup",
            Self::Measured => "measured",
        })
    }
}
