//! Sans-I/O verification over the accepted final-HIR project generation.
//!
//! Verification consumes one executable [`HirAnalysisProjectView`], its
//! exact [`ProjectSymbolTable`], and the matching [`FinalSemanticAnalysis`].
//! It never lowers syntax, links or clones HIR modules, reparses source text,
//! or rebuilds semantic facts from presentation labels.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

use arcweft_lang_hir::{
    body_edges::{HirBodyChild, HirBodyChildRole},
    expr::HirExprKind,
    identity::{ExprId, ItemId, StmtId},
    item::{HirItemKind, HirPredicateBody, HirProofBody, ProofTrust},
    leaf::{HirLiteral, HirStringLiteral},
    module::HirModule,
    project::HirAnalysisProjectView,
    source_index::{
        HirDeclarationSourceRole, HirExprSourceRole, HirItemSourceRole, HirSourcePresence,
        HirSourceQuery, HirSourceQueryError, HirStmtSourceRole,
    },
    stmt::{HirStatementBodyRole, HirStatementChild, HirStatementChildRole, HirStmtKind},
    symbol::{
        CallableDeclarationKey, CallableDeclarationOwner, ProjectSymbolTable, ProofArtifactId,
        ProofArtifactIdentityError,
    },
};
use arcweft_lang_sema::final_analysis::{
    CheckedAssertionDisposition, CheckedExpressionResolution, CheckedItemRole,
    CheckedLifetimePromotion, CheckedLifetimePromotionAuthorization, CheckedStatementPayload,
    CheckedUnsafeAudit, FinalSemanticAnalysis, FinalSemanticAnalysisError,
};
use arcweft_lang_sema::registration::RegisteredSemanticWorld;
use arcweft_lang_sema::types::TypeKind;
use arcweft_source::{
    Diagnostic as SourceDiagnostic, DiagnosticApplicability, DiagnosticCommand,
    DiagnosticCommandKind, DiagnosticLabel, DiagnosticSeverity, DiagnosticSuggestion,
    SourceCoordinate, SourceCoordinateError, SourceDocument, SourceEdit,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::insertion::{VerifierInsertionInventory, proof_stub_edit};
use crate::smt::{SmtCheck, SmtError, SmtOutcome, SmtProblem};

mod assertion_smt;
mod contracts;
pub use contracts::ContractSite;
mod call_witness;
mod inductive_proof;
mod insertion;
mod proof_dependencies;
mod propositional_proof;
pub mod smt;
#[cfg(test)]
mod solver_tests;

pub use call_witness::ProofCallWitnessProjection;
pub use insertion::{VerifierInsertionPolicy, VerifierInsertionTarget};

/// Tool-facing diagnostic severity.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// Verification mode selected by CLI, LSP, or build policy.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationMode {
    #[default]
    Dev,
    Test,
    Release,
}

/// Solver family selected by tooling.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    #[default]
    Emit,
    Oxiz,
    Z3,
}

impl BackendKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Emit => "emit",
            Self::Oxiz => "oxiz",
            Self::Z3 => "z3",
        }
    }
}

/// Verifier policy with mode and backend selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VerificationPolicy {
    pub mode: VerificationMode,
    pub backend: BackendKind,
    pub allow_trusted_proofs: bool,
}

impl Default for VerificationPolicy {
    fn default() -> Self {
        Self {
            mode: VerificationMode::Dev,
            backend: BackendKind::Emit,
            allow_trusted_proofs: true,
        }
    }
}

/// Verification obligation families understood by verifier tooling.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofObligationKind {
    FunctionContract,
    AssertionProof,
    LifetimePromotion,
    UnsafeLifetimeAudit,
    MustDropDischarge,
    ThreadCapture,
    ThreadJoinTyping,
    UpperLifetimeWrite,
    EffectCapability,
    ProofBody,
    TrustedProof,
    TrustedAssumption,
    RuntimeConflict,
}

impl ProofObligationKind {
    pub(crate) const fn owns_proof_insertion_span(self) -> bool {
        matches!(
            self,
            Self::LifetimePromotion
                | Self::MustDropDischarge
                | Self::ThreadCapture
                | Self::ThreadJoinTyping
                | Self::UpperLifetimeWrite
                | Self::EffectCapability
                | Self::ProofBody
        )
    }

    fn actions(self, obligation: &ProofObligation) -> Vec<ToolAction> {
        if !obligation.discharge.is_missing() {
            return Vec::new();
        }
        match self {
            Self::FunctionContract | Self::AssertionProof => vec![ToolAction::show_obligation()],
            Self::LifetimePromotion
            | Self::MustDropDischarge
            | Self::ThreadCapture
            | Self::ThreadJoinTyping
            | Self::UpperLifetimeWrite
            | Self::EffectCapability
            | Self::ProofBody => vec![
                ToolAction::generate_proof_stub(obligation),
                ToolAction::show_obligation(),
            ],
            Self::UnsafeLifetimeAudit => vec![ToolAction::generate_unsafe_audit()],
            Self::TrustedProof | Self::TrustedAssumption | Self::RuntimeConflict => Vec::new(),
        }
    }
}

/// How an obligation is discharged, or why it still needs attention.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProofDischarge {
    Automatic,
    RuntimeCheck,
    DebugOmitted,
    Documentation,
    Unsupported,
    FormalProof {
        id: String,
    },
    AuditedUnsafe {
        id: String,
    },
    TrustedProof {
        id: String,
        trusted_dependencies: Vec<String>,
    },
    Solver {
        backend: BackendKind,
    },
    Missing,
}

impl ProofDischarge {
    pub const fn is_missing(&self) -> bool {
        matches!(self, Self::Missing | Self::Unsupported)
    }

    pub const fn is_machine_proven(&self) -> bool {
        matches!(
            self,
            Self::Automatic | Self::FormalProof { .. } | Self::Solver { .. }
        )
    }
}

/// One proof obligation derived from typed HIR and exact semantic facts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProofObligation {
    pub id: String,
    pub kind: ProofObligationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<ContractSite>,
    pub message: String,
    pub subject: Option<String>,
    pub source: Option<SourceCoordinate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insertion_target: Option<VerifierInsertionTarget>,
    pub discharge: ProofDischarge,
    pub smt: Option<SmtProblem>,
    /// Session-only proof identity. Serialized labels never replace it.
    #[serde(skip)]
    pub proof_artifact: Option<ProofArtifactId>,
    /// Session-only assertion or audit statement that owns this obligation.
    #[serde(skip)]
    pub statement: Option<StmtId>,
}

impl ProofObligation {
    fn actions(&self) -> Vec<ToolAction> {
        self.kind.actions(self)
    }
}

/// Authoritative obligation position in the report that produced a pending
/// diagnostic. Labels and translated diagnostics are not session identities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PendingObligationRow(usize);

/// JSON diagnostic shared by CLI, LSP, and Agent tooling.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VerificationDiagnostic {
    pub id: String,
    pub severity: Severity,
    pub message: String,
    pub source: Option<SourceCoordinate>,
    pub obligation: Option<String>,
    /// Session-only link; solver failures and unrelated diagnostics never own it.
    #[serde(skip)]
    pub pending_owner: Option<PendingObligationRow>,
    pub related_ids: Vec<String>,
    pub actions: Vec<ToolAction>,
}

/// Stable action descriptor consumed by LSP code actions and Agent tooling.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolAction {
    pub id: String,
    pub label: String,
    pub kind: ToolActionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_edit: Option<ToolActionSourceEdit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<ToolActionCommand>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolActionKind {
    GenerateProofStub,
    GenerateUnsafeAudit,
    ShowObligation,
    NavigateToProof,
    NavigateToUnsafeAudit,
}

impl From<ToolActionKind> for DiagnosticCommandKind {
    fn from(kind: ToolActionKind) -> Self {
        match kind {
            ToolActionKind::GenerateProofStub | ToolActionKind::GenerateUnsafeAudit => Self::Fix,
            ToolActionKind::ShowObligation
            | ToolActionKind::NavigateToProof
            | ToolActionKind::NavigateToUnsafeAudit => Self::Inspect,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolActionSourceEdit {
    pub span: SourceCoordinate,
    pub replacement: String,
    pub applicability: ToolActionApplicability,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolActionApplicability {
    MachineApplicable,
    MaybeIncorrect,
    HasPlaceholders,
    Unspecified,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolActionCommand {
    pub id: String,
    pub title: String,
}

impl ToolAction {
    fn generate_proof_stub(obligation: &ProofObligation) -> Self {
        let mut action = Self {
            id: "action.generate_proof_stub".to_owned(),
            label: "Generate proof stub".to_owned(),
            kind: ToolActionKind::GenerateProofStub,
            source_edit: None,
            command: Some(ToolActionCommand::new(
                "arcweft.verify.generateProofStub",
                "Generate proof stub",
            )),
        };
        if let Some((span, replacement, applicability)) = proof_stub_edit(obligation) {
            action = action.with_source_edit(span, replacement, applicability);
        }
        action
    }

    fn show_obligation() -> Self {
        Self {
            id: "action.show_obligation".to_owned(),
            label: "Show proof obligation".to_owned(),
            kind: ToolActionKind::ShowObligation,
            source_edit: None,
            command: Some(ToolActionCommand::new(
                "arcweft.verify.showObligation",
                "Show proof obligation",
            )),
        }
    }

    fn generate_unsafe_audit() -> Self {
        Self {
            id: "action.generate_unsafe_audit".to_owned(),
            label: "Generate unsafe lifetime audit metadata".to_owned(),
            kind: ToolActionKind::GenerateUnsafeAudit,
            source_edit: None,
            command: Some(ToolActionCommand::new(
                "arcweft.verify.generateUnsafeAudit",
                "Generate unsafe lifetime audit metadata",
            )),
        }
    }

    #[must_use]
    pub fn with_source_edit(
        mut self,
        span: SourceCoordinate,
        replacement: impl Into<String>,
        applicability: ToolActionApplicability,
    ) -> Self {
        self.source_edit = Some(ToolActionSourceEdit {
            span,
            replacement: replacement.into(),
            applicability,
        });
        self
    }

    pub fn source_edit(&self) -> Option<&ToolActionSourceEdit> {
        self.source_edit.as_ref()
    }

    pub fn host_command(&self) -> ToolActionCommand {
        self.command.clone().unwrap_or_else(|| {
            ToolActionCommand::new(format!("arcweft.{}", self.id), self.label.clone())
        })
    }

    pub fn diagnostic_suggestion(&self, document: &SourceDocument) -> Option<DiagnosticSuggestion> {
        let edit = self.source_edit.as_ref()?;
        let span = edit.span.resolve(document).ok()?;
        Some(
            DiagnosticSuggestion::new(self.label.clone(), edit.applicability.into())
                .with_edit(SourceEdit::new(span, edit.replacement.clone())),
        )
    }

    pub fn diagnostic_command(&self, obligation: Option<&str>) -> Option<DiagnosticCommand> {
        if self.source_edit.is_some() {
            return None;
        }
        let command = self.host_command();
        let mut diagnostic = DiagnosticCommand::new(self.kind.into(), command.id, command.title);
        if let Some(obligation) = obligation {
            diagnostic = diagnostic.with_argument(obligation.to_owned());
        }
        Some(diagnostic)
    }
}

impl ToolActionSourceEdit {
    pub const fn span(&self) -> &SourceCoordinate {
        &self.span
    }

    pub fn replacement(&self) -> &str {
        &self.replacement
    }

    pub const fn applicability(&self) -> ToolActionApplicability {
        self.applicability
    }
}

impl ToolActionCommand {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }
}

impl From<ToolActionApplicability> for DiagnosticApplicability {
    fn from(value: ToolActionApplicability) -> Self {
        match value {
            ToolActionApplicability::MachineApplicable => Self::MachineApplicable,
            ToolActionApplicability::MaybeIncorrect => Self::MaybeIncorrect,
            ToolActionApplicability::HasPlaceholders => Self::HasPlaceholders,
            ToolActionApplicability::Unspecified => Self::Unspecified,
        }
    }
}

impl From<Severity> for DiagnosticSeverity {
    fn from(value: Severity) -> Self {
        match value {
            Severity::Info => Self::Info,
            Severity::Warning => Self::Warning,
            Severity::Error => Self::Error,
        }
    }
}

impl VerificationDiagnostic {
    pub fn source_diagnostic(&self, document: &SourceDocument) -> SourceDiagnostic {
        let mut diagnostic = SourceDiagnostic::new(self.severity.into(), self.message.clone())
            .with_code(self.id.clone());
        if let Some(span) = &self.source
            && let Ok(exact) = span.resolve(document)
        {
            diagnostic = diagnostic.with_label(DiagnosticLabel::primary(
                exact,
                Some("verifier diagnostic".to_owned()),
            ));
        }
        if let Some(obligation) = &self.obligation {
            diagnostic = diagnostic.with_note(format!("obligation: {obligation}"));
        }
        for related in &self.related_ids {
            diagnostic = diagnostic.with_note(format!("related: {related}"));
        }
        for action in &self.actions {
            if let Some(suggestion) = action.diagnostic_suggestion(document) {
                diagnostic = diagnostic.with_suggestion(suggestion);
            }
            if let Some(command) = action.diagnostic_command(self.obligation.as_deref()) {
                diagnostic = diagnostic.with_command(command);
            }
        }
        diagnostic
    }
}

/// Proof item summary carried into manifests and LSP hovers.
///
/// `id` is presentation only. [`VerificationReport::proof_artifacts`] is the
/// sole identity inventory used for semantic joins.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProofSummary {
    pub id: String,
    pub source: SourceCoordinate,
    pub trust: ProofTrustSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_dependencies: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProofTrustSummary {
    Pending,
    Verified,
    /// Authored trust declaration retained alongside the proof-body obligation.
    Trusted {
        reason: String,
        source: SourceCoordinate,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UnsafeAuditSummary {
    pub id: String,
    pub source: Option<SourceCoordinate>,
    pub has_reason: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub has_safety_doc: bool,
    /// Typed owner used for all in-process joins.
    #[serde(skip)]
    pub statement: Option<StmtId>,
}

/// Complete verifier report for one accepted project generation.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub policy: VerificationPolicy,
    pub diagnostics: Vec<VerificationDiagnostic>,
    pub obligations: Vec<ProofObligation>,
    pub solver_checks: Vec<SolverCheck>,
    pub proofs: Vec<ProofSummary>,
    pub unsafe_audits: Vec<UnsafeAuditSummary>,
    /// Session-only identities matching `proofs` in the same source order.
    #[serde(skip)]
    pub proof_artifacts: Vec<ProofArtifactId>,
    /// Session-only, bounded Call evidence projected from complete semantic facts.
    #[serde(skip)]
    pub call_witnesses: Vec<ProofCallWitnessProjection>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SolverCheck {
    pub obligation: String,
    pub backend: BackendKind,
    pub outcome: Option<SmtOutcome>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<String>,
    pub error: Option<String>,
    pub required: bool,
}

/// Rejection of a verifier input before any report is published.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum VerificationInputError {
    #[error(transparent)]
    SemanticGeneration(#[from] FinalSemanticAnalysisError),
    #[error(transparent)]
    SourceQuery(#[from] HirSourceQueryError),
    #[error(transparent)]
    SourceCoordinate(#[from] SourceCoordinateError),
    #[error(transparent)]
    ProofIdentity(#[from] ProofArtifactIdentityError),
    #[error("final semantic analysis is missing item fact for {owner:?}")]
    MissingItemFact { owner: ItemId },
    #[error("final semantic analysis is missing statement fact for {owner:?}")]
    MissingStatementFact { owner: StmtId },
    #[error("final semantic item fact disagrees with HIR item {owner:?}")]
    ItemRoleMismatch { owner: ItemId },
    #[error("final semantic statement fact disagrees with HIR statement {owner:?}")]
    StatementRoleMismatch { owner: StmtId },
    #[error("final semantic expression fact is missing for {owner:?}")]
    MissingExpressionFact { owner: ExprId },
    #[error("proof item {owner:?} is absent from the registered callable authority")]
    MissingProofSymbol { owner: ItemId },
    #[error("proof item {owner:?} disagrees with the checked declaration topology")]
    ProofDependencyOwnerMismatch { owner: ItemId },
    #[error("checked call dependency topology repeats a declaration at {owner:?}")]
    DuplicateDependencyOwner { owner: ItemId },
    #[error("checked call {expression:?} refers to an unregistered proof dependency")]
    UnregisteredProofDependency { expression: ExprId },
    #[error("lifetime promotion {owner:?} does not match its checked authorization")]
    PromotionAuthorizationMismatch { owner: ExprId },
    #[error("proof dependency inventory exceeds its verification work limit of {limit}")]
    ProofDependencyWorkLimit { limit: usize },
    #[error("typed HIR source role for {owner:?} has no present source site")]
    MissingSourceSite { owner: VerificationOwner },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerificationOwner {
    Item(ItemId),
    Expression(ExprId),
    Statement(StmtId),
}

/// Verifies one exact accepted final-HIR generation.
pub fn verify_project(
    project: HirAnalysisProjectView<'_>,
    world: &RegisteredSemanticWorld,
    semantics: &FinalSemanticAnalysis,
    policy: VerificationPolicy,
) -> Result<VerificationReport, VerificationInputError> {
    verify_checked_project(
        project,
        world,
        semantics,
        policy,
        AssertionProofMode::Collect,
    )
    .map(|verified| verified.report)
}

/// Verified assertion evidence tied to the exact checked generation used by
/// the executable compiler. The serialized report cannot supply this evidence.
pub struct RuntimeProjectVerification<'a> {
    semantics: &'a FinalSemanticAnalysis,
    discharged_assertions: BTreeSet<StmtId>,
    verified_promotions: BTreeSet<ExprId>,
    report: VerificationReport,
}

impl RuntimeProjectVerification<'_> {
    pub const fn report(&self) -> &VerificationReport {
        &self.report
    }

    pub fn into_report(self) -> VerificationReport {
        self.report
    }

    /// An assertion may be omitted only if every condition on this exact
    /// statement in this exact analysis has a checked proof.
    pub fn proves_assertion(&self, semantics: &FinalSemanticAnalysis, owner: StmtId) -> bool {
        std::ptr::eq(semantics, self.semantics) && self.discharged_assertions.contains(&owner)
    }

    /// Retrieves the admitted operation from the exact verified source generation.
    pub fn lifetime_promotion(
        &self,
        semantics: &FinalSemanticAnalysis,
        owner: ExprId,
    ) -> Option<RuntimeVerifiedLifetimePromotion> {
        if std::ptr::eq(semantics, self.semantics)
            && self.verified_promotions.contains(&owner)
            && let CheckedExpressionResolution::LifetimePromotion(request) =
                semantics.expression(owner)?.resolution()
        {
            return Some(RuntimeVerifiedLifetimePromotion {
                owner,
                request: request.clone(),
            });
        }
        None
    }
}

/// Generation-bound evidence emitted for a discharged lifetime promotion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeVerifiedLifetimePromotion {
    owner: ExprId,
    request: Box<CheckedLifetimePromotion>,
}

impl RuntimeVerifiedLifetimePromotion {
    pub const fn owner(&self) -> ExprId {
        self.owner
    }
    pub const fn request(&self) -> &CheckedLifetimePromotion {
        &self.request
    }
}

/// Executable admission can fail after the source generation has been checked.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimeVerificationError {
    #[error(transparent)]
    Input(#[from] VerificationInputError),
    #[error("lifetime promotion has no executable ownership transfer")]
    PromotionExecutionUnavailable {
        request: Box<CheckedLifetimePromotion>,
    },
}

/// Checks compile-time assertions using a bounded finite proof over the same
/// propositional queries used by the tooling solver adapters.
pub fn verify_project_for_runtime<'a>(
    project: HirAnalysisProjectView<'_>,
    world: &RegisteredSemanticWorld,
    semantics: &'a FinalSemanticAnalysis,
) -> Result<RuntimeProjectVerification<'a>, RuntimeVerificationError> {
    let CheckedProjectVerification {
        report,
        verified_promotions,
    } = verify_checked_project(
        project,
        world,
        semantics,
        VerificationPolicy::default(),
        AssertionProofMode::CheckFinite,
    )?;
    for (owner, expression) in semantics.expressions() {
        let CheckedExpressionResolution::LifetimePromotion(request) = expression.resolution()
        else {
            continue;
        };
        if !verified_promotions.contains(&owner) {
            return Err(RuntimeVerificationError::PromotionExecutionUnavailable {
                request: request.clone(),
            });
        }
    }
    let mut statements = BTreeMap::new();
    for obligation in &report.obligations {
        if obligation.kind == ProofObligationKind::AssertionProof
            && let Some(owner) = obligation.statement
        {
            let proved = obligation.discharge.is_machine_proven();
            statements
                .entry(owner)
                .and_modify(|all_proved| *all_proved &= proved)
                .or_insert(proved);
        }
    }
    let discharged_assertions = statements
        .into_iter()
        .filter_map(|(owner, proved)| proved.then_some(owner))
        .collect();
    Ok(RuntimeProjectVerification {
        semantics,
        discharged_assertions,
        verified_promotions,
        report,
    })
}

fn checked_promotion_audit(
    semantics: &FinalSemanticAnalysis,
    owner: ExprId,
) -> Result<&CheckedUnsafeAudit, VerificationInputError> {
    semantics
        .promotion_audit(owner)
        .ok_or(VerificationInputError::PromotionAuthorizationMismatch { owner })
}

#[derive(Clone, Copy)]
enum AssertionProofMode {
    Collect,
    CheckFinite,
}

fn verify_checked_project(
    project: HirAnalysisProjectView<'_>,
    world: &RegisteredSemanticWorld,
    semantics: &FinalSemanticAnalysis,
    policy: VerificationPolicy,
    assertion_mode: AssertionProofMode,
) -> Result<CheckedProjectVerification, VerificationInputError> {
    let symbols = world.symbols();
    semantics.validate_generation(project, symbols)?;
    let insertion = VerifierInsertionInventory::from_project(project);
    let mut verifier = ProjectVerifier {
        project,
        symbols,
        world,
        semantics,
        assertion_mode,
        insertion,
        inductive_proofs: inductive_proof::prove_project(project, symbols, semantics),
        proved_lifetime_relations: BTreeMap::new(),
        verified_promotions: BTreeSet::new(),
        report: VerificationReport {
            policy,
            ..VerificationReport::default()
        },
    };
    verifier.verify()?;
    let verified_promotions = std::mem::take(&mut verifier.verified_promotions);
    let report = verifier.finish()?;
    Ok(CheckedProjectVerification {
        report,
        verified_promotions,
    })
}

struct CheckedProjectVerification {
    report: VerificationReport,
    verified_promotions: BTreeSet<ExprId>,
}

struct ProjectVerifier<'project, 'catalog> {
    project: HirAnalysisProjectView<'project>,
    symbols: &'catalog ProjectSymbolTable,
    world: &'catalog RegisteredSemanticWorld,
    semantics: &'catalog FinalSemanticAnalysis,
    assertion_mode: AssertionProofMode,
    insertion: VerifierInsertionInventory,
    inductive_proofs: BTreeMap<ItemId, inductive_proof::Method>,
    proved_lifetime_relations: BTreeMap<
        CallableDeclarationKey,
        &'catalog arcweft_lang_sema::final_analysis::CheckedLifetimeOutlives,
    >,
    verified_promotions: BTreeSet<ExprId>,
    report: VerificationReport,
}

impl<'catalog> ProjectVerifier<'_, 'catalog> {
    fn verify(&mut self) -> Result<(), VerificationInputError> {
        let calls = std::cell::OnceCell::new();
        for item in self.project.items() {
            let owner = item.id();
            let checked = self
                .semantics
                .item(owner)
                .ok_or(VerificationInputError::MissingItemFact { owner })?;
            if checked.role().family() != item.item().kind().family() {
                return Err(VerificationInputError::ItemRoleMismatch { owner });
            }
            if let Some(contracts) = self.semantics.contracts().get(owner) {
                self.collect_contracts(item.module(), owner, contracts, &calls)?;
            }
            match item.item().kind() {
                HirItemKind::Predicate(predicate) => {
                    self.validate_predicate(item.module(), predicate)?;
                }
                HirItemKind::Proof(proof) => {
                    if !matches!(checked.role(), CheckedItemRole::Proof) {
                        return Err(VerificationInputError::ItemRoleMismatch { owner });
                    }
                    self.collect_proof(item.module(), owner, proof)?;
                }
                _ => {}
            }
        }
        let modules = self
            .project
            .modules()
            .map(|(_, module)| (module.module_id(), module))
            .collect::<BTreeMap<_, _>>();
        for (owner, _) in self.semantics.statements() {
            let module = modules
                .get(&owner.module())
                .ok_or(VerificationInputError::MissingStatementFact { owner })?;
            let statement = module
                .resolve_stmt(owner)
                .map_err(|_| VerificationInputError::MissingStatementFact { owner })?;
            self.collect_statement(module, owner, statement.kind())?;
        }
        for (owner, expression) in self.semantics.expressions() {
            if let CheckedExpressionResolution::LifetimePromotion(request) = expression.resolution()
            {
                self.collect_promotion(owner, request)?;
            }
        }
        Ok(())
    }

    fn collect_promotion(
        &mut self,
        owner: ExprId,
        request: &CheckedLifetimePromotion,
    ) -> Result<(), VerificationInputError> {
        self.validate_expression(request.receiver())?;
        let (subject, proof_artifact, discharge, statement) = match request.authorization() {
            CheckedLifetimePromotionAuthorization::WithoutProof => {
                (None, None, ProofDischarge::Missing, None)
            }
            CheckedLifetimePromotionAuthorization::Proof { declaration, .. } => {
                let CallableDeclarationKey::Existing(source_declaration) = declaration else {
                    return Err(VerificationInputError::PromotionAuthorizationMismatch { owner });
                };
                let artifact = self
                    .symbols
                    .proof_artifact(self.project.project_view(), source_declaration)?;
                let id = source_declaration.qualified_name();
                let discharged =
                    self.proved_lifetime_relations
                        .get(declaration)
                        .is_some_and(|relation| {
                            relation.target() == request.target()
                                && self
                                    .semantics
                                    .expression(relation.receiver())
                                    .and_then(|expression| expression.value_type())
                                    .zip(
                                        self.semantics
                                            .expression(request.receiver())
                                            .and_then(|expression| expression.value_type()),
                                    )
                                    .is_some_and(|(formal, actual)| formal == actual)
                        });
                (
                    Some(id.clone()),
                    Some(artifact),
                    if discharged {
                        ProofDischarge::FormalProof { id }
                    } else {
                        ProofDischarge::Missing
                    },
                    None,
                )
            }
            CheckedLifetimePromotionAuthorization::Audit {
                owner: audit_owner,
                id,
                ..
            } => {
                let audit = checked_promotion_audit(self.semantics, owner)?;
                let id = id.as_public_id().as_str();
                let discharge = if audit.is_complete() {
                    ProofDischarge::AuditedUnsafe { id: id.to_owned() }
                } else {
                    ProofDischarge::Missing
                };
                (Some(id.to_owned()), None, discharge, Some(*audit_owner))
            }
        };
        if !discharge.is_missing() {
            self.verified_promotions.insert(owner);
        }
        let source = SourceCoordinate::from_span(request.source());
        let obligation = ProofObligation {
            contract: None,
            id: format!(
                "lifetime_promotion.{}.{}",
                source.source().id().as_str(),
                source.range().start()
            ),
            kind: ProofObligationKind::LifetimePromotion,
            message: format!(
                "lifetime promotion to '{}' requires a lifetime proof or complete audit",
                request.target().as_str()
            ),
            subject,
            source: Some(source),
            insertion_target: self
                .insertion
                .proof_target_for_kind(owner.module(), ProofObligationKind::LifetimePromotion),
            discharge,
            smt: None,
            proof_artifact,
            statement,
        };
        self.report
            .push_obligation(obligation, PendingReason::ByPolicy);
        Ok(())
    }

    fn validate_predicate(
        &self,
        module: &HirModule,
        predicate: &arcweft_lang_hir::item::HirPredicate,
    ) -> Result<(), VerificationInputError> {
        self.validate_expressions(predicate.requires())?;
        self.validate_expressions(predicate.ensures())?;
        match predicate.body() {
            HirPredicateBody::Expression { expression, .. } => {
                self.validate_expression(*expression)
            }
            HirPredicateBody::Block {
                statements, tail, ..
            } => {
                self.validate_statements(module, statements)?;
                self.validate_expression(*tail)
            }
            HirPredicateBody::Error { expression, .. } => {
                Err(VerificationInputError::MissingExpressionFact { owner: *expression })
            }
        }
    }

    fn collect_proof(
        &mut self,
        module: &HirModule,
        owner: ItemId,
        proof: &arcweft_lang_hir::item::HirProof,
    ) -> Result<(), VerificationInputError> {
        self.validate_expressions(proof.requires())?;
        self.validate_expressions(proof.ensures())?;
        match proof.body() {
            HirProofBody::Expression { expression, .. } => {
                self.validate_expression(*expression)?;
            }
            HirProofBody::Block {
                statements, tail, ..
            } => {
                self.validate_statements(module, statements)?;
                self.validate_expression(*tail)?;
            }
            HirProofBody::Error { expression, .. } => {
                return Err(VerificationInputError::MissingExpressionFact { owner: *expression });
            }
        }

        let symbol = self
            .symbols
            .callable_symbols()
            .find(|symbol| {
                symbol.source_item() == owner && symbol.owner() == CallableDeclarationOwner::Proof
            })
            .ok_or(VerificationInputError::MissingProofSymbol { owner })?;
        let CallableDeclarationKey::Existing(declaration) = symbol.declaration() else {
            return Err(VerificationInputError::MissingProofSymbol { owner });
        };
        let artifact = self
            .symbols
            .proof_artifact(self.project.project_view(), declaration)?;
        let source = item_source(module, owner)?;
        let label = declaration.qualified_name();
        let obligation_id = format!("proof.{label}.body");
        let relation = self.prove_lifetime_postcondition(module, owner, proof);
        if let Some(relation) = relation {
            self.proved_lifetime_relations
                .insert(symbol.declaration().clone(), relation);
        }
        let structural = self.inductive_proofs.get(&owner).copied();
        let body_query = (matches!(proof.trust(), ProofTrust::Verified)
            && relation.is_none()
            && structural.is_none())
        .then(|| {
            assertion_smt::proof_body_counterexample(
                &obligation_id,
                module,
                self.project.project_view(),
                self.symbols,
                self.semantics,
                owner,
                proof,
            )
        })
        .flatten();
        if body_query
            .as_ref()
            .is_some_and(|query| query.contradictory_premises)
        {
            self.warn_contradictory_premises(&label, source.clone());
        }
        let contract_proved = body_query.as_ref().is_some_and(|query| {
            query.entailed_by_premises || propositional_proof::proves_assertion(&query.problem)
        });
        let proved = relation.is_some() || structural.is_some() || contract_proved;
        let trust = match proof.trust() {
            ProofTrust::Verified if proved => ProofTrustSummary::Verified,
            ProofTrust::Verified => ProofTrustSummary::Pending,
            ProofTrust::Trusted { reason } => ProofTrustSummary::Trusted {
                reason: reason.as_str().to_owned(),
                source: source_lookup(
                    module,
                    HirSourceQuery::Item {
                        owner,
                        role: HirItemSourceRole::Declaration(
                            HirDeclarationSourceRole::ProofTrustAttribute,
                        ),
                    },
                    VerificationOwner::Item(owner),
                )?,
            },
            ProofTrust::Recovery => return Err(VerificationInputError::ItemRoleMismatch { owner }),
        };
        let obligation = ProofObligation {
            contract: None,
            id: obligation_id.clone(),
            kind: ProofObligationKind::ProofBody,
            message: if relation.is_some() {
                format!("proved the checked outlives relation in `{label}`")
            } else if let Some(method) = structural {
                match method {
                    inductive_proof::Method::Induction => {
                        format!("proved `{label}` by structural induction")
                    }
                    inductive_proof::Method::Reduction => {
                        format!("proved `{label}` by checked reduction")
                    }
                }
            } else if contract_proved {
                format!("proved the checked postconditions of `{label}`")
            } else {
                format!("proof `{label}` awaits typed proof discharge")
            },
            subject: Some(label.clone()),
            source: Some(source.clone()),
            insertion_target: self
                .insertion
                .proof_target_for_kind(module.module_id(), ProofObligationKind::ProofBody),
            discharge: if proved {
                ProofDischarge::FormalProof { id: label.clone() }
            } else {
                ProofDischarge::Missing
            },
            smt: body_query.map(|query| query.problem),
            proof_artifact: Some(artifact.clone()),
            statement: None,
        };
        let mut pending = PendingReason::ByPolicy;
        if obligation.discharge.is_missing()
            && matches!(self.assertion_mode, AssertionProofMode::CheckFinite)
        {
            let mut claims = self
                .semantics
                .hir_topology()
                .declaration_semantic_paths(symbol.declaration())
                .map_err(|_| VerificationInputError::MissingProofSymbol { owner })?
                .statement_owners()
                .filter(|&statement| {
                    self.semantics.statement(statement).is_some_and(|checked| {
                        matches!(
                            checked.payload(),
                            CheckedStatementPayload::Assertion(
                                CheckedAssertionDisposition::ProofBodyClaim
                            )
                        )
                    })
                });
            if let Some(claim) = claims.next() {
                // A combined obligation cannot assign a failed discharge
                // to a particular claim when several are present.
                let site = if claims.next().is_none() {
                    Some(statement_source(module, claim)?)
                } else {
                    None
                };
                pending = PendingReason::UnresolvedProof(site);
            }
        }
        self.report.push_obligation(obligation, pending);
        self.report.proofs.push(ProofSummary {
            id: label,
            source,
            trust,
            trusted_dependencies: Vec::new(),
        });
        self.report.proof_artifacts.push(artifact);
        Ok(())
    }

    fn prove_lifetime_postcondition(
        &self,
        module: &HirModule,
        owner: ItemId,
        proof: &arcweft_lang_hir::item::HirProof,
    ) -> Option<&'catalog arcweft_lang_sema::final_analysis::CheckedLifetimeOutlives> {
        let [condition] = proof.ensures() else {
            return None;
        };
        if !matches!(proof.trust(), ProofTrust::Verified)
            || !proof.generic_parameters().is_empty()
            || !proof.requires().is_empty()
            || !proof.where_predicates().is_empty()
            || proof.parameters().len() != 1
        {
            return None;
        }
        let unit = match proof.body() {
            HirProofBody::Expression { expression, .. } => *expression,
            HirProofBody::Block {
                statements, tail, ..
            } if statements.is_empty() => *tail,
            _ => return None,
        };
        if !matches!(module.resolve_expr(unit).ok()?.kind(), HirExprKind::Unit) {
            return None;
        }
        let CheckedExpressionResolution::LifetimeOutlives(relation) =
            self.semantics.expression(*condition)?.resolution()
        else {
            return None;
        };
        if relation.proof() != owner {
            return None;
        }
        let receiver = self
            .semantics
            .expression(relation.receiver())?
            .value_type()?;
        self.world
            .checked_ownership(
                self.semantics,
                receiver,
                arcweft_lang_sema::ownership::CheckedOwnershipLimits::PRODUCTION,
            )
            .ok()?;
        Some(relation)
    }

    fn collect_statement(
        &mut self,
        module: &HirModule,
        owner: StmtId,
        statement: &HirStmtKind,
    ) -> Result<(), VerificationInputError> {
        let checked = self
            .semantics
            .statement(owner)
            .ok_or(VerificationInputError::MissingStatementFact { owner })?;
        match checked.payload() {
            CheckedStatementPayload::Assertion(disposition) => {
                self.collect_assertion(module, owner, statement, *disposition)
            }
            CheckedStatementPayload::UnsafeAudit(audit) => {
                let audit = audit.clone();
                self.collect_unsafe_audit(module, owner, statement, &audit)
            }
            _ if matches!(
                statement,
                HirStmtKind::Assertion { .. } | HirStmtKind::UnsafeLifetime { .. }
            ) =>
            {
                Err(VerificationInputError::StatementRoleMismatch { owner })
            }
            _ => Ok(()),
        }
    }

    fn collect_assertion(
        &mut self,
        module: &HirModule,
        owner: StmtId,
        statement: &HirStmtKind,
        disposition: CheckedAssertionDisposition,
    ) -> Result<(), VerificationInputError> {
        if !matches!(statement, HirStmtKind::Assertion { .. }) {
            return Err(VerificationInputError::StatementRoleMismatch { owner });
        }
        let conditions = self.checked_assertion_conditions(owner, statement)?;
        if !matches!(disposition, CheckedAssertionDisposition::PendingProof) {
            return Ok(());
        }
        let assertion = self.report.obligations.len();
        for (index, condition) in conditions.into_iter().enumerate() {
            let source = source_lookup(
                module,
                HirSourceQuery::Expr {
                    owner: condition,
                    role: HirExprSourceRole::Whole,
                },
                VerificationOwner::Expression(condition),
            )?;
            let id = format!("assertion.{assertion}.condition.{index}");
            let smt = assertion_smt::counterexample(&id, module, self.semantics, condition);
            let discharge = if matches!(self.assertion_mode, AssertionProofMode::CheckFinite)
                && smt
                    .as_ref()
                    .is_some_and(propositional_proof::proves_assertion)
            {
                ProofDischarge::Automatic
            } else {
                ProofDischarge::Missing
            };
            let obligation = ProofObligation {
                contract: None,
                id,
                kind: ProofObligationKind::AssertionProof,
                message: format!("assert.prove condition {index} requires compile-time discharge"),
                subject: Some(format!("condition.{index}")),
                source: Some(source),
                insertion_target: None,
                discharge,
                smt,
                proof_artifact: None,
                statement: Some(owner),
            };
            self.report
                .push_obligation(obligation, PendingReason::UnresolvedProof(None));
        }
        Ok(())
    }

    fn checked_assertion_conditions(
        &self,
        owner: StmtId,
        statement: &HirStmtKind,
    ) -> Result<Vec<ExprId>, VerificationInputError> {
        let edges = statement
            .try_child_edges()
            .map_err(|_| VerificationInputError::StatementRoleMismatch { owner })?;
        if edges.is_empty() {
            return Err(VerificationInputError::StatementRoleMismatch { owner });
        }
        edges
            .into_iter()
            .enumerate()
            .map(|(index, edge)| {
                let expected = u32::try_from(index)
                    .map_err(|_| VerificationInputError::StatementRoleMismatch { owner })?;
                let (
                    HirStatementChildRole::AssertionCondition { ordinal },
                    HirStatementChild::Expression(expression),
                ) = (edge.role(), edge.child())
                else {
                    return Err(VerificationInputError::StatementRoleMismatch { owner });
                };
                if ordinal != expected {
                    return Err(VerificationInputError::StatementRoleMismatch { owner });
                }
                let checked = self
                    .semantics
                    .expression(expression)
                    .ok_or(VerificationInputError::MissingExpressionFact { owner: expression })?;
                if checked.value_type() != Some(&TypeKind::Bool) || !checked.effects().is_empty() {
                    return Err(VerificationInputError::StatementRoleMismatch { owner });
                }
                Ok(expression)
            })
            .collect()
    }

    fn collect_unsafe_audit(
        &mut self,
        module: &HirModule,
        owner: StmtId,
        statement: &HirStmtKind,
        audit: &CheckedUnsafeAudit,
    ) -> Result<(), VerificationInputError> {
        let reason = self.checked_unsafe_audit_children(owner, statement)?;
        if reason.map(|(owner, _)| owner) != audit.reason() {
            return Err(VerificationInputError::StatementRoleMismatch { owner });
        }
        let reason = reason.map(|(_, text)| text.to_owned());
        let has_reason = reason.is_some();
        let source = statement_source(module, owner)?;
        let id = audit.id().as_public_id().as_str().to_owned();
        let complete = has_reason && audit.has_safety_doc();
        self.report.unsafe_audits.push(UnsafeAuditSummary {
            id: id.clone(),
            source: Some(source.clone()),
            has_reason,
            reason,
            has_safety_doc: audit.has_safety_doc(),
            statement: Some(owner),
        });
        if !complete {
            let obligation = ProofObligation {
                contract: None,
                id: format!("unsafe_audit.{id}"),
                kind: ProofObligationKind::UnsafeLifetimeAudit,
                message: match (has_reason, audit.has_safety_doc()) {
                    (true, false) => {
                        format!("unsafe lifetime audit `{id}` requires SAFETY documentation")
                    }
                    (false, true) => format!("unsafe lifetime audit `{id}` requires a reason"),
                    (false, false) => format!(
                        "unsafe lifetime audit `{id}` requires a reason and SAFETY documentation"
                    ),
                    (true, true) => unreachable!("the audit is complete"),
                },
                subject: Some(id),
                source: Some(source),
                insertion_target: None,
                discharge: ProofDischarge::Missing,
                smt: None,
                proof_artifact: None,
                statement: Some(owner),
            };
            self.report
                .push_obligation(obligation, PendingReason::ByPolicy);
        }
        Ok(())
    }

    fn checked_unsafe_audit_children(
        &self,
        owner: StmtId,
        statement: &HirStmtKind,
    ) -> Result<Option<(ExprId, &str)>, VerificationInputError> {
        let bodies = statement
            .body_projections()
            .map_err(|_| VerificationInputError::StatementRoleMismatch { owner })?;
        let [body] = bodies.as_slice() else {
            return Err(VerificationInputError::StatementRoleMismatch { owner });
        };
        if body.role() != &HirStatementBodyRole::UnsafeLifetime {
            return Err(VerificationInputError::StatementRoleMismatch { owner });
        }
        let body_statements = body
            .children()
            .iter()
            .enumerate()
            .map(|(index, edge)| {
                let expected = u32::try_from(index)
                    .map_err(|_| VerificationInputError::StatementRoleMismatch { owner })?;
                let (HirBodyChildRole::Statement { ordinal }, HirBodyChild::Statement(child)) =
                    (edge.role(), edge.child())
                else {
                    return Err(VerificationInputError::StatementRoleMismatch { owner });
                };
                if ordinal != expected {
                    return Err(VerificationInputError::StatementRoleMismatch { owner });
                }
                self.semantics
                    .statement(child)
                    .ok_or(VerificationInputError::MissingStatementFact { owner: child })?;
                Ok(child)
            })
            .collect::<Result<Vec<_>, _>>()?;

        let mut reason = None;
        let mut next_body = 0_usize;
        for edge in statement
            .try_child_edges()
            .map_err(|_| VerificationInputError::StatementRoleMismatch { owner })?
        {
            match (edge.role(), edge.child()) {
                (
                    HirStatementChildRole::UnsafeReason,
                    HirStatementChild::Expression(expression),
                ) if reason.is_none() => {
                    let checked = self.semantics.expression(expression).ok_or(
                        VerificationInputError::MissingExpressionFact { owner: expression },
                    )?;
                    let CheckedExpressionResolution::Literal(HirLiteral::String(
                        HirStringLiteral::Value(text),
                    )) = checked.resolution()
                    else {
                        return Err(VerificationInputError::StatementRoleMismatch { owner });
                    };
                    reason = Some((expression, text.as_ref()));
                }
                (
                    HirStatementChildRole::BodyItem {
                        body: HirStatementBodyRole::UnsafeLifetime,
                        ordinal,
                    },
                    HirStatementChild::Statement(child),
                ) if u32::try_from(next_body).ok() == Some(ordinal)
                    && body_statements.get(next_body) == Some(&child) =>
                {
                    next_body += 1;
                }
                _ => return Err(VerificationInputError::StatementRoleMismatch { owner }),
            }
        }
        if next_body != body_statements.len() {
            return Err(VerificationInputError::StatementRoleMismatch { owner });
        }
        Ok(reason)
    }

    fn validate_statements(
        &self,
        module: &HirModule,
        statements: &[StmtId],
    ) -> Result<(), VerificationInputError> {
        for &owner in statements {
            module
                .resolve_stmt(owner)
                .map_err(|_| VerificationInputError::MissingStatementFact { owner })?;
            self.semantics
                .statement(owner)
                .ok_or(VerificationInputError::MissingStatementFact { owner })?;
        }
        Ok(())
    }

    fn validate_expressions(&self, expressions: &[ExprId]) -> Result<(), VerificationInputError> {
        for &owner in expressions {
            self.validate_expression(owner)?;
        }
        Ok(())
    }

    fn validate_expression(&self, owner: ExprId) -> Result<(), VerificationInputError> {
        self.semantics
            .expression(owner)
            .map(|_| ())
            .ok_or(VerificationInputError::MissingExpressionFact { owner })
    }

    fn finish(mut self) -> Result<VerificationReport, VerificationInputError> {
        proof_dependencies::project(
            self.semantics,
            &self.report.proof_artifacts,
            &mut self.report.proofs,
        )?;
        self.report.call_witnesses = self
            .semantics
            .calls()
            .map(|(_, facts)| ProofCallWitnessProjection::from_facts(facts))
            .collect();
        self.report.project_trusted_proof_policy();
        Ok(self.report)
    }
}

fn item_source(
    module: &HirModule,
    owner: ItemId,
) -> Result<SourceCoordinate, VerificationInputError> {
    source_lookup(
        module,
        HirSourceQuery::Item {
            owner,
            role: HirItemSourceRole::Declaration(HirDeclarationSourceRole::Whole),
        },
        VerificationOwner::Item(owner),
    )
}

fn statement_source(
    module: &HirModule,
    owner: StmtId,
) -> Result<SourceCoordinate, VerificationInputError> {
    source_lookup(
        module,
        HirSourceQuery::Stmt {
            owner,
            role: HirStmtSourceRole::Whole,
        },
        VerificationOwner::Statement(owner),
    )
}

fn source_lookup(
    module: &HirModule,
    query: HirSourceQuery,
    owner: VerificationOwner,
) -> Result<SourceCoordinate, VerificationInputError> {
    let lookup = module.source_site(module.provenance().source_identity(), query)?;
    match lookup.presence() {
        HirSourcePresence::Present(site) => Ok(SourceCoordinate::try_new(
            site.source_identity().clone(),
            site.range(),
        )?),
        HirSourcePresence::AbsentOptional => {
            Err(VerificationInputError::MissingSourceSite { owner })
        }
    }
}

enum PendingReason {
    ByPolicy,
    UnresolvedProof(Option<SourceCoordinate>),
}

const fn pending_obligation_severity(mode: VerificationMode) -> Severity {
    match mode {
        VerificationMode::Dev => Severity::Warning,
        VerificationMode::Test | VerificationMode::Release => Severity::Error,
    }
}

fn source_sort_key(source: Option<&SourceCoordinate>) -> (&str, usize, usize) {
    source.map_or(("", 0, 0), |source| {
        (
            source.source().id().as_str(),
            source.range().start(),
            source.range().end(),
        )
    })
}

impl VerificationReport {
    fn push_obligation(&mut self, obligation: ProofObligation, pending: PendingReason) {
        if obligation.discharge.is_missing() {
            let (id, severity, site) = match pending {
                PendingReason::ByPolicy => (
                    format!("verify.pending.{}", obligation.id),
                    pending_obligation_severity(self.policy.mode),
                    None,
                ),
                PendingReason::UnresolvedProof(site) => {
                    ("verify.proof.unresolved".to_owned(), Severity::Error, site)
                }
            };
            self.diagnostics.push(VerificationDiagnostic {
                id,
                severity,
                message: obligation.message.clone(),
                source: site.or_else(|| obligation.source.clone()),
                obligation: Some(obligation.id.clone()),
                pending_owner: Some(PendingObligationRow(self.obligations.len())),
                related_ids: obligation.subject.iter().cloned().collect(),
                actions: obligation.actions(),
            });
        }
        self.obligations.push(obligation);
    }

    /// Applies another policy to pending declarations, audits and trusted proof metadata.
    /// Proof and solver outcomes stay attached to the observed report.
    pub fn with_pending_policy(&self, policy: VerificationPolicy) -> Cow<'_, Self> {
        if self.policy == policy {
            return Cow::Borrowed(self);
        }
        let mut report = self.clone();
        report.policy = policy;
        for diagnostic in &mut report.diagnostics {
            if let Some(obligation) = diagnostic.obligation.as_deref()
                && diagnostic.id.strip_prefix("verify.pending.") == Some(obligation)
            {
                diagnostic.severity = pending_obligation_severity(policy.mode);
            }
        }
        report.project_trusted_proof_policy();
        Cow::Owned(report)
    }

    fn project_trusted_proof_policy(&mut self) {
        const DISALLOWED: &str = "verify.proof.trust_disallowed";

        self.diagnostics
            .retain(|diagnostic| diagnostic.id != DISALLOWED);
        if !self.policy.allow_trusted_proofs {
            self.diagnostics
                .extend(self.proofs.iter().filter_map(|proof| {
                    let ProofTrustSummary::Trusted { source, .. } = &proof.trust else {
                        return None;
                    };
                    Some(VerificationDiagnostic {
                        id: DISALLOWED.to_owned(),
                        severity: Severity::Error,
                        message: format!(
                            "policy disallows the trust declaration on proof `{}`",
                            proof.id
                        ),
                        source: Some(source.clone()),
                        obligation: None,
                        pending_owner: None,
                        related_ids: vec![proof.id.clone()],
                        actions: Vec::new(),
                    })
                }));
        }
        self.diagnostics.sort_by(|left, right| {
            source_sort_key(left.source.as_ref())
                .cmp(&source_sort_key(right.source.as_ref()))
                .then_with(|| left.id.cmp(&right.id))
                .then_with(|| left.message.cmp(&right.message))
        });
    }

    /// Returns final-HIR-identity-ordered bounded Call evidence for this generation.
    pub fn call_witnesses(&self) -> &[ProofCallWitnessProjection] {
        &self.call_witnesses
    }

    /// Returns bounded Proof evidence for one exact final-HIR Call identity.
    pub fn call_witness(&self, expression: ExprId) -> Option<&ProofCallWitnessProjection> {
        self.call_witnesses
            .iter()
            .find(|projection| projection.expression() == expression)
    }

    pub fn trusted_proofs(&self) -> impl Iterator<Item = &ProofSummary> {
        self.proofs.iter().filter(|proof| {
            matches!(proof.trust, ProofTrustSummary::Trusted { .. })
                || !proof.trusted_dependencies.is_empty()
        })
    }

    pub fn source_diagnostics(&self, document: &SourceDocument) -> Vec<SourceDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic
                    .source
                    .as_ref()
                    .is_none_or(|source| source.resolve(document).is_ok())
            })
            .map(|diagnostic| diagnostic.source_diagnostic(document))
            .collect()
    }

    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }

    pub fn has_missing_unsafe_audit_metadata(&self) -> bool {
        self.obligations.iter().any(|obligation| {
            obligation.kind == ProofObligationKind::UnsafeLifetimeAudit
                && obligation.discharge.is_missing()
        })
    }

    pub fn has_blocking_runtime_safety_gaps(&self) -> bool {
        self.has_errors() || self.has_missing_unsafe_audit_metadata()
    }

    pub fn has_solver_failures(&self) -> bool {
        self.solver_checks.iter().any(SolverCheck::is_failure)
    }

    pub fn unsafe_audit_count(&self) -> usize {
        self.unsafe_audits.len()
    }

    /// Dispatch each encoded obligation to the selected adapter, in report order.
    /// The identifier is for tracing only. Bind the answer directly to the
    /// originating row, never by a second lookup of a presentation string.
    /// A pending lifetime relation with no encoding stays unknown without an
    /// adapter call. Emit-only verification does not create solver checks.
    pub fn solve_with(
        &mut self,
        mut solve: impl FnMut(&str, &SmtProblem) -> Result<SmtCheck, SmtError>,
    ) {
        let backend = self.policy.backend;
        if backend == BackendKind::Emit {
            return;
        }
        for index in 0..self.obligations.len() {
            let item = &self.obligations[index];
            let (outcome, model, raw_output, error) = match &item.smt {
                Some(problem) => match solve(&item.id, problem) {
                    Ok(answer) => (Some(answer.outcome), answer.model, answer.raw_output, None),
                    Err(error) => (None, BTreeMap::new(), None, Some(error.to_string())),
                },
                None if item.kind == ProofObligationKind::LifetimePromotion
                    && item.statement.is_none()
                    && item.discharge.is_missing() =>
                {
                    (
                        Some(SmtOutcome::Unknown),
                        BTreeMap::new(),
                        None,
                        Some("the checked lifetime relation has no SMT encoding".to_owned()),
                    )
                }
                None => continue,
            };
            self.push_solver_check(
                index,
                SolverCheck {
                    obligation: item.id.clone(),
                    backend,
                    outcome,
                    model,
                    raw_output,
                    error,
                    required: self.requires_solver_discharge(item),
                },
            );
        }
        // Diagnostic sorting, source refinement and wording must not affect
        // discharge. Remove pending diagnostics in one pass after all answers.
        self.diagnostics.retain(|diagnostic| {
            !diagnostic.pending_owner.is_some_and(|owner| {
                self.obligations.get(owner.0).is_some_and(|obligation| {
                    matches!(obligation.discharge, ProofDischarge::Solver { .. })
                })
            })
        });
    }

    fn requires_solver_discharge(&self, item: &ProofObligation) -> bool {
        matches!(
            self.policy.mode,
            VerificationMode::Test | VerificationMode::Release
        ) && item.discharge.is_missing()
    }

    fn push_solver_check(&mut self, index: usize, check: SolverCheck) {
        let item = &mut self.obligations[index];
        if check.proves_claim() && item.discharge.is_missing() {
            item.discharge = ProofDischarge::Solver {
                backend: check.backend,
            };
            if item.kind == ProofObligationKind::ProofBody
                && let Some(artifact) = &item.proof_artifact
                && let Some((_, proof)) = self
                    .proof_artifacts
                    .iter()
                    .zip(&mut self.proofs)
                    .find(|(candidate, _)| *candidate == artifact)
                && matches!(proof.trust, ProofTrustSummary::Pending)
            {
                proof.trust = ProofTrustSummary::Verified;
            }
        }
        if check.is_failure() {
            self.diagnostics.push(VerificationDiagnostic {
                id: format!("diagnostic.solver.{}", self.solver_checks.len() + 1),
                severity: Severity::Error,
                message: check.failure_message(),
                source: item.source.clone(),
                obligation: Some(check.obligation.clone()),
                pending_owner: None,
                related_ids: vec![check.obligation.clone()],
                actions: vec![ToolAction::show_obligation()],
            });
        }
        self.solver_checks.push(check);
    }
}

impl SolverCheck {
    pub fn is_failure(&self) -> bool {
        self.required && !self.proves_claim()
    }

    pub fn proves_claim(&self) -> bool {
        self.outcome.is_some_and(SmtOutcome::proves_claim)
    }

    fn failure_message(&self) -> String {
        if let Some(error) = &self.error {
            return format!(
                "required solver check `{}` failed on {}: {error}",
                self.obligation,
                self.backend.label()
            );
        }
        format!(
            "required solver check `{}` on {} returned {}",
            self.obligation,
            self.backend.label(),
            self.outcome.unwrap_or(SmtOutcome::Unknown).as_str()
        )
    }
}

#[cfg(test)]
mod trusted_proof_policy_tests {
    use super::*;

    #[test]
    fn reprojecting_trusted_proof_policy_preserves_the_declaration() {
        let document = SourceDocument::try_new(
            arcweft_source::SourceDocumentId::try_new("memory:proof-policy").unwrap(),
            arcweft_source::SourceName::Memory,
            "#[verify.trusted(reason = \"signed\")]",
        )
        .unwrap();
        let source = SourceCoordinate::try_new(
            document.identity().clone(),
            arcweft_source::SourceRange::new(0, document.text().len()),
        )
        .unwrap();
        let report = VerificationReport {
            proofs: vec![ProofSummary {
                id: "manifest".to_owned(),
                source: source.clone(),
                trust: ProofTrustSummary::Trusted {
                    reason: "signed".to_owned(),
                    source: source.clone(),
                },
                trusted_dependencies: Vec::new(),
            }],
            ..VerificationReport::default()
        };
        assert_eq!(report.trusted_proofs().count(), 1);
        let denied_policy = VerificationPolicy {
            allow_trusted_proofs: false,
            ..report.policy
        };
        let denied = report.with_pending_policy(denied_policy);
        let [diagnostic] = denied.diagnostics.as_slice() else {
            panic!("expected one policy diagnostic");
        };
        assert_eq!(diagnostic.id, "verify.proof.trust_disallowed");
        assert_eq!(diagnostic.source.as_ref(), Some(&source));
        assert!(denied.has_errors());
        assert_eq!(denied.proofs, report.proofs);
        assert_eq!(denied.with_pending_policy(report.policy).as_ref(), &report);
    }
}
