//! Stable structural coordinates shared by semantic-analysis authorities.
//!
//! This module owns the coordinate algebra and its canonical byte grammar.
//! HIR arena identities, spans, source spelling, callable facts, and final-
//! analysis state are deliberately outside this lower-level authority.

use crate::record_field::CheckedRecordFieldSemanticId;
use arcweft_core::pattern::{CanonicalMatchSource, MatchSourceSink, MatchSourceWriter};
use arcweft_lang_hir::{
    body_edges::{HirBodyChildRole, HirBodyKind},
    dialogue_application::HirDialogueMarkOrdinal,
    expr::{
        HirExpressionOwnedBodyRole, HirLinePlanStatementRole, HirNestedExpressionPath,
        HirNestedExpressionPathSegment,
    },
    identity::{ExprId, LocalId, PatternId, StmtId},
    pattern::HirPatternChildRole,
    project::{
        HirControlTransferKind, HirDeclarationBodyRootRole, HirDeclarationContractRootRole,
        HirDeclarationItemRootRole, HirDeclarationParameterRootRole, HirFlowContractRootFamily,
        HirItemAttributeOwner, HirItemEvaluationEntryRole, HirItemRecoveryRootOwner,
        HirLayerExpressionRootField, HirLoopTargetFamily, HirSemanticBodyOwner,
        HirSemanticBodyOwnerRole, HirStyleRootPathSegment,
    },
    stmt::{HirStatementBodyRole, HirStatementChildRole},
};
use thiserror::Error;
mod catalog;

pub use catalog::AcceptedSemanticRootCatalogError;
pub(crate) use catalog::{
    AcceptedSemanticRootCatalog, CheckedExpressionEdgeAuthority, SemanticCoordinateIndex,
    SemanticCoordinateIndexError,
};

const CHECKED_DECLARATION_BODY_STEP_TAG: u8 = 8;
const CHECKED_EXPRESSION_OWNED_STEP_TAG: u8 = 9;
const CHECKED_DECLARATION_CONTRACT_STEP_TAG: u8 = 10;
const CHECKED_DECLARATION_ITEM_STEP_TAG: u8 = 11;
const CHECKED_DECLARATION_MEMBER_STEP_TAG: u8 = 12;
const CHECKED_DECLARATION_RESULT_STEP_TAG: u8 = 13;
const CHECKED_ATTACHED_CONTENT_BINDING_STEP_TAG: u8 = 14;
const CHECKED_ATTACHED_CONTENT_DEFAULT_STEP_TAG: u8 = 15;
const CHECKED_ITEM_PARAMETER_STEP_TAG: u8 = 16;
const CHECKED_BODY_COORDINATE_SUFFIX_TAG: u8 = 0;
#[allow(dead_code)]
const CHECKED_OUTPUT_TARGET_COORDINATE_SUFFIX_TAG: u8 = 1;
#[allow(dead_code)]
const CHECKED_OUTPUT_TARGET_DIALOGUE_LINE_PLAN_FAMILY_TAG: u8 = 0;
#[allow(
    dead_code,
    reason = "consumed by the version-one statement transcript cut"
)]
const CHECKED_DIALOGUE_MARK_COORDINATE_SUFFIX_TAG: u8 = 2;
#[allow(
    dead_code,
    reason = "consumed by the version-one statement transcript cut"
)]
const CHECKED_DIALOGUE_CONTENT_MARK_FAMILY_TAG: u8 = 0;
const CHECKED_CONTENT_FRAGMENT_COORDINATE_DOMAIN: &[u8] =
    b"arcweft.lang.checked-content-fragment-coordinate.v1\0";

/// Stable semantic identity of one accepted declaration root.
///
/// The bytes are minted by the sealed accepted-root catalog. HIR arena
/// identifiers, source spans, and retained display names are excluded.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AcceptedDeclarationSemanticId([u8; 32]);

impl AcceptedDeclarationSemanticId {
    const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn from_declaration(declaration: &arcweft_lang_hir::symbol::CallableDeclarationKey) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"arcweft.lang.accepted-declaration-semantic.v1\0");
        hasher.update(declaration.semantic_digest().as_bytes());
        Self::from_bytes(*hasher.finalize().as_bytes())
    }

    /// Validates the declaration relation without issuing another accepted ID.
    /// Generation/source evidence is authenticated by the issuing catalog;
    /// this comparison preserves the source-independent semantic relation.
    pub fn matches_declaration(
        self,
        declaration: &arcweft_lang_hir::symbol::CallableDeclarationKey,
    ) -> bool {
        self == Self::from_declaration(declaration)
    }
}

/// Stable semantic identity of one accepted non-callable item root.
///
/// Item IDs, names, spans, and source content are deliberately absent.  The
/// catalog is the only authority allowed to mint this value.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AcceptedItemSemanticId([u8; 32]);

impl AcceptedItemSemanticId {
    const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Accepted semantic root carried by every checked coordinate.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AcceptedSemanticRoot {
    Declaration(AcceptedDeclarationSemanticId),
    Item(AcceptedItemSemanticId),
}

impl AcceptedSemanticRoot {
    pub const fn as_bytes(&self) -> &[u8; 32] {
        match self {
            Self::Declaration(id) => id.as_bytes(),
            Self::Item(id) => id.as_bytes(),
        }
    }

    pub const fn tag(self) -> u8 {
        match self {
            Self::Declaration(_) => 0x00,
            Self::Item(_) => 0x01,
        }
    }

    fn write_canonical<W: MatchSourceSink>(&self, output: &mut MatchSourceWriter<W>) {
        output.push(self.tag());
        output.extend_from_slice(self.as_bytes());
    }
}

/// A nonempty semantic path through a nested Choice/dialogue/line-plan owner.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CheckedNestedPathV1(Box<[CheckedNestedPathSegmentV1]>);

impl CheckedNestedPathV1 {
    /// Constructs a checked path. Empty paths cannot identify a nested owner.
    pub fn try_from_segments(
        segments: Box<[CheckedNestedPathSegmentV1]>,
    ) -> Result<Self, CheckedNestedPathError> {
        (!segments.is_empty())
            .then_some(Self(segments))
            .ok_or(CheckedNestedPathError::Empty)
    }

    pub fn segments(&self) -> &[CheckedNestedPathSegmentV1] {
        &self.0
    }

    fn write_transcript<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        write_len(output, self.0.len())?;
        for segment in &self.0 {
            if !output.is_active() {
                break;
            }
            segment.write_transcript(output);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckedNestedPathError {
    Empty,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckedNestedPathSegmentV1 {
    ChoiceBodyItem { ordinal: u32 },
    ChoiceIfBranch { ordinal: u32 },
    ChoiceIfElse,
    ChoiceForBody,
    ChoiceMatchArm { ordinal: u32 },
    ChoiceOptionBody,
    ChoiceOptionField { ordinal: u32 },
    ChoiceViewEntry { ordinal: u32 },
    ChoicePlanItem { ordinal: u32 },
    LinePlanItem { ordinal: u32 },
    LinePlanStartGroupItem { ordinal: u32 },
    LinePlanTogetherGroupItem { ordinal: u32 },
}

impl CheckedNestedPathSegmentV1 {
    pub const fn semantic_tag(&self) -> u8 {
        match self {
            Self::ChoiceBodyItem { .. } => 0,
            Self::ChoiceIfBranch { .. } => 1,
            Self::ChoiceIfElse => 2,
            Self::ChoiceForBody => 3,
            Self::ChoiceMatchArm { .. } => 4,
            Self::ChoiceOptionBody => 5,
            Self::ChoiceOptionField { .. } => 6,
            Self::ChoiceViewEntry { .. } => 7,
            Self::ChoicePlanItem { .. } => 8,
            Self::LinePlanItem { .. } => 9,
            Self::LinePlanStartGroupItem { .. } => 10,
            Self::LinePlanTogetherGroupItem { .. } => 11,
        }
    }

    fn write_transcript<W: MatchSourceSink>(&self, output: &mut MatchSourceWriter<W>) {
        output.push(self.semantic_tag());
        match self {
            Self::ChoiceBodyItem { ordinal }
            | Self::ChoiceIfBranch { ordinal }
            | Self::ChoiceMatchArm { ordinal }
            | Self::ChoiceOptionField { ordinal }
            | Self::ChoiceViewEntry { ordinal }
            | Self::ChoicePlanItem { ordinal }
            | Self::LinePlanItem { ordinal }
            | Self::LinePlanStartGroupItem { ordinal }
            | Self::LinePlanTogetherGroupItem { ordinal } => {
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            Self::ChoiceIfElse | Self::ChoiceForBody | Self::ChoiceOptionBody => {}
        }
    }
}

/// Semantic role attached to one checked expression child.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum CheckedExpressionChildRole {
    Element {
        ordinal: u32,
    },
    RepeatedValue,
    RepeatLength,
    Callee,
    ContentCallee,
    Argument {
        ordinal: u32,
    },
    ContentNominalDiscriminator {
        ordinal: u32,
    },
    Target,
    Index,
    PipeLeft,
    PipeRight,
    Operand,
    RangeStart,
    RangeEnd,
    RecordField {
        source_ordinal: u32,
        accepted_field: CheckedRecordFieldSemanticId,
    },
    BinaryLeft,
    BinaryRight,
    ClosureBody,
    ViewHeader,
    ViewBody,
    BlockTail,
    LoopTail,
    Condition,
    ThenBranch,
    ElseBranch,
    Scrutinee,
    Guard {
        arm: u32,
    },
    ArmValue {
        arm: u32,
    },
    IfLetGuard,
    DialogueTarget,
    DialogueCoordinate {
        ordinal: u32,
    },
    DialogueInterpolation {
        ordinal: u32,
    },
    AttachedContentApplication {
        ordinal: u32,
    },
    DialoguePointActionPayload {
        ordinal: u32,
    },
    PostfixIndexCandidate,
    PostfixDialogueCandidate,
    ForInput,
    ChoiceIfCondition {
        path: CheckedNestedPathV1,
        branch: u32,
    },
    ChoiceForSource {
        path: CheckedNestedPathV1,
    },
    ChoiceMatchScrutinee {
        path: CheckedNestedPathV1,
    },
    ChoiceMatchGuard {
        path: CheckedNestedPathV1,
        arm: u32,
    },
    ChoiceOptionId {
        path: CheckedNestedPathV1,
    },
    ChoiceOptionForSource {
        path: CheckedNestedPathV1,
    },
    ChoiceCompactLabel {
        path: CheckedNestedPathV1,
    },
    ChoiceCompactCondition {
        path: CheckedNestedPathV1,
    },
    ChoiceCompactOut {
        path: CheckedNestedPathV1,
    },
    ChoiceOptionLabel {
        path: CheckedNestedPathV1,
        field: u32,
    },
    ChoiceOptionFieldId {
        path: CheckedNestedPathV1,
        field: u32,
    },
    ChoiceOptionValue {
        path: CheckedNestedPathV1,
        field: u32,
    },
    ChoiceOptionVisible {
        path: CheckedNestedPathV1,
        field: u32,
    },
    ChoiceOptionEnabled {
        path: CheckedNestedPathV1,
        field: u32,
    },
    ChoiceOptionOrder {
        path: CheckedNestedPathV1,
        field: u32,
    },
    ChoiceOptionHotkey {
        path: CheckedNestedPathV1,
        field: u32,
    },
    ChoiceOptionViewKey {
        path: CheckedNestedPathV1,
        field: u32,
        entry: u32,
    },
    ChoiceOptionViewValue {
        path: CheckedNestedPathV1,
        field: u32,
        entry: u32,
    },
    ChoicePlanAssignment {
        item: u32,
    },
    ChoicePlanTimeout {
        item: u32,
    },
    ChoicePlanCancelSignal {
        item: u32,
    },
    ChoicePlanCancelTimeout {
        item: u32,
    },
    ChoicePlanCancelExpr {
        item: u32,
    },
}

impl CheckedExpressionChildRole {
    pub(crate) const fn semantic_tag(&self) -> u16 {
        match self {
            Self::Element { .. } => 0x1000,
            Self::RepeatedValue => 0x1001,
            Self::RepeatLength => 0x1002,
            Self::Callee => 0x1003,
            Self::ContentCallee => 0x103E,
            Self::Argument { .. } => 0x1004,
            Self::ContentNominalDiscriminator { .. } => 0x103F,
            Self::Target => 0x1005,
            Self::Index => 0x1006,
            Self::PipeLeft => 0x1007,
            Self::PipeRight => 0x1008,
            Self::Operand => 0x1009,
            Self::RangeStart => 0x100A,
            Self::RangeEnd => 0x100B,
            Self::RecordField { .. } => 0x100C,
            Self::BinaryLeft => 0x100D,
            Self::BinaryRight => 0x100E,
            Self::ClosureBody => 0x100F,
            Self::ViewHeader => 0x1040,
            Self::ViewBody => 0x1041,
            Self::BlockTail => 0x1010,
            Self::LoopTail => 0x1011,
            Self::Condition => 0x1012,
            Self::ThenBranch => 0x1013,
            Self::ElseBranch => 0x1014,
            Self::Scrutinee => 0x1015,
            Self::Guard { .. } => 0x1016,
            Self::ArmValue { .. } => 0x1017,
            Self::IfLetGuard => 0x1018,
            Self::DialogueTarget => 0x1019,
            Self::DialogueCoordinate { .. } => 0x101A,
            Self::DialogueInterpolation { .. } => 0x101B,
            Self::DialoguePointActionPayload { .. } => 0x101C,
            Self::AttachedContentApplication { .. } => 0x101D,
            Self::PostfixIndexCandidate => 0x1024,
            Self::PostfixDialogueCandidate => 0x1025,
            Self::ForInput => 0x1026,
            Self::ChoiceIfCondition { .. } => 0x1027,
            Self::ChoiceForSource { .. } => 0x1028,
            Self::ChoiceMatchScrutinee { .. } => 0x1029,
            Self::ChoiceMatchGuard { .. } => 0x102A,
            Self::ChoiceOptionId { .. } => 0x102B,
            Self::ChoiceOptionForSource { .. } => 0x102C,
            Self::ChoiceCompactLabel { .. } => 0x102D,
            Self::ChoiceCompactCondition { .. } => 0x102E,
            Self::ChoiceCompactOut { .. } => 0x102F,
            Self::ChoiceOptionLabel { .. } => 0x1030,
            Self::ChoiceOptionFieldId { .. } => 0x1031,
            Self::ChoiceOptionValue { .. } => 0x1032,
            Self::ChoiceOptionVisible { .. } => 0x1033,
            Self::ChoiceOptionEnabled { .. } => 0x1034,
            Self::ChoiceOptionOrder { .. } => 0x1035,
            Self::ChoiceOptionHotkey { .. } => 0x1036,
            Self::ChoiceOptionViewKey { .. } => 0x1037,
            Self::ChoiceOptionViewValue { .. } => 0x1038,
            Self::ChoicePlanAssignment { .. } => 0x1039,
            Self::ChoicePlanTimeout { .. } => 0x103A,
            Self::ChoicePlanCancelSignal { .. } => 0x103B,
            Self::ChoicePlanCancelTimeout { .. } => 0x103C,
            Self::ChoicePlanCancelExpr { .. } => 0x103D,
        }
    }

    pub(crate) fn write_transcript<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        output.extend_from_slice(&self.semantic_tag().to_le_bytes());
        match self {
            Self::Element { ordinal }
            | Self::Argument { ordinal }
            | Self::DialogueCoordinate { ordinal }
            | Self::DialogueInterpolation { ordinal }
            | Self::AttachedContentApplication { ordinal }
            | Self::DialoguePointActionPayload { ordinal }
            | Self::ChoicePlanAssignment { item: ordinal }
            | Self::ChoicePlanTimeout { item: ordinal }
            | Self::ChoicePlanCancelSignal { item: ordinal }
            | Self::ChoicePlanCancelTimeout { item: ordinal }
            | Self::ChoicePlanCancelExpr { item: ordinal } => {
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            Self::RecordField {
                source_ordinal,
                accepted_field,
            } => {
                output.extend_from_slice(&source_ordinal.to_le_bytes());
                output.extend_from_slice(accepted_field.as_bytes());
            }
            Self::Guard { arm } | Self::ArmValue { arm } => {
                output.extend_from_slice(&arm.to_le_bytes());
            }
            Self::ChoiceIfCondition { path, branch } => {
                output.extend_from_slice(&branch.to_le_bytes());
                path.write_transcript(output)?;
            }
            Self::ChoiceMatchGuard { path, arm } => {
                output.extend_from_slice(&arm.to_le_bytes());
                path.write_transcript(output)?;
            }
            Self::ChoiceForSource { path }
            | Self::ChoiceMatchScrutinee { path }
            | Self::ChoiceOptionId { path }
            | Self::ChoiceOptionForSource { path }
            | Self::ChoiceCompactLabel { path }
            | Self::ChoiceCompactCondition { path }
            | Self::ChoiceCompactOut { path } => path.write_transcript(output)?,
            Self::ChoiceOptionLabel { path, field }
            | Self::ChoiceOptionFieldId { path, field }
            | Self::ChoiceOptionValue { path, field }
            | Self::ChoiceOptionVisible { path, field }
            | Self::ChoiceOptionEnabled { path, field }
            | Self::ChoiceOptionOrder { path, field }
            | Self::ChoiceOptionHotkey { path, field } => {
                path.write_transcript(output)?;
                output.extend_from_slice(&field.to_le_bytes());
            }
            Self::ChoiceOptionViewKey { path, field, entry }
            | Self::ChoiceOptionViewValue { path, field, entry } => {
                path.write_transcript(output)?;
                output.extend_from_slice(&field.to_le_bytes());
                output.extend_from_slice(&entry.to_le_bytes());
            }
            Self::RepeatedValue
            | Self::RepeatLength
            | Self::Callee
            | Self::ContentCallee
            | Self::Target
            | Self::Index
            | Self::PipeLeft
            | Self::PipeRight
            | Self::Operand
            | Self::RangeStart
            | Self::RangeEnd
            | Self::BinaryLeft
            | Self::BinaryRight
            | Self::ClosureBody
            | Self::ViewHeader
            | Self::ViewBody
            | Self::BlockTail
            | Self::LoopTail
            | Self::Condition
            | Self::ThenBranch
            | Self::ElseBranch
            | Self::Scrutinee
            | Self::IfLetGuard
            | Self::DialogueTarget
            | Self::PostfixIndexCandidate
            | Self::PostfixDialogueCandidate
            | Self::ForInput => {}
            Self::ContentNominalDiscriminator { ordinal } => {
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
        }
        Ok(())
    }

    pub(crate) fn transcript_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut bytes = MatchSourceWriter::new(Vec::new());
        self.write_transcript(&mut bytes)?;
        bytes.finish(Ok(()))
    }
}

/// One structural step in a declaration-rooted checked semantic path.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum CheckedSemanticPathStep {
    DeclarationBody(HirDeclarationBodyRootRole),
    DeclarationContract(HirDeclarationContractRootRole),
    DeclarationItem(HirDeclarationItemRootRole),
    ItemParameter(HirDeclarationParameterRootRole),
    ExpressionOwned(HirExpressionOwnedBodyRole),
    Body(HirBodyChildRole),
    Statement(HirStatementChildRole),
    StatementBody(HirStatementBodyRole),
    Expression(CheckedExpressionChildRole),
    MatchPattern { arm: u32 },
    Pattern(HirPatternChildRole),
    ParameterPattern { group: u32, parameter: u32 },
    ParameterDefault { group: u32, parameter: u32 },
    AttachedContentBinding,
    AttachedContentDefault,
    DeclarationMember { member: u32 },
    DeclarationResult,
}

/// Stable accepted-rooted path for a checked semantic owner.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CheckedSemanticPath {
    root: AcceptedSemanticRoot,
    steps: Box<[CheckedSemanticPathStep]>,
}

/// An accepted input occurrence. Field shorthand and capture creation have
/// roles of their own and never masquerade as expression paths.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CheckedLocalInputCoordinate {
    owner: CheckedSemanticPath,
    role: CheckedLocalInputRole,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum CheckedLocalInputRole {
    Expression,
    Place,
    RecordField {
        source_ordinal: u32,
        accepted_field: CheckedRecordFieldSemanticId,
    },
    Capture(StableCheckedBindingCoordinate),
    StatementCapture(StableCheckedBindingCoordinate),
}

impl CheckedLocalInputCoordinate {
    pub const fn owner(&self) -> &CheckedSemanticPath {
        &self.owner
    }

    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut output = MatchSourceWriter::new(Vec::new());
        let encoded = self.write_canonical_to(&mut output);
        output.finish(encoded)
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.owner.write_canonical_to(output)?;
        match &self.role {
            CheckedLocalInputRole::Expression => output.push(0),
            CheckedLocalInputRole::Place => output.push(4),
            CheckedLocalInputRole::RecordField {
                source_ordinal,
                accepted_field,
            } => {
                output.push(1);
                output.extend_from_slice(&source_ordinal.to_le_bytes());
                output.extend_from_slice(accepted_field.as_bytes());
            }
            CheckedLocalInputRole::Capture(origin)
            | CheckedLocalInputRole::StatementCapture(origin) => {
                output.push(if matches!(self.role, CheckedLocalInputRole::Capture(_)) {
                    2
                } else {
                    3
                });
                origin.write_canonical_to(output)?;
            }
        }
        Ok(())
    }
}

impl CheckedSemanticPath {
    /// Identifies one retained View construction site in its accepted semantic body.
    pub fn retained_view_evaluation_site(
        &self,
    ) -> Result<arcweft_view::ViewEvaluationSiteId, CheckedViewEvaluationSiteError> {
        let bytes = self
            .canonical_bytes()
            .map_err(|source| CheckedViewEvaluationSiteError { source })?;
        let mut hash = blake3::Hasher::new();
        hash.update(b"arcweft.lang.retained-view-evaluation-site.v1\0");
        hash.update(&bytes);
        Ok(arcweft_view::ViewEvaluationSiteId::from_bytes(
            *hash.finalize().as_bytes(),
        ))
    }

    /// Stable generated-function owner anchored in this accepted structural path.
    /// This identity excludes body contents and closed instance types.
    pub fn runtime_function_definition(
        &self,
    ) -> Result<
        arcweft_core::plan::RuntimeFunctionDefinitionIdentity,
        CheckedFunctionDefinitionOriginError,
    > {
        let bytes = self
            .canonical_bytes()
            .map_err(|source| CheckedFunctionDefinitionOriginError { source })?;
        let mut hash = blake3::Hasher::new();
        hash.update(b"arcweft.lang.generated-function-owner.v1\0");
        hash.update(&bytes);
        Ok(
            arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                *hash.finalize().as_bytes(),
            ),
        )
    }

    pub(crate) fn new(
        root: AcceptedSemanticRoot,
        steps: impl Into<Box<[CheckedSemanticPathStep]>>,
    ) -> Self {
        Self {
            root,
            steps: steps.into(),
        }
    }

    pub const fn root(&self) -> AcceptedSemanticRoot {
        self.root
    }

    /// A predicate's accepted value survives a choice suspension. Its
    /// evaluation may already need the expression's source local for a call.
    pub fn is_choice_predicate(&self) -> bool {
        use CheckedExpressionChildRole as Child;
        matches!(
            self.steps.last(),
            Some(CheckedSemanticPathStep::Expression(
                Child::ChoiceIfCondition { .. }
                    | Child::ChoiceCompactCondition { .. }
                    | Child::ChoiceOptionEnabled { .. }
                    | Child::ChoiceOptionVisible { .. }
            ))
        )
    }

    /// A rejected branch is active only when the parent test was actually visited.
    pub fn is_choice_branch_test(&self) -> bool {
        matches!(
            self.steps.last(),
            Some(CheckedSemanticPathStep::Expression(
                CheckedExpressionChildRole::ChoiceIfCondition { .. }
            ))
        )
    }

    pub(crate) fn steps(&self) -> &[CheckedSemanticPathStep] {
        &self.steps
    }

    pub(crate) fn is_at_or_below(&self, ancestor: &Self) -> bool {
        self.root == ancestor.root && self.steps.starts_with(&ancestor.steps)
    }

    /// Verifies that this accepted pattern path is rooted at the exact Match
    /// arm coordinate used by coverage.  The coverage arm coordinate and the
    /// accepted owner path are two projections of the same HIR fact; this
    /// predicate is the reconciliation boundary between them.
    pub(crate) fn is_match_pattern_under(
        &self,
        match_owner: &CheckedSemanticPath,
        arm: u32,
    ) -> bool {
        if self.root != match_owner.root || !self.steps.starts_with(&match_owner.steps) {
            return false;
        }
        matches!(
            self.steps.get(match_owner.steps.len()),
            Some(CheckedSemanticPathStep::MatchPattern { arm: accepted }
                | CheckedSemanticPathStep::Statement(HirStatementChildRole::MatchPattern { arm: accepted })) if *accepted == arm
        )
    }

    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut output = MatchSourceWriter::new(Vec::new());
        let encoded = self.write_canonical_to(&mut output);
        output.finish(encoded)
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.root.write_canonical(output);
        write_len(output, self.steps.len())?;
        for step in &self.steps {
            if !output.is_active() {
                break;
            }
            write_checked_path_step(output, step)?;
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
#[error("checked function definition coordinate encoding failed: {source}")]
pub struct CheckedFunctionDefinitionOriginError {
    #[source]
    source: SemanticCoordinateEncodingError,
}

#[derive(Debug, Error)]
#[error("checked View evaluation site encoding failed: {source}")]
pub struct CheckedViewEvaluationSiteError {
    #[source]
    source: SemanticCoordinateEncodingError,
}

/// Opaque accepted-rooted coordinate carried by compiler-local semantic
/// construction failures. It deliberately exposes neither HIR arena owners
/// nor a serialization contract.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct StableSemanticCoordinate {
    owner: CheckedSemanticPath,
    arm: Option<u32>,
    pattern: Option<StablePatternCoordinate>,
}

impl StableSemanticCoordinate {
    pub(crate) const fn new(path: CheckedSemanticPath) -> Self {
        Self {
            owner: path,
            arm: None,
            pattern: None,
        }
    }

    pub(crate) fn pattern(
        path: CheckedSemanticPath,
        arm: u32,
        pattern: StablePatternCoordinate,
    ) -> Self {
        Self {
            owner: path,
            arm: Some(arm),
            pattern: Some(pattern),
        }
    }
}

impl From<CheckedSemanticPath> for StableSemanticCoordinate {
    fn from(path: CheckedSemanticPath) -> Self {
        Self::new(path)
    }
}

/// Move-only evidence that one generation-local expression owner resolves to
/// one accepted stable semantic coordinate.
///
/// Only [`SemanticCoordinateIndex`] can mint this pair. Checked semantic
/// carriers consume it instead of accepting an independently selected HIR
/// owner and stable coordinate.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct CheckedExpressionCoordinateEvidence {
    owner: ExprId,
    coordinate: CheckedSemanticPath,
}

impl CheckedExpressionCoordinateEvidence {
    fn new(owner: ExprId, coordinate: CheckedSemanticPath) -> Self {
        Self { owner, coordinate }
    }

    pub(crate) const fn owner(&self) -> ExprId {
        self.owner
    }

    pub(crate) fn into_coordinate(self) -> CheckedSemanticPath {
        self.coordinate
    }
}

/// Stable accepted-rooted coordinate for one checked HIR pattern owner.
///
/// This is distinct from [`StablePatternCoordinate`], which addresses a
/// pattern relative to one Match arm after checked field identities have been
/// substituted. The owner coordinate names the HIR pattern's unique place in
/// the accepted project topology.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[allow(
    dead_code,
    reason = "the semantic transcript graph consumes this typed owner coordinate before raw pattern IDs are removed"
)]
pub(crate) struct StableCheckedPatternOwnerCoordinate {
    path: CheckedSemanticPath,
}

#[allow(
    dead_code,
    reason = "the semantic transcript graph consumes this typed owner coordinate before raw pattern IDs are removed"
)]
impl StableCheckedPatternOwnerCoordinate {
    fn new(path: CheckedSemanticPath) -> Self {
        Self { path }
    }

    pub(crate) const fn path(&self) -> &CheckedSemanticPath {
        &self.path
    }

    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut output = MatchSourceWriter::new(Vec::new());
        let encoded = self.write_canonical_to(&mut output);
        output.finish(encoded)
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.path.write_canonical_to(output)
    }
}

/// Move-only proof that a generation-local pattern owner was resolved by the
/// sealed accepted-root issuer.
#[derive(Debug, Eq, PartialEq)]
#[allow(
    dead_code,
    reason = "checked pattern transcript publication will consume the owner and coordinate together"
)]
pub(crate) struct CheckedPatternCoordinateEvidence {
    owner: PatternId,
    coordinate: StableCheckedPatternOwnerCoordinate,
}

#[allow(
    dead_code,
    reason = "checked pattern transcript publication will consume the owner and coordinate together"
)]
impl CheckedPatternCoordinateEvidence {
    fn new(owner: PatternId, coordinate: StableCheckedPatternOwnerCoordinate) -> Self {
        Self { owner, coordinate }
    }

    pub(crate) const fn owner(&self) -> PatternId {
        self.owner
    }

    pub(crate) fn into_coordinate(self) -> StableCheckedPatternOwnerCoordinate {
        self.coordinate
    }
}

/// Stable accepted-rooted coordinate for one checked HIR statement owner.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[allow(
    dead_code,
    reason = "the semantic transcript graph consumes this typed coordinate when statement digests publish"
)]
pub struct StableCheckedStatementCoordinate {
    path: CheckedSemanticPath,
}

#[allow(
    dead_code,
    reason = "the semantic transcript graph consumes this typed coordinate when statement digests publish"
)]
impl StableCheckedStatementCoordinate {
    fn new(path: CheckedSemanticPath) -> Self {
        Self { path }
    }

    pub const fn path(&self) -> &CheckedSemanticPath {
        &self.path
    }

    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut output = MatchSourceWriter::new(Vec::new());
        let encoded = self.write_canonical_to(&mut output);
        output.finish(encoded)
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.path.write_canonical_to(output)
    }
}

/// Move-only proof that a generation-local statement owner was resolved by
/// the sealed accepted-root issuer.
#[derive(Debug, Eq, PartialEq)]
#[allow(
    dead_code,
    reason = "checked statement transcript publication will consume the owner and coordinate together"
)]
pub(crate) struct CheckedStatementCoordinateEvidence {
    owner: StmtId,
    coordinate: StableCheckedStatementCoordinate,
}

#[allow(
    dead_code,
    reason = "checked statement transcript publication will consume the owner and coordinate together"
)]
impl CheckedStatementCoordinateEvidence {
    fn new(owner: StmtId, coordinate: StableCheckedStatementCoordinate) -> Self {
        Self { owner, coordinate }
    }

    pub(crate) const fn owner(&self) -> StmtId {
        self.owner
    }

    pub(crate) fn into_coordinate(self) -> StableCheckedStatementCoordinate {
        self.coordinate
    }
}

/// Stable accepted-rooted coordinate for one executable body container.
///
/// Raw expression and statement owners are lookup evidence only. The stable
/// grammar retains the typed body-owner family/role, body kind, and checked
/// accepted path so body containers that legitimately share a path remain
/// distinct.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[allow(
    dead_code,
    reason = "the semantic transcript graph consumes this typed coordinate when body digests publish"
)]
pub struct StableCheckedBodyCoordinate {
    owner: HirSemanticBodyOwnerRole,
    kind: HirBodyKind,
    path: CheckedSemanticPath,
}

#[allow(
    dead_code,
    reason = "the semantic transcript graph consumes this typed coordinate when body digests publish"
)]
impl StableCheckedBodyCoordinate {
    fn new(owner: &HirSemanticBodyOwner, kind: HirBodyKind, path: CheckedSemanticPath) -> Self {
        Self {
            owner: owner.semantic_role(),
            kind,
            path,
        }
    }

    pub const fn path(&self) -> &CheckedSemanticPath {
        &self.path
    }

    pub const fn kind(&self) -> HirBodyKind {
        self.kind
    }

    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut output = MatchSourceWriter::new(Vec::new());
        let encoded = self.write_canonical_to(&mut output);
        output.finish(encoded)
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.path.write_canonical_to(output)?;
        output.push(CHECKED_BODY_COORDINATE_SUFFIX_TAG);
        write_body_owner_role(output, &self.owner)?;
        output.push(match self.kind {
            HirBodyKind::Expression => 0,
            HirBodyKind::Ordinary => 1,
            HirBodyKind::Thread => 2,
        });
        Ok(())
    }
}

/// Stable accepted-rooted coordinate for one checked line-plan output target.
///
/// Output targets use the accepted application path directly and append a
/// distinct coordinate suffix. This keeps an output target disjoint from the
/// body-coordinate grammar even when both coordinates share a path prefix.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[allow(
    dead_code,
    reason = "the control-transfer coordinate is consumed by the subsequent checked statement cut"
)]
pub struct StableCheckedOutputTargetCoordinate {
    application: CheckedSemanticPath,
}

#[allow(
    dead_code,
    reason = "the control-transfer coordinate is consumed by the subsequent checked statement cut"
)]
impl StableCheckedOutputTargetCoordinate {
    fn new(application: CheckedSemanticPath) -> Self {
        Self { application }
    }

    pub const fn application(&self) -> &CheckedSemanticPath {
        &self.application
    }

    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut output = MatchSourceWriter::new(Vec::new());
        let encoded = self.write_canonical_to(&mut output);
        output.finish(encoded)
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.application.write_canonical_to(output)?;
        output.push(CHECKED_OUTPUT_TARGET_COORDINATE_SUFFIX_TAG);
        output.push(CHECKED_OUTPUT_TARGET_DIALOGUE_LINE_PLAN_FAMILY_TAG);
        Ok(())
    }
}

/// Stable accepted-rooted coordinate for one marker in dialogue content.
///
/// Marker names, source locations, HIR tag identities, and runtime IDs are
/// intentionally excluded. The accepted application path plus source-ordered
/// content-local ordinal is the whole identity.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StableCheckedDialogueMarkCoordinate {
    application: CheckedSemanticPath,
    ordinal: HirDialogueMarkOrdinal,
}

impl StableCheckedDialogueMarkCoordinate {
    fn new(application: CheckedSemanticPath, ordinal: HirDialogueMarkOrdinal) -> Self {
        Self {
            application,
            ordinal,
        }
    }

    pub const fn application(&self) -> &CheckedSemanticPath {
        &self.application
    }

    pub const fn ordinal(&self) -> HirDialogueMarkOrdinal {
        self.ordinal
    }

    #[allow(
        dead_code,
        reason = "consumed by the version-one statement transcript cut"
    )]
    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut output = MatchSourceWriter::new(Vec::new());
        let encoded = self.write_canonical_to(&mut output);
        output.finish(encoded)
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.application.write_canonical_to(output)?;
        output.push(CHECKED_DIALOGUE_MARK_COORDINATE_SUFFIX_TAG);
        output.push(CHECKED_DIALOGUE_CONTENT_MARK_FAMILY_TAG);
        output.extend_from_slice(&self.ordinal.get().to_le_bytes());
        Ok(())
    }
}

fn write_body_owner_role<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    owner: &HirSemanticBodyOwnerRole,
) -> Result<(), SemanticCoordinateEncodingError> {
    match owner {
        HirSemanticBodyOwnerRole::Declaration(role) => {
            output.push(0);
            write_declaration_body_role(output, *role);
        }
        HirSemanticBodyOwnerRole::Item(role) => {
            output.push(1);
            write_declaration_item_role(output, role)?;
        }
        HirSemanticBodyOwnerRole::Expression => output.push(2),
        HirSemanticBodyOwnerRole::ExpressionOwned(role) => {
            output.push(3);
            write_expression_owned_role(output, role)?;
        }
        HirSemanticBodyOwnerRole::Statement(role) => {
            output.push(4);
            output.push(statement_body_tag(*role));
            write_statement_body_payload(output, *role);
        }
    }
    Ok(())
}

/// Move-only proof that one generation-local body locator and its stable
/// coordinate were issued together by the sealed accepted-root catalog.
#[derive(Debug, Eq, PartialEq)]
#[allow(
    dead_code,
    reason = "checked body transcript publication consumes this affine evidence"
)]
pub(crate) struct CheckedBodyCoordinateEvidence {
    locator: arcweft_lang_hir::project::HirSemanticBodyLocator,
    coordinate: StableCheckedBodyCoordinate,
}

#[allow(
    dead_code,
    reason = "checked body transcript publication consumes this affine evidence"
)]
impl CheckedBodyCoordinateEvidence {
    fn new(
        locator: arcweft_lang_hir::project::HirSemanticBodyLocator,
        coordinate: StableCheckedBodyCoordinate,
    ) -> Self {
        Self {
            locator,
            coordinate,
        }
    }

    pub(crate) const fn locator(&self) -> &arcweft_lang_hir::project::HirSemanticBodyLocator {
        &self.locator
    }

    pub(crate) fn into_coordinate(self) -> StableCheckedBodyCoordinate {
        self.coordinate
    }
}

/// Checked target selected for one accepted line-plan `out` statement.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[allow(
    dead_code,
    reason = "the control-transfer target is consumed by the subsequent checked statement cut"
)]
pub struct CheckedOutputTarget {
    coordinate: StableCheckedOutputTargetCoordinate,
    application: ExprId,
}

#[allow(
    dead_code,
    reason = "the control-transfer target is consumed by the subsequent checked statement cut"
)]
impl CheckedOutputTarget {
    fn new(coordinate: StableCheckedOutputTargetCoordinate, application: ExprId) -> Self {
        Self {
            coordinate,
            application,
        }
    }

    pub const fn coordinate(&self) -> &StableCheckedOutputTargetCoordinate {
        &self.coordinate
    }

    pub const fn application(&self) -> ExprId {
        self.application
    }
}

/// Checked loop target selected for one accepted `break` or `continue`.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[allow(
    dead_code,
    reason = "the control-transfer target is consumed by the subsequent checked statement cut"
)]
pub struct CheckedLoopControlTarget {
    family: HirLoopTargetFamily,
    body: StableCheckedBodyCoordinate,
}

#[allow(
    dead_code,
    reason = "the control-transfer target is consumed by the subsequent checked statement cut"
)]
impl CheckedLoopControlTarget {
    fn new(family: HirLoopTargetFamily, body: StableCheckedBodyCoordinate) -> Self {
        Self { family, body }
    }

    pub const fn family(&self) -> HirLoopTargetFamily {
        self.family
    }

    pub const fn body(&self) -> &StableCheckedBodyCoordinate {
        &self.body
    }
}

/// Closed checked target vocabulary for the HIR control-transfer authority.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[allow(
    dead_code,
    reason = "the control-transfer target is consumed by the subsequent checked statement cut"
)]
pub enum CheckedControlTransferTarget {
    Return(crate::final_analysis::CheckedCallableBoundary),
    Output(CheckedOutputTarget),
    Loop(CheckedLoopControlTarget),
}

#[allow(
    dead_code,
    reason = "the control-transfer target is consumed by the subsequent checked statement cut"
)]
impl CheckedControlTransferTarget {
    pub const fn output(&self) -> Option<&CheckedOutputTarget> {
        match self {
            Self::Output(target) => Some(target),
            Self::Return(_) | Self::Loop(_) => None,
        }
    }

    pub const fn loop_target(&self) -> Option<&CheckedLoopControlTarget> {
        match self {
            Self::Return(_) | Self::Output(_) => None,
            Self::Loop(target) => Some(target),
        }
    }

    pub const fn return_target(&self) -> Option<&crate::final_analysis::CheckedCallableBoundary> {
        match self {
            Self::Return(target) => Some(target),
            Self::Output(_) | Self::Loop(_) => None,
        }
    }
}

/// Affine evidence that one HIR control-transfer statement owns one checked
/// target and operation kind. The issuer is the only constructor, so callers
/// cannot pair a statement with an independently selected target coordinate.
#[derive(Debug, Eq, PartialEq)]
#[allow(
    dead_code,
    reason = "the control-transfer evidence is consumed by the subsequent checked statement cut"
)]
pub(crate) struct CheckedControlTransferEvidence {
    owner: StmtId,
    kind: HirControlTransferKind,
    target: CheckedControlTransferTarget,
}

#[allow(
    dead_code,
    reason = "the control-transfer evidence is consumed by the subsequent checked statement cut"
)]
impl CheckedControlTransferEvidence {
    fn new(
        owner: StmtId,
        kind: HirControlTransferKind,
        target: CheckedControlTransferTarget,
    ) -> Self {
        Self {
            owner,
            kind,
            target,
        }
    }

    pub(crate) const fn owner(&self) -> StmtId {
        self.owner
    }

    pub(crate) const fn kind(&self) -> HirControlTransferKind {
        self.kind
    }

    pub(crate) const fn target(&self) -> &CheckedControlTransferTarget {
        &self.target
    }

    pub(crate) fn into_target(self) -> CheckedControlTransferTarget {
        self.target
    }
}

/// Opaque v1 digest of one accepted binding coordinate. Issued only by its
/// canonical coordinate owner; it is not an execution or task-seal proof.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StableCheckedBindingDigest([u8; 32]);

impl StableCheckedBindingDigest {
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[derive(Debug, Error)]
#[error("checked binding coordinate encoding failed: {source}")]
pub struct StableCheckedBindingDigestError {
    #[source]
    source: SemanticCoordinateEncodingError,
}

/// Stable coordinate for one accepted checked binding.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StableCheckedBindingCoordinate {
    path: CheckedSemanticPath,
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("local {local:?} has no accepted lexical binding coordinate")]
pub struct CheckedLocalBindingOriginError {
    pub local: LocalId,
}

/// Accepted local origin with its exact issuing HIR allocation retained for admission.
#[derive(Clone, Debug)]
pub struct CheckedLocalBindingOrigin {
    local: LocalId,
    topology: std::sync::Arc<arcweft_lang_hir::project::HirProjectEvaluationTopology>,
    coordinate: StableCheckedBindingCoordinate,
}

impl CheckedLocalBindingOrigin {
    /// Carries the identity and authored properties from this exact admitted
    /// declaration into Core. Slot placement and occupancy remain separate.
    pub fn runtime_local_declaration_source(
        &self,
    ) -> Result<arcweft_core::plan::RuntimeLocalDeclarationSource, StableCheckedBindingDigestError>
    {
        use arcweft_core::plan::{
            RuntimeLocalBindingDeclaration, RuntimeLocalBindingKind as Kind,
            RuntimeLocalBindingStorage as Storage, RuntimeLocalDeclarationSource,
        };
        let declaration = self.declaration();
        let kind = match declaration.kind() {
            arcweft_lang_hir::scope::HirLocalKind::Parameter => Kind::Parameter,
            arcweft_lang_hir::scope::HirLocalKind::LetBinding => Kind::LetBinding,
            arcweft_lang_hir::scope::HirLocalKind::PatternBinding => Kind::PatternBinding,
            arcweft_lang_hir::scope::HirLocalKind::ClosureParameter => Kind::ClosureParameter,
            arcweft_lang_hir::scope::HirLocalKind::LoopBinding => Kind::LoopBinding,
            arcweft_lang_hir::scope::HirLocalKind::MatchBinding => Kind::MatchBinding,
            arcweft_lang_hir::scope::HirLocalKind::PostconditionResult => Kind::PostconditionResult,
        };
        let storage = match declaration.storage() {
            arcweft_lang_hir::stmt::HirBindingStorage::Derived => Storage::Derived,
            arcweft_lang_hir::stmt::HirBindingStorage::RetainedState => Storage::RetainedState,
        };
        Ok(RuntimeLocalDeclarationSource::Binding {
            identity: *self.coordinate().semantic_digest()?.as_bytes(),
            declaration: RuntimeLocalBindingDeclaration::new(
                kind,
                declaration.is_mutable_binding(),
                storage,
            ),
        })
    }

    pub(crate) fn try_new(
        local: LocalId,
        topology: std::sync::Arc<arcweft_lang_hir::project::HirProjectEvaluationTopology>,
        coordinate: StableCheckedBindingCoordinate,
    ) -> Result<Self, CheckedLocalBindingOriginError> {
        if topology
            .module(local.module())
            .and_then(|module| module.local_origins().binding(local))
            .is_none()
        {
            return Err(CheckedLocalBindingOriginError { local });
        }
        Ok(Self {
            local,
            topology,
            coordinate,
        })
    }

    pub fn validate_owner(
        &self,
        project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
        local: LocalId,
    ) -> bool {
        self.local == local
            && self
                .topology
                .generation()
                .validate_analysis_lease(project)
                .is_ok()
    }

    pub fn validate_authority(
        &self,
        authority: &crate::final_analysis::CheckedLocalUseAuthority,
        local: LocalId,
    ) -> bool {
        self.local == local
            && std::sync::Arc::ptr_eq(self.topology.generation(), authority.generation())
    }

    pub const fn coordinate(&self) -> &StableCheckedBindingCoordinate {
        &self.coordinate
    }

    /// Declaration properties and initialization site from the same accepted
    /// topology as this coordinate. No fresh HIR scan or copied fact map.
    ///
    /// # Panics
    ///
    /// Panics only if the private issuer invariant is violated. Issuance
    /// verifies that this immutable topology contains the declaration row.
    pub fn declaration(&self) -> &arcweft_lang_hir::project::HirLocalBindingOrigin {
        self.topology
            .module(self.local.module())
            .and_then(|module| module.local_origins().binding(self.local))
            .expect("checked binding origin retains its admitted declaration row")
    }
}

impl PartialEq for CheckedLocalBindingOrigin {
    fn eq(&self, other: &Self) -> bool {
        self.local == other.local
            && std::sync::Arc::ptr_eq(self.topology.generation(), other.topology.generation())
            && self.coordinate == other.coordinate
    }
}

impl Eq for CheckedLocalBindingOrigin {}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("expression {expression:?} has no accepted structural coordinate")]
pub struct CheckedExpressionOriginError {
    pub expression: ExprId,
}

/// Semantic purpose of a generated local under an accepted structural owner.
/// Source ordinals identify authored operand rows, never allocation order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckedGeneratedLocalRole {
    ExpressionSource,
    ExpressionResult,
    GuardValue,
    AwaitPayload,
    TrySuccess,
    TryResidual,
    PipeOperand,
    ScopeCarrier,
    ScopeSuccess,
    ScopeResidual,
    CallOperand {
        source_ordinal: u32,
    },
    FormatOperand {
        parameter: arcweft_core::value::RuntimeFmtParameterId,
    },
    DialogueDisplaySource,
    TransformCallable,
    TransformItem {
        ordinal: u32,
    },
    TransformResult {
        ordinal: u32,
    },
    TransformIterator,
    TransformNextIterator,
    TransformResidual,
    TransformOutput,
    TransformAccumulator,
    FanoutSource,
    FanoutLimit,
    FanoutCallable,
    FanoutItem,
    FanoutNeed,
    FanoutResult,
    ActionChannel,
    ActionPayload,
    ImplicitBodyResult,
    ExtensionReceiver,
    ExtensionPrefix,
    ChoiceAlternative,
    ChoicePredicate,
    ChoiceSelection,
}

impl CheckedGeneratedLocalRole {
    fn encode(self, hasher: &mut blake3::Hasher) {
        let tag = match self {
            Self::ExpressionSource => 0,
            Self::ExpressionResult => 1,
            Self::GuardValue => 2,
            Self::AwaitPayload => 3,
            Self::TrySuccess => 4,
            Self::TryResidual => 5,
            Self::PipeOperand => 6,
            Self::ScopeCarrier => 7,
            Self::ScopeSuccess => 8,
            Self::ScopeResidual => 9,
            Self::CallOperand { .. } => 10,
            Self::FormatOperand { .. } => 11,
            Self::DialogueDisplaySource => 12,
            Self::TransformCallable => 13,
            Self::TransformItem { .. } => 14,
            Self::TransformResult { .. } => 15,
            Self::TransformIterator => 16,
            Self::TransformNextIterator => 17,
            Self::TransformResidual => 18,
            Self::TransformOutput => 19,
            Self::TransformAccumulator => 20,
            Self::FanoutSource => 21,
            Self::FanoutLimit => 22,
            Self::FanoutCallable => 23,
            Self::FanoutItem => 24,
            Self::FanoutNeed => 25,
            Self::FanoutResult => 26,
            Self::ActionChannel => 27,
            Self::ActionPayload => 28,
            Self::ImplicitBodyResult => 29,
            Self::ExtensionReceiver => 30,
            Self::ExtensionPrefix => 31,
            Self::ChoiceAlternative => 32,
            Self::ChoicePredicate => 33,
            Self::ChoiceSelection => 34,
        };
        hasher.update(&[tag]);
        match self {
            Self::CallOperand { source_ordinal } => {
                hasher.update(&source_ordinal.to_le_bytes());
            }
            Self::TransformItem { ordinal } | Self::TransformResult { ordinal } => {
                hasher.update(&ordinal.to_le_bytes());
            }
            Self::FormatOperand { parameter } => {
                // The closed fmt schema has nine stable coordinates, 0 through 8.
                hasher.update(&[parameter.index() as u8]);
            }
            _ => {}
        }
    }
}

#[derive(Debug, Error)]
#[error("checked generated-local coordinate encoding failed: {source}")]
pub struct CheckedGeneratedLocalOriginError {
    #[source]
    source: SemanticCoordinateEncodingError,
}

impl CheckedSemanticPath {
    /// Transports an accepted structural anchor and typed local role into Core.
    /// Closed types, HIR allocation IDs, and plan-local ordinals are excluded.
    pub fn runtime_generated_local_origin(
        &self,
        role: CheckedGeneratedLocalRole,
    ) -> Result<arcweft_core::plan::RuntimeLocalOrigin, CheckedGeneratedLocalOriginError> {
        self.runtime_generated_local_source(role)
            .map(arcweft_core::plan::RuntimeLocalDeclarationSource::origin)
    }

    /// Retains the generated source category alongside its accepted identity.
    pub fn runtime_generated_local_source(
        &self,
        role: CheckedGeneratedLocalRole,
    ) -> Result<arcweft_core::plan::RuntimeLocalDeclarationSource, CheckedGeneratedLocalOriginError>
    {
        let bytes = self
            .canonical_bytes()
            .map_err(|source| CheckedGeneratedLocalOriginError { source })?;
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"arcweft.lang.generated-local-coordinate.v1\0");
        hasher.update(&bytes);
        role.encode(&mut hasher);
        Ok(
            arcweft_core::plan::RuntimeLocalDeclarationSource::Generated(
                arcweft_core::plan::RuntimeGeneratedLocalOrigin::from_accepted_identity(
                    *hasher.finalize().as_bytes(),
                ),
            ),
        )
    }
}

/// One accepted expression coordinate tied to its issuing HIR allocation.
#[derive(Clone, Debug)]
pub struct CheckedExpressionOrigin {
    expression: ExprId,
    topology: std::sync::Arc<arcweft_lang_hir::project::HirProjectEvaluationTopology>,
    coordinate: CheckedSemanticPath,
}

impl CheckedExpressionOrigin {
    pub const fn expression(&self) -> ExprId {
        self.expression
    }

    pub fn generation(
        &self,
    ) -> &std::sync::Arc<arcweft_lang_hir::project::AcceptedHirProjectGeneration> {
        self.topology.generation()
    }

    pub(crate) fn new(
        expression: ExprId,
        topology: std::sync::Arc<arcweft_lang_hir::project::HirProjectEvaluationTopology>,
        coordinate: CheckedSemanticPath,
    ) -> Self {
        Self {
            expression,
            topology,
            coordinate,
        }
    }

    pub fn validate_owner(
        &self,
        project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
        expression: ExprId,
    ) -> bool {
        self.expression == expression
            && self
                .topology
                .generation()
                .validate_analysis_lease(project)
                .is_ok()
    }

    pub const fn coordinate(&self) -> &CheckedSemanticPath {
        &self.coordinate
    }

    pub fn validate_authority(
        &self,
        authority: &crate::final_analysis::CheckedLocalUseAuthority,
        expression: ExprId,
    ) -> bool {
        self.expression == expression
            && std::sync::Arc::ptr_eq(self.topology.generation(), authority.generation())
    }
}

impl PartialEq for CheckedExpressionOrigin {
    fn eq(&self, other: &Self) -> bool {
        self.expression == other.expression
            && std::sync::Arc::ptr_eq(self.topology.generation(), other.topology.generation())
            && self.coordinate == other.coordinate
    }
}

impl Eq for CheckedExpressionOrigin {}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("statement {statement:?} has no accepted structural coordinate")]
pub struct CheckedStatementOriginError {
    pub statement: StmtId,
}

/// One accepted statement coordinate tied to its issuing HIR allocation.
#[derive(Clone, Debug)]
pub struct CheckedStatementOrigin {
    statement: StmtId,
    topology: std::sync::Arc<arcweft_lang_hir::project::HirProjectEvaluationTopology>,
    coordinate: StableCheckedStatementCoordinate,
}

impl CheckedStatementOrigin {
    pub const fn statement(&self) -> StmtId {
        self.statement
    }

    pub(crate) fn new(
        statement: StmtId,
        topology: std::sync::Arc<arcweft_lang_hir::project::HirProjectEvaluationTopology>,
        coordinate: StableCheckedStatementCoordinate,
    ) -> Self {
        Self {
            statement,
            topology,
            coordinate,
        }
    }

    pub fn validate_owner(
        &self,
        project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
        statement: StmtId,
    ) -> bool {
        self.statement == statement
            && self
                .topology
                .generation()
                .validate_analysis_lease(project)
                .is_ok()
    }

    pub fn validate_authority(
        &self,
        authority: &crate::final_analysis::CheckedLocalUseAuthority,
        statement: StmtId,
    ) -> bool {
        self.statement == statement
            && std::sync::Arc::ptr_eq(self.topology.generation(), authority.generation())
    }

    pub const fn coordinate(&self) -> &StableCheckedStatementCoordinate {
        &self.coordinate
    }
}

impl PartialEq for CheckedStatementOrigin {
    fn eq(&self, other: &Self) -> bool {
        self.statement == other.statement
            && std::sync::Arc::ptr_eq(self.topology.generation(), other.topology.generation())
            && self.coordinate == other.coordinate
    }
}

impl Eq for CheckedStatementOrigin {}

impl StableCheckedBindingCoordinate {
    /// Retains the accepted binding origin in a plan-local declaration row.
    pub fn runtime_local_origin(
        &self,
    ) -> Result<arcweft_core::plan::RuntimeLocalOrigin, StableCheckedBindingDigestError> {
        self.semantic_digest()
            .map(|digest| arcweft_core::plan::RuntimeLocalOrigin::Binding(*digest.as_bytes()))
    }

    /// Projects this accepted coordinate into the runtime input origin domain.
    pub fn runtime_input_origin(
        &self,
    ) -> Result<arcweft_core::plan::RuntimeFunctionInputOrigin, StableCheckedBindingDigestError>
    {
        self.semantic_digest().map(|digest| {
            arcweft_core::plan::RuntimeFunctionInputOrigin::Binding(*digest.as_bytes())
        })
    }

    /// Commits the accepted root and complete typed binding path. This is
    /// coordinate metadata, not a body digest or task-seal proof.
    pub fn semantic_digest(
        &self,
    ) -> Result<StableCheckedBindingDigest, StableCheckedBindingDigestError> {
        let bytes = self
            .canonical_bytes()
            .map_err(|source| StableCheckedBindingDigestError { source })?;
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"arcweft.lang.checked-binding-coordinate.v1\0");
        hasher.update(&bytes);
        Ok(StableCheckedBindingDigest(*hasher.finalize().as_bytes()))
    }
    pub(crate) fn new(path: CheckedSemanticPath) -> Self {
        Self { path }
    }

    pub const fn path(&self) -> &CheckedSemanticPath {
        &self.path
    }

    pub const fn root(&self) -> AcceptedSemanticRoot {
        self.path.root()
    }

    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut output = MatchSourceWriter::new(Vec::new());
        let encoded = self.write_canonical_to(&mut output);
        output.finish(encoded)
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.path.write_canonical_to(output)
    }
}

/// Move-only evidence that one generation-local binding owner resolves to one
/// accepted stable binding coordinate.
///
/// Construction remains inside [`SemanticCoordinateIndex`], so checked
/// callable identity sealing cannot pair a local with an unrelated binding
/// coordinate.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct CheckedBindingCoordinateEvidence {
    owner: LocalId,
    coordinate: StableCheckedBindingCoordinate,
}

impl CheckedBindingCoordinateEvidence {
    fn new(owner: LocalId, coordinate: StableCheckedBindingCoordinate) -> Self {
        Self { owner, coordinate }
    }

    pub(crate) const fn owner(&self) -> LocalId {
        self.owner
    }

    pub(crate) const fn coordinate(&self) -> &StableCheckedBindingCoordinate {
        &self.coordinate
    }

    pub(crate) fn into_coordinate(self) -> StableCheckedBindingCoordinate {
        self.coordinate
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum StablePatternCoordinateStep {
    TupleElement(u32),
    RecordField {
        field: CheckedRecordFieldSemanticId,
        source_ordinal: u32,
    },
    SequenceElement(u32),
    VariantPayload,
    WholeBindingInner,
    OrAlternative(u32),
    TypedBindingInner,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
/// An original checked pattern position, constructed only by semantic analysis.
pub struct StablePatternCoordinate(Box<[StablePatternCoordinateStep]>);

impl StablePatternCoordinate {
    pub(crate) fn new(steps: impl Into<Box<[StablePatternCoordinateStep]>>) -> Self {
        Self(steps.into())
    }

    pub(crate) fn steps(&self) -> &[StablePatternCoordinateStep] {
        &self.0
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        write_len(output, self.0.len())?;
        for step in &self.0 {
            if !output.is_active() {
                break;
            }
            match step {
                StablePatternCoordinateStep::TupleElement(ordinal) => {
                    output.push(0);
                    output.extend_from_slice(&ordinal.to_le_bytes());
                }
                StablePatternCoordinateStep::RecordField {
                    field,
                    source_ordinal,
                } => {
                    output.push(1);
                    output.extend_from_slice(field.as_bytes());
                    output.extend_from_slice(&source_ordinal.to_le_bytes());
                }
                StablePatternCoordinateStep::SequenceElement(ordinal) => {
                    output.push(2);
                    output.extend_from_slice(&ordinal.to_le_bytes());
                }
                StablePatternCoordinateStep::VariantPayload => output.push(3),
                StablePatternCoordinateStep::WholeBindingInner => output.push(4),
                StablePatternCoordinateStep::OrAlternative(ordinal) => {
                    output.push(5);
                    output.extend_from_slice(&ordinal.to_le_bytes());
                }
                StablePatternCoordinateStep::TypedBindingInner => output.push(6),
            }
        }
        Ok(())
    }
}

/// Stable coordinate for a checked expression, binding or ID-less numeric element.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StableCheckedValueCoordinate {
    Expression(CheckedSemanticPath),
    Binding(StableCheckedBindingCoordinate),
    CompactNumericElement {
        sequence: CheckedSemanticPath,
        ordinal: u32,
    },
}

impl StableCheckedValueCoordinate {
    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
        let mut output = MatchSourceWriter::new(Vec::new());
        let encoded = self.write_canonical_to(&mut output);
        output.finish(encoded)
    }

    fn write_canonical_to<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.write_canonical(output)?;
        Ok(())
    }

    fn write_canonical<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        match self {
            Self::Expression(path) => {
                output.push(0);
                path.write_canonical_to(output)?;
            }
            Self::Binding(binding) => {
                output.push(1);
                binding.write_canonical_to(output)?;
            }
            Self::CompactNumericElement { sequence, ordinal } => {
                output.push(2);
                sequence.write_canonical_to(output)?;
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
        }
        Ok(())
    }
}

/// One typed source-order step from a content fragment to a nested
/// `ContentResult` fragment.
///
/// The ordinal is local to the immediately enclosing checked fragment. It is
/// never an HIR arena identity or a source-text coordinate.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CheckedContentFragmentPathSegment {
    content_result_ordinal: u32,
}

impl CheckedContentFragmentPathSegment {
    /// Converts one zero-based checked source ordinal into the closed path
    /// segment domain.
    pub fn try_from_usize(
        ordinal: usize,
    ) -> Result<Self, StableCheckedContentFragmentCoordinateError> {
        Ok(Self {
            content_result_ordinal: u32::try_from(ordinal).map_err(|_| {
                StableCheckedContentFragmentCoordinateError::OrdinalOverflow { ordinal }
            })?,
        })
    }

    pub const fn content_result_ordinal(self) -> u32 {
        self.content_result_ordinal
    }
}

/// Stable path inside one checked content-producing value. The empty path is
/// the root fragment; every member is an exact nested ContentResult boundary.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CheckedContentFragmentPath(Box<[CheckedContentFragmentPathSegment]>);

impl CheckedContentFragmentPath {
    pub fn root() -> Self {
        Self(Box::new([]))
    }

    pub fn segments(&self) -> &[CheckedContentFragmentPathSegment] {
        &self.0
    }

    /// Returns a child path without mutating or aliasing the parent path.
    pub fn try_child(
        &self,
        ordinal: usize,
    ) -> Result<Self, StableCheckedContentFragmentCoordinateError> {
        let child = CheckedContentFragmentPathSegment::try_from_usize(ordinal)?;
        let length = self
            .0
            .len()
            .checked_add(1)
            .ok_or(StableCheckedContentFragmentCoordinateError::PathLengthOverflow)?;
        u64::try_from(length)
            .map_err(|_| StableCheckedContentFragmentCoordinateError::PathLengthOverflow)?;
        let mut segments = Vec::with_capacity(length);
        segments.extend_from_slice(&self.0);
        segments.push(child);
        Ok(Self(segments.into_boxed_slice()))
    }
}

/// Opaque v1 semantic identity for one runtime-capable checked content
/// fragment. Only [`StableCheckedContentFragmentCoordinate::semantic_digest`]
/// can issue these bytes.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StableCheckedContentFragmentDigest([u8; 32]);

impl StableCheckedContentFragmentDigest {
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Stable identity input for one root or nested checked content fragment.
///
/// The value coordinate owns the accepted expression/binding root. The path
/// distinguishes fragments recursively produced beneath that value without
/// exposing the private semantic-coordinate byte grammar to downstream
/// crates.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StableCheckedContentFragmentCoordinate {
    owner: StableCheckedValueCoordinate,
    path: CheckedContentFragmentPath,
}

impl StableCheckedContentFragmentCoordinate {
    pub fn root(owner: StableCheckedValueCoordinate) -> Self {
        Self {
            owner,
            path: CheckedContentFragmentPath::root(),
        }
    }

    pub const fn owner(&self) -> &StableCheckedValueCoordinate {
        &self.owner
    }

    pub const fn path(&self) -> &CheckedContentFragmentPath {
        &self.path
    }

    /// Returns the coordinate for one nested ContentResult fragment.
    pub fn try_child(
        &self,
        ordinal: usize,
    ) -> Result<Self, StableCheckedContentFragmentCoordinateError> {
        Ok(Self {
            owner: self.owner.clone(),
            path: self.path.try_child(ordinal)?,
        })
    }

    /// Issues the public opaque identity while retaining the canonical byte
    /// grammar inside the sema owner.
    pub fn semantic_digest(
        &self,
    ) -> Result<StableCheckedContentFragmentDigest, StableCheckedContentFragmentCoordinateError>
    {
        let owner = self
            .owner
            .canonical_bytes()
            .map_err(|_| StableCheckedContentFragmentCoordinateError::CoordinateEncoding)?;
        let mut transcript = Vec::new();
        let owner_length = u64::try_from(owner.len())
            .map_err(|_| StableCheckedContentFragmentCoordinateError::CoordinateEncoding)?;
        transcript.extend_from_slice(&owner_length.to_le_bytes());
        transcript.extend_from_slice(&owner);
        let path_length = u64::try_from(self.path.0.len())
            .map_err(|_| StableCheckedContentFragmentCoordinateError::PathLengthOverflow)?;
        transcript.extend_from_slice(&path_length.to_le_bytes());
        for segment in &self.path.0 {
            transcript.push(0);
            transcript.extend_from_slice(&segment.content_result_ordinal.to_le_bytes());
        }
        let mut hasher = blake3::Hasher::new();
        hasher.update(CHECKED_CONTENT_FRAGMENT_COORDINATE_DOMAIN);
        hasher.update(&transcript);
        Ok(StableCheckedContentFragmentDigest(
            *hasher.finalize().as_bytes(),
        ))
    }
}

/// Failure to extend or digest a checked content-fragment coordinate.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum StableCheckedContentFragmentCoordinateError {
    #[error("checked content fragment ordinal {ordinal} exceeds the u32 identity domain")]
    OrdinalOverflow { ordinal: usize },
    #[error("checked content fragment path length exceeds the canonical u64 domain")]
    PathLengthOverflow,
    #[error("checked content fragment owner coordinate cannot be encoded")]
    CoordinateEncoding,
}

fn write_checked_path_step<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    step: &CheckedSemanticPathStep,
) -> Result<(), SemanticCoordinateEncodingError> {
    match step {
        CheckedSemanticPathStep::DeclarationBody(role) => {
            output.push(CHECKED_DECLARATION_BODY_STEP_TAG);
            write_declaration_body_role(output, *role);
        }
        CheckedSemanticPathStep::DeclarationContract(role) => {
            output.push(CHECKED_DECLARATION_CONTRACT_STEP_TAG);
            write_declaration_contract_role(output, *role);
        }
        CheckedSemanticPathStep::DeclarationItem(role) => {
            output.push(CHECKED_DECLARATION_ITEM_STEP_TAG);
            write_declaration_item_role(output, role)?;
        }
        CheckedSemanticPathStep::ItemParameter(role) => {
            output.push(CHECKED_ITEM_PARAMETER_STEP_TAG);
            let (tag, group, parameter) = match role {
                HirDeclarationParameterRootRole::Pattern { group, parameter } => {
                    (0, group, parameter)
                }
                HirDeclarationParameterRootRole::Default { group, parameter } => {
                    (1, group, parameter)
                }
            };
            output.push(tag);
            output.extend_from_slice(&group.to_le_bytes());
            output.extend_from_slice(&parameter.to_le_bytes());
        }
        CheckedSemanticPathStep::ExpressionOwned(role) => {
            output.push(CHECKED_EXPRESSION_OWNED_STEP_TAG);
            write_expression_owned_role(output, role)?;
        }
        CheckedSemanticPathStep::Body(role) => {
            output.extend_from_slice(&[0, body_role_tag(*role)]);
            write_body_role_payload(output, *role);
        }
        CheckedSemanticPathStep::Statement(role) => {
            output.extend_from_slice(&[1, statement_role_tag(*role)]);
            write_statement_role_payload(output, *role);
        }
        CheckedSemanticPathStep::StatementBody(role) => {
            output.extend_from_slice(&[7, statement_body_tag(*role)]);
            write_statement_body_payload(output, *role);
        }
        CheckedSemanticPathStep::Expression(role) => {
            output.push(2);
            write_bytes(output, &role.transcript_bytes()?)?;
        }
        CheckedSemanticPathStep::MatchPattern { arm } => {
            output.push(3);
            output.extend_from_slice(&arm.to_le_bytes());
        }
        CheckedSemanticPathStep::Pattern(role) => {
            output.extend_from_slice(&[4, pattern_role_tag(*role)]);
            write_pattern_role_payload(output, *role);
        }
        CheckedSemanticPathStep::ParameterPattern { group, parameter } => {
            output.push(5);
            output.extend_from_slice(&group.to_le_bytes());
            output.extend_from_slice(&parameter.to_le_bytes());
        }
        CheckedSemanticPathStep::ParameterDefault { group, parameter } => {
            output.push(6);
            output.extend_from_slice(&group.to_le_bytes());
            output.extend_from_slice(&parameter.to_le_bytes());
        }
        CheckedSemanticPathStep::AttachedContentBinding => {
            output.push(CHECKED_ATTACHED_CONTENT_BINDING_STEP_TAG);
        }
        CheckedSemanticPathStep::AttachedContentDefault => {
            output.push(CHECKED_ATTACHED_CONTENT_DEFAULT_STEP_TAG);
        }
        CheckedSemanticPathStep::DeclarationMember { member } => {
            output.push(CHECKED_DECLARATION_MEMBER_STEP_TAG);
            output.extend_from_slice(&member.to_le_bytes());
        }
        CheckedSemanticPathStep::DeclarationResult => {
            output.push(CHECKED_DECLARATION_RESULT_STEP_TAG);
        }
    }
    Ok(())
}

fn write_declaration_body_role<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    role: HirDeclarationBodyRootRole,
) {
    match role {
        HirDeclarationBodyRootRole::FunctionBody => output.push(0),
        HirDeclarationBodyRootRole::PredicateBody => output.push(1),
        HirDeclarationBodyRootRole::ProofBody => output.push(2),
        HirDeclarationBodyRootRole::FlowBody => output.push(3),
        HirDeclarationBodyRootRole::ImplFunctionBody => output.push(4),
        HirDeclarationBodyRootRole::ViewValue { ordinal } => {
            output.push(5);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirDeclarationBodyRootRole::ViewStatement { ordinal } => {
            output.push(6);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
    }
}

fn write_declaration_contract_role<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    role: HirDeclarationContractRootRole,
) {
    match role {
        HirDeclarationContractRootRole::Requires { ordinal, mode } => {
            output.push(mode.semantic_transcript_tag());
            output.push(0);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirDeclarationContractRootRole::Ensures { ordinal, mode } => {
            output.push(mode.semantic_transcript_tag());
            output.push(1);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirDeclarationContractRootRole::Invariant { ordinal, mode } => {
            output.push(mode.semantic_transcript_tag());
            output.push(2);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirDeclarationContractRootRole::Assume => output.push(3),
        HirDeclarationContractRootRole::Reads { ordinal } => {
            output.push(4);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirDeclarationContractRootRole::Modifies { ordinal } => {
            output.push(5);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirDeclarationContractRootRole::Decreases => output.push(6),
        HirDeclarationContractRootRole::EffectOperand {
            clause,
            family,
            operand,
        } => {
            output.push(7);
            output.extend_from_slice(&clause.to_le_bytes());
            output.push(flow_contract_family_tag(family));
            output.extend_from_slice(&operand.to_le_bytes());
        }
    }
}

fn write_declaration_item_role<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    role: &HirDeclarationItemRootRole,
) -> Result<(), SemanticCoordinateEncodingError> {
    match role {
        HirDeclarationItemRootRole::AttributeArgument {
            owner,
            attribute,
            argument,
        } => {
            output.push(0);
            write_item_attribute_owner(output, *owner);
            output.extend_from_slice(&attribute.to_le_bytes());
            output.extend_from_slice(&argument.to_le_bytes());
        }
        HirDeclarationItemRootRole::ActivityRequires { ordinal } => {
            output.push(1);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirDeclarationItemRootRole::ActivityEnsures { ordinal } => {
            output.push(2);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirDeclarationItemRootRole::ResourceField { field } => {
            output.push(3);
            output.extend_from_slice(&field.to_le_bytes());
        }
        HirDeclarationItemRootRole::CharacterDisplay { member } => {
            output.push(4);
            output.extend_from_slice(&member.to_le_bytes());
        }
        HirDeclarationItemRootRole::MetricUnit { member } => {
            output.push(5);
            output.extend_from_slice(&member.to_le_bytes());
        }
        HirDeclarationItemRootRole::MetricBuckets { member, ordinal } => {
            output.push(6);
            output.extend_from_slice(&member.to_le_bytes());
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirDeclarationItemRootRole::LayerField { member, field } => {
            output.push(7);
            output.extend_from_slice(&member.to_le_bytes());
            output.push(match field {
                HirLayerExpressionRootField::Z => 0,
                HirLayerExpressionRootField::Visible => 1,
                HirLayerExpressionRootField::Transform => 2,
            });
        }
        HirDeclarationItemRootRole::EntryOption { member } => {
            output.push(8);
            output.extend_from_slice(&member.to_le_bytes());
        }
        HirDeclarationItemRootRole::Style { path } => {
            output.push(9);
            write_len(output, path.segments().len())?;
            for segment in path.segments() {
                if !output.is_active() {
                    break;
                }
                match segment {
                    HirStyleRootPathSegment::Token { ordinal } => {
                        output.push(0);
                        output.extend_from_slice(&ordinal.to_le_bytes());
                    }
                    HirStyleRootPathSegment::Rule { ordinal } => {
                        output.push(1);
                        output.extend_from_slice(&ordinal.to_le_bytes());
                    }
                    HirStyleRootPathSegment::Declaration { ordinal } => {
                        output.push(2);
                        output.extend_from_slice(&ordinal.to_le_bytes());
                    }
                    HirStyleRootPathSegment::Environment { ordinal } => {
                        output.push(3);
                        output.extend_from_slice(&ordinal.to_le_bytes());
                    }
                    HirStyleRootPathSegment::Clause { ordinal } => {
                        output.push(4);
                        output.extend_from_slice(&ordinal.to_le_bytes());
                    }
                }
            }
        }
        HirDeclarationItemRootRole::TestBody => output.push(10),
        HirDeclarationItemRootRole::BenchBody => output.push(11),
        HirDeclarationItemRootRole::StructInvariant => output.push(13),
        HirDeclarationItemRootRole::Recovery { owner } => {
            output.push(12);
            match owner {
                HirItemRecoveryRootOwner::Item => output.push(0),
                HirItemRecoveryRootOwner::Attribute {
                    attribute,
                    argument,
                } => {
                    output.push(1);
                    output.extend_from_slice(&attribute.to_le_bytes());
                    output.extend_from_slice(&argument.to_le_bytes());
                }
                HirItemRecoveryRootOwner::DeclarationMember { member } => {
                    output.push(2);
                    output.extend_from_slice(&member.to_le_bytes());
                }
            }
        }
    }
    Ok(())
}

fn write_item_attribute_owner<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    owner: HirItemAttributeOwner,
) {
    match owner {
        HirItemAttributeOwner::Item => output.push(0),
        HirItemAttributeOwner::InlineMember { member } => {
            output.push(1);
            output.extend_from_slice(&member.to_le_bytes());
        }
        HirItemAttributeOwner::CapabilityMember { member } => {
            output.push(2);
            output.extend_from_slice(&member.to_le_bytes());
        }
    }
}

const fn flow_contract_family_tag(family: HirFlowContractRootFamily) -> u8 {
    match family {
        HirFlowContractRootFamily::Requires => 0,
        HirFlowContractRootFamily::Ensures => 1,
        HirFlowContractRootFamily::Invariant => 2,
        HirFlowContractRootFamily::Assume => 3,
        HirFlowContractRootFamily::Effects => 4,
        HirFlowContractRootFamily::NoEffect => 5,
        HirFlowContractRootFamily::Reads => 6,
        HirFlowContractRootFamily::Modifies => 7,
        HirFlowContractRootFamily::Decreases => 8,
    }
}

fn write_expression_owned_role<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    role: &HirExpressionOwnedBodyRole,
) -> Result<(), SemanticCoordinateEncodingError> {
    match role {
        HirExpressionOwnedBodyRole::ClosureParameterPattern { parameter } => {
            output.push(14);
            output.extend_from_slice(&parameter.to_le_bytes());
        }
        HirExpressionOwnedBodyRole::IfLetPattern => output.push(15),
        HirExpressionOwnedBodyRole::AwaitBranchPattern { branch } => {
            output.push(0);
            output.extend_from_slice(&branch.to_le_bytes());
        }
        HirExpressionOwnedBodyRole::AwaitBranchBody { branch } => {
            output.push(1);
            output.extend_from_slice(&branch.to_le_bytes());
        }
        HirExpressionOwnedBodyRole::ChoiceLetStatement { path } => {
            output.push(2);
            write_hir_nested_path(output, path)?;
        }
        HirExpressionOwnedBodyRole::ChoiceForPattern { path } => {
            output.push(3);
            write_hir_nested_path(output, path)?;
        }
        HirExpressionOwnedBodyRole::ChoiceMatchArmPattern { path, arm } => {
            output.push(4);
            write_hir_nested_path(output, path)?;
            output.extend_from_slice(&arm.to_le_bytes());
        }
        HirExpressionOwnedBodyRole::ChoiceOptionForPattern { path } => {
            output.push(5);
            write_hir_nested_path(output, path)?;
        }
        HirExpressionOwnedBodyRole::ChoiceOptionSelectBody { path, field } => {
            output.push(6);
            write_hir_nested_path(output, path)?;
            output.extend_from_slice(&field.to_le_bytes());
        }
        HirExpressionOwnedBodyRole::ChoiceOptionLetStatement { path, field } => {
            output.push(7);
            write_hir_nested_path(output, path)?;
            output.extend_from_slice(&field.to_le_bytes());
        }
        HirExpressionOwnedBodyRole::ChoicePlanTimeoutBody { path } => {
            output.push(8);
            write_hir_nested_path(output, path)?;
        }
        HirExpressionOwnedBodyRole::ChoicePlanCancelTrigger { path } => {
            output.push(15);
            write_hir_nested_path(output, path)?;
        }
        HirExpressionOwnedBodyRole::ChoicePlanCancelBody { path } => {
            output.push(9);
            write_hir_nested_path(output, path)?;
        }
        HirExpressionOwnedBodyRole::ChoicePlanOnSelectPattern { path } => {
            output.push(10);
            write_hir_nested_path(output, path)?;
        }
        HirExpressionOwnedBodyRole::ChoicePlanOnSelectBody { path } => {
            output.push(11);
            write_hir_nested_path(output, path)?;
        }
        HirExpressionOwnedBodyRole::DialogueLinePlanStatement { path, role } => {
            output.push(12);
            write_hir_nested_path(output, path)?;
            write_line_plan_statement_role(output, *role);
        }
    }
    Ok(())
}

/// Canonical transcript bytes for one expression-owned child/body role.
pub(crate) fn expression_owned_role_transcript_bytes(
    role: &HirExpressionOwnedBodyRole,
) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
    let mut output = MatchSourceWriter::new(Vec::new());
    write_expression_owned_role(&mut output, role)?;
    output.finish(Ok(()))
}

fn write_line_plan_statement_role<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    role: HirLinePlanStatementRole,
) {
    match role {
        HirLinePlanStatementRole::Init { statement } => {
            output.push(0);
            output.extend_from_slice(&statement.to_le_bytes());
        }
        HirLinePlanStatementRole::Thread => output.push(1),
        HirLinePlanStatementRole::On => output.push(2),
        HirLinePlanStatementRole::Statement => output.push(3),
        HirLinePlanStatementRole::CancelRule => output.push(4),
        HirLinePlanStatementRole::Error => output.push(5),
    }
}

fn write_hir_nested_path<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    path: &HirNestedExpressionPath,
) -> Result<(), SemanticCoordinateEncodingError> {
    write_len(output, path.segments().len())?;
    for segment in path.segments() {
        if !output.is_active() {
            break;
        }
        match segment {
            HirNestedExpressionPathSegment::ChoiceBodyItem { ordinal } => {
                output.push(0);
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            HirNestedExpressionPathSegment::ChoiceIfBranch { ordinal } => {
                output.push(1);
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            HirNestedExpressionPathSegment::ChoiceIfElse => output.push(2),
            HirNestedExpressionPathSegment::ChoiceForBody => output.push(3),
            HirNestedExpressionPathSegment::ChoiceMatchArm { ordinal } => {
                output.push(4);
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            HirNestedExpressionPathSegment::ChoiceOptionBody => output.push(5),
            HirNestedExpressionPathSegment::ChoiceOptionField { ordinal } => {
                output.push(6);
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            HirNestedExpressionPathSegment::ChoiceViewEntry { ordinal } => {
                output.push(7);
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            HirNestedExpressionPathSegment::ChoicePlanItem { ordinal } => {
                output.push(8);
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            HirNestedExpressionPathSegment::LinePlanItem { ordinal } => {
                output.push(9);
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            HirNestedExpressionPathSegment::LinePlanStartGroupItem { ordinal } => {
                output.push(10);
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
            HirNestedExpressionPathSegment::LinePlanTogetherGroupItem { ordinal } => {
                output.push(11);
                output.extend_from_slice(&ordinal.to_le_bytes());
            }
        }
    }
    Ok(())
}

fn body_role_tag(role: HirBodyChildRole) -> u8 {
    match role {
        HirBodyChildRole::Expression => 0,
        HirBodyChildRole::Statement { .. } => 1,
        HirBodyChildRole::Tail => 2,
        HirBodyChildRole::RecoveryExpression => 3,
        HirBodyChildRole::ThreadItem { .. } => 4,
    }
}

fn write_body_role_payload<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    role: HirBodyChildRole,
) {
    match role {
        HirBodyChildRole::Statement { ordinal } | HirBodyChildRole::ThreadItem { ordinal } => {
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirBodyChildRole::Expression
        | HirBodyChildRole::Tail
        | HirBodyChildRole::RecoveryExpression => {}
    }
}

fn statement_role_tag(role: HirStatementChildRole) -> u8 {
    match role {
        HirStatementChildRole::AssertionCondition { .. } => 0,
        HirStatementChildRole::Pattern => 1,
        HirStatementChildRole::Annotation => 2,
        HirStatementChildRole::Initializer => 3,
        HirStatementChildRole::Input => 4,
        HirStatementChildRole::Target => 5,
        HirStatementChildRole::Value => 6,
        HirStatementChildRole::BodyItem { .. } => 7,
        HirStatementChildRole::ElseIf => 8,
        HirStatementChildRole::TriggerExpression => 9,
        HirStatementChildRole::TriggerPattern => 10,
        HirStatementChildRole::TriggerSignalTarget => 11,
        HirStatementChildRole::TriggerSignalValue => 12,
        HirStatementChildRole::UnsafeReason => 13,
        HirStatementChildRole::Condition => 14,
        HirStatementChildRole::Scrutinee => 15,
        HirStatementChildRole::Guard => 16,
        HirStatementChildRole::MatchPattern { .. } => 17,
        HirStatementChildRole::MatchGuard { .. } => 18,
        HirStatementChildRole::MatchValue { .. } => 19,
        HirStatementChildRole::ForSource => 20,
        HirStatementChildRole::ForIterator => 21,
        HirStatementChildRole::ForNextValue => 22,
        HirStatementChildRole::ForKey => 27,
        HirStatementChildRole::SelectOperand => 23,
        HirStatementChildRole::SelectBinding { .. } => 24,
        HirStatementChildRole::SelectSource { .. } => 25,
        HirStatementChildRole::SelectPattern { .. } => 26,
    }
}

/// Canonical transcript bytes for one checked statement child role.
pub(crate) fn statement_child_role_transcript_bytes(
    role: HirStatementChildRole,
) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
    let mut output = MatchSourceWriter::new(Vec::new());
    output.push(statement_role_tag(role));
    write_statement_role_payload(&mut output, role);
    output.finish(Ok(()))
}

fn write_statement_role_payload<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    role: HirStatementChildRole,
) {
    match role {
        HirStatementChildRole::AssertionCondition { ordinal } => {
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirStatementChildRole::BodyItem { body, ordinal } => {
            output.push(statement_body_tag(body));
            write_statement_body_payload(output, body);
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirStatementChildRole::MatchPattern { arm }
        | HirStatementChildRole::MatchGuard { arm }
        | HirStatementChildRole::MatchValue { arm } => output.extend_from_slice(&arm.to_le_bytes()),
        HirStatementChildRole::SelectBinding { branch }
        | HirStatementChildRole::SelectSource { branch }
        | HirStatementChildRole::SelectPattern { branch } => {
            output.extend_from_slice(&branch.to_le_bytes());
        }
        HirStatementChildRole::Pattern
        | HirStatementChildRole::Annotation
        | HirStatementChildRole::Initializer
        | HirStatementChildRole::Input
        | HirStatementChildRole::Target
        | HirStatementChildRole::Value
        | HirStatementChildRole::ElseIf
        | HirStatementChildRole::TriggerExpression
        | HirStatementChildRole::TriggerPattern
        | HirStatementChildRole::TriggerSignalTarget
        | HirStatementChildRole::TriggerSignalValue
        | HirStatementChildRole::UnsafeReason
        | HirStatementChildRole::Condition
        | HirStatementChildRole::Scrutinee
        | HirStatementChildRole::Guard
        | HirStatementChildRole::ForSource
        | HirStatementChildRole::ForIterator
        | HirStatementChildRole::ForNextValue
        | HirStatementChildRole::ForKey
        | HirStatementChildRole::SelectOperand => {}
    }
}

fn statement_body_tag(role: HirStatementBodyRole) -> u8 {
    match role {
        HirStatementBodyRole::LetElse => 0,
        HirStatementBodyRole::On => 1,
        HirStatementBodyRole::UnsafeLifetime => 2,
        HirStatementBodyRole::Then => 3,
        HirStatementBodyRole::Else => 4,
        HirStatementBodyRole::MatchArm { .. } => 5,
        HirStatementBodyRole::While => 6,
        HirStatementBodyRole::WhileLet => 7,
        HirStatementBodyRole::For => 8,
        HirStatementBodyRole::SelectBranch { .. } => 9,
        HirStatementBodyRole::SourceLocale => 10,
        HirStatementBodyRole::Scope => 11,
        HirStatementBodyRole::CancelRule => 12,
    }
}

/// Canonical transcript bytes for one checked body child role.
pub(crate) fn body_child_role_transcript_bytes(
    role: HirBodyChildRole,
) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
    let mut output = MatchSourceWriter::new(Vec::new());
    output.push(body_role_tag(role));
    write_body_role_payload(&mut output, role);
    output.finish(Ok(()))
}

fn write_statement_body_payload<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    role: HirStatementBodyRole,
) {
    match role {
        HirStatementBodyRole::MatchArm { arm } => output.extend_from_slice(&arm.to_le_bytes()),
        HirStatementBodyRole::SelectBranch { branch } => {
            output.extend_from_slice(&branch.to_le_bytes());
        }
        HirStatementBodyRole::LetElse
        | HirStatementBodyRole::On
        | HirStatementBodyRole::CancelRule
        | HirStatementBodyRole::UnsafeLifetime
        | HirStatementBodyRole::Then
        | HirStatementBodyRole::Else
        | HirStatementBodyRole::While
        | HirStatementBodyRole::WhileLet
        | HirStatementBodyRole::For
        | HirStatementBodyRole::SourceLocale
        | HirStatementBodyRole::Scope => {}
    }
}

fn pattern_role_tag(role: HirPatternChildRole) -> u8 {
    match role {
        HirPatternChildRole::BindingLocal => 0,
        HirPatternChildRole::MutableBindingLocal => 1,
        HirPatternChildRole::VariantPayload => 2,
        HirPatternChildRole::Element { .. } => 3,
        HirPatternChildRole::RecordField { .. } => 4,
        HirPatternChildRole::RecordShorthandLocal { .. } => 5,
        HirPatternChildRole::RecordRestLocal { .. } => 6,
        HirPatternChildRole::SequenceRestLocal => 7,
        HirPatternChildRole::WholeBindingLocal => 8,
        HirPatternChildRole::NestedPattern => 9,
        HirPatternChildRole::OrAlternative { .. } => 10,
        HirPatternChildRole::TypedBindingLocal => 11,
        HirPatternChildRole::TypedBindingType => 12,
    }
}

fn write_pattern_role_payload<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    role: HirPatternChildRole,
) {
    match role {
        HirPatternChildRole::Element { ordinal }
        | HirPatternChildRole::OrAlternative { ordinal } => {
            output.extend_from_slice(&ordinal.to_le_bytes());
        }
        HirPatternChildRole::RecordField { field }
        | HirPatternChildRole::RecordShorthandLocal { field }
        | HirPatternChildRole::RecordRestLocal { field } => {
            output.extend_from_slice(&field.to_le_bytes());
        }
        HirPatternChildRole::BindingLocal
        | HirPatternChildRole::MutableBindingLocal
        | HirPatternChildRole::VariantPayload
        | HirPatternChildRole::SequenceRestLocal
        | HirPatternChildRole::WholeBindingLocal
        | HirPatternChildRole::NestedPattern
        | HirPatternChildRole::TypedBindingLocal
        | HirPatternChildRole::TypedBindingType => {}
    }
}

/// Canonical transcript bytes for one checked pattern child role.
pub(crate) fn pattern_child_role_transcript_bytes(
    role: HirPatternChildRole,
) -> Result<Vec<u8>, SemanticCoordinateEncodingError> {
    let mut output = MatchSourceWriter::new(Vec::new());
    output.push(pattern_role_tag(role));
    write_pattern_role_payload(&mut output, role);
    output.finish(Ok(()))
}

fn write_len<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    value: usize,
) -> Result<(), SemanticCoordinateEncodingError> {
    let value =
        u64::try_from(value).map_err(|_| SemanticCoordinateEncodingError::LengthOverflow)?;
    output.extend_from_slice(&value.to_le_bytes());
    Ok(())
}

fn write_bytes<W: MatchSourceSink>(
    output: &mut MatchSourceWriter<W>,
    bytes: &[u8],
) -> Result<(), SemanticCoordinateEncodingError> {
    write_len(output, bytes.len())?;
    output.extend_from_slice(bytes);
    Ok(())
}

pub(crate) use arcweft_core::pattern::MatchSourceEncodingError as SemanticCoordinateEncodingError;

impl CanonicalMatchSource for CheckedSemanticPath {
    fn write_source<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.write_canonical_to(output)
    }
}
impl CanonicalMatchSource for StableCheckedValueCoordinate {
    fn write_source<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.write_canonical_to(output)
    }
}
impl CanonicalMatchSource for StablePatternCoordinate {
    fn write_source<W: MatchSourceSink>(
        &self,
        output: &mut MatchSourceWriter<W>,
    ) -> Result<(), SemanticCoordinateEncodingError> {
        self.write_canonical_to(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_function_owner_definition_retains_accepted_root_family() {
        let path = CheckedSemanticPath::new(
            AcceptedSemanticRoot::Declaration(AcceptedDeclarationSemanticId::from_bytes(
                [0x31; 32],
            )),
            [],
        );
        let foreign = CheckedSemanticPath::new(
            AcceptedSemanticRoot::Declaration(AcceptedDeclarationSemanticId::from_bytes(
                [0x32; 32],
            )),
            [],
        );
        let item = CheckedSemanticPath::new(
            AcceptedSemanticRoot::Item(AcceptedItemSemanticId::from_bytes([0x31; 32])),
            [],
        );
        let definition = path.runtime_function_definition().unwrap();
        assert_eq!(
            definition,
            path.clone().runtime_function_definition().unwrap()
        );
        assert_ne!(definition, foreign.runtime_function_definition().unwrap());
        assert_ne!(definition, item.runtime_function_definition().unwrap());
    }

    #[test]
    fn generated_local_origins_separate_structural_owner_and_every_semantic_role() {
        let root = AcceptedSemanticRoot::Declaration(AcceptedDeclarationSemanticId::from_bytes(
            [0x31; 32],
        ));
        let path = CheckedSemanticPath::new(root, []);
        let other = CheckedSemanticPath::new(
            AcceptedSemanticRoot::Declaration(AcceptedDeclarationSemanticId::from_bytes(
                [0x32; 32],
            )),
            [],
        );
        let mut roles = vec![
            CheckedGeneratedLocalRole::ExpressionSource,
            CheckedGeneratedLocalRole::ExpressionResult,
            CheckedGeneratedLocalRole::GuardValue,
            CheckedGeneratedLocalRole::ChoiceAlternative,
            CheckedGeneratedLocalRole::ChoicePredicate,
            CheckedGeneratedLocalRole::ChoiceSelection,
            CheckedGeneratedLocalRole::AwaitPayload,
            CheckedGeneratedLocalRole::TrySuccess,
            CheckedGeneratedLocalRole::TryResidual,
            CheckedGeneratedLocalRole::PipeOperand,
            CheckedGeneratedLocalRole::ExtensionReceiver,
            CheckedGeneratedLocalRole::ExtensionPrefix,
            CheckedGeneratedLocalRole::ScopeCarrier,
            CheckedGeneratedLocalRole::ScopeSuccess,
            CheckedGeneratedLocalRole::ScopeResidual,
            CheckedGeneratedLocalRole::CallOperand { source_ordinal: 0 },
            CheckedGeneratedLocalRole::CallOperand { source_ordinal: 1 },
            CheckedGeneratedLocalRole::DialogueDisplaySource,
        ];
        roles.extend(
            (0..9).map(|index| CheckedGeneratedLocalRole::FormatOperand {
                parameter: arcweft_core::value::RuntimeFmtParameterId::from_index(index).unwrap(),
            }),
        );
        let origins = roles
            .iter()
            .map(|role| path.runtime_generated_local_origin(*role).unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            origins.len(),
            roles.len(),
            "all distinct roles and source rows retain distinct origins"
        );
        for role in roles {
            let origin = path.runtime_generated_local_origin(role).unwrap();
            assert_eq!(
                origin,
                path.clone().runtime_generated_local_origin(role).unwrap()
            );
            assert_ne!(origin, other.runtime_generated_local_origin(role).unwrap());
        }
    }

    #[test]
    fn binding_digest_commits_the_accepted_root_family() {
        let declaration = StableCheckedBindingCoordinate::new(CheckedSemanticPath::new(
            AcceptedSemanticRoot::Declaration(AcceptedDeclarationSemanticId::from_bytes(
                [0xa5; 32],
            )),
            [],
        ));
        let item = StableCheckedBindingCoordinate::new(CheckedSemanticPath::new(
            AcceptedSemanticRoot::Item(AcceptedItemSemanticId::from_bytes([0xa5; 32])),
            [],
        ));
        assert_eq!(declaration.root().as_bytes(), item.root().as_bytes());
        assert_ne!(
            declaration.semantic_digest().unwrap(),
            item.semantic_digest().unwrap()
        );
        assert_eq!(
            declaration.semantic_digest().unwrap(),
            declaration.clone().semantic_digest().unwrap()
        );
    }

    #[test]
    fn roots_with_the_same_digest_keep_distinct_canonical_tags() {
        let declaration = AcceptedSemanticRoot::Declaration(
            AcceptedDeclarationSemanticId::from_bytes([0xa5; 32]),
        );
        let item = AcceptedSemanticRoot::Item(AcceptedItemSemanticId::from_bytes([0xa5; 32]));
        assert_eq!(declaration.as_bytes(), item.as_bytes());
        assert_eq!(declaration.tag(), 0x00);
        assert_eq!(item.tag(), 0x01);
        let declaration_path = CheckedSemanticPath::new(declaration, []);
        let item_path = CheckedSemanticPath::new(item, []);
        let declaration_bytes = declaration_path.canonical_bytes().unwrap();
        let item_bytes = item_path.canonical_bytes().unwrap();
        assert_ne!(declaration_bytes, item_bytes);
        assert_eq!(declaration_bytes[0], 0x00);
        assert_eq!(item_bytes[0], 0x01);
    }

    #[test]
    fn content_fragment_digest_commits_owner_and_typed_nested_path() {
        let root = AcceptedSemanticRoot::Declaration(AcceptedDeclarationSemanticId::from_bytes(
            [0x5a; 32],
        ));
        let owner = StableCheckedValueCoordinate::Expression(CheckedSemanticPath::new(root, []));
        let fragment = StableCheckedContentFragmentCoordinate::root(owner.clone());
        let repeated = StableCheckedContentFragmentCoordinate::root(owner);
        let first_child = fragment.try_child(0).expect("first nested fragment");
        let second_child = fragment.try_child(1).expect("second nested fragment");
        let grandchild = first_child
            .try_child(0)
            .expect("nested grandchild fragment");

        assert_eq!(
            fragment.semantic_digest().expect("root fragment digest"),
            repeated.semantic_digest().expect("repeated root digest")
        );
        assert_ne!(
            fragment.semantic_digest().expect("root fragment digest"),
            first_child.semantic_digest().expect("first child digest")
        );
        assert_ne!(
            first_child.semantic_digest().expect("first child digest"),
            second_child.semantic_digest().expect("second child digest")
        );
        assert_ne!(
            first_child.semantic_digest().expect("first child digest"),
            grandchild.semantic_digest().expect("grandchild digest")
        );
        assert!(fragment.path().segments().is_empty());
        assert_eq!(first_child.path().segments()[0].content_result_ordinal(), 0);
    }

    #[test]
    fn content_fragment_digest_separates_expression_and_binding_owners() {
        let root = AcceptedSemanticRoot::Item(AcceptedItemSemanticId::from_bytes([0x33; 32]));
        let path = CheckedSemanticPath::new(root, []);
        let expression = StableCheckedContentFragmentCoordinate::root(
            StableCheckedValueCoordinate::Expression(path.clone()),
        );
        let binding = StableCheckedContentFragmentCoordinate::root(
            StableCheckedValueCoordinate::Binding(StableCheckedBindingCoordinate::new(path)),
        );

        assert_ne!(
            expression.semantic_digest().expect("expression digest"),
            binding.semantic_digest().expect("binding digest")
        );
    }

    #[test]
    fn compact_numeric_value_coordinates_commit_parent_role_and_element_ordinal() {
        let root = AcceptedSemanticRoot::Item(AcceptedItemSemanticId::from_bytes([0x34; 32]));
        let path = CheckedSemanticPath::new(root, []);
        let expression = StableCheckedValueCoordinate::Expression(path.clone());
        let first = StableCheckedValueCoordinate::CompactNumericElement {
            sequence: path.clone(),
            ordinal: 0,
        };
        let second = StableCheckedValueCoordinate::CompactNumericElement {
            sequence: path.clone(),
            ordinal: 1,
        };
        assert_ne!(
            first.canonical_bytes().unwrap(),
            expression.canonical_bytes().unwrap()
        );
        assert_ne!(
            first.canonical_bytes().unwrap(),
            second.canonical_bytes().unwrap()
        );
        let other = StableCheckedValueCoordinate::CompactNumericElement {
            sequence: CheckedSemanticPath::new(
                AcceptedSemanticRoot::Item(AcceptedItemSemanticId::from_bytes([0x35; 32])),
                [],
            ),
            ordinal: 0,
        };
        assert_ne!(
            first.canonical_bytes().unwrap(),
            other.canonical_bytes().unwrap()
        );
        assert_eq!(first.canonical_bytes().unwrap()[0], 2);
        assert_eq!(
            &first.canonical_bytes().unwrap()[first.canonical_bytes().unwrap().len() - 4..],
            &0u32.to_le_bytes()
        );
    }
}
