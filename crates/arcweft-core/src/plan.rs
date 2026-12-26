pub(crate) mod body_semantic;
mod callable_specialization;
mod callable_states;
pub(crate) mod code;
pub use code::{RuntimeCodeOwner, RuntimeLineCodeBody};
mod construction;
pub use body_semantic::{
    RuntimeRequestArgument, RuntimeRequestArgumentRole, RuntimeRequestField,
    RuntimeRequestFieldRole, RuntimeRequestPathStep, RuntimeRequestValueSource,
    RuntimeTaskRequestSource, RuntimeTaskRequestTemplate, RuntimeTaskRequestTemplateSeed,
    TaskProducerSemanticDigest, TaskRequestTemplateDigest,
};
pub use construction::task_coordinates::RuntimeTaskPlanBuildCoordinate;
pub(crate) use construction::task_coordinates::RuntimeTaskPlanCoordinateOwner;
mod choice;
mod control_effect;
mod declaration_sources;
mod dialogue_content;
pub mod entry_inventory;
mod executable_body;
mod flow_ops;
mod flow_transfer;
pub(crate) use flow_ops::{
    RuntimeFlowBodyLocation, RuntimeFlowLocationStep, RuntimeFlowTreeEvent, try_visit_ops_events,
};
pub use flow_transfer::{RuntimeFlowTransfer, RuntimeFlowTransferTarget};
mod flows;
mod format_attempt;
mod function_inputs;
pub(crate) use function_inputs::RuntimeFunctionInputAdmission;
mod function_sites;
mod inventory;
pub use inventory::{RuntimeLocalTypeContextError, RuntimePlanInventory};
pub mod generation_contract;
mod local_declarations;
#[cfg(test)]
pub(crate) use local_declarations::RuntimeLocalDeclarationTableBuilder;
mod nominal_record_domains;
mod project_call;
mod standard_transform;
pub use standard_transform::{
    RuntimeTransformCompletion, RuntimeTransformControl, RuntimeTransformControlSeed,
};
mod pure_programs;
pub(crate) mod sequence_sum;
pub use pure_programs::RuntimePureProgramLookupError;
mod task_semantic;
pub(crate) mod task_source;
pub use body_semantic::task_image::codec::RuntimeTaskSourceCodecLimits;
pub use construction::source::program::RuntimeProgramSourceLimits;
pub use task_source::{
    RuntimeAwbcSourceTypeError, RuntimeAwbcSourceTypeField, RuntimeAwbcTimeoutSourceError,
    RuntimeProgramTaskBodyRef, RuntimeTaskSource, RuntimeTaskSourceAssertion,
    RuntimeTaskSourceError, RuntimeTaskSourceReadContext,
};
pub use task_source::{
    RuntimeTaskSourceArtifact, RuntimeTaskSourceArtifactError, RuntimeTaskSourceArtifactLimits,
};
mod type_kind;
pub(crate) use type_kind::RuntimeSequenceMutation;
mod type_scope;
mod type_table;
mod value_admission;
mod variant_case;
mod variant_domains;

pub use callable_specialization::{
    RuntimeCallableSpecializationContext, RuntimeCallableSpecializationDefinition,
    RuntimeCallableSpecializationError, RuntimeCallableSpecializationState,
    RuntimeFunctionSpecializationArguments,
};
pub(crate) use callable_states::RuntimeCallableZeroArgProjection;
pub use callable_states::{
    RuntimeCallableAttachedContract, RuntimeCallableDefault, RuntimeCallableInputSource,
    RuntimeCallableParameterCoordinate, RuntimeCallableParameterInput,
    RuntimeCallableParameterKind, RuntimeCallablePartialTransition, RuntimeCallablePosition,
    RuntimeCallableRetainedInput, RuntimeCallableRetainedRole, RuntimeCallableState,
    RuntimeCallableStateDefinition, RuntimeCallableStateError, RuntimeCallableStateTable,
    RuntimeCallableTransition,
};
pub use choice::{ChoiceActivation, ChoiceAvailability, ChoiceConditions};
pub use construction::RuntimeProjectCallSiteSeedId;
pub use construction::{
    RuntimeAgentExprSeed, RuntimeAssignmentSeed, RuntimeAudioCommandSeed,
    RuntimeAwaitManyTargetSeed, RuntimeAwaitPendingObserverSeed, RuntimeAwaitTargetSeed,
    RuntimeBorrowedLocalSeed, RuntimeBuiltinIteratorEvidenceSeed, RuntimeCallArgumentSeed,
    RuntimeCallableExecutableSeed, RuntimeCallableExecutableSeedCode, RuntimeCallableParameterSeed,
    RuntimeCallableSpecializationSeed, RuntimeCallableSpecializationSeedId,
    RuntimeCallableStateSeed, RuntimeCallableStateSeedId, RuntimeChoiceOptionSeed,
    RuntimeDialogueContentEffectSlotSeed, RuntimeDialogueContentPlanSeed,
    RuntimeDialogueContentPlanSeedId, RuntimeDialogueContentSlotSeed,
    RuntimeDialogueContentTemplateManifestSeed, RuntimeDialogueEffectSiteSeed,
    RuntimeDialogueMarkSeedId, RuntimeDialogueResultTargetSeed,
    RuntimeDialogueResultTargetSeedError, RuntimeDialogueValueSiteSeed, RuntimeDropPolicySeed,
    RuntimeEffectFieldSeed, RuntimeEvaluatedEffectSeed, RuntimeExecutableBodySeed,
    RuntimeExprMatchArmSeed, RuntimeExprSeed, RuntimeExprSeedKind, RuntimeFieldProjectionSeed,
    RuntimeFlowMatchArmSeed, RuntimeFlowMatchGuardSeed, RuntimeFlowOpSeed, RuntimeFlowSeed,
    RuntimeFormatAttemptDeclarationSeed, RuntimeFormatAttemptOperandSeed,
    RuntimeFormatAttemptSeedId, RuntimeFormatContentOperandSeed, RuntimeFunctionInputBindingSeed,
    RuntimeFunctionSiteBodySeed, RuntimeFunctionSiteDeclarationSeed, RuntimeFunctionSiteSeedId,
    RuntimeHostArgumentSeed, RuntimeHostCallTargetSeed, RuntimeHostTaskRequestTemplateSeed,
    RuntimeIteratorEvidenceSeed, RuntimeIteratorWitnessEvidenceSeed,
    RuntimeIteratorWitnessExecutableSeed, RuntimeLineEffectSeed, RuntimeLineHandleSiteSeed,
    RuntimeLineOperationSeed, RuntimeLineTaskCancelRuleSeed, RuntimeLineTaskGroupSeed,
    RuntimeLineTaskGroupSeedId, RuntimeLineTaskNodeSeed, RuntimeLineTaskNodeSeedId,
    RuntimeLineTaskTriggerSeed, RuntimeLocalDeclarationSeed, RuntimeLocalReadSeed,
    RuntimeLocalSeedId, RuntimeMutablePlaceSeed, RuntimeNeedProducerStartTargetSeed,
    RuntimeNeedProducerTemplateSeed, RuntimeNominalRecordFieldSeed, RuntimePatternRestSeed,
    RuntimePatternSeed, RuntimePatternSeedKind, RuntimePlanBuildError, RuntimePlanBuilder,
    RuntimePlanNominalSchemaError, RuntimePlanSchemaComponent, RuntimePlanSemanticAdmission,
    RuntimePlanTable, RuntimePureHelperDeclarationSeed, RuntimePureHelperSeed,
    RuntimePureHelperSeedId, RuntimePureProgramBindingSeed, RuntimeRecordFieldSeedId,
    RuntimeRecordPatternFieldSeed, RuntimeScheduledCaptureSeed, RuntimeStreamMatchArmSeed,
    RuntimeStreamOpSeed, RuntimeStreamPlanSeed, RuntimeTraitMethodDeclarationSeed,
    RuntimeTraitMethodSeed, RuntimeTraitMethodSeedId, RuntimeValueTargetSeed,
};
pub use construction::{RuntimeControlEffectContractSeed, RuntimeControlEffectContractSeedId};
pub use control_effect::{
    ControlEffectContractDigest, RuntimeControlEffectCancellation, RuntimeControlEffectCardinality,
    RuntimeControlEffectContract, RuntimeControlEffectContractDefinition,
    RuntimeControlEffectContractError, RuntimeControlEffectContractId,
    RuntimeControlEffectContractTable, RuntimeControlEffectIdentity, RuntimeControlEffectKind,
    RuntimeControlEffectOrdering, RuntimeControlEffectRow, RuntimeControlEffectTerminalBehavior,
    RuntimeTaskControlMode,
};
pub use dialogue_content::{
    RuntimeDialogueContentApplicationKey, RuntimeDialogueContentEffectSlot,
    RuntimeDialogueContentEffectTrigger, RuntimeDialogueContentPlan,
    RuntimeDialogueContentPlanTable, RuntimeDialogueContentPlanTableError,
    RuntimeDialogueContentSlot, RuntimeDialogueContentTemplateKey,
    RuntimeDialogueContentTemplateManifest, RuntimeDialogueContentTemplateManifestError,
    RuntimeDialogueContentTemplateManifestTable, RuntimeDialogueEffectSite, RuntimeDialogueMark,
    RuntimeDialogueValueRole, RuntimeDialogueValueSite,
};
pub use executable_body::{RuntimeEffectSet, RuntimeEffectSetError, RuntimeExecutableBody};
pub use flow_ops::{RuntimeFlowBodyRole, RuntimeFlowOwnedBodies, RuntimeFlowValueRole};
pub use format_attempt::{
    RuntimeFormatAttempt, RuntimeFormatAttemptOperand, RuntimeFormatAttemptTable,
};
pub use function_sites::{
    RuntimeFunctionCaptureMode, RuntimeFunctionDefinitionIdentity, RuntimeFunctionInputBinding,
    RuntimeFunctionInputOrigin, RuntimeFunctionInputSource, RuntimeFunctionInputTransfer,
    RuntimeFunctionParameterIdentity, RuntimeFunctionParameterPassing, RuntimeFunctionSemanticRole,
    RuntimeFunctionSite, RuntimeFunctionSiteBody, RuntimeFunctionSiteBodyKind,
    RuntimeFunctionSiteError, RuntimeFunctionSiteTable, RuntimeGeneratedFunctionRole,
    RuntimeValueOwnershipRequirement,
};
pub use generation_contract::{
    CharacterDialogueRuntimeCustomFieldDigest, RuntimeCharacterCatalogDigest,
    RuntimeGenerationIdentity, RuntimeProducerRootId, RuntimeProjectRootId,
    RuntimeViewCatalogDigest, RuntimeViewId,
};
pub use local_declarations::{
    RuntimeGeneratedLocalOrigin, RuntimeLineLocalBody, RuntimeLocalBindingDeclaration,
    RuntimeLocalBindingKind, RuntimeLocalBindingStorage, RuntimeLocalDeclaration,
    RuntimeLocalDeclarationSource, RuntimeLocalDeclarationTable, RuntimeLocalDeclarationTableError,
    RuntimeLocalInitialization, RuntimeLocalOrigin, RuntimeLocalOwner, RuntimeLocalPlacement,
    RuntimeLocalPlacementError, RuntimeLocalStorage,
};
pub use nominal_record_domains::{
    RuntimeNominalRecordDomain, RuntimeNominalRecordDomainError, RuntimeNominalRecordDomainField,
    RuntimeNominalRecordDomainFieldSeed, RuntimeNominalRecordDomainSeed,
    RuntimeNominalRecordDomainTable,
};
pub use project_call::{
    RuntimeCallableGroupBinding, RuntimeProjectCallAttachedMaterialization,
    RuntimeProjectCallAttachedMaterializationSeed, RuntimeProjectCallAttachedPresence,
    RuntimeProjectCallAttachedPresenceSeed, RuntimeProjectCallFixedMaterialization,
    RuntimeProjectCallFixedMaterializationSeed, RuntimeProjectCallOperand,
    RuntimeProjectCallOperandSeed, RuntimeProjectCallOrdinaryMaterialization,
    RuntimeProjectCallOrdinaryMaterializationSeed, RuntimeProjectCallPlan,
    RuntimeProjectCallPlanError, RuntimeProjectCallPlanSeed, RuntimeProjectCallRestMaterialization,
    RuntimeProjectCallRestMaterializationSeed, RuntimeProjectCallSite,
    RuntimeProjectCallSitePlacementSeed, RuntimeProjectCallSiteTable,
    RuntimeProjectCallSiteTableError,
};
pub use task_semantic::{
    RuntimeExecutableSemanticDigest, RuntimeLineTaskPlanBinding, RuntimeTaskPlan,
    RuntimeTaskPlanDigestBase, RuntimeTaskPlanFunctionRootSeed, RuntimeTaskPlanIndex,
    RuntimeTaskPlanRef, RuntimeTaskPlanSealLimits, RuntimeTaskPlanSeed, RuntimeTaskPlanTable,
    RuntimeTaskPlanValidationError, RuntimeTaskSemanticBinding, RuntimeTaskSemanticBindingKind,
    ViewTaskPlanAuthority, ViewTaskPlanDigestRequest, ViewTaskPlanValidationError,
};
pub use type_kind::{
    RuntimeAgentOperationalType, RuntimeAgentTypeProjection, RuntimeOperationalType,
    RuntimePlanRecordField, RuntimePlanSequenceKind, RuntimePlanTypeClass,
    RuntimePlanTypeProjection,
};
pub use type_scope::{
    RuntimeArrayLength, RuntimeBoundConstReference, RuntimeBoundEffectReference,
    RuntimeBoundTypeReference, RuntimeFunctionTypeContract, RuntimeTypeBinder, RuntimeTypeScope,
    RuntimeTypeScopeError,
};
pub use type_table::{
    MAX_RUNTIME_PLAN_TYPE_DEPTH, RuntimePlanTypeDeclaration, RuntimePlanTypeResolutionError,
    RuntimePlanTypeSeed, RuntimePlanTypeTable, RuntimePlanTypeTableError,
};
pub use value_admission::RuntimePlanValueAdmissionError;
pub(crate) use value_admission::{PlanValueAuthority, RuntimePlanLiteralMaterialization};
pub use variant_case::{RuntimePlanVariantCase, RuntimePlanVariantCaseError};
pub use variant_domains::{
    RuntimeVariantCase, RuntimeVariantCaseSeed, RuntimeVariantDomain, RuntimeVariantDomainError,
    RuntimeVariantDomainSeed, RuntimeVariantDomainTable,
};

use crate::effect::{LineEffectRequest, RuntimeEffectExpr};
pub use crate::entry::{
    AgentBudget, AgentPolicyHash, CallableContractHash, EntryBindingIdentity, FlowContractHash,
    FlowParameterCoordinate, RuntimeAgentEntryRoles, RuntimeCallableExecutable,
    RuntimeCallableExecutableCode, RuntimeCallableId, RuntimeCallableRole,
    RuntimeCommandConstructorId, RuntimeCommandContract, RuntimeCommandPolicy,
    RuntimeCommandTargetId, RuntimeEntryRoles, RuntimeFlowExecutable,
    RuntimeFlowExecutableParameter, RuntimeFlowParameterMode, RuntimeFlowRole, RuntimeFlowSchema,
    RuntimeNominalRole, RuntimeNominalTypeId, RuntimeSchemaField, RuntimeSchemaLimits,
    RuntimeSchemaVariant, RuntimeStatefulEntryRoles, RuntimeTypeSchema, RuntimeValueDigest,
    TypeLayoutHash,
};
use crate::line_task::{LineOutRequest, LineTaskGroup};
use crate::pattern::{
    RuntimeBuiltinVariantIdentity, RuntimeCheckedRecordTypeError, RuntimeCheckedType,
    RuntimeCheckedVariantCase, RuntimeOpaqueTypeOwner, RuntimePattern, RuntimeSemanticTypeId,
};
pub use crate::runtime_id::RuntimeProjectCallSiteId;
use crate::runtime_id::{
    RuntimeDialogueValueSlotId, RuntimeIdError, RuntimeIdFamily, RuntimeIdPath,
    RuntimeLocalDeclarationId, RuntimePlanTypeId, RuntimePublicLabel,
};
use crate::step::RuntimeHostCallMode;
use crate::stream::StreamPlan;
use crate::task::{
    AwaitManyTarget, NeedId, NeedProducerTaskPlan, RuntimeHostArgumentTemplate, TaskId,
};

use crate::value::{RuntimeExpr, RuntimePayload};
pub use entry_inventory::{
    EntryRuntimeId, RouteCaptureCoordinate, RuntimeEntryKind, RuntimeEntrySpec, RuntimeEntryTarget,
    RuntimeFlowInvocation, RuntimeFlowInvocationError, RuntimeHttpMethod, RuntimePlanError,
    RuntimeRouteBinding, RuntimeRouteBindingSource, RuntimeRoutePath, RuntimeRoutePathError,
    RuntimeRoutePathSegment, RuntimeRouteSpec,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;
use thiserror::Error;

pub use body_semantic::RuntimeBodySemanticError;
pub use body_semantic::task_image::RuntimeTaskPlanSealError;
pub use construction::RuntimeTaskPlanConstructionContext;

#[derive(Clone, Debug)]
pub struct RuntimePlan {
    pub(crate) artifact: Option<crate::effect::RuntimeArtifactFingerprint>,
    pub(crate) inventory: RuntimePlanInventory,
    semantics: Arc<task_semantic::RuntimeTaskProgramSemantics>,
    task_coordinates: RuntimeTaskPlanCoordinateOwner,
}

impl PartialEq for RuntimePlan {
    fn eq(&self, other: &Self) -> bool {
        // A namespace lease is authority, not executable data. Equality never
        // grants its ownership; source admission checks the actual program.
        self.artifact == other.artifact
            && self.inventory == other.inventory
            && self.semantics == other.semantics
    }
}

impl std::ops::Deref for RuntimePlan {
    type Target = RuntimePlanInventory;

    fn deref(&self) -> &Self::Target {
        &self.inventory
    }
}

/// Failure to resolve the plan-owned semantic type of a runtime value.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum RuntimePlanValueTypeError {
    #[error("runtime value references unknown plan type {ty}")]
    UnknownType {
        ty: crate::runtime_id::RuntimePlanTypeId,
    },
}

impl RuntimePlan {
    /// Resolves only a source coordinate belonging to this completed program.
    /// Equal content or an equal issued key does not transfer program ownership.
    #[must_use]
    pub fn task_plan(
        &self,
        coordinate: &RuntimeTaskPlanBuildCoordinate,
    ) -> Option<RuntimeTaskPlanRef<'_>> {
        coordinate.resolve_in(&self.semantics)
    }

    #[must_use]
    pub fn task_plans(&self) -> &RuntimeTaskPlanTable {
        &self.semantics.task_plans
    }

    #[must_use]
    pub fn executable_semantic_digest(&self) -> RuntimeExecutableSemanticDigest {
        self.semantics.executable
    }
    #[must_use]
    pub const fn control_effect_contracts(&self) -> &RuntimeControlEffectContractTable {
        self.inventory.control_effect_contracts()
    }

    #[must_use]
    pub const fn callable_states(&self) -> &RuntimeCallableStateTable {
        self.inventory.callable_states()
    }

    #[must_use]
    pub const fn callable_specializations(
        &self,
    ) -> &[RuntimeCallableSpecializationDefinition<
        RuntimePlanTypeId,
        crate::runtime_id::RuntimeCallableStateId,
    >] {
        self.inventory.callable_specializations()
    }

    /// Binds the in-memory plan to the exact accepted persisted artifact.
    /// Rebinding to a different generation is rejected rather than silently
    /// changing every dialogue-handle identity.
    pub fn bind_artifact(
        &mut self,
        artifact: crate::effect::RuntimeArtifactFingerprint,
    ) -> Result<(), RuntimePlanArtifactError> {
        match self.artifact {
            Some(existing) if existing != artifact => {
                Err(RuntimePlanArtifactError::AlreadyBound { existing, artifact })
            }
            Some(_) => Ok(()),
            None => {
                self.artifact = Some(artifact);
                Ok(())
            }
        }
    }

    #[must_use]
    pub const fn artifact(&self) -> Option<crate::effect::RuntimeArtifactFingerprint> {
        self.artifact
    }

    #[must_use]
    pub const fn type_table(&self) -> &RuntimePlanTypeTable {
        self.inventory.type_table()
    }

    #[must_use]
    pub const fn local_declarations(&self) -> &RuntimeLocalDeclarationTable {
        self.inventory.local_declarations()
    }

    #[must_use]
    pub const fn nominal_record_domains(&self) -> &RuntimeNominalRecordDomainTable {
        self.inventory.nominal_record_domains()
    }

    #[must_use]
    pub const fn variant_domains(&self) -> &RuntimeVariantDomainTable {
        self.inventory.variant_domains()
    }

    #[must_use]
    pub const fn function_sites(&self) -> &RuntimeFunctionSiteTable {
        self.inventory.function_sites()
    }

    /// Exact admitted eager candidates, including ordinary executable source
    /// sites. This is an inventory count; each physical backend still owns its
    /// supported/declined operation set and retained-plan capability.
    #[must_use]
    pub fn pure_function_candidate_count(&self) -> usize {
        self.pure_helpers().len()
            + self
                .function_sites()
                .iter_with_ids()
                .filter(|(_, function)| function.is_eager_pure_candidate())
                .count()
    }

    #[must_use]
    pub const fn format_attempts(&self) -> &RuntimeFormatAttemptTable {
        self.inventory.format_attempts()
    }

    #[must_use]
    pub fn format_attempt(
        &self,
        id: crate::runtime_id::RuntimeFormatAttemptId,
    ) -> Option<&RuntimeFormatAttempt> {
        self.inventory.format_attempt(id)
    }

    #[must_use]
    pub fn defer_function_site(
        &self,
        site: crate::runtime_id::RuntimeDeferSiteId,
    ) -> Option<crate::runtime_id::RuntimeFunctionSiteId> {
        self.inventory.defer_function_site(site)
    }

    #[must_use]
    pub fn defer_sites(&self) -> &[crate::runtime_id::RuntimeFunctionSiteId] {
        self.inventory.defer_sites()
    }

    #[must_use]
    pub const fn project_call_sites(&self) -> &RuntimeProjectCallSiteTable {
        self.inventory.project_call_sites()
    }

    #[must_use]
    pub const fn dialogue_content(&self) -> &RuntimeDialogueContentPlanTable {
        self.inventory.dialogue_content()
    }

    #[must_use]
    pub const fn dialogue_content_templates(&self) -> &RuntimeDialogueContentTemplateManifestTable {
        self.inventory.dialogue_content_templates()
    }

    /// Records the non-serialized plain-text Content proof after a
    /// RuntimePlan/catalog owner join has validated the canonical template.
    pub fn accept_plain_text_context_template_proof(
        &mut self,
        proof: crate::value::RuntimeDialoguePlainTextContextTemplateProof,
    ) -> Result<(), RuntimeDialogueContentPlanTableError> {
        self.inventory
            .dialogue_content
            .accept_plain_text_context_template_proof(proof)
    }

    #[must_use]
    pub fn entries(&self) -> &[RuntimeEntrySpec] {
        self.inventory.entries()
    }

    #[must_use]
    pub fn callable_executables(&self) -> &[RuntimeCallableExecutable] {
        self.inventory.callable_executables()
    }

    #[must_use]
    pub fn flow_executables(&self) -> &[RuntimeFlowExecutable] {
        self.inventory.flow_executables()
    }

    #[must_use]
    pub fn flow_schemas(&self) -> &[RuntimeFlowSchema] {
        self.inventory.flow_schemas()
    }

    #[must_use]
    pub fn flows(&self) -> &[RuntimeFlow] {
        self.inventory.flows()
    }

    #[must_use]
    pub fn pure_helpers(&self) -> &[RuntimePureHelper] {
        self.inventory.pure_helpers()
    }

    #[must_use]
    pub fn pure_programs(&self) -> &[RuntimePureProgramBinding] {
        self.inventory.pure_programs()
    }

    /// Resolves one accepted deterministic program in this immutable plan.
    pub fn pure_program_binding(
        &self,
        program: arcweft_id::runtime_program::RuntimePureProgramId,
    ) -> Result<&RuntimePureProgramBinding, RuntimePureProgramLookupError> {
        self.inventory.resolve_pure_program(program)
    }

    #[must_use]
    pub fn trait_methods(&self) -> &[RuntimeTraitMethod] {
        self.inventory.trait_methods()
    }

    #[must_use]
    pub fn line_task_groups(&self) -> &[LineTaskGroup] {
        self.inventory.line_task_groups()
    }

    #[must_use]
    pub fn stream_plans(&self) -> &[StreamPlan] {
        self.inventory.stream_plans()
    }

    /// Derives the complete checked predicate in plan context. Nominal enum
    /// cases come from the owner-keyed variant domain rather than a copied
    /// type-row sidecar.
    pub fn checked_type(
        &self,
        ty: crate::runtime_id::RuntimePlanTypeId,
    ) -> Result<Option<RuntimeCheckedType>, RuntimePlanTypeResolutionError> {
        self.inventory.checked_type(ty)
    }

    /// Derives the final execution class from the complete plan-owned graph.
    pub fn type_class(
        &self,
        ty: crate::runtime_id::RuntimePlanTypeId,
    ) -> Result<RuntimePlanTypeClass, RuntimePlanTypeResolutionError> {
        self.inventory.type_class(ty)
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum RuntimePlanArtifactError {
    #[error("runtime plan is already bound to artifact {existing:?}, not {artifact:?}")]
    AlreadyBound {
        existing: crate::effect::RuntimeArtifactFingerprint,
        artifact: crate::effect::RuntimeArtifactFingerprint,
    },
}

/// Runtime identifier for a lowered flow.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub struct FlowRuntimeId {
    path: RuntimeIdPath,
    public_label: RuntimePublicLabel,
}

/// Dynamic runtime Flow target lookup failure.
///
/// Runtime-authored text may select an accepted manual canonical identity
/// exactly, or select one checked/generated declaration through its unique
/// public label. It never reconstructs a checked/generated semantic identity.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimeFlowTargetError {
    #[error("dynamic goto requires an exact Ref<Flow>")]
    ExpectedReference,
    #[error(transparent)]
    Invalid(#[from] RuntimeIdError),
    #[error("runtime Flow target `{target}` is not present in the accepted plan")]
    Missing { target: String },
    #[error("runtime Flow target `{target}` matches {matches} accepted declarations")]
    Ambiguous { target: String, matches: usize },
}

/// Runtime identifier for a lowered dialogue line.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub struct RuntimeLineId {
    path: RuntimeIdPath,
}

/// Lowered flow program.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeFlow {
    pub id: FlowRuntimeId,
    /// Derived invocation index; the immutable function row remains authority.
    pub params: Box<[RuntimeLocalDeclarationId]>,
    function_site: crate::runtime_id::RuntimeFunctionSiteId,
    function: std::sync::Arc<RuntimeFunctionSite>,
}

impl RuntimeFlow {
    pub(crate) fn matches_parameter_contract(&self, schema: &RuntimeFlowSchema) -> bool {
        schema.flow == self.id
            && self.function.inputs().len() == schema.parameters.len()
            && self
                .function
                .inputs()
                .iter()
                .zip(&schema.parameters)
                .all(|(input, formal)| {
                    input.origin() == RuntimeFunctionInputOrigin::Parameter(formal.identity)
                        && input.source()
                            == RuntimeFunctionInputSource::Parameter {
                                position: formal.coordinate.position(),
                                passing: formal.passing,
                            }
                        && input.ownership() == RuntimeValueOwnershipRequirement::Owned
                        && formal.mode == crate::entry::RuntimeFlowParameterMode::Owned
                })
    }

    #[must_use]
    pub const fn function_site(&self) -> crate::runtime_id::RuntimeFunctionSiteId {
        self.function_site
    }

    #[must_use]
    pub fn function(&self) -> &RuntimeFunctionSite {
        &self.function
    }

    #[must_use]
    pub fn definition(&self) -> RuntimeFunctionDefinitionIdentity {
        self.function.definition()
    }

    /// # Panics
    /// Panics only if the admitted Flow ownership invariant was corrupted.
    #[must_use]
    pub fn body(&self) -> &RuntimeExecutableBody {
        self.function
            .body()
            .executable()
            .expect("admitted Flow owns an executable function row")
    }
}

impl FlowRuntimeId {
    pub(crate) fn from_reference_value(
        value: crate::value::RuntimeValueView<'_>,
    ) -> Result<&Self, RuntimeFlowTargetError> {
        use crate::value::{RuntimeScalarView, RuntimeValueView};
        match value {
            RuntimeValueView::Scalar(RuntimeScalarView::EntityRef(reference)) => reference
                .exact_flow_identity()
                .ok_or(RuntimeFlowTargetError::ExpectedReference),
            _ => Err(RuntimeFlowTargetError::ExpectedReference),
        }
    }

    pub fn canonical(value: &str) -> Result<Self, RuntimeIdError> {
        RuntimeIdPath::from_canonical_str(RuntimeIdFamily::Flow, value).map(Self::from_runtime_path)
    }

    pub fn from_source_entity_body(value: &str) -> Result<Self, RuntimeIdError> {
        RuntimeIdPath::from_source_entity_body(
            RuntimeIdFamily::Flow,
            value,
            RuntimeIdFamily::flow_source_families(),
        )
        .map(Self::from_runtime_path)
    }

    pub fn from_runtime_target_value(value: &str) -> Result<Self, RuntimeIdError> {
        let Some((family, _)) = value.split_once('.') else {
            return Self::canonical(value);
        };
        if RuntimeIdFamily::flow_source_families().contains(&family) {
            Self::from_source_entity_body(value)
        } else {
            Self::canonical(value)
        }
    }

    /// Projects one accepted structural Flow declaration into a one-way
    /// runtime identity while retaining its separately selected public label.
    pub fn from_checked_declaration_digest(
        digest: [u8; 32],
        public_id: &str,
    ) -> Result<Self, RuntimeIdError> {
        let public_label = Self::from_source_entity_body(public_id)?.public_label;
        Ok(Self {
            path: RuntimeIdPath::for_checked_flow_declaration(digest),
            public_label,
        })
    }

    /// Projects a closed instance of an original Flow to its exact runtime target.
    pub fn from_checked_instantiation(
        declaration: [u8; 32],
        instantiation: &[u8; 32],
        public_id: &str,
    ) -> Result<Self, RuntimeIdError> {
        let mut digest = blake3::Hasher::new_derive_key("Arcweft checked Flow instance v1");
        digest.update(&declaration);
        digest.update(instantiation);
        Self::from_checked_declaration_digest(*digest.finalize().as_bytes(), public_id)
    }

    #[cfg(test)]
    pub(crate) fn fixture_with_label(
        identity: &str,
        public_id: &str,
    ) -> Result<Self, RuntimeIdError> {
        let path = RuntimeIdPath::from_canonical_str(RuntimeIdFamily::Flow, identity)?;
        Ok(Self::from_source_path(path, public_id.to_owned()))
    }

    pub(crate) fn from_source_path(path: RuntimeIdPath, public_id: String) -> Self {
        Self {
            path,
            public_label: RuntimePublicLabel::new(public_id),
        }
    }

    #[must_use]
    pub const fn path(&self) -> &RuntimeIdPath {
        &self.path
    }

    #[must_use]
    pub fn canonical_label(&self) -> String {
        self.path.label()
    }

    #[must_use]
    pub fn public_label(&self) -> RuntimePublicLabel {
        self.public_label.clone()
    }

    #[must_use]
    pub(crate) const fn public_label_ref(&self) -> &RuntimePublicLabel {
        &self.public_label
    }

    fn from_runtime_path(path: RuntimeIdPath) -> Self {
        let public_label = RuntimePublicLabel::for_family(RuntimeIdFamily::Flow, &path);
        Self { path, public_label }
    }
}

impl fmt::Display for FlowRuntimeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.path.fmt(f)
    }
}

impl RuntimeLineId {
    pub(crate) fn from_source_path(path: RuntimeIdPath) -> Self {
        Self { path }
    }

    pub fn canonical(value: &str) -> Result<Self, RuntimeIdError> {
        RuntimeIdPath::from_canonical_str(RuntimeIdFamily::Line, value).map(|path| Self { path })
    }

    pub fn from_source_entity_body(value: &str) -> Result<Self, RuntimeIdError> {
        RuntimeIdPath::from_source_entity_body(
            RuntimeIdFamily::Line,
            value,
            RuntimeIdFamily::Line.source_families(),
        )
        .map(|path| Self { path })
    }

    pub fn from_runtime_line_value(value: &str) -> Result<Self, RuntimeIdError> {
        let Some((family, _)) = value.split_once('.') else {
            return Self::canonical(value);
        };
        if RuntimeIdFamily::Line.source_families().contains(&family) {
            Self::from_source_entity_body(value)
        } else {
            Self::canonical(value)
        }
    }

    #[must_use]
    pub const fn path(&self) -> &RuntimeIdPath {
        &self.path
    }

    #[must_use]
    pub fn canonical_label(&self) -> String {
        self.path.label()
    }

    #[must_use]
    pub fn public_label(&self) -> RuntimePublicLabel {
        RuntimePublicLabel::for_family(RuntimeIdFamily::Line, &self.path)
    }
}

impl fmt::Display for RuntimeLineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.path.fmt(f)
    }
}

/// Runtime identifier for a lowered deterministic pure helper.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize,
)]
pub struct RuntimePureHelperId(pub usize);

/// Lowered deterministic pure helper callable from runtime expressions.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimePureHelper {
    pub definition: RuntimeFunctionDefinitionIdentity,
    pub id: RuntimePureHelperId,
    pub name: String,
    pub inputs: Box<[RuntimeCallableParameter]>,
    /// Declared result contract, independent of a narrower expression body.
    pub result: RuntimePlanTypeId,
    pub output_type: RuntimePureOutputType,
    pub expr: RuntimeExpr,
    pub scalar_eval_supported: bool,
    pub origin: RuntimePureHelperOrigin,
}

/// Exact stable program identity mapped to its plan-owned function frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimePureProgramBinding {
    program: arcweft_id::runtime_program::RuntimePureProgramId,
    site: crate::runtime_id::RuntimeFunctionSiteId,
    function_type: Option<RuntimeSemanticTypeId>,
    input_types: Box<[RuntimeSemanticTypeId]>,
    result_type: RuntimeSemanticTypeId,
}

impl RuntimePureProgramBinding {
    #[must_use]
    pub(crate) fn new(
        program: arcweft_id::runtime_program::RuntimePureProgramId,
        site: crate::runtime_id::RuntimeFunctionSiteId,
        function_type: Option<RuntimeSemanticTypeId>,
        input_types: impl Into<Box<[RuntimeSemanticTypeId]>>,
        result_type: RuntimeSemanticTypeId,
    ) -> Self {
        Self {
            program,
            site,
            function_type,
            input_types: input_types.into(),
            result_type,
        }
    }

    #[must_use]
    pub const fn program(&self) -> arcweft_id::runtime_program::RuntimePureProgramId {
        self.program
    }

    #[must_use]
    pub const fn site(&self) -> crate::runtime_id::RuntimeFunctionSiteId {
        self.site
    }

    /// Quantified frame owner; absence denotes the fixed root-scope ABI.
    #[must_use]
    pub const fn function_type(&self) -> Option<RuntimeSemanticTypeId> {
        self.function_type
    }

    /// Ordered semantic input identities retained across the Value ABI.
    #[must_use]
    pub const fn input_types(&self) -> &[RuntimeSemanticTypeId] {
        &self.input_types
    }

    /// Exact semantic result identity retained across the Value ABI.
    #[must_use]
    pub const fn result_type(&self) -> RuntimeSemanticTypeId {
        self.result_type
    }
}

/// Runtime identifier for a lowered trait/impl method body.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize,
)]
pub struct RuntimeTraitMethodId(pub usize);

/// Receiver ownership mode selected by the surface method signature.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeReceiverMode {
    Owned,
    SharedRef,
    MutRef,
}

/// Stable identity of a concrete trait method selected through a sema witness.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RuntimeTraitMethodIdentity {
    pub impl_id: usize,
    pub trait_id: Option<usize>,
    pub witness: Option<usize>,
    pub trait_name: Option<String>,
    pub self_type: String,
    pub method_name: String,
    pub monomorph_label: String,
}

/// Lowered deterministic trait/impl method body callable by runtime dispatch.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeTraitMethod {
    pub definition: RuntimeFunctionDefinitionIdentity,
    pub id: RuntimeTraitMethodId,
    pub identity: RuntimeTraitMethodIdentity,
    pub receiver: RuntimeReceiverMode,
    pub inputs: Box<[RuntimeCallableParameter]>,
    /// Declared result contract, independent of a narrower expression body.
    pub result: RuntimePlanTypeId,
    pub output_type: RuntimePureOutputType,
    pub body: RuntimeExpr,
}

/// One directly bound callable formal keeps its frame local, static passing
/// and physical representation together. A method receiver is its first row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RuntimeCallableParameter {
    identity: RuntimeFunctionParameterIdentity,
    local: RuntimeLocalDeclarationId,
    passing: RuntimeFunctionParameterPassing,
    abi: RuntimePureInputType,
}

impl RuntimeCallableParameter {
    pub(crate) const fn new(
        identity: RuntimeFunctionParameterIdentity,
        local: RuntimeLocalDeclarationId,
        passing: RuntimeFunctionParameterPassing,
        abi: RuntimePureInputType,
    ) -> Self {
        Self {
            identity,
            local,
            passing,
            abi,
        }
    }

    pub const fn identity(self) -> RuntimeFunctionParameterIdentity {
        self.identity
    }
    pub const fn local(self) -> RuntimeLocalDeclarationId {
        self.local
    }
    pub const fn passing(self) -> RuntimeFunctionParameterPassing {
        self.passing
    }
    pub const fn abi(self) -> RuntimePureInputType {
        self.abi
    }
}

/// Runtime pure helper input representation.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum RuntimePureInputType {
    I8,
    I16,
    I32,
    I64,
    I128,
    ISize,
    U8,
    U16,
    U32,
    U64,
    U128,
    USize,
    Float(arcweft_primitives::float::FloatFormat),
    Value,
}

/// Runtime pure helper output representation.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum RuntimePureOutputType {
    Bool,
    I8,
    I16,
    I32,
    I64,
    I128,
    ISize,
    U8,
    U16,
    U32,
    U64,
    U128,
    USize,
    Float(arcweft_primitives::float::FloatFormat),
    Value,
}

impl RuntimePureOutputType {
    /// The matching homogeneous numeric input. Value and Bool use the general ABI.
    pub const fn numeric_input(self) -> Option<RuntimePureInputType> {
        match self {
            Self::I8 => Some(RuntimePureInputType::I8),
            Self::I16 => Some(RuntimePureInputType::I16),
            Self::I32 => Some(RuntimePureInputType::I32),
            Self::I64 => Some(RuntimePureInputType::I64),
            Self::I128 => Some(RuntimePureInputType::I128),
            Self::ISize => Some(RuntimePureInputType::ISize),
            Self::U8 => Some(RuntimePureInputType::U8),
            Self::U16 => Some(RuntimePureInputType::U16),
            Self::U32 => Some(RuntimePureInputType::U32),
            Self::U64 => Some(RuntimePureInputType::U64),
            Self::U128 => Some(RuntimePureInputType::U128),
            Self::USize => Some(RuntimePureInputType::USize),
            Self::Float(format) => Some(RuntimePureInputType::Float(format)),
            Self::Bool | Self::Value => None,
        }
    }
}

/// Source of a runtime pure helper candidate.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum RuntimePureHelperOrigin {
    Annotated,
    Inferred,
}

/// Serializable evidence that a `for` source was resolved through the standard
/// `IntoIterator` / `Iterator` contract before runtime lowering.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeIteratorEvidence {
    Builtin(RuntimeBuiltinIteratorEvidence),
    Witness(RuntimeIteratorWitnessEvidence),
}

/// Built-in iterator family selected by checked language semantics.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeBuiltinIteratorFamily {
    Range,
    Seq,
    Stream,
    Vec,
    Array,
    Slice,
    TupleHomogeneous,
}

/// Plan-owned ABI rows for one built-in iterator execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeBuiltinIteratorEvidence {
    pub family: RuntimeBuiltinIteratorFamily,
    pub item: RuntimePlanTypeId,
    pub iterator: RuntimePlanTypeId,
    pub next_value: RuntimePlanTypeId,
    pub step: RuntimePlanTypeId,
}

/// Lowered witness-backed iterator evidence.
///
/// Runtime dispatch can execute trait-call witnesses; AWBC lowering still
/// requires a typed trait-method table before it can consume them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeIteratorWitnessEvidence {
    pub item: RuntimePlanTypeId,
    pub iterator: RuntimePlanTypeId,
    pub executable: RuntimeIteratorWitnessExecutable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeIteratorWitnessExecutable {
    TraitCalls {
        into_iter: RuntimeTraitMethodId,
        next: RuntimeTraitMethodId,
    },
    IdentityIntoIterator {
        next: RuntimeTraitMethodId,
    },
}

impl RuntimeIteratorEvidence {
    #[must_use]
    pub const fn builtin(evidence: RuntimeBuiltinIteratorEvidence) -> Self {
        Self::Builtin(evidence)
    }
}

/// The runtime scope that owns a reached deferred registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeDeferOwner {
    /// Unwinds with the current lexical fiber scope.
    CurrentScope,
    /// Survives activation and unwinds after the line's joined children.
    LineRoot,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FlowOp {
    /// Consumes one original Action payload into a new owned local, or parks
    /// this operation without transferring channel or message custody.
    ReceiveAction {
        channel: RuntimeLocalDeclarationId,
        result: RuntimeLocalDeclarationId,
    },
    Let {
        pattern: RuntimePattern,
        expr: RuntimeExpr,
    },
    StandardTransform(RuntimeTransformControl),
    /// Runs one checked source-ordered formatter operand body inside the
    /// owning attempt's recoverable failure boundary.
    FormatOperandAttempt {
        attempt: crate::runtime_id::RuntimeFormatAttemptId,
        parameter: crate::value::RuntimeFmtParameterId,
        body: Vec<FlowOp>,
        value: RuntimeExpr,
    },
    LetElse {
        pattern: RuntimePattern,
        expr: RuntimeExpr,
        else_ops: Vec<FlowOp>,
    },
    Assign {
        place: crate::value::RuntimeAssignment,
        value: RuntimeExpr,
    },
    LineOperation {
        binding: Option<RuntimePattern>,
        operation: RuntimeLineOperation,
    },
    CommitDialogueResult {
        value: RuntimeExpr,
    },
    /// Selects the alternate result from the owning cancellation handler.
    SelectDialogueResult {
        value: RuntimeExpr,
    },
    Dialogue {
        target: RuntimeExpr,
        content: crate::runtime_id::RuntimeDialogueContentPlanId,
        result: RuntimeDialogueResultTarget,
    },
    Choice {
        id: Option<String>,
        options: Vec<ChoiceRuntimeOption>,
        /// Destination for the selected public ID on a non-transferring path.
        selection: Option<RuntimeLocalDeclarationId>,
    },
    Await {
        binding: Option<RuntimePattern>,
        target: RuntimeNeedAwaitTarget,
        observers: Vec<RuntimeAwaitPendingObserver>,
    },
    StartNeedProducer {
        binding: RuntimePattern,
        target: RuntimeNeedProducerStartTarget,
    },
    NeedTimeout {
        binding: RuntimePattern,
        target: RuntimeNeedTimeoutTarget<RuntimeExpr>,
    },
    AwaitMany {
        binding: Option<RuntimePattern>,
        target: AwaitManyTarget,
        pending: Vec<LineEffectRequest>,
    },
    HostCall {
        binding: Option<RuntimePattern>,
        target: RuntimeHostCallTarget,
    },
    /// Typed project-function control transfer. The site catalog row owns the
    /// result pattern together with the reusable ABI/materialization plan;
    /// this operation carries only the checked site identity.
    ProjectCall {
        site: crate::runtime_id::RuntimeProjectCallSiteId,
    },
    /// Applies a function value in the current fiber, retaining its return
    /// binding while an executable body is running or suspended.
    ApplyGroup {
        callee: RuntimeExpr,
        args: Vec<crate::value::RuntimeCallArgument>,
        result: RuntimePattern,
    },
    If {
        condition: RuntimeExpr,
        then_ops: Vec<FlowOp>,
        else_ops: Vec<FlowOp>,
    },
    IfLet {
        pattern: RuntimePattern,
        expr: RuntimeExpr,
        guard: Option<RuntimeExpr>,
        then_ops: Vec<FlowOp>,
        else_ops: Vec<FlowOp>,
    },
    Match {
        scrutinee: RuntimeExpr,
        arms: Vec<RuntimeMatchArm>,
    },
    Loop {
        result: Option<RuntimePattern>,
        body: Vec<FlowOp>,
    },
    While {
        condition: RuntimeExpr,
        body: Vec<FlowOp>,
    },
    WhileLet {
        pattern: RuntimePattern,
        expr: RuntimeExpr,
        guard: Option<RuntimeExpr>,
        body: Vec<FlowOp>,
    },
    For {
        pattern: RuntimePattern,
        source: RuntimeExpr,
        evidence: RuntimeIteratorEvidence,
        body: Vec<FlowOp>,
    },
    ProgramTask {
        name: Option<String>,
        binding: RuntimePattern,
        template: RuntimeProgramTaskTemplate,
    },
    Scope {
        identity: crate::scope::RuntimeScopeIdentity,
        body: Vec<FlowOp>,
    },
    /// Exit the resolved loop, skipping `depth` enclosing loops (zero is nearest).
    Break {
        depth: u32,
        value: Option<RuntimeExpr>,
    },
    /// Restart the resolved loop, skipping `depth` enclosing loops.
    Continue {
        depth: u32,
    },
    Goto(RuntimeFlowTransfer<RuntimeExpr>),
    Return(String),
    ReturnExpr(RuntimeExpr),
    Effect(LineEffectRequest),
    EvaluatedEffect(RuntimeEffectExpr),
    /// Registers a reached deferred body and its evaluated captures with the
    /// owning runtime scope. Repeated executions of one site remain distinct.
    RegisterDefer {
        site: crate::runtime_id::RuntimeDeferSiteId,
        outcome: crate::line_task::RuntimeDeferOutcomeFilter,
        captures: Vec<RuntimeExpr>,
        owner: RuntimeDeferOwner,
    },
    RegisterCleanup {
        key: String,
        effect: LineEffectRequest,
    },
    CancelCleanup {
        key: String,
    },
    EnterScope {
        identity: crate::scope::RuntimeScopeIdentity,
    },
    ExitScope,
    ExitScopeBind {
        pattern: RuntimePattern,
        expr: RuntimeExpr,
    },
    Noop,
}

/// One original local and its checked transfer into a Program task frame.
/// A Copy request still requires actual unrestricted custody at admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeProgramTaskCapture<Local = RuntimeLocalDeclarationId> {
    pub local: Local,
    pub mode: crate::value::RuntimeLocalReadMode,
}

/// Original executable body and launch contract of an independent Program.
/// Seed and admitted forms share this owner; local and operation coordinates
/// are resolved together by the enclosing plan builder.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeProgramTaskTemplate<
    Local = RuntimeLocalDeclarationId,
    Body = RuntimeProgramTaskBody,
> {
    pub producer: crate::task::NeedProducerDefinition,
    pub delivery: crate::task::ProgramTaskDelivery,
    /// Permissions of this independently executed body, not its parent.
    pub effects: RuntimeEffectSet,
    pub captures: Vec<RuntimeProgramTaskCapture<Local>>,
    pub body: Body,
}

/// Original executable code or a typed local scheduling kernel. Kernel fields
/// are source-owned operands; runtime continuations never reconstruct Flow AST.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeProgramTaskBody<Local = RuntimeLocalDeclarationId, Operation = FlowOp> {
    Flow(Vec<Operation>),
    Fanout(Box<RuntimeProgramFanout<Local, Operation>>),
}

impl<Local, Operation> RuntimeProgramTaskBody<Local, Operation> {
    /// The owned Flow region is the ordinary body or the fanout worker code.
    pub(crate) fn owned_flow_ops(&self) -> &[Operation] {
        match self {
            Self::Flow(body) => body,
            Self::Fanout(fanout) => &fanout.worker.body,
        }
    }
}

/// Finite bounded traversal of an owned collection. Each worker invokes the
/// original function value and then awaits its returned Need.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeProgramFanout<Local = RuntimeLocalDeclarationId, Operation = FlowOp> {
    pub source: Local,
    pub limit: Local,
    pub item: Local,
    pub worker: RuntimeProgramTaskTemplate<Local, Vec<Operation>>,
}

/// Borrowed executable projection. It carries code, not launch authority.
#[derive(Clone, Copy)]
pub enum RuntimeProgramTaskKernelRef<'a> {
    Flow(&'a [FlowOp]),
    Fanout(&'a RuntimeProgramFanout),
}

#[derive(Clone, Copy)]
pub(crate) enum RuntimeProgramTaskTemplateRef<'a> {
    Root(&'a RuntimeProgramTaskTemplate),
    Worker(&'a RuntimeProgramTaskTemplate<RuntimeLocalDeclarationId, Vec<FlowOp>>),
}

impl<'a> RuntimeProgramTaskTemplateRef<'a> {
    pub(crate) const fn effects(self) -> &'a RuntimeEffectSet {
        match self {
            Self::Root(template) => &template.effects,
            Self::Worker(template) => &template.effects,
        }
    }
    pub(crate) const fn producer(self) -> &'a crate::task::NeedProducerDefinition {
        match self {
            Self::Root(template) => &template.producer,
            Self::Worker(template) => &template.producer,
        }
    }

    pub(crate) const fn delivery(self) -> crate::task::ProgramTaskDelivery {
        match self {
            Self::Root(template) => template.delivery,
            Self::Worker(template) => template.delivery,
        }
    }

    pub(crate) const fn captures(self) -> &'a [RuntimeProgramTaskCapture] {
        match self {
            Self::Root(template) => template.captures.as_slice(),
            Self::Worker(template) => template.captures.as_slice(),
        }
    }

    pub(crate) const fn kernel(self) -> RuntimeProgramTaskKernelRef<'a> {
        match self {
            Self::Root(template) => match &template.body {
                RuntimeProgramTaskBody::Flow(body) => {
                    RuntimeProgramTaskKernelRef::Flow(body.as_slice())
                }
                RuntimeProgramTaskBody::Fanout(body) => RuntimeProgramTaskKernelRef::Fanout(body),
            },
            Self::Worker(template) => RuntimeProgramTaskKernelRef::Flow(template.body.as_slice()),
        }
    }
}

impl<Local> RuntimeProgramTaskCapture<Local> {
    #[must_use]
    pub const fn copy(local: Local) -> Self {
        Self {
            local,
            mode: crate::value::RuntimeLocalReadMode::Copy,
        }
    }

    #[must_use]
    pub const fn moved(local: Local) -> Self {
        Self {
            local,
            mode: crate::value::RuntimeLocalReadMode::Move,
        }
    }
}

/// Runtime source of a general typed `Need<T>` Await. The executor evaluates
/// this once and retains the resulting handle across observer fallthrough.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeNeedAwaitTarget {
    source: RuntimeExpr,
}

impl RuntimeNeedAwaitTarget {
    #[must_use]
    pub const fn new(source: RuntimeExpr) -> Self {
        Self { source }
    }

    #[must_use]
    pub const fn source(&self) -> &RuntimeExpr {
        &self.source
    }
}

/// Evaluation order of the two checked arguments, including named calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeNeedTimeoutOperandOrder {
    SourceThenAfter,
    AfterThenSource,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeNeedTimeoutOperand {
    Source,
    Limit,
}

/// Source-owned construction of a derived timeout Need.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeNeedTimeoutTarget<Expression> {
    producer: crate::task::NeedProducerDefinition,
    source: Expression,
    after: Expression,
    order: RuntimeNeedTimeoutOperandOrder,
}

impl<Expression> RuntimeNeedTimeoutTarget<Expression> {
    pub fn try_new(
        producer: crate::task::NeedProducerDefinition,
        source: Expression,
        after: Expression,
        order: RuntimeNeedTimeoutOperandOrder,
    ) -> Result<Self, RuntimeNeedTimeoutTargetError> {
        RuntimeNeedTimeoutTargetError::validate_producer(
            producer.family,
            producer.handle_type,
            producer.policy,
        )?;
        Ok(Self {
            producer,
            source,
            after,
            order,
        })
    }

    pub const fn producer(&self) -> &crate::task::NeedProducerDefinition {
        &self.producer
    }

    pub const fn source(&self) -> &Expression {
        &self.source
    }

    pub const fn after(&self) -> &Expression {
        &self.after
    }

    pub const fn order(&self) -> RuntimeNeedTimeoutOperandOrder {
        self.order
    }

    pub const fn operands(&self) -> [(RuntimeNeedTimeoutOperand, &Expression); 2] {
        use RuntimeNeedTimeoutOperand::{Limit, Source};
        let source = (Source, &self.source);
        let after = (Limit, &self.after);
        match self.order {
            RuntimeNeedTimeoutOperandOrder::SourceThenAfter => [source, after],
            RuntimeNeedTimeoutOperandOrder::AfterThenSource => [after, source],
        }
    }

    pub fn try_map_expressions<Next, E>(
        self,
        mut map: impl FnMut(Expression) -> Result<Next, E>,
    ) -> Result<RuntimeNeedTimeoutTarget<Next>, E> {
        let (source, after) = match self.order {
            RuntimeNeedTimeoutOperandOrder::SourceThenAfter => {
                (map(self.source)?, map(self.after)?)
            }
            RuntimeNeedTimeoutOperandOrder::AfterThenSource => {
                let after = map(self.after)?;
                (map(self.source)?, after)
            }
        };
        Ok(RuntimeNeedTimeoutTarget {
            producer: self.producer,
            source,
            after,
            order: self.order,
        })
    }
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
#[error("timeout requires its own AlwaysStart Need producer")]
pub struct RuntimeNeedTimeoutTargetError;

impl RuntimeNeedTimeoutTargetError {
    pub(crate) fn validate_producer<T>(
        family: crate::task::NeedProducerFamily,
        handle: crate::task::TaskHandleType<T>,
        policy: crate::task::TaskPolicy,
    ) -> Result<(), Self> {
        if family == crate::task::NeedProducerFamily::Timeout
            && matches!(handle, crate::task::TaskHandleType::Need { .. })
            && policy == crate::task::TaskPolicy::AlwaysStart
        {
            Ok(())
        } else {
            Err(Self)
        }
    }
}

/// Checked producer plan and already source-ordered argument expressions.
/// Core construction validates the argument types before this enters a plan.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeNeedProducerStartTarget {
    plan: NeedProducerTaskPlan,
    task_plan: RuntimeTaskPlanBuildCoordinate,
    arguments: Box<[crate::task::RuntimeHostArgumentTemplate]>,
}

impl RuntimeNeedProducerStartTarget {
    pub fn try_new(
        plan: NeedProducerTaskPlan,
        task_plan: RuntimeTaskPlanBuildCoordinate,
        arguments: Vec<crate::task::RuntimeHostArgumentTemplate>,
    ) -> Result<Self, RuntimeNeedProducerStartTargetError> {
        if arguments.len() != plan.argument_count() {
            return Err(RuntimeNeedProducerStartTargetError::ArgumentCountMismatch);
        }
        for (ordinal, argument) in arguments.iter().enumerate() {
            let binding_matches = !argument.is_spread()
                && plan
                    .request()
                    .argument_binding(ordinal)
                    .is_some_and(|binding| binding.accepts_source_name(argument.name()));
            if !binding_matches {
                return Err(
                    RuntimeNeedProducerStartTargetError::ArgumentBindingMismatch { ordinal },
                );
            }
        }
        Ok(Self {
            plan,
            task_plan,
            arguments: arguments.into_boxed_slice(),
        })
    }

    #[must_use]
    pub const fn plan(&self) -> &NeedProducerTaskPlan {
        &self.plan
    }

    #[must_use]
    pub const fn task_plan(&self) -> &RuntimeTaskPlanBuildCoordinate {
        &self.task_plan
    }

    #[must_use]
    pub fn arguments(&self) -> &[crate::task::RuntimeHostArgumentTemplate] {
        &self.arguments
    }
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum RuntimeNeedProducerStartTargetError {
    #[error("Need producer start arguments do not match the selected request signature")]
    ArgumentCountMismatch,
    #[error("Need producer argument {ordinal} binding differs from its selected scalar request")]
    ArgumentBindingMismatch { ordinal: usize },
}

/// Typed operation executable only inside its owning dialogue activation.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeLineOperation {
    AcquireActor {
        site: crate::runtime_id::RuntimeLineHandleSiteId,
        character: arcweft_character::id::CharacterId,
        scope: crate::line_task::RuntimeLineHandleScope,
    },
    Schedule {
        site: crate::runtime_id::RuntimeLineHandleSiteId,
        delay: RuntimeExpr,
        child: crate::runtime_id::RuntimeLineTaskNodeId,
        captures: Box<[RuntimeScheduledCapture]>,
    },
    ActorLook {
        site: crate::runtime_id::RuntimeLineHandleSiteId,
        character: arcweft_character::id::CharacterId,
        actor: RuntimeBorrowedLocal,
        look: RuntimeExpr,
        crossfade: RuntimeExpr,
    },
    VoiceHandle {
        site: crate::runtime_id::RuntimeLineHandleSiteId,
    },
}

/// A selected line-operation receiver borrowed from its live local slot.
/// This role cannot be constructed as a general value expression or captured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeBorrowedLocal {
    local: RuntimeLocalDeclarationId,
}

impl RuntimeBorrowedLocal {
    pub(crate) const fn new(local: RuntimeLocalDeclarationId) -> Self {
        Self { local }
    }

    #[must_use]
    pub const fn local(self) -> RuntimeLocalDeclarationId {
        self.local
    }
}

/// One exact callback-local/value pair captured at a scheduled source site.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeScheduledCapture {
    local: RuntimeLocalDeclarationId,
    value: RuntimeExpr,
}

impl RuntimeScheduledCapture {
    pub(crate) const fn new(local: RuntimeLocalDeclarationId, value: RuntimeExpr) -> Self {
        Self { local, value }
    }

    #[must_use]
    pub const fn local(&self) -> RuntimeLocalDeclarationId {
        self.local
    }

    #[must_use]
    pub const fn value(&self) -> &RuntimeExpr {
        &self.value
    }
}

impl RuntimeLineOperation {
    #[must_use]
    pub const fn site(&self) -> crate::runtime_id::RuntimeLineHandleSiteId {
        match self {
            Self::AcquireActor { site, .. }
            | Self::Schedule { site, .. }
            | Self::ActorLook { site, .. }
            | Self::VoiceHandle { site } => *site,
        }
    }
}

/// Sole parent binding target for one dialogue result value.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeDialogueResultTarget {
    ty: RuntimePlanTypeId,
    pattern: RuntimePattern,
}

impl RuntimeDialogueResultTarget {
    pub(crate) const fn new(ty: RuntimePlanTypeId, pattern: RuntimePattern) -> Self {
        Self { ty, pattern }
    }

    #[must_use]
    pub const fn ty(&self) -> RuntimePlanTypeId {
        self.ty
    }

    #[must_use]
    pub const fn pattern(&self) -> &RuntimePattern {
        &self.pattern
    }

    pub(crate) fn validate_value(
        &self,
        plan: &RuntimePlan,
        value: &crate::value::RuntimeValue,
        binding: Option<&crate::program_types::RuntimeFunctionEffectInstantiation>,
    ) -> Result<(), crate::program_types::RuntimeProgramTypeError> {
        crate::program_types::RuntimeProgramValueType::Plan {
            program: &plan.inventory,
            ty: self.ty,
        }
        .validate_view(
            value.view(),
            binding,
            &mut crate::entry::schema::value_encoding::ValueResourceAdmission::live(
                crate::entry::RuntimeSchemaLimits::engine_default(),
            ),
        )
    }
}

/// Direct host-call request surface for runtime-step hosts.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeHostCallTarget<
    Plan = RuntimeTaskPlanBuildCoordinate,
    Expression = RuntimeExpr,
    Ty = RuntimePlanTypeId,
> {
    pub producer: crate::task::HostCallProducerDefinition<Plan>,
    pub public_id: String,
    pub capability: String,
    pub operation: String,
    pub contract: Option<crate::step::HostCallContractDigest>,
    pub args: Vec<RuntimeHostArgumentTemplate<Expression>>,
    pub result: Ty,
    pub mode: RuntimeHostCallMode,
    pub deterministic: bool,
}

impl RuntimeHostCallTarget {
    pub(crate) fn encode_control_metadata(
        &self,
        encoder: &mut crate::task::semantic::TaskSemanticEncoder<'_>,
    ) {
        encoder.digest(self.producer.contract.as_bytes());
        encoder.digest(self.producer.site.as_bytes());
        encoder.string(&self.public_id);
        encoder.string(&self.capability);
        encoder.string(&self.operation);
        encoder.tag(u8::from(self.contract.is_some()));
        if let Some(contract) = self.contract {
            encoder.digest(contract.as_bytes());
        }
        encoder.tag(match self.mode {
            RuntimeHostCallMode::Immediate => 0,
            RuntimeHostCallMode::Suspend => 1,
        });
        encoder.tag(u8::from(self.deterministic));
    }
}

/// One executable `match` arm in the runtime flow model.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeMatchArm {
    pub pattern: RuntimePattern,
    pub guard: Option<RuntimeMatchGuard>,
    pub ops: Vec<FlowOp>,
}

/// One flow-guard transaction in construction or admitted storage.
///
/// The declared result remains part of the transaction even when its operations
/// transfer control without producing a final Bool condition.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeMatchGuard<
    Local = crate::runtime_id::RuntimeLocalDeclarationId,
    Type = crate::runtime_id::RuntimePlanTypeId,
    Expression = RuntimeExpr,
    Operation = FlowOp,
> {
    pub candidate: Local,
    pub result: Type,
    pub condition: Option<Expression>,
    pub copy_locals: Box<[Local]>,
    pub ops: Vec<Operation>,
}

/// One source-ordered typed observer for a Pending publication.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeAwaitPendingObserver {
    pub pattern: RuntimePattern,
    pub ops: Vec<FlowOp>,
}

/// Original choice option. Executable operands never come from input events.
#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceRuntimeOption {
    pub conditions: ChoiceConditions<RuntimeLocalDeclarationId>,
    pub id: arcweft_id::PublicId,
    pub label: String,
    pub target: Option<FlowRuntimeId>,
    pub out: Option<LineOutRequest>,
    pub effects: Vec<LineEffectRequest>,
}

/// Replay-observable flow event emitted by the core runtime.
#[derive(Clone, Debug, PartialEq)]
pub enum FlowEvent {
    DialogueLine {
        activation: crate::runtime_id::DialogueActivationId,
        line: RuntimeLineId,
        template: crate::runtime_id::RuntimeDialogueContentTemplateId,
        target: crate::value::RuntimeOpaqueValue,
        values: Box<[RuntimeDialogueValueBinding]>,
    },
    DialogueAbandoned {
        activation: crate::runtime_id::DialogueActivationId,
    },
    LineCancelled {
        trigger: String,
    },
    ChoicePresented {
        id: Option<String>,
        options: Vec<arcweft_interaction_model::choice::PresentedChoiceOption>,
    },
    ChoiceSelected {
        id: Option<String>,
        instance: arcweft_interaction_model::choice::ChoiceInstanceId,
        option: String,
    },
    AwaitStarted {
        need: NeedId,
        task: Option<TaskId>,
    },
    AwaitReady {
        need: NeedId,
        /// An observation copy when the payload is unrestricted. An affine
        /// Ready value remains with its sole runtime consumer.
        value: Option<RuntimePayload>,
    },
    AwaitProgress {
        need: NeedId,
        progress: arcweft_need::Progress,
    },
    Goto {
        target: FlowRuntimeId,
    },
    Return {
        value: String,
    },
    Done,
}

/// One evaluated value supplied to a document-local dialogue slot.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeDialogueValueBinding<V = crate::value::RuntimeValue> {
    pub slot: RuntimeDialogueValueSlotId,
    pub role: RuntimeDialogueValueRole,
    pub value: V,
}

impl RuntimePlan {
    pub fn is_empty(&self) -> bool {
        self.inventory.is_empty()
    }

    /// Resolves a host selector against the accepted Flow inventory. An
    /// explicit runtime path selects itself. A public label must identify
    /// exactly one Flow.
    pub fn resolve_flow_target_value(
        &self,
        value: &str,
    ) -> Result<FlowRuntimeId, RuntimeFlowTargetError> {
        self.inventory.resolve_flow_target_value(value)
    }
}

impl RuntimeLineOperation {
    /// Direct owned expressions; borrowed receiver metadata is not a value read.
    pub(crate) fn argument_exprs(&self) -> Vec<&RuntimeExpr> {
        match self {
            Self::AcquireActor { .. } | Self::VoiceHandle { .. } => Vec::new(),
            Self::Schedule {
                delay, captures, ..
            } => std::iter::once(delay)
                .chain(captures.iter().map(RuntimeScheduledCapture::value))
                .collect(),
            Self::ActorLook {
                look, crossfade, ..
            } => vec![look, crossfade],
        }
    }
}
