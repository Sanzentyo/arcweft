use arcweft_compiler::project::{ProjectCompileError, ProjectCompileStage};
use arcweft_lang_syntax::{incremental::SyntaxDiagnostic, parser::ExpectedToken};
use thiserror::Error;

/// Transaction phase used for deterministic diagnostics and rollback audits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplTransactionPhase {
    ClassifyParse,
    HirLowering,
    SemanticEffectChecks,
    VerifierGate,
    CommitRecordConstruction,
    ImmediateVmExecution,
    EvidencePublication,
    RuntimeSessionPreflight,
}

impl ReplTransactionPhase {
    /// Stable phase in cell rejection reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClassifyParse => "classify_parse",
            Self::HirLowering => "hir_lowering",
            Self::SemanticEffectChecks => "semantic_effect_checks",
            Self::VerifierGate => "verifier_gate",
            Self::CommitRecordConstruction => "commit_record_construction",
            Self::ImmediateVmExecution => "immediate_vm_execution",
            Self::EvidencePublication => "evidence_publication",
            Self::RuntimeSessionPreflight => "runtime_session_preflight",
        }
    }
}

/// Coordinate space retained with parser diagnostics at the REPL boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplParseCoordinateSpace {
    /// UTF-8 byte offsets in the authored document or dewrapped input.
    SourceUtf8Bytes,
    /// UTF-8 byte offsets in the generated compilation source.
    SyntheticSourceUtf8Bytes,
}

/// Structured cell transaction failure. Pre-commit variants leave committed
/// session state unchanged.
#[derive(Debug, Error)]
pub enum ReplTransactionError {
    #[error("REPL command input is owned by seq05.2: `{command}`")]
    CommandInputDelegated { command: String },
    #[error("REPL cell expects {}", .expected.iter().map(ExpectedToken::text).collect::<Vec<_>>().join(", "))]
    Incomplete {
        expected: Vec<ExpectedToken>,
        diagnostics: Vec<SyntaxDiagnostic>,
    },
    #[error("invalid or empty REPL input")]
    InvalidInput,
    #[error("REPL attached source parsing failed")]
    AttachedParse {
        diagnostics: Vec<SyntaxDiagnostic>,
        coordinate_space: ReplParseCoordinateSpace,
    },
    /// The original compiler rejection and the exact input slice in its
    /// generated controller. A rejected transaction never installs a cell.
    #[error("{error}")]
    Project {
        #[source]
        error: Box<ProjectCompileError>,
        mapping: Box<crate::diagnostics::ReplSourceMapping>,
    },
    #[error("{phase:?} failed: {message}")]
    Compile {
        phase: ReplTransactionPhase,
        message: String,
    },
    #[error("semantic/effect policy rejected the REPL cell: {message}")]
    EffectPolicy { message: String },
    #[error("Product AWBC verifier rejected the REPL cell: {message}")]
    Verifier { message: String },
    #[error("runtime project binding rejected the REPL cell before commit: {message}")]
    ProjectBinding { message: String },
    #[error(transparent)]
    SourceProjection(#[from] crate::diagnostics::AgentSourceProjectionError),
    #[error("failed to construct committed REPL cell record: {message}")]
    Commit { message: String },
}

impl ReplTransactionError {
    #[must_use]
    pub const fn phase(&self) -> ReplTransactionPhase {
        match self {
            Self::CommandInputDelegated { .. }
            | Self::Incomplete { .. }
            | Self::InvalidInput
            | Self::AttachedParse { .. } => ReplTransactionPhase::ClassifyParse,
            Self::Project { error, .. } => match error.stage() {
                ProjectCompileStage::Parse | ProjectCompileStage::Lint => {
                    ReplTransactionPhase::ClassifyParse
                }
                ProjectCompileStage::HirLower | ProjectCompileStage::HirProject => {
                    ReplTransactionPhase::HirLowering
                }
                ProjectCompileStage::Registration
                | ProjectCompileStage::Readiness
                | ProjectCompileStage::TypeCheck
                | ProjectCompileStage::EntryBinding
                | ProjectCompileStage::EntrySelection
                | ProjectCompileStage::StyleLower
                | ProjectCompileStage::FxLower
                | ProjectCompileStage::ViewLower
                | ProjectCompileStage::DialogueProfileAdmission
                | ProjectCompileStage::RuntimePlanLower => {
                    ReplTransactionPhase::SemanticEffectChecks
                }
            },
            Self::Compile { phase, .. } => *phase,
            Self::EffectPolicy { .. } => ReplTransactionPhase::SemanticEffectChecks,
            Self::Verifier { .. } => ReplTransactionPhase::VerifierGate,
            Self::ProjectBinding { .. } => ReplTransactionPhase::RuntimeSessionPreflight,
            Self::SourceProjection(_) => ReplTransactionPhase::EvidencePublication,
            Self::Commit { .. } => ReplTransactionPhase::CommitRecordConstruction,
        }
    }
}

impl ReplParseCoordinateSpace {
    /// Stable protocol spelling for this coordinate space.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SourceUtf8Bytes => "source_utf8_bytes",
            Self::SyntheticSourceUtf8Bytes => "synthetic_source",
        }
    }
}
