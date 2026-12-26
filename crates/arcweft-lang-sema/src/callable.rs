//! Typed callable identities, schemas, catalogs, and semantic query results.
//!
//! This module owns the common in-memory contract used by accepted-world
//! registration, type checking, and semantic call queries. It intentionally
//! exposes immutable read models while keeping catalog construction and
//! resolver mutation crate-private.

mod application;
mod arguments;
mod builder;
mod catalog;
mod checked_application;
mod checked_catalog;
mod constraints;
mod continuation;
mod dialogue;
mod digest;
mod error;
mod facts;
mod identity;
mod join;
mod limits;
mod nominal_signature;
mod presentation;
mod projection;
mod publication;
mod resolver;
mod runtime_target;
pub use runtime_target::RuntimeCallableProjectionError;
mod schema;
mod specialization;
mod view_modifier;

pub use catalog::{
    CheckedRustFieldDefaultProgram, RegisteredRustFieldDefaultProgram, RustFieldDefaultBindingError,
};

pub use crate::types::{CheckedConstraintContainerConstructor, CheckedConstraintSourceProjection};
pub use crate::types::{StandardTransform, TransformOperation};
pub(crate) use application::{
    CompletedCallResult, DetachedPreparedCallableApplication, PreparedCallApplicationFailure,
    PreparedCallResult, PreparedCallableApplication, PreparedCallableApplicationReplayMismatch,
    PreparedCallableEffectProjection, SelectedCallableApplication, SelectedContinuation,
};
pub use arcweft_presentation::fx::FxSourceConstructor;
pub use arguments::CallableParameterCoordinate;
pub(crate) use arguments::{
    CallableRestContainerPolicy, MappedCallArgumentPassing, MappedCallArgumentSlot,
    PreparedArgumentSourceProjection, PreparedCallArgumentMapping,
    PreparedDialogueApplicationMetadataArgument, PreparedDialogueApplicationMetadataEvidence,
    PreparedDialogueApplicationMetadataInventory, map_call_arguments,
};
pub(crate) use builder::{RegisteredCallableCatalogBuilder, project_callable_attached_content};
pub use catalog::{
    CallableAccess, CallableRecord, CatalogCallableEntry, EnvironmentCallableCatalog,
    EnvironmentDeclarationOrdinal, EquivalentCallableSource, NonEmptyCallableSet,
    ProjectCallableCatalog, RegisteredCallableCatalog, RegisteredProjectModuleCallables,
};
pub use checked_application::{
    CallableParameterAlternativeIndex, CheckedCallApplication, CheckedCallApplicationCore,
    CheckedCallApplicationCoreDigest, CheckedCallApplicationDigest, CheckedCallApplicationSite,
    CheckedCallArgumentPassing, CheckedCallAttachedContentOperand,
    CheckedCallAttachedContentSource, CheckedCallCalleeExecution,
    CheckedCallCandidateInventoryDigest, CheckedCallConsumerAdmission,
    CheckedCallContextualReceiverKind, CheckedCallContinuation, CheckedCallContinuationDigest,
    CheckedCallExecutionArgument, CheckedCallExecutionProjection, CheckedCallExecutionSlot,
    CheckedCallExecutionSource, CheckedCallOperandDestination, CheckedCallReceiverProjection,
    CheckedCallRequestRoleIdentity, CheckedCallResult, CheckedCallRuntimeOperand,
    CheckedCallSemanticOperand, CheckedCallSemanticOperandSource, CheckedCallSemanticSelection,
    CheckedCandidateIndex, CheckedCandidateInventory, CheckedCapacityMethodIdentity,
    CheckedCapacityOperation, CheckedCaptureMode, CheckedCaptureSignatureRow,
    CheckedContentCallableCoordinate, CheckedDeferredContinuationConstParameter,
    CheckedDeferredContinuationParameter, CheckedDialogueCallableIdentity,
    CheckedDomainMethodIdentity, CheckedFmtCall, CheckedFmtFailurePolicy,
    CheckedFunctionValueIdentity, CheckedLanguageCallableIdentity, CheckedLexicalCallableIdentity,
    FrozenCallTypeSolution, FrozenCallTypeSolutionDigest, ResolvedCallable,
    ResolvedCallableAuthority, ResolvedCallableBase, ResolvedCallableBaseInstantiation,
    ResolvedCallableDigest, ResolvedCallableIssuerEvidence, ResolvedCallableOrigin,
    ResolvedCallableStableIdentity, ResolvedCallableState, ResolvedDialogueCalleeIdentity,
};
pub(crate) use checked_application::{
    CheckedCallApplicationCoreSeal, CheckedCallConsumerAdmissionSeal,
    CheckedCallExecutionArgumentSeal, CheckedCallExecutionProjectionSeal,
    CheckedCallExecutionSlotSeal, CheckedCallSemanticOperandSeal, CheckedCaptureSignatureSeal,
    PreparedCandidateIndex, ResolvedCallableBaseSeal, ResolvedCallableCheckedDefinition,
    ResolvedCallableStableIdentitySeal, checked_view_fx_runtime_parameter,
    is_contextual_capability_type,
};
pub use checked_catalog::{
    CallableEffectContract, CallableInterfaceDigest, CheckedCallableAttachedContentParameter,
    CheckedCallableCatalog, CheckedCallableCatalogGeneration, CheckedCallableCatalogOrigin,
    CheckedCallableEffects, CheckedCallableExecution, CheckedCallableFacts,
    CheckedCallableLookupError, CheckedCallableParameterContract,
    CheckedCallableParameterContractError, CheckedCallableSourceCategory, CheckedCallableSourceKey,
    CheckedClosureExecution, CheckedConstraintSourceOwnerError, CheckedDeclarationDefault,
    CheckedDeclarationDefaultCapture, CheckedDeclarationDefaultCaptureLocal,
    CheckedDeclarationDefaultExpressionDigest, CheckedMethodLookup, EffectClauseSource,
    EffectContractBuildError, EffectContractOrigin, EffectContractSource, EffectItemSource,
    EffectPermission,
};
pub(crate) use checked_catalog::{
    CheckedCallableAuthorityLease, CheckedCallableCatalogBuildError, CheckedCallableCatalogBuilder,
    CheckedConstraintSourceOwner,
};
pub(crate) use constraints::{
    CandidateConstraintDriver, CandidateConstraintDriverStartFailure,
    CandidateConstraintEffectAccess, CandidateConstraintSourceContext, CandidateConstraintWorkLoan,
    CandidateConstraintWorkSession, FunctionSpecializationFailure, PreparedSourceConstraintGroup,
    ProbeCheckpointDisposition, SealedBranchComparisonFailure, SourceCallbackFailure,
    SourceCheckpointFailure, TypeConstraintClient,
};
pub(crate) use continuation::{
    CallConstraintInvariant, CallableConstraintApplication, EnclosingGenericParameterScope,
    PreparedApplicationResult, PreparedApplicationResultEffect, PreparedCallContinuationAuthority,
    PreparedCallContinuationRef, PreparedCallGraph, PreparedCallGraphCheckpoint,
    PreparedCallGraphDelta, PreparedCallGraphIngress, PreparedCallGraphMutationFailure,
    PreparedCallGraphReplayMismatch, PreparedCallGraphSealAuthority, PreparedCallGraphSealNodeKey,
    PreparedCallGraphSealPayload, PreparedCallGraphSelectedNode, PreparedCallGraphSiteState,
    PreparedCallPrefixPayload, PreparedCallPrefixReplayMismatch, PreparedCallResultRef,
    PreparedCallSiteDelivery, PreparedCallableEffectDeclarations,
    PreparedCallableEffectProjectionSite, PreparedCallableEffectView,
    PreparedCallableValueTypeFailure, PreparedChildConstraintInitialization,
    PreparedConstraintInitialization,
};
pub use continuation::{
    CheckedAttachedContentApplicationFamily, CheckedCallSite, PreparedCallGraphInvariant,
};
pub use dialogue::{
    CharacterDialoguePatchContext, DialogueCallableId, DialogueCallableResultContext,
    DialogueCalleeIdentity, DialogueSchemaContext,
};
pub use digest::{
    CallableSignatureSchemaDigest, EnvironmentCallablePublicationDigest,
    RegisteredCallableCatalogDigest,
};
pub use error::{
    CallableBuildLimitError, CallableCatalogBuildError, CallableCatalogError,
    CallableDiagnosticCode, CallableDocumentationError, CallableFamilyInvariantCode,
    CallableIdentityError, CallableIndexKind, CallablePathError, CallablePublicationError,
    CallableQueryLimitError, CallableScalarError, CallableScalarKind, CallableSchemaError,
    CallableSourceError, CorruptCallableCatalogReason, ResolveCallError, RustProvenanceError,
    RustProvenanceField, SemanticSignatureError, SignatureLimitExceeded, SignatureLimitKind,
    SignatureWorkKind,
};
pub(crate) use facts::CallTargetFactsInput;
pub use facts::{
    CallAnalysisOutcome, CallCalleeClassificationFact, CallPoison, CallTargetFacts,
    CallableDiagnostic, CallableDiagnosticRelated, CallableDiagnosticSeverity,
    CallableDiagnosticSubject, CheckedAmbiguousCallEvidence, CheckedCallArgumentSlotSource,
    CheckedNonCallableEvidence, CheckedRejectedCallEvidence, SemanticAttachedContentParameter,
    SemanticParameter, SemanticParameterGroup, SemanticSignature, SemanticSignatureHelp,
    SemanticSignatureIndex, SemanticSignatureRecovery, SemanticSignatureSurface,
};
pub(crate) use identity::StdFloatMember;
pub use identity::{
    ActionCallableId, AdapterPackageId, AgentIntrinsicSignatureId, BuiltinCallableId,
    CallableArgumentSlotIndex, CallableAuthorityRank, CallableCandidateId, CallableFamily,
    CallableGroupIndex, CallableLookupKey, CallableName, CallableOverloadIndex,
    CallableParameterIndex, CallablePath, CallableProviderId, CapabilityCallableId,
    CapacityMethodId, CatalogCallableDispatch, CheckedCallableContext, CheckedCallableDeclaration,
    CheckedCallableDigest, CheckedCallableId, CheckedCallableIdentityError, CheckedClosureDigest,
    CheckedClosureId, CheckedEffectCallableId, CollectionMethodId, ContentCallableIdentity,
    DetachedCallableDeclarationId, DomainMethodId, DropCallableId, EnumVariantSignatureId,
    EnvironmentCallableDigest, EnvironmentCallableId, EnvironmentCallableKind,
    EnvironmentCallableOwner, FloatFormat, FmtParameterId, FunctionValueOrdinal,
    FunctionValueSignatureId, IntegerMethodId, LanguageCallableFamily, LanguageDocumentationFamily,
    LineContextMethodId, LineScheduleCallableId, LocalCallableId, MathCallableId,
    OptionConstructorKind, PresentationHandleMethodId, ProbeComparisonId, ProbeComparisonOperator,
    ProjectCallablePath, ProjectNameBinding, PromotionCallableId, ReceiverMethodKey,
    RecordConstructorSignatureId, ReductionConstructorKind, ResultConstructorKind, RustItemPath,
    STANDARD_TRAIT_CATALOG_VERSION, StageMethodId, StandardCallableDeclarationId,
    StandardEnvironmentId, StandardTraitCatalogVersion, StdFloatCallableId, StdFloatConstant,
    StdFloatOperation, VectorDimensions,
};
pub(crate) use identity::{CallableReceiverAccess, resolve_fx_source_constructor};
pub use join::{
    CallableInstantiationDigest, CallableReceiverMode, CheckedCallableArgument,
    CheckedCallableArgumentSlot, CheckedCallableJoin, CheckedCallableJoinDigest,
    CheckedCallableJoinError, CheckedProjectContinuationRuntimeAbi,
    CheckedProjectFunctionCallableAttached, CheckedProjectFunctionCallableOrigin,
    CheckedProjectFunctionCallableParameter, CheckedProjectFunctionCallableRetainedParameter,
    CheckedProjectFunctionCallableSource, CheckedProjectFunctionCallableSourceDigest,
    CheckedProjectFunctionInstanceProjectionError, CheckedProjectFunctionInstanceSolution,
    CheckedProjectFunctionParameterMaterialization, CheckedProjectFunctionProjectionFailure,
    CheckedProjectFunctionRootRuntimeSelection, CheckedProjectFunctionRuntimeInput,
    CheckedProjectFunctionRuntimeOutcome, CheckedProjectFunctionRuntimeSelection,
    CheckedProjectFunctionRuntimeSelectionError, CheckedProjectFunctionSpecialization,
    CheckedProjectFunctionSpecializationTarget, IntrinsicCallableCandidateTag,
};
pub(crate) use join::{
    CheckedCallableJoinTranscriptDigest, select_project_callable_runtime,
    select_project_function_root_runtime, select_project_function_value_runtime,
    validate_selected_application,
};
pub use limits::{
    CallResolverAccountingReport, CallableLimits, PRODUCTION_CALLABLE_LIMITS,
    PRODUCTION_SIGNATURE_LIMITS, SignatureAccountingError, SignatureQueryLimits,
    SignatureQueryProjectionWork, SignatureQueryResolutionWork, SignatureQuerySearchWork,
    SignatureQueryWorkReport, SignatureWorkReport,
};
pub(crate) use limits::{
    CandidateConstraintSessionStartFailure, ResolverWork, RetainedResolverWork,
    SignatureQueryWorkMeter,
};
pub(crate) use nominal_signature::associated_scope_for;
pub(crate) use presentation::PresentationArgumentValuePolicy;
pub use presentation::{
    PresentationArgumentRole, PresentationCallableId, PresentationSchemaContext,
};
pub use projection::{
    EnvironmentPublicationProjectionDiagnostic, EnvironmentPublicationProjectionErrorKind,
    EnvironmentPublicationProjectionReport, EnvironmentPublicationRelatedLabel,
    EnvironmentPublicationRelatedSource,
};
pub use publication::{EnvironmentCallablePublication, EnvironmentCallablePublicationRecord};
#[cfg(test)]
pub(crate) use resolver::prepare_function_value_origin_query;
pub(crate) use resolver::{
    CallResolverAuthority, CallResolverContext, CallResolverRequest, CallableProjection,
    CallableTerminalEffectProjection, CheckedCallResolverAuthority,
    DetachedPreparedResolvedCallable, FinalCallCalleeFacts, FinalCallValueOperandPreparation,
    PrepareFinalCallCalleeError, PreparedCallAttachedContentOperand, PreparedCallCallee,
    PreparedCallCalleeConstraintInputs, PreparedCallInputs, PreparedCallSemanticOperand,
    PreparedCallSemanticOperandOwner, PreparedCallSemanticOperandRole, PreparedCallTypeApplication,
    PreparedCallValueOperand, PreparedCallableDefinitionKey, PreparedCaptureIdentityRow,
    PreparedCatalogCallee, PreparedDialogueCalleeIdentity, PreparedFunctionValueOperand,
    PreparedFunctionValueOriginEvidence, PreparedFunctionValueOriginIdentity,
    PreparedFunctionValueOriginProducer, PreparedFunctionValueOriginProgress,
    PreparedFunctionValueOriginPurpose, PreparedFunctionValueOriginQueryError,
    PreparedResolvedCallable, PreparedResolvedCallableDefinition,
    PreparedResolvedCallableDefinitionBatch, PreparedResolvedCallableDefinitionSealInput,
    PreparedResolvedCallableDetachArena, PreparedResolvedCallableIdentity,
    PreparedStaticContentCallee, ResolveCallOutcome, ResolvedCallTarget, prepare_final_call_callee,
    prepare_function_value_origin_query_with_pending_captures, prepare_language_free_dot_path,
    prepare_presentation_callee_id, resolve_call_target, resolve_callable_reference,
};
pub use resolver::{
    CallableInstantiation, CharacterOwnerSource, NonCallableSource, ResolvedCharacterOwner,
    ResolvedNonCallableTarget, SignatureOrigin, TypeReceiverInstantiation, UnknownCallKind,
    UnknownCallTarget,
};
pub use schema::{
    CallableArgumentPolicy, CallableArgumentSemanticAction, CallableAttachedContentExecution,
    CallableAttachedContentParameter, CallableAttachedContentPolicy, CallableCompileTimeScalarKind,
    CallableContentParameterConsumer, CallableDocumentation, CallableEffectSchema,
    CallableEvaluatedEffect, CallableExtensionReceiver, CallableGenericParameterIssuer,
    CallableGroupKind, CallableLogLevel, CallableMethodRole, CallableNeedProducerRole,
    CallableParameter, CallableParameterAdmission, CallableParameterConsumer,
    CallableParameterDocumentation, CallableParameterGroup,
    CallableParameterGuardedValueAlternative, CallableParameterOtherwiseValueAlternative,
    CallableParameterPassing, CallableParameterPresence, CallableParameterSource,
    CallableParameterValueAlternative, CallableParameterValueRule, CallableResultSchema,
    CallableSchemaDependency, CallableSchemaDependencyDigest, CallableSemanticAdmission,
    CallableSemanticValueGuard, CallableSignatureSchema, CallableSource,
    CallableUnaryTypeConstructor, CallableValidator, CheckedAttachedContentAdmission,
    CheckedContentRole, CheckedSemanticValueEvidence, DialogueApplicationMetadataCoordinate,
    DocumentationProvenance, OpenArgumentId, ParameterExpectedTypeProjection,
    RustCallableProvenance, RustCallablePurity, RustPackageProvenance, SemanticValueEvidence,
    SpreadArgumentPolicy, UnknownNamedArgumentPolicy, VariantPayloadRequirement,
};
pub(crate) use schema::{
    CallableEvaluatedEffectOperandRole, CallableGenericConstUse, CallableGenericFirstUse,
    CallableGenericParameterInventory, CallableGenericTypeUse, CallableSchemaGenericRole,
    ObservedSemanticValueEvidence, presentation_content_schema,
};
pub use specialization::{CheckedFunctionSpecialization, CheckedFunctionSpecializationDigest};
pub(crate) use specialization::{
    FunctionSpecializationSealFailure, SpecializedDeclarationProjection,
};
pub use view_modifier::ViewModifierId;

pub(crate) use schema::{CallableFunctionTypeProjectionError, PreparedCallableFunctionTypeFailure};
