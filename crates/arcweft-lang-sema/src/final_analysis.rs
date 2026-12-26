//! Generation-bound semantic authority for the final arena HIR.
//!
//! The public report in this module is intentionally assembled from typed
//! semantic passes and published only after every live final-HIR owner has one
//! checked fact.  It does not retain a detached syntax tree, source ranges as
//! identities, a linked `HirModule`, or positional sidecar evidence.

use crate::{
    assertion::{AssertionBuildProfile, AssertionContext},
    callable::{
        CallAnalysisOutcome, CallCalleeClassificationFact, CallTargetFacts,
        CallableArgumentSlotIndex, CallableCandidateId, CallableDiagnosticSubject,
        CheckedCallArgumentSlotSource, CheckedCallCalleeExecution, CheckedCallResult,
        CheckedCallableCatalog, ResolvedCallable, ResolvedCallableOrigin,
    },
    checked_rich_text::CheckedRichTextReport,
    effects::EffectSet,
    env::identity::EnvironmentBindingId,
    nominal::TypeResolutionReport,
    types::{
        CharacterDialogueCharacterType, CharacterDialogueType, GenericParameterOwnerId,
        GenericTypeParameterId, SemanticTypeDigest, TypeKind,
    },
};
use arcweft_character::id::CharacterId;
use arcweft_id::{
    DeclarationIdentityFamily, PublicId,
    dialogue::{DialogueLineId, DialogueTextKey},
};
use arcweft_lang_hir::{
    expr::{HirCallArgumentOrdinal, HirExprKind},
    identity::{CaptureId, ExprId, HirModuleId, ItemId, LocalId, PatternId, StmtId, TypeId},
    item::{HirFlowIdentity, HirItemFamily, HirItemKind},
    leaf::{HirIdRef, HirLiteral},
    module::HirModule,
    pattern::HirPatternKind,
    project::HirAnalysisProjectView,
    symbol::{
        CallableDeclarationKey, CallableDeclarationOwner, ProjectSymbolTable,
        nominal::{ProjectNominalBody, ProjectNominalDeclaration, ProjectNominalDeclarationId},
    },
};
use arcweft_lang_syntax::assertion::AssertionMode;

mod accounting;
mod analyzer;
mod canonical_literal;
mod const_blocks;
pub use const_blocks::{CheckedConstBlock, ConstAdmissionError};
mod contracts;
pub use contracts::{
    CheckedCallableContracts, CheckedContractCatalog, CheckedContractClause, ContractDisposition,
    ContractPhase, EntrySnapshot,
};
mod declaration_defaults;
pub use declaration_defaults::FinalDeclarationDefaultConstraintFailure;
mod error;
mod execution_context;
mod execution_plan;
mod execution_regions;
pub use execution_regions::{
    CheckedExecutionBodyOwner, CheckedExecutionOperation, CheckedExecutionRegion,
};
mod deterministic_program;
mod entity_pattern;
mod entity_value;
mod environment_callable_value;
pub use entity_pattern::{CheckedEntityPatternProjection, CheckedEntityPatternProjectionError};
pub use entity_value::{CheckedEntityValueProjection, CheckedEntityValueProjectionError};
pub use environment_callable_value::{
    CheckedExternalCallableApplicationProjection, CheckedExternalCallableValueProjection,
    CheckedExternalCallableValueProjectionError,
};
mod execution_inputs;
mod flow_execution;
pub use deterministic_program::{
    CheckedDeterministicProgram, CheckedProgramAdmissionError, CompilerLocalViewMatchCatalogError,
    CompilerLocalViewMatchCatalogRow,
};
pub use flow_execution::CheckedFlowExecutionDefinition;
mod free_capture;
pub use free_capture::CheckedLocalUseSite;
pub(crate) use model::CheckedRecordFieldSlot;
mod choice_identity;
mod completion;
mod fx_application;
mod input;
mod local_use;
mod match_coverage;
mod match_edges;
mod match_transaction;
mod model;
mod nominal_schema;
mod nominal_semantic;
mod owner_bound_resolution;
mod prepared;
mod record_invariants;
mod recovery_diagnostics;
mod report;
mod semantic_shapes;
mod semantic_transcript;
mod statement_effects;
mod statement_seal;
mod transcript_writer;
mod type_rules;
mod type_seal;
mod validation;

pub use crate::callable::CharacterDialoguePatchContext;
pub use crate::callable::{
    CallableInstantiationDigest, CheckedCallableJoin, CheckedCallableJoinDigest,
    CheckedCallableJoinError, IntrinsicCallableCandidateTag,
};
pub use crate::checked_compile_time::{
    CheckedCompileTimeScalar, CheckedCompileTimeScalarEnum, CheckedCompileTimeScalarEnumCase,
    CheckedCompileTimeScalarEnumValue, CheckedCompileTimeScalarKind,
};
pub use crate::checked_text_proxy::{
    CheckedTextProxyApplication, CheckedTextProxyApplicationField,
    CheckedTextProxyApplicationMetadata, CheckedTextProxyApplicationSemanticDigest,
    CheckedTextProxyApplicationValue, CheckedTextProxyApplicationView,
    CheckedTextProxyAttributeFamily, CheckedTextProxyAttributeOrigin, CheckedTextProxyCatalog,
    CheckedTextProxyDefinition, CheckedTextProxyDefinitionDigest,
    CheckedTextProxyDefinitionDigestError, CheckedTextProxyDefinitionId,
    CheckedTextProxyFieldDefault, CheckedTextProxyFieldDefinition, CheckedTextProxyMetadataDefault,
    CheckedTextProxyMetadataDefaults, CheckedTextProxyValueOrigin, CompileTimeScalarReductionError,
    TextProxyDeclarationDiagnostic, TextProxyDeclarationDiagnosticCause,
    TextProxyDefaultExpectation, TextProxyMetadataRole,
};
pub(crate) use accounting::{
    CandidateExpectedType, PhysicalArgumentEvaluationKind, PhysicalCandidateArgument,
    PhysicalCandidateArgumentEvaluation,
};
pub use accounting::{FinalSemanticAnalysisControl, FinalSemanticAnalysisWork};
pub use analyzer::{FinalSemanticCatalogs, analyze_final_project};
pub(crate) use analyzer::{
    PreparedEntryIngressSeal, PreparedExecutableIngressFacts, PreparedExecutableIngressSeal,
    PreparedStatementIngressSeal,
};
pub use error::{
    CallableEffectClosureError, CallableValueTypePreparationError,
    CandidateFactTransactionViolation, EffectContribution, EffectContributionKind,
    ExpressionTypeMismatch, FinalCallConstraintFailure, FinalCallFrameInvariant,
    FinalCallSealFailure, FinalCallSealLocation, FinalSemanticAnalysisError,
    FinalSemanticProjectError, RecursiveCallableContractEdge, SemanticFactFamily,
    SourceTypeRetentionFailure,
};
pub use execution_context::{
    CheckedClosedExecutionContext, CheckedExecutionContextError, CheckedExecutionEnvironment,
    CheckedExecutionSource,
};
pub use execution_inputs::{
    CheckedExecutionCoordinate, CheckedExecutionDefinitionIdentity, CheckedExecutionInput,
    CheckedExecutionInputAbi, CheckedExecutionInputRole, CheckedExecutionInputUse,
    CheckedExecutionMatchSelection, CheckedExecutionParameter, CheckedExecutionParameterIdentity,
    CheckedExecutionParameterOrigin, CheckedExecutionSyntheticUse,
};
pub use fx_application::{
    CheckedContentFxApplication, CheckedContentFxBinding, CheckedFxApplicationOrdinal,
    CheckedFxApplicationSemanticDigest, CheckedFxArgument, CheckedFxBindingDecision, CheckedFxBody,
    CheckedFxBodyCall, CheckedFxConstant, CheckedFxConstructorArgument,
    CheckedFxConstructorArgumentValue, CheckedFxConstructorCall, CheckedFxDefinition,
    CheckedFxDefinitionCatalog, CheckedFxDefinitionCatalogError, CheckedFxDefinitionRef,
    CheckedFxDefinitionSealError, CheckedFxGraphExpression, CheckedFxSourceParameter,
    CheckedFxSymbolicValue, CheckedProjectFxDefinition, CheckedSymbolicFxBinding,
    CheckedViewFxApplication, CheckedViewFxBinding, CheckedViewValueInput, CheckedViewValueProgram,
    CheckedViewValueProgramSealError, SealedFxEdgePlanError,
};
pub(crate) use input::FinalSemanticAnalysisInput;
pub use local_use::{
    CheckedDisplacedField, CheckedIngressParameterCoordinate, CheckedLocalAccess,
    CheckedLocalCopyEvidence, CheckedLocalCopyIngressOwner, CheckedLocalCopyRequirement,
    CheckedLocalPlaceAccess, CheckedLocalPlaceMode, CheckedLocalReadMode, CheckedLocalUseAuthority,
    CheckedLocalUseCatalog, CheckedLocalUseError, CheckedLocalUseInstanceCatalog,
    CheckedLocalUseInstanceIdentity, CheckedLocalUseInstantiation, CheckedLocalValueTransfer,
    CheckedPlaceDisplacement, CheckedPlaceInitialization, CheckedSyntheticCopyRequirement,
    CheckedSyntheticUse, CheckedSyntheticUseOwner, CheckedTypeCopyCapability,
};
pub use match_coverage::{
    CheckedMatchCoverage, CheckedMatchLimitKind, CheckedMatchLimits, CheckedPatternCoordinateStep,
    CheckedPatternCoordinateView, CheckedUnreachablePattern, CheckedUnreachableReason,
    StableMatchArmCoordinate,
};
pub use match_edges::{
    CheckedChildEdgeError, CheckedExpressionChildEdge, CheckedExpressionEdgeError,
    CheckedExpressionEdgeFact, CheckedNestedEvidenceRole, NestedPathEvidence,
};
pub(crate) use model::CheckedImplicitCallableIdentityEvidence;
pub(crate) use model::CheckedMatchRef;
pub use model::{
    CharacterDialogueFieldCoordinate, CheckedAssertionDisposition, CheckedAssignment, CheckedAwait,
    CheckedAwaitPendingObserver, CheckedBinding, CheckedBindingRole, CheckedCallableBoundary,
    CheckedCallableDeclarationBoundary, CheckedCaptureAuthorityViolation, CheckedCarrierBlock,
    CheckedCharacterDialogueFactory, CheckedCharacterDialoguePatch,
    CheckedCharacterDialoguePatchField, CheckedCharacterDialogueReconfigure,
    CheckedCharacterDialogueTarget, CheckedChoice, CheckedChoicePlan, CheckedChoicePlanItem,
    CheckedChoicePlanKey, CheckedClosure, CheckedCompileTimeCallee,
    CheckedCompileTimeScalarExpression, CheckedCompileTimeValue, CheckedCompileTimeVector,
    CheckedContentApplication, CheckedContentApplicationEdges, CheckedCoverageDomainDigest,
    CheckedDefer, CheckedDialogueEffectOperation, CheckedDialogueEffectPlan,
    CheckedDialogueEffectSite, CheckedDialogueEffectSiteOrdinal, CheckedDialogueEffectTrigger,
    CheckedDropFade, CheckedDropFadeOperand, CheckedDropInvocation, CheckedDropPolicySource,
    CheckedEffectField, CheckedEntryReference, CheckedEvaluatedEffect,
    CheckedEvaluatedEffectOperand, CheckedEvaluatedEffectOperation,
    CheckedEvaluatedEffectReference, CheckedEvaluatedEffectRole, CheckedExecutableCapture,
    CheckedExecutableControlRole, CheckedExplicitDropPolicy, CheckedExpression,
    CheckedExpressionBoundary, CheckedExpressionCallCallee, CheckedExpressionExecutionPlan,
    CheckedExpressionRecordField, CheckedExpressionResolution, CheckedExpressionResult,
    CheckedExpressionSemanticDigest, CheckedFieldAccess, CheckedFieldReceiver,
    CheckedFieldSelection, CheckedFunctionExecution, CheckedFunctionSiteBoundary,
    CheckedImplicitCallable, CheckedImplicitCallableBody, CheckedImplicitCallableIdentity,
    CheckedImplicitCapture, CheckedImplicitCaptureOccurrence, CheckedImplicitParameter,
    CheckedImplicitParameterOccurrence, CheckedImportedProjectEntity, CheckedIncludeFlowTarget,
    CheckedItem, CheckedItemRole, CheckedIteration, CheckedMatchArmFact, CheckedMatchFact,
    CheckedMatchSemanticDigest, CheckedMethodSelection, CheckedNonValueExpressionResult,
    CheckedOrdinaryFunctionEmission, CheckedPatchOperation, CheckedPattern,
    CheckedPatternResolution, CheckedPatternSemanticDigest, CheckedPipe,
    CheckedPipeBindingIdentity, CheckedPipeLeft, CheckedPipeLeftOccurrence, CheckedPlace,
    CheckedProjectCallable, CheckedProjectItem, CheckedProjectItemOwner, CheckedProjectNominal,
    CheckedProjectNominalInstantiationError, CheckedRecordBindingSource,
    CheckedRecordExpressionSource, CheckedRecordPattern, CheckedRecordPatternField,
    CheckedRecordPatternOwner, CheckedRecordPatternRest, CheckedRecordPatternSource,
    CheckedRecordPatternSourceRef, CheckedRecordValueSource, CheckedRegistryAddress,
    CheckedRegistryDrop, CheckedRegistryRead, CheckedRegistryWrite, CheckedRuntimeCallDisposition,
    CheckedRuntimeValueDisposition, CheckedScopeIdentity, CheckedSelectBranchHead,
    CheckedSelectResolution, CheckedSelectStatement, CheckedSelectStatementView, CheckedStageLook,
    CheckedStatement, CheckedStatementPayload, CheckedStructuralExecutionReason,
    CheckedStyleDuration, CheckedStyleDurationError, CheckedStyleEnvironmentTest,
    CheckedStyleNumber, CheckedStyleNumberError, CheckedStyleOperand, CheckedStyleTokenReference,
    CheckedSuspensionRole, CheckedSuspensionStatement, CheckedThread, CheckedTraitConformance,
    CheckedTraitIdentity, CheckedTrigger, CheckedTriggerView, CheckedTry, CheckedTryBoundary,
    CheckedTryBoundaryOwner, CheckedTryCarrier, CheckedTryOperand,
    CheckedTryOperandAuthorityViolation, CheckedTypeSelection, CheckedTypeValue,
    CheckedTypedBinding, CheckedTypedExpressionResult, CheckedUnsafeAudit, CheckedValueResolution,
    CheckedVariantCase, CheckedVariantOwner, CheckedVariantOwnerError, CheckedVariantOwnerKind,
    CheckedVariantResolution, CheckedViewCall, CheckedViewContainerBody,
    CheckedViewElementArgument, CheckedViewElementCall, ChoiceAction, ChoiceRoute, ChoiceRoutes,
    PostfixBracketResolution, RegisteredSemanticValueId,
};
pub use model::{
    CheckedLifetimeOutlives, CheckedLifetimePromotion, CheckedLifetimePromotionAuthorization,
};
pub(crate) use nominal_schema::RuntimeNominalProjectionSeal;
pub use nominal_schema::{
    NominalProjectionLimitKind, NominalSchemaPath, NominalSchemaPathStep,
    NominalSchemaProjectionError, RuntimeAcceptedRustNominalKind,
    RuntimeAcceptedRustNominalProjection, RuntimeNominalGraphProjectionError,
    RuntimeNominalGraphProjectionLimitKind, RuntimeNominalGraphProjectionLimits,
    RuntimeProjectFieldProjection, RuntimeProjectNominalKind, RuntimeProjectNominalProjection,
    RuntimeProjectVariantCaseProjection,
};
pub(crate) use nominal_semantic::{
    ProjectNominalSemanticCatalog, ProjectNominalSemanticDefinition,
};
pub(crate) use prepared::InitializerBindingProjection;
#[cfg(test)]
pub(crate) use prepared::PreparedResolvedExpression;
pub(crate) use prepared::{
    PreparedAssignmentStatement, PreparedCompileTimeScalarExpression, PreparedEntryExpression,
    PreparedEntryReference, PreparedEventScrutineeProof, PreparedExpressionFact,
    PreparedExpressionShell, PreparedImplicitCallableBody, PreparedIncludeFlowProof,
    PreparedMethodExpression, PreparedOwnerBoundExpression, PreparedOwnerBoundResolution,
    PreparedPatternFact, PreparedProjectFieldExpression, PreparedProjectNominalTypeValueExpression,
    PreparedProjectRecordExpression, PreparedProjectRecordExpressionField, PreparedRecordPattern,
    PreparedRecordPatternField, PreparedRecordPatternFieldCoordinate, PreparedRecordPatternOwner,
    PreparedRecordPatternRest, PreparedRecordPatternSource, PreparedRecordValueSource,
    PreparedSelectBranchHeadProof, PreparedSelectScrutineeProof, PreparedStatementPayload,
    PreparedStatementScrutineeProof, PreparedTriggerScrutineeProof, PreparedTryBoundary,
    PreparedVariantCaseSeed, PreparedVariantExpression, PreparedVariantOwnerSeed,
    PreparedVariantPattern,
};
pub(crate) use prepared::{
    PreparedContentApplication, PreparedContentEmission, PreparedDialogueApplication,
    PreparedDialogueEffectPlan, PreparedDialogueEffectSite, PreparedEvaluatedEffect,
};
pub use recovery_diagnostics::{
    CallableTailRecoveryDiagnostic, CallableTailRecoveryProjectionError,
    project_callable_tail_recovery_diagnostics,
};
pub use report::{
    CheckedCallExecutionCallee, CheckedClosureCaptureOrigin,
    CheckedExecutableRuntimeExpressionFactFamily, CheckedExecutableRuntimeExpressionFactOwner,
    CheckedExecutableRuntimeFactPartition, CheckedExecutableRuntimePatternFactFamily,
    CheckedExecutableRuntimePatternFactOwner, CheckedExecutableRuntimeStatementFactFamily,
    CheckedExecutableRuntimeStatementFactOwner, CheckedExecutableRuntimeTypeFactOwner,
    CheckedExpressionExecution, CheckedImplicitCallableCaptureOrigin,
    CheckedSemanticValueProjection, FinalAnalysisClosureExecution,
    FinalAnalysisExecutionProjection, FinalAnalysisExecutionProjectionError,
    FinalAnalysisImplicitCallableBody, FinalAnalysisImplicitCallableDefinition,
    FinalAnalysisImplicitCallableView, FinalAnalysisPipeView, FinalAnalysisTryView,
    FinalSemanticAnalysis,
};
pub(crate) use semantic_shapes::AcceptedSemanticShapeCatalog;
pub(crate) use semantic_transcript::write_len;
pub use semantic_transcript::{
    CheckedBodySemanticDigest, CheckedGuardSemantic, CheckedMatch, CheckedMatchArm,
    CheckedMatchArmResult, CheckedMatchBinding, CheckedMatchDefinition,
    CheckedMatchSequencePartition, CheckedMatchVariantFieldList, CheckedMatchVariantFieldRef,
    CheckedMatchVariantPayloadView, CheckedMatchWitness, CheckedMatchWitnessKind,
    CheckedMatchWitnessList, CheckedMatchWitnessRef, CheckedMatchWitnessView,
    CheckedSemanticTranscriptError, CheckedStatementSemanticDigest, MatchSemanticTranscript,
};
pub(crate) use transcript_writer::{
    CheckedTranscriptByteBudget, TranscriptHasher, TranscriptWriteError,
};
pub use type_rules::CheckedInteger;

#[cfg(test)]
pub(crate) mod tests;
