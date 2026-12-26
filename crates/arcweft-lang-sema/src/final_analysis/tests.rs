use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, atomic::AtomicBool},
};

use arcweft_character::{
    id::CharacterId,
    manifest::registration::{
        CharacterManifestRootField, CharacterManifestTokenPath, SourceBackedCharacterManifest,
    },
    registration_catalog::SourceBackedCharacterCatalog,
};
use arcweft_core::{
    entry::TypeLayoutHash,
    pattern::{RuntimeCheckedType, RuntimeOpaqueTypeProducerId},
    value::{RuntimeOpaquePersistence, RuntimeOpaqueValueClass, RuntimeValue},
};
use arcweft_interaction_model::dialogue::CharacterDialogueCustomFieldId;
use arcweft_lang_hir::{
    database::HirDatabase,
    dialogue_application::HirPostfixBracketCandidates,
    expr::{HirCallCallee, HirExprKind, HirSelectedMember},
    item::{HirEntryKind, HirFunctionBody, HirItemKind},
    lowering::{HirModuleKey, LoweringRequest},
    module::HirModule,
    pattern::HirPatternKind,
    project::{
        HirControlTransferKind, HirLoopTargetFamily, HirProject, HirProjectBuilder,
        HirProjectModule, HirSemanticBodyLocator, HirSemanticPathStep,
    },
    proof_return::HirProofReturnSemanticFactSet,
    source_index::{
        HirExprSourceRole, HirPatternSourceRole, HirSourcePresence, HirSourceQuery, HirSourceSite,
        HirStmtSourceRole,
    },
    stmt::{HirStatementChild, HirStatementChildRole, HirStmtKind, HirUnsafeAuditIdentity},
    symbol::{
        CallablePackageId, ExternalDeclarationSeed, ProjectDirectBinding, ProjectSymbolTable,
        ProjectSymbolWorldId,
    },
    type_ref::HirTypeKind,
};
use arcweft_lang_syntax::{
    ast::{
        common::Visibility,
        module_path::{CanonicalModulePath, ModulePathRoot, ModuleSegment},
        symbol_path::{ProjectSymbolPath, ProjectSymbolSegment, SymbolPath},
    },
    incremental::{ParsedSource, SyntaxDatabase},
    types::TypePath,
};
use arcweft_source::{
    SourceDocument, SourceDocumentId, SourceName, SourceRange, identity::SourceSnapshotId,
};

use super::match_coverage::{CheckedMatchLimitKind, CheckedUnreachableReason};
use super::{
    CallAnalysisOutcome, CallTargetFacts, CandidateExpectedType, CharacterDialogueFieldCoordinate,
    CheckedAssertionDisposition, CheckedBinding, CheckedCallableJoinError,
    CheckedCharacterDialogueTarget, CheckedDropFade, CheckedDropInvocation,
    CheckedEvaluatedEffectOperation, CheckedExecutableControlRole, CheckedExplicitDropPolicy,
    CheckedExpression, CheckedExpressionChildEdge, CheckedExpressionEdgeError,
    CheckedExpressionResolution, CheckedFunctionExecution, CheckedFunctionSiteBoundary,
    CheckedImplicitCallableBody, CheckedItem, CheckedItemRole, CheckedIteration,
    CheckedMatchLimits, CheckedOrdinaryFunctionEmission, CheckedPatchOperation, CheckedPattern,
    CheckedPatternResolution, CheckedPipeLeftOccurrence, CheckedSelectResolution,
    CheckedStatementPayload, CheckedSuspensionRole, CheckedSuspensionStatement,
    CheckedTryBoundaryOwner, CheckedTryCarrier, CheckedTypeSelection, CheckedValueResolution,
    CheckedVariantOwnerKind, FinalCallSealLocation, FinalSemanticAnalysis,
    FinalSemanticAnalysisControl, FinalSemanticAnalysisError, FinalSemanticAnalysisInput,
    FinalSemanticCatalogs, PhysicalArgumentEvaluationKind, PostfixBracketResolution,
    PreparedExecutableIngressSeal, PreparedStatementPayload, RegisteredSemanticValueId,
    SemanticFactFamily, analyze_final_project,
};
mod accepted_rust_nominal;
mod action_declaration;
mod call_diagnostics;
mod callable_values;
mod collections;
mod compile_time_scalars;
mod content_callables;
mod control_results;
mod data_callables;
mod dialogue_mark_authority;
mod display_text;
mod effect_contracts;
mod evaluated_effects;
mod executable_ingress;
mod execution_context;
mod execution_inputs;
mod generic_calls;
mod higher_order_effects;
mod local_use;
mod match_coverage;
mod style_types;

mod flow_transfer;
mod presentation;
mod project_callable_source;
mod project_specialization;
mod semantic_transcript_acceptance;
mod statement_contextual;
mod statement_producers;
mod target_effects;
mod text_proxy;
mod type_purpose;
use crate::{
    CheckedNeedProducerAdmissionError,
    assertion::{AssertionBuildProfile, AssertionContext, AssertionRuntimePolicy},
    callable::{
        AdapterPackageId, AgentIntrinsicSignatureId, CallConstraintInvariant, CallPoison,
        CallableAccess, CallableArgumentPolicy, CallableAuthorityRank, CallableCandidateId,
        CallableDiagnosticCode, CallableDocumentation, CallableEffectSchema,
        CallableGenericParameterIssuer, CallableGroupIndex, CallableGroupKind, CallableLimits,
        CallableLookupKey, CallableName, CallableOverloadIndex, CallableParameter,
        CallableParameterAdmission, CallableParameterGroup, CallableParameterIndex,
        CallableParameterPassing, CallableParameterPresence, CallablePath, CallableProviderId,
        CallableReceiverMode, CallableRecord, CallableSignatureSchema, CallableValidator,
        CapacityMethodId, CatalogCallableEntry, CheckedCallArgumentSlotSource,
        CheckedCallExecutionSource, CheckedClosureId, DialogueCallableId, DomainMethodId,
        EffectContractOrigin, EnvironmentCallableCatalog, EnvironmentCallableId,
        EnvironmentCallableKind, EnvironmentCallableOwner, EnvironmentCallablePublicationDigest,
        EnvironmentDeclarationOrdinal, LineContextMethodId, LineScheduleCallableId,
        NonEmptyCallableSet, PRODUCTION_CALLABLE_LIMITS, PresentationCallableId,
        ProjectCallablePath, RegisteredCallableCatalog, SemanticSignatureSurface,
        SpreadArgumentPolicy, StageMethodId, UnknownCallKind, UnknownNamedArgumentPolicy,
        ViewModifierId,
    },
    character_dialogue::CharacterDialogueCustomFieldBinding,
    effect_row::EffectRow,
    effects::{EffectId, EffectSet},
    env::{
        TypeCheckEnv,
        nominal::{
            AcceptedNominalId, AcceptedNominalOrigin, AcceptedNominalOwnerId,
            AcceptedNominalRecord, AcceptedNominalSemantics, OpenNominalArity, OpenNominalPattern,
            OpenNominalRule, OpenNominalRuleId, OpenNominalScope,
        },
    },
    nominal::TypeNameResolution,
    ownership::{
        CheckedOwnershipCertificate, CheckedOwnershipError, CheckedOwnershipLimits,
        RetainedValueDisposition, RuntimeOwnershipProjection, RuntimeOwnershipRejection,
        RuntimeProducerArgumentClassifier,
    },
    project_index::{ProgramHash, ProjectCallableKind, ProjectEntityId, ProjectSemanticIndex},
    registration::{
        CharacterDialogueCustomFieldInput, CharacterRegistrar, CharacterRegistrationRequest,
        EnvironmentCallableLookupInput, EnvironmentCallablePublicationMetadataInput,
        EnvironmentCallablePublicationRecordInput, EnvironmentCallableSignatureInput,
        EnvironmentManifestDigest, EnvironmentParameterGroupInput, EnvironmentParameterInput,
        EnvironmentParameterMetadataInput, EnvironmentParameterTypeInput,
        EnvironmentPublicationItemId, EnvironmentTypeProjectionKind, EnvironmentTypeProjectionNode,
        ExternalRegistrationFact, ProjectRegistrationFacts, RegisteredExternalOwner,
        RegisteredSemanticWorld, SourceBackedEnvironmentRegistrationInput,
    },
    semantic_coordinate::{
        CheckedControlTransferTarget, CheckedExpressionChildRole, SemanticCoordinateIndex,
        StableCheckedValueCoordinate,
    },
    signature::{
        SignatureQuery, SignatureQueryControl, SignatureQueryError, SignatureQueryOutcome,
        SignatureQueryStep, query_signature,
    },
    types::{
        AgentBuiltinType, EntityKind, GenericParameterOwnerId, GenericTypeParameterId,
        StageActorHandleType, TypeGenericUseCollector, TypeKind,
    },
};

pub(crate) struct Fixture {
    pub(crate) project: HirProject,
    pub(crate) symbols: Arc<ProjectSymbolTable>,
    pub(crate) registered: RegisteredSemanticWorld,
    root_document: Arc<SourceDocument>,
}

fn source_document(id: &str, path: &str, source: &str) -> Arc<SourceDocument> {
    Arc::new(
        SourceDocument::try_new(
            SourceDocumentId::try_new(id).expect("source ID"),
            SourceName::path(path),
            source,
        )
        .expect("source document"),
    )
}

fn parse(id: &str, path: &str, source: &str) -> (Arc<SourceDocument>, ParsedSource) {
    let mut syntax = SyntaxDatabase::try_new().expect("syntax database");
    let name = SourceName::path(path);
    let document = source_document(id, path, source);
    let parsed = syntax
        .parse_initial(
            SourceSnapshotId::initial(name),
            Arc::clone(&document),
            arcweft_lang_syntax::parser::ParseOptions::default(),
        )
        .expect("parsed source");
    (document, parsed)
}

pub(crate) fn fixture(root_source: &str, child_source: Option<&str>) -> Fixture {
    try_fixture(root_source, child_source).expect("registered semantic world")
}

pub(super) fn call_frame_owner() -> arcweft_lang_hir::identity::ExprId {
    let fixture = fixture("fn caller() { caller(); }\n", None);
    fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root module")
        .expressions()
        .find_map(|(id, expr)| matches!(expr.kind(), HirExprKind::Call(_)).then_some(id))
        .expect("recursive call")
}

pub(crate) fn try_fixture(
    root_source: &str,
    child_source: Option<&str>,
) -> Result<Fixture, crate::registration::CharacterRegistrationReport> {
    try_fixture_with_all_registration_inputs_and_base(
        root_source,
        child_source,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        TypeCheckEnv::standard(),
    )
}

fn fixture_with_environment_inputs(
    root_source: &str,
    child_source: Option<&str>,
    environment_rows: Vec<(
        Arc<SourceDocument>,
        SourceBackedEnvironmentRegistrationInput,
    )>,
) -> Fixture {
    fixture_with_registration_inputs(root_source, child_source, environment_rows, Vec::new())
}

fn fixture_with_registration_inputs(
    root_source: &str,
    child_source: Option<&str>,
    environment_rows: Vec<(
        Arc<SourceDocument>,
        SourceBackedEnvironmentRegistrationInput,
    )>,
    character_rows: Vec<(Arc<SourceDocument>, SourceBackedCharacterCatalog)>,
) -> Fixture {
    fixture_with_registration_inputs_and_base(
        root_source,
        child_source,
        environment_rows,
        character_rows,
        TypeCheckEnv::standard(),
    )
}

fn fixture_with_base_environment(
    root_source: &str,
    child_source: Option<&str>,
    base: TypeCheckEnv,
) -> Fixture {
    fixture_with_registration_inputs_and_base(
        root_source,
        child_source,
        Vec::new(),
        Vec::new(),
        base,
    )
}

fn fixture_with_registration_inputs_and_base(
    root_source: &str,
    child_source: Option<&str>,
    environment_rows: Vec<(
        Arc<SourceDocument>,
        SourceBackedEnvironmentRegistrationInput,
    )>,
    character_rows: Vec<(Arc<SourceDocument>, SourceBackedCharacterCatalog)>,
    base: TypeCheckEnv,
) -> Fixture {
    fixture_with_all_registration_inputs_and_base(
        root_source,
        child_source,
        environment_rows,
        character_rows,
        Vec::new(),
        base,
    )
}

fn fixture_with_all_registration_inputs_and_base(
    root_source: &str,
    child_source: Option<&str>,
    environment_rows: Vec<(
        Arc<SourceDocument>,
        SourceBackedEnvironmentRegistrationInput,
    )>,
    character_rows: Vec<(Arc<SourceDocument>, SourceBackedCharacterCatalog)>,
    external_rows: Vec<ExternalRegistrationFact>,
    base: TypeCheckEnv,
) -> Fixture {
    try_fixture_with_all_registration_inputs_and_base(
        root_source,
        child_source,
        environment_rows,
        character_rows,
        external_rows,
        base,
    )
    .expect("registered semantic world")
}

fn try_fixture_with_all_registration_inputs_and_base(
    root_source: &str,
    child_source: Option<&str>,
    environment_rows: Vec<(
        Arc<SourceDocument>,
        SourceBackedEnvironmentRegistrationInput,
    )>,
    character_rows: Vec<(Arc<SourceDocument>, SourceBackedCharacterCatalog)>,
    external_rows: Vec<ExternalRegistrationFact>,
    base: TypeCheckEnv,
) -> Result<Fixture, crate::registration::CharacterRegistrationReport> {
    try_fixture_with_target_catalogs(
        root_source,
        child_source,
        environment_rows,
        character_rows,
        external_rows,
        base,
        &[],
    )
}

fn try_fixture_with_target_catalogs(
    root_source: &str,
    child_source: Option<&str>,
    environment_rows: Vec<(
        Arc<SourceDocument>,
        SourceBackedEnvironmentRegistrationInput,
    )>,
    character_rows: Vec<(Arc<SourceDocument>, SourceBackedCharacterCatalog)>,
    external_rows: Vec<ExternalRegistrationFact>,
    base: TypeCheckEnv,
    target_catalogs: &[Arc<crate::project_index::AcceptedProjectEntityCatalog>],
) -> Result<Fixture, crate::registration::CharacterRegistrationReport> {
    let package = CallablePackageId::try_new("final-analysis-tests").expect("package");
    let root_path = CanonicalModulePath::crate_root();
    let mut database = HirDatabase::try_new().expect("HIR database");
    let root_id = if target_catalogs
        .iter()
        .any(|catalog| catalog.source_index().is_some())
    {
        "arcweft-test://sema/final/importing-controller"
    } else {
        "arcweft-test://sema/final/root"
    };
    let (root_document, root_parsed) = parse(root_id, "root.arcw", root_source);
    let mut staged = vec![(root_path.clone(), root_document, root_parsed)];
    if let Some(child_source) = child_source {
        let child_path = root_path.join(ModuleSegment::new("child").expect("module segment"));
        let (child_document, child_parsed) = parse(
            "arcweft-test://sema/final/child",
            "child.arcw",
            child_source,
        );
        staged.push((child_path, child_document, child_parsed));
    }
    let root_document = Arc::clone(&staged[0].1);
    let world = ProjectSymbolWorldId::try_new(
        package.clone(),
        root_document.identity().id().clone(),
        "test",
    )
    .expect("symbol world");
    let mut documents = staged
        .iter()
        .map(|(_, document, _)| Arc::clone(document))
        .collect::<Vec<_>>();
    documents.extend(
        environment_rows
            .iter()
            .map(|(document, _)| Arc::clone(document)),
    );
    documents.extend(
        character_rows
            .iter()
            .map(|(document, _)| Arc::clone(document)),
    );
    let facts = ProjectRegistrationFacts::try_new(
        world.clone(),
        documents,
        external_rows,
        character_rows
            .into_iter()
            .map(|(_, catalog)| catalog)
            .collect(),
        environment_rows
            .into_iter()
            .map(|(_, input)| input)
            .collect(),
    )
    .expect("registration facts");
    let facts = facts.try_with_project_entities(target_catalogs)?;
    let published = publish_fixture_modules(&mut database, &package, &staged, world, &facts);
    let rows = staged
        .into_iter()
        .map(|(path, document, _)| {
            let module = Arc::clone(&published[&path]);
            (path, document, module)
        })
        .collect::<Vec<_>>();
    let modules = rows
        .iter()
        .map(|(path, _, module)| {
            HirProjectModule::try_new(
                &database,
                &package,
                path,
                module.provenance().source_identity(),
                Arc::clone(module),
            )
            .expect("project module")
        })
        .collect::<Vec<_>>();
    let mut builder = HirProjectBuilder::new(&database, package.clone());
    for module in modules {
        builder.insert_module(module).expect("module insertion");
    }
    let project = builder.finish().expect("HIR project");
    let registered = CharacterRegistrar::register(CharacterRegistrationRequest::new(
        Arc::new(base),
        project.view(),
        &facts,
        None,
    ))?;
    let symbols = Arc::clone(&registered.symbols);
    Ok(Fixture {
        project,
        symbols,
        registered,
        root_document,
    })
}

fn fixture_registration_error(
    root_source: &str,
) -> crate::registration::CharacterRegistrationReport {
    match try_fixture_with_all_registration_inputs_and_base(
        root_source,
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        TypeCheckEnv::standard(),
    ) {
        Ok(_) => panic!("fixture must be rejected during semantic registration"),
        Err(report) => report,
    }
}

fn publish_fixture_modules(
    database: &mut HirDatabase,
    package: &CallablePackageId,
    staged: &[(CanonicalModulePath, Arc<SourceDocument>, ParsedSource)],
    world: ProjectSymbolWorldId,
    facts: &ProjectRegistrationFacts,
) -> std::collections::BTreeMap<CanonicalModulePath, Arc<HirModule>> {
    let transaction = database
        .stage_proof_return_project(
            staged.iter().map(|(path, document, parsed)| {
                LoweringRequest::try_new(
                    HirModuleKey::new(package.clone(), path.clone(), document.identity().clone()),
                    parsed,
                )
                .expect("lowering request")
            }),
            world,
            *facts.symbol_revision(),
            facts.documents().map(|document| document.identity()),
            arcweft_lang_hir::lowering::HirLoweringControl::new(),
        )
        .expect("staged HIR project");
    let semantic_facts = HirProofReturnSemanticFactSet::try_new(
        Arc::clone(transaction.generation()),
        transaction.headers().cloned(),
        [],
    )
    .expect("final-analysis fixtures have no authored Proof returns");
    transaction
        .publish_with_semantic_facts(database, semantic_facts)
        .expect("published HIR project")
        .into_iter()
        .map(|output| {
            let path = output.module().key().path().clone();
            (path, output.into_module())
        })
        .collect()
}

pub(super) fn environment_overload_fixture(root_source: &str) -> Fixture {
    let owner_id = "final-analysis-overloads";
    let package = AdapterPackageId::try_new(owner_id).expect("adapter package ID");
    let owner = EnvironmentCallableOwner::Adapter(package.clone());
    let document = source_document(
        "arcweft-test://sema/final/overloads",
        "overloads.environment",
        "choose i64 u64",
    );
    let span = document
        .span(SourceRange::new(0, document.text().len()))
        .expect("environment source span");
    let path = ProjectCallablePath::new(
        CallablePackageId::try_new(package.as_str()).expect("callable package ID"),
        CanonicalModulePath::crate_root(),
        crate::callable::CallablePath::try_new([
            CallableName::try_new("choose").expect("callable name")
        ])
        .expect("callable path"),
    );
    let records = [
        EnvironmentTypeProjectionKind::I64,
        EnvironmentTypeProjectionKind::U64,
    ]
    .into_iter()
    .enumerate()
    .map(|(ordinal, ty)| {
        let overload = CallableOverloadIndex::try_from_usize(ordinal).expect("overload index");
        let parameter = EnvironmentParameterInput::new(
            CallableParameterIndex::try_from_usize(0).expect("parameter index"),
            Some(CallableName::try_new("value").expect("parameter name")),
            EnvironmentParameterTypeInput::Exact(EnvironmentTypeProjectionNode::new(
                span.clone(),
                ty.clone(),
            )),
            CallableParameterPassing::PositionalOrNamed,
            CallableParameterPresence::Required,
            EnvironmentParameterMetadataInput::new(None, None),
        );
        EnvironmentCallablePublicationRecordInput::new(
            EnvironmentPublicationItemId::AdapterFunction {
                owner: owner.clone(),
                path: path.clone(),
                overload,
            },
            EnvironmentCallableKind::Function,
            EnvironmentCallableLookupInput::Free(path.clone()),
            overload,
            EnvironmentCallableSignatureInput::new(
                [EnvironmentParameterGroupInput::new(
                    CallableGroupIndex::ZERO,
                    CallableGroupKind::Initial,
                    [parameter],
                )],
                EnvironmentTypeProjectionNode::new(span.clone(), ty),
                EffectRow::closed(EffectSet::new()),
                CallableArgumentPolicy::new(
                    UnknownNamedArgumentPolicy::Reject,
                    SpreadArgumentPolicy::Reject,
                ),
                CallableValidator::Ordinary,
                CallableGenericParameterIssuer::empty(),
            ),
            EnvironmentDeclarationOrdinal::try_from_usize(ordinal).expect("declaration ordinal"),
            EnvironmentCallablePublicationMetadataInput::new(
                CallableDocumentation::missing(),
                None,
                None,
            ),
        )
    })
    .collect::<Vec<_>>();
    let input = SourceBackedEnvironmentRegistrationInput::new(
        owner,
        document.identity().clone(),
        EnvironmentManifestDigest::from_bytes([31; 32]),
        [],
        [],
        [],
        records,
    );
    fixture_with_environment_inputs(root_source, None, vec![(document, input)])
}

const AKANE_CHARACTER_MANIFEST: &str = r#"{
  "format": "arcweft.character",
  "version": 1,
  "character": "character.akane",
  "canvas": { "width": 64, "height": 128 },
  "anchor": { "x": 32, "y": 128 },
  "default_look": "normal",
  "parts": [{
    "id": "body",
    "z": 0,
    "variants": [{
      "id": "default",
      "asset": "layers/body.png",
      "rect": { "x": 0, "y": 0, "width": 64, "height": 128 },
      "opacity": 255,
      "blend": "normal",
      "clipping": false
    }]
  }],
  "looks": [{
    "id": "normal",
    "select": [{ "part": "body", "variant": "default" }]
  }]
}"#;

fn character_registration(
    document_id: &str,
    path: &str,
    source: &str,
) -> (
    Arc<SourceDocument>,
    SourceBackedCharacterCatalog,
    ExternalRegistrationFact,
) {
    let manifest_document = source_document(document_id, path, source);
    let manifest = SourceBackedCharacterManifest::decode_registration_json(&manifest_document)
        .expect("source-backed Character manifest");
    let owner = manifest.manifest().character().clone();
    let declaration = manifest
        .source_map()
        .token(&CharacterManifestTokenPath::Root(
            CharacterManifestRootField::Character,
        ))
        .expect("Character owner token")
        .value()
        .clone();
    let compact_segments = owner
        .compact_segments()
        .map(|segment| {
            ProjectSymbolSegment::try_new(segment.to_owned()).expect("Character segment")
        })
        .collect::<Vec<_>>();
    let qualified = ProjectSymbolPath::new(
        ModulePathRoot::ImplicitCrate,
        std::iter::once(ProjectSymbolSegment::try_new("character").expect("namespace"))
            .chain(compact_segments.iter().cloned()),
    )
    .expect("qualified Character binding");
    let compact = ProjectSymbolPath::new(ModulePathRoot::ImplicitCrate, compact_segments)
        .expect("compact Character binding");
    let bindings = [qualified, compact]
        .into_iter()
        .map(|path| {
            ProjectDirectBinding::try_new(
                CanonicalModulePath::crate_root(),
                path,
                Some(Visibility::Public),
                declaration.clone(),
                false,
            )
            .expect("Character direct binding")
        })
        .collect();
    let seed = ExternalDeclarationSeed::try_new(
        SymbolPath::try_new(ModulePathRoot::ImplicitCrate, Vec::new(), owner.as_str())
            .expect("canonical Character path"),
        Some(Visibility::Public),
        declaration.clone(),
        bindings,
    )
    .expect("Character external declaration");
    let external =
        ExternalRegistrationFact::new(seed, RegisteredExternalOwner::Character(owner), declaration);
    let catalog =
        SourceBackedCharacterCatalog::try_new(manifest_document.identity().clone(), vec![manifest])
            .expect("source-backed Character catalog");
    (manifest_document, catalog, external)
}

fn akane_character_registration() -> (
    Arc<SourceDocument>,
    SourceBackedCharacterCatalog,
    ExternalRegistrationFact,
) {
    character_registration(
        "arcweft-test://sema/final/character-akane",
        "character-akane.json",
        AKANE_CHARACTER_MANIFEST,
    )
}

fn character_nominal_fixture(root_source: &str) -> Fixture {
    let (manifest_document, catalog, _) = akane_character_registration();
    fixture_with_registration_inputs(
        root_source,
        None,
        Vec::new(),
        vec![(manifest_document, catalog)],
    )
}

fn external_character_fixture(root_source: &str) -> Fixture {
    let (manifest_document, catalog, external) = akane_character_registration();
    fixture_with_all_registration_inputs_and_base(
        root_source,
        None,
        Vec::new(),
        vec![(manifest_document, catalog)],
        vec![external],
        TypeCheckEnv::standard(),
    )
}

#[derive(Clone)]
struct TestCallableParameter {
    admission: CallableParameterAdmission,
    passing: CallableParameterPassing,
    presence: CallableParameterPresence,
}

impl TestCallableParameter {
    fn exact(ty: TypeKind) -> Self {
        Self {
            admission: CallableParameterAdmission::checked(ty),
            passing: CallableParameterPassing::PositionalOrNamed,
            presence: CallableParameterPresence::Required,
        }
    }

    fn typed_rest(ty: TypeKind) -> Self {
        Self {
            admission: CallableParameterAdmission::checked(ty),
            passing: CallableParameterPassing::RestPositional,
            presence: CallableParameterPresence::Required,
        }
    }
}

struct TestCallableOverload {
    parameters: Vec<TestCallableParameter>,
    result: TypeKind,
    effects: EffectSet,
    spread: SpreadArgumentPolicy,
    generic_issuer: CallableGenericParameterIssuer,
}

impl TestCallableOverload {
    fn strict(parameters: impl IntoIterator<Item = TypeKind>, result: TypeKind) -> Self {
        Self {
            parameters: parameters
                .into_iter()
                .map(TestCallableParameter::exact)
                .collect(),
            result,
            effects: EffectSet::new(),
            spread: SpreadArgumentPolicy::Reject,
            generic_issuer: CallableGenericParameterIssuer::empty(),
        }
    }

    fn with_generic_issuer(mut self, generic_issuer: CallableGenericParameterIssuer) -> Self {
        self.generic_issuer = generic_issuer;
        self
    }

    fn typed_rest(item: TypeKind, result: TypeKind) -> Self {
        Self {
            parameters: vec![TestCallableParameter::typed_rest(item)],
            result,
            effects: EffectSet::new(),
            spread: SpreadArgumentPolicy::TypedRest,
            generic_issuer: CallableGenericParameterIssuer::empty(),
        }
    }

    fn fixed_literal(parameters: impl IntoIterator<Item = TypeKind>, result: TypeKind) -> Self {
        Self {
            parameters: parameters
                .into_iter()
                .map(TestCallableParameter::exact)
                .collect(),
            result,
            effects: EffectSet::new(),
            spread: SpreadArgumentPolicy::FixedLiteralOnly,
            generic_issuer: CallableGenericParameterIssuer::empty(),
        }
    }

    fn effectful(result: TypeKind, effect: &str) -> Self {
        Self {
            parameters: Vec::new(),
            result,
            effects: EffectSet::from_labels([effect]).expect("valid test effect"),
            spread: SpreadArgumentPolicy::Reject,
            generic_issuer: CallableGenericParameterIssuer::empty(),
        }
    }
}

/// Replaces only the accepted environment callable catalog while preserving
/// the source-backed project, nominal generation, and symbol authority. This
/// lets the matrix exercise typed schemas that the environment input codec
/// intentionally cannot author (notably function-value and generic-parameter types).
fn typed_overload_fixture(
    root_source: &str,
    name: &str,
    overloads: Vec<TestCallableOverload>,
) -> Fixture {
    typed_overload_fixture_with_catalog_limits(
        root_source,
        name,
        overloads,
        PRODUCTION_CALLABLE_LIMITS,
    )
}

fn typed_overload_fixture_with_catalog_limits(
    root_source: &str,
    name: &str,
    overloads: Vec<TestCallableOverload>,
    catalog_limits: CallableLimits,
) -> Fixture {
    let callable_path =
        CallablePath::try_new([CallableName::try_new(name).expect("test callable name")])
            .expect("test callable path");
    typed_overload_fixture_at_path(root_source, callable_path, overloads, catalog_limits)
}

fn typed_overload_fixture_at_path(
    root_source: &str,
    callable_path: CallablePath,
    overloads: Vec<TestCallableOverload>,
    catalog_limits: CallableLimits,
) -> Fixture {
    let Fixture {
        project,
        symbols,
        registered,
        root_document,
    } = fixture(root_source, None);
    let accepted = registered.environment().callable_catalog();
    let key = CallableLookupKey::Free(callable_path.clone());
    let package =
        AdapterPackageId::try_new("final-analysis-typed-overloads").expect("adapter package ID");
    let owner = EnvironmentCallableOwner::Adapter(package.clone());
    let provider = CallableProviderId::Adapter(package);
    let mut entries = Vec::with_capacity(overloads.len());
    let mut by_id = HashMap::with_capacity(overloads.len());
    for (ordinal, overload) in overloads.into_iter().enumerate() {
        let (environment_id, record, entry) =
            typed_overload_entry(&owner, &provider, &key, ordinal, overload);
        entries.push(entry);
        assert!(by_id.insert(environment_id, record).is_none());
    }
    let set = NonEmptyCallableSet::try_new(entries, &catalog_limits).expect("test overload set");
    let environment = EnvironmentCallableCatalog::new(
        HashMap::from([(callable_path, set)]),
        HashMap::new(),
        by_id,
    );
    let replacement = Arc::new(
        RegisteredCallableCatalog::try_new(
            accepted.nominal_world().clone(),
            accepted.project().clone(),
            environment,
            accepted.nominal_resolutions().clone(),
        )
        .expect("canonical replacement catalog"),
    );
    let registered = registered.with_callable_catalog_for_test(replacement);
    Fixture {
        project,
        symbols,
        registered,
        root_document,
    }
}

fn typed_overload_entry(
    owner: &EnvironmentCallableOwner,
    provider: &CallableProviderId,
    key: &CallableLookupKey,
    ordinal: usize,
    overload: TestCallableOverload,
) -> (
    EnvironmentCallableId,
    Arc<CallableRecord>,
    CatalogCallableEntry,
) {
    let TestCallableOverload {
        parameters,
        result,
        effects,
        spread,
        generic_issuer,
    } = overload;
    let parameters = parameters
        .into_iter()
        .enumerate()
        .map(|(index, parameter)| {
            CallableParameter::try_new(
                CallableParameterIndex::try_from_usize(index).expect("parameter index"),
                Some(
                    arcweft_lang_syntax::name::CallArgumentName::try_new(&format!("value{index}"))
                        .expect("parameter name"),
                ),
                parameter.admission,
                parameter.passing,
                parameter.presence,
                None,
                None,
            )
            .expect("test callable parameter")
        })
        .collect::<Vec<_>>();
    let group = CallableParameterGroup::try_new(
        CallableGroupIndex::ZERO,
        CallableGroupKind::Initial,
        parameters,
        &PRODUCTION_CALLABLE_LIMITS,
    )
    .expect("test callable group");
    let schema = Arc::new(
        CallableSignatureSchema::try_new(
            vec![group],
            result,
            CallableEffectSchema::Fixed(EffectRow::closed(effects)),
            CallableArgumentPolicy::new(UnknownNamedArgumentPolicy::Reject, spread),
            CallableValidator::Ordinary,
            generic_issuer,
            &PRODUCTION_CALLABLE_LIMITS,
        )
        .expect("test callable schema"),
    );
    let environment_id = EnvironmentCallableId::try_new(
        owner.clone(),
        EnvironmentCallableKind::Function,
        key.clone(),
        CallableOverloadIndex::try_from_usize(ordinal).expect("overload index"),
    )
    .expect("canonical environment identity");
    let record = Arc::new(
        CallableRecord::try_new(
            CallableCandidateId::Environment(environment_id.clone()),
            key.clone(),
            CallableAuthorityRank::Adapter,
            provider.clone(),
            CallableAccess::Environment,
            schema,
            CallableDocumentation::missing(),
            None,
            None,
            Some(test_environment_publication_digest(ordinal)),
            EnvironmentDeclarationOrdinal::try_from_usize(ordinal).expect("declaration ordinal"),
        )
        .expect("test callable record"),
    );
    let entry =
        CatalogCallableEntry::try_new(Arc::clone(&record), Vec::new(), &PRODUCTION_CALLABLE_LIMITS)
            .expect("test callable entry");
    (environment_id, record, entry)
}

fn test_environment_publication_digest(ordinal: usize) -> EnvironmentCallablePublicationDigest {
    let ordinal = u64::try_from(ordinal)
        .expect("test overload ordinal fits the publication digest")
        .checked_add(1)
        .expect("test overload ordinal increment");
    let ordinal = ordinal.to_le_bytes();
    let mut digest = [0; 32];
    digest[..ordinal.len()].copy_from_slice(&ordinal);
    EnvironmentCallablePublicationDigest::from_bytes(digest)
}

fn callable_limits_with_catalog_overloads(max_overloads_per_key: usize) -> CallableLimits {
    let production = PRODUCTION_CALLABLE_LIMITS;
    CallableLimits::for_test(
        production.max_path_segments(),
        production.max_groups_per_callable(),
        production.max_parameters_per_callable(),
        max_overloads_per_key,
        production.max_candidates_per_call(),
        production.max_nested_calls(),
        production.max_recovery_nodes(),
        production.max_diagnostics(),
        production.max_catalog_build_work(),
        production.max_query_work(),
    )
}

fn candidate_boundary_fixture(candidate_count: usize) -> Fixture {
    assert!(
        candidate_count > 0,
        "candidate boundary fixture is non-empty"
    );
    let mut overloads = Vec::with_capacity(candidate_count);
    overloads.push(TestCallableOverload::strict([TypeKind::I64], TypeKind::I64));
    overloads.extend(
        (1..candidate_count).map(|_| TestCallableOverload::strict([TypeKind::U64], TypeKind::U64)),
    );
    typed_overload_fixture_with_catalog_limits(
        "fn caller() { candidate_boundary(1i64); }\n",
        "candidate_boundary",
        overloads,
        callable_limits_with_catalog_overloads(candidate_count),
    )
}

fn checked_callables(
    fixture: &Fixture,
    input: &FinalSemanticAnalysisInput,
) -> (
    Arc<arcweft_lang_hir::project::HirProjectEvaluationTopology>,
    Arc<crate::callable::CheckedCallableCatalog>,
) {
    super::analyzer::freeze_checked_callables_for_test(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        super::FinalSemanticCatalogs::production(&fixture.registered),
        input,
    )
    .expect("checked callable catalog")
}

/// Exercise the transactional query on rejected roots without ever publishing
/// an incomplete project. The public entry point must reject the same source.
fn rejected_match_inputs(world: &Fixture) -> FinalSemanticAnalysis {
    let Err(FinalSemanticAnalysisError::MatchCoverage { source, .. }) = analyze(world) else {
        panic!("non-exhaustive source must block final publication");
    };
    assert!(matches!(
        source.as_ref(),
        super::CheckedSemanticTranscriptError::NonExhaustive { .. }
    ));
    super::analyzer::stage_match_inputs_for_test(
        world.project.analysis_view().expect("executable HIR"),
        &world.symbols,
        FinalSemanticCatalogs::production(&world.registered),
        FinalSemanticAnalysisControl::new(&AtomicBool::new(false)),
    )
    .expect("a rejected Match still has queryable inputs")
}

pub(crate) fn analyze(
    fixture: &Fixture,
) -> Result<FinalSemanticAnalysis, FinalSemanticAnalysisError> {
    let cancellation = AtomicBool::new(false);
    analyze_final_project(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .map_err(super::FinalSemanticProjectError::into_semantic_fixture_error)
}

#[test]
fn trait_requirement_receiver_does_not_require_a_final_local_type() {
    let fixture = fixture(
        r#"
struct RouteInfo { label: String }
pub trait Named {
    type Item
    fn name(self) -> String
}
impl Named for RouteInfo {
    type Item = RouteInfo
    fn name(self) -> String { self.label }
}
flow main() -> String { return "done" }
"#,
        None,
    );
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let ((trait_pattern, trait_local), (impl_pattern, impl_local)) = module
        .items()
        .find_map(|(_, item)| match item.kind() {
            HirItemKind::Trait(trait_item) => {
                let receiver = trait_item.members().iter().find_map(|member| {
                    let arcweft_lang_hir::item::HirTraitMember::Function(function) = member else {
                        return None;
                    };
                    if function.body().is_some() {
                        return None;
                    }
                    function
                        .parameter_groups()
                        .iter()
                        .flat_map(|group| group.parameters())
                        .find_map(|parameter| parameter.receiver())
                        .map(|receiver| (receiver.pattern(), receiver.locals()[0]))
                });
                receiver.map(|trait_receiver| {
                    let impl_receiver = module
                        .items()
                        .find_map(|(_, item)| {
                            let HirItemKind::Impl(implementation) = item.kind() else {
                                return None;
                            };
                            implementation.members().iter().find_map(|member| {
                                let arcweft_lang_hir::item::HirImplMember::Function(function) =
                                    member
                                else {
                                    return None;
                                };
                                function
                                    .parameter_groups()
                                    .iter()
                                    .flat_map(|group| group.parameters())
                                    .find_map(|parameter| parameter.receiver())
                                    .map(|receiver| (receiver.pattern(), receiver.locals()[0]))
                            })
                        })
                        .expect("impl receiver pattern and local");
                    (trait_receiver, impl_receiver)
                })
            }
            _ => None,
        })
        .expect("trait and impl receiver patterns and locals");
    let report = analyze(&fixture).expect("trait signatures retain abstract Self receivers");
    assert!(
        !report.locals().any(|(owner, _)| owner == trait_local),
        "a bodyless trait requirement receiver has no concrete executable local type"
    );
    assert!(
        !report.patterns().any(|(owner, _)| owner == trait_pattern),
        "the abstract receiver pattern is declaration-only and has no runtime pattern fact"
    );
    assert!(
        report.locals().any(|(owner, _)| owner == impl_local),
        "the implementation's receiver is a concrete executable local"
    );
    assert!(
        report.patterns().any(|(owner, _)| owner == impl_pattern),
        "the implementation receiver has a concrete runtime pattern fact"
    );
}

fn analyze_with_assertion_profile(
    fixture: &Fixture,
    profile: AssertionBuildProfile,
) -> Result<FinalSemanticAnalysis, FinalSemanticAnalysisError> {
    let cancellation = AtomicBool::new(false);
    analyze_final_project(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation).with_assertion_build_profile(profile),
    )
    .map_err(super::FinalSemanticProjectError::into_semantic_fixture_error)
}

#[test]
fn checked_unsafe_audit_owns_identity_and_uses_checked_reason_child() {
    let fixture = fixture(
        concat!(
            "fn audited() {\n",
            "    unsafe lifetime @unsafe.audit reason = \"bounded\" {\n",
            "        /// SAFETY: the empty audit body has no escaping value.\n",
            "    };\n",
            "}\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("typed unsafe audit final analysis");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root module");
    let (owner, statement) = module
        .statements()
        .find(|(_, statement)| matches!(statement.kind(), HirStmtKind::UnsafeLifetime { .. }))
        .expect("unsafe statement");
    let HirStmtKind::UnsafeLifetime { audit, .. } = statement.kind() else {
        unreachable!("selected unsafe statement family");
    };
    assert!(matches!(
        audit.identity(),
        HirUnsafeAuditIdentity::Accepted(id)
            if id.as_public_id().as_str() == "unsafe.audit"
    ));

    let checked = report.statement(owner).expect("checked unsafe statement");
    let CheckedStatementPayload::UnsafeAudit(checked_audit) = checked.payload() else {
        panic!("unsafe statement must publish the typed unsafe payload");
    };
    assert_eq!(checked_audit.id().as_public_id().as_str(), "unsafe.audit");
    assert!(checked_audit.has_safety_doc());

    let reason = statement
        .kind()
        .try_child_edges()
        .expect("typed unsafe child inventory")
        .into_iter()
        .find_map(|edge| match (edge.role(), edge.child()) {
            (HirStatementChildRole::UnsafeReason, HirStatementChild::Expression(reason)) => {
                Some(reason)
            }
            _ => None,
        })
        .expect("unsafe reason child");
    assert_eq!(checked_audit.reason(), Some(reason));
    let checked_reason = report.expression(reason).expect("checked unsafe reason");
    assert_eq!(checked_reason.value_type(), Some(&TypeKind::String));
    assert!(checked_reason.effects().is_empty());
}

#[test]
fn checked_unsafe_audit_reason_requires_an_authored_nonempty_literal() {
    for reason in ["\"   \"", "audit_reason"] {
        let source = format!(
            "fn audited(audit_reason: String) {{\n    unsafe lifetime @unsafe.audit reason = {reason} {{\n        /// SAFETY: audit reason fixture\n    }};\n}}\n",
        );
        let fixture = fixture(&source, None);
        let error = analyze(&fixture).expect_err("invalid reason is rejected at semantic sealing");
        assert!(matches!(
            &error,
            FinalSemanticAnalysisError::InvalidUnsafeAuditReason { .. }
        ));
        let diagnostic = error.source_diagnostic().expect("exact reason span");
        assert_eq!(diagnostic.code().unwrap().as_str(), "sema.unsafe.reason");
        let span = diagnostic.span().unwrap();
        assert_eq!(&source[span.range().as_range()], reason);
    }
}

const CHECKED_PROMOTION: &str = "checked lifetime promotion";
const BORROWED_NOMINAL_ARGUMENT: &str = "unsupported nominal argument";

fn checked_promotion(analysis: &FinalSemanticAnalysis) -> &super::CheckedLifetimePromotion {
    let mut promotions =
        analysis
            .expressions()
            .filter_map(|(_, expression)| match expression.resolution() {
                CheckedExpressionResolution::LifetimePromotion(request) => {
                    Some((request, expression))
                }
                _ => None,
            });
    let (request, expression) = promotions.next().expect("checked lifetime promotion");
    assert!(
        promotions.next().is_none(),
        "expected exactly one promotion"
    );
    let receiver = analysis
        .expression(request.receiver())
        .expect("receiver fact");
    assert_eq!(receiver.value_type(), expression.value_type());
    request
}

fn assert_promotion_result(fixture: &Fixture, source: &str, code: &str, expected: &str) {
    let analysis = analyze(fixture);
    if code == CHECKED_PROMOTION {
        let analysis = analysis.unwrap_or_else(|error| panic!("{source}: {error:?}"));
        let request = checked_promotion(&analysis);
        assert_eq!(
            &source[request.source().range().as_range()],
            expected,
            "{source}"
        );
    } else if code == BORROWED_NOMINAL_ARGUMENT {
        let error = analysis.expect_err("runtime schema rejects the nominal argument");
        assert!(
            matches!(error, FinalSemanticAnalysisError::NominalSchemaProjection(
                super::NominalSchemaProjectionError::UnsupportedLeaf { ref path, ref ty }
            ) if path.steps().is_empty() && matches!(ty.as_ref(), TypeKind::BorrowRef { .. })),
            "{source}: {error:?}"
        );
    } else {
        let error = analysis.expect_err("invalid promotion must be rejected");
        let diagnostic = error
            .source_diagnostic()
            .unwrap_or_else(|| panic!("{source}: {error:?}"));
        assert_eq!(diagnostic.code().unwrap().as_str(), code, "{source}");
        let span = diagnostic.span().expect("original promotion source");
        assert_eq!(&source[span.range().as_range()], expected, "{source}");
    }
}

#[test]
fn checked_promotion_retains_the_nearest_audit() {
    let source = r#"
flow main {
    unsafe lifetime @unsafe.outer reason = "outer reason" {
        /// SAFETY: outer audit
        unsafe lifetime @unsafe.inner reason = "inner reason" {
            /// SAFETY: inner audit
            let _ = 42i64.promote_unchecked('flow)
        }
    }
}
"#;
    let fixture = fixture(source, None);
    let analysis = analyze(&fixture).expect("the audited promotion is valid source");
    let request = checked_promotion(&analysis);
    assert_eq!(request.target, arcweft_id::LifetimeScopeKind::Flow);
    assert_eq!(&source[request.receiver_source.range().as_range()], "42i64");
    assert_eq!(&source[request.target_source.range().as_range()], "'flow");
    let super::CheckedLifetimePromotionAuthorization::Audit {
        id,
        declaration_source,
        ..
    } = &request.authorization
    else {
        panic!("the audit supplies the authored authorization");
    };
    assert_eq!(id.as_public_id().as_str(), "unsafe.inner");
    let declaration = &source[declaration_source.range().as_range()];
    assert!(declaration.starts_with("unsafe lifetime @unsafe.inner"));
}

#[test]
fn lifetime_promotion_source_rejects_invalid_static_authority() {
    for (call, code, offending) in [
        (
            "value.promote('flow?)",
            "sema.lifetime.promotion_operands",
            "'flow?",
        ),
        (
            "value.promote('flow.key)",
            "sema.lifetime.promotion_operands",
            "'flow.key",
        ),
        (
            "value.promote('flow, proof = @flow.verify)",
            "sema.lifetime.promotion_operands",
            "@flow.verify",
        ),
        (
            "value.promote('flow, proof = @proof.unknown)",
            "sema.lifetime.promotion_proof",
            "@proof.unknown",
        ),
        (
            "value.promote_unchecked('flow)",
            "sema.lifetime.promotion_audit",
            "value.promote_unchecked('flow)",
        ),
    ] {
        let source = format!("flow verify {{ let value = 42i64; let _ = {call}; }}");
        let fixture = fixture(&source, None);
        let error = analyze(&fixture).expect_err("invalid lifetime promotion authority");
        let diagnostic = error
            .source_diagnostic()
            .unwrap_or_else(|| panic!("{call}: {error:?}"));
        assert_eq!(diagnostic.code().unwrap().as_str(), code, "{call}");
        let span = diagnostic.span().expect("authored operand source");
        assert_eq!(&source[span.range().as_range()], offending, "{call}");
    }
}

#[test]
fn lifetime_promotion_spelling_preserves_a_project_callable() {
    let fixture = fixture(
        r#"
struct Number { value: i64 }
fn promote(number: Number, input: i64) -> i64 { number.value + input }
flow main() -> i64 effects { state.write('flow.input) } {
    'flow.input <- 2i64
    let number = Number { value: 40i64 }
    return promote(number, 'flow.input)
}
"#,
        None,
    );
    analyze(&fixture).expect("the registered project callable takes the checked registry value");
}

#[test]
fn lifetime_promotion_resolves_the_reached_target_activation() {
    for (source, code, offending) in [
        (
            "flow main() { let _ = 42i64.promote('flow); }",
            CHECKED_PROMOTION,
            "42i64.promote('flow)",
        ),
        (
            "flow main() { if true { let _ = 42i64.promote('flow); } }",
            CHECKED_PROMOTION,
            "42i64.promote('flow)",
        ),
        (
            "flow main(need: Need<i64>) {
                let _ = await need with {
                    pending _ => { let _ = 42i64.promote('flow); }
                }
            }",
            CHECKED_PROMOTION,
            "42i64.promote('flow)",
        ),
        (
            "fn lookup() { let _ = 42i64.promote('flow); }",
            "sema.lifetime.promotion_target",
            "'flow",
        ),
        (
            "flow main() { let _ = 42i64.promote('line); }",
            "sema.lifetime.promotion_target",
            "'line",
        ),
        (
            "flow main() { thread { let _ = 42i64.promote('flow); } }",
            "sema.lifetime.promotion_target",
            "'flow",
        ),
        (
            "flow main() { let callback = || { let _ = 42i64.promote('flow); }; }",
            "sema.lifetime.promotion_target",
            "'flow",
        ),
    ] {
        let fixture = fixture(source, None);
        assert_promotion_result(&fixture, source, code, offending);
    }
}

#[test]
fn lifetime_promotion_preserves_the_receiver_type_in_a_generic_argument() {
    let source = "fn pass<T>(value: T) -> T { value }\nflow main() -> String { return pass(\"owned\".promote('flow)); }";
    let fixture = fixture(source, None);
    assert_promotion_result(
        &fixture,
        source,
        CHECKED_PROMOTION,
        "\"owned\".promote('flow)",
    );
}

#[test]
fn lifetime_promotion_reaches_the_attached_line_activation() {
    let source = concat!(
        "pub character akane {}\n",
        "flow main() -> String {\n",
        "    akane(voice=auto)[聞いて。[p]]\n",
        "    with:\n",
        "        let value = 42i64\n",
        "        let _ = value.promote('line)\n",
        "    return \"done\"\n",
        "}\n",
    );
    let fixture = character_nominal_fixture(source);
    assert_promotion_result(&fixture, source, CHECKED_PROMOTION, "value.promote('line)");
}

#[test]
fn lifetime_promotion_cannot_treat_a_borrow_as_an_owned_receiver() {
    for proof in ["", ", proof = @proof.keep"] {
        let source = format!(
            "proof keep() = ()\nflow main(value: &i64) {{ let _ = value.promote('flow{proof}); }}"
        );
        let fixture = fixture(&source, None);
        let error = analyze(&fixture).expect_err("a proof does not make a borrow owned");
        let diagnostic = error
            .source_diagnostic()
            .unwrap_or_else(|| panic!("{error:?}"));
        assert_eq!(
            diagnostic.code().unwrap().as_str(),
            "sema.lifetime.promotion_receiver"
        );
        let span = diagnostic.span().expect("original receiver source");
        assert_eq!(&source[span.range().as_range()], "value");
    }
}

#[test]
fn safe_lifetime_promotion_checks_borrows_in_stored_receiver_types() {
    for (declarations, ty, proof, code) in [
        ("", "Option<&i64>", "", "sema.lifetime.promotion_receiver"),
        (
            "proof keep() = ()",
            "Result<i64, Option<&i64>>",
            ", proof = @proof.keep",
            "sema.lifetime.promotion_receiver",
        ),
        ("", "Slice<i64>", "", "sema.lifetime.promotion_receiver"),
        (
            "struct Summary { value: &i64 }",
            "Summary",
            "",
            "sema.lifetime.promotion_receiver",
        ),
        (
            "enum Summary { Tuple(&i64), Empty }",
            "Summary",
            "",
            "sema.lifetime.promotion_receiver",
        ),
        (
            "enum Summary { Record { value: &i64 }, Empty }",
            "Summary",
            "",
            "sema.lifetime.promotion_receiver",
        ),
        (
            "struct Outer<T> { value: Inner<T> }
             enum Inner<T> { Next(Vec<Outer<T>>), Stored(T) }",
            "Outer<&i64>",
            "",
            "sema.lifetime.promotion_receiver",
        ),
        (
            "enum Growing<T> { Next(Vec<Growing<Option<T>>>), Stored(T) }",
            "Growing<&i64>",
            "",
            "sema.lifetime.promotion_receiver",
        ),
        (
            "enum Growing<T> { Next(Vec<Growing<Option<T>>>), End }",
            "Growing<&i64>",
            "",
            BORROWED_NOMINAL_ARGUMENT,
        ),
        (
            "struct Phantom<T> { value: i64 }",
            "Phantom<&i64>",
            "",
            BORROWED_NOMINAL_ARGUMENT,
        ),
        (
            "struct Summary<T> { value: T }",
            "Summary<i64>",
            "",
            CHECKED_PROMOTION,
        ),
        ("", "Need<&i64>", "", CHECKED_PROMOTION),
    ] {
        let call = format!("value.promote('flow{proof})");
        let source = format!("{declarations}\nflow main(value: {ty}) {{ let _ = {call}; }}");
        let fixture = fixture(&source, None);
        let offending = if code == "sema.lifetime.promotion_receiver" {
            "value"
        } else {
            &call
        };
        assert_promotion_result(&fixture, &source, code, offending);
    }
}

#[test]
fn safe_lifetime_promotion_follows_callable_storage_in_aggregates() {
    for (declarations, build) in [
        ("", "let packed = (7i64, callback)"),
        ("", "let packed = [callback]"),
        ("", "let packed = [callback; 1]"),
        ("", "let packed = Some(callback)"),
        (
            "",
            "let packed: Result<(i64 -> i64 effects {}), i64> = Ok(callback)",
        ),
        (
            "",
            "let packed: Result<i64, (i64 -> i64 effects {})> = Err(callback)",
        ),
        (
            "struct Packed<T> { callback: T }",
            "let packed = Packed { callback }",
        ),
        (
            "struct Packed<T> { callback: T }",
            "let packed = Packed { callback: callback }",
        ),
        (
            "enum Packed { Stored(i64 -> i64 effects {}), Empty }",
            "let packed: Packed = .Stored(callback)",
        ),
        (
            "fn identity<T>(value: T) -> T { value }",
            "let packed = identity((7i64, callback))",
        ),
        (
            "fn pack<T>(value: T) -> Option<T> { Some(value) }",
            "let packed = pack(callback)",
        ),
        (
            "struct Packed<T> { callback: T }",
            "let inner = Packed { callback }; let packed = || -> i64 { let _ = inner; 7i64 }",
        ),
    ] {
        for (body, code, span) in [
            (
                "let _ = loan; value",
                "sema.lifetime.promotion_receiver",
                "packed",
            ),
            ("value", CHECKED_PROMOTION, "packed.promote('flow)"),
        ] {
            let source = format!(
                "{declarations}\nflow main(loan: &i64) {{
                    let callback = |value: i64| -> i64 {{ {body} }};
                    {build};
                    let _ = packed.promote('flow);
                }}"
            );
            let fixture = fixture(&source, None);
            assert_promotion_result(&fixture, &source, code, span);
        }
    }
}

#[test]
fn safe_lifetime_promotion_ignores_callable_arguments_absent_from_storage() {
    for (declarations, value) in [
        ("", "[callback; 0]"),
        (
            "fn discard<T>(value: T) -> Option<T> { let _ = value; None }",
            "discard(callback)",
        ),
        (
            "struct Marker<T> { number: i64 }
             fn mark<T>(value: T) -> Marker<T> { let _ = value; Marker { number: 7i64 } }",
            "mark(callback)",
        ),
    ] {
        let source = format!(
            "{declarations}\nflow main(loan: &i64) {{
                let callback = |value: i64| -> i64 {{ let _ = loan; value }};
                let packed = {value};
                let _ = packed.promote('flow);
            }}"
        );
        let fixture = fixture(&source, None);
        assert_promotion_result(
            &fixture,
            &source,
            CHECKED_PROMOTION,
            "packed.promote('flow)",
        );
    }
}

#[test]
fn safe_lifetime_promotion_checks_only_the_selected_record_field() {
    let pair = "struct Pair<T, U> { borrowed: T, owned: U }";
    for (declarations, build, selected, code) in [
        (
            pair,
            "let pair = Pair { borrowed, owned }",
            "pair.borrowed",
            "sema.lifetime.promotion_receiver",
        ),
        (
            pair,
            "let pair = Pair { borrowed, owned }",
            "pair.owned",
            CHECKED_PROMOTION,
        ),
        (
            pair,
            "let pair = Pair { borrowed: loan, owned }",
            "pair.owned",
            BORROWED_NOMINAL_ARGUMENT,
        ),
        (
            "struct Pair<T, U> { borrowed: T, owned: U }\nstruct Outer<T> { nested: T }",
            "let pair = Pair { borrowed, owned }; let outer = Outer { nested: pair }; let alias = outer",
            "alias.nested.borrowed",
            "sema.lifetime.promotion_receiver",
        ),
        (
            "struct Pair<T, U> { borrowed: T, owned: U }\nfn identity<T>(value: T) -> T { value }",
            "let pair = Pair { borrowed, owned }",
            "identity(pair).borrowed",
            "sema.lifetime.promotion_receiver",
        ),
        (
            "struct Pair<T, U> { borrowed: T, owned: U }\nfn choose_field<T, U>(pair: Pair<T, U>) -> U { pair.owned }",
            "let pair = Pair { borrowed, owned }",
            "choose_field(pair)",
            CHECKED_PROMOTION,
        ),
        (
            "struct Pair<T, U> { borrowed: T, owned: U }\nfn choose_field<T, U>(pair: Pair<T, U>) -> T { pair.borrowed }",
            "let pair = Pair { borrowed, owned }",
            "choose_field(pair)",
            "sema.lifetime.promotion_receiver",
        ),
    ] {
        let source = format!(
            "{declarations}\nflow main(loan: &i64, captured_loan: &i64) {{
                let borrowed = |n: i64| -> i64 {{ let _ = captured_loan; n }};
                let owned = |n: i64| -> i64 {{ n }};
                {build};
                let _ = {selected}.promote('flow);
            }}"
        );
        let call = format!("{selected}.promote('flow)");
        let span = if code == "sema.lifetime.promotion_receiver" {
            selected
        } else {
            &call
        };
        assert_promotion_result(&fixture(&source, None), &source, code, span);
    }
}

#[test]
fn safe_lifetime_promotion_follows_reached_carrier_payloads() {
    for (declarations, value, borrowed) in [
        ("", "option { borrowed }", true),
        ("", "option { owned }", false),
        ("", "result { borrowed }", true),
        ("", "option { try Some(borrowed) }", true),
        (
            "fn failure<T>(value: T) -> Result<i64, T> { Err(value) }",
            "result { let _ = try failure(borrowed); 7i64 }",
            true,
        ),
        (
            "fn success<T>(value: T) -> Result<T, i64> { Ok(value) }",
            "result { let _ = try success(borrowed); 7i64 }",
            false,
        ),
        (
            "fn failure<T>(value: T) -> Result<i64, T> { Err(value) }",
            "result { let inner = result { let _ = try failure(borrowed); 3i64 }; let _ = inner; let _ = try failure(owned); 7i64 }",
            false,
        ),
    ] {
        let source = format!(
            "{declarations}\nflow main(loan: &i64) {{
                let borrowed = |n: i64| -> i64 {{ let _ = loan; n }};
                let owned = |n: i64| -> i64 {{ n }};
                let packed = {value};
                let _ = packed.promote('flow);
            }}"
        );
        assert_promotion_capture_diagnostic(&source, "packed", borrowed);
    }
}

#[test]
fn safe_lifetime_promotion_follows_reached_callable_residuals() {
    let callback = "(i64 -> i64 effects {})";
    let carrier = format!("Result<i64, {callback}>");
    let relay =
        "fn relay<T>(input: Result<i64, T>) -> Result<i64, T> { let _ = try input; Ok(7i64) }";
    for (declarations, build, borrowed) in [
        (
            format!("fn failure<T>(value: T) -> Result<i64, T> {{ Err(value) }}\n{relay}"),
            "let packed = relay(failure(borrowed));".to_owned(),
            true,
        ),
        (
            format!("fn relay(input: {carrier}) -> {carrier} {{ let _ = try input; Ok(7i64) }}"),
            format!("let input: {carrier} = Err(borrowed); let packed = relay(input);"),
            true,
        ),
        (
            relay.to_owned(),
            format!("let input: {carrier} = Err(owned); let packed = relay(input);"),
            false,
        ),
        (
            "fn relay<T>(input: Result<T, i64>) -> Result<i64, i64> { let _ = try input; Ok(7i64) }".to_owned(),
            format!("let input: Result<{callback}, i64> = Ok(borrowed); let packed = relay(input);"),
            false,
        ),
        (
            format!("fn relay(input: {carrier}, failure: {carrier}) -> {carrier} {{
                let local = result {{ let _ = try input; 3i64 }};
                let _ = local;
                let _ = try failure;
                Ok(7i64)
            }}"),
            format!("let input: {carrier} = Err(borrowed); let failure: {carrier} = Err(owned); let packed = relay(input, failure);"),
            false,
        ),
        (
            format!("fn relay(input: {carrier}) -> {carrier} {{
                return Ok(7i64);
                let _ = try input;
                ()
            }}"),
            format!("let input: {carrier} = Err(borrowed); let packed = relay(input);"),
            false,
        ),
        (
            String::new(),
            format!("let relay = |input: {carrier}| -> {carrier} {{ let _ = try input; Ok(7i64) }};
                     let input: {carrier} = Err(borrowed);
                     let packed = relay(input);"),
            true,
        ),
        (
            String::new(),
            format!("let input: {carrier} = Err(borrowed);
                     let relay = || -> {carrier} {{ let _ = try input; Ok(7i64) }};
                     let packed = relay();"),
            true,
        ),
        (
            String::new(),
            format!("let relay: ({carrier} -> {carrier} effects {{}}) = |input| try input;
                     let input: {carrier} = Err(borrowed);
                     let packed = relay(input);"),
            true,
        ),
        (
            String::new(),
            format!("let success: (Option<{callback}> -> Option<{callback}> effects {{}}) = |input| try input;
                     let packed = success(Some(borrowed));"),
            true,
        ),
    ] {
        let source = format!(
            "{declarations}\nflow main(loan: &i64) {{
                let borrowed = |n: i64| -> i64 {{ let _ = loan; n }};
                let owned = |n: i64| -> i64 {{ n }};
                {build}
                let _ = packed.promote('flow);
            }}"
        );
        assert_promotion_capture_diagnostic(&source, "packed", borrowed);
    }
}

#[test]
fn safe_lifetime_promotion_follows_implicit_callable_results() {
    let callback = "(i64 -> i64 effects {})";
    let result = format!("Result<i64, {callback}>");
    let option = format!("Option<{callback}>");
    for (input, output, body, arg, borrowed) in [
        (
            result.as_str(),
            result.as_str(),
            "try keep(_)",
            "Err(borrowed)",
            true,
        ),
        (
            result.as_str(),
            result.as_str(),
            "try keep(_)",
            "Err(owned)",
            false,
        ),
        (
            option.as_str(),
            option.as_str(),
            "try keep(_)",
            "Some(borrowed)",
            true,
        ),
        (callback, callback, "_", "borrowed", true),
        (callback, callback, "keep(_)", "borrowed", true),
        (callback, callback, "keep(_)", "owned", false),
        ("i64", callback, "{ let _ = _; borrowed }", "0i64", true),
        (
            "i64",
            callback,
            "{ let _ = _; let _ = borrowed; owned }",
            "0i64",
            false,
        ),
        (
            callback,
            callback,
            "{ let forwarded = _; |n: i64| -> i64 { forwarded(n) } }",
            "borrowed",
            true,
        ),
    ] {
        let source = format!(
            "fn keep<T>(input: T) -> T {{ input }}
            flow main(loan: &i64) {{
                let borrowed = |n: i64| -> i64 {{ let _ = loan; n }};
                let owned = |n: i64| -> i64 {{ n }};
                let relay: ({input} -> {output} effects {{}}) = {body};
                let argument: {input} = {arg};
                let packed = relay(argument);
                let _ = packed.promote('flow);
            }}"
        );
        assert_promotion_capture_diagnostic(&source, "packed", borrowed);
    }
}

#[test]
fn audited_lifetime_promotion_rejects_borrowed_callable_storage() {
    assert_promotion_capture_diagnostic(
        r#"
flow main(loan: &i64) {
    let callback = |n: i64| -> i64 { let _ = loan; n }
    unsafe lifetime @unsafe.callback reason = "retain the selected callback" {
        /// SAFETY: the callback capture must remain valid in the destination.
        let _ = callback.promote_unchecked('flow)
    }
}
"#,
        "callback",
        true,
    );
}

#[test]
fn safe_lifetime_promotion_checks_nominal_implicit_callable_storage() {
    let callback = "(i64 -> i64 effects {})";
    for (operation, argument, borrowed) in [
        (
            format!("let wrap: ({callback} -> Boxed effects {{}}) = Boxed {{ callback = _ }};"),
            "wrap(borrowed)",
            true,
        ),
        (
            format!("let wrap: ({callback} -> Boxed effects {{}}) = Boxed {{ callback = _ }};"),
            "wrap(owned)",
            false,
        ),
        (
            format!("let read_field: (Boxed -> {callback} effects {{}}) = _.callback;"),
            "read_field(Boxed { callback = borrowed })",
            true,
        ),
        (
            format!("let read_field: (Boxed -> {callback} effects {{}}) = _.callback;"),
            "read_field(Boxed { callback = owned })",
            false,
        ),
    ] {
        let source = format!(
            "struct Boxed {{ callback: {callback} }}
            flow main(loan: &i64) {{
                let borrowed = |n: i64| -> i64 {{ let _ = loan; n }};
                let owned = |n: i64| -> i64 {{ n }};
                {operation}
                let packed = {argument};
                let _ = packed.promote('flow);
            }}"
        );
        assert_promotion_capture_diagnostic(&source, "packed", borrowed);
    }
}

#[test]
fn safe_lifetime_promotion_follows_selected_positional_formal_bindings() {
    let callback = "(i64 -> i64 effects {})";
    let tuple = format!("({callback}, {callback})");
    let array = format!("Array<{callback}, 2>");
    for (declaration, local, selected, discarded) in [
        (
            "fn take<T>((first, _): (T, T)) -> T { first }".to_owned(),
            String::new(),
            "(borrowed, owned)",
            "(owned, borrowed)",
        ),
        (
            String::new(),
            format!("let take = |(first, _): {tuple}| first;"),
            "(borrowed, owned)",
            "(owned, borrowed)",
        ),
        (
            format!("fn take([first, _]: {array}) -> {callback} {{ first }}"),
            String::new(),
            "[borrowed, owned]",
            "[owned, borrowed]",
        ),
        (
            format!("fn take((_, [first, _]): ({callback}, {array})) -> {callback} {{ first }}"),
            String::new(),
            "(owned, [borrowed, owned])",
            "(borrowed, [owned, other_borrowed])",
        ),
    ] {
        for (argument, borrowed) in [(selected, true), (discarded, false)] {
            let source = format!(
                "{declaration}
                flow main(loan: &i64, other_loan: &i64) {{
                    let borrowed = |n: i64| -> i64 {{ let _ = loan; n }};
                    let other_borrowed = |n: i64| -> i64 {{ let _ = other_loan; n }};
                    let owned = |n: i64| -> i64 {{ n }};
                    {local}
                    let packed = take({argument});
                    let _ = packed.promote('flow);
                }}"
            );
            assert_promotion_capture_diagnostic(&source, "packed", borrowed);
        }
    }
}

#[test]
fn safe_lifetime_promotion_follows_record_and_rest_formal_storage() {
    let callback = "(i64 -> i64 effects {})";
    let vector = format!("Vec<{callback}>");
    for (declaration, argument, expected_borrow) in [
        (
            format!("fn keep(Pair {{ right: _, left }}: Pair) -> {callback} {{ left }}"),
            "keep(Pair { right = owned, left = borrowed })",
            true,
        ),
        (
            format!("fn keep(Pair {{ right: _, left: picked }}: Pair) -> {callback} {{ picked }}"),
            "keep(Pair { right = borrowed, left = owned })",
            false,
        ),
        (
            "fn keep(Pair { left: _, ..whole }: Pair) -> Pair { whole }".to_owned(),
            "keep(Pair { left = borrowed, right = owned })",
            true,
        ),
        (
            format!("fn keep([_, ..tail]: Array<{callback}, 2>) -> {vector} {{ tail }}"),
            "keep([owned, borrowed])",
            true,
        ),
        (
            format!("fn keep([_, ..tail]: Array<{callback}, 2>) -> {vector} {{ tail }}"),
            "keep([borrowed, owned])",
            false,
        ),
        (
            format!("fn keep([_, ..tail]: Array<{callback}, 1>) -> {vector} {{ tail }}"),
            "keep([borrowed])",
            false,
        ),
        (
            format!("fn keep(rest: ...{callback}) -> {vector} {{ rest }}"),
            "keep(owned, borrowed)",
            true,
        ),
        (
            format!("fn keep(rest: ...{callback}) -> {vector} {{ rest }}"),
            "keep(owned, owned)",
            false,
        ),
        (
            format!("fn keep(rest: ...{callback}) -> {vector} {{ rest }}"),
            "keep()",
            false,
        ),
        (
            format!("fn keep(rest: ...{callback}) -> {vector} {{ rest }}"),
            "keep(owned, values...)",
            true,
        ),
        (
            format!(
                "fn tail([_, ..rest]: {vector}) -> {vector} {{ rest }}\nfn keep(rest: ...{callback}) -> {vector} {{ tail(rest) }}"
            ),
            "keep(borrowed, owned)",
            false,
        ),
        (
            format!(
                "fn tail([_, ..rest]: {vector}) -> {vector} {{ rest }}\nfn keep(rest: ...{callback}) -> {vector} {{ tail(rest) }}"
            ),
            "keep(owned, values...)",
            true,
        ),
        (
            format!(
                "fn pick([_, selected, ..]: {vector}) -> {callback} {{ selected }}\nfn keep(rest: ...{callback}) -> {callback} {{ pick(rest) }}"
            ),
            "keep(owned, values...)",
            true,
        ),
        (
            format!(
                "fn pick([_, selected, ..]: {vector}) -> {callback} {{ selected }}\nfn keep(rest: ...{callback}) -> {callback} {{ pick(rest) }}"
            ),
            "keep(owned, owned, values...)",
            false,
        ),
    ] {
        let spread = if argument.contains("values...") {
            format!("let values: {vector} = [borrowed, owned];")
        } else {
            String::new()
        };
        let source = format!(
            "struct Pair {{ left: {callback}, right: {callback} }}
             {declaration}
             flow main(loan: &i64) {{
                 let borrowed = |n: i64| -> i64 {{ let _ = loan; n }};
                 let owned = |n: i64| -> i64 {{ n }};
                 {spread}
                 let packed = {argument};
                 let _ = packed.promote('flow);
             }}"
        );
        assert_promotion_capture_diagnostic(&source, "packed", expected_borrow);
    }
}

#[test]
fn safe_lifetime_promotion_follows_selected_variant_formal_payloads() {
    let callback = "(i64 -> i64 effects {})";
    let result = format!("Result<{callback}, {callback}>");
    let some = format!("fn take(.Some(selected): Option<{callback}>) -> {callback} {{ selected }}");
    let ok = format!("fn take(.Ok(selected): {result}) -> {callback} {{ selected }}");
    for (declaration, local, argument, borrowed) in [
        (some.as_str(), "", "Some(borrowed)", true),
        (some.as_str(), "", ".Some(borrowed)", true),
        (some.as_str(), "", "option { borrowed }", true),
        (some.as_str(), "", ".Some(owned)", false),
        (ok.as_str(), "", "Ok(borrowed)", true),
        (
            ok.as_str(),
            "",
            "if choose { Ok(owned) } else { Err(borrowed) }",
            false,
        ),
        (
            &format!("fn take(.Err(selected): {result}) -> {callback} {{ selected }}"),
            "",
            ".Err(borrowed)",
            true,
        ),
        (
            "",
            &format!("let take = |.Some(selected): Option<{callback}>| selected;"),
            "Some(borrowed)",
            true,
        ),
        (
            "fn take<T>(.Full(selected): Slot<T>) -> T { selected }",
            "",
            ".Full(borrowed)",
            true,
        ),
        (
            &format!("fn take(.Both((selected, _)): Pair) -> {callback} {{ selected }}"),
            "",
            ".Both((borrowed, owned))",
            true,
        ),
        (
            &format!("fn take(.Both((selected, _)): Pair) -> {callback} {{ selected }}"),
            "",
            ".Both((owned, borrowed))",
            false,
        ),
        (
            &format!("fn take(.Fields {{ drop: _, keep }}: Pair) -> {callback} {{ keep }}"),
            "",
            ".Fields(drop = owned, keep = borrowed)",
            true,
        ),
        (
            &format!(
                "fn take(.Fields {{ drop: _, keep: selected }}: Pair) -> {callback} {{ selected }}"
            ),
            "",
            ".Fields(drop = borrowed, keep = owned)",
            false,
        ),
    ] {
        let source = format!(
            "enum Slot<T> {{ Empty, Full T }}
             enum Pair {{ Empty, Both ({callback}, {callback}), Fields {{ keep: {callback}, drop: {callback} }} }}
             {declaration}
             flow main(loan: &i64, choose: bool) {{
                 let borrowed = |n: i64| -> i64 {{ let _ = loan; n }};
                 let owned = |n: i64| -> i64 {{ n }};
                 {local}
                 let packed = take({argument});
                 let _ = packed.promote('flow);
             }}"
        );
        assert_promotion_capture_diagnostic(&source, "packed", borrowed);
    }
}

#[test]
fn safe_lifetime_promotion_follows_immutable_pattern_inputs() {
    let callback = "(i64 -> i64 effects {})";
    for (item, body, borrowed) in [
        (
            "borrowed",
            "let (packed, _) = (borrowed, owned); let _ = packed.promote('flow);",
            true,
        ),
        (
            "owned",
            "let (packed, _) = (owned, borrowed); let _ = packed.promote('flow);",
            false,
        ),
        (
            "borrowed",
            "let Pair { drop: _, keep } = Pair { keep = borrowed, drop = owned }; let packed = keep; let _ = packed.promote('flow);",
            true,
        ),
        (
            "owned",
            "let Pair { drop: _, keep } = Pair { keep = owned, drop = borrowed }; let packed = keep; let _ = packed.promote('flow);",
            false,
        ),
        (
            "borrowed",
            "let .Some(packed) = input else { return 0i64 }; let _ = packed.promote('flow);",
            true,
        ),
        (
            "owned",
            "let .Some(packed) = input else { return 0i64 }; let _ = packed.promote('flow);",
            false,
        ),
        (
            "borrowed",
            "if let .Some(packed) = input { let _ = packed.promote('flow); }",
            true,
        ),
        (
            "borrowed",
            "let packed = if let .Some(selected) = input { selected } else { owned }; let _ = packed.promote('flow);",
            true,
        ),
        (
            "borrowed",
            "let packed = match input { .Some(selected) => selected, .None => owned }; let _ = packed.promote('flow);",
            true,
        ),
        (
            "owned",
            "let packed = match input { .Some(selected) => selected, .None => owned }; let _ = packed.promote('flow);",
            false,
        ),
        (
            "borrowed",
            "match input { .Some(packed) => { let _ = packed.promote('flow); }, .None => {} };",
            true,
        ),
        (
            "borrowed",
            "while let .Some(packed) = input { let _ = packed.promote('flow); break; }",
            true,
        ),
    ] {
        let source = format!(
            "struct Pair {{ keep: {callback}, drop: {callback} }}
             flow main(loan: &i64) -> i64 {{
                 let borrowed = |n: i64| -> i64 {{ let _ = loan; n }};
                 let owned = |n: i64| -> i64 {{ n }};
                 let input: Option<{callback}> = .Some({item});
                 {body}
                 return 42i64;
             }}"
        );
        assert_promotion_capture_diagnostic(&source, "packed", borrowed);
    }
}

#[test]
fn safe_lifetime_promotion_observes_only_the_selected_callable_carrier_payload() {
    let callback = "(i64 -> i64 effects {})";
    let carrier = format!("Result<{callback}, {callback}>");
    for (relay, input, borrowed) in [
        (
            format!(
                "let relay = |input: {carrier}, fallback: {callback}| -> {carrier} {{ let _ = try input; Ok(fallback) }};"
            ),
            "relay(Err(borrowed), owned)",
            false,
        ),
        (
            format!("let relay: ({carrier} -> {carrier} effects {{}}) = |input| try input;"),
            "relay(Err(borrowed))",
            false,
        ),
        (
            format!("let relay: ({carrier} -> {carrier} effects {{}}) = |input| try input;"),
            "relay(Ok(borrowed))",
            true,
        ),
    ] {
        let source = format!(
            "flow main(loan: &i64) {{
                let borrowed = |n: i64| -> i64 {{ let _ = loan; n }};
                let owned = |n: i64| -> i64 {{ n }};
                {relay}
                let _ = result {{
                    let success = try {input};
                    let _ = success.promote('flow);
                    7i64
                }};
            }}"
        );
        assert_promotion_capture_diagnostic(&source, "success", borrowed);
    }
}

fn assert_promotion_capture_diagnostic(source: &str, receiver: &str, borrowed: bool) {
    let fixture = fixture(source, None);
    let (code, span) = if borrowed {
        ("sema.lifetime.promotion_receiver", receiver.to_owned())
    } else {
        (CHECKED_PROMOTION, format!("{receiver}.promote('flow)"))
    };
    assert_promotion_result(&fixture, source, code, &span);
}

#[test]
fn safe_lifetime_promotion_propagates_only_changed_nominal_storage() {
    use std::fmt::Write as _;

    let max_nominals =
        super::RuntimeNominalGraphProjectionLimits::PRODUCTION.max_active_nominal_depth;
    for (depth, leaf, code) in [
        (max_nominals - 1, "i64", CHECKED_PROMOTION),
        (180, "i64", "nominal projection limit"),
        (180, "&i64", "sema.lifetime.promotion_receiver"),
    ] {
        let mut declarations = String::new();
        for index in 0..depth {
            writeln!(
                declarations,
                "struct Cell{index} {{ next: Cell{} }}",
                index + 1
            )
            .unwrap();
        }
        let source = format!(
            "{declarations}struct Cell{depth} {{ value: {leaf} }}\n
            flow main(value: Cell0) {{ let _ = value.promote('flow); }}"
        );
        let fixture = fixture(&source, None);
        if code == "nominal projection limit" {
            let error = analyze(&fixture).expect_err("nominal depth exceeds the schema limit");
            assert!(
                matches!(error, FinalSemanticAnalysisError::NominalSchemaProjection(
                super::NominalSchemaProjectionError::SourceGraph(ref error)
            ) if matches!(error.as_ref(), super::RuntimeNominalGraphProjectionError::Limit {
                kind: super::RuntimeNominalGraphProjectionLimitKind::ActiveNominalDepth,
                observed, maximum,
            } if *observed == max_nominals + 1 && *maximum == max_nominals)),
                "{error:?}"
            );
            continue;
        }
        let span = if code == CHECKED_PROMOTION {
            "value.promote('flow)"
        } else {
            "value"
        };
        assert_promotion_result(&fixture, &source, code, span);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "paired source cases share the same diagnostic and exact-span assertions"
)]
fn safe_lifetime_promotion_checks_the_function_value_captures() {
    let borrow = "|| -> i64 { let _ = loan; 42i64 }";
    let owned = "|| -> i64 { 7i64 }";
    for (case, parameter, body, receiver, proof, borrowed) in [
        (
            "direct",
            "loan: &i64",
            String::new(),
            format!("({borrow})"),
            "",
            true,
        ),
        (
            "alias",
            "loan: &i64",
            format!("let callback = {borrow}; let alias = callback;"),
            "alias".into(),
            "",
            true,
        ),
        (
            "captured option",
            "loan: Option<&i64>",
            format!("let callback = {borrow};"),
            "callback".into(),
            "",
            true,
        ),
        (
            "transitive",
            "loan: &i64",
            format!("let inner = {borrow}; let callback = || -> i64 {{ let _ = inner; 7i64 }};"),
            "callback".into(),
            "",
            true,
        ),
        (
            "branch result",
            "loan: &i64, flag: bool",
            format!("let callback = if flag {{ {borrow} }} else {{ {owned} }};"),
            "callback".into(),
            "",
            true,
        ),
        (
            "match result",
            "loan: &i64, flag: bool",
            format!("let callback = match flag {{ true => {borrow}, false => {owned} }};"),
            "callback".into(),
            "",
            true,
        ),
        (
            "if-let result",
            "loan: &i64, flag: Option<i64>",
            format!("let callback = if let .Some(_) = flag {{ {borrow} }} else {{ {owned} }};"),
            "callback".into(),
            "",
            true,
        ),
        (
            "implicit callable",
            "loan: &i64",
            "let mut outer = 1i64
             let callback: (i64) -> Result<Unit, Never> = result { let _ = loan; outer; outer = _; () }"
                .into(),
            "callback".into(),
            "",
            true,
        ),
        (
            "proof",
            "loan: &i64",
            format!("let callback = {borrow};"),
            "callback".into(),
            ", proof = @proof.keep",
            true,
        ),
        (
            "owned capture",
            "number: i64",
            "let callback = || -> i64 { number };".into(),
            "callback".into(),
            "",
            false,
        ),
        (
            "signature",
            "callback: (&i64) -> i64 effects {}",
            String::new(),
            "callback".into(),
            "",
            false,
        ),
        (
            "discarded value",
            "loan: &i64",
            format!("let callback = {{ let discarded = {borrow}; let _ = discarded; {owned} }};"),
            "callback".into(),
            "",
            false,
        ),
        (
            "reassigned binding",
            "loan: &i64",
            format!("let mut callback = {borrow}; callback = {owned};"),
            "callback".into(),
            "",
            false,
        ),
    ] {
        let call = format!("{receiver}.promote('flow{proof})");
        let source =
            format!("proof keep() = ()\nflow main({parameter}) {{\n{body}\nlet _ = {call};\n}}");
        let fixture = fixture(&source, None);
        fixture
            .project
            .analysis_view()
            .unwrap_or_else(|error| panic!("{case}: {error:?}"));
        let (code, offending) = if borrowed {
            let checked_receiver = if case == "direct" {
                borrow
            } else {
                receiver.as_str()
            };
            ("sema.lifetime.promotion_receiver", checked_receiver)
        } else {
            (CHECKED_PROMOTION, call.as_str())
        };
        assert_promotion_result(&fixture, &source, code, offending);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "returned-value fixtures share the exact receiver and promotion span assertions"
)]
fn safe_lifetime_promotion_checks_returned_function_storage() {
    let borrowed = "|_unit: Unit| -> i64 { let _ = loan; 42i64 }";
    let owned = "|_unit: Unit| -> i64 { 7i64 }";
    let signature = "fn factory(loan: &i64) -> ((Unit) -> i64 effects {})";
    let promotion = "callback.promote('flow)";
    let caller = |params: &str, value: &str| {
        format!("flow main({params}) {{\nlet callback = {value}\nlet _ = {promotion}\n}}")
    };
    let ordinary_caller = caller("loan: &i64", "factory(loan)");
    for (_case, source, retains_borrow) in [
        (
            "normal result",
            format!("{signature} {{ {borrowed} }}\n{ordinary_caller}"),
            true,
        ),
        (
            "forward declaration and explicit return",
            format!("{ordinary_caller}\n{signature} {{ return {borrowed} }}"),
            true,
        ),
        (
            "conditional return",
            format!(
                "fn factory(loan: &i64, flag: bool) -> ((Unit) -> i64 effects {{}}) {{
                    if flag {{ return {borrowed} }}
                    {owned}
                }}
                {}",
                caller("loan: &i64, flag: bool", "factory(loan, flag)")
            ),
            true,
        ),
        (
            "unreachable tail",
            format!("{signature} {{ return {owned}\n{borrowed} }}\n{ordinary_caller}"),
            false,
        ),
        (
            "instantiated generic capture",
            format!(
                "fn factory<T>(loan: T) -> ((Unit) -> i64 effects {{}}) {{ {borrowed} }}
                {ordinary_caller}"
            ),
            true,
        ),
        (
            "nested generic applications",
            format!(
                "fn factory<T>(loan: T) -> ((Unit) -> i64 effects {{}}) {{ {borrowed} }}
                 fn forward<U>(loan: U) -> ((Unit) -> i64 effects {{}}) {{ factory(loan) }}\n{}",
                caller("loan: &i64", "forward(loan)")
            ),
            true,
        ),
        (
            "terminal result after a prior parameter group",
            format!(
                "fn factory(loan: &i64)(number: i64) -> ((Unit) -> i64 effects {{}}) {{
                    |_unit: Unit| -> i64 {{ let _ = loan; number }}
                }}
                flow main(loan: &i64) {{
                    let prefix = factory(loan)
                    let callback = prefix(42i64)
                    let _ = {promotion}
                }}"
            ),
            true,
        ),
        (
            "same generic factory with owned input",
            format!(
                "fn factory<T>(loan: T) -> ((Unit) -> i64 effects {{}}) {{ {borrowed} }}\n{}",
                caller("loan: i64", "factory(loan)")
            ),
            false,
        ),
        (
            "borrowed input discarded by factory",
            format!("{signature} {{ let _ = loan; {owned} }}\n{ordinary_caller}"),
            false,
        ),
        (
            "loop break",
            caller(
                "loan: &i64",
                "loop { break || -> i64 { let _ = loan; 42i64 } }",
            ),
            true,
        ),
        (
            "unreachable loop break",
            caller(
                "loan: &i64",
                "loop {
                    break || -> i64 { 7i64 }
                    break || -> i64 { let _ = loan; 42i64 }
                }",
            ),
            false,
        ),
        (
            "break targets an inner loop",
            caller(
                "loan: &i64",
                "loop {
                    let _ = loop { break || -> i64 { let _ = loan; 42i64 } }
                    break || -> i64 { 7i64 }
                }",
            ),
            false,
        ),
    ] {
        let (code, offending) = if retains_borrow {
            ("sema.lifetime.promotion_receiver", "callback")
        } else {
            (CHECKED_PROMOTION, promotion)
        };
        assert_promotion_result(&fixture(&source, None), &source, code, offending);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "argument forwarding fixtures share exact source diagnostic assertions"
)]
fn safe_lifetime_promotion_follows_selected_function_arguments() {
    let callable = "(Unit) -> i64 effects {}";
    let borrowed = "|_unit: Unit| -> i64 { let _ = loan; 42i64 }";
    let owned = "|_unit: Unit| -> i64 { 7i64 }";
    let identity = "fn forward<T>(input: T) -> T { input }";
    let typed = format!("fn forward(input: {callable}) -> ({callable}) {{ input }}");
    let extension = format!("fn forward(self: {callable}) -> ({callable}) {{ self }}");
    let named =
        format!("fn forward(discarded: {callable}, input: {callable}) -> ({callable}) {{ input }}");
    let capture = "|_unit: Unit| -> i64 { let _ = input; 7i64 }";
    for (_case, definition, prefix, result, retains_borrow) in [
        ("typed", typed, "", "forward(borrowed)", true),
        (
            "extension receiver",
            extension.clone(),
            "",
            "borrowed.forward()",
            true,
        ),
        (
            "free call to extension declaration",
            extension,
            "",
            "forward(borrowed)",
            true,
        ),
        ("generic", identity.into(), "", "forward(borrowed)", true),
        (
            "generic owned",
            identity.into(),
            "",
            "forward(owned)",
            false,
        ),
        (
            "nested generic",
            "fn keep<T>(input: T) -> T { input }
             fn forward<U>(input: U) -> U { keep(input) }"
                .into(),
            "",
            "forward(borrowed)",
            true,
        ),
        (
            "captured parameter",
            format!("fn forward(input: {callable}) -> ({callable}) {{ {capture} }}"),
            "",
            "forward(borrowed)",
            true,
        ),
        (
            "captured generic parameter",
            format!("fn forward<T>(input: T) -> ({callable}) {{ {capture} }}"),
            "",
            "forward(borrowed)",
            true,
        ),
        (
            "reordered named arguments",
            named.clone(),
            "",
            "forward(input = borrowed, discarded = owned)",
            true,
        ),
        (
            "discarded named argument",
            named,
            "",
            "forward(input = owned, discarded = borrowed)",
            false,
        ),
        (
            "earlier group",
            format!("fn forward(input: {callable})(number: i64) -> ({callable}) {{ input }}"),
            "let prefix = forward(borrowed)",
            "prefix(42i64)",
            true,
        ),
        (
            "later group",
            format!("fn forward(number: i64)(input: {callable}) -> ({callable}) {{ input }}"),
            "let prefix = forward(42i64)",
            "prefix(borrowed)",
            true,
        ),
        (
            "generic earlier group",
            "fn forward<T>(input: T)(number: i64) -> T { input }".into(),
            "let prefix = forward(borrowed)",
            "prefix(42i64)",
            true,
        ),
    ] {
        let promotion = "callback.promote('flow)";
        let source = format!(
            "{definition}
             flow main(loan: &i64) {{
                 let borrowed = {borrowed}
                 let owned = {owned}
                 {prefix}
                 let callback = {result}
                 let _ = {promotion}
             }}"
        );
        let (code, offending) = if retains_borrow {
            ("sema.lifetime.promotion_receiver", "callback")
        } else {
            (CHECKED_PROMOTION, promotion)
        };
        assert_promotion_result(&fixture(&source, None), &source, code, offending);
    }
}

#[test]
fn safe_lifetime_promotion_converges_recursive_capture_dependencies() {
    let callable = "(Unit) -> i64 effects {}";
    let borrowed = "|_unit: Unit| -> i64 { let _ = loan; 42i64 }";
    let owned = "|_unit: Unit| -> i64 { 7i64 }";
    let call = "callback.promote('flow)";
    let generic = format!(
        "fn choose<A, B, C>(first: A, second: B, third: C, depth: i64) -> ({callable}) {{
             if depth > 0i64 {{
                 choose(second, third, first, depth - 1i64)
             }} else {{
                 |_unit: Unit| -> i64 {{ let _ = first; 42i64 }}
             }}
         }}"
    );
    let values = format!(
        "fn choose(first: {callable}, second: {callable}, third: {callable}, depth: i64) -> ({callable}) {{
             if depth > 0i64 {{
                 choose(second, third, first, depth - 1i64)
             }} else {{
                 first
             }}
         }}"
    );
    let growing = format!(
        "fn grow<T>(value: T, depth: i64) -> ({callable}) {{
             if depth > 0i64 {{
                 let wrapped: Option<T> = option {{ value }}
                 grow(wrapped, depth - 1i64)
             }} else {{ |_unit: Unit| -> i64 {{ let _ = value; 42i64 }} }}
         }}"
    );
    for (definition, application, retains_borrow) in [
        (&generic, "choose(loan, 1i64, 2i64, 2i64)", true),
        (&generic, "choose(1i64, loan, 2i64, 2i64)", true),
        (&generic, "choose(1i64, 2i64, loan, 2i64)", true),
        (&generic, "choose(1i64, 2i64, 3i64, 2i64)", false),
        (&values, "choose(borrowed, owned, owned, 2i64)", true),
        (&values, "choose(owned, borrowed, owned, 2i64)", true),
        (&values, "choose(owned, owned, borrowed, 2i64)", true),
        (&values, "choose(owned, owned, owned, 2i64)", false),
        (&growing, "grow(loan, 2i64)", true),
        (&growing, "grow(7i64, 2i64)", false),
    ] {
        let source = format!(
            "{definition}
             flow main(loan: &i64) {{
                 let borrowed = {borrowed}
                 let owned = {owned}
                 let callback = {application}
                 let _ = {call}
             }}"
        );
        let fixture = fixture(&source, None);
        fixture
            .project
            .analysis_view()
            .unwrap_or_else(|error| panic!("{application}: {error:?}"));
        let (code, offending) = if retains_borrow {
            ("sema.lifetime.promotion_receiver", "callback")
        } else {
            (CHECKED_PROMOTION, call)
        };
        assert_promotion_result(&fixture, &source, code, offending);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the fixture matrix checks both lexical frames and exact diagnostic spans"
)]
fn safe_lifetime_promotion_follows_dynamic_callable_results() {
    let result = "(Unit) -> i64 effects {}";
    let factory_type = format!("(Unit) -> ({result}) effects {{}}");
    let transform_type = format!("({result}) -> ({result}) effects {{}}");
    let borrowed = "|_unit: Unit| -> i64 { let _ = loan; 42i64 }";
    let owned = "|_unit: Unit| -> i64 { 7i64 }";
    let factory = |body: &str| format!("|_input: Unit| -> ({result}) {{ {body} }}");
    let unit_call = |setup: String| format!("{setup}\nlet callback = factory(())");
    let borrowed_factory = factory(borrowed);
    let owned_factory = factory(owned);
    let caller_result = format!(
        "fn make(old: {result}) -> ({transform_type}) {{
            |value: {result}| -> ({result}) {{ let _ = old; value }}
        }}"
    );
    let creator_result = format!(
        "fn make(old: {result}) -> ({transform_type}) {{
            |value: {result}| -> ({result}) {{ let _ = value; old }}
        }}"
    );
    for (case, declaration, body, retains_borrow) in [
        (
            "capture",
            String::new(),
            unit_call(format!("let factory = {borrowed_factory}")),
            true,
        ),
        (
            "explicit return",
            String::new(),
            unit_call(format!(
                "let factory = {}",
                factory(&format!("return {borrowed}"))
            )),
            true,
        ),
        (
            "callee capture discarded",
            String::new(),
            unit_call(format!(
                "let factory = {}",
                factory(&format!("let _ = loan; {owned}"))
            )),
            false,
        ),
        (
            "branch",
            String::new(),
            unit_call(format!(
                "let factory = if flag {{ {borrowed_factory} }} else {{ {owned_factory} }}"
            )),
            true,
        ),
        (
            "invocation parameter",
            String::new(),
            format!(
                "let factory = |input: {result}| -> ({result}) {{ input }}
                let callback = factory({borrowed})"
            ),
            true,
        ),
        (
            "source result supplies a closure",
            format!("fn make(loan: &i64) -> ({factory_type}) {{ {borrowed_factory} }}"),
            unit_call("let factory = make(loan)".into()),
            true,
        ),
        (
            "captured callable parameter of the creator",
            format!(
                "fn make(value: {result}) -> ({factory_type}) {{ {} }}",
                factory("value")
            ),
            unit_call(format!("let factory = make({borrowed})")),
            true,
        ),
        (
            "nested dynamic result",
            String::new(),
            unit_call(format!(
                "let make = |_unit: Unit| -> ({factory_type}) {{ {borrowed_factory} }}
                let factory = make(())"
            )),
            true,
        ),
        (
            "named function value",
            format!("fn make(loan: &i64) -> ({result}) {{ {borrowed} }}"),
            format!(
                "let factory: (&i64) -> ({result}) effects {{}} = make
                let callback = factory(loan)"
            ),
            true,
        ),
        (
            "parameter supplies a callee",
            format!("fn apply(factory: {factory_type}) -> ({result}) {{ factory(()) }}"),
            format!("let callback = apply({borrowed_factory})"),
            true,
        ),
        (
            "returned creator argument",
            creator_result,
            format!(
                "let factory = make({borrowed})
                let callback = factory({owned})"
            ),
            true,
        ),
        (
            "returned invocation argument",
            caller_result.clone(),
            format!(
                "let factory = make({owned})
                let callback = factory({borrowed})"
            ),
            true,
        ),
        (
            "discarded creator argument",
            caller_result,
            format!(
                "let factory = make({borrowed})
                let callback = factory({owned})"
            ),
            false,
        ),
    ] {
        let promote = "callback.promote('flow)";
        let source = format!(
            "{declaration}
            flow main(loan: &i64, flag: bool) {{
                {body}
                let _ = {promote}
            }}"
        );
        let fixture = fixture(&source, None);
        fixture
            .project
            .analysis_view()
            .unwrap_or_else(|error| panic!("{case}: {error:?}"));
        let (code, offending) = if retains_borrow {
            ("sema.lifetime.promotion_receiver", "callback")
        } else {
            (CHECKED_PROMOTION, promote)
        };
        assert_promotion_result(&fixture, &source, code, offending);
    }
}

#[test]
fn safe_lifetime_promotion_rejects_a_factory_with_no_capture_witness() {
    let source = r#"
proof keep() = ()
flow main(factory: (Unit) -> ((Unit) -> i64 effects {}) effects {}) {
    let callback = factory(())
    let _ = callback.promote('flow, proof = @proof.keep)
}
"#;
    let fixture = fixture(source, None);
    let error =
        analyze(&fixture).expect_err("a signature cannot prove ownership of the returned captures");
    assert!(
        matches!(
            error,
            FinalSemanticAnalysisError::LifetimePromotionUnresolvedReceiver { .. }
        ),
        "{error:?}"
    );
    assert_promotion_result(
        &fixture,
        source,
        "sema.lifetime.promotion_receiver",
        "callback",
    );
}

#[test]
fn safe_lifetime_promotion_applies_specialized_declaration_storage() {
    let make = "fn make<T>(value: T) -> ((Unit) -> i64 effects {}) {
        |_unit: Unit| -> i64 { let _ = value; 42i64 }
    }";
    let direct = "let factory: (&i64) -> ((Unit) -> i64 effects {}) effects {} = make";
    let alias = "let scheme = make
        let factory: (&i64) -> ((Unit) -> i64 effects {}) effects {} = scheme";
    let wrapper = "fn relay<T>(value: T) -> ((Unit) -> i64 effects {}) {
        let factory: (T) -> ((Unit) -> i64 effects {}) effects {} = make
        factory(value)
    }";
    for (setup, invocation, borrowed) in [
        (direct, "factory(loan)", true),
        (alias, "factory(loan)", true),
        (
            "let factory: (i64) -> ((Unit) -> i64 effects {}) effects {} = make",
            "factory(7i64)",
            false,
        ),
        ("", "relay(loan)", true),
        ("", "relay(7i64)", false),
        ("", "relay_distinct(7i64, loan)", true),
        ("", "relay_distinct(loan, 7i64)", false),
        ("let factory = make", "factory(loan)", true),
        ("let factory = make", "factory(7i64)", false),
        (
            "let factory = if flag { make } else { discard }",
            "factory(loan)",
            true,
        ),
        (
            "let factory: (&i64) -> ((Unit) -> i64 effects {}) effects {} = if flag { make } else { discard }",
            "factory(loan)",
            true,
        ),
        (
            "let factory: (Array<&i64, 0>) -> ((Unit) -> i64 effects {}) effects {} = make",
            "factory(empty)",
            false,
        ),
        (
            "let factory: (Array<&i64, 1>) -> ((Unit) -> i64 effects {}) effects {} = make",
            "factory([loan])",
            true,
        ),
    ] {
        let source = format!(
            "{make}\n{wrapper}
            fn discard<T>(_value: T) -> ((Unit) -> i64 effects {{}}) {{
                |_unit: Unit| -> i64 {{ 42i64 }}
            }}
            fn first<A, B>(left: A, _right: B) -> ((Unit) -> i64 effects {{}}) {{
                |_unit: Unit| -> i64 {{ let _ = left; 42i64 }}
            }}
            fn select_factory<X, Y>(_left: X, _right: Y) -> ((Y, X) -> ((Unit) -> i64 effects {{}}) effects {{}}) {{
                let factory: (Y, X) -> ((Unit) -> i64 effects {{}}) effects {{}} = first
                factory
            }}
            fn relay_distinct<X, Y>(left: X, right: Y) -> ((Unit) -> i64 effects {{}}) {{
                let factory = select_factory(left, right)
                factory(right, left)
            }}
            flow main(loan: &i64, empty: Array<&i64, 0>, flag: bool) {{
            {setup}
            let callback = {invocation}
            let _ = callback.promote('flow)
        }}"
        );
        let fixture = fixture(&source, None);
        fixture
            .project
            .analysis_view()
            .unwrap_or_else(|error| panic!("{setup} {invocation}: {error:?}"));
        let (code, span) = if borrowed {
            ("sema.lifetime.promotion_receiver", "callback")
        } else {
            (CHECKED_PROMOTION, "callback.promote('flow)")
        };
        assert_promotion_result(&fixture, &source, code, span);
    }
}

#[test]
fn safe_lifetime_promotion_checks_retained_continuation_inputs() {
    for (parameter, code) in [
        ("&i64", "sema.lifetime.promotion_receiver"),
        ("i64", CHECKED_PROMOTION),
    ] {
        let source = format!(
            "fn carry(loan: {parameter})(middle: i64)(last: i64) -> i64 {{
                let _ = loan;
                middle + last
            }}
            flow main(loan: {parameter}) {{
                let prefix = carry(loan)
                let callback = prefix(2i64)
                let _ = callback.promote('flow)
            }}"
        );
        let fixture = fixture(&source, None);
        let span = if code == CHECKED_PROMOTION {
            "callback.promote('flow)"
        } else {
            "callback"
        };
        assert_promotion_result(&fixture, &source, code, span);
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the fixture matrix checks each group and the exact diagnostic span"
)]
fn safe_lifetime_promotion_follows_invoked_returned_prefixes() {
    let result = "(Unit) -> i64 effects {}";
    let captured = "|_unit: Unit| -> i64 { let _ = early; 42i64 }";
    let discarded = "let _ = early; |_unit: Unit| -> i64 { 42i64 }";
    let callable = format!("({result}) -> ({result}) effects {{}}");
    let forwarded = |retained, ignored| {
        format!(
        "fn stage(first: {result})(second: {result}) -> ({result}) {{ let _ = {ignored}; {retained} }}
         fn deliver(first: {result}) -> ({callable}) {{ stage(first) }}"
    )
    };
    let staged = |body| {
        format!(
            "fn stage<T>(early: T)(_unit: Unit) -> ({result}) {{ {body} }}
         fn deliver<T>(early: T) -> ((Unit) -> ({result}) effects {{}}) {{ stage(early) }}"
        )
    };
    let two_suffix_groups = format!(
        "fn stage<T>(early: T)(late: &i64)(_unit: Unit) -> ({result}) {{
             let _ = early
             |_unit: Unit| -> i64 {{ let _ = late; 42i64 }}
         }}
         fn deliver<T>(early: T) -> ((&i64) -> ((Unit) -> ({result}) effects {{}}) effects {{}}) {{ stage(early) }}"
    );
    let poly_prefix = format!(
        "fn stage<A, B>(early: A)(late: B) -> ({result}) {{
        |_unit: Unit| -> i64 {{ let _ = early; let _ = late; 42i64 }}
    }}"
    );
    let enclosing_generic = format!(
        "{poly_prefix}
        fn relay<T>(value: T) -> ({result}) {{
            let create = |seed: T| {{ stage(seed) }}
            let partial = create(value)
            partial(\"late\")
        }}"
    );
    let two_poly_suffix_groups = format!(
        "fn stage<A, B, C>(early: A)(middle: B)(late: C) -> ({result}) {{
        let _ = middle
        |_unit: Unit| -> i64 {{ let _ = early; let _ = late; 42i64 }}
    }}"
    );
    for (definition, invocation, borrowed) in [
        (staged(captured), "deliver(loan)(())", true),
        (staged(discarded), "deliver(loan)(())", false),
        (staged(captured), "deliver(7i64)(())", false),
        (
            forwarded("first", "second"),
            "deliver(borrowed)(owned)",
            true,
        ),
        (
            forwarded("second", "first"),
            "deliver(borrowed)(owned)",
            false,
        ),
        (
            forwarded("second", "first"),
            "deliver(owned)(borrowed)",
            true,
        ),
        (two_suffix_groups.clone(), "deliver(7i64)(loan)(())", true),
        (two_suffix_groups, "deliver(7i64)(loan)", true),
        (
            poly_prefix.clone(),
            "{ let create = |seed: i64| { stage(seed) }; let partial = create(7i64); let _ = partial(\"owned\"); partial(loan) }",
            true,
        ),
        (
            poly_prefix.clone(),
            "{ let create = |seed: i64| { stage(seed) }; let partial = create(7i64); let _ = partial(loan); partial(\"owned\") }",
            false,
        ),
        (
            poly_prefix,
            "{ let create = |seed: i64| { stage(seed) }; let scheme = create(7i64); let partial: (&i64) -> ((Unit) -> i64 effects {}) effects {} = scheme; partial(loan) }",
            true,
        ),
        (enclosing_generic.clone(), "relay(loan)", true),
        (enclosing_generic, "relay(7i64)", false),
        (
            two_poly_suffix_groups.clone(),
            "{ let create = |seed: i64| { stage(seed) }; let partial = create(7i64); let second: (String) -> ((Unit) -> i64 effects {}) effects {} = partial(loan); second(\"owned\") }",
            false,
        ),
        (
            two_poly_suffix_groups.clone(),
            "{ let create = |seed: i64| { stage(seed) }; let partial = create(7i64); let second = partial(loan); second(\"owned\") }",
            false,
        ),
        (
            two_poly_suffix_groups.clone(),
            "{ let create = |seed: i64| { stage(seed) }; let partial = create(7i64); let second = partial(\"owned\"); second(loan) }",
            true,
        ),
        (
            two_poly_suffix_groups,
            "{ let create = |seed: i64| { stage(seed) }; let partial = create(7i64); let second: (&i64) -> ((Unit) -> i64 effects {}) effects {} = partial(\"owned\"); second(loan) }",
            true,
        ),
    ] {
        let source = format!(
            "{definition}\nflow main(loan: &i64, captured_loan: &i64) {{
            let borrowed = |_unit: Unit| -> i64 {{ let _ = captured_loan; 1i64 }}
            let owned = |_unit: Unit| -> i64 {{ 2i64 }}
            let callback = {invocation}
            let _ = callback.promote('flow)
        }}"
        );
        let fixture = fixture(&source, None);
        fixture
            .project
            .analysis_view()
            .unwrap_or_else(|error| panic!("{invocation}: {error:?}"));
        let (code, span) = if borrowed {
            ("sema.lifetime.promotion_receiver", "callback")
        } else {
            (CHECKED_PROMOTION, "callback.promote('flow)")
        };
        assert_promotion_result(&fixture, &source, code, span);
    }
}

#[test]
fn lifetime_promotion_audit_stops_at_independent_execution() {
    for (body, code, offending) in [
        (
            "if true { let _ = value.promote_unchecked('flow); }",
            CHECKED_PROMOTION,
            "value.promote_unchecked('flow)",
        ),
        (
            "thread { let value = 42i64; let _ = value.promote_unchecked('flow); }",
            "sema.lifetime.promotion_audit",
            "value.promote_unchecked('flow)",
        ),
        (
            "let callback = || { let value = 42i64; let _ = value.promote_unchecked('flow); };",
            "sema.lifetime.promotion_audit",
            "value.promote_unchecked('flow)",
        ),
        (
            "thread { unsafe lifetime @unsafe.inner reason = \"inner\" { let _ = 42i64.promote_unchecked('flow); } }",
            "sema.lifetime.promotion_target",
            "'flow",
        ),
    ] {
        let source = format!(
            "flow main() {{ unsafe lifetime @unsafe.outer reason = \"outer\" {{
                let value = 42i64;
                {body}
            }} }}"
        );
        let fixture = fixture(&source, None);
        assert_promotion_result(&fixture, &source, code, offending);
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one integration fixture proves source-order line-plan calls, bindings, output, and checked edges together"
)]
fn dialogue_line_plan_bindings_are_inferred_in_source_order() {
    let fixture = character_nominal_fixture(concat!(
        "pub character akane {}\n",
        "flow line_handles() -> String {\n",
        "    let (_, cue) = akane(voice=auto)[聞いて。[p]]\n",
        "    with:\n",
        "        let actor = akane.stage.acquire(scope=line)\n",
        "        at(0.20s):\n",
        "            actor.look(.normal)\n",
        "        let later_actor = akane.stage.acquire(scope=line)\n",
        "        let cue = at(0.42s):\n",
        "            later_actor.look(.normal, crossfade=120ms)\n",
        "        let voice = line.voice_handle()\n",
        "        out (voice, cue)\n",
        "    return \"done\"\n",
        "}\n",
    ));
    fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .accept_symbol_generation(&fixture.symbols)
        .expect("accepted symbol generation")
        .into_evaluation_topology()
        .unwrap_or_else(|error| panic!("line-plan evaluation topology: {error:?}"));
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let hir_closure_captures = module
        .expressions()
        .filter_map(|(_, expression)| match expression.kind() {
            HirExprKind::Closure(closure) => Some(closure.captures().len()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(hir_closure_captures, [1, 1], "HIR scheduled captures");
    let report = analyze(&fixture)
        .unwrap_or_else(|error| panic!("typed Dialogue line-plan bindings: {error:?}"));
    let character = CharacterId::try_new("character.akane").expect("Character identity");
    let acquire = report
        .calls()
        .find(|(_, call)| {
            call.selected_application().is_some_and(|application| {
                application.core().candidates().selected().id()
                    == &CallableCandidateId::StageMethod(StageMethodId::Acquire)
            })
        })
        .map(|(_, call)| call)
        .expect("exact stage acquire call");
    let acquire_application = selected_application(acquire);
    assert_eq!(
        acquire_application.result().value_type(),
        Some(&TypeKind::StageActorHandle(StageActorHandleType::Exact(
            character.clone()
        )))
    );
    let crate::callable::CheckedCallReceiverProjection::Contextual {
        kind,
        source: acquire_receiver,
        ty: acquire_receiver_type,
    } = acquire_application.core().execution().receiver()
    else {
        panic!("stage acquire retains its contextual Character stage receiver");
    };
    assert_eq!(
        *kind,
        crate::callable::CheckedCallContextualReceiverKind::CharacterStage
    );
    assert_eq!(
        acquire_receiver_type,
        &TypeKind::StageApi(character.clone())
    );
    let acquire_operands = acquire_application.core().runtime_operands();
    assert_eq!(
        acquire_operands
            .iter()
            .filter(|operand| matches!(
                **operand,
                crate::callable::CheckedCallRuntimeOperand::Receiver { .. }
            ))
            .count(),
        0,
        "stage acquire has no physical receiver operand",
    );
    assert_eq!(
        acquire_operands.len(),
        1,
        "the required scope argument remains a physical call operand",
    );
    assert_eq!(acquire_operands[0].abi_position(), 0);
    let acquire_receiver_expression = report
        .expression(acquire_receiver.owner())
        .expect("stage receiver expression fact");
    assert_eq!(
        acquire_receiver_expression
            .execution_plan()
            .expect("contextual stage expression execution")
            .value(),
        super::CheckedRuntimeValueDisposition::Omit
    );
    assert_eq!(
        acquire_receiver_expression
            .execution_plan()
            .expect("contextual stage expression execution")
            .structural_reason(),
        Some(super::CheckedStructuralExecutionReason::ContextualCapability)
    );
    let look = report
        .calls()
        .find(|(_, call)| {
            call.selected_application().is_some_and(|application| {
                application.core().candidates().selected().id()
                    == &CallableCandidateId::StageMethod(StageMethodId::Look)
            })
        })
        .map(|(_, call)| call)
        .expect("exact stage look call");
    assert_eq!(
        selected_application(look).result().value_type(),
        Some(&TypeKind::CueHandle)
    );
    let look_application = selected_application(look);
    let crate::callable::CheckedCallReceiverProjection::Operand { .. } =
        look_application.core().execution().receiver()
    else {
        panic!("stage look retains its physical actor handle receiver");
    };
    assert_eq!(
        look_application
            .core()
            .runtime_operands()
            .iter()
            .filter(|operand| matches!(
                **operand,
                crate::callable::CheckedCallRuntimeOperand::Receiver { .. }
            ))
            .count(),
        1,
        "stage look keeps exactly one physical receiver operand",
    );
    let voice = report
        .calls()
        .find(|(_, call)| {
            call.selected_application().is_some_and(|application| {
                application.core().candidates().selected().id()
                    == &CallableCandidateId::LineContextMethod(LineContextMethodId::VoiceHandle)
            })
        })
        .map(|(_, call)| call)
        .expect("contextual line voice handle call");
    let voice_application = selected_application(voice);
    assert_eq!(
        voice_application.result().value_type(),
        Some(&TypeKind::VoiceHandle)
    );
    let crate::callable::CheckedCallReceiverProjection::Contextual {
        kind,
        source: voice_receiver,
        ty: voice_receiver_type,
    } = voice_application.core().execution().receiver()
    else {
        panic!("voice handle retains its contextual line receiver");
    };
    assert_eq!(
        *kind,
        crate::callable::CheckedCallContextualReceiverKind::LineContext
    );
    assert_eq!(voice_receiver_type, &TypeKind::LineContext);
    assert!(voice_application.core().runtime_operands().is_empty());
    let voice_receiver_expression = report
        .expression(voice_receiver.owner())
        .expect("line receiver expression fact");
    assert_eq!(
        voice_receiver_expression
            .execution_plan()
            .expect("contextual line expression execution")
            .value(),
        super::CheckedRuntimeValueDisposition::Omit
    );
    assert_eq!(
        voice_receiver_expression
            .execution_plan()
            .expect("contextual line expression execution")
            .structural_reason(),
        Some(super::CheckedStructuralExecutionReason::ContextualCapability)
    );
    let schedule_calls = report
        .calls()
        .filter_map(|(_, call)| call.selected_application())
        .filter(|application| {
            application.core().candidates().selected().id()
                == &CallableCandidateId::LineSchedule(LineScheduleCallableId::At)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        schedule_calls.len(),
        4,
        "each schedule has a prefix and completion"
    );
    assert_eq!(
        schedule_calls
            .iter()
            .filter(|application| matches!(
                application.result(),
                crate::callable::CheckedCallResult::Continuation(_)
            ))
            .count(),
        2,
        "both anchors remain checked prefix applications",
    );
    assert_eq!(
        schedule_calls
            .iter()
            .filter(|application| matches!(
                application.core().candidates().selected().state(),
                crate::callable::ResolvedCallableState::Continuation(_)
            ))
            .count(),
        2,
        "both callbacks complete the same curried schedule authority",
    );
    for (owner, call) in report.calls() {
        let Some(application) = call.selected_application() else {
            continue;
        };
        if application.core().candidates().selected().id()
            != &CallableCandidateId::LineSchedule(LineScheduleCallableId::At)
        {
            continue;
        }
        let plan = report
            .expression(owner)
            .and_then(super::CheckedExpression::execution_plan)
            .expect("line schedule execution plan");
        if matches!(
            application.result(),
            crate::callable::CheckedCallResult::Continuation(_)
        ) {
            assert_eq!(
                plan.call_disposition(),
                Some(super::CheckedRuntimeCallDisposition::FusedLineSchedulePrefix),
            );
            assert_eq!(plan.value(), super::CheckedRuntimeValueDisposition::Omit);
        } else {
            assert!(plan.executes_as_runtime_call());
            assert_eq!(
                application.result().value_type(),
                Some(&TypeKind::CueHandle)
            );
        }
    }
    let scheduled_closures = report
        .expressions()
        .filter_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Closure(closure) => Some(closure),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(scheduled_closures.len(), 2);
    for closure in scheduled_closures {
        let [capture] = closure.captures() else {
            panic!("scheduled actor callback retains one captured local");
        };
        assert_eq!(
            report.local(capture.local()).map(super::CheckedBinding::ty),
            Some(&TypeKind::StageActorHandle(StageActorHandleType::Exact(
                character.clone()
            ))),
        );
    }
    assert!(!report.calls().any(|(_, call)| {
        call.selected_application().is_some_and(|application| {
            matches!(
                application.core().candidates().selected().id(),
                CallableCandidateId::CapacityMethod(_)
            ) && application.result().value_type() == Some(&TypeKind::VoiceHandle)
        })
    }));
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let dialogue_owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::AttachedContentApplication(application) = expression.kind() else {
                return None;
            };
            let arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::DialogueLine {
                target: _,
                plan: _,
                coordinates: _,
            } = application.family()
            else {
                return None;
            };
            Some(owner)
        })
        .expect("typed Dialogue application owner");
    assert_dialogue_application_result_authority(
        &report,
        dialogue_owner,
        &TypeKind::DialogueLine(Box::new(TypeKind::Tuple(vec![
            TypeKind::VoiceHandle,
            TypeKind::CueHandle,
        ]))),
    );
    assert_dialogue_application_edges(&report, module);
}

#[test]
fn character_stage_cannot_be_captured_as_a_local_value() {
    let fixture = character_nominal_fixture(concat!(
        "pub character akane {}\n",
        "flow main() -> String {\n",
        "    let stage_alias = akane.stage\n",
        "    return \"done\"\n",
        "}\n",
    ));
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let expressions = module
        .expressions()
        .map(|(owner, expression)| format!("{owner:?}: {:?}", expression.kind()))
        .collect::<Vec<_>>();
    let result = analyze(&fixture);
    assert!(
        matches!(
            &result,
            Err(
                FinalSemanticAnalysisError::ContextualCapabilityRequiresDirectReceiver { .. }
                    | FinalSemanticAnalysisError::ExpressionTypeUnavailable { .. }
            )
        ),
        "StageApi alias must fail final semantic admission: {result:?}; HIR: {expressions:?}"
    );
}

#[test]
fn line_context_alias_cannot_call_voice_handle() {
    let fixture = character_nominal_fixture(concat!(
        "pub character akane {}\n",
        "flow line_handles() -> String {\n",
        "    let (_, cue) = akane(voice=auto)[聞いて。[p]]\n",
        "    with:\n",
        "        let line_alias = line\n",
        "        let voice = line_alias.voice_handle()\n",
        "        out (voice, cue)\n",
        "    return \"done\"\n",
        "}\n",
    ));
    fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .accept_symbol_generation(&fixture.symbols)
        .expect("accepted symbol generation")
        .into_evaluation_topology()
        .unwrap_or_else(|error| panic!("capability-alias evaluation topology: {error:?}"));

    let Err(FinalSemanticAnalysisError::UnknownValuePath {
        owner,
        path,
        path_source,
        ..
    }) = analyze(&fixture)
    else {
        panic!("the line capability cannot be read as an alias");
    };
    assert_eq!(path.lexical_name(), Some("line"));
    assert_eq!(
        &fixture.root_document.text()[path_source.range().as_range()],
        "line"
    );
    let module = fixture
        .project
        .analysis_view()
        .unwrap()
        .module(&CanonicalModulePath::crate_root())
        .unwrap();
    assert!(matches!(
        module.resolve_expr(owner).unwrap().kind(),
        HirExprKind::Path(_)
    ));
}

fn assert_dialogue_application_result_authority(
    report: &FinalSemanticAnalysis,
    owner: arcweft_lang_hir::identity::ExprId,
    expected: &TypeKind,
) {
    let expression = report
        .expression(owner)
        .expect("Dialogue application expression fact");
    let call = report.call(owner).expect("Dialogue application call fact");
    let application = selected_application(call);
    assert_eq!(expression.value_type(), Some(expected));
    assert_eq!(application.result().value_type(), Some(expected));
    let core = application.core();
    let template = core.candidates().selected().schema().value_type().unwrap();
    assert_eq!(
        &core.solution().instantiate_result(template).unwrap(),
        expected
    );
}

fn assert_dialogue_application_edges(report: &FinalSemanticAnalysis, module: &HirModule) {
    let (dialogue_owner, _) = module
        .expressions()
        .find(|(_, expression)| {
            let HirExprKind::AttachedContentApplication(application) = expression.kind() else {
                return false;
            };
            matches!(
                application.family(),
                arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::DialogueLine {
                    target: _,
                    plan: _,
                    coordinates: _,
                }
            )
        })
        .expect("AttachedContentApplication owner");
    let dialogue_edges = report
        .checked_child_edges(dialogue_owner)
        .expect("Dialogue line-plan child edges have checked evidence");
    assert!(
        dialogue_edges
            .iter()
            .all(|edge| matches!(edge.role(), CheckedExpressionChildRole::DialogueTarget))
    );
}

#[test]
fn let_else_publishes_success_bindings_after_a_diverging_failure_body() {
    let fixture = fixture(
        concat!(
            "flow main() -> String {\n",
            "    let Some(route) = Some(@flow.done) else {\n",
            "        return \"missing\"\n",
            "    }\n",
            "    goto route\n",
            "}\n",
            "flow done() -> String { return \"done\" }\n",
        ),
        None,
    );
    analyze(&fixture).expect("typed LetElse with diverging failure body");
}

#[test]
fn compact_choice_goto_owns_canonical_ids_and_exact_flow_target() {
    let fixture = fixture(
        r#"
flow main {
    scope dream {
        choice @.first {
            @.next "Next" -> @flow.done
        }
    }
}


flow done() -> String {
    return "done"
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("static Choice goto analysis");
    let choice = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Choice(choice) => Some((expression, choice)),
            _ => None,
        })
        .expect("one checked Choice expression");
    assert_eq!(choice.0.value_type(), Some(&TypeKind::Never));
    assert_eq!(
        choice.1.public_id().map(arcweft_id::PublicId::as_str),
        Some("choice.main.dream.first")
    );
    assert_eq!(
        choice
            .1
            .routes()
            .options()
            .iter()
            .map(|option| option.id().as_str())
            .collect::<Vec<_>>(),
        ["choice.main.dream.first.next"]
    );
    let [row] = choice.1.routes().options() else {
        panic!("one checked Choice goto")
    };
    assert_eq!(row.target().unwrap().public_id().as_str(), "flow.done");
}

#[test]
fn relative_choice_ids_share_statement_and_expression_scope_names() {
    let fixture = fixture(
        r#"
flow main() -> Never {
    scope rain {
        return scope window {
            choice @.first {
                @.next "Next" -> @flow.done
            }
        }
    }
}
flow done() -> String { return "done" }
"#,
        None,
    );
    let report = analyze(&fixture).expect("mixed named statement/expression scope analysis");
    assert!(report.expressions().any(|(_, expression)| matches!(expression.resolution(),
        CheckedExpressionResolution::Scope(super::CheckedScopeIdentity::Named(name)) if name.as_str() == "window")));
    let choice = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Choice(choice) => Some(choice),
            _ => None,
        })
        .expect("one checked choice");
    assert_eq!(
        choice.public_id().map(arcweft_id::PublicId::as_str),
        Some("choice.main.rain.window.first")
    );
    assert_eq!(
        choice
            .routes()
            .options()
            .iter()
            .map(|option| option.id().as_str())
            .collect::<Vec<_>>(),
        ["choice.main.rain.window.first.next"]
    );
    assert!(report.statements().any(|(_, statement)| matches!(statement.payload(), CheckedStatementPayload::Scope(super::CheckedScopeIdentity::Named(name)) if name.as_str() == "rain")));
}

#[test]
fn assignment_and_read_share_the_selected_local_field_place() {
    let fixture = fixture(
        concat!(
            "struct Point { x: i64, active: bool }\n",
            "fn update(point: Point) -> bool {\n",
            "    point.active = true\n",
            "    point.active\n",
            "}\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("direct local nominal field assignment is accepted");
    let assignment = report
        .statements()
        .find_map(|(_, statement)| match statement.payload() {
            CheckedStatementPayload::Assignment(assignment) => Some(assignment),
            _ => None,
        })
        .expect("assignment statement retains one checked place");

    let field_place = assignment
        .place()
        .fields()
        .last()
        .expect("assignment retains a nominal field place");
    assert_eq!(field_place.declaration_ordinal(), 1);
    assert_eq!(
        field_place.field_type(),
        TypeKind::Bool.semantic_identity_digest().unwrap()
    );
    assert_eq!(assignment.value_type(), &TypeKind::Bool);
    assert!(report.expressions().any(|(owner, _)| {
        report
            .checked_local_uses()
            .value_transfer_at(crate::final_analysis::CheckedLocalUseSite::Expression(
                owner,
            ))
            .is_some_and(|transfer| transfer.place() == *assignment.place())
    }));
    assert!(matches!(
        report
            .local(assignment.place().local())
            .expect("assignment base is one accepted local")
            .ty(),
        TypeKind::ProjectNominal(nominal)
            if nominal.declaration().name().as_str() == "Point"
    ));
}

#[test]
fn assignment_semantics_reject_non_direct_or_non_nominal_places_and_type_mismatch() {
    let cases = [
        ("bare-local", "fn invalid(value: i64) { value = 1i64 }\n"),
        (
            "index-place",
            "fn invalid(values: Vec<i64>) { values[0] = 1i64 }\n",
        ),
        (
            "dereference-place",
            "fn invalid(value: &mut i64) { *value = 1i64 }\n",
        ),
        (
            "entity-field",
            concat!(
                "fn controller() -> Result<Unit, AgentError> effects {} { Ok(()) }\n",
                "entry agent @entry.agent.main { controller = controller }\n",
                "fn invalid() { (@entry.agent.main).name = \"changed\" }\n",
            ),
        ),
    ];

    for (label, source) in cases {
        let fixture = fixture(source, None);
        fixture
            .project
            .analysis_view()
            .unwrap_or_else(|error| panic!("{label} must reach the semantic authority: {error:?}"));
        let result = analyze(&fixture);
        assert!(
            matches!(result, Err(FinalSemanticAnalysisError::WrongPayloadFamily)),
            "{label} must be rejected by the checked assignment authority: {result:?}",
        );
    }

    let mismatch = fixture(
        concat!(
            "struct Point { x: i64 }\n",
            "fn invalid(point: Point) { let mut owned = point; owned.x = true }\n",
        ),
        None,
    );
    let (assignment, value) = mismatch
        .project
        .analysis_view()
        .expect("the mismatched assignment reaches semantic analysis")
        .modules()
        .flat_map(|(_, module)| module.statements())
        .find_map(|(owner, statement)| match statement.kind() {
            HirStmtKind::Assign { value, .. } => Some((owner, *value)),
            _ => None,
        })
        .expect("the mismatched assignment and its operand");
    let result = analyze(&mismatch);
    assert!(
        matches!(
            &result,
            Err(FinalSemanticAnalysisError::StatementOperandTypeMismatch {
                statement,
                owner,
                expected,
                actual,
            }) if *statement == assignment
                && *owner == value
                && **expected == TypeKind::I64
                && **actual == TypeKind::Bool
        ),
        "the checked assignment must report its operand and both types: {result:?}",
    );
}

fn function_owner(fixture: &Fixture, name: &str) -> arcweft_lang_hir::identity::ItemId {
    fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .flat_map(|(_, module)| module.items())
        .find_map(|(owner, item)| match item.kind() {
            HirItemKind::Function(function)
                if function
                    .name()
                    .resolved()
                    .is_some_and(|candidate| candidate.as_str() == name) =>
            {
                Some(owner)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing function `{name}`"))
}

fn checked_function_facts<'a>(
    report: &'a FinalSemanticAnalysis,
    fixture: &Fixture,
    name: &str,
) -> &'a crate::callable::CheckedCallableFacts {
    let owner = function_owner(fixture, name);
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == owner)
        .unwrap_or_else(|| panic!("missing callable symbol for `{name}`"))
        .declaration();
    report
        .checked_callables()
        .project_callable(declaration)
        .unwrap_or_else(|_| panic!("missing checked callable facts for `{name}`"))
}

fn callable_limits_with_query_work(max_query_work: u64) -> CallableLimits {
    let production = PRODUCTION_CALLABLE_LIMITS;
    CallableLimits::for_test(
        production.max_path_segments(),
        production.max_groups_per_callable(),
        production.max_parameters_per_callable(),
        production.max_overloads_per_key(),
        production.max_candidates_per_call(),
        production.max_nested_calls(),
        production.max_recovery_nodes(),
        production.max_diagnostics(),
        production.max_catalog_build_work(),
        max_query_work,
    )
}

fn analyze_with_query_work(
    fixture: &Fixture,
    max_query_work: u64,
) -> (
    Result<FinalSemanticAnalysis, FinalSemanticAnalysisError>,
    Vec<super::PhysicalCandidateArgumentEvaluation>,
) {
    let cancellation = AtomicBool::new(false);
    super::analyzer::analyze_final_project_with_physical_trace_for_test(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered)
            .with_callable_limits(callable_limits_with_query_work(max_query_work)),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
}

fn analyze_with_callable_limits(
    fixture: &Fixture,
    callable_limits: CallableLimits,
) -> Result<FinalSemanticAnalysis, FinalSemanticAnalysisError> {
    let cancellation = AtomicBool::new(false);
    analyze_final_project(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered)
            .with_callable_limits(callable_limits),
        FinalSemanticAnalysisControl::new(&cancellation),
    )
    .map_err(super::FinalSemanticProjectError::into_semantic_fixture_error)
}

fn set_expression_effect(
    input: &mut FinalSemanticAnalysisInput,
    owner: arcweft_lang_hir::identity::ExprId,
    effect: &str,
) -> EffectSet {
    let (_, fact) = input
        .expressions
        .iter_mut()
        .find(|(candidate, _)| *candidate == owner)
        .expect("checked expression fixture");
    let effects = EffectSet::from_labels([effect]).expect("effect fixture");
    let complete = fact.resolved().expect("resolved expression fixture");
    let ty = complete
        .value_type()
        .cloned()
        .expect("value expression fixture");
    let type_selection = complete
        .type_selection()
        .expect("value expression selection fixture");
    *fact = super::PreparedResolvedExpression::value(
        ty,
        type_selection,
        effects.clone(),
        complete.resolution().clone(),
    )
    .into();
    effects
}

fn input_from_report(report: &FinalSemanticAnalysis) -> FinalSemanticAnalysisInput {
    assert!(
        !report
            .checked_entries()
            .entries()
            .any(|entry| matches!(entry, crate::entry::CheckedEntryBinding::Stateful(_))),
        "the empty executable-ingress fixture cannot erase a stateful Entry proof"
    );
    assert!(
        !report.statements().any(|(_, statement)| matches!(
            statement.payload(),
            CheckedStatementPayload::Trigger(_)
                | CheckedStatementPayload::Select(_)
                | CheckedStatementPayload::Include(_)
        )),
        "the empty executable-ingress fixture cannot erase On, Select, or Include proof rows"
    );
    let mut input = FinalSemanticAnalysisInput::new();
    let mut callable_joins = BTreeMap::new();
    for (owner, fact) in report.types() {
        input.push_type(owner, fact.clone());
    }
    for (owner, fact) in report.locals() {
        input.push_local(owner, fact.clone());
    }
    for (owner, fact) in report.captures() {
        input.push_capture(owner, fact.clone());
    }
    for (owner, fact) in report.expressions() {
        input.push_prepared_expression(owner, fact.prepare_fixture(owner).into());
    }
    for (owner, fact) in report.patterns() {
        let ty = fact
            .ty()
            .prepare_effects(
                &crate::types::GenericScope::default(),
                &mut crate::types::UnmeteredTypeProjection,
            )
            .unwrap();
        input.push_pattern(
            owner,
            super::model::PreparedResolvedPattern::new(ty, fact.resolution().clone()),
        );
    }
    for (owner, fact) in report.statements() {
        let prepared = match fact.payload() {
            CheckedStatementPayload::Structural => PreparedStatementPayload::HirOwned,
            CheckedStatementPayload::RegistryWrite(write) => {
                PreparedStatementPayload::RegistryWrite(super::prepared::PreparedRegistryWrite {
                    address: std::sync::Arc::new(write.address().clone()),
                    value: write.value(),
                })
            }
            CheckedStatementPayload::Assertion(disposition) => {
                PreparedStatementPayload::Assertion(*disposition)
            }
            CheckedStatementPayload::EvaluatedEffect(effect) => {
                PreparedStatementPayload::SealedEvaluatedEffectReference(*effect)
            }
            CheckedStatementPayload::Iteration(iteration) => {
                let iteration = iteration
                    .clone()
                    .try_map_types(|ty| {
                        ty.prepare_effects(
                            &crate::types::GenericScope::default(),
                            &mut crate::types::UnmeteredTypeProjection,
                        )
                    })
                    .expect("fixture iteration has a closed lexical scope");
                PreparedStatementPayload::Iteration(Box::new(iteration))
            }
            CheckedStatementPayload::Suspension(suspension) => {
                PreparedStatementPayload::Suspension(suspension.clone())
            }
            CheckedStatementPayload::Yield => PreparedStatementPayload::Yield,
            CheckedStatementPayload::Assignment(_)
            | CheckedStatementPayload::Defer(_)
            | CheckedStatementPayload::ControlTransfer(_)
            | CheckedStatementPayload::Trigger(_)
            | CheckedStatementPayload::UnsafeAudit(_)
            | CheckedStatementPayload::Select(_)
            | CheckedStatementPayload::SourceLocale(_)
            | CheckedStatementPayload::Scope(_)
            | CheckedStatementPayload::Include(_) => PreparedStatementPayload::HirOwned,
        };
        input.push_prepared_statement(owner, prepared);
    }
    for (owner, fact) in report.items() {
        input.push_item(owner, fact.clone());
    }
    for (owner, fact) in report.calls() {
        input.push_call(fact.clone());
        let join = match report.checked_callable_join(owner) {
            Ok(join) => Ok(join.clone()),
            Err(CheckedExpressionEdgeError::Callable(error)) => Err(error),
            Err(CheckedExpressionEdgeError::Child(_)) => Err(CheckedCallableJoinError::NotSelected),
        };
        callable_joins.insert(owner, join);
    }
    input.set_callable_joins(callable_joins);
    input
        .set_ingress_seal(PreparedExecutableIngressSeal::empty_for_call_free_fixture())
        .expect("one concrete call-free ingress seal");
    input
}

fn complete_input(fixture: &Fixture) -> FinalSemanticAnalysisInput {
    let executable = fixture.project.analysis_view().expect("executable HIR");
    assert!(
        !executable.modules().any(|(_, module)| {
            module.items().any(|(_, item)| {
                matches!(
                    item.kind(),
                    HirItemKind::Entry(entry)
                        if matches!(
                            entry.kind(),
                            HirEntryKind::Game | HirEntryKind::Editor | HirEntryKind::Test
                        )
                )
            }) || module.statements().any(|(_, statement)| {
                matches!(
                    statement.kind(),
                    HirStmtKind::Include(_) | HirStmtKind::On { .. } | HirStmtKind::Select(_)
                )
            })
        }),
        "the empty executable-ingress fixture requires no stateful Entry, Include, On, or Select"
    );
    let mut input = FinalSemanticAnalysisInput::new();
    for (_, module) in executable.modules() {
        for (id, _) in module.types() {
            input.push_type(id, TypeKind::Unit);
        }
        for (id, _) in module.locals() {
            input.push_local(id, CheckedBinding::new(TypeKind::Unit));
        }
        for (id, _) in module.captures() {
            input.push_capture(id, CheckedBinding::new(TypeKind::Unit));
        }
        push_complete_expression_facts(module, &mut input);
        push_complete_pattern_facts(module, &mut input);
        push_complete_statement_facts(module, &mut input);
        push_complete_item_facts(module, &mut input);
    }
    input
        .set_ingress_seal(PreparedExecutableIngressSeal::empty_for_call_free_fixture())
        .expect("one concrete call-free ingress seal");
    input
}

fn push_complete_expression_facts(module: &HirModule, input: &mut FinalSemanticAnalysisInput) {
    for (id, expression) in module.expressions() {
        let (ty, resolution) = match expression.kind() {
            HirExprKind::Literal(literal) => (
                TypeKind::Unit,
                CheckedExpressionResolution::Literal(literal.clone()),
            ),
            HirExprKind::Path(_) | HirExprKind::EntityReference(_) => (
                TypeKind::Unit,
                CheckedExpressionResolution::Value(CheckedValueResolution::Registered(
                    RegisteredSemanticValueId::from_bytes([7; 32]),
                )),
            ),
            HirExprKind::Call(_) => (TypeKind::Unit, CheckedExpressionResolution::Call),
            HirExprKind::Error(_) => panic!("executable fixture contains poisoned expression"),
            _ => (TypeKind::Unit, CheckedExpressionResolution::Structural),
        };
        input.push_prepared_expression(
            id,
            super::model::PreparedResolvedExpression::value(
                ty.prepare_effects(
                    &crate::types::GenericScope::default(),
                    &mut crate::types::UnmeteredTypeProjection,
                )
                .unwrap(),
                CheckedTypeSelection::Inferred,
                EffectSet::new(),
                resolution,
            )
            .into(),
        );
    }
}

fn push_complete_pattern_facts(module: &HirModule, input: &mut FinalSemanticAnalysisInput) {
    for (id, pattern) in module.patterns() {
        let resolution = match pattern.kind() {
            HirPatternKind::Literal(literal) => CheckedPatternResolution::Literal(literal.clone()),
            HirPatternKind::Error(_) => panic!("executable fixture contains poisoned pattern"),
            _ => CheckedPatternResolution::Structural,
        };
        input.push_pattern(
            id,
            super::model::PreparedResolvedPattern::new(TypeKind::Unit, resolution),
        );
    }
}

fn push_complete_statement_facts(module: &HirModule, input: &mut FinalSemanticAnalysisInput) {
    for (id, statement) in module.statements() {
        let fact = match statement.kind() {
            HirStmtKind::Assertion { .. } => {
                PreparedStatementPayload::Assertion(CheckedAssertionDisposition::PendingProof)
            }
            HirStmtKind::For(_) => {
                PreparedStatementPayload::Iteration(Box::new(CheckedIteration::Builtin {
                    family: crate::types::IteratorStateKind::Seq,
                    item: TypeKind::Unit,
                }))
            }
            HirStmtKind::Yield { .. } => PreparedStatementPayload::Yield,
            HirStmtKind::Wait { target } => {
                let suspension = CheckedSuspensionStatement::Wait { target: *target };
                PreparedStatementPayload::Suspension(Box::new(suspension))
            }
            HirStmtKind::Let { .. }
            | HirStmtKind::LetElse { .. }
            | HirStmtKind::Return { .. }
            | HirStmtKind::Out { .. }
            | HirStmtKind::Goto { .. }
            | HirStmtKind::Defer { .. }
            | HirStmtKind::Signal { .. }
            | HirStmtKind::LifetimeSet { .. }
            | HirStmtKind::On { .. }
            | HirStmtKind::CancelRule { .. }
            | HirStmtKind::UnsafeLifetime { .. }
            | HirStmtKind::Choice { .. }
            | HirStmtKind::If(_)
            | HirStmtKind::IfLet(_)
            | HirStmtKind::Match(_)
            | HirStmtKind::While(_)
            | HirStmtKind::WhileLet(_)
            | HirStmtKind::Close { .. }
            | HirStmtKind::SourceLocale(_)
            | HirStmtKind::Scope(_)
            | HirStmtKind::Break { .. }
            | HirStmtKind::Continue { .. }
            | HirStmtKind::ProofCall { .. }
            | HirStmtKind::Expression { .. } => PreparedStatementPayload::HirOwned,
            HirStmtKind::Assign { .. } => {
                panic!("call-free complete input does not admit typed assignment")
            }
            HirStmtKind::Select(_) | HirStmtKind::Include(_) => {
                panic!("call-free complete input does not admit contextual statement")
            }
            HirStmtKind::Error => panic!("executable fixture contains poisoned statement"),
        };
        input.push_prepared_statement(id, fact);
    }
}

fn push_complete_item_facts(module: &HirModule, input: &mut FinalSemanticAnalysisInput) {
    for (id, item) in module.items() {
        let role = match item.kind() {
            HirItemKind::Module(_) => CheckedItemRole::Module,
            HirItemKind::Use(_) => CheckedItemRole::Use,
            HirItemKind::Flow(flow) => CheckedItemRole::Flow {
                identity: flow.identity().clone(),
            },
            HirItemKind::Function(_) => CheckedItemRole::Function {
                execution: CheckedFunctionExecution::DirectFrame,
                suspension: CheckedSuspensionRole::NonSuspending,
            },
            HirItemKind::Predicate(_) => CheckedItemRole::Predicate,
            HirItemKind::Proof(_) => CheckedItemRole::Proof,
            HirItemKind::Trait(_) => CheckedItemRole::Trait,
            HirItemKind::Impl(_) => CheckedItemRole::Impl,
            HirItemKind::Enum(_) => CheckedItemRole::Enum,
            HirItemKind::Struct(_) => CheckedItemRole::Struct,
            HirItemKind::TypeAlias(_) => CheckedItemRole::TypeAlias,
            HirItemKind::Resource(_) => CheckedItemRole::Resource,
            HirItemKind::Character(_) => CheckedItemRole::Character,
            HirItemKind::View(_) => CheckedItemRole::View,
            HirItemKind::Action(_) => CheckedItemRole::Action,
            HirItemKind::Activity(_) => CheckedItemRole::Activity,
            HirItemKind::Signal(_) => CheckedItemRole::Signal,
            HirItemKind::Metric(_) => CheckedItemRole::Metric,
            HirItemKind::Layer(_) => CheckedItemRole::Layer,
            HirItemKind::Entry(_) => CheckedItemRole::Entry,
            HirItemKind::ExternCapability(_) => CheckedItemRole::ExternCapability,
            HirItemKind::Test(_) => CheckedItemRole::Test,
            HirItemKind::Bench(_) => CheckedItemRole::Bench,
            HirItemKind::Style(_) => CheckedItemRole::Style,
            HirItemKind::Error(_) => panic!("executable fixture contains poisoned item"),
        };
        input.push_item(id, CheckedItem::new(EffectSet::new(), role));
    }
}

#[test]
fn assertion_dispositions_require_typed_build_and_proof_admission() {
    let fixture = fixture(
        concat!(
            "flow assertions {\n",
            "    assert.debug(true)\n",
            "    assert.check(true)\n",
            "    assert.prove(true)\n",
            "}\n",
        ),
        None,
    );
    let debug = analyze_with_assertion_profile(&fixture, AssertionBuildProfile::Debug)
        .expect("Debug assertion analysis");
    let release = analyze_with_assertion_profile(&fixture, AssertionBuildProfile::Release)
        .expect("Release assertion analysis");
    let dispositions = |analysis: &FinalSemanticAnalysis| {
        analysis
            .statements()
            .filter_map(|(_, statement)| match statement.payload() {
                CheckedStatementPayload::Assertion(disposition) => Some(*disposition),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    assert_eq!(
        dispositions(&debug),
        vec![
            CheckedAssertionDisposition::Runtime(AssertionRuntimePolicy::DebugGuard),
            CheckedAssertionDisposition::Runtime(AssertionRuntimePolicy::AlwaysGuard),
            CheckedAssertionDisposition::PendingProof,
        ]
    );
    assert_eq!(
        dispositions(&release),
        vec![
            CheckedAssertionDisposition::OmittedDebug,
            CheckedAssertionDisposition::Runtime(AssertionRuntimePolicy::AlwaysGuard),
            CheckedAssertionDisposition::PendingProof,
        ]
    );
}

#[test]
fn proof_runtime_assertions_are_context_errors() {
    let ordinary = fixture("fn ordinary() { assert.check(true) }\n", None);
    let ordinary = analyze(&ordinary).expect("ordinary function admits Check assertions");
    assert_eq!(
        ordinary
            .statements()
            .filter_map(|(_, statement)| match statement.payload() {
                CheckedStatementPayload::Assertion(disposition) => Some(*disposition),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [CheckedAssertionDisposition::Runtime(
            AssertionRuntimePolicy::AlwaysGuard,
        )]
    );

    let proof = fixture("proof accepted() { assert.prove(true) }\n", None);
    let proof = analyze(&proof).expect("Proof body admits only Prove assertions");
    assert_eq!(
        proof
            .statements()
            .filter_map(|(_, statement)| match statement.payload() {
                CheckedStatementPayload::Assertion(disposition) => Some(*disposition),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [CheckedAssertionDisposition::ProofBodyClaim]
    );

    for (spelling, expected) in [
        (
            "check",
            arcweft_lang_syntax::assertion::AssertionMode::Check,
        ),
        (
            "debug",
            arcweft_lang_syntax::assertion::AssertionMode::Debug,
        ),
    ] {
        let invalid = fixture(
            &format!("proof invalid() {{ assert.{spelling}(true) }}\n"),
            None,
        );
        assert!(matches!(
            analyze(&invalid),
            Err(FinalSemanticAnalysisError::AssertionModeNotAllowed {
                mode,
                context: AssertionContext::ProofBody,
                ..
            }) if mode == expected
        ));
    }
}

#[test]
fn predicate_assertion_is_context_error_not_reparse() {
    let source = concat!(
        "predicate invalid() {\n",
        "    assert.prove(true);\n",
        "    true\n",
        "}\n",
    );
    let fixture = fixture(source, None);
    let error = analyze(&fixture).expect_err("Predicate assertions are semantic context errors");
    let owner = match error {
        FinalSemanticAnalysisError::AssertionModeNotAllowed {
            owner,
            mode: arcweft_lang_syntax::assertion::AssertionMode::Prove,
            context: AssertionContext::PredicateBody,
        } => owner,
        other => panic!("unexpected predicate assertion result: {other:?}"),
    };
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root HIR module");
    assert!(
        !module
            .resolve_stmt(owner)
            .expect("typed statement owner")
            .is_poisoned()
    );
    let source_site = module
        .source_site(
            fixture.root_document.identity(),
            HirSourceQuery::Stmt {
                owner,
                role: HirStmtSourceRole::Whole,
            },
        )
        .expect("typed assertion source lookup");
    let HirSourcePresence::Present(HirSourceSite::Span(span)) = source_site.presence() else {
        panic!("assertion statement must retain its exact authored source span")
    };
    assert_eq!(&source[span.range().as_range()], "assert.prove(true);");
}

#[test]
fn callable_body_result_mismatch_is_rejected_by_final_typed_authority() {
    let mismatch = fixture("fn main() -> i32 { true }\n", None);
    let Err(FinalSemanticAnalysisError::TypeMismatch(mismatch)) = analyze(&mismatch) else {
        panic!("returning a bool for i32 must identify the two types");
    };
    assert_eq!(mismatch.expected, "i32");
    assert_eq!(mismatch.actual, "bool");
}

#[test]
fn registered_environment_binding_type_change_forces_final_semantic_recheck() {
    let accepted = fixture_with_base_environment(
        "fn main() -> i32 { configured }\n",
        None,
        TypeCheckEnv::standard().with_symbol("configured", TypeKind::I32),
    );
    let report = analyze(&accepted).expect("registered environment value has its accepted type");
    let registered = report
        .expressions()
        .find_map(|(_, checked)| match checked.resolution() {
            CheckedExpressionResolution::Value(CheckedValueResolution::Registered(value)) => {
                value.environment_binding()
            }
            _ => None,
        })
        .expect("registered environment binding identity");
    assert_eq!(registered.as_str(), "configured");

    let changed = fixture_with_base_environment(
        "fn main() -> i32 { configured }\n",
        None,
        TypeCheckEnv::standard().with_symbol("configured", TypeKind::Bool),
    );
    let Err(FinalSemanticAnalysisError::TypeMismatch(mismatch)) = analyze(&changed) else {
        panic!("returning a bool for i32 must identify the two types");
    };
    assert_eq!(mismatch.expected, "i32");
    assert_eq!(mismatch.actual, "bool");
}

#[test]
fn predicate_and_proof_recursion_sccs_are_rejected() {
    fn recursive_edges(fixture: &Fixture) -> Box<[super::RecursiveCallableContractEdge]> {
        let error = analyze(fixture).expect_err("Predicate/Proof recursion must be rejected");
        match error {
            FinalSemanticAnalysisError::RecursiveCallableContract { edges } => {
                let diagnostic = FinalSemanticAnalysisError::RecursiveCallableContract {
                    edges: edges.clone(),
                };
                assert_eq!(
                    diagnostic.diagnostic_code(),
                    "sema.callable.recursive_contract"
                );
                edges
            }
            other => panic!("unexpected recursion result: {other:?}"),
        }
    }

    let predicate_self = fixture("predicate self_cycle() = self_cycle()\n", None);
    let edges = recursive_edges(&predicate_self);
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].caller(), edges[0].callee());

    let proof_self = fixture("proof self_cycle() { self_cycle(); }\n", None);
    let edges = recursive_edges(&proof_self);
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].caller(), edges[0].callee());

    let mutual = fixture(
        concat!(
            "predicate first() = second()\n",
            "predicate second() = first()\n",
        ),
        None,
    );
    let edges = recursive_edges(&mutual);
    assert_eq!(edges.len(), 2, "each participating call edge is retained");
    assert!(edges.iter().all(|edge| edge.caller() != edge.callee()));

    let cross_module = fixture(
        concat!(
            "use crate.child.child_cycle\n",
            "pub predicate root_cycle() = child_cycle()\n",
        ),
        Some(concat!(
            "use crate.root_cycle\n",
            "pub predicate child_cycle() = root_cycle()\n",
        )),
    );
    let edges = recursive_edges(&cross_module);
    assert_eq!(edges.len(), 2, "cross-module SCC retains both call edges");
    assert_eq!(
        edges
            .iter()
            .map(|edge| edge.expression().module())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        2
    );

    let ordinary = fixture("fn ordinary() -> Unit { ordinary(); () }\n", None);
    analyze(&ordinary).expect("ordinary function-only recursion retains its existing policy");
}

#[test]
fn final_assertion_conditions_require_bool_and_empty_effect_rows() {
    let non_bool = fixture("flow invalid_type { assert.check(1) }\n", None);
    let error = analyze(&non_bool).expect_err("non-Bool assertion condition must be rejected");
    let FinalSemanticAnalysisError::AssertionConditionNotBool {
        index: 0, actual, ..
    } = error
    else {
        panic!("unexpected non-Bool assertion result: {error:?}")
    };
    assert_eq!(*actual, TypeKind::I32);

    let effectful = typed_overload_fixture(
        "flow invalid_effect { assert.check(impure_flag()) }\n",
        "impure_flag",
        vec![TestCallableOverload::effectful(TypeKind::Bool, "fs.read")],
    );
    let error = analyze(&effectful).expect_err("effectful assertion condition must be rejected");
    let FinalSemanticAnalysisError::AssertionConditionNotPure {
        index: 0, effects, ..
    } = error
    else {
        panic!("unexpected effectful assertion result: {error:?}")
    };
    assert_eq!(effects.to_labels(), ["fs.read"]);
}

#[test]
fn multi_module_report_is_complete_generation_bound_and_exactly_accounted() {
    let fixture = fixture("fn root() {}\n", Some("fn child() {}\n"));
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let expected_expressions = executable
        .modules()
        .map(|(_, module)| module.expressions().len())
        .sum::<usize>();
    let expected_items = executable
        .modules()
        .map(|(_, module)| module.items().len())
        .sum::<usize>();
    let report = analyze(&fixture).expect("complete semantic generation");

    assert_eq!(
        report.work().expression_facts(),
        u64::try_from(expected_expressions).expect("expression count")
    );
    assert_eq!(
        report.work().item_facts(),
        u64::try_from(expected_items).expect("item count")
    );
    assert_eq!(report.work().call_facts(), 0);
    assert_eq!(report.work().resolver_invocations(), 0);
    assert_eq!(report.call_diagnostics().count(), 0);
    let declaration = fixture
        .symbols
        .callable_symbols()
        .next()
        .expect("fixture callable")
        .declaration();
    let facts = report
        .checked_callables()
        .project_callable(declaration)
        .expect("structural project callable join");
    let accepted_record = fixture
        .registered
        .environment()
        .callable_catalog()
        .project_record(declaration)
        .expect("accepted callable record");
    assert!(Arc::ptr_eq(facts.record(), accepted_record));
    report
        .validate_generation(executable, &fixture.symbols)
        .expect("same accepted generation");
}

#[test]
fn ordinary_function_roles_walk_nested_final_hir_and_publish_suspend_effects() {
    let fixture = fixture(
        r"
fn nested(need: Need<Result<i64, String>>) -> Result<i64, String> {
    if true {
        await need
    } else {
        Ok(0i64)
    }
}
",
        None,
    );
    let report = analyze(&fixture).expect("nested direct suspension analysis");
    let owner = function_owner(&fixture, "nested");
    assert_eq!(
        report.item(owner).expect("function fact").role(),
        &CheckedItemRole::Function {
            execution: CheckedFunctionExecution::DirectFrame,
            suspension: CheckedSuspensionRole::MaySuspend,
        }
    );
    assert!(report.expressions().any(|(_, expression)| {
        expression
            .effects()
            .iter()
            .any(|effect| effect.as_str() == "control.suspend")
    }));
    assert!(report.expressions().any(|(_, expression)| {
        matches!(
            expression.value_type(),
            Some(TypeKind::Result { ok, error })
                if **ok == TypeKind::I64 && **error == TypeKind::String
        ) && expression
            .effects()
            .iter()
            .any(|effect| effect.as_str() == "control.suspend")
    }));
}

#[test]
fn prefix_try_unwraps_the_result_of_await_inside_a_matching_result_boundary() {
    let fixture = fixture(
        r"
fn nested(need: Need<Result<i64, String>>) -> Result<i64, String> {
    Ok(try await need)
}
",
        None,
    );
    let report = analyze(&fixture).expect("Try of Await final analysis");
    assert!(report.expressions().any(|(_, expression)| {
        expression.value_type() == Some(&TypeKind::I64)
            && expression
                .effects()
                .iter()
                .any(|effect| effect.as_str() == "control.suspend")
    }));
    let (try_owner, tried) = report
        .expressions()
        .find_map(|(owner, expression)| match expression.resolution() {
            CheckedExpressionResolution::Try(tried)
                if matches!(tried.carrier(), CheckedTryCarrier::Result {
                    success: TypeKind::I64,
                    residual,
                } if matches!(residual.as_ref(), TypeKind::String))
                    && matches!(
                        tried.boundary().owner(),
                        CheckedTryBoundaryOwner::Callable(_)
                    ) =>
            {
                Some((owner, tried))
            }
            _ => None,
        })
        .expect("checked Try fact");
    let operand = tried.operand();
    let operand_fact = report
        .expression(operand.lookup_owner())
        .expect("checked Try operand fact");
    assert_eq!(operand.value_type(), operand_fact.value_type().unwrap());
    assert_eq!(
        report
            .checked_expression_edge_fact(try_owner)
            .expect("checked Try child edges")
            .edges()
            .iter()
            .filter(|edge| edge.child() == operand.lookup_owner())
            .count(),
        1
    );
}

#[test]
fn standard_asset_need_producer_uses_accepted_nominal_results() {
    let fixture = fixture(
        r"
type AssetResult<T> = Result<T, AssetError>

fn load_opening_assets(background: Ref<Asset>) -> AssetResult<ImageHandle> {
    let bg = try await asset.image(background)
    Ok(bg)
}
",
        None,
    );
    let report = analyze(&fixture).unwrap_or_else(|error| {
        let module = fixture
            .project
            .analysis_view()
            .expect("executable HIR")
            .module(&CanonicalModulePath::crate_root())
            .expect("root HIR module");
        panic!(
            "standard asset.image final analysis failed: {error:?}\nexpressions: {:#?}",
            module.expressions().collect::<Vec<_>>()
        )
    });
    let awaited = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Await(awaited) => Some(awaited),
            _ => None,
        })
        .expect("fixture retains one Await fact");
    let operand = report
        .expression(awaited.operand())
        .expect("Await operand has one checked expression");
    let TypeKind::Need(result) = operand.value_type().expect("Await operand value") else {
        panic!("asset.image result is one unary Need")
    };
    let TypeKind::Result { ok, error } = result.as_ref() else {
        panic!("asset.image Need payload is one Result")
    };
    assert!(matches!(
        ok.as_ref(),
        TypeKind::AcceptedNominal(nominal)
            if fixture
                .registered
                .environment()
                .nominal_world()
                .nominal_catalog()
                .exact(nominal.declaration().canonical_path())
                .is_some_and(|record| matches!(
                    record.semantics(),
                    AcceptedNominalSemantics::Opaque(carrier)
                        if carrier.producer().as_str() == "std.image_handle"
                ))
    ));
    assert!(matches!(
        error.as_ref(),
        TypeKind::AcceptedNominal(nominal)
            if fixture
                .registered
                .environment()
                .nominal_world()
                .nominal_catalog()
                .exact(nominal.declaration().canonical_path())
                .is_some_and(|record| matches!(
                    record.semantics(),
                    AcceptedNominalSemantics::Opaque(carrier)
                        if carrier.producer().as_str() == "std.asset_error"
                ))
    ));

    let classifier = RuntimeProducerArgumentClassifier::try_new(&report, &fixture.registered)
        .expect("final analysis and accepted world share one symbol lease");
    let public = fixture
        .registered
        .checked_ownership(&report, ok, CheckedOwnershipLimits::PRODUCTION)
        .expect("public ownership summary uses the exact accepted opaque row");
    assert_eq!(
        public.disposition(),
        RetainedValueDisposition::SnapshotClone
    );
    let admission = classifier
        .classify(ok)
        .expect("the exact accepted opaque catalog row admits ImageHandle");
    let RuntimeOwnershipProjection::Checked(RuntimeCheckedType::Opaque { owner }) =
        admission.projection()
    else {
        panic!("accepted ImageHandle uses the exact core opaque owner")
    };
    assert!(owner.try_wrap(RuntimeValue::Unit).is_err());
    let binding = arcweft_core::value::RuntimeBundleAssetBinding::try_new(
        arcweft_core::value::RuntimeBundleAssetContext::new(
            arcweft_core::task::GenerationId::new(0),
            arcweft_core::value::RuntimeBundleAssetArtifactDigest::try_from_bytes([1; 32])
                .expect("fixture artifact digest is nonzero"),
        ),
        arcweft_core::value::RuntimeBundleAssetResourceId::try_new("asset.bg.room")
            .expect("fixture resource has the Asset family"),
        arcweft_core::value::RuntimeAssetContentDigest::try_for_bytes(b"fixture image bytes")
            .expect("fixture bytes have a digest"),
    )
    .expect("fixture handle binding is valid");
    let value = arcweft_core::value::RuntimeImageHandleValue::from_binding(binding)
        .into_runtime_value()
        .expect("typed image handle constructs its exact opaque value");
    admission
        .validate_live_value(&value)
        .expect("the exact accepted opaque carrier accepts its live value");
    assert!(
        admission.try_digest(&value, 1_024).is_err(),
        "a loaded image handle is snapshot-only, not a plan constant"
    );
    let snapshot = admission
        .try_snapshot(
            &value,
            &arcweft_core::task::RuntimeProgramOwner::Awbc(Arc::new(
                arcweft_core::awbc::schema::AwbcProgram::default(),
            )),
        )
        .expect("the exact accepted opaque value snapshots");
    let arcweft_core::value::AwbcRuntimeValueSnapshot::Opaque(snapshot) = snapshot else {
        panic!("the accepted opaque carrier retains its owner in the snapshot");
    };
    assert_eq!(&snapshot.producer, owner.producer());
    assert_eq!(snapshot.semantic_identity, owner.semantic_identity());
    assert_eq!(snapshot.value_class, owner.value_class());
    assert_eq!(snapshot.persistence, owner.persistence());

    let foreign = self::fixture("fn foreign() {}", None);
    let stale = RuntimeProducerArgumentClassifier::try_new(&report, &foreign.registered)
        .expect_err("a foreign registered world cannot reuse ownership evidence");
    assert_eq!(
        stale.rejection(),
        Some(RuntimeOwnershipRejection::StaleAuthority)
    );
}

#[test]
fn voice_load_returns_the_accepted_audio_resource_handle() {
    let fixture = fixture(
        r#"
fn load_voice_resource(asset: Ref<Voice>) -> Result<AudioHandle, VoiceError> {
    let audio = try await voice.load(asset)
    Ok(audio)
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("voice.load returns its registered resource type");
    let awaited = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Await(awaited) => Some(awaited),
            _ => None,
        })
        .expect("fixture retains one Await fact");
    let operand = report
        .expression(awaited.operand())
        .expect("Await operand has one checked expression");
    let TypeKind::Need(result) = operand.value_type().expect("Await operand value") else {
        panic!("voice.load result is one unary Need")
    };
    let TypeKind::Result { ok, error } = result.as_ref() else {
        panic!("voice.load Need payload is one Result")
    };

    let TypeKind::AcceptedNominal(audio_handle) = ok.as_ref() else {
        panic!("voice.load success is the accepted AudioHandle opaque type")
    };
    let audio_record = fixture
        .registered
        .environment()
        .nominal_world()
        .nominal_catalog()
        .exact(audio_handle.declaration().canonical_path())
        .expect("AudioHandle has an exact accepted standard row");
    assert!(matches!(
        audio_record.semantics(),
        AcceptedNominalSemantics::Opaque(carrier)
            if carrier.producer().as_str() == "std.audio_handle"
    ));
    assert_eq!(
        fixture
            .registered
            .checked_ownership(&report, ok, CheckedOwnershipLimits::PRODUCTION)
            .expect("AudioHandle has snapshot-clone ownership")
            .disposition(),
        RetainedValueDisposition::SnapshotClone
    );

    let TypeKind::AcceptedNominal(voice_error) = error.as_ref() else {
        panic!("voice.load failure is the accepted VoiceError opaque type")
    };
    let error_record = fixture
        .registered
        .environment()
        .nominal_world()
        .nominal_catalog()
        .exact(voice_error.declaration().canonical_path())
        .expect("VoiceError has an exact accepted standard row");
    assert!(matches!(
        error_record.semantics(),
        AcceptedNominalSemantics::Opaque(carrier)
            if carrier.producer().as_str() == "std.voice_error"
    ));

    let classifier = RuntimeProducerArgumentClassifier::try_new(&report, &fixture.registered)
        .expect("final analysis and accepted world share one symbol lease");
    let admission = classifier
        .classify(ok)
        .expect("the accepted AudioHandle row projects through the core opaque owner");
    let RuntimeOwnershipProjection::Checked(RuntimeCheckedType::Opaque { owner }) =
        admission.projection()
    else {
        panic!("AudioHandle projects to an opaque runtime type")
    };
    assert_eq!(owner.producer().as_str(), "std.audio_handle");
    assert_eq!(owner.value_class(), RuntimeOpaqueValueClass::Plain);
    assert_eq!(owner.persistence(), RuntimeOpaquePersistence::SnapshotOnly);
}

#[test]
fn result_and_option_context_calls_publish_the_accepted_arc_error_type() {
    let fixture = fixture(
        r#"
type ArcResult<T> = Result<T, ArcError>

fn result_context(value: Result<String, String>) -> ArcResult<String> {
    value.context("result context")
}
fn option_context(value: Option<String>) -> ArcResult<String> {
    value.context("option context")
}
fn result_lazy_context(value: Result<String, String>) -> ArcResult<String> {
    value.with_context(|| "lazy result context")
}
fn option_lazy_context(value: Option<String>) -> ArcResult<String> {
    value.with_context(|| "lazy option context")
}
fn result_content_context(
    value: Result<String, String>,
    message: DialogueContent,
) -> ArcResult<String> {
    value.context(message)
}
fn option_content_context(
    value: Option<String>,
    message: DialogueContent,
) -> ArcResult<String> {
    value.context(message)
}
fn result_lazy_content_context(
    value: Result<String, String>,
    message: DialogueContent,
) -> ArcResult<String> {
    value.with_context(|| message)
}
fn option_lazy_content_context(
    value: Option<String>,
    message: DialogueContent,
) -> ArcResult<String> {
    value.with_context(|| message)
}
"#,
        None,
    );
    let report = analyze(&fixture).unwrap_or_else(|error| {
        if let FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner } = error {
            let module = fixture
                .project
                .analysis_view()
                .expect("executable HIR")
                .modules()
                .next()
                .expect("root module")
                .1;
            let source = module.source_site(
                module.provenance().source_identity(),
                HirSourceQuery::Expr {
                    owner,
                    role: HirExprSourceRole::Whole,
                },
            );
            let source_text = source.as_ref().ok().and_then(|site| match site.presence() {
                HirSourcePresence::Present(HirSourceSite::Span(span)) => fixture
                    .root_document
                    .text()
                    .get(span.range().as_range()),
                _ => None,
            });
            let expression = module.resolve_expr(owner).map(|expression| expression.kind());
            panic!(
                "context expression {owner:?} has no checked type; source={source:?}, source_text={source_text:?}, expression={expression:?}"
            );
        }
        panic!("Result and Option context calls are checked: {error}");
    });
    let context_results = report
        .calls()
        .filter_map(|(owner, call)| {
            let selected = call.selected_application()?.core().candidates().selected();
            matches!(
                selected.id(),
                crate::callable::CallableCandidateId::DomainMethod(
                    crate::callable::DomainMethodId::Context
                        | crate::callable::DomainMethodId::WithContext
                )
            )
            .then(|| {
                let expression = report.expression(owner).expect("context call expression");
                (
                    owner,
                    selected.id(),
                    expression.value_type().cloned(),
                    format!("{:?}", expression.result()),
                )
            })
        })
        .collect::<Vec<_>>();
    let unavailable = context_results
        .iter()
        .filter(|(_, _, ty, _)| ty.is_none())
        .map(|(owner, selected, _, result)| format!("{owner:?} {selected:?}: {result}"))
        .collect::<Vec<_>>();
    assert!(
        unavailable.is_empty(),
        "selected context calls have unavailable results: {unavailable:?}"
    );
    let context_types = context_results
        .into_iter()
        .filter_map(|(_, _, ty, _)| ty)
        .collect::<Vec<_>>();
    assert_eq!(
        context_types.len(),
        8,
        "all eager and lazy Result/Option String and Content calls survive"
    );

    let catalog = fixture
        .registered
        .environment()
        .nominal_world()
        .nominal_catalog();
    for ty in &context_types {
        let TypeKind::Result { error, .. } = ty else {
            panic!("context publishes a Result")
        };
        let TypeKind::AcceptedNominal(nominal) = error.as_ref() else {
            panic!("context error type uses the accepted ArcError owner")
        };
        assert!(
            catalog
                .exact(nominal.declaration().canonical_path())
                .is_some_and(|record| matches!(
                    record.semantics(),
                    AcceptedNominalSemantics::Opaque(carrier)
                        if carrier.producer().as_str() == "std.arc_error"
                ))
        );
    }
}

#[test]
fn flow_return_result_context_selects_calls_without_entering_closures() {
    let cases = [
        (
            "bare Flow return",
            r#"
type ArcResult<T> = Result<T, ArcError>
flow main() -> ArcResult<String> { return Ok("done") }
"#,
            1,
        ),
        (
            "nested Flow return and closure-local return",
            r#"
type ArcResult<T> = Result<T, ArcError>
flow nested() -> ArcResult<String> {
    if true {
        return Ok("branch")
    }
    let callback = || -> String {
        return "inner"
    }
    return Ok("done")
}
"#,
            2,
        ),
    ];
    let mut failures = Vec::new();
    for (label, source, expected_ok_calls) in cases {
        let fixture = fixture(source, None);
        match analyze(&fixture) {
            Err(error) => failures.push(format!("{label}: analysis error={error:?}")),
            Ok(report) => {
                let module = fixture
                    .project
                    .analysis_view()
                    .expect("executable HIR")
                    .modules()
                    .next()
                    .expect("root module")
                    .1;
                let mut selected_ok_calls = 0;
                for (owner, call) in report.calls() {
                    let source_site = module
                        .source_site(module.provenance().source_identity(), call.source_query());
                    let source_text =
                        source_site
                            .as_ref()
                            .ok()
                            .and_then(|site| match site.presence() {
                                HirSourcePresence::Present(HirSourceSite::Span(span)) => {
                                    fixture.root_document.text().get(span.range().as_range())
                                }
                                _ => None,
                            });
                    if source_text.is_some_and(|source| source.starts_with("Ok(")) {
                        match call.selected_application() {
                            Some(application)
                                if application.core().candidates().selected().id()
                                    == &crate::callable::CallableCandidateId::Result(
                                        crate::callable::ResultConstructorKind::Ok,
                                    ) =>
                            {
                                selected_ok_calls += 1;
                            }
                            selected => failures.push(format!(
                                "{label}: Ok call {owner:?} source={source_text:?} selected={selected:?}, outcome={:?}",
                                call.outcome()
                            )),
                        }
                    }
                    if call.selected_application().is_none() {
                        let diagnostics = call
                            .diagnostics()
                            .iter()
                            .map(|diagnostic| diagnostic.code().as_str())
                            .collect::<Vec<_>>();
                        failures.push(format!(
                            "{label}: unselected call {owner:?} source={source_text:?}, diagnostics={diagnostics:?}, outcome={:?}",
                            call.outcome()
                        ));
                    }
                }
                if selected_ok_calls != expected_ok_calls {
                    failures.push(format!(
                        "{label}: expected {expected_ok_calls} selected Ok calls, found {selected_ok_calls}"
                    ));
                }
                if label == "nested Flow return and closure-local return" {
                    let closure_return_type =
                        report.expressions().find_map(|(owner, expression)| {
                            let source_site = module.source_site(
                                module.provenance().source_identity(),
                                HirSourceQuery::Expr {
                                    owner,
                                    role: HirExprSourceRole::Whole,
                                },
                            );
                            let source_text = source_site.as_ref().ok().and_then(|site| match site
                                .presence()
                            {
                                HirSourcePresence::Present(HirSourceSite::Span(span)) => {
                                    fixture.root_document.text().get(span.range().as_range())
                                }
                                _ => None,
                            });
                            (source_text == Some("\"inner\""))
                                .then(|| expression.value_type().cloned())
                                .flatten()
                        });
                    if closure_return_type != Some(TypeKind::String) {
                        failures.push(format!(
                            "{label}: closure-local return should retain String, found {closure_return_type:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "incremental flow failures: {failures:#?}"
    );
}

fn ownership_test_type_path(name: &str) -> TypePath {
    TypePath::from(
        ProjectSymbolPath::new(
            ModulePathRoot::ImplicitCrate,
            [ProjectSymbolSegment::try_new(name).expect("ownership test type segment")],
        )
        .expect("ownership test type path"),
    )
}

fn generic_test_owner(owner: u64) -> AcceptedNominalId {
    AcceptedNominalId::new(
        AcceptedNominalOwnerId::Standard,
        ownership_test_type_path(&format!("GenericOwner{owner}")),
    )
}

fn image_handle_ownership_certificate(base: TypeCheckEnv) -> CheckedOwnershipCertificate {
    let fixture = fixture_with_base_environment("fn stable() {}", None, base);
    let report = analyze(&fixture).expect("ownership fixture final analysis");
    let image = fixture
        .registered
        .environment()
        .nominal_world()
        .nominal_catalog()
        .exact(&ownership_test_type_path("ImageHandle"))
        .expect("standard ImageHandle row")
        .try_instantiate([])
        .expect("zero-arity ImageHandle");
    fixture
        .registered
        .checked_ownership(&report, &image, CheckedOwnershipLimits::PRODUCTION)
        .expect("ImageHandle ownership")
}

#[test]
fn ownership_evidence_ignores_unrelated_accepted_catalog_rows() {
    let baseline = image_handle_ownership_certificate(TypeCheckEnv::standard());
    let unrelated = AcceptedNominalRecord::try_new_opaque(
        AcceptedNominalId::new(
            AcceptedNominalOwnerId::Standard,
            ownership_test_type_path("UnrelatedOpaque"),
        ),
        0,
        RuntimeOpaqueTypeProducerId::try_new("test.unrelated")
            .expect("unrelated producer identity"),
        RuntimeOpaqueValueClass::Plain,
        RuntimeOpaquePersistence::SnapshotOnly,
        AcceptedNominalOrigin::Test,
        None,
    )
    .expect("unrelated accepted opaque row");
    let with_unrelated = image_handle_ownership_certificate(
        TypeCheckEnv::standard()
            .try_with_nominal_record(unrelated)
            .expect("extend accepted catalog"),
    );

    assert_eq!(baseline.evidence(), with_unrelated.evidence());
}

#[test]
fn public_ownership_summary_keeps_need_fail_closed_until_live_carrier_cut() {
    let fixture = fixture("fn pending() {}", None);
    let report = analyze(&fixture).expect("Need payload has an exact semantic identity");
    let need = TypeKind::Need(Box::new(TypeKind::Stream {
        item: Box::new(TypeKind::I64),
        error: Box::new(TypeKind::String),
    }));

    fixture
        .registered
        .checked_ownership(&report, &need, CheckedOwnershipLimits::PRODUCTION)
        .expect_err("public Need ownership remains unavailable before Cut 5");
}

#[test]
fn public_ownership_type_node_limit_is_exact_and_fails_one_over() {
    let fixture = fixture("fn stable() {}", None);
    let report = analyze(&fixture).expect("ownership limits fixture final analysis");
    let ty = TypeKind::Tuple(vec![TypeKind::I32, TypeKind::Bool]);
    let exact = CheckedOwnershipLimits {
        max_type_nodes: 3,
        max_recursion_depth: 1,
        ..CheckedOwnershipLimits::PRODUCTION
    };

    fixture
        .registered
        .checked_ownership(&report, &ty, exact)
        .expect("the root and two children exactly consume three type nodes");
    assert_eq!(
        fixture.registered.checked_ownership(
            &report,
            &ty,
            CheckedOwnershipLimits {
                max_type_nodes: 2,
                ..exact
            },
        ),
        Err(CheckedOwnershipError::WorkLimit)
    );
}

#[test]
fn public_ownership_recursion_limit_is_exact_and_fails_one_over() {
    let fixture = fixture("fn stable() {}", None);
    let report = analyze(&fixture).expect("ownership limits fixture final analysis");
    let ty = TypeKind::Tuple(vec![TypeKind::Option(Box::new(TypeKind::I32))]);
    let exact = CheckedOwnershipLimits {
        max_recursion_depth: 2,
        ..CheckedOwnershipLimits::PRODUCTION
    };

    fixture
        .registered
        .checked_ownership(&report, &ty, exact)
        .expect("the grandchild exactly consumes recursion depth two");
    assert_eq!(
        fixture.registered.checked_ownership(
            &report,
            &ty,
            CheckedOwnershipLimits {
                max_recursion_depth: 1,
                ..exact
            },
        ),
        Err(CheckedOwnershipError::WorkLimit)
    );
}

pub(super) fn project_nominal_expression_type(
    report: &FinalSemanticAnalysis,
    name: &str,
) -> TypeKind {
    report
        .expressions()
        .find_map(|(_, expression)| match expression.value_type() {
            Some(TypeKind::ProjectNominal(nominal))
                if nominal.declaration().name().as_str() == name =>
            {
                Some(expression.value_type()?.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing checked expression of project nominal `{name}`"))
}

#[test]
fn record_invariant_is_checked_and_projected_from_source() {
    let fixture = fixture(
        concat!(
            "struct Triples invariant self.values.len() % 3 == 0 { values: Vec<i32> }\n",
            "fn example() -> Triples { Triples { values: [1, 2, 3, 4, 5, 6] } }\n",
        ),
        None,
    );
    let report = analyze(&fixture).unwrap();
    let ty = project_nominal_expression_type(&report, "Triples");
    let graph = report
        .project_runtime_nominal_graph(
            &fixture.registered,
            &ty,
            super::RuntimeNominalGraphProjectionLimits::PRODUCTION,
        )
        .unwrap();
    let definition = graph.definitions().next().unwrap();
    let [invariant] = definition.length_invariants() else {
        panic!("one length invariant from the struct header");
    };
    assert!(invariant.accepts_length(0));
    assert!(invariant.accepts_length(6));
    assert!(!invariant.accepts_length(5));
}

#[test]
fn record_literal_must_establish_its_length_invariant() {
    let fixture = fixture(
        concat!(
            "struct Triples invariant self.values.len() % 3 == 0 { values: Vec<i32> }\n",
            "fn example() -> Triples { Triples { values: [1, 2] } }\n",
        ),
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(FinalSemanticAnalysisError::UnprovedRecordInvariant { field, .. }) if field == "values"
    ));
}

#[test]
fn record_invariants_follow_method_construction_paths() {
    let fixture = fixture(
        r#"
struct Triples invariant self.values.len() % 3 == 0 { values: Vec<i32> }
fn increment(value: i32) -> i32 { value + 1i32 }
impl Triples {
    fn length(self) -> usize { self.values.len() }
    fn literal(self) -> Triples { Triples { values: [1, 2, 3] } }
    fn copy_values(self) -> Triples { Triples { values: self.values } }
    fn remap(self) -> Triples { Triples { values: self.values.map(increment) } }
    fn append_three(self) -> Triples {
        let values = self.values
        values.push(4i32)
        values.push(5i32)
        values.push(6i32)
        Triples { values }
    }
    fn checked(self, values: Vec<i32>) -> Option<Triples> {
        if values.len() % 3 == 0 { .Some(Triples { values }) } else { .None }
    }
}
trait Grow { fn grow(self) -> Triples }
impl Grow for Triples {
    fn grow(self) -> Triples {
        let values = self.values
        values.push(4i32)
        values.push(5i32)
        values.push(6i32)
        return Triples { values }
    }
}
struct NonEmpty invariant self.items.len() >= 1 { items: Vec<i32> }
impl NonEmpty {
    fn append(self, item: i32) -> NonEmpty {
        let items = self.items
        items.push(item)
        NonEmpty { items }
    }
}
"#,
        None,
    );
    analyze(&fixture).unwrap();
}

#[test]
fn method_return_must_establish_the_record_invariant() {
    let fixture = fixture(
        r#"
struct Triples invariant self.values.len() % 3 == 0 { values: Vec<i32> }
impl Triples {
    fn append_one(self) -> Triples {
        let values = self.values
        values.push(4i32)
        return Triples { values }
    }
}
"#,
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(FinalSemanticAnalysisError::UnprovedRecordInvariant { field, .. }) if field == "values"
    ));
}

#[test]
fn constrained_record_methods_can_be_called_on_their_checked_receiver() {
    let fixture = fixture(
        r#"
struct Triples invariant self.values.len() % 3 == 0 { values: Vec<i32> }
impl Triples { fn first(self) -> i32 { self.values[0usize] } }
fn use_method(value: Triples) -> i32 { value.first() }
"#,
        None,
    );
    let report = analyze(&fixture).unwrap();
    let selected = report
        .calls()
        .find_map(|(_, call)| call.selected_application());
    assert!(
        matches!(
            selected.map(|application| application.core().candidates().selected().id()),
            Some(CallableCandidateId::Project(arcweft_lang_hir::symbol::CallableDeclarationKey::ImplMethod(method)))
                if method.method().as_str() == "first"
        ),
        "{:?}",
        report
            .calls()
            .map(|(_, facts)| facts.outcome())
            .collect::<Vec<_>>()
    );
}

#[test]
fn project_nominal_schema_rejects_an_affine_struct_field() {
    let fixture = fixture(
        concat!(
            "struct Retained { stable: i64, handle: CueHandle }\n",
            "fn retain(value: Retained) -> Retained { value }\n",
        ),
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(FinalSemanticAnalysisError::NominalSchemaProjection(
            super::NominalSchemaProjectionError::UnsupportedLeaf { ty, .. }
        )) if *ty == TypeKind::CueHandle
    ));
}

#[test]
fn project_nominal_schema_reports_the_first_rejected_field_in_declaration_order() {
    let fixture = fixture(
        concat!(
            "struct Ordered { first: CueHandle, second: Stream<i64, String> }\n",
            "fn retain(value: Ordered) -> Ordered { value }\n",
        ),
        None,
    );
    let Err(FinalSemanticAnalysisError::NominalSchemaProjection(
        super::NominalSchemaProjectionError::UnsupportedLeaf { path, ty },
    )) = analyze(&fixture)
    else {
        panic!("the first non-persistent field must fail at the nominal schema owner")
    };
    assert_eq!(*ty, TypeKind::CueHandle);
    assert_eq!(
        path.steps(),
        &[super::NominalSchemaPathStep::Field {
            ordinal: 0,
            name: ModuleSegment::new("first").expect("field name"),
        }]
    );
}

#[test]
fn project_nominal_schema_classifies_variant_payloads_in_declaration_order() {
    let fixture = fixture(
        concat!(
            "enum RetainedChoice { Stable i64, Live CueHandle }\n",
            "fn retain(value: RetainedChoice) -> RetainedChoice { value }\n",
        ),
        None,
    );
    let Err(FinalSemanticAnalysisError::NominalSchemaProjection(
        super::NominalSchemaProjectionError::UnsupportedLeaf { path, ty },
    )) = analyze(&fixture)
    else {
        panic!("the affine variant payload must fail at the nominal schema owner")
    };
    assert_eq!(*ty, TypeKind::CueHandle);
    assert_eq!(
        path.steps(),
        &[super::NominalSchemaPathStep::VariantPayload {
            ordinal: 1,
            name: ModuleSegment::new("Live").expect("variant name"),
        }]
    );
}

#[test]
fn need_payload_project_nominal_requires_a_closed_snapshot_schema() {
    let fixture = fixture(
        concat!(
            "struct DeferredPayload { stream: Stream<i64, String> }\n",
            "fn retain(value: DeferredPayload) -> DeferredPayload { value }\n",
        ),
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(FinalSemanticAnalysisError::NominalSchemaProjection(
            super::NominalSchemaProjectionError::UnsupportedLeaf { ty, .. }
        )) if matches!(*ty, TypeKind::Stream { .. })
    ));
}

#[test]
fn public_ownership_nominal_edge_and_active_depth_limits_are_exact_and_fail_one_over() {
    let fixture = fixture(
        concat!(
            "struct StableRecord { value: i64 }\n",
            "fn retain(value: StableRecord) -> StableRecord { value }\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("nominal work-limit fixture final analysis");
    let ty = project_nominal_expression_type(&report, "StableRecord");
    let exact = CheckedOwnershipLimits {
        max_nominal_edges: 1,
        max_active_nominal_depth: 1,
        ..CheckedOwnershipLimits::PRODUCTION
    };

    fixture
        .registered
        .checked_ownership(&report, &ty, exact)
        .expect("one project nominal exactly consumes one edge and active depth");
    assert_eq!(
        fixture.registered.checked_ownership(
            &report,
            &ty,
            CheckedOwnershipLimits {
                max_nominal_edges: 0,
                ..exact
            },
        ),
        Err(CheckedOwnershipError::WorkLimit)
    );
    assert_eq!(
        fixture.registered.checked_ownership(
            &report,
            &ty,
            CheckedOwnershipLimits {
                max_active_nominal_depth: 0,
                ..exact
            },
        ),
        Err(CheckedOwnershipError::WorkLimit)
    );
}

#[test]
fn public_ownership_evidence_row_limit_is_exact_and_fails_one_over() {
    let fixture = fixture("fn stable() {}", None);
    let report = analyze(&fixture).expect("evidence work-limit fixture final analysis");
    let image = fixture
        .registered
        .environment()
        .nominal_world()
        .nominal_catalog()
        .exact(&ownership_test_type_path("ImageHandle"))
        .expect("standard ImageHandle row")
        .try_instantiate([])
        .expect("zero-arity ImageHandle");
    let exact = CheckedOwnershipLimits {
        max_evidence_rows: 1,
        ..CheckedOwnershipLimits::PRODUCTION
    };

    fixture
        .registered
        .checked_ownership(&report, &image, exact)
        .expect("one consulted opaque row exactly consumes one evidence row");
    assert_eq!(
        fixture.registered.checked_ownership(
            &report,
            &image,
            CheckedOwnershipLimits {
                max_evidence_rows: 0,
                ..exact
            },
        ),
        Err(CheckedOwnershipError::WorkLimit)
    );
}

fn selected_application(call: &CallTargetFacts) -> &crate::callable::CheckedCallApplication {
    call.selected_application()
        .expect("fixture retains a selected call application")
}

fn selected_candidate(call: &CallTargetFacts) -> &Arc<crate::callable::ResolvedCallable> {
    selected_application(call).core().candidates().selected()
}

fn selected_candidates(call: &CallTargetFacts) -> &[Arc<crate::callable::ResolvedCallable>] {
    selected_application(call).core().candidates().candidates()
}

fn selected_execution_arguments(
    call: &CallTargetFacts,
) -> &[crate::callable::CheckedCallExecutionArgument] {
    selected_application(call).core().execution().arguments()
}

fn selected_call_owner(report: &FinalSemanticAnalysis) -> arcweft_lang_hir::identity::ExprId {
    report
        .calls()
        .find_map(|(owner, facts)| facts.selected_application().is_some().then_some(owner))
        .expect("fixture retains one selected call")
}

#[test]
fn selected_direct_call_derives_source_order_producer_admission_without_caller_rows() {
    let build = |source: &str| {
        let fixture = fixture(source, None);
        let report = analyze(&fixture).expect("selected producer call final analysis");
        let project = fixture.project.analysis_view().expect("executable HIR");
        report
            .checked_need_producer_admission_for_call(
                project,
                &fixture.symbols,
                &fixture.registered,
                selected_call_owner(&report),
                CheckedOwnershipLimits::PRODUCTION,
            )
            .expect("direct selected call has an exact expression-backed argument inventory")
    };

    let source = concat!(
        "fn consume(number: i64, label: String) -> i64 { number }\n",
        "fn root() -> i64 { consume(1i64, \"stable\") }\n",
    );
    let first = build(source);
    let reallocated = build(source);
    let changed_type = build(concat!(
        "fn consume(number: i64, label: bool) -> i64 { number }\n",
        "fn root() -> i64 { consume(1i64, true) }\n",
    ));

    assert_eq!(first.arguments().len(), 2);
    assert_eq!(
        first.arguments()[0].disposition(),
        RetainedValueDisposition::Copy
    );
    assert_eq!(
        first.arguments()[1].disposition(),
        RetainedValueDisposition::SnapshotClone
    );
    assert_eq!(first.digest(), reallocated.digest());
    assert_ne!(first.digest(), changed_type.digest());
}

#[test]
fn producer_admission_fails_closed_for_need_and_argument_limit() {
    let fixture = fixture(
        concat!(
            "fn consume(value: Need<i64>) {}\n",
            "fn root(value: Need<i64>) { consume(value) }\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("Need producer call final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let owner = selected_call_owner(&report);

    assert!(matches!(
        report.checked_need_producer_admission_for_call(
            project,
            &fixture.symbols,
            &fixture.registered,
            owner,
            CheckedOwnershipLimits::PRODUCTION,
        ),
        Err(CheckedNeedProducerAdmissionError::Ownership(
            CheckedOwnershipError::Rejected
        ))
    ));
    assert_eq!(
        report.checked_need_producer_admission_for_call(
            project,
            &fixture.symbols,
            &fixture.registered,
            owner,
            CheckedOwnershipLimits {
                max_producer_arguments: 0,
                ..CheckedOwnershipLimits::PRODUCTION
            },
        ),
        Err(CheckedNeedProducerAdmissionError::WorkLimit)
    );
}

#[test]
fn producer_admission_rejects_an_explicit_extension_receiver_capture() {
    let fixture = fixture(
        concat!(
            "fn normalize(self: String, suffix: String) -> String { self }\n",
            "fn dotted(value: String) -> String { value.normalize(\"!\") }\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("extension receiver final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = report
        .calls()
        .find_map(|(owner, _)| {
            module
                .resolve_expr(owner)
                .is_ok_and(|expression| {
                    matches!(
                        expression.kind(),
                        HirExprKind::Call(call)
                            if matches!(call.callee(), HirCallCallee::UnresolvedDot { .. })
                    )
                })
                .then_some(owner)
        })
        .expect("dotted extension call");
    assert_eq!(
        report.checked_need_producer_admission_for_call(
            project,
            &fixture.symbols,
            &fixture.registered,
            owner,
            CheckedOwnershipLimits::PRODUCTION,
        ),
        Err(CheckedNeedProducerAdmissionError::UnsupportedCapture)
    );
}

#[test]
fn producer_admission_retains_compact_spread_slots_in_source_order() {
    let build = |source: &str, limit| {
        let fixture = fixture(source, None);
        let report = analyze(&fixture).expect("compact spread final analysis");
        let project = fixture.project.analysis_view().expect("executable HIR");
        report.checked_need_producer_admission_for_call(
            project,
            &fixture.symbols,
            &fixture.registered,
            selected_call_owner(&report),
            CheckedOwnershipLimits {
                max_producer_arguments: limit,
                ..CheckedOwnershipLimits::PRODUCTION
            },
        )
    };
    let source = concat!(
        "fn add(left: i64, right: i64) -> i64 { left + right }\n",
        "fn root() -> i64 { add([1i64, 2i64]...) }\n",
    );
    let admitted = build(source, 2).expect("exact physical argument allowance");
    assert_eq!(admitted, build(source, 2).unwrap());
    assert_eq!(
        build(source, 1),
        Err(CheckedNeedProducerAdmissionError::WorkLimit)
    );
    assert_eq!(admitted.arguments().len(), 2);
    assert_ne!(
        admitted.arguments()[0].coordinate(),
        admitted.arguments()[1].coordinate()
    );
    assert!(
        admitted
            .arguments()
            .iter()
            .all(|argument| argument.disposition() == RetainedValueDisposition::Copy)
    );
    for (ordinal, argument) in admitted.arguments().iter().enumerate() {
        assert!(matches!(
            argument.coordinate(),
            crate::semantic_coordinate::StableCheckedValueCoordinate::CompactNumericElement {
                ordinal: actual, ..
            } if usize::try_from(*actual).unwrap() == ordinal
        ));
    }
    let changed_type = build(
        concat!(
            "fn add(left: i32, right: i32) -> i32 { left + right }\n",
            "fn root() -> i32 { add([1i32, 2i32]...) }\n",
        ),
        2,
    )
    .unwrap();
    assert_ne!(admitted.digest(), changed_type.digest());
}

#[test]
fn callback_parameter_passes_through_another_function_without_invoking_its_row() {
    let fixture = fixture(
        concat!(
            "fn consume(callback: i64 -> i64) {}\n",
            "fn root(callback: i64 -> i64) { consume(callback) }\n",
        ),
        None,
    );
    let analysis =
        analyze(&fixture).expect("an input callback has a declaration-owned effect parameter");
    let (_, call) = analysis.calls().next().expect("consume call");
    let application = call
        .selected_application()
        .expect("callback argument accepted");
    assert!(
        application.core().effects().is_empty(),
        "passing an unused callback does not invoke it"
    );
}

#[test]
fn pending_observer_uses_the_standard_progress_field_owner() {
    let fixture = fixture(
        r"
fn observe(need: Need<i64>) -> i64 {
    await need with {
        pending progress => {
            let ratio = progress.ratio
            let label = progress.label
        }
    }
}
",
        None,
    );
    let report = analyze(&fixture).expect("Pending Progress field analysis");
    let mut fields = report.expressions().filter_map(|(_, expression)| {
        let CheckedExpressionResolution::Select(CheckedSelectResolution::ProgressField {
            field,
            ..
        }) = expression.resolution()
        else {
            return None;
        };
        Some((*field, expression.value_type()?.clone()))
    });
    assert_eq!(
        fields.next(),
        Some((
            crate::types::ProgressField::Ratio,
            TypeKind::Float(arcweft_primitives::float::FloatFormat::F32)
        ))
    );
    assert_eq!(
        fields.next(),
        Some((
            crate::types::ProgressField::Label,
            TypeKind::Option(Box::new(TypeKind::String)),
        ))
    );
    assert_eq!(fields.next(), None);
}

#[test]
fn prefix_try_uses_the_checked_implicit_callable_as_its_propagation_boundary() {
    let carrier = TypeKind::Result {
        ok: Box::new(TypeKind::I64),
        error: Box::new(TypeKind::String),
    };
    let callback = TypeKind::function_with_effects(
        [carrier.clone()],
        carrier,
        EffectRow::closed(EffectSet::new()),
    );
    let fixture = typed_overload_fixture(
        "fn caller() { choose(try _); }\n",
        "choose",
        vec![TestCallableOverload::strict(
            [callback.clone()],
            TypeKind::Unit,
        )],
    );
    let report = analyze(&fixture).expect("Try implicit-callable analysis");
    let (_, callable) = report
        .expressions()
        .find(|(_, expression)| {
            matches!(
                expression.resolution(),
                CheckedExpressionResolution::ImplicitCallable(_)
            )
        })
        .expect("checked implicit callable");
    assert_eq!(callable.value_type(), Some(&callback));
    let CheckedExpressionResolution::ImplicitCallable(callable) = callable.resolution() else {
        unreachable!("matched above")
    };
    assert!(matches!(
        callable.body(),
        CheckedImplicitCallableBody::Try(tried)
            if matches!(
                tried.boundary().owner(),
                CheckedTryBoundaryOwner::Callable(super::CheckedCallableBoundary::FunctionSite(CheckedFunctionSiteBoundary::Implicit { .. }))
            )
    ));
}

#[test]
fn pipe_left_uses_one_checked_pipe_owner_without_creating_a_callable() {
    let fixture = fixture(
        r"
fn pipeline(input: Result<i64, String>) -> Result<i64, String> {
    Ok(input |> try ^)
}
",
        None,
    );
    let report = analyze(&fixture).expect("checked pipe Try analysis");
    let pipe = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Pipe(pipe) => Some(pipe),
            _ => None,
        })
        .expect("checked pipe fact");
    assert_eq!(pipe.occurrences().len(), 1);
    assert!(matches!(
        report
            .expression(pipe.occurrences()[0].lookup_expression())
            .expect("pipe-left placeholder fact")
            .resolution(),
        CheckedExpressionResolution::PipeLeft(pipe_left)
            if pipe_left.binding_identity() == pipe.binding_identity()
                && pipe_left.occurrence_ordinal() == 0
                && pipe_left.value_type() == pipe.value_type()
    ));
    assert!(!report.expressions().any(|(_, expression)| matches!(
        expression.resolution(),
        CheckedExpressionResolution::ImplicitCallable(_)
    )));
}

#[test]
fn pipe_left_occurrences_keep_source_order_and_nearest_nested_binding() {
    let fixture = fixture(
        r"
fn add(left: i64, right: i64) -> i64 { left + right }

fn nested(input: i64) -> i64 {
    input |> add(^, input |> add(^, 1i64))
}

fn repeated(input: i64) -> i64 {
    input |> add(^, ^)
}
",
        None,
    );
    let report = analyze(&fixture).expect("nested and repeated pipe analysis");
    let mut pipes = report
        .expressions()
        .filter_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Pipe(pipe) => Some(pipe),
            _ => None,
        })
        .collect::<Vec<_>>();
    pipes.sort_by_key(|pipe| pipe.occurrences().len());
    assert_eq!(pipes.len(), 3);
    assert_eq!(pipes[0].occurrences().len(), 1);
    assert_ne!(pipes[0].binding_identity(), pipes[1].binding_identity());
    assert_eq!(pipes[1].occurrences().len(), 1);
    assert_eq!(pipes[2].occurrences().len(), 2);
    assert_eq!(
        pipes[2]
            .occurrences()
            .iter()
            .map(CheckedPipeLeftOccurrence::ordinal)
            .collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert_ne!(
        pipes[2].occurrences()[0].coordinate(),
        pipes[2].occurrences()[1].coordinate()
    );
    assert_ne!(pipes[1].binding_identity(), pipes[2].binding_identity());
}

#[test]
fn pipe_left_nested_lhs_inherits_outer_and_closure_requires_saved_binding() {
    let nested = fixture(
        r#"
fn add(left: i64, right: i64) -> i64 { left + right }

fn nested(input: i64) -> i64 {
    input |> (^ |> add(^, 1i64))
}
"#,
        None,
    );
    let report = analyze(&nested).expect("nested pipe analysis");
    let pipe_entries = report
        .expressions()
        .filter_map(|(owner, expression)| match expression.resolution() {
            CheckedExpressionResolution::Pipe(pipe) => Some((owner, pipe)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let (outer_owner, outer_pipe) = pipe_entries
        .iter()
        .find(|(_, pipe)| {
            pipe_entries
                .iter()
                .any(|(child_owner, _)| *child_owner == pipe.lookup_right())
        })
        .copied()
        .expect("outer pipe with nested RHS pipe");
    let inner_owner = outer_pipe.lookup_right();
    let inner_pipe = pipe_entries
        .iter()
        .find_map(|(owner, pipe)| (*owner == inner_owner).then_some(*pipe))
        .expect("nested pipe");
    let expression_uses = report
        .hir_topology()
        .module(outer_owner.module())
        .expect("nested module topology")
        .expression_uses();
    let nested_left = inner_pipe.lookup_left();
    assert_eq!(
        expression_uses.pipe_left_owner(nested_left),
        Ok(Some(outer_owner)),
        "nested LHS inherits the enclosing pipe owner"
    );
    assert!(
        outer_pipe
            .occurrences()
            .iter()
            .any(|occurrence| occurrence.lookup_expression() == nested_left)
    );
    assert!(
        inner_pipe
            .occurrences()
            .iter()
            .all(|occurrence| occurrence.lookup_expression() != nested_left)
    );
    let mut pipes = report
        .expressions()
        .filter_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Pipe(pipe) => Some(pipe),
            _ => None,
        })
        .collect::<Vec<_>>();
    pipes.sort_by_key(|pipe| pipe.occurrences().len());
    assert_eq!(pipes.len(), 2);
    assert_eq!(pipes[0].occurrences().len(), 1, "inner RHS owns its ^");
    assert_eq!(
        pipes[1].occurrences().len(),
        1,
        "inner LHS inherits outer ^"
    );
    assert_ne!(
        pipes[0].occurrences()[0].lookup_expression(),
        pipes[1].occurrences()[0].lookup_expression()
    );

    let closure_cut = fixture(
        r#"
fn closure_cut(input: i64) -> i64 {
    input |> (|value: i64| value + ^)(1i64)
}
"#,
        None,
    );
    assert!(
        analyze(&closure_cut).is_err(),
        "^ inside an explicit closure cannot capture the enclosing pipe"
    );

    let saved_binding = fixture(
        r#"
fn saved_binding(input: i64) -> i64 {
    let saved = input
    input |> (|value: i64| value + saved)
}
"#,
        None,
    );
    analyze(&saved_binding).expect("explicit saved binding remains valid");
}

#[test]
fn pipe_binding_identity_is_owner_and_left_type_bound() {
    let fixture = fixture(
        r"
fn identity_i64(value: i64) -> i64 { value }
fn identity_bool(value: bool) -> bool { value }

fn first(input: i64) -> i64 { input |> identity_i64(^) }
fn second(input: i64) -> i64 { input |> identity_i64(^) }
fn bool_value(input: bool) -> bool { input |> identity_bool(^) }
",
        None,
    );
    let report = analyze(&fixture).expect("pipe identity analysis");
    let identities = report
        .expressions()
        .filter_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Pipe(pipe) => Some(pipe),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(identities.len(), 3);
    assert_ne!(
        identities[0].binding_identity(),
        identities[1].binding_identity()
    );
    assert_ne!(
        identities[0].binding_identity(),
        identities[2].binding_identity()
    );
    assert_ne!(
        identities[1].binding_identity(),
        identities[2].binding_identity()
    );
}

#[test]
fn carrier_blocks_are_the_nearest_checked_try_boundaries() {
    let fixture = fixture(
        r"
fn retain_result(input: Result<i64, String>) -> Result<i64, String> {
    result {
        let value = try input
        value
    }
}

fn retain_option(input: Option<i64>) -> Option<i64> {
    option {
        let value = try input
        value
    }
}
",
        None,
    );
    let report = analyze(&fixture).expect("carrier block Try analysis");
    let boundaries = report
        .expressions()
        .filter_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Try(tried) => Some(tried.boundary()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(boundaries.len(), 2);
    assert!(
        boundaries.iter().all(|boundary| {
            matches!(boundary.owner(), CheckedTryBoundaryOwner::CarrierBlock(_))
        })
    );
    assert!(report.expressions().any(|(_, expression)| {
        matches!(
            expression.value_type(),
            Some(TypeKind::Result { ok, error })
                if **ok == TypeKind::I64 && **error == TypeKind::String
        )
    }));
    assert!(report.expressions().any(|(_, expression)| {
        matches!(expression.value_type(), Some(TypeKind::Option(item)) if **item == TypeKind::I64)
    }));
}

#[test]
fn option_block_wraps_its_tail_without_constructing_a_need() {
    let fixture = fixture(
        r"
fn selected() -> Option<i64> {
    option { 7i64 }
}
",
        None,
    );
    let report = analyze(&fixture).expect("Option carrier block final analysis");
    assert!(report.expressions().any(|(_, expression)| {
        matches!(
            expression.value_type(),
            Some(TypeKind::Option(value)) if **value == TypeKind::I64
        )
    }));
    assert!(
        !report
            .expressions()
            .any(|(_, expression)| matches!(expression.value_type(), Some(TypeKind::Need(_))))
    );
}

#[test]
fn nested_yield_classifies_stream_factory_but_independent_owners_do_not_leak() {
    let generator = fixture(
        r"
fn produce() -> Stream<i64, String> {
    if false {
        yield 1i64;
    }
}
",
        None,
    );
    let report = analyze(&generator).expect("nested generator analysis");
    let owner = function_owner(&generator, "produce");
    assert_eq!(
        report.item(owner).expect("generator fact").role(),
        &CheckedItemRole::Function {
            execution: CheckedFunctionExecution::StreamFactory {
                item: TypeKind::I64,
                error: TypeKind::String,
                own_scope_yields: 1,
            },
            suspension: CheckedSuspensionRole::MaySuspend,
        }
    );

    let direct = fixture(
        r"
fn passthrough(stream: Stream<i64, String>) -> Stream<i64, String> {
    let hidden = || {
        yield 1i64;
    };
    let sequence = seq {
        yield 2i64;
    };
    stream
}
",
        None,
    );
    let report = analyze(&direct).expect("independent execution-owner analysis");
    let owner = function_owner(&direct, "passthrough");
    assert_eq!(
        report.item(owner).expect("direct function fact").role(),
        &CheckedItemRole::Function {
            execution: CheckedFunctionExecution::DirectFrame,
            suspension: CheckedSuspensionRole::NonSuspending,
        }
    );
}

#[test]
fn checked_catalog_keeps_closure_body_effects_latent() {
    let fixture = fixture("fn root() { let callback = || 1; 2 }\n", None);
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root module");
    let (closure_owner, closure_body) = module
        .expressions()
        .find_map(|(owner, expression)| match expression.kind() {
            HirExprKind::Closure(closure) => Some((owner, closure.body())),
            _ => None,
        })
        .expect("closure expression");
    let function_tail = module
        .items()
        .find_map(|(_, item)| match item.kind() {
            HirItemKind::Function(function) => match function.body() {
                HirFunctionBody::Block { tail, .. } => Some(*tail),
                HirFunctionBody::Error(_) => None,
            },
            _ => None,
        })
        .expect("function tail");
    let mut input = complete_input(&fixture);
    let closure_effects = set_expression_effect(&mut input, closure_body, "fs.read");
    let outer_effects = set_expression_effect(&mut input, function_tail, "fs.write");
    let (_, catalog) = checked_callables(&fixture, &input);
    let declaration = fixture
        .symbols
        .callable_symbols()
        .next()
        .expect("function declaration")
        .declaration();
    let facts = catalog
        .project_callable(declaration)
        .expect("checked function facts");
    assert_eq!(
        facts
            .actual_row()
            .and_then(crate::effect_row::EffectRow::closed_value),
        Some(outer_effects.clone()),
        "creating the closure must not perform its body effects"
    );

    let closure_source = module
        .source_site(
            module.provenance().source_identity(),
            HirSourceQuery::Expr {
                owner: closure_owner,
                role: HirExprSourceRole::Whole,
            },
        )
        .expect("closure source lookup");
    let HirSourcePresence::Present(HirSourceSite::Span(closure_source)) = closure_source.presence()
    else {
        panic!("closure must retain an authored source span");
    };
    let closure_id =
        CheckedClosureId::from_checked_expression(facts.id().clone(), closure_source.clone())
            .expect("source-bound closure identity");
    assert_eq!(
        catalog
            .closure_row(&closure_id)
            .expect("checked closure row")
            .closed_value()
            .as_ref()
            .expect("closed effect row"),
        &closure_effects
    );
    assert_eq!(
        catalog
            .closure_at_source(closure_source)
            .expect("source-indexed checked closure row")
            .closed_value()
            .as_ref()
            .expect("closed effect row"),
        &closure_effects
    );
    assert!(!outer_effects.contains(&EffectId::parse("fs.read").expect("effect identity")));
}

#[test]
fn checked_catalog_closure_rows_use_project_callee_exposed_effect_contract() {
    let fixture = fixture(
        r#"
fn bounded() -> i64 effects { fs.read } {
    1i64
}

fn root() {
    let callback = || bounded();
    ()
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("project-call closure effect analysis");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let (_, module) = executable.modules().next().expect("root module");
    let closure_owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Closure(_)).then_some(owner)
        })
        .expect("closure expression");
    let Some(TypeKind::Function { effects, .. }) = report
        .expression(closure_owner)
        .and_then(|checked| checked.result().value_type())
    else {
        panic!("the closure value keeps its function type");
    };
    assert_eq!(
        effects
            .closed_value()
            .as_ref()
            .expect("closed effect row")
            .to_labels(),
        ["fs.read"]
    );
    let closure_source = module
        .source_site(
            module.provenance().source_identity(),
            HirSourceQuery::Expr {
                owner: closure_owner,
                role: HirExprSourceRole::Whole,
            },
        )
        .expect("closure source lookup");
    let HirSourcePresence::Present(HirSourceSite::Span(closure_source)) = closure_source.presence()
    else {
        panic!("closure must retain an authored source span");
    };

    assert_eq!(
        report
            .checked_callables()
            .closure_at_source(closure_source)
            .expect("source-indexed checked closure row")
            .closed_value()
            .as_ref()
            .expect("closed effect row")
            .to_labels(),
        ["fs.read"]
    );
    assert_eq!(
        report
            .checked_callables()
            .closure_execution_at_source(closure_source)
            .expect("source-indexed checked closure execution")
            .control(),
        CheckedExecutableControlRole::FlowRequired,
        "a closure containing a project call requires the same Flow control family as an ordinary function"
    );
}

#[test]
fn incomplete_or_duplicate_fact_sets_never_publish() {
    let fixture = fixture("fn root() {}\n", None);
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let complete = complete_input(&fixture);
    let (topology, checked_catalog) = checked_callables(&fixture, &complete);

    let mut missing = complete_input(&fixture);
    missing.expressions.pop();
    assert!(matches!(
        FinalSemanticAnalysis::try_new(
            executable,
            &fixture.symbols,
            Arc::clone(&topology),
            Arc::clone(&checked_catalog),
            missing
        ),
        Err(FinalSemanticAnalysisError::MissingFact { .. })
    ));

    let mut duplicate = complete_input(&fixture);
    let expression = duplicate.expressions[0].clone();
    duplicate.expressions.push(expression);
    assert!(matches!(
        FinalSemanticAnalysis::try_new(
            executable,
            &fixture.symbols,
            topology,
            checked_catalog,
            duplicate
        ),
        Err(FinalSemanticAnalysisError::DuplicateFact { .. })
    ));
}

#[test]
fn cancellation_is_terminal_before_any_report_is_observable() {
    let fixture = fixture("fn root() {}\n", None);
    let cancellation = AtomicBool::new(true);
    let input = complete_input(&fixture);
    let (topology, checked_callables) = checked_callables(&fixture, &input);
    let result = FinalSemanticAnalysis::try_new_with_control(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        topology,
        checked_callables,
        input,
        FinalSemanticAnalysisControl::new(&cancellation),
    );
    assert!(matches!(result, Err(FinalSemanticAnalysisError::Cancelled)));
}

#[test]
fn every_call_expression_requires_one_sealed_shared_resolver_fact() {
    let fixture = fixture("fn target() {}\nfn caller() { target(); }\n", None);
    let call_owner = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .flat_map(|(_, module)| module.expressions())
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Call(_)).then_some(owner)
        })
        .expect("fixture call owner");
    let accepted = analyze(&fixture).expect("complete call fixture analysis");
    let input = complete_input(&fixture);
    let result = FinalSemanticAnalysis::try_new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        Arc::clone(accepted.hir_topology()),
        accepted.checked_callables().clone(),
        input,
    );
    let Err(FinalSemanticAnalysisError::CallSeal(failure)) = result else {
        panic!("missing sealed resolver graph result: {result:?}");
    };
    let location =
        FinalCallSealLocation::Site(crate::callable::CheckedCallSite::HirCall(call_owner));
    assert_eq!(failure.location(), location);
    assert_eq!(
        failure,
        super::FinalCallSealFailure::new(
            location,
            CallConstraintInvariant::MissingOrStalePreparedNode,
        )
    );
}

#[test]
fn contextual_entity_family_child_is_owned_by_its_root_resolution() {
    let fixture = fixture(
        "pub struct RouteInfo { route: Ref<Flow>, speaker: Ref<Character> }\n",
        None,
    );
    let report = analyze(&fixture).expect("entity-family roots have complete final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let roots = module
        .types()
        .filter_map(|(owner, ty)| match ty.kind() {
            HirTypeKind::Generic(generic)
                if generic.base().segments().last().is_some_and(|segment| {
                    matches!(segment, arcweft_lang_hir::leaf::HirPathSegment::Identifier(name) if name.as_str() == "Ref")
                }) => Some((owner, generic.arguments()[0])),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(roots.len(), 2);

    for (root, child) in roots {
        assert!(report.ty(root).is_some(), "Ref root is a runtime type");
        assert_eq!(
            report.ty(child),
            None,
            "contextual entity-family atom is not a standalone runtime type"
        );
        let resolution = report
            .type_resolution(root)
            .expect("one nominal report owns the complete structural root");
        let child = resolution
            .outcome()
            .product()
            .nodes()
            .iter()
            .find(|node| node.node() == child)
            .expect("root report retains the exact contextual child");
        assert!(matches!(
            child.outcome(),
            TypeNameResolution::EntityFamily(EntityKind::Flow | EntityKind::Character)
        ));
        assert_eq!(child.recovered(), None);
    }
}

#[test]
fn alias_use_reports_idempotently_share_the_declaration_target_fact() {
    let fixture = fixture(
        concat!(
            "use crate.child.PublicAlias as ImportedAlias\n",
            "fn identity(value: ImportedAlias) -> crate.child.PublicAlias { value }\n",
        ),
        Some("pub struct Record {}\npub type PublicAlias = Record\n"),
    );
    let report = analyze(&fixture).expect("overlapping alias products agree on one type fact");
    let executable = fixture.project.analysis_view().expect("executable HIR");
    let child = executable
        .module(
            &CanonicalModulePath::crate_root()
                .join(ModuleSegment::new("child").expect("module segment")),
        )
        .expect("child HIR module");
    let alias_target = child
        .items()
        .find_map(|(_, item)| match item.kind() {
            HirItemKind::TypeAlias(alias) => Some(alias.target()),
            _ => None,
        })
        .expect("alias target type owner");
    let root = executable
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let type_owners = root
        .items()
        .find_map(|(_, item)| match item.kind() {
            HirItemKind::Function(function)
                if function
                    .name()
                    .resolved()
                    .is_some_and(|name| name.as_str() == "identity") =>
            {
                Some([
                    function.parameter_groups()[0].parameters()[0].ty(),
                    function.return_type().expect("authored return type"),
                ])
            }
            _ => None,
        })
        .expect("identity function");

    for owner in type_owners {
        let resolution = report
            .type_resolution(owner)
            .expect("each authored alias use retains its root report");
        assert!(
            resolution
                .outcome()
                .product()
                .nodes()
                .iter()
                .any(|node| node.node() == alias_target),
            "each alias-use report reuses the declaration target fact"
        );
    }
    assert!(report.ty(alias_target).is_some());
}

#[test]
fn type_resolution_fact_union_rejects_disagreement() {
    let fixture = fixture("fn root(value: i32) {}\n", None);
    let owner = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .find_map(|(_, module)| module.types().next().map(|(owner, _)| owner))
        .expect("type owner");
    let mut facts = BTreeMap::new();
    let resolved: Option<TypeKind> = Some(TypeKind::I32);

    super::report::merge_type_resolution_fact(&mut facts, owner, &resolved)
        .expect("first fact is accepted");
    super::report::merge_type_resolution_fact(&mut facts, owner, &resolved)
        .expect("identical overlap is idempotent");
    let error = super::report::merge_type_resolution_fact(&mut facts, owner, &Some(TypeKind::Bool))
        .expect_err("disagreeing overlap is rejected");
    assert!(matches!(
        error,
        FinalSemanticAnalysisError::TypeResolutionReportMismatch { owner: rejected }
            if rejected == owner
    ));
}

#[test]
fn production_analyzer_selects_project_call_through_shared_resolver_once() {
    let fixture = fixture("fn target() {}\nfn caller() { target(); }\n", None);
    let report = analyze(&fixture).expect("project call final analysis");
    let calls = report.calls().collect::<Vec<_>>();
    assert_eq!(calls.len(), 1);
    let (owner, call) = calls[0];
    let selected = selected_candidate(call);
    let considered = selected_candidates(call);
    assert!(matches!(selected.id(), CallableCandidateId::Project(_)));
    assert_eq!(considered.len(), 1);
    assert_eq!(call.expression(), owner);
    assert_eq!(call.accounting().logical_argument_checks(), 0);
    assert_eq!(call.accounting().resolver_invocations(), 1);
    assert_eq!(call.accounting().candidate_argument_probes(), 0);
    assert_eq!(call.accounting().selected_replay_argument_visits(), 0);
    assert_eq!(call.accounting().retained_argument_fact_publications(), 0);
    assert_eq!(report.work().call_facts(), 1);
    assert_eq!(report.work().resolver_invocations(), 1);
    assert_eq!(report.physical_candidate_argument_evaluations().count(), 0);
}

#[test]
fn checked_callable_join_uses_the_current_catalog_row_and_digest() {
    let fixture = fixture("fn target() {}\nfn caller() { target(); }\n", None);
    let report = analyze(&fixture).expect("project call final analysis");
    let (owner, _) = report.calls().next().expect("one call fact");
    let join = report
        .checked_callable_join(owner)
        .expect("selected project callable joins the current catalog");
    let id = join
        .checked_id()
        .expect("project call has a checked callable ID");
    assert_eq!(join.digest(), Some(id.semantic_digest()));
    assert_ne!(
        join.semantic_digest()
            .expect("closed checked join")
            .as_bytes(),
        &[0; 32]
    );
}

#[test]
fn intrinsic_callable_join_keeps_typed_candidate_authority_without_a_catalog_row() {
    let fixture = fixture("fn caller() { String.with_capacity(8); }\n", None);
    let report = analyze(&fixture).expect("typed intrinsic call final analysis");
    let (owner, _) = report.calls().next().expect("one call fact");
    let join = report
        .checked_callable_join(owner)
        .expect("typed intrinsic joins without fabricating a checked catalog row");
    assert!(join.checked_id().is_none());
    assert!(join.digest().is_none());
    assert_ne!(
        join.semantic_digest()
            .expect("closed checked join")
            .as_bytes(),
        &[0; 32]
    );
}

#[test]
fn checked_callable_join_rejects_missing_call_evidence() {
    let fixture = fixture("fn root() {}\n", None);
    let report = analyze(&fixture).expect("root final analysis");
    let owner = report
        .expressions()
        .next()
        .map(|(owner, _)| owner)
        .expect("root expression fact");
    assert_eq!(
        report.checked_callable_join(owner),
        Err(super::CheckedExpressionEdgeError::Callable(
            super::CheckedCallableJoinError::NotSelected,
        ))
    );
}

#[test]
fn checked_child_edges_preserve_hir_order_and_role_ordinals() {
    let fixture = fixture("fn root() -> (i64, i64) { (1i64, 2i64) }\n", None);
    let report = analyze(&fixture).expect("tuple final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (owner, expression) = module
        .expressions()
        .find(|(_, expression)| matches!(expression.kind(), HirExprKind::Tuple(_)))
        .expect("tuple expression");
    let expected = expression.kind().direct_expression_children();
    let checked = report
        .checked_child_edges(owner)
        .expect("tuple children have checked facts");
    assert_eq!(
        checked
            .iter()
            .map(CheckedExpressionChildEdge::child)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        checked
            .iter()
            .map(|edge| edge.role().semantic_tag())
            .collect::<Vec<_>>(),
        [0x1000, 0x1000]
    );
}

#[test]
fn checked_record_fields_use_declaration_ordinals_not_authored_order() {
    let fixture = fixture(
        concat!(
            "struct Pair { first: i64, second: bool }\n",
            "fn root() -> Pair { Pair { second = true, first = 1i64 } }\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("record literal final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (owner, expression) = module
        .expressions()
        .find(|(_, expression)| matches!(expression.kind(), HirExprKind::Record(_)))
        .expect("record expression");
    let expected = expression.kind().direct_expression_children();
    let edges = report
        .checked_child_edges(owner)
        .expect("record fields have checked evidence");
    let edge_fact = report
        .checked_expression_edge_fact(owner)
        .expect("record field fact");
    assert_eq!(
        edges
            .iter()
            .map(CheckedExpressionChildEdge::child)
            .collect::<Vec<_>>(),
        expected
    );
    let accepted_ordinals = edges
        .iter()
        .map(|edge| match edge.role() {
            CheckedExpressionChildRole::RecordField {
                source_ordinal,
                accepted_field,
            } => {
                let field = edge_fact
                    .record_fields()
                    .iter()
                    .find(|field| field.source_ordinal() == *source_ordinal)
                    .expect("accepted record field row");
                assert_eq!(*accepted_field, field.semantic_id());
                (*source_ordinal, field.declaration_ordinal())
            }
            other => panic!("unexpected record child role: {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(accepted_ordinals, [(0, 1), (1, 0)]);
}

fn checked_match_product(
    report: &FinalSemanticAnalysis,
    project: arcweft_lang_hir::project::HirAnalysisProjectView<'_>,
    _module: &HirModule,
    symbols: &ProjectSymbolTable,
    owner: arcweft_lang_hir::identity::ExprId,
) -> super::CheckedMatch {
    report
        .checked_match(
            project,
            symbols,
            owner,
            super::CheckedMatchLimits::PRODUCTION,
        )
        .expect("generic Match semantic product")
}

#[test]
fn checked_match_fact_and_edges_retain_exact_guard_presence_and_children() {
    let fixture = fixture(
        concat!(
            "fn root(flag: bool) -> i64 {\n",
            "    match flag {\n",
            "        true when true => 1i64\n",
            "        _ => 2i64\n",
            "    }\n",
            "}\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("ordinary Match final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (owner, expression) = module
        .expressions()
        .find(|(_, expression)| matches!(expression.kind(), HirExprKind::Match(_)))
        .expect("ordinary Match expression");
    let HirExprKind::Match(authored) = expression.kind() else {
        unreachable!("filtered Match expression")
    };
    let checked = report.expression(owner).expect("checked Match owner");
    let match_fact = checked.match_fact().expect("checked Match fact");
    assert_eq!(match_fact.scrutinee(), authored.scrutinee());
    assert_eq!(match_fact.arms().len(), authored.arms().len());
    for (authored, accepted) in authored.arms().iter().zip(match_fact.arms()) {
        assert_eq!(accepted.guard(), authored.guard());
        assert_eq!(accepted.value(), authored.value());
    }
    let edges = report
        .checked_child_edges(owner)
        .expect("Match child edges have complete checked evidence");
    assert_eq!(
        edges
            .iter()
            .map(CheckedExpressionChildEdge::child)
            .collect::<Vec<_>>(),
        expression.kind().direct_expression_children()
    );
    assert!(
        edges
            .iter()
            .any(|edge| matches!(edge.role(), CheckedExpressionChildRole::Guard { arm: 0 }))
    );
    assert!(
        edges
            .iter()
            .any(|edge| matches!(edge.role(), CheckedExpressionChildRole::ArmValue { arm: 1 }))
    );
    let product = checked_match_product(
        &report,
        fixture.project.analysis_view().expect("executable HIR"),
        module,
        &fixture.symbols,
        owner,
    );
    assert_eq!(product.arms().len(), 2);
    assert!(product.coverage().exhaustive());
    assert_ne!(product.semantic_digest().as_bytes(), &[0; 32]);
}

#[test]
fn checked_match_semantic_path_crosses_the_typed_statement_root() {
    let fixture = fixture(
        concat!(
            "fn root(flag: bool) -> i64 {\n",
            "    let selected = match flag {\n",
            "        true => 1i64\n",
            "        false => 2i64\n",
            "    }\n",
            "    selected\n",
            "}\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("statement-root Match final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
        })
        .expect("statement initializer Match");
    let product = checked_match_product(&report, project, module, &fixture.symbols, owner);
    assert!(product.coverage().exhaustive());
    assert_eq!(product.arms().len(), 2);
}

#[test]
fn checked_match_transcript_retains_stable_option_binding_rows() {
    let fixture = fixture(
        r#"
fn root(value: Option<i64>) -> i64 {
    match value {
        .Some(item) => item
        .None => 0i64
    }
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("Option Match final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
        })
        .expect("Option Match expression");
    let product = checked_match_product(&report, project, module, &fixture.symbols, owner);
    assert!(product.coverage().exhaustive());
    assert!(product.coverage().unreachable().is_empty());
    let some = product.arms().first().expect("Some arm");
    assert_eq!(some.bindings().len(), 1);
    assert_ne!(some.bindings()[0].ty().as_bytes(), &[0; 32]);
    assert!(matches!(
        some.bindings()[0].coordinate(),
        StableCheckedValueCoordinate::Binding(_)
    ));
}

#[test]
fn checked_match_transcript_rejects_non_exhaustive_and_enforces_limits() {
    let incomplete = fixture(
        "fn root(flag: bool) -> i64 { match flag { true => 1i64 } }\n",
        None,
    );
    let Err(FinalSemanticAnalysisError::MatchCoverage { source, .. }) = analyze(&incomplete) else {
        panic!("unused non-exhaustive Match must be rejected at publication");
    };
    assert!(matches!(source.as_ref(),
        super::CheckedSemanticTranscriptError::NonExhaustive { witness }
            if witness.boolean() == Some(false)));
    let fixture = fixture(
        "fn root(flag: bool) -> i64 { match flag { true => 1i64, false => 0i64 } }\n",
        None,
    );
    let report = analyze(&fixture).expect("complete source Match");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
        })
        .expect("complete Match expression");
    let byte_limited = report.checked_match(
        project,
        &fixture.symbols,
        owner,
        CheckedMatchLimits::PRODUCTION.with_limit(CheckedMatchLimitKind::TranscriptBytes, 0),
    );
    assert!(matches!(
        byte_limited,
        Err(super::CheckedSemanticTranscriptError::LimitExceeded {
            kind: CheckedMatchLimitKind::TranscriptBytes,
            limit: 0,
            ..
        })
    ));
}

#[test]
fn checked_match_coverage_reports_guarded_rows_redundant_after_prior_coverage() {
    let fixture = fixture(
        r#"
fn root(flag: bool, ready: bool) -> i64 {
    match flag {
        true => 1i64
        true when ready => 2i64
        false => 3i64
    }
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("guarded Match final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
        })
        .expect("guarded Match expression");
    let product = checked_match_product(&report, project, module, &fixture.symbols, owner);
    assert!(product.coverage().exhaustive());
    let unreachable = product.coverage().unreachable();
    assert_eq!(unreachable.len(), 1);
    assert_eq!(unreachable[0].arm().ordinal(), 1);
    assert_eq!(
        unreachable[0].reason(),
        CheckedUnreachableReason::CoveredByPriorUsefulArms
    );
}

#[test]
fn declaration_paths_retain_nested_thread_body_coordinates() {
    let fixture = fixture(
        r#"
flow main(flag: bool) {
    thread {
        if flag {
            match flag {
                true => {}
                false => {}
            }
        }
    }
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("nested Thread path final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.owner() == arcweft_lang_hir::symbol::CallableDeclarationOwner::Flow)
        .expect("root flow callable")
        .declaration();
    let topology = project
        .accept_symbol_generation(&fixture.symbols)
        .expect("accepted HIR symbol generation")
        .into_evaluation_topology()
        .expect("project evaluation topology");
    let paths = topology
        .declaration_semantic_paths(declaration)
        .expect("nested Thread semantic paths");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let match_scrutinee = module
        .statements()
        .find_map(|(_, statement)| match statement.kind() {
            HirStmtKind::Match(matched) => Some(matched.scrutinee()),
            _ => None,
        })
        .expect("Thread Match scrutinee path expression");
    let path = paths
        .expression(match_scrutinee)
        .expect("Thread Match scrutinee semantic path");
    assert!(
        path.steps()
            .iter()
            .any(|step| matches!(step, HirSemanticPathStep::StatementBody(_)))
    );
    assert!(path.steps().iter().any(|step| {
        matches!(
            step,
            HirSemanticPathStep::Body(
                arcweft_lang_hir::body_edges::HirBodyChildRole::ThreadItem { .. }
            )
        )
    }));
    assert!(
        report
            .expressions()
            .any(|(owner, _)| paths.expression(owner).is_some())
    );
}

#[test]
fn semantic_coordinate_index_issues_only_from_the_exact_declaration_local_path() {
    let fixture = fixture(
        r#"
flow root {
    let value: i64 = 1i64
}
flow other {}
"#,
        None,
    );
    let report = analyze(&fixture).expect("coordinate edge authority");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let local = module
        .locals()
        .map(|(owner, _)| owner)
        .find(|owner| {
            report
                .accepted_root_catalog()
                .semantic_path((*owner).into())
                .expect("sealed local lookup")
                .is_some()
        })
        .expect("root binding local");
    let index = SemanticCoordinateIndex::new(report.accepted_root_catalog(), &report);
    let mut body_locator = None;
    'body: for module in report.accepted_root_catalog().topology().modules() {
        for entry in module.entries() {
            for paths in std::iter::once(entry.paths()).chain(entry.body().map(|body| body.paths()))
            {
                if let Some(row) = paths.body_rows().first() {
                    body_locator = Some(HirSemanticBodyLocator::new(
                        paths.root().clone(),
                        row.owner().clone(),
                    ));
                    break 'body;
                }
            }
        }
    }
    let body_locator = body_locator.expect("accepted body locator");
    let body_evidence = index
        .body_evidence(body_locator.clone())
        .expect("stable body coordinate evidence");
    assert_eq!(body_evidence.locator(), &body_locator);
    let body_coordinate = body_evidence.into_coordinate();
    assert!(
        body_coordinate
            .canonical_bytes()
            .unwrap()
            .starts_with(&body_coordinate.path().canonical_bytes().unwrap())
    );
    assert_eq!(
        body_coordinate.path().root(),
        *report
            .accepted_root_catalog()
            .root_for_hir(body_locator.root())
            .unwrap()
    );
    let statement = module
        .statements()
        .map(|(owner, _)| owner)
        .find(|owner| {
            report
                .accepted_root_catalog()
                .semantic_path((*owner).into())
                .expect("sealed statement lookup")
                .is_some()
        })
        .expect("root statement");
    let pattern = module
        .patterns()
        .map(|(owner, _)| owner)
        .find(|owner| {
            report
                .accepted_root_catalog()
                .semantic_path((*owner).into())
                .expect("sealed pattern lookup")
                .is_some()
        })
        .expect("root pattern");
    let statement_evidence = index
        .statement_evidence(statement)
        .expect("stable statement coordinate evidence");
    assert_eq!(statement_evidence.owner(), statement);
    let statement_coordinate = statement_evidence.into_coordinate();
    assert_eq!(
        statement_coordinate.canonical_bytes().unwrap(),
        statement_coordinate.path().canonical_bytes().unwrap()
    );
    let pattern_evidence = index
        .pattern_evidence(pattern)
        .expect("stable pattern coordinate evidence");
    assert_eq!(pattern_evidence.owner(), pattern);
    let pattern_coordinate = pattern_evidence.into_coordinate();
    assert_eq!(
        pattern_coordinate.canonical_bytes().unwrap(),
        pattern_coordinate.path().canonical_bytes().unwrap()
    );
    let binding = index
        .binding_evidence(local)
        .expect("stable binding coordinate evidence");
    assert_eq!(binding.owner(), local);
    let binding = binding.into_coordinate();
    assert_eq!(
        binding.canonical_bytes().unwrap(),
        binding.path().canonical_bytes().unwrap()
    );
    assert!(binding.path().steps().iter().all(|step| !matches!(
        step,
        crate::semantic_coordinate::CheckedSemanticPathStep::Expression(_)
    )));

    let foreign_fixture =
        crate::final_analysis::tests::fixture("fn foreign() -> i64 { 0i64 }\n", None);
    let foreign_project = foreign_fixture
        .project
        .analysis_view()
        .expect("foreign executable HIR");
    let foreign_owner = foreign_project
        .module(&CanonicalModulePath::crate_root())
        .expect("foreign root module")
        .expressions()
        .next()
        .expect("foreign expression")
        .0;
    assert_eq!(
        index.expression(foreign_owner),
        Err(
            crate::semantic_coordinate::SemanticCoordinateIndexError::MissingOwner {
                owner: foreign_owner.into()
            }
        )
    );
}

#[test]
fn semantic_coordinate_index_resolves_expression_hops_from_checked_edges() {
    let fixture = fixture("fn root() -> i64 { 1i64 + 2i64 }\n", None);
    let report = analyze(&fixture).expect("expression edge authority");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root module");
    let owner = module
        .expressions()
        .map(|(owner, _)| owner)
        .find(|owner| {
            report
                .accepted_root_catalog()
                .semantic_path((*owner).into())
                .expect("sealed expression lookup")
                .is_some_and(|location| {
                    location
                        .path()
                        .steps()
                        .iter()
                        .any(|step| matches!(step, HirSemanticPathStep::Expression(_)))
                })
        })
        .expect("expression reached through a checked hop");
    let index = SemanticCoordinateIndex::new(report.accepted_root_catalog(), &report);
    let checked = index
        .expression_evidence(owner)
        .expect("checked expression hop coordinate evidence");
    assert_eq!(checked.owner(), owner);
    let checked = checked.into_coordinate();
    assert!(checked.steps().iter().any(|step| {
        matches!(
            step,
            crate::semantic_coordinate::CheckedSemanticPathStep::Expression(_)
        )
    }));

    let matching = CheckedCallExecutionSource::seal(
        CheckedCallArgumentSlotSource::Expression(owner),
        index
            .expression_evidence(owner)
            .expect("matching expression coordinate evidence"),
    )
    .expect("execution source consumes exact owner evidence");
    assert_eq!(
        matching.coordinate(),
        &StableCheckedValueCoordinate::Expression(checked)
    );

    let other = module
        .expressions()
        .map(|(candidate, _)| candidate)
        .find(|candidate| *candidate != owner)
        .expect("distinct expression owner");
    assert_eq!(
        CheckedCallExecutionSource::seal(
            CheckedCallArgumentSlotSource::Expression(other),
            index
                .expression_evidence(owner)
                .expect("mismatched expression coordinate evidence"),
        ),
        Err(CallConstraintInvariant::PreparedCallSiteMismatch)
    );
}

#[test]
fn semantic_coordinate_index_issues_output_target_with_affine_application_owner() {
    let fixture = character_nominal_fixture(concat!(
        "pub character akane {}\n",
        "flow line() -> String {\n",
        "    let (_, cue) = akane(voice=auto)[聞いて。[p]]\n",
        "    with:\n",
        "        let actor = akane.stage.acquire(scope=line)\n",
        "        let cue = at(0.42s):\n",
        "            actor.look(.normal, crossfade=120ms)\n",
        "        let voice = line.voice_handle()\n",
        "        out (voice, cue)\n",
        "    return \"done\"\n",
        "}\n",
    ));
    let report = analyze(&fixture).expect("line-plan out final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let statement = module
        .statements()
        .find_map(|(owner, value)| matches!(value.kind(), HirStmtKind::Out { .. }).then_some(owner))
        .expect("line-plan out statement");
    let index = SemanticCoordinateIndex::new(report.accepted_root_catalog(), &report);
    let evidence = index
        .control_transfer_evidence(statement)
        .expect("checked line-plan out target");
    assert_eq!(evidence.owner(), statement);
    assert_eq!(evidence.kind(), HirControlTransferKind::Out);
    let CheckedControlTransferTarget::Output(output) = evidence.target() else {
        panic!("out must retain an output target");
    };
    let coordinate = output.coordinate();
    let mut expected = coordinate.application().canonical_bytes().unwrap();
    expected.extend_from_slice(&[1, 0]);
    assert_eq!(coordinate.canonical_bytes().unwrap(), expected);
    assert!(coordinate.canonical_bytes().unwrap().ends_with(&[1, 0]));
}

#[test]
fn semantic_coordinate_index_issues_all_loop_families_with_affine_statement_owners() {
    let mut observed = BTreeSet::new();
    for (source, expected_family, expected_kind) in [
        (
            "flow root {\n    let result = loop {\n        loop {\n            break\n        }\n        break\n    }\n}\n",
            HirLoopTargetFamily::LoopExpression,
            HirControlTransferKind::Break,
        ),
        (
            "flow root {\n    let ready: bool = true\n    while ready {\n        continue\n    }\n}\n",
            HirLoopTargetFamily::WhileStatement,
            HirControlTransferKind::Continue,
        ),
        (
            "flow root {\n    let values: Vec<bool> = [true, false]\n    for value in values {\n        continue\n    }\n}\n",
            HirLoopTargetFamily::ForStatement,
            HirControlTransferKind::Continue,
        ),
        (
            "flow root {\n    let maybe: Option<i64> = option { 1i64 }\n    while let .Some(value) = maybe {\n        break\n    }\n}\n",
            HirLoopTargetFamily::WhileLetStatement,
            HirControlTransferKind::Break,
        ),
    ] {
        let fixture = fixture(source, None);
        let report = analyze(&fixture).expect("loop-family final analysis");
        let project = fixture.project.analysis_view().expect("executable HIR");
        let module = project
            .module(&CanonicalModulePath::crate_root())
            .expect("root HIR module");
        let index = SemanticCoordinateIndex::new(report.accepted_root_catalog(), &report);
        let mut matched = false;
        for (statement, value) in module.statements() {
            let kind = match value.kind() {
                HirStmtKind::Break { .. } => HirControlTransferKind::Break,
                HirStmtKind::Continue { .. } => HirControlTransferKind::Continue,
                _ => continue,
            };
            let evidence = index
                .control_transfer_evidence(statement)
                .expect("checked loop target");
            assert_eq!(evidence.owner(), statement);
            assert_eq!(evidence.kind(), kind);
            let CheckedControlTransferTarget::Loop(loop_target) = evidence.target() else {
                panic!("loop control must retain a loop target");
            };
            if kind == expected_kind {
                assert_eq!(loop_target.family(), expected_family);
                observed.insert(loop_target.family());
                assert!(
                    loop_target
                        .body()
                        .canonical_bytes()
                        .unwrap()
                        .starts_with(&loop_target.body().path().canonical_bytes().unwrap())
                );
                matched = true;
            }
        }
        assert!(matched, "fixture must contain the expected loop transfer");
    }
    assert_eq!(
        observed,
        BTreeSet::from([
            HirLoopTargetFamily::LoopExpression,
            HirLoopTargetFamily::WhileStatement,
            HirLoopTargetFamily::WhileLetStatement,
            HirLoopTargetFamily::ForStatement,
        ])
    );
}

#[test]
fn checked_match_project_enum_consumes_layout_free_semantic_cases() {
    let fixture = fixture(
        r#"
enum Route {
    Opening,
    Closing,
}

fn root(route: Route) -> i64 {
    match route {
        .Opening => 1i64
        .Closing => 2i64
    }
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("project enum Match final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (owner, authored_match) = module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::Match(authored_match) = expression.kind() else {
                return None;
            };
            Some((owner, authored_match))
        })
        .expect("project enum Match expression");
    let semantic_type = report
        .expression(authored_match.scrutinee())
        .expect("checked enum scrutinee")
        .value_type()
        .expect("enum scrutinee value")
        .semantic_identity_digest()
        .expect("stable fixture type");
    let definition = report
        .project_nominal_semantic(semantic_type)
        .expect("layout-free project nominal semantics");
    let cases = definition.cases().expect("project enum semantic cases");
    assert_eq!(cases.len(), 2);
    for (ordinal, arm) in authored_match.arms().iter().enumerate() {
        let checked = report.pattern(arm.pattern()).expect("checked enum pattern");
        let CheckedPatternResolution::Variant(resolution) = checked.resolution() else {
            panic!("enum arm must retain a checked variant case");
        };
        assert_eq!(
            resolution.selected().semantic_id(),
            cases[ordinal].semantic_id()
        );
    }
    let product = checked_match_product(&report, project, module, &fixture.symbols, owner);
    assert!(product.coverage().exhaustive());
    assert_ne!(product.coverage().domain_digest().as_bytes(), &[0; 32]);
    assert_ne!(
        product.arms()[0].pattern().as_bytes(),
        product.arms()[1].pattern().as_bytes()
    );
}

#[test]
fn checked_match_transcript_changes_when_source_arm_order_changes() {
    let build = |source: &str| {
        let fixture = fixture(source, None);
        let report = analyze(&fixture).expect("ordered Match final analysis");
        let project = fixture.project.analysis_view().expect("executable HIR");
        let module = project
            .module(&CanonicalModulePath::crate_root())
            .expect("root HIR module");
        let owner = module
            .expressions()
            .find_map(|(owner, expression)| {
                matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
            })
            .expect("Match expression");
        let product = checked_match_product(&report, project, module, &fixture.symbols, owner);
        *product.semantic_digest().as_bytes()
    };

    let first = build(
        r#"
fn root(flag: bool) -> i64 {
    match flag {
        true => 1i64
        false => 2i64
    }
}
"#,
    );
    let reordered = build(
        r#"
fn root(flag: bool) -> i64 {
    match flag {
        false => 2i64
        true => 1i64
    }
}
"#,
    );
    assert_ne!(first, reordered);
}

#[test]
fn checked_match_transcript_commits_checked_callable_contract() {
    let build = |effect: &str| {
        let source = format!(
            r#"
fn callee() -> i64 effects {{ {effect} }} {{
    1i64
}}

fn root(flag: bool) -> i64 {{
    match flag {{
        true => callee()
        false => 0i64
    }}
}}
"#
        );
        let fixture = fixture(&source, None);
        let report = analyze(&fixture).expect("call-contract Match final analysis");
        let project = fixture.project.analysis_view().expect("executable HIR");
        let module = project
            .module(&CanonicalModulePath::crate_root())
            .expect("root HIR module");
        let owner = module
            .expressions()
            .find_map(|(owner, expression)| {
                matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
            })
            .expect("Match expression");
        let product = checked_match_product(&report, project, module, &fixture.symbols, owner);
        *product.semantic_digest().as_bytes()
    };

    assert_ne!(build("fs.read"), build("fs.write"));
}

#[test]
fn checked_match_transcript_accepts_nested_product_coverage() {
    let fixture = fixture(
        r#"
fn root(pair: (bool, bool)) -> i64 {
    match pair {
        (true, true) => 1i64
        _ => 0i64
    }
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("tuple Match final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
        })
        .expect("tuple Match expression");
    let product = checked_match_product(&report, project, module, &fixture.symbols, owner);
    assert!(product.coverage().exhaustive());
}

#[test]
fn declaration_paths_retain_for_body_and_closure_match_coordinates() {
    let fixture = fixture(
        r#"
flow root {
    let values: Vec<bool> = [true, false]
    for value in values {
        let handler = |item: bool| -> i64 {
            match item {
                true => 1i64
                false => 2i64
            }
        }
    }
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("For/closure Match final analysis");
    let project = fixture.project.analysis_view().expect("executable HIR");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.declaration().name() == "root")
        .expect("root flow callable")
        .declaration();
    let topology = project
        .accept_symbol_generation(&fixture.symbols)
        .expect("accepted HIR symbol generation")
        .into_evaluation_topology()
        .expect("project evaluation topology");
    let paths = topology
        .declaration_semantic_paths(declaration)
        .expect("For/closure semantic paths");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let match_owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::Match(_)).then_some(owner)
        })
        .expect("closure Match expression");
    let path = paths
        .expression(match_owner)
        .expect("closure Match semantic path");
    assert!(path.steps().iter().any(|step| {
        matches!(
            step,
            HirSemanticPathStep::StatementBody(arcweft_lang_hir::stmt::HirStatementBodyRole::For)
        )
    }));
    assert!(path.steps().iter().any(|step| {
        matches!(
            step,
            HirSemanticPathStep::Expression(
                arcweft_lang_hir::expr::HirExpressionChildRole::ClosureBody
            )
        )
    }));
    assert!(report.expression(match_owner).is_some());
}

#[test]
fn checked_choice_path_evidence_is_published_with_hir_child_order() {
    let fixture = fixture(
        r#"
flow main {
    choice @.first {
        @.next "Next" -> @flow.done
    }
}

flow done() -> String {
    return "done"
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("Choice path final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (owner, expression) = module
        .expressions()
        .find(|(_, expression)| matches!(expression.kind(), HirExprKind::Choice(_)))
        .expect("Choice expression");
    let checked = report.expression(owner).expect("checked Choice owner");
    assert!(checked.nested_path_evidence().is_some_and(Result::is_ok));
    let edges = report
        .checked_child_edges(owner)
        .expect("Choice nested path edges have accepted evidence");
    assert_eq!(
        edges
            .iter()
            .map(CheckedExpressionChildEdge::child)
            .collect::<Vec<_>>(),
        expression.kind().direct_expression_children()
    );
}

#[test]
fn missing_checker_owned_choice_path_evidence_rejects_publication() {
    let fixture = fixture(
        r#"
flow main {
    choice @.first {
        @.next "Next" -> @flow.done
    }
}

flow done() -> String {
    return "done"
}
"#,
        None,
    );
    let accepted = analyze(&fixture).expect("Choice path final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (owner, _) = module
        .expressions()
        .find(|(_, expression)| matches!(expression.kind(), HirExprKind::Choice(_)))
        .expect("Choice expression");
    let mut input = input_from_report(&accepted);
    let (_, checked) = input
        .expressions
        .iter_mut()
        .find(|(candidate, _)| *candidate == owner)
        .expect("checked Choice input fact");
    let complete = checked.resolved().expect("resolved Choice fixture");
    let ty = complete
        .value_type()
        .cloned()
        .expect("Choice value fixture");
    let type_selection = complete.type_selection().expect("Choice selection fixture");
    *checked = super::PreparedResolvedExpression::value(
        ty,
        type_selection,
        complete.effects().clone(),
        complete.resolution().clone(),
    )
    .into();
    let error = FinalSemanticAnalysis::try_new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        Arc::clone(accepted.hir_topology()),
        accepted.checked_callables().clone(),
        input,
    )
    .expect_err("missing nested evidence must reject atomic publication");
    assert_eq!(error, FinalSemanticAnalysisError::WrongPayloadFamily);
}

#[test]
fn checker_nested_path_error_rejects_publication() {
    let fixture = fixture(
        r#"
flow main {
    choice @.first {
        @.next "Next" -> @flow.done
    }
}

flow done() -> String {
    return "done"
}
"#,
        None,
    );
    let accepted = analyze(&fixture).expect("Choice path final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (owner, _) = module
        .expressions()
        .find(|(_, expression)| matches!(expression.kind(), HirExprKind::Choice(_)))
        .expect("Choice expression");
    let mut input = input_from_report(&accepted);
    let (_, checked) = input
        .expressions
        .iter_mut()
        .find(|(candidate, _)| *candidate == owner)
        .expect("checked Choice input fact");
    let complete = checked.resolved().expect("resolved Choice fixture");
    let ty = complete
        .value_type()
        .cloned()
        .expect("Choice value fixture");
    let type_selection = complete.type_selection().expect("Choice selection fixture");
    *checked = super::PreparedResolvedExpression::value(
        ty,
        type_selection,
        complete.effects().clone(),
        complete.resolution().clone(),
    )
    .with_nested_path_evidence(Err(super::CheckedChildEdgeError::StaleNestedPath))
    .into();
    let error = FinalSemanticAnalysis::try_new(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        Arc::clone(accepted.hir_topology()),
        accepted.checked_callables().clone(),
        input,
    )
    .expect_err("checker-owned nested-path errors must reject atomic publication");
    assert_eq!(error, FinalSemanticAnalysisError::WrongPayloadFamily);
}

#[test]
fn production_analyzer_routes_capacity_through_typed_associated_authority() {
    let fixture = fixture("fn caller() { String.with_capacity(8); }\n", None);
    let report = analyze(&fixture).expect("typed Capacity final analysis");
    let calls = report.calls().collect::<Vec<_>>();
    assert_eq!(calls.len(), 1);
    let (_, call) = calls[0];
    let selected = selected_candidate(call);
    let considered = selected_candidates(call);
    assert!(matches!(
        selected.id(),
        CallableCandidateId::CapacityMethod(_)
    ));
    assert_eq!(considered.len(), 1);
    assert_eq!(
        selected_application(call).result().value_type(),
        Some(&TypeKind::String)
    );
    assert_eq!(selected_execution_arguments(call).len(), 1);
    assert_eq!(call.accounting().logical_argument_checks(), 1);
    assert_eq!(call.accounting().resolver_invocations(), 1);
    assert_eq!(call.accounting().candidate_argument_probes(), 1);
    assert_eq!(call.accounting().selected_replay_argument_visits(), 0);
    assert_eq!(call.accounting().retained_argument_fact_publications(), 1);
    let physical = report
        .physical_candidate_argument_evaluations()
        .collect::<Vec<_>>();
    assert_eq!(physical.len(), 1);
    assert_eq!(physical[0].call_expression(), call.expression());
    assert_eq!(physical[0].candidate(), selected.id());
    assert_eq!(physical[0].argument().get(), 0);
    assert_eq!(physical[0].slot().get(), 0);
    assert_eq!(physical[0].kind(), PhysicalArgumentEvaluationKind::Authored);
    assert_eq!(
        physical[0].expected(),
        &CandidateExpectedType::Exact(TypeKind::USize)
    );
}

#[test]
fn associated_capacity_checker_signature_primary_and_schema_equal() {
    const SOURCE: &str = "fn caller() { String.with_capacity(capacity = 1usize); }\n";
    let fixture = fixture(SOURCE, None);
    let report = analyze(&fixture).expect("typed Capacity final analysis");
    let (_, call) = report.calls().next().expect("one Capacity call fact");
    let selected = selected_candidate(call);
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let cancellation = AtomicBool::new(false);

    for argument in ["1usize"] {
        let byte_offset = SOURCE.find(argument).expect("authored argument") + 2;
        let outcome = query_signature(
            SignatureQuery::production(
                &fixture.registered,
                &fixture.root_document,
                module,
                &report,
                byte_offset,
                SignatureQueryControl::new(&cancellation, None),
            )
            .expect("exact final-sema signature query"),
        )
        .expect("native Capacity signature help");
        let SignatureQueryOutcome::Help(help) = outcome else {
            panic!("cursor inside the Capacity argument must produce help")
        };
        assert_eq!(help.active_signature().get(), 0);
        let active = help.active_parameter().expect("capacity parameter");
        assert_eq!(active.group().get(), 0);
        assert_eq!(active.parameter().get(), 0);
        let [signature] = help.signatures() else {
            panic!("one Capacity signature")
        };
        assert_eq!(signature.candidate(), selected.id());
        assert!(matches!(
            signature.origin(),
            crate::callable::SignatureOrigin::Language { .. }
        ));
        assert_eq!(
            signature.result().value_type(),
            selected.schema().value_type()
        );
        assert_eq!(
            signature.effects(),
            selected
                .schema()
                .effects()
                .fixed_row()
                .expect("Capacity has fixed effects")
        );
        assert_eq!(signature.poison(), CallPoison::Clean);
        assert_eq!(signature.groups().len(), selected.schema().groups().len());
        assert_eq!(
            selected.schema().argument_policy(),
            CallableArgumentPolicy::new(
                UnknownNamedArgumentPolicy::Reject,
                SpreadArgumentPolicy::Reject,
            )
        );
        let [group] = signature.groups() else {
            panic!("one Capacity group")
        };
        let [parameter] = group.parameters() else {
            panic!("one checked capacity parameter")
        };
        assert_eq!(
            parameter
                .name()
                .map(arcweft_lang_syntax::name::CallArgumentName::as_str),
            Some("capacity")
        );
        assert_eq!(parameter.declared_type(), Some(&TypeKind::USize));
        assert_eq!(
            parameter.passing(),
            CallableParameterPassing::PositionalOrNamed
        );
        assert_eq!(parameter.presence(), CallableParameterPresence::Required);
    }
}

#[test]
fn capacity_method_identity_rejects_unsupported_receiver_operation_and_arity_shapes() {
    let method = |name| CallableName::try_new(name).expect("capacity method name");
    let vec_i32 = TypeKind::Vec(Box::new(TypeKind::I32));

    for (receiver, name, arity) in [
        (TypeKind::String, "with_capacity", 0),
        (TypeKind::Bytes, "with_capacity", 2),
        (vec_i32.clone(), "reserve", 0),
        (vec_i32.clone(), "shrink_to", 2),
        (vec_i32.clone(), "pop", 1),
        (vec_i32.clone(), "push", 0),
        (TypeKind::String, "push", 1),
        (TypeKind::Bytes, "push", 1),
        (vec_i32.clone(), "collect", 0),
    ] {
        assert!(matches!(
            CapacityMethodId::try_new(receiver, method(name), arity),
            Err(crate::callable::CallableIdentityError::InvalidCapacityMethod)
        ));
    }

    assert!(CapacityMethodId::try_new(vec_i32.clone(), method("push"), 1).is_ok());
    assert!(CapacityMethodId::try_new(TypeKind::String, method("shrink"), 0).is_ok());
    assert!(CapacityMethodId::try_new(TypeKind::Bytes, method("reserve"), 1).is_ok());
    for receiver in [TypeKind::String, TypeKind::Bytes] {
        assert!(CapacityMethodId::resolve(&receiver, &method("push"), 1).is_none());
    }
}

#[test]
fn signature_query_observes_cancellation_before_surface_work() {
    const SOURCE: &str = "fn target(value: i64) {}\nfn caller() { target(1i64); }\n";
    let fixture = fixture(SOURCE, None);
    let report = analyze(&fixture).expect("accepted final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let cancellation = AtomicBool::new(true);
    let byte_offset = SOURCE.find("1i64").expect("argument source") + 1;
    let request = SignatureQuery::production(
        &fixture.registered,
        &fixture.root_document,
        module,
        &report,
        byte_offset,
        SignatureQueryControl::new(&cancellation, None),
    )
    .expect("exact accepted request tuple");

    assert_eq!(
        query_signature(request),
        Err(SignatureQueryError::Cancelled)
    );
}

#[test]
fn signature_query_observes_cancellation_during_surface_traversal() {
    const SOURCE: &str = "fn target(value: i64) {}\nfn caller() { target(1i64); }\n";
    let fixture = fixture(SOURCE, None);
    let report = analyze(&fixture).expect("accepted final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let cancellation = AtomicBool::new(false);
    let prior_surface_polls = Cell::new(2);
    let byte_offset = SOURCE.find("1i64").expect("argument source") + 1;
    let control = SignatureQueryControl::new(&cancellation, None)
        .with_cancellation_step_after(SignatureQueryStep::SurfaceTraversal, &prior_surface_polls);
    let request = SignatureQuery::production(
        &fixture.registered,
        &fixture.root_document,
        module,
        &report,
        byte_offset,
        control,
    )
    .expect("exact accepted request tuple");

    assert_eq!(
        query_signature(request),
        Err(SignatureQueryError::Cancelled)
    );
    assert!(cancellation.load(std::sync::atomic::Ordering::Acquire));
}

#[test]
fn signature_query_observes_deadline_at_each_bounded_control_boundary() {
    const SOURCE: &str = "fn target(value: i64) {}\nfn caller() { target(1i64); }\n";
    let fixture = fixture(SOURCE, None);
    let report = analyze(&fixture).expect("accepted final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let byte_offset = SOURCE.find("1i64").expect("argument source") + 1;

    let cancellation = AtomicBool::new(false);
    let admitted_checks = Cell::new(1);
    let request = SignatureQuery::production(
        &fixture.registered,
        &fixture.root_document,
        module,
        &report,
        byte_offset,
        SignatureQueryControl::new(&cancellation, None).with_remaining_steps(&admitted_checks),
    )
    .expect("exact accepted request tuple");
    assert_eq!(
        query_signature(request),
        Err(SignatureQueryError::DeadlineExceeded)
    );

    let cancellation = AtomicBool::new(false);
    let request = SignatureQuery::production(
        &fixture.registered,
        &fixture.root_document,
        module,
        &report,
        byte_offset,
        SignatureQueryControl::new(&cancellation, None)
            .with_deadline_step(SignatureQueryStep::SurfaceTraversal),
    )
    .expect("exact accepted request tuple");
    assert_eq!(
        query_signature(request),
        Err(SignatureQueryError::DeadlineExceeded)
    );
}

#[test]
fn character_nominal_show_checker_signature_primary_and_schema_equal() {
    const SOURCE: &str = concat!(
        "pub character akane {}\n",
        "fn caller() { show(@character.akane, look = .normal); }\n",
    );
    let fixture = character_nominal_fixture(SOURCE);
    let report = analyze(&fixture).expect("typed Character presentation analysis");
    let (_, call) = report
        .calls()
        .next()
        .expect("one Character presentation call");
    let selected = selected_candidate(call);
    let considered = selected_candidates(call);
    assert_eq!(considered.len(), 1);
    assert_eq!(
        selected.id(),
        &CallableCandidateId::Presentation(PresentationCallableId::Show)
    );
    let crate::callable::ResolvedCallableBaseInstantiation::Character { owner } =
        selected.instantiation()
    else {
        panic!("Character presentation specialization must precede candidate preparation")
    };
    assert_eq!(owner.character().as_str(), "character.akane");
    assert_eq!(
        selected.schema().groups()[0]
            .parameters()
            .iter()
            .map(|parameter| parameter.consumer().clone())
            .collect::<Vec<_>>(),
        [
            crate::callable::PresentationArgumentRole::Character,
            crate::callable::PresentationArgumentRole::Look,
            crate::callable::PresentationArgumentRole::TargetEntity,
            crate::callable::PresentationArgumentRole::Slot,
            crate::callable::PresentationArgumentRole::Scope,
        ]
        .map(crate::callable::CallableParameterConsumer::Presentation)
    );
    let expected_look =
        TypeKind::character_look(CharacterId::try_new("character.akane").expect("Character ID"));
    let look = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::StageLook(look) => Some(look),
            _ => None,
        })
        .expect("accepted manifest-joined Character look fact");
    assert_eq!(
        CheckedExpressionResolution::StageLook(look.clone()).semantic_tag(),
        0x0206
    );
    assert_eq!(
        look.character(),
        expected_look
            .character_nominal()
            .expect("Character nominal type")
            .character()
    );
    assert_eq!(
        look.character_nominal(),
        expected_look
            .semantic_identity_digest()
            .expect("stable fixture type")
    );
    assert_eq!(look.diagnostic_name().as_str(), "normal");
    assert_ne!(look.look().as_bytes(), &[0; 32]);
    assert!(report.expressions().all(|(_, expression)| !matches!(
        expression.resolution(),
        CheckedExpressionResolution::Variant(variant)
            if matches!(variant.owner().kind(), CheckedVariantOwnerKind::CharacterNominal { nominal, .. }
                if nominal.family() == crate::types::CharacterNominalFamily::Look)
    )));
    assert_character_signature_projection(&fixture, &report, SOURCE, selected, &expected_look);
}

#[test]
fn character_stage_look_rejects_names_absent_from_the_exact_registered_manifest() {
    const SOURCE: &str = concat!(
        "pub character akane {}\n",
        "fn caller() { show(@character.akane, look = .missing); }\n",
    );
    let fixture = character_nominal_fixture(SOURCE);
    let report = analyze(&fixture).expect("absent manifest look retains rejected source evidence");
    let calls = report.calls().collect::<Vec<_>>();
    let [(owner, call)] = calls.as_slice() else {
        panic!("one rejected Show call: {calls:?}");
    };
    assert!(matches!(call.outcome(), CallAnalysisOutcome::Rejected(_)));
    assert!(call.selected_application().is_none());
    let [diagnostic] = call.diagnostics() else {
        panic!("one source-backed missing-look rejection: {call:?}");
    };
    assert_eq!(
        diagnostic.code(),
        crate::callable::CallableDiagnosticCode::NoViableSignature
    );
    assert_eq!(
        diagnostic.severity(),
        crate::callable::CallableDiagnosticSeverity::Error
    );
    let span = diagnostic
        .span()
        .expect("missing-look rejection retains source");
    assert_eq!(
        &SOURCE[span.range().as_range()],
        "show(@character.akane, look = .missing)"
    );
    let project = fixture.project.analysis_view().unwrap();
    let module = project
        .module(&arcweft_lang_syntax::ast::module_path::CanonicalModulePath::crate_root())
        .unwrap();
    assert_eq!(
        Some(span),
        module.source_anchor(call.source_query()).unwrap().as_ref()
    );
    assert_eq!(
        report
            .expression(*owner)
            .expect("rejected Show expression")
            .result(),
        &super::CheckedExpressionResult::Unavailable
    );
    callable_values::assert_unselected_call_has_no_execution(&report, *owner);
    assert!(report.expressions().all(|(_, expression)| !matches!(
        expression.resolution(),
        CheckedExpressionResolution::StageLook(_)
    )));
}

#[test]
fn character_any_show_rejects_reserved_look_instead_of_open_named_supply() {
    let fixture = fixture(
        "fn supply(speaker: Ref<Character>) { show(speaker, look = 1i64); }\n",
        None,
    );
    let report = analyze(&fixture).expect("Character-Any call keeps rejected evidence");
    let (owner, call) = report.calls().next().expect("one Show call");
    assert!(matches!(call.outcome(), CallAnalysisOutcome::Rejected(_)));
    assert!(call.selected_application().is_none());
    let expression = report
        .expression(owner)
        .expect("diagnostic call expression");
    assert_eq!(
        expression.result(),
        &super::CheckedExpressionResult::Unavailable
    );
    assert!(expression.value_type().is_none());
    callable_values::assert_unselected_call_has_no_execution(&report, owner);
}

#[test]
fn character_any_show_rejects_reserved_look_clear() {
    const SOURCE: &str = "fn clear(speaker: Ref<Character>) { show(speaker, look = None); }\n";
    let fixture = fixture(SOURCE, None);
    let report = analyze(&fixture).expect("reserved look keeps rejected source evidence");
    let calls = report.calls().collect::<Vec<_>>();
    let [(owner, call)] = calls.as_slice() else {
        panic!("one rejected Show call: {calls:?}");
    };
    assert!(matches!(call.outcome(), CallAnalysisOutcome::Rejected(_)));
    assert!(call.selected_application().is_none());
    let [diagnostic] = call.diagnostics() else {
        panic!("one source-backed reserved-look rejection: {call:?}");
    };
    assert_eq!(
        diagnostic.code(),
        crate::callable::CallableDiagnosticCode::NoViableSignature
    );
    assert_eq!(
        diagnostic.severity(),
        crate::callable::CallableDiagnosticSeverity::Error
    );
    let span = diagnostic
        .span()
        .expect("reserved-look rejection retains source");
    assert_eq!(
        &SOURCE[span.range().as_range()],
        "show(speaker, look = None)"
    );
    let project = fixture.project.analysis_view().unwrap();
    let module = project
        .module(&arcweft_lang_syntax::ast::module_path::CanonicalModulePath::crate_root())
        .unwrap();
    assert_eq!(
        Some(span),
        module.source_anchor(call.source_query()).unwrap().as_ref()
    );
    assert_eq!(
        report
            .expression(*owner)
            .expect("rejected Show expression")
            .result(),
        &super::CheckedExpressionResult::Unavailable
    );
    callable_values::assert_unselected_call_has_no_execution(&report, *owner);
    assert!(report.expressions().all(|(_, expression)| !matches!(
        expression.resolution(),
        CheckedExpressionResolution::StageLook(_)
    )));
}

#[test]
fn character_dialogue_exact_target_supplies_the_manifest_look_type() {
    const SOURCE: &str = concat!(
        "pub character akane {}\n",
        "fn configure() { let dialogue = akane(look = .normal) }\n",
    );
    let fixture = character_nominal_fixture(SOURCE);
    let report = analyze(&fixture).expect("typed exact CharacterDialogue look");
    let expected_character = CharacterId::try_new("character.akane").expect("Character identity");
    let expected_look = TypeKind::character_look(expected_character.clone());
    let factory = report
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::CharacterDialogueFactory(factory) => Some(factory),
            _ => None,
        })
        .expect("checked CharacterDialogue factory");
    assert_eq!(
        factory.target().character(),
        &crate::types::CharacterDialogueCharacterType::Exact(expected_character)
    );
    let [field] = factory.patch().fields() else {
        panic!("one look patch field")
    };
    assert_eq!(field.coordinate(), &CharacterDialogueFieldCoordinate::Look);
    assert!(matches!(
        field.operation(),
        CheckedPatchOperation::Set { ty, .. } if ty == &expected_look
    ));
}

#[test]
fn external_character_entity_reference_retains_registered_owner_without_hir_item() {
    const SOURCE: &str = "fn caller() { show(@character.akane); }\n";
    let fixture = external_character_fixture(SOURCE);
    let report = analyze(&fixture).expect("registered external Character analysis");
    let (checked, item) = report
        .expressions()
        .find_map(|(_, checked)| {
            let CheckedExpressionResolution::Value(CheckedValueResolution::ProjectItem(item)) =
                checked.resolution()
            else {
                return None;
            };
            (item.character().is_some()).then_some((checked, item))
        })
        .expect("checked external Character item");
    let expected = CharacterId::try_new("character.akane").expect("Character ID");
    assert_eq!(
        checked.value_type(),
        Some(&TypeKind::entity_ref(EntityKind::Character))
    );
    assert_eq!(
        item.value_type(),
        checked
            .value_type()
            .expect("Character expression value")
            .semantic_identity_digest()
            .expect("stable fixture type")
    );
    assert!(item.has_valid_semantic_identity());
    assert_ne!(item.semantic_id().as_bytes(), &[0; 32]);
    assert_eq!(item.public_id().as_str(), expected.as_str());
    assert_eq!(item.character(), Some(expected));
    assert_eq!(item.retained_owner(), None);
    assert!(item.external_declaration().is_some());
    assert!(report.calls().next().is_some());
}

fn assert_character_signature_projection(
    fixture: &Fixture,
    report: &FinalSemanticAnalysis,
    source: &str,
    selected: &Arc<crate::callable::ResolvedCallable>,
    expected_look: &TypeKind,
) {
    let selected_group = selected
        .schema()
        .group(CallableGroupIndex::ZERO)
        .expect("Show parameter group");
    let selected_look = selected_group
        .parameters()
        .get(1)
        .expect("Show look parameter");
    assert_eq!(selected_look.declared_type(), Some(expected_look));
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let cancellation = AtomicBool::new(false);
    let byte_offset = source.find(".normal").expect("authored look") + 2;
    let outcome = query_signature(
        SignatureQuery::production(
            &fixture.registered,
            &fixture.root_document,
            module,
            report,
            byte_offset,
            SignatureQueryControl::new(&cancellation, None),
        )
        .expect("exact final-sema Character signature query"),
    )
    .expect("native Character signature help");
    let SignatureQueryOutcome::Help(help) = outcome else {
        panic!("cursor inside Character look argument must produce help")
    };
    assert_eq!(help.active_signature().get(), 0);
    let active = help
        .active_parameter()
        .expect("active Character look parameter");
    assert_eq!(active.group(), CallableGroupIndex::ZERO);
    assert_eq!(active.parameter().get(), 1);
    let [signature] = help.signatures() else {
        panic!("one Character presentation signature")
    };
    assert_eq!(signature.candidate(), selected.id());
    assert!(matches!(
        signature.origin(),
        crate::callable::SignatureOrigin::Language { .. }
    ));
    assert_eq!(
        signature.result().value_type(),
        selected.schema().value_type()
    );
    let [group] = signature.groups() else {
        panic!("one Character presentation group")
    };
    let signature_look = group
        .parameters()
        .get(1)
        .expect("projected Character look parameter");
    assert_eq!(signature_look.admission(), selected_look.admission());
    assert_eq!(signature_look.declared_type(), Some(expected_look));
}

#[test]
fn compact_numeric_spread_uses_typed_element_coordinates_without_expr_ids() {
    let fixture = fixture(
        r"
fn add(left: i64, right: i64) -> i64 { left + right }
fn caller() { add([1i64, 2i64]...); }
",
        None,
    );
    let report = analyze(&fixture).expect("compact numeric spread final analysis");
    let call = report
        .calls()
        .map(|(_, facts)| facts)
        .find(|facts| {
            selected_execution_arguments(facts)
                .iter()
                .any(|argument| argument.slots().len() == 2)
        })
        .expect("expanded two-slot call facts");
    let slots = selected_execution_arguments(call)[0].slots();

    assert_eq!(slots.len(), 2);
    for (ordinal, slot) in slots.iter().enumerate() {
        assert!(matches!(
            slot.source().raw(),
            CheckedCallArgumentSlotSource::CompactNumericElement {
                ordinal: actual,
                ..
            } if actual == u32::try_from(ordinal).unwrap()
        ));
        assert_eq!(slot.inferred(), &TypeKind::I64);
        assert_eq!(slot.expected(), Some(&TypeKind::I64));
    }
    assert_eq!(call.accounting().logical_argument_checks(), 1);
    assert_eq!(call.accounting().candidate_argument_probes(), 1);
    assert_eq!(call.accounting().retained_argument_fact_publications(), 1);
    assert_eq!(
        selected_execution_arguments(call)
            .iter()
            .flat_map(|argument| argument.slots())
            .count(),
        2
    );
    let physical = report
        .physical_candidate_argument_evaluations()
        .filter(|evaluation| evaluation.call_expression() == call.expression())
        .collect::<Vec<_>>();
    assert_eq!(physical.len(), 2);
    for (ordinal, evaluation) in physical.iter().enumerate() {
        assert_eq!(evaluation.argument().get(), 0);
        assert_eq!(evaluation.slot().get(), ordinal);
        assert_eq!(
            evaluation.kind(),
            PhysicalArgumentEvaluationKind::FixedLiteralSpread
        );
        assert_eq!(
            evaluation.expected(),
            &CandidateExpectedType::Exact(TypeKind::I64)
        );
        assert!(evaluation.observed_types().eq([&TypeKind::I64]));
        assert!(evaluation.completed_observed_types().eq([&TypeKind::I64]));
        assert!(matches!(
            evaluation.source(),
            CheckedCallArgumentSlotSource::CompactNumericElement {
                ordinal: actual,
                ..
            } if actual == u32::try_from(ordinal).unwrap()
        ));
    }
}

#[test]
fn multi_candidate_winner_publishes_its_original_observation() {
    let fixture = environment_overload_fixture("fn caller() { choose(1i64); }\n");
    let report = analyze(&fixture).expect("multi-candidate final analysis");
    let call = report
        .calls()
        .map(|(_, facts)| facts)
        .find(|facts| selected_execution_arguments(facts).len() == 1)
        .expect("overloaded call facts");
    let selected = selected_candidate(call);
    let considered = selected_candidates(call);
    assert_eq!(considered.len(), 2);
    assert_eq!(call.accounting().logical_argument_checks(), 1);
    assert_eq!(call.accounting().resolver_invocations(), 1);
    assert_eq!(call.accounting().candidate_argument_probes(), 2);
    assert_eq!(call.accounting().selected_replay_argument_visits(), 0);
    assert_eq!(call.accounting().retained_argument_fact_publications(), 1);
    assert_eq!(
        selected_execution_arguments(call)
            .iter()
            .flat_map(|argument| argument.slots())
            .count(),
        1
    );
    let physical = report
        .physical_candidate_argument_evaluations()
        .filter(|evaluation| evaluation.call_expression() == call.expression())
        .collect::<Vec<_>>();
    assert_eq!(physical.len(), 2);
    assert_eq!(physical[0].candidate(), selected.id());
    assert_eq!(
        physical[0].expected(),
        &CandidateExpectedType::Exact(TypeKind::I64)
    );
    assert_eq!(
        physical[1].expected(),
        &CandidateExpectedType::Exact(TypeKind::U64)
    );
    assert!(physical[0].completed_observed_types().eq([&TypeKind::I64]));
    assert!(physical[1].completed_observed_types().next().is_none());
}

fn assert_index_postfix_transaction(fixture: &Fixture) {
    let report = analyze(fixture).expect("postfix expression final analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (owner, postfix) = module
        .expressions()
        .find_map(|(owner, expression)| match expression.kind() {
            HirExprKind::PostfixBracket(postfix) => Some((owner, postfix)),
            _ => None,
        })
        .expect("postfix bracket expression");
    let HirPostfixBracketCandidates::Ambiguous { index, dialogue } = postfix.candidates() else {
        panic!("postfix fixture retains both typed candidates");
    };
    assert!(matches!(
        report.expression(owner).map(CheckedExpression::resolution),
        Some(CheckedExpressionResolution::PostfixBracket(
            PostfixBracketResolution::Index { candidate }
        )) if candidate == index
    ));
    assert_eq!(
        report
            .expression(owner)
            .and_then(CheckedExpression::execution_plan)
            .map(super::CheckedExpressionExecutionPlan::value),
        Some(super::CheckedRuntimeValueDisposition::Retain),
    );
    assert!(report.expression(*index).is_some());
    assert!(
        report.expression(*dialogue).is_none(),
        "the rejected dialogue candidate must not leak a semantic fact"
    );
    let edges = report
        .checked_child_edges(owner)
        .expect("selected postfix edge graph");
    assert!(edges.iter().any(|edge| {
        edge.child() == *index
            && matches!(
                edge.role(),
                CheckedExpressionChildRole::PostfixIndexCandidate
            )
    }));
    assert!(!edges.iter().any(|edge| {
        matches!(
            edge.role(),
            CheckedExpressionChildRole::PostfixDialogueCandidate
        )
    }));
}

#[test]
fn top_level_postfix_winner_applies_inside_expression_transaction() {
    let fixture = fixture(
        "fn caller(items: Seq<i64>, key: usize) { items[key]; }\n",
        None,
    );
    assert_index_postfix_transaction(&fixture);
}

#[test]
fn selected_postfix_child_missing_from_facts_fails_closed() {
    let fixture = fixture(
        "fn caller(items: Seq<i64>, key: usize) { items[key]; }\n",
        None,
    );
    let accepted = analyze(&fixture).expect("selected index analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let missing = module
        .expressions()
        .find_map(|(_, expression)| {
            let HirExprKind::Index(index) = expression.kind() else {
                return None;
            };
            Some(index.index())
        })
        .expect("selected index operand");
    let mut input = input_from_report(&accepted);
    input.expressions.retain(|(owner, _)| *owner != missing);
    assert!(matches!(
        FinalSemanticAnalysis::try_new(
            fixture.project.analysis_view().expect("executable HIR"),
            &fixture.symbols,
            Arc::clone(accepted.hir_topology()),
            accepted.checked_callables().clone(),
            input,
        ),
        Err(FinalSemanticAnalysisError::MissingFact {
            family: SemanticFactFamily::Expression,
        })
    ));
}

#[test]
fn singleton_call_postfix_argument_commits_with_selected_publication() {
    let fixture = fixture(
        concat!(
            "fn consume(value: i64) -> i64 { value }\n",
            "fn caller(items: Seq<i64>, key: usize) { consume(items[key]); }\n",
        ),
        None,
    );
    assert_index_postfix_transaction(&fixture);
}

#[test]
fn multi_candidate_call_postfix_argument_retains_selected_facts() {
    let fixture = typed_overload_fixture(
        "fn caller(items: Seq<i64>, key: usize) { choose(items[key]); }\n",
        "choose",
        vec![
            TestCallableOverload::strict([TypeKind::I64], TypeKind::I64),
            TestCallableOverload::strict([TypeKind::Bool], TypeKind::Bool),
        ],
    );
    assert_index_postfix_transaction(&fixture);
}

#[test]
fn call_adj_a_013_three_candidate_semantic_facts_remain_complete() {
    let fixture = candidate_boundary_fixture(3);
    let report = analyze(&fixture).expect("three-candidate final analysis");
    let call = report
        .calls()
        .map(|(_, facts)| facts)
        .find(|facts| selected_execution_arguments(facts).len() == 1)
        .expect("three-candidate call facts");
    let selected = selected_candidate(call);
    let considered = selected_candidates(call);

    assert_eq!(considered.len(), 3);
    assert_eq!(call.accounting().logical_argument_checks(), 1);
    assert_eq!(call.accounting().resolver_invocations(), 1);
    assert_eq!(call.accounting().candidate_argument_probes(), 3);
    assert_eq!(call.accounting().selected_replay_argument_visits(), 0);
    assert_eq!(call.accounting().retained_argument_fact_publications(), 1);
    let physical = report
        .physical_candidate_argument_evaluations()
        .filter(|evaluation| evaluation.call_expression() == call.expression())
        .collect::<Vec<_>>();
    assert_eq!(physical.len(), 3);
    for candidate in considered {
        let mut probes = physical
            .iter()
            .filter(|probe| probe.candidate() == candidate.id());
        let probe = probes
            .next()
            .expect("considered candidate's original probe");
        assert!(probes.next().is_none());
        if candidate.id() == selected.id() {
            assert!(probe.completed_observed_types().eq([&TypeKind::I64]));
        } else {
            assert!(probe.completed_observed_types().next().is_none());
        }
    }
}

#[test]
fn t_lim_12_007_candidate_boundary_probes_each_of_256_candidates_once() {
    let candidate_count = PRODUCTION_CALLABLE_LIMITS.max_candidates_per_call();
    assert_eq!(
        candidate_count, 256,
        "the test is coupled to the production ceiling"
    );
    let fixture = candidate_boundary_fixture(candidate_count);
    let report = analyze(&fixture).expect("the inclusive candidate boundary is admitted");
    let calls = report.calls().collect::<Vec<_>>();
    assert_eq!(
        calls.len(),
        1,
        "the boundary fixture publishes one Call fact"
    );
    let (owner, call) = calls[0];
    let selected = selected_candidate(call);
    let considered = selected_candidates(call);

    assert_eq!(considered.len(), candidate_count);
    assert_eq!(
        selected_application(call).result().value_type(),
        Some(&TypeKind::I64)
    );
    assert_eq!(call.accounting().logical_argument_checks(), 1);
    assert_eq!(call.accounting().resolver_invocations(), 1);
    assert_eq!(
        call.accounting().candidate_argument_probes(),
        u64::try_from(candidate_count).expect("candidate count")
    );
    assert_eq!(call.accounting().selected_replay_argument_visits(), 0);
    assert_eq!(call.accounting().retained_argument_fact_publications(), 1);
    assert_eq!(report.work().call_facts(), 1);
    assert_eq!(report.work().logical_argument_checks(), 1);
    assert_eq!(report.work().resolver_invocations(), 1);
    assert_eq!(
        report.work().candidate_argument_probes(),
        u64::try_from(candidate_count).expect("candidate count")
    );
    assert_eq!(report.work().selected_replay_argument_visits(), 0);
    assert_eq!(report.work().retained_argument_fact_publications(), 1);

    let physical = report
        .physical_candidate_argument_evaluations()
        .filter(|evaluation| evaluation.call_expression() == owner)
        .collect::<Vec<_>>();
    assert_eq!(physical.len(), candidate_count);
    let mut probe_counts = HashMap::with_capacity(candidate_count);
    for evaluation in physical {
        assert_eq!(evaluation.argument().get(), 0);
        assert_eq!(evaluation.slot().get(), 0);
        assert_eq!(evaluation.kind(), PhysicalArgumentEvaluationKind::Authored);
        *probe_counts
            .entry(evaluation.candidate().clone())
            .or_insert(0usize) += 1;
        if evaluation.candidate() == selected.id() {
            assert!(evaluation.completed_observed_types().eq([&TypeKind::I64]));
        } else {
            assert!(evaluation.completed_observed_types().next().is_none());
        }
    }
    assert_eq!(probe_counts.len(), candidate_count);
    for candidate in considered {
        assert_eq!(
            probe_counts.get(candidate.id()),
            Some(&1),
            "every considered candidate is physically probed exactly once"
        );
    }
}

#[test]
fn t_res_12_006_repeated_final_authority_preserves_facts_and_projection() {
    const SOURCE: &str = "fn caller() { choose(1i64); }\n";
    let fixture = typed_overload_fixture(
        SOURCE,
        "choose",
        vec![
            TestCallableOverload::strict([TypeKind::I64], TypeKind::I64),
            TestCallableOverload::strict([TypeKind::U64], TypeKind::U64),
        ],
    );
    let first = analyze(&fixture).expect("first final-authority analysis");
    let second = analyze(&fixture).expect("repeated final-authority analysis");
    let first_calls = first.calls().collect::<Vec<_>>();
    let second_calls = second.calls().collect::<Vec<_>>();
    assert_eq!(
        first_calls.len(),
        1,
        "first analysis publishes one Call fact"
    );
    assert_eq!(
        second_calls.len(),
        1,
        "second analysis publishes one Call fact"
    );
    let (first_owner, first_call) = first_calls[0];
    let (second_owner, second_call) = second_calls[0];

    assert_eq!(first_owner, second_owner);
    assert_eq!(first_call, second_call);
    assert_eq!(first_call.accounting(), second_call.accounting());
    assert_eq!(first.work(), second.work());
    assert_eq!(
        first
            .physical_candidate_argument_evaluations()
            .cloned()
            .collect::<Vec<_>>(),
        second
            .physical_candidate_argument_evaluations()
            .cloned()
            .collect::<Vec<_>>()
    );

    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let byte_offset = SOURCE.find("1i64").expect("argument source") + 2;
    let cancellation = AtomicBool::new(false);
    let first_projection = query_signature(
        SignatureQuery::production(
            &fixture.registered,
            &fixture.root_document,
            module,
            &first,
            byte_offset,
            SignatureQueryControl::new(&cancellation, None),
        )
        .expect("first final-authority signature request"),
    )
    .expect("first checker-owned signature projection");
    let second_projection = query_signature(
        SignatureQuery::production(
            &fixture.registered,
            &fixture.root_document,
            module,
            &second,
            byte_offset,
            SignatureQueryControl::new(&cancellation, None),
        )
        .expect("second final-authority signature request"),
    )
    .expect("second checker-owned signature projection");
    assert_eq!(first_projection, second_projection);
    assert!(matches!(first_projection, SignatureQueryOutcome::Help(_)));
}

#[test]
fn ambiguous_call_retains_complete_considered_set_beyond_the_tied_subset() {
    let fixture = typed_overload_fixture(
        "fn caller() { choose(1); }\n",
        "choose",
        vec![
            TestCallableOverload::strict([TypeKind::I64], TypeKind::I64),
            TestCallableOverload::strict([TypeKind::U64], TypeKind::U64),
            TestCallableOverload::strict([TypeKind::String], TypeKind::String),
        ],
    );
    let report = analyze(&fixture).expect("ambiguous call with one rejected candidate");
    let call = report
        .calls()
        .map(|(_, facts)| facts)
        .find(|facts| matches!(facts.outcome(), CallAnalysisOutcome::Ambiguous(_)))
        .expect("ambiguous call facts");
    let CallAnalysisOutcome::Ambiguous(evidence) = call.outcome() else {
        panic!("the two numeric candidates remain tied");
    };
    let candidates = evidence.candidates();
    let considered = evidence.considered();
    let expression = report
        .expression(call.expression())
        .expect("ambiguous expression");
    assert_eq!(
        expression.result(),
        &super::CheckedExpressionResult::Unavailable
    );
    assert!(expression.value_type().is_none());
    assert!(expression.type_selection().is_none());

    callable_values::assert_unselected_call_has_no_execution(&report, call.expression());
    assert_eq!(candidates.len(), 2);
    assert_eq!(considered.len(), 3);
    assert_eq!(call.accounting().logical_argument_checks(), 1);
    assert_eq!(call.accounting().resolver_invocations(), 1);
    assert_eq!(call.accounting().candidate_argument_probes(), 3);
    assert_eq!(call.accounting().selected_replay_argument_visits(), 0);
    assert_eq!(call.accounting().retained_argument_fact_publications(), 1);
}

#[test]
fn work_failure_is_terminal_without_recovery_replay() {
    let fixture = fixture(
        r"
fn combine(left: i64, right: i64) -> i64 { left + right }
fn caller() { combine(1i64, 2i64); }
",
        None,
    );
    let (failed, physical) = analyze_with_query_work(&fixture, 1);
    assert!(failed.is_err());
    assert!(physical.is_empty());
}

#[test]
fn enum_shorthand_and_partial_placeholder_are_candidate_contextual() {
    let signed_option = TypeKind::Option(Box::new(TypeKind::I64));
    let unsigned_option = TypeKind::Option(Box::new(TypeKind::U64));
    for (source, expected) in [
        (
            "fn caller() { choose(.None); }\n",
            vec![signed_option, unsigned_option],
        ),
        (
            "fn caller() { choose(_); }\n",
            vec![
                TypeKind::function([TypeKind::I64], TypeKind::I64),
                TypeKind::function([TypeKind::U64], TypeKind::U64),
            ],
        ),
    ] {
        let fixture = typed_overload_fixture(
            source,
            "choose",
            vec![
                TestCallableOverload::strict([expected[0].clone()], TypeKind::Unit),
                TestCallableOverload::strict([expected[1].clone()], TypeKind::Unit),
            ],
        );
        let report = analyze(&fixture).unwrap_or_else(|error| {
            panic!("candidate-contextual argument analysis for `{source}`: {error:?}")
        });
        let call = report
            .calls()
            .map(|(_, facts)| facts)
            .find(|facts| matches!(facts.outcome(), CallAnalysisOutcome::Ambiguous(_)))
            .expect("contextual call facts");
        assert!(matches!(
            call.outcome(),
            CallAnalysisOutcome::Ambiguous(evidence) if evidence.candidates().len() == 2
        ));
        let physical = report
            .physical_candidate_argument_evaluations()
            .filter(|evaluation| evaluation.call_expression() == call.expression())
            .collect::<Vec<_>>();
        assert_eq!(physical.len(), 2);
        assert_ne!(physical[0].candidate(), physical[1].candidate());
        for (evaluation, expected) in physical.iter().zip(&expected) {
            assert!(
                call.outcome()
                    .candidate_ids()
                    .any(|candidate| candidate == evaluation.candidate())
            );
            let CandidateExpectedType::Exact(actual) = evaluation.expected() else {
                panic!("contextual candidate owns an exact expected type");
            };
            let expected = expected
                .prepare_effects(
                    &crate::types::GenericScope::default(),
                    &mut crate::types::UnmeteredTypeProjection,
                )
                .expect("fixture has a closed lexical scope");
            use crate::effect_row::prepared::PreparedEffectRow;
            match (actual, &expected) {
                (
                    TypeKind::Function {
                        binder: actual_binder,
                        predicate: actual_predicate,
                        params: actual_params,
                        return_type: actual_return,
                        effects: actual_effects,
                    },
                    TypeKind::Function {
                        binder: expected_binder,
                        predicate: expected_predicate,
                        params: expected_params,
                        return_type: expected_return,
                        effects: PreparedEffectRow::Canonical(expected_effects),
                    },
                ) => {
                    assert_eq!(actual_binder, expected_binder);
                    assert_eq!(actual_predicate, expected_predicate);
                    assert_eq!(actual_params, expected_params);
                    assert_eq!(actual_return, expected_return);
                    assert!(
                        !expected_effects.is_known(),
                        "the fixture deliberately omits its input row"
                    );
                    assert!(
                        evaluation.expected_open_parameter(),
                        "the live contextual hint retains one bare open effect parameter"
                    );
                    if let PreparedEffectRow::Canonical(actual_effects) = actual_effects {
                        assert!(
                            actual_effects
                                .constant_effects()
                                .expect("admitted effect parameter")
                                .is_empty()
                        );
                        assert!(actual_effects.is_known() && !actual_effects.is_closed());
                    }
                }
                _ => assert_eq!(actual, &expected),
            }
            let CheckedCallArgumentSlotSource::Expression(owner) = evaluation.source() else {
                panic!("contextual shorthand/placeholder is expression-backed");
            };
            assert!(
                report.expression(owner).is_none(),
                "an unresolved tie does not publish a candidate's expression authority"
            );
            let mut observations = evaluation.observed_types();
            let observed = observations
                .next()
                .expect("the actual source type is retained for this candidate probe");
            assert!(observations.next().is_none());
            assert_eq!(evaluation.completed_observed_types().count(), 0);
            match (observed, actual) {
                (
                    TypeKind::Function {
                        binder: observed_binder,
                        predicate: observed_predicate,
                        params: observed_params,
                        return_type: observed_return,
                        effects: PreparedEffectRow::Canonical(observed_effects),
                    },
                    TypeKind::Function {
                        binder: expected_binder,
                        predicate: expected_predicate,
                        params: expected_params,
                        return_type: expected_return,
                        effects: expected_effects,
                    },
                ) => {
                    assert_eq!(observed_binder, expected_binder);
                    assert_eq!(observed_predicate, expected_predicate);
                    assert_eq!(observed_params, expected_params);
                    assert_eq!(observed_return, expected_return);
                    assert!(observed_effects.is_closed());
                    assert!(
                        observed_effects
                            .constant_effects()
                            .expect("known effect row")
                            .is_empty()
                    );
                    assert_ne!(
                        &PreparedEffectRow::Canonical(observed_effects.clone()),
                        expected_effects
                    );
                }
                (TypeKind::Function { .. }, TypeKind::Function { .. }) => {
                    panic!("the contextual fixture must retain its inline observed effect row");
                }
                _ => assert_eq!(observed, actual),
            }
        }
        callable_values::assert_unselected_call_has_no_execution(&report, call.expression());
    }
}

#[test]
fn closed_environment_enum_forms_share_one_ordered_owner_and_ordinal() {
    let fixture = typed_overload_fixture(
        r"
fn qualified() -> DataFormat { DataFormat::Json }
fn shorthand() { choose(.Json); }
fn patterned(value: DataFormat) -> bool {
    if let DataFormat.Json = value { true } else { false }
}
",
        "choose",
        vec![TestCallableOverload::strict(
            [TypeKind::DataFormat],
            TypeKind::Unit,
        )],
    );
    let report = analyze(&fixture).expect("closed environment enum analysis");
    let expression_variants = report
        .expressions()
        .filter_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Variant(variant) => Some(variant),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(expression_variants.len(), 2);
    let pattern_variant = report
        .patterns()
        .find_map(|(_, pattern)| match pattern.resolution() {
            CheckedPatternResolution::Variant(variant) => Some(variant),
            _ => None,
        })
        .expect("qualified DataFormat pattern fact");

    for variant in expression_variants
        .iter()
        .copied()
        .chain(std::iter::once(pattern_variant))
    {
        assert_eq!(variant.ordinal(), 0);
        assert_eq!(variant.selected().diagnostic_name(), Some("Json"));
        assert_eq!(variant.owner(), expression_variants[0].owner());
    }
    let CheckedVariantOwnerKind::BuiltinClosed { nominal, .. } =
        expression_variants[0].owner().kind()
    else {
        panic!("DataFormat must use the generic closed environment owner")
    };
    let cases = expression_variants[0].owner().cases();
    assert_eq!(nominal.as_str(), "DataFormat");
    assert_eq!(
        cases
            .iter()
            .map(|case| case.diagnostic_name().expect("builtin diagnostic name"))
            .collect::<Vec<_>>(),
        arcweft_data::DataFormat::ALL
            .map(arcweft_data::DataFormat::variant_name)
            .into_iter()
            .collect::<Vec<_>>()
    );
    assert!(cases.iter().all(|case| case.payload().is_unit()));
}

#[test]
fn unconstrained_numeric_and_partial_placeholder_types_are_final_facts() {
    let fixture = fixture(
        r"
fn root() {
    let scalar = 42;
    let values = [1, 2];
    let matcher = _ > 80i64;
    let zero = || 1;
}
",
        None,
    );
    let (_, lowered) = fixture
        .project
        .view()
        .modules()
        .next()
        .expect("lowered root module");
    assert_eq!(
        lowered.status(),
        arcweft_lang_hir::module::HirModuleStatus::Clean,
        "numeric/placeholder fixture must lower cleanly: {:?}",
        lowered.diagnostics()
    );
    let report = analyze(&fixture).expect("final numeric and placeholder analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .next()
        .expect("root module")
        .1;
    let initializers = module
        .statements()
        .filter_map(|(_, statement)| match statement.kind() {
            HirStmtKind::Let { initializer, .. } => Some(*initializer),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(initializers.len(), 4);

    let scalar = report
        .expression(initializers[0])
        .expect("scalar initializer fact");
    assert_eq!(scalar.value_type(), Some(&TypeKind::I32));
    assert_eq!(
        scalar.type_selection(),
        Some(CheckedTypeSelection::DefaultNumericFallback)
    );

    let values = report
        .expression(initializers[1])
        .expect("numeric sequence initializer fact");
    assert_eq!(
        values.value_type(),
        Some(&TypeKind::Vec(Box::new(TypeKind::I32)))
    );
    assert_eq!(
        values.type_selection(),
        Some(CheckedTypeSelection::DefaultNumericFallback)
    );

    assert_eq!(
        report
            .expression(initializers[2])
            .expect("partial placeholder initializer fact")
            .value_type(),
        Some(&TypeKind::function_with_effects(
            [TypeKind::I64],
            TypeKind::Bool,
            EffectRow::closed(EffectSet::new()),
        ))
    );
    assert_eq!(
        report
            .expression(initializers[3])
            .expect("zero-argument closure initializer fact")
            .value_type(),
        Some(&TypeKind::function_with_effects(
            [],
            TypeKind::I32,
            EffectRow::closed(EffectSet::new())
        ))
    );
}

#[test]
fn flow_closure_initializer_retains_final_type_and_numeric_fallback_authority() {
    let fixture = fixture(
        r"
flow @flow.closure_numeric_fallback closure_numeric_fallback {
    let fallback = || 1
}
",
        None,
    );
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .next()
        .expect("root module")
        .1;
    let (pattern, initializer) = module
        .statements()
        .find_map(|(_, statement)| match statement.kind() {
            HirStmtKind::Let {
                pattern,
                initializer,
                ..
            } => Some((*pattern, *initializer)),
            _ => None,
        })
        .expect("Flow closure let statement");
    for query in [
        HirSourceQuery::Pattern {
            owner: pattern,
            role: HirPatternSourceRole::Whole,
        },
        HirSourceQuery::Expr {
            owner: initializer,
            role: HirExprSourceRole::Whole,
        },
    ] {
        assert!(matches!(
            module
                .source_site(module.provenance().source_identity(), query)
                .expect("source lookup")
                .presence(),
            HirSourcePresence::Present(HirSourceSite::Span(_))
        ));
    }
    let closure_body = match module
        .resolve_expr(initializer)
        .expect("closure initializer")
        .kind()
    {
        HirExprKind::Closure(closure) => closure.body(),
        other => panic!("expected closure initializer, got {other:?}"),
    };

    let report = analyze(&fixture).expect("final Flow closure analysis");
    assert_eq!(
        report
            .expression(initializer)
            .expect("closure initializer fact")
            .value_type(),
        Some(&TypeKind::function_with_effects(
            [],
            TypeKind::I32,
            EffectRow::closed(EffectSet::new()),
        ))
    );
    let body = report
        .expression(closure_body)
        .expect("closure body numeric fact");
    assert!(
        matches!(body.resolution(), CheckedExpressionResolution::Literal(_)),
        "runtime Flow closure bodies retain the checked literal carrier: {:?}",
        body.resolution()
    );
    assert_eq!(body.value_type(), Some(&TypeKind::I32));
    assert_eq!(
        body.type_selection(),
        Some(CheckedTypeSelection::DefaultNumericFallback)
    );
    assert!(report.diagnostics().iter().any(|diagnostic| {
        diagnostic
            .code()
            .is_some_and(|code| code.as_str() == "sema.numeric.fallback_in_inferred_closure")
    }));
}

#[test]
fn annotated_flow_let_pattern_has_a_final_type_fact() {
    let fixture = fixture(
        r"
flow @flow.numeric_inlays numeric_inlays {
    let count = 42
    let ratio = 1_2.5_0
    let negative = -1
    let total = 1 + 2
    let values = [1, 2]
    let explicit: u64 = 42
}
",
        None,
    );
    let report = analyze(&fixture).expect("final numeric Flow analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .next()
        .expect("root module")
        .1;
    for (owner, _) in module.patterns() {
        assert!(
            report.pattern(owner).is_some(),
            "final pattern fact missing for {owner:?}"
        );
    }
    let typed = module
        .patterns()
        .find_map(|(owner, pattern)| {
            matches!(pattern.kind(), HirPatternKind::TypedBinding { .. }).then_some(owner)
        })
        .expect("one typed-binding pattern");
    let checked = report.pattern(typed).expect("typed-binding fact");
    let CheckedPatternResolution::TypedBinding(binding) = checked.resolution() else {
        panic!("typed binding must not collapse into Structural")
    };
    assert_eq!(binding.annotation(), &TypeKind::U64);
    assert_eq!(
        binding.annotation_digest(),
        TypeKind::U64
            .semantic_identity_digest()
            .expect("stable fixture type")
    );
}

#[test]
fn annotated_function_local_tail_uses_the_pattern_owned_type() {
    let fixture = fixture(
        r"
fn smoke() -> Result<Unit, AgentError>
effects {}
{
    let result: Result<Unit, AgentError> = Ok(())
    result
}
",
        None,
    );
    let report = analyze(&fixture).expect("typed local function-tail analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .next()
        .expect("root module")
        .1;
    let tail = module
        .items()
        .find_map(|(_, item)| match item.kind() {
            HirItemKind::Function(function) => match function.body() {
                HirFunctionBody::Block { tail, .. } => Some(*tail),
                HirFunctionBody::Error(_) => None,
            },
            _ => None,
        })
        .expect("function tail");
    assert_eq!(
        report
            .expression(tail)
            .expect("function tail fact")
            .value_type(),
        Some(&TypeKind::Result {
            ok: Box::new(TypeKind::Unit),
            error: Box::new(crate::env::nominal::standard_agent_error_type()),
        })
    );
}

#[test]
fn ordinary_function_effect_contract_preserves_omitted_empty_and_nonempty_states() {
    let fixture = fixture(
        concat!(
            "fn inferred() {}\n",
            "fn empty() effects {} {}\n",
            "fn bounded() effects { fs.read, debug.record } {}\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("three-state function effect analysis");

    let inferred = checked_function_facts(&report, &fixture, "inferred");
    assert_eq!(
        inferred.effect_contract_origin(),
        Some(EffectContractOrigin::BodyInference)
    );
    assert!(
        inferred
            .exposed_row()
            .closed_value()
            .as_ref()
            .expect("closed effect row")
            .is_empty()
    );

    let empty = checked_function_facts(&report, &fixture, "empty");
    assert_eq!(
        empty.effect_contract_origin(),
        Some(EffectContractOrigin::Authored)
    );
    assert!(
        empty
            .exposed_row()
            .closed_value()
            .as_ref()
            .expect("closed effect row")
            .is_empty()
    );

    let bounded = checked_function_facts(&report, &fixture, "bounded");
    assert_eq!(
        bounded.effect_contract_origin(),
        Some(EffectContractOrigin::Authored)
    );
    assert_eq!(
        bounded
            .exposed_row()
            .closed_value()
            .as_ref()
            .expect("closed effect row")
            .to_labels(),
        ["debug.record", "fs.read"]
    );

    assert_eq!(
        inferred.ordinary_function_emission(),
        Some(CheckedOrdinaryFunctionEmission::ExpressionFunctionSite)
    );
    assert_eq!(
        bounded.ordinary_function_emission(),
        Some(CheckedOrdinaryFunctionEmission::ExecutableFunctionSite)
    );

    let bounded_owner = function_owner(&fixture, "bounded");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .find_map(|(_, module)| (module.module_id() == bounded_owner.module()).then_some(module))
        .expect("bounded function module");
    let item = module
        .resolve_item(bounded_owner)
        .expect("bounded function item");
    let HirItemKind::Function(function) = item.kind() else {
        panic!("bounded owner must remain an ordinary function")
    };
    let [clause] = function.effect_clauses() else {
        panic!("bounded function must own one effect clause")
    };
    for (&owner, expected) in clause.operands().iter().zip(["fs.read", "debug.record"]) {
        assert!(matches!(
            report
                .expression(owner)
                .expect("effect operand fact")
                .resolution(),
            CheckedExpressionResolution::Effect(effect) if effect.as_str() == expected
        ));
    }
}

#[test]
fn pure_project_call_requires_executable_function_control() {
    let fixture = fixture(
        r"
fn helper(value: i64) -> i64 { value }
fn outer(value: i64) -> i64 { helper(value) }
",
        None,
    );
    let report = analyze(&fixture).expect("pure project-call control analysis");
    let helper = checked_function_facts(&report, &fixture, "helper");
    let outer = checked_function_facts(&report, &fixture, "outer");

    assert_eq!(
        helper.control(),
        CheckedExecutableControlRole::ExpressionCompatible
    );
    assert_eq!(
        helper.ordinary_function_emission(),
        Some(CheckedOrdinaryFunctionEmission::ExpressionFunctionSite)
    );
    assert_eq!(outer.suspension(), CheckedSuspensionRole::NonSuspending);
    assert!(
        outer
            .exposed_row()
            .closed_value()
            .as_ref()
            .expect("closed effect row")
            .is_empty()
    );
    assert_eq!(outer.control(), CheckedExecutableControlRole::FlowRequired);
    assert_eq!(
        outer.ordinary_function_emission(),
        Some(CheckedOrdinaryFunctionEmission::ExecutableFunctionSite),
        "ProjectCall is a Flow control transfer even when its target is pure and non-suspending"
    );
}

#[test]
fn source_independent_root_inventory_reaches_for_synthetic_chain() {
    let fixture = fixture(
        r"
flow root {
    let values: Vec<i64> = [1i64, 2i64]
    for value in values {
        let copy = value
    }
}
",
        None,
    );
    let report = analyze(&fixture).expect("final source-independent synthetic analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .next()
        .expect("root module")
        .1;
    let synthetic = module
        .expressions()
        .filter_map(|(owner, expression)| {
            matches!(expression.kind(), HirExprKind::ForSynthetic(_)).then_some(owner)
        })
        .collect::<Vec<_>>();
    assert_eq!(synthetic.len(), 2);
    let types = synthetic
        .iter()
        .map(|owner| {
            report
                .expression(*owner)
                .expect("synthetic fact")
                .value_type()
                .expect("synthetic value")
                .clone()
        })
        .collect::<Vec<_>>();
    assert!(types.iter().any(|ty| ty == &TypeKind::I64), "{types:?}");
    assert!(
        types.iter().any(|ty| matches!(
            ty,
            TypeKind::IteratorState { item, .. } if item.as_ref() == &TypeKind::I64
        )),
        "{types:?}"
    );
}

#[test]
fn dialogue_content_application_resolves_exact_character_item() {
    let fixture = fixture(
        r"
pub character alice {}

flow @flow.root root {
    alice[Hello[p]]
}
",
        None,
    );
    let report = analyze(&fixture).unwrap_or_else(|error| {
        let module = fixture
            .project
            .analysis_view()
            .expect("executable HIR")
            .modules()
            .next()
            .expect("root module")
            .1;
        let expressions = module
            .expressions()
            .map(|(owner, expression)| (owner, expression.kind().clone()))
            .collect::<Vec<_>>();
        panic!("final dialogue application analysis: {error:?}; expressions={expressions:#?}")
    });
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .next()
        .expect("root module")
        .1;
    let (application, target) = report
        .expressions()
        .find_map(|(owner, checked)| {
            if !matches!(
                checked.resolution(),
                CheckedExpressionResolution::DialogueApplication { .. }
            ) {
                return None;
            }
            let expression = module.resolve_expr(owner).ok()?;
            let HirExprKind::AttachedContentApplication(application) = expression.kind() else {
                return None;
            };
            let arcweft_lang_hir::dialogue_application::HirAttachedContentApplicationFamily::DialogueLine {
                target,
                plan: _,
                coordinates: _,
            } = application.family()
            else {
                return None;
            };
            Some((owner, *target))
        })
        .expect("dialogue application expression");
    let checked = report
        .expression(application)
        .expect("dialogue application fact");
    assert_eq!(
        checked.value_type(),
        Some(&TypeKind::DialogueLine(Box::new(TypeKind::Unit)))
    );
    assert_dialogue_application_result_authority(
        &report,
        application,
        &TypeKind::DialogueLine(Box::new(TypeKind::Unit)),
    );
    let (postfix_owner, rejected_index) = module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::PostfixBracket(postfix) = expression.kind() else {
                return None;
            };
            let HirPostfixBracketCandidates::Ambiguous { index, dialogue } = postfix.candidates()
            else {
                return None;
            };
            (*dialogue == application).then_some((owner, *index))
        })
        .expect("outer Dialogue postfix selection");
    let edges = report
        .checked_child_edges(postfix_owner)
        .expect("selected Dialogue postfix edges");
    assert!(edges.iter().any(|edge| {
        edge.child() == application
            && matches!(
                edge.role(),
                CheckedExpressionChildRole::PostfixDialogueCandidate
            )
    }));
    assert!(!edges.iter().any(|edge| {
        matches!(
            edge.role(),
            CheckedExpressionChildRole::PostfixIndexCandidate
        )
    }));
    assert!(report.expression(rejected_index).is_none());
    let dormant_content_target = module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::Path(path) = expression.kind() else {
                return None;
            };
            (path.as_resolved().and_then(|path| path.lexical_name()) == Some("Hello"))
                .then_some(owner)
        })
        .expect("dormant index-alternative content target");
    assert!(report.expression(dormant_content_target).is_none());
    let CheckedExpressionResolution::DialogueApplication {
        target: dialogue_target,
        rich_text,
        ..
    } = checked.resolution()
    else {
        panic!("dialogue application must retain exact Character owner")
    };
    assert!(rich_text.is_valid());
    let CheckedCharacterDialogueTarget::Character {
        item: Some(character),
        ..
    } = dialogue_target
    else {
        panic!("direct Character application must retain its checked item")
    };
    assert!(matches!(
        report
            .expression(target)
            .expect("dialogue target fact")
            .resolution(),
        CheckedExpressionResolution::Value(CheckedValueResolution::ProjectItem(item))
            if item.retained_owner() == character.retained_owner()
    ));
}

#[test]
fn dialogue_line_reference_uses_selected_project_inventory() {
    let fixture = fixture(
        r"
pub character alice {}

fn opening() {
    alice[前#strong()[強調]後];
}

fn reference() {
    let selected: Ref<DialogueLine> = @say.fn.final-analysis-tests.function.opening.001
}
",
        None,
    );
    let analysis = analyze(&fixture)
        .unwrap_or_else(|error| panic!("typed dialogue-line reference analysis: {error:?}"));
    let (expression, target) = analysis
        .expressions()
        .find_map(|(owner, checked)| {
            let CheckedExpressionResolution::DialogueLineReference(target) = checked.resolution()
            else {
                return None;
            };
            Some((owner, target))
        })
        .expect("accepted dialogue-line reference fact");
    assert_eq!(
        target.as_str(),
        "say.fn.final-analysis-tests.function.opening.001"
    );

    let index = ProjectSemanticIndex::try_from_final_project(
        ProgramHash::new("dialogue-line-reference"),
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        &analysis,
    )
    .expect("dialogue-line project index");
    let [reference] = index.dialogue_line_references() else {
        panic!("one accepted dialogue-line reference")
    };
    assert_eq!(reference.target(), target);
    assert_eq!(reference.expression(), expression);
    assert_eq!(reference.module().package(), fixture.project.package());
    let reference_start = fixture
        .root_document
        .text()
        .rfind("@say.fn.final-analysis-tests.function.opening.001")
        .expect("reference source spelling");
    assert_eq!(
        reference.source().range(),
        SourceRange::new(
            reference_start,
            reference_start + "@say.fn.final-analysis-tests.function.opening.001".len()
        )
    );
}

#[test]
fn dialogue_line_reference_rejects_target_outside_selected_inventory() {
    let fixture = fixture(
        r"
fn reference() {
    let selected: Ref<DialogueLine> = @say.missing
}
",
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(FinalSemanticAnalysisError::WrongPayloadFamily)
    ));
}

#[test]
fn dialogue_configuration_coordinates_are_typed_semantic_metadata() {
    let fixture = fixture(
        r"
pub character alice {}

fn opening() {
    alice(
        id = @say.story.greeting,
        text_key = @text.story.greeting,
    )[前#strong()[強調]後];
}
",
        None,
    );
    let analysis = analyze(&fixture).expect("typed dialogue configuration analysis");
    let resolutions = analysis
        .expressions()
        .map(|(_, checked)| checked.resolution())
        .collect::<Vec<_>>();
    assert!(resolutions.iter().any(|resolution| matches!(
        resolution,
        CheckedExpressionResolution::CharacterDialogueFactory(_)
    )));
    assert!(resolutions.iter().any(|resolution| matches!(
        resolution,
        CheckedExpressionResolution::DialogueLineCoordinate(id)
            if id.as_str() == "say.story.greeting"
    )));
    assert!(resolutions.iter().any(|resolution| matches!(
        resolution,
        CheckedExpressionResolution::DialogueTextKeyCoordinate(key)
            if key.as_str() == "text.story.greeting"
    )));
}

#[test]
fn character_dialogue_inline_failure_fallback_uses_canonical_policy_type() {
    let fixture = fixture(
        r#"
pub character alice {}

flow @flow.root root {
    alice(id=@say.story.greeting, inline_error=InlineFailure.fallback("?"))[Hello。[p]]
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("typed inline-failure policy is accepted by dialogue");
    let (_, factory) = report
        .expressions()
        .find_map(|(owner, expression)| match expression.resolution() {
            CheckedExpressionResolution::CharacterDialogueFactory(factory) => {
                Some((owner, factory))
            }
            _ => None,
        })
        .expect("dialogue factory keeps the policy patch");
    assert!(factory.patch().fields().iter().any(|field| {
        field.coordinate() == &CharacterDialogueFieldCoordinate::InlineFailure
            && matches!(
                field.operation(),
                CheckedPatchOperation::Set {
                    ty: TypeKind::Named(name),
                    ..
                } if name == "InlineFailure"
            )
    }));
}

#[test]
fn character_dialogue_patch_retains_typed_fields_in_source_order() {
    let fixture = fixture(
        r#"
pub character alice {}

flow @flow.root root {
    alice(source_locale = "ja-JP", inline_error = None)[Hello[p]]
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("typed CharacterDialogue patch analysis");
    let (factory_owner, factory) = report
        .expressions()
        .find_map(|(owner, expression)| match expression.resolution() {
            CheckedExpressionResolution::CharacterDialogueFactory(factory) => {
                Some((owner, factory))
            }
            _ => None,
        })
        .expect("Character factory fact");
    let call = report
        .call(factory_owner)
        .expect("Character factory is retained as one shared-resolver call fact");
    assert!(matches!(
        report.execution_projection().expression(factory_owner).unwrap(),
        super::CheckedExpressionExecution::Call {
            callee: super::CheckedCallExecutionCallee::RuntimeValue { expression },
            ..
        } if expression == factory.target().expression()
    ));
    let selected = selected_candidate(call);
    assert_eq!(
        selected.id(),
        &CallableCandidateId::Dialogue(DialogueCallableId::CharacterFactory)
    );
    assert_eq!(
        selected.schema().validator(),
        &CallableValidator::Dialogue(DialogueCallableId::CharacterFactory)
    );
    assert_eq!(call.accounting().resolver_invocations(), 1);
    let [locale, inline_failure] = factory.patch().fields() else {
        panic!("factory patch must retain two fields")
    };
    assert_eq!(
        locale.coordinate(),
        &CharacterDialogueFieldCoordinate::SourceLocale
    );
    assert!(matches!(
        locale.operation(),
        CheckedPatchOperation::Set {
            ty: TypeKind::String,
            ..
        }
    ));
    assert_eq!(
        inline_failure.coordinate(),
        &CharacterDialogueFieldCoordinate::InlineFailure
    );
    assert_eq!(inline_failure.operation(), &CheckedPatchOperation::Clear);
    let (application_owner, application_patch) = report
        .expressions()
        .find_map(|(owner, expression)| match expression.resolution() {
            CheckedExpressionResolution::DialogueApplication {
                application_patch: Some(patch),
                ..
            } => Some((owner, patch)),
            _ => None,
        })
        .expect("immediate application patch");
    assert_eq!(application_patch, factory.patch());
    let application_call = report
        .call(application_owner)
        .expect("content application retains the shared resolver selection");
    let selected = selected_candidate(application_call);
    let considered = selected_candidates(application_call);
    assert_eq!(considered.len(), 1);
    assert_eq!(
        selected.id(),
        &CallableCandidateId::Dialogue(DialogueCallableId::ContentApplication)
    );
    assert_eq!(
        selected.schema().validator(),
        &CallableValidator::Dialogue(DialogueCallableId::ContentApplication)
    );
    assert!(selected_execution_arguments(application_call).is_empty());
    assert_eq!(application_call.accounting().resolver_invocations(), 1);
}

#[test]
fn character_dialogue_application_only_coordinates_are_rejected_in_reusable_calls() {
    let fixture = fixture(
        r#"
pub character alice {}

fn configure() {
    let configured = alice(id = "not-an-application-coordinate")
}
"#,
        None,
    );
    let error = analyze(&fixture).expect_err("id is an application-only coordinate");
    let FinalSemanticAnalysisError::CharacterDialogueApplicationOnlyField { field, field_span } =
        &error
    else {
        panic!("unexpected application-only result: {error:?}")
    };
    assert_eq!(field, "id");
    assert_eq!(error.diagnostic_code(), "AW-CD-007");
    assert_eq!(
        &fixture.root_document.text()[field_span.range().start()..field_span.range().end()],
        "id"
    );
    assert_eq!(
        error
            .source_diagnostic()
            .expect("typed application-only diagnostic")
            .labels()
            .len(),
        1
    );
}

#[test]
fn character_dialogue_inline_failure_aliases_share_one_semantic_coordinate() {
    let fixture = fixture(
        r"
pub character alice {}

flow @flow.root root {
    alice(inline_error = None, inline_fallback = None)[Hello[p]]
}
",
        None,
    );
    let result = analyze(&fixture);
    let error = result.expect_err("inline-failure aliases share one coordinate");
    let FinalSemanticAnalysisError::DuplicateCharacterDialogueField {
        first_span,
        duplicate_span,
        ..
    } = &error
    else {
        panic!("unexpected alias-conflict result: {error:?}")
    };
    assert_eq!(error.diagnostic_code(), "AW-CD-005");
    assert_eq!(
        &fixture.root_document.text()[first_span.range().start()..first_span.range().end()],
        "inline_error"
    );
    assert_eq!(
        &fixture.root_document.text()[duplicate_span.range().start()..duplicate_span.range().end()],
        "inline_fallback"
    );
    assert_eq!(
        error
            .source_diagnostic()
            .expect("typed duplicate-coordinate diagnostic")
            .labels()
            .len(),
        2
    );
}

#[test]
fn character_dialogue_unknown_custom_field_has_typed_diagnostic() {
    let fixture = fixture(
        r#"
pub character alice {}

fn configure() {
    let configured = alice(mood = "quiet")
}
"#,
        None,
    );
    let error = analyze(&fixture).expect_err("unknown custom field must fail closed");
    let FinalSemanticAnalysisError::UnknownCharacterDialogueField {
        name,
        field_span,
        scope,
    } = &error
    else {
        panic!("unexpected unknown-field result: {error:?}")
    };
    assert_eq!(name, "mood");
    assert_eq!(scope, &CanonicalModulePath::crate_root());
    assert_eq!(error.diagnostic_code(), "AW-CD-014");
    assert_eq!(
        &fixture.root_document.text()[field_span.range().start()..field_span.range().end()],
        "mood"
    );
    assert_eq!(
        error
            .source_diagnostic()
            .expect("typed unknown-field diagnostic")
            .labels()
            .len(),
        1
    );
}

#[test]
fn character_dialogue_custom_field_resolves_through_accepted_world_registry() {
    let (fixture, field) = custom_dialogue_field_fixture(
        r#"
pub character alice {}

flow @flow.root root {
    alice(mood = "quiet")[Hello[p]]
}
"#,
        true,
    );
    let report = analyze(&fixture).expect("typed custom CharacterDialogue field");
    let (factory_owner, custom) = report
        .expressions()
        .find_map(|(owner, expression)| match expression.resolution() {
            CheckedExpressionResolution::CharacterDialogueFactory(factory) => {
                factory.patch().fields().first().map(|field| (owner, field))
            }
            _ => None,
        })
        .expect("custom patch field");
    assert_eq!(
        custom.coordinate(),
        &CharacterDialogueFieldCoordinate::Custom(field)
    );
    let CheckedPatchOperation::Set {
        value: custom_value,
        ty: TypeKind::String,
    } = custom.operation()
    else {
        panic!("custom field must retain one typed Set source")
    };
    let selected = selected_candidate(report.call(factory_owner).expect("custom field call fact"));
    let mood = selected.schema().groups()[0]
        .parameters()
        .iter()
        .find(|parameter| parameter.name().is_some_and(|name| name.as_str() == "mood"))
        .expect("accepted custom binding is part of the shared signature schema");
    assert_eq!(mood.declared_type(), Some(&TypeKind::String));
    let physical = report
        .physical_candidate_argument_evaluations()
        .filter(|row| {
            row.call_expression() == factory_owner
                && row.source() == CheckedCallArgumentSlotSource::Expression(*custom_value)
        })
        .collect::<Vec<_>>();
    assert!(
        !physical.is_empty(),
        "custom source must have a physical candidate observation"
    );
    assert!(
        physical
            .iter()
            .all(|row| row.kind() == PhysicalArgumentEvaluationKind::Authored)
    );
    for (index, row) in physical.iter().enumerate() {
        assert!(
            physical[..index]
                .iter()
                .all(|previous| !previous.same_candidate_slot(row))
        );
    }
    assert_eq!(
        report
            .call(factory_owner)
            .expect("custom field call fact")
            .accounting()
            .retained_argument_fact_publications(),
        1
    );
    assert_eq!(
        report
            .expressions()
            .filter(|(owner, _)| owner == custom_value)
            .count(),
        1
    );
}

fn custom_dialogue_field_fixture(
    source: &str,
    clearable: bool,
) -> (Fixture, CharacterDialogueCustomFieldId) {
    let document = source_document(
        "arcweft-test://sema/final/dialogue-custom-field",
        "dialogue-custom-field.environment",
        "mood",
    );
    let declaration = document
        .span(SourceRange::new(0, document.text().len()))
        .expect("custom field declaration span");
    let owner = EnvironmentCallableOwner::Adapter(
        AdapterPackageId::try_new("dialogue-custom-field").expect("adapter package ID"),
    );
    let item = EnvironmentPublicationItemId::AdapterSymbol {
        owner: owner.clone(),
        path: ProjectSymbolPath::new(
            ModulePathRoot::ImplicitCrate,
            [ProjectSymbolSegment::try_new("mood").expect("custom binding")],
        )
        .expect("custom field publication path"),
    };
    let field = CharacterDialogueCustomFieldId::try_new("character_dialogue_field.mood")
        .expect("custom field ID");
    let input = SourceBackedEnvironmentRegistrationInput::new(
        owner,
        document.identity().clone(),
        EnvironmentManifestDigest::from_bytes([91; 32]),
        [],
        [],
        [],
        [],
    )
    .with_character_dialogue_fields([CharacterDialogueCustomFieldInput::new(
        item,
        field.clone(),
        [CharacterDialogueCustomFieldBinding::global("mood")],
        EnvironmentTypeProjectionNode::new(
            declaration.clone(),
            EnvironmentTypeProjectionKind::String,
        ),
        None,
        TypeLayoutHash::from_bytes([9; 32]),
        clearable,
        BTreeSet::new(),
        declaration,
    )]);
    let fixture = fixture_with_environment_inputs(source, None, vec![(document, input)]);
    (fixture, field)
}

#[test]
fn character_dialogue_custom_field_type_mismatch_has_typed_diagnostic() {
    use arcweft_source::DiagnosticLabelStyle;

    for (source, wrong_value, wrong_type) in [
        (
            r"
pub character alice {}

fn configure() {
    let configured = alice(mood = 7)
}
",
            "7",
            TypeKind::I32,
        ),
        (
            r#"
pub character alice {}

fn configure() {
    let dialogue = alice(mood = "quiet")
    let configured = dialogue(source_locale = "ja-JP", mood = false)
}
"#,
            "false",
            TypeKind::Bool,
        ),
    ] {
        let (fixture, field) = custom_dialogue_field_fixture(source, true);
        let error = analyze(&fixture).expect_err("custom field type mismatch must reject");
        let FinalSemanticAnalysisError::CharacterDialogueCustomFieldTypeMismatch {
            field: actual_field,
            declared,
            actual,
            value_span,
            declaration_span,
        } = &error
        else {
            panic!("unexpected custom-field mismatch result: {error:?}")
        };
        assert_eq!(actual_field, &field);
        assert_eq!(declared.as_ref(), &TypeKind::String);
        assert_eq!(actual.as_ref(), &wrong_type);
        assert_eq!(error.diagnostic_code(), "AW-CD-015");
        assert_eq!(
            &fixture.root_document.text()[value_span.range().as_range()],
            wrong_value,
        );
        assert_eq!(
            declaration_span.source().id().as_str(),
            "arcweft-test://sema/final/dialogue-custom-field"
        );
        let diagnostic = error
            .source_diagnostic()
            .expect("typed custom-field mismatch diagnostic");
        assert_eq!(
            diagnostic
                .labels()
                .iter()
                .map(|label| (label.style(), label.span()))
                .collect::<Vec<_>>(),
            [
                (DiagnosticLabelStyle::Primary, value_span),
                (DiagnosticLabelStyle::Secondary, declaration_span),
            ],
        );
    }
}

#[test]
fn character_dialogue_non_clearable_custom_field_has_typed_diagnostic() {
    let (fixture, field) = custom_dialogue_field_fixture(
        r"
pub character alice {}

flow @flow.root root {
    alice(mood = None)[Hello[p]]
}
",
        false,
    );
    let error = analyze(&fixture).expect_err("non-clearable custom field must reject Clear");
    let FinalSemanticAnalysisError::CharacterDialogueFieldNotClearable {
        field: actual,
        field_span,
        declaration_span,
    } = &error
    else {
        panic!("unexpected non-clearable field result: {error:?}")
    };
    assert_eq!(actual, &field);
    assert_eq!(error.diagnostic_code(), "AW-CD-016");
    assert_eq!(
        &fixture.root_document.text()[field_span.range().start()..field_span.range().end()],
        "mood"
    );
    assert_eq!(
        declaration_span.source().id().as_str(),
        "arcweft-test://sema/final/dialogue-custom-field"
    );
    let diagnostic = error.source_diagnostic().expect("typed source diagnostic");
    assert_eq!(
        diagnostic
            .code()
            .map(arcweft_source::DiagnosticCode::as_str),
        Some("AW-CD-016")
    );
    assert_eq!(diagnostic.labels().len(), 2);
}

#[test]
fn coordinate_free_dialogue_call_is_typed_configuration_metadata() {
    let fixture = fixture(
        r"
pub character alice {}

fn opening() {
    alice()[前#strong()[強調]後];
}
",
        None,
    );
    let analysis = analyze(&fixture).expect("coordinate-free dialogue configuration analysis");
    assert!(analysis.expressions().any(|(_, checked)| matches!(
        checked.resolution(),
        CheckedExpressionResolution::CharacterDialogueFactory(_)
    )));
}

#[test]
fn character_dialogue_flows_through_branch_reconfigure_collection_and_capture() {
    let fixture = fixture(
        r#"
pub character alice {}
pub character bob {}

fn configure(condition: bool) {
    let dialogue = if condition { alice() } else { bob() }
    let patched = dialogue(source_locale = "ja-JP")
    let values = [dialogue, patched]
    let captured = || { dialogue }
}
"#,
        None,
    );
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let analysis = analyze(&fixture).expect("CharacterDialogue value-flow matrix");
    for (owner, call) in analysis.calls() {
        assert!(
            call.selected_application().is_some(),
            "call {owner:?}: {:?}",
            call.diagnostics()
        );
    }
    for (owner, expression) in analysis.expressions() {
        let target = match expression.resolution() {
            CheckedExpressionResolution::CharacterDialogueFactory(factory) => factory.target(),
            CheckedExpressionResolution::CharacterDialogueReconfigure(reconfigure) => {
                reconfigure.target()
            }
            _ => continue,
        };
        assert!(matches!(
            analysis.execution_projection().expression(owner).unwrap(),
            super::CheckedExpressionExecution::Call {
                callee: super::CheckedCallExecutionCallee::RuntimeValue { expression },
                ..
            } if expression == target.expression()
        ));
    }
    let local_type = |name: &str| {
        analysis.locals().find_map(|(owner, binding)| {
            module
                .resolve_local(owner)
                .is_ok_and(|local| local.name().as_str() == name)
                .then(|| binding.ty().clone())
        })
    };
    let any_dialogue = TypeKind::CharacterDialogue(crate::types::CharacterDialogueType::new(
        crate::types::CharacterDialogueCharacterType::Any,
    ));
    assert_eq!(local_type("dialogue"), Some(any_dialogue.clone()));
    assert_eq!(local_type("patched"), Some(any_dialogue.clone()));
    assert_eq!(
        local_type("values"),
        Some(TypeKind::Vec(Box::new(any_dialogue.clone())))
    );
    assert_eq!(
        local_type("captured"),
        Some(TypeKind::function_with_effects(
            Vec::new(),
            any_dialogue.clone(),
            EffectRow::closed(EffectSet::new()),
        ))
    );
    assert!(
        analysis
            .captures()
            .any(|(_, capture)| capture.ty() == &any_dialogue)
    );
    assert!(analysis.expressions().any(|(_, expression)| matches!(
        expression.resolution(),
        CheckedExpressionResolution::CharacterDialogueReconfigure(_)
    )));
}

#[test]
fn character_dialogue_is_an_authored_parameter_return_and_alias_type() {
    let fixture = fixture(
        r"
pub character alice {}

type Dialogue = CharacterDialogue

fn passthrough(value: Dialogue) -> CharacterDialogue {
    value
}

fn configure() {
    let result = passthrough(alice())
}
",
        None,
    );
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let analysis = analyze(&fixture).expect("authored CharacterDialogue boundary");
    let any_dialogue = TypeKind::CharacterDialogue(crate::types::CharacterDialogueType::any());
    for name in ["value", "result"] {
        let actual = analysis.locals().find_map(|(owner, binding)| {
            module
                .resolve_local(owner)
                .is_ok_and(|local| local.name().as_str() == name)
                .then(|| binding.ty())
        });
        assert_eq!(actual, Some(&any_dialogue), "local `{name}`");
    }
    assert!(analysis.types().any(|(_, ty)| ty == &any_dialogue));
}

#[test]
fn generic_identity_preserves_exact_character_dialogue_type() {
    let fixture = fixture(
        r"
pub character alice {}

fn identity<T>(value: T) -> T {
    value
}

fn configure() {
    let result = identity(alice())
}
",
        None,
    );
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let analysis = analyze(&fixture).expect("generic CharacterDialogue identity");
    let alice = CharacterId::try_new("character.alice").expect("Character ID");
    let exact = TypeKind::CharacterDialogue(crate::types::CharacterDialogueType::exact(alice));
    let actual = analysis.locals().find_map(|(owner, binding)| {
        module
            .resolve_local(owner)
            .is_ok_and(|local| local.name().as_str() == "result")
            .then(|| binding.ty())
    });
    assert_eq!(actual, Some(&exact));
}

#[test]
fn generic_collector_traverses_project_accepted_and_open_nominal_arguments() {
    let project_fixture = fixture(
        r"
struct GenericProject<T> { value: T }

fn identity<T>(value: GenericProject<T>) -> GenericProject<T> { value }
",
        None,
    );
    let project_report = analyze(&project_fixture).expect("project nominal generic analysis");
    let project_type = project_report
        .types()
        .find_map(|(_, ty)| match ty {
            TypeKind::ProjectNominal(nominal)
                if nominal
                    .arguments()
                    .iter()
                    .any(|argument| matches!(argument, TypeKind::GenericParam(_))) =>
            {
                Some(ty.clone())
            }
            _ => None,
        })
        .expect("generic project nominal type");
    let project_declaration = project_fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.declaration().name() == "identity")
        .expect("project generic declaration")
        .declaration()
        .clone();
    let project_record = project_fixture
        .registered
        .environment()
        .callable_catalog()
        .project_record(&project_declaration)
        .expect("project generic callable record");
    assert_eq!(
        project_record
            .schema()
            .generic_inventory()
            .types()
            .iter()
            .filter(|entry| entry.role() == crate::callable::CallableSchemaGenericRole::Candidate)
            .count(),
        1,
        "project declaration issuer supplies its exact candidate",
    );

    let accepted_id = AcceptedNominalId::new(
        AcceptedNominalOwnerId::Standard,
        ownership_test_type_path("GenericAccepted"),
    );
    let accepted_record = AcceptedNominalRecord::try_new_opaque(
        accepted_id,
        1,
        RuntimeOpaqueTypeProducerId::try_new("test.generic-accepted").expect("accepted producer"),
        RuntimeOpaqueValueClass::Plain,
        RuntimeOpaquePersistence::SnapshotOnly,
        AcceptedNominalOrigin::Test,
        None,
    )
    .expect("accepted generic nominal record");
    let accepted_base = TypeCheckEnv::standard()
        .try_with_nominal_record(accepted_record)
        .expect("accepted generic nominal environment");
    let accepted_fixture = fixture_with_base_environment(
        "fn identity<T>(value: GenericAccepted<T>) -> GenericAccepted<T> { value }\n",
        None,
        accepted_base,
    );
    let accepted_report = analyze(&accepted_fixture).expect("accepted nominal generic analysis");
    let accepted_type = accepted_report
        .types()
        .find_map(|(_, ty)| match ty {
            TypeKind::AcceptedNominal(nominal)
                if nominal
                    .arguments()
                    .iter()
                    .any(|argument| matches!(argument, TypeKind::GenericParam(_))) =>
            {
                Some(ty.clone())
            }
            _ => None,
        })
        .expect("generic accepted nominal type");

    let open_rule = OpenNominalRule::try_new(
        OpenNominalRuleId::new(
            crate::env::identity::EnvironmentBindingId::try_new("generic-open")
                .expect("open rule owner"),
            0,
        ),
        OpenNominalScope::AcceptedWorld,
        OpenNominalPattern::Exact(ownership_test_type_path("GenericOpen")),
        OpenNominalArity::Exact(1),
        None,
    )
    .expect("open generic nominal rule");
    let open_base = TypeCheckEnv::standard()
        .try_with_open_nominal_rule(open_rule)
        .expect("open generic nominal environment");
    let open_fixture = fixture_with_base_environment(
        "fn identity<T>(value: GenericOpen<T>) -> GenericOpen<T> { value }\n",
        None,
        open_base,
    );
    let open_report = analyze(&open_fixture).expect("open nominal generic analysis");
    let open_type = open_report
        .types()
        .find_map(|(_, ty)| match ty {
            TypeKind::OpenNominal(nominal)
                if nominal
                    .arguments()
                    .iter()
                    .any(|argument| matches!(argument, TypeKind::GenericParam(_))) =>
            {
                Some(ty.clone())
            }
            _ => None,
        })
        .expect("generic open nominal type");

    for (label, ty) in [
        ("project", project_type),
        ("accepted", accepted_type),
        ("open", open_type),
    ] {
        let inventory = TypeGenericUseCollector::collect(&ty)
            .unwrap_or_else(|error| panic!("{label} generic collection: {error}"));
        assert_eq!(inventory.types().len(), 1, "{label} generic type count");
    }
}

#[test]
fn dialogue_content_signature_help_uses_the_shared_application_schema() {
    const SOURCE: &str = r#"
pub character alice {}

fn opening() {
    alice()[前#strong()[強調]後#ruby("reading")[漢字]];
}
"#;
    let fixture = fixture(SOURCE, None);
    let analysis = analyze(&fixture).expect("typed dialogue application analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let cancellation = AtomicBool::new(false);
    let byte_offset = SOURCE.find("強調").expect("dialogue content") + "強".len();
    let outcome = query_signature(
        SignatureQuery::production(
            &fixture.registered,
            &fixture.root_document,
            module,
            &analysis,
            byte_offset,
            SignatureQueryControl::new(&cancellation, None),
        )
        .expect("generation-bound signature query"),
    )
    .expect("dialogue content signature help");
    let SignatureQueryOutcome::Help(help) = outcome else {
        panic!("dialogue content must be a native signature surface")
    };
    assert_eq!(help.surface(), SemanticSignatureSurface::DialogueContent);
    let active = help.active_parameter().expect("content parameter");
    assert_eq!(active.group(), CallableGroupIndex::ZERO);
    assert_eq!(active.parameter().get(), 1);
    let [signature] = help.signatures() else {
        panic!("one content-application signature")
    };
    assert_eq!(
        signature.candidate(),
        &CallableCandidateId::Dialogue(DialogueCallableId::ContentApplication)
    );
    let [group] = signature.groups() else {
        panic!("one content-application parameter group")
    };
    assert_eq!(group.parameters().len(), 3);
    assert_eq!(
        group.parameters()[1].declared_type(),
        Some(&TypeKind::Named("DialogueContent".to_owned()))
    );
    assert_eq!(
        signature.result().value_type(),
        Some(&TypeKind::DialogueLine(Box::new(TypeKind::Unit)))
    );

    let head_offset = SOURCE.find("strong").expect("strong head") + 2;
    let head = query_signature(
        SignatureQuery::production(
            &fixture.registered,
            &fixture.root_document,
            module,
            &analysis,
            head_offset,
            SignatureQueryControl::new(&cancellation, None),
        )
        .expect("generation-bound head signature query"),
    )
    .expect("content-call head signature help");
    let SignatureQueryOutcome::Help(head) = head else {
        panic!("content-call head must select the inner callable")
    };
    assert_eq!(head.surface(), SemanticSignatureSurface::Parenthesized);
    let [signature] = head.signatures() else {
        panic!("one inner Strong content signature")
    };
    let CallableCandidateId::Content(operation) = signature.candidate() else {
        panic!("inner content head must retain its typed content identity")
    };
    assert_eq!(
        operation.definition(),
        Some(arcweft_presentation::rich_text::PresentationContentCallableDefinitionId::Strong,)
    );
    assert!(matches!(
        signature.result(),
        crate::callable::CallableResultSchema::ContentEmission(result) if result == operation
    ));

    let inner_offset = SOURCE.find("reading").expect("ruby argument") + 2;
    let inner = query_signature(
        SignatureQuery::production(
            &fixture.registered,
            &fixture.root_document,
            module,
            &analysis,
            inner_offset,
            SignatureQueryControl::new(&cancellation, None),
        )
        .expect("generation-bound inner signature query"),
    )
    .expect("content-call head/argument signature help");
    let SignatureQueryOutcome::Help(inner) = inner else {
        panic!("content-call argument must select the inner callable")
    };
    assert_eq!(inner.surface(), SemanticSignatureSurface::Parenthesized);
    let active = inner.active_parameter().expect("ruby reading parameter");
    assert_eq!(active.group(), CallableGroupIndex::ZERO);
    assert_eq!(active.parameter().get(), 0);
    let [signature] = inner.signatures() else {
        panic!("one inner Ruby content signature")
    };
    let CallableCandidateId::Content(operation) = signature.candidate() else {
        panic!("inner content call must retain its typed content identity")
    };
    assert_eq!(
        operation.definition(),
        Some(arcweft_presentation::rich_text::PresentationContentCallableDefinitionId::Ruby,)
    );
    assert!(matches!(
        signature.result(),
        crate::callable::CallableResultSchema::ContentEmission(result) if result == operation
    ));
}

#[test]
fn dialogue_line_operation_cannot_escape_into_a_local_binding() {
    let fixture = fixture(
        r"
pub character alice {}

fn opening() {
    let escaped = alice[Hello[p]]
}
",
        None,
    );
    let error = analyze(&fixture).expect_err("DialogueLine local storage must be rejected");
    let FinalSemanticAnalysisError::DialogueLineEscape { escape_span } = &error else {
        panic!("unexpected DialogueLine escape result: {error:?}")
    };
    assert_eq!(error.diagnostic_code(), "AW-CD-017");
    assert_eq!(
        &fixture.root_document.text()[escape_span.range().start()..escape_span.range().end()],
        "escaped"
    );
}

#[test]
fn entry_entity_reference_reads_exact_final_hir_item_owner() {
    let fixture = fixture(
        r"
flow @flow.references references {
    let selected = @entry.agent.main
}

fn controller() -> Result<Unit, AgentError> effects {} {
    Ok(())
}

entry agent @entry.agent.main {
    controller = controller
}
",
        None,
    );
    let report = analyze(&fixture).expect("typed Entry reference analysis");
    let (checked, entry) = report
        .expressions()
        .find_map(|(_, checked)| {
            let CheckedExpressionResolution::Value(CheckedValueResolution::Entry(entry)) =
                checked.resolution()
            else {
                return None;
            };
            Some((checked, entry))
        })
        .expect("exact Entry reference fact");
    assert_eq!(
        checked.value_type(),
        Some(&TypeKind::entity_ref(EntityKind::Entry))
    );
    assert_eq!(entry.diagnostic_public_id().as_str(), "entry.agent.main");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .modules()
        .find_map(|(_, module)| {
            (module.resolve_item(entry.lookup_owner()).is_ok()).then_some(module)
        })
        .expect("Entry owner module");
    assert!(matches!(
        module
            .resolve_item(entry.lookup_owner())
            .expect("Entry owner")
            .kind(),
        HirItemKind::Entry(_)
    ));
}

#[test]
fn generic_substitutions_are_candidate_local_and_specialize_result() {
    let generic = |owner| {
        TypeKind::generic_parameter(GenericTypeParameterId::new(
            GenericParameterOwnerId::AcceptedNominal(generic_test_owner(owner)),
            0,
        ))
    };
    let first = generic(41);
    let second = generic(42);
    let first_issuer =
        CallableGenericParameterIssuer::accepted_nominal(generic_test_owner(41), 1, 0)
            .expect("first accepted nominal generic issuer");
    let second_issuer =
        CallableGenericParameterIssuer::accepted_nominal(generic_test_owner(42), 1, 0)
            .expect("second accepted nominal generic issuer");
    let fixture = typed_overload_fixture(
        "fn caller() { choose(1i64, 2i64); }\n",
        "choose",
        vec![
            TestCallableOverload::strict([first.clone(), first.clone()], first.clone())
                .with_generic_issuer(first_issuer),
            TestCallableOverload::strict([second.clone(), second.clone()], second.clone())
                .with_generic_issuer(second_issuer),
        ],
    );
    let choose_path = CallablePath::try_new([CallableName::try_new("choose").expect("path")])
        .expect("choose path");
    let choose = fixture
        .registered
        .environment()
        .callable_catalog()
        .free(&choose_path)
        .expect("generic overload set");
    assert_eq!(choose.as_slice().len(), 2);
    let expected_parameters = [
        GenericTypeParameterId::new(
            GenericParameterOwnerId::AcceptedNominal(generic_test_owner(41)),
            0,
        ),
        GenericTypeParameterId::new(
            GenericParameterOwnerId::AcceptedNominal(generic_test_owner(42)),
            0,
        ),
    ];
    for (entry, expected_parameter) in choose.as_slice().iter().zip(expected_parameters) {
        let rows = entry.primary().schema().generic_inventory().types();
        assert_eq!(rows.len(), 1, "one generic candidate row");
        assert_eq!(rows[0].parameter(), &expected_parameter.into());
        assert!(
            rows.iter()
                .all(|row| { row.role() == crate::callable::CallableSchemaGenericRole::Candidate })
        );
    }
    let report = analyze(&fixture).expect("generic overload analysis");
    let call = report
        .calls()
        .map(|(_, facts)| facts)
        .find(|facts| matches!(facts.outcome(), CallAnalysisOutcome::Ambiguous(_)))
        .expect("generic call facts");
    assert!(matches!(
        call.outcome(),
        CallAnalysisOutcome::Ambiguous(evidence) if evidence.candidates().len() == 2
    ));
    let physical = report
        .physical_candidate_argument_evaluations()
        .filter(|evaluation| evaluation.call_expression() == call.expression())
        .collect::<Vec<_>>();
    assert_eq!(physical.len(), 4);
    // The operational trace records the live hint used by each probe. Each
    // candidate opens its declaration into a distinct inference reference.
    let CandidateExpectedType::Exact(TypeKind::GenericParam(first_opened)) = physical[0].expected()
    else {
        panic!("first candidate must probe under its own open parameter");
    };
    let CandidateExpectedType::Exact(TypeKind::GenericParam(second_opened)) =
        physical[2].expected()
    else {
        panic!("second candidate must probe under its own open parameter");
    };
    assert!(matches!(
        first_opened,
        crate::types::GenericTypeReference::Inference(_)
    ));
    assert!(matches!(
        second_opened,
        crate::types::GenericTypeReference::Inference(_)
    ));
    assert_ne!(first_opened, second_opened);
    assert_eq!(
        physical[1].expected(),
        &CandidateExpectedType::Exact(TypeKind::I64)
    );
    assert_eq!(
        physical[3].expected(),
        &CandidateExpectedType::Exact(TypeKind::I64)
    );
}

#[test]
fn typed_rest_spread_checks_one_container_slot_per_candidate_pass() {
    let fixture = typed_overload_fixture(
        "fn caller(values: Vec<i64>) { choose(values...); }\n",
        "choose",
        vec![TestCallableOverload::typed_rest(
            TypeKind::I64,
            TypeKind::Unit,
        )],
    );
    let report = analyze(&fixture).expect("typed-rest spread analysis");
    let call = report
        .calls()
        .map(|(_, facts)| facts)
        .find(|facts| selected_execution_arguments(facts).len() == 1)
        .expect("typed-rest call facts");
    let physical = report
        .physical_candidate_argument_evaluations()
        .filter(|evaluation| evaluation.call_expression() == call.expression())
        .collect::<Vec<_>>();
    assert_eq!(physical.len(), 1);
    assert_eq!(
        physical[0].kind(),
        PhysicalArgumentEvaluationKind::TypedRestSpread
    );
    assert_eq!(physical[0].expected(), &CandidateExpectedType::Unchecked);
    assert_eq!(
        selected_execution_arguments(call)
            .iter()
            .flat_map(|argument| argument.slots())
            .count(),
        1
    );
    assert_eq!(
        selected_execution_arguments(call)[0].slots()[0].inferred(),
        &TypeKind::Vec(Box::new(TypeKind::I64))
    );
}

#[test]
fn fixed_literal_spread_retains_each_selected_slot_from_its_probe() {
    let fixture = typed_overload_fixture(
        "fn caller() { choose([1i64, 2i64]...); }\n",
        "choose",
        vec![
            TestCallableOverload::fixed_literal([TypeKind::I64, TypeKind::I64], TypeKind::I64),
            TestCallableOverload::fixed_literal([TypeKind::U64, TypeKind::U64], TypeKind::U64),
        ],
    );
    let report = analyze(&fixture).expect("overloaded fixed-spread analysis");
    let call = report
        .calls()
        .map(|(_, facts)| facts)
        .find(|facts| selected_execution_arguments(facts).len() == 1)
        .expect("fixed-spread call facts");
    assert_eq!(selected_candidates(call).len(), 2);
    let physical = report
        .physical_candidate_argument_evaluations()
        .filter(|evaluation| evaluation.call_expression() == call.expression())
        .collect::<Vec<_>>();
    assert_eq!(physical.len(), 4);
    assert_eq!(
        selected_execution_arguments(call)
            .iter()
            .flat_map(|argument| argument.slots())
            .count(),
        2
    );
    assert!(physical.iter().all(|evaluation| {
        evaluation.argument().get() == 0
            && evaluation.kind() == PhysicalArgumentEvaluationKind::FixedLiteralSpread
    }));
    assert_eq!(
        physical
            .iter()
            .map(|evaluation| evaluation.slot().get())
            .collect::<Vec<_>>(),
        vec![0, 1, 0, 1]
    );
    for evaluation in physical {
        if evaluation.candidate() == selected_candidate(call).id() {
            assert!(evaluation.completed_observed_types().eq([&TypeKind::I64]));
        } else {
            assert!(evaluation.completed_observed_types().next().is_none());
        }
    }
}

#[test]
fn finite_spreads_accept_following_arguments_while_open_spreads_fail_semantically() {
    for (arguments, selected) in [
        ("[1i64]..., 2i64", true),
        ("[first]..., 2i64", true),
        ("values..., 2i64", false),
    ] {
        let source =
            format!("fn caller(first: i64, values: Vec<i64>) {{ choose({arguments}); }}\n");
        let fixture = typed_overload_fixture(
            &source,
            "choose",
            vec![TestCallableOverload::typed_rest(
                TypeKind::I64,
                TypeKind::Unit,
            )],
        );
        let report = analyze(&fixture).unwrap_or_else(|error| {
            let owner_kind = match &error {
                FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner } => fixture
                    .project
                    .analysis_view()
                    .unwrap()
                    .module(&CanonicalModulePath::crate_root())
                    .unwrap()
                    .resolve_expr(*owner)
                    .map(|expression| format!("{:?}", expression.kind()))
                    .unwrap(),
                _ => String::new(),
            };
            panic!("{arguments}: {error:?} {owner_kind}")
        });
        let calls = report.calls().map(|(_, facts)| facts).collect::<Vec<_>>();
        let [call] = calls.as_slice() else {
            panic!("one source-owned call")
        };
        assert_eq!(
            call.selected_application().is_some(),
            selected,
            "{arguments}"
        );
        assert_eq!(call.diagnostics().is_empty(), selected, "{arguments}");
    }
}

#[test]
fn finite_spread_expression_slots_preserve_enclosing_function_return_transfers() {
    let fixture = typed_overload_fixture(
        "fn caller() -> i64 { choose([{ return 9i64; }]..., 2i64); 0i64 }\n",
        "choose",
        vec![TestCallableOverload::typed_rest(
            TypeKind::I64,
            TypeKind::Unit,
        )],
    );
    let report = analyze(&fixture).expect("expanded child retains its enclosing Return boundary");
    let call = report.calls().map(|(_, facts)| facts).next().unwrap();
    assert!(call.selected_application().is_some());
    assert!(call.diagnostics().is_empty());
    assert_eq!(
        selected_execution_arguments(call)[0].slots()[0].inferred(),
        &TypeKind::Never
    );
}

#[test]
fn capacity_method_parameters_match_their_typed_owner_contracts() {
    let fixture = fixture(
        r#"
fn operations() {
    let mut items = Vec<String>.with_capacity(capacity = 8usize)
    items.reserve(additional = 4usize)
    items.shrink_to(min_capacity = 2usize)
    items.shrink()
    items.push(value = "Ada")
    let last = items.pop()
    let first = items.pop_front()
    let text = String.with_capacity(capacity = 16usize)
    let bytes = Bytes.with_capacity(capacity = 32usize)
}
"#,
        None,
    );
    let report = analyze(&fixture).expect("typed capacity and Vec operation analysis");
    let calls = report.calls().map(|(_, facts)| facts).collect::<Vec<_>>();
    assert_eq!(calls.len(), 9);

    for call in calls {
        let selected = selected_candidate(call);
        let CallableCandidateId::CapacityMethod(method) = selected.id() else {
            panic!("capacity and Vec operations use the closed method family")
        };
        let application = selected_application(call);
        match method.method().as_str() {
            "with_capacity" => {
                assert_eq!(
                    selected.schema().groups()[0].parameters()[0].declared_type(),
                    Some(&TypeKind::USize)
                );
                assert_eq!(application.result().value_type(), Some(method.receiver()));
            }
            "reserve" | "shrink_to" => {
                assert_eq!(
                    selected.schema().groups()[0].parameters()[0].declared_type(),
                    Some(&TypeKind::USize)
                );
                assert_eq!(application.result().value_type(), Some(&TypeKind::Unit));
            }
            "push" => {
                assert_eq!(
                    selected.schema().groups()[0].parameters()[0].declared_type(),
                    Some(&TypeKind::String)
                );
                assert_eq!(application.result().value_type(), Some(&TypeKind::Unit));
            }
            "shrink" => {
                assert!(
                    selected
                        .schema()
                        .groups()
                        .iter()
                        .all(|group| group.parameters().is_empty())
                );
                assert_eq!(application.result().value_type(), Some(&TypeKind::Unit));
            }
            "pop" | "pop_front" => {
                assert!(
                    selected
                        .schema()
                        .groups()
                        .iter()
                        .all(|group| group.parameters().is_empty())
                );
                assert_eq!(
                    application.result().value_type(),
                    Some(&TypeKind::Option(Box::new(TypeKind::String)))
                );
            }
            operation => panic!("unexpected capacity method {operation}"),
        }
        assert!(
            selected
                .schema()
                .groups()
                .iter()
                .flat_map(CallableParameterGroup::parameters)
                .all(|parameter| !matches!(
                    parameter.admission(),
                    CallableParameterAdmission::UncheckedSupply
                ))
        );
    }
}

#[test]
fn capacity_method_rejects_arguments_with_wrong_types() {
    for source in [
        "fn caller() { String.with_capacity(\"wrong\"); }\n",
        "fn caller(items: Vec<i32>) { items.reserve(\"wrong\"); }\n",
        "fn caller(items: Vec<i32>) { items.shrink_to(true); }\n",
        "fn caller(items: Vec<i32>) { items.push(\"wrong\"); }\n",
    ] {
        let fixture = fixture(source, None);
        let report = analyze(&fixture).expect("argument rejection retains a call diagnostic");
        let calls = report.calls().collect::<Vec<_>>();
        let [(_, call)] = calls.as_slice() else {
            panic!("one invalid capacity call is retained")
        };
        assert!(call.selected_application().is_none());
        assert_eq!(
            call.diagnostics()[0].code(),
            CallableDiagnosticCode::NoViableSignature
        );
    }
}

#[test]
fn nested_call_is_rechecked_inside_each_outer_candidate_pass() {
    let fixture = typed_overload_fixture(
        r"
fn identity(value: i64) -> i64 { value }
fn caller() { choose(identity(1i64)); }
",
        "choose",
        vec![
            TestCallableOverload::strict([TypeKind::I64], TypeKind::I64),
            TestCallableOverload::strict([TypeKind::U64], TypeKind::U64),
        ],
    );
    assert_nested_call_candidate_rechecks(&fixture, TypeKind::I64);
}

#[test]
fn generic_nested_result_mismatch_still_checks_each_outer_candidate_source() {
    let fixture = typed_overload_fixture(
        r"
fn wrap<T>(value: T) -> Vec<T> { [value] }
fn caller() { choose(wrap(1i64)); }
",
        "choose",
        vec![
            TestCallableOverload::strict([TypeKind::Vec(Box::new(TypeKind::I64))], TypeKind::I64),
            TestCallableOverload::strict(
                [TypeKind::Option(Box::new(TypeKind::I64))],
                TypeKind::I64,
            ),
        ],
    );
    assert_nested_call_candidate_rechecks(&fixture, TypeKind::Vec(Box::new(TypeKind::I64)));
}

fn assert_nested_call_candidate_rechecks(fixture: &Fixture, expected_child_result: TypeKind) {
    let report = analyze(fixture).expect("nested contextual call analysis");
    let outer = report
        .calls()
        .map(|(_, facts)| facts)
        .find(|facts| {
            facts
                .selected_application()
                .is_some_and(|application| application.core().candidates().candidates().len() == 2)
        })
        .expect("outer overloaded call");
    let inner = report
        .calls()
        .map(|(_, facts)| facts)
        .find(|facts| facts.expression() != outer.expression())
        .expect("nested project call");
    let outer_physical = report
        .physical_candidate_argument_evaluations()
        .filter(|evaluation| evaluation.call_expression() == outer.expression())
        .collect::<Vec<_>>();
    let inner_physical = report
        .physical_candidate_argument_evaluations()
        .filter(|evaluation| evaluation.call_expression() == inner.expression())
        .collect::<Vec<_>>();
    assert_eq!(outer_physical.len(), 2);
    // Each outer expectation checks its inner source once, including the mismatch.
    assert_eq!(inner_physical.len(), 2);
    let selected_id = selected_candidate(outer).id();
    let mut selected_probes = outer_physical
        .iter()
        .filter(|evaluation| evaluation.candidate() == selected_id);
    let selected = selected_probes
        .next()
        .expect("selected outer candidate's probe");
    assert!(selected_probes.next().is_none());
    assert!(
        outer_physical
            .iter()
            .filter(|evaluation| evaluation.candidate() != selected_id)
            .all(|evaluation| evaluation.completed_observed_types().next().is_none())
    );
    assert_eq!(
        selected.source(),
        CheckedCallArgumentSlotSource::Expression(inner.expression())
    );
    assert_eq!(selected.observed_types().count(), 1);
    assert!(
        selected
            .completed_observed_types()
            .eq([&expected_child_result])
    );
}

#[test]
fn cancellation_before_first_candidate_slot_retains_no_physical_prefix() {
    let fixture = fixture(
        "fn choose(value: i64) -> i64 { value }\nfn caller() { choose(1i64); }\n",
        None,
    );
    let cancellation = AtomicBool::new(true);
    let (result, physical) = super::analyzer::analyze_final_project_with_physical_trace_for_test(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    );
    assert!(matches!(result, Err(FinalSemanticAnalysisError::Cancelled)));
    assert!(physical.is_empty());
}

#[test]
fn cancellation_after_one_completed_candidate_slot_retains_only_the_physical_prefix() {
    let fixture = fixture(
        concat!(
            "fn combine(left: i64, right: i64) -> i64 { left + right }\n",
            "fn caller() { combine(1i64, 2i64); }\n",
        ),
        None,
    );
    let cancellation = AtomicBool::new(false);
    let remaining = std::cell::Cell::new(1);
    let control = FinalSemanticAnalysisControl::new(&cancellation)
        .with_cancellation_after_completed_physical_slots(&remaining);
    let (result, physical) = super::analyzer::analyze_final_project_with_physical_trace_for_test(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        control,
    );

    assert!(matches!(result, Err(FinalSemanticAnalysisError::Cancelled)));
    assert!(cancellation.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(remaining.get(), 0);
    assert_eq!(physical.len(), 1);
    assert_eq!(physical[0].argument().get(), 0);
    assert_eq!(physical[0].slot().get(), 0);
}

#[test]
fn missing_target_never_emits_candidate_physical_or_retained_facts() {
    let fixture = fixture("fn caller() { absent(1i64); }\n", None);
    let cancellation = AtomicBool::new(false);
    let (result, physical) = super::analyzer::analyze_final_project_with_physical_trace_for_test(
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        FinalSemanticCatalogs::production(&fixture.registered),
        FinalSemanticAnalysisControl::new(&cancellation),
    );
    assert!(matches!(
        result,
        Err(FinalSemanticAnalysisError::CallResolutionFailed { .. }
            | FinalSemanticAnalysisError::ValueResolutionFailed { .. }
            | FinalSemanticAnalysisError::UnknownCallTarget { .. })
    ));
    assert!(physical.is_empty());
}

#[test]
fn nested_call_depth_limit_is_inclusive_and_one_over_is_terminal() {
    let nested_source = |depth: usize| {
        let mut expression = "1i64".to_owned();
        for _ in 0..depth {
            expression = format!("identity({expression})");
        }
        format!("fn identity(value: i64) -> i64 {{ value }}\nfn caller() {{ {expression}; }}\n")
    };
    let maximum = 3;
    let limits = CallableLimits::for_test(
        PRODUCTION_CALLABLE_LIMITS.max_path_segments(),
        PRODUCTION_CALLABLE_LIMITS.max_groups_per_callable(),
        PRODUCTION_CALLABLE_LIMITS.max_parameters_per_callable(),
        PRODUCTION_CALLABLE_LIMITS.max_overloads_per_key(),
        PRODUCTION_CALLABLE_LIMITS.max_candidates_per_call(),
        maximum,
        PRODUCTION_CALLABLE_LIMITS.max_recovery_nodes(),
        PRODUCTION_CALLABLE_LIMITS.max_diagnostics(),
        PRODUCTION_CALLABLE_LIMITS.max_catalog_build_work(),
        PRODUCTION_CALLABLE_LIMITS.max_query_work(),
    );
    let exact = fixture(&nested_source(maximum), None);
    analyze_with_callable_limits(&exact, limits).expect("inclusive nested-call depth");

    let one_over = fixture(&nested_source(maximum + 1), None);
    assert!(matches!(
        analyze_with_callable_limits(&one_over, limits),
        Err(FinalSemanticAnalysisError::CallResolutionFailed { .. })
    ));
}

#[test]
fn production_analyzer_unifies_capacity_spelling_matrix_under_one_family() {
    let fixture = fixture(
        r"
fn string_call() { String.with_capacity(1); }
fn bytes_call() { Bytes.with_capacity(2); }
fn vec_dot() { Vec<i32>.with_capacity(3); }
fn vec_path() { Vec<i32>::with_capacity(4); }
fn vec_turbofish_dot() { Vec::<i32>.with_capacity(5); }
fn vec_turbofish_path() { Vec::<i32>::with_capacity(6); }
",
        None,
    );
    let report = analyze(&fixture).expect("typed Capacity spelling matrix");
    let calls = report.calls().map(|(_, facts)| facts).collect::<Vec<_>>();
    assert_eq!(calls.len(), 6);
    assert!(calls.iter().all(|facts| {
        facts.selected_application().is_some_and(|application| {
            matches!(
                application.core().candidates().selected().id(),
                CallableCandidateId::CapacityMethod(_)
            ) && application.core().candidates().candidates().len() == 1
        })
    }));
    assert_eq!(report.work().logical_argument_checks(), 6);
    assert_eq!(report.work().resolver_invocations(), 6);
    assert_eq!(report.work().candidate_argument_probes(), 6);
    assert_eq!(report.work().selected_replay_argument_visits(), 0);
    assert_eq!(report.work().retained_argument_fact_publications(), 6);
}

#[test]
fn production_analyzer_routes_string_preserving_value_methods_through_string_family() {
    use arcweft_core::value::RuntimeStringOperation;

    let fixture = fixture(
        "fn normalize(name: String) -> String { name.trim().to_string() }\n",
        None,
    );
    let report = analyze(&fixture).expect("typed String value-method analysis");
    let calls = report.calls().map(|(_, facts)| facts).collect::<Vec<_>>();
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|facts| {
        facts.selected_application().is_some_and(|application| {
            matches!(
                application.core().candidates().selected().id(),
                CallableCandidateId::StringMethod(_)
            ) && application.core().candidates().candidates().len() == 1
        })
    }));
    let operations = calls
        .iter()
        .map(|facts| {
            let CallableCandidateId::StringMethod(operation) = selected_application(facts)
                .core()
                .candidates()
                .selected()
                .id()
            else {
                panic!("selected String operation");
            };
            *operation
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        operations,
        std::collections::BTreeSet::from([
            RuntimeStringOperation::Trim,
            RuntimeStringOperation::ToString,
        ])
    );
    assert!(calls.iter().all(|facts| {
        facts
            .selected_application()
            .is_some_and(|application| application.result().value_type() == Some(&TypeKind::String))
    }));
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let mut dot_fallback_count = 0;
    for (owner, _) in report.calls() {
        let expression = module.resolve_expr(owner).expect("value-method call");
        let HirExprKind::Call(call) = expression.kind() else {
            panic!("value-method owner must be a HIR Call")
        };
        let HirCallCallee::UnresolvedDot {
            nominal_receiver, ..
        } = call.callee()
        else {
            continue;
        };
        dot_fallback_count += 1;
        let receiver = nominal_receiver
            .type_id()
            .expect("dot fallback retains its nominal candidate owner");
        assert_eq!(report.ty(receiver), None);
        assert_eq!(report.type_resolution(receiver), None);
    }
    assert!(
        dot_fallback_count > 0,
        "fixture contains a dot-fallback call"
    );
}

#[test]
fn production_analyzer_routes_single_string_preserving_value_method() {
    let fixture = fixture(
        "fn normalize(name: String) -> String { name.trim() }\n",
        None,
    );
    let report = analyze(&fixture).expect("typed String value-method analysis");
    let (_, call) = report.calls().next().expect("one method call");
    assert!(matches!(
        call.selected_application(),
        Some(application)
            if matches!(
                application.core().candidates().selected().id(),
                CallableCandidateId::StringMethod(arcweft_core::value::RuntimeStringOperation::Trim)
            ) && application.core().candidates().candidates().len() == 1
    ));
    assert_eq!(
        selected_application(call).result().value_type(),
        Some(&TypeKind::String)
    );
}

#[test]
fn explicit_extension_receiver_unifies_free_and_dot_callable_identity() {
    let fixture = fixture(
        concat!(
            "fn normalize(self: String, suffix: String) -> String { self }\n",
            "fn direct(value: String) -> String { normalize(value, \"!\") }\n",
            "fn dotted(value: String) -> String { value.normalize(\"!\") }\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("typed extension receiver analysis");
    let selected = report
        .calls()
        .map(|(_, facts)| selected_candidate(facts))
        .collect::<Vec<_>>();
    assert_eq!(selected.len(), 2);
    assert_eq!(selected[0].id(), selected[1].id());
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let mut direct_join = None;
    let mut dotted_join = None;
    for (owner, _) in report.calls() {
        let expression = module.resolve_expr(owner).expect("extension call owner");
        let HirExprKind::Call(call) = expression.kind() else {
            panic!("call inventory owner must be a HIR Call")
        };
        match call.callee() {
            HirCallCallee::Value { .. } => {
                direct_join = Some(report.checked_callable_join(owner));
            }
            HirCallCallee::UnresolvedDot { .. } => {
                dotted_join = Some(report.checked_callable_join(owner));
            }
            HirCallCallee::Associated { .. } => panic!("unexpected associated extension call"),
        }
    }
    let direct_join = direct_join
        .expect("direct extension call")
        .expect("direct extension join");
    assert!(matches!(
        direct_join,
        &super::CheckedCallableJoin::Catalog {
            receiver: CallableReceiverMode::None,
            ..
        }
    ));
    let dotted_join = dotted_join
        .expect("dotted extension call")
        .expect("dotted extension join");
    assert!(matches!(
        dotted_join,
        &super::CheckedCallableJoin::Catalog {
            receiver: CallableReceiverMode::Extension {
                receiver: TypeKind::String,
                group,
                parameter,
            },
            ..
        } if group.get() == 0 && parameter.get() == 0
    ));
    assert!(matches!(
        selected[0].instantiation(),
        crate::callable::ResolvedCallableBaseInstantiation::None
    ));
    assert!(matches!(
        selected[1].instantiation(),
        crate::callable::ResolvedCallableBaseInstantiation::Extension { group, parameter, .. }
            if group.get() == 0 && parameter.get() == 0
    ));
}

#[test]
fn data_last_extension_receiver_consumes_the_final_receiver_group() {
    let fixture = fixture(
        concat!(
            "fn append(suffix: String)(self: String) -> String { self }\n",
            "fn dotted(value: String) -> String { value.append(\"!\") }\n",
        ),
        None,
    );
    let report = analyze(&fixture).expect("typed data-last extension analysis");
    let (_, facts) = report.calls().next().expect("one extension call");
    let selected = selected_candidate(facts);
    assert!(matches!(
        selected.instantiation(),
        crate::callable::ResolvedCallableBaseInstantiation::Extension { group, parameter, .. }
            if group.get() == 1 && parameter.get() == 0
    ));
    assert_eq!(
        selected_application(facts).result().value_type(),
        Some(&TypeKind::String)
    );
    assert!(matches!(
        selected_application(facts).result(),
        crate::callable::CheckedCallResult::Value(_)
    ));
}

#[test]
fn unknown_dot_receiver_falls_through_to_call_resolution() {
    let fixture = fixture("fn caller() { Unknown.with_capacity(1, 2); }\n", None);
    assert!(matches!(
        analyze(&fixture),
        Err(FinalSemanticAnalysisError::CallResolutionFailed { .. })
    ));
}

#[test]
fn unknown_explicit_path_does_not_enter_dot_fallback() {
    let fixture = fixture("fn caller() { Unknown::with_capacity(1, 2); }\n", None);
    let result = analyze(&fixture);
    assert!(
        matches!(
            &result,
            Err(FinalSemanticAnalysisError::UnknownCallTarget {
                kind: UnknownCallKind::Free,
                name,
                ..
            }) if name == "Unknown.with_capacity"
        ),
        "explicit path is not a dot-fallback nominal probe: {result:?}"
    );
}

#[test]
fn extern_capability_member_call_uses_the_project_callable_catalog() {
    let fixture = fixture(
        r"
extern capability fixture_agent {
    fn observe() -> Unit effects { agent.observe }
}

fn load_story() -> Unit effects { agent.observe } {
    fixture_agent.observe()
    ()
}
",
        None,
    );
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.declaration().name() == "observe")
        .expect("extern capability callable symbol")
        .declaration();
    assert!(
        fixture
            .registered
            .environment()
            .callable_catalog()
            .project_record(declaration)
            .is_some(),
        "the accepted callable catalog must contain the exact declaration published by the symbol table"
    );

    let report =
        analyze(&fixture).expect("extern capability member call uses typed callable facts");
    assert!(report.calls().any(|(_, call)| {
        call.selected_application().is_some_and(|application| {
            matches!(
                application.core().candidates().selected().id(),
                CallableCandidateId::Project(owner) if owner == declaration
            )
        })
    }));
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (_call_owner, _value_receiver, nominal_receiver) = module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::Call(call) = expression.kind() else {
                return None;
            };
            let HirCallCallee::UnresolvedDot {
                value_receiver,
                nominal_receiver,
                ..
            } = call.callee()
            else {
                return None;
            };
            Some((owner, *value_receiver, nominal_receiver.type_id()?))
        })
        .expect("extern capability member Call retains both source-backed candidates");
    assert_eq!(report.ty(nominal_receiver), None);
    assert_eq!(report.type_resolution(nominal_receiver), None);
}

#[test]
fn agent_intrinsic_call_retains_an_admissible_result_type() {
    let fixture = fixture(
        r"
fn run_smoke() -> Result<Unit, AgentError>
effects { agent.observe }
{
    observe()
    return Ok(())
}

entry agent @entry.agent.main { controller = run_smoke }
",
        None,
    );

    let result = analyze(&fixture);
    if let Err(error) = &result {
        let module = fixture
            .project
            .analysis_view()
            .expect("executable HIR")
            .module(&CanonicalModulePath::crate_root())
            .expect("root HIR module");
        panic!(
            "Agent intrinsic call must retain a final type: {error:?}\nexpressions: {:#?}",
            module.expressions().collect::<Vec<_>>()
        );
    }
    let report = result.expect("Agent intrinsic analysis");
    let function = function_owner(&fixture, "run_smoke");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == function)
        .expect("ordinary function symbol")
        .declaration();
    let call = report
        .calls()
        .map(|(_, call)| call)
        .find(|call| {
            call.selected_application().is_some_and(|application| {
                matches!(
                    application.core().candidates().selected().id(),
                    CallableCandidateId::Agent(_)
                )
            })
        })
        .expect("Agent intrinsic call fact");
    assert_eq!(call.enclosing_callable(), Some(declaration));
}

#[test]
fn agent_composite_wait_retains_typed_predicate_calls() {
    let fixture = fixture(
        r"
fn composite_wait() -> Result<Unit, AgentError>
effects { agent.observe, agent.wait }
{
    let count_probe = metric(@metric.count)
    wait(
        all(exists(signal(@signal.ready)), not(signal(@signal.ready).eq(false))),
        timeout = 5s,
        stable_frames = 1u32,
        poll_frames = 1u32,
    )
    return Ok(())
}

signal ready: Watch<bool>
metric counter count: u64 {}

entry agent @entry.agent.main { controller = composite_wait }
",
        None,
    );
    let report = analyze(&fixture).unwrap_or_else(|error| {
        let module = fixture
            .project
            .analysis_view()
            .expect("executable HIR")
            .module(&CanonicalModulePath::crate_root())
            .expect("root HIR module");
        panic!(
            "Agent composite wait analysis failed: {error:?}\nexpressions: {:#?}",
            module.expressions().collect::<Vec<_>>()
        )
    });
    assert_eq!(
        report
            .calls()
            .filter(|(_, call)| {
                call.selected_application().is_some_and(|application| {
                    matches!(
                        application.core().candidates().selected().id(),
                        CallableCandidateId::Agent(_)
                    )
                })
            })
            .count(),
        7,
        "calls: {:#?}",
        report.calls().collect::<Vec<_>>()
    );
    assert_eq!(
        report
            .calls()
            .filter(|(_, call)| {
                call.selected_application().is_some_and(|application| {
                    matches!(
                        application.core().candidates().selected().id(),
                        CallableCandidateId::DomainMethod(DomainMethodId::ProbeCompare { .. })
                    )
                })
            })
            .count(),
        1
    );
    let (signal_owner, signal) = report
        .calls()
        .find(|(_, call)| {
            call.selected_application().is_some_and(|application| {
                application.core().candidates().selected().id()
                    == &CallableCandidateId::Agent(AgentIntrinsicSignatureId::Signal)
            })
        })
        .expect("typed signal probe call");
    assert_eq!(
        selected_application(signal).result().value_type(),
        Some(&TypeKind::Probe(Box::new(TypeKind::Bool)))
    );
    assert_eq!(
        report
            .expression(signal_owner)
            .and_then(CheckedExpression::value_type),
        Some(&TypeKind::Probe(Box::new(TypeKind::Bool)))
    );
    let (metric_owner, metric) = report
        .calls()
        .find(|(_, call)| {
            call.selected_application().is_some_and(|application| {
                application.core().candidates().selected().id()
                    == &CallableCandidateId::Agent(AgentIntrinsicSignatureId::Metric)
            })
        })
        .expect("typed metric probe call");
    assert_eq!(
        selected_application(metric).result().value_type(),
        Some(&TypeKind::Probe(Box::new(TypeKind::U64)))
    );
    assert_eq!(
        report
            .expression(metric_owner)
            .and_then(CheckedExpression::value_type),
        Some(&TypeKind::Probe(Box::new(TypeKind::U64)))
    );
}

#[test]
fn agent_signal_payload_closes_before_the_exists_parent_scope() {
    let fixture = fixture(
        r"
fn local_wait() -> Result<Unit, AgentError>
effects { agent.observe, agent.wait }
{
    let ready = signal(@signal.ready)
    wait(exists(ready), timeout = 5s)
    return Ok(())
}
signal ready: Watch<bool>

entry agent @entry.agent.main { controller = local_wait }
",
        None,
    );
    let report = analyze(&fixture)
        .unwrap_or_else(|error| panic!("Agent local signal projection: {error:?}"));
    let signal = report
        .calls()
        .map(|(_, call)| call)
        .find(|call| {
            call.selected_application().is_some_and(|application| {
                application.core().candidates().selected().id()
                    == &CallableCandidateId::Agent(AgentIntrinsicSignatureId::Signal)
            })
        })
        .expect("selected signal call");
    assert_eq!(
        selected_application(signal).result().value_type(),
        Some(&TypeKind::Probe(Box::new(TypeKind::Bool)))
    );
    let exists = report
        .calls()
        .map(|(_, call)| call)
        .find(|call| {
            call.selected_application().is_some_and(|application| {
                application.core().candidates().selected().id()
                    == &CallableCandidateId::Agent(AgentIntrinsicSignatureId::Exists)
            })
        })
        .expect("selected exists call");
    assert_eq!(
        selected_application(exists).result().value_type(),
        Some(&TypeKind::Predicate)
    );
    assert!(report.expressions().all(|(_, expression)| {
        crate::types::TypeGenericUseCollector::collect(
            expression.value_type().expect("value expression"),
        )
        .is_ok_and(|inventory| {
            inventory.types().iter().all(|parameter| {
                parameter.owner()
                    != &GenericParameterOwnerId::LanguageIntrinsic(
                        crate::types::LanguageIntrinsicGenericOwner::AgentSignal,
                    )
            })
        })
    }));
}

#[test]
fn agent_action_result_field_retains_its_protocol_type() {
    let fixture = fixture(
        r"
fn run_smoke() -> Result<Unit, AgentError>
effects { agent.act.physical }
{
    let click_result = try pointer.click(
        viewport_point(12u32, 34u32),
        button = .secondary,
    )
    expect(click_result.accepted)
    return Ok(())
}

entry agent @entry.agent.main { controller = run_smoke }
",
        None,
    );
    let report = analyze(&fixture).expect("Agent action result field analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let accepted = module
        .expressions()
        .find_map(|(owner, expression)| match expression.kind() {
            HirExprKind::Select(select)
                if matches!(select.member(), HirSelectedMember::Name(name) if name.as_str() == "accepted") =>
            {
                Some(owner)
            }
            _ => None,
        })
        .expect("accepted field expression");
    assert_eq!(
        report
            .expression(accepted)
            .and_then(CheckedExpression::value_type),
        Some(&TypeKind::Bool)
    );
}

#[test]
fn agent_diagnostics_method_uses_the_typed_builtin_receiver() {
    let fixture = fixture(
        r"
fn inspect() -> Result<Unit, AgentError> effects { agent.observe } {
    let result = diagnostics().has_error()
    return Ok(())
}

entry agent @entry.agent.main { controller = inspect }
",
        None,
    );
    let report = analyze(&fixture).expect("typed Agent diagnostics analysis");
    let (owner, call) = report
        .calls()
        .find(|(_, call)| {
            call.selected_application().is_some_and(|application| {
                application.core().candidates().selected().id()
                    == &CallableCandidateId::DomainMethod(DomainMethodId::DiagnosticsHasError)
            })
        })
        .expect("typed diagnostics method call");
    assert_eq!(
        selected_application(call).result().value_type(),
        Some(&TypeKind::Predicate)
    );

    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let HirExprKind::Call(hir_call) = module
        .resolve_expr(owner)
        .expect("diagnostics method call resolves")
        .kind()
    else {
        panic!("diagnostics method fact must belong to one Call expression")
    };
    let callee = hir_call
        .callee()
        .value_expression()
        .expect("diagnostics method has a value callee");
    let HirExprKind::Select(select) = module
        .resolve_expr(callee)
        .expect("diagnostics method select resolves")
        .kind()
    else {
        panic!("diagnostics method callee must be a member selection")
    };
    assert_eq!(
        report
            .expression(select.target())
            .and_then(CheckedExpression::value_type),
        Some(&TypeKind::AgentBuiltin(AgentBuiltinType::Diagnostics))
    );
}

#[test]
fn closure_agent_intrinsic_retains_its_lexical_ordinary_function_owner() {
    let fixture = fixture(
        r"
fn run_smoke() -> Result<Unit, AgentError>
effects {}
{
    let hidden = || { observe() }
    return Ok(())
}

entry agent @entry.agent.main { controller = run_smoke }
",
        None,
    );
    let report = analyze(&fixture).expect("closure Agent intrinsic analysis");
    let function = function_owner(&fixture, "run_smoke");
    let declaration = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.source_item() == function)
        .expect("ordinary function symbol")
        .declaration();
    let call = report
        .calls()
        .map(|(_, call)| call)
        .find(|call| {
            call.selected_application().is_some_and(|application| {
                matches!(
                    application.core().candidates().selected().id(),
                    CallableCandidateId::Agent(_)
                )
            })
        })
        .expect("closure Agent intrinsic call fact");
    assert_eq!(call.enclosing_callable(), Some(declaration));
}

#[test]
fn direct_return_operand_must_match_the_ordinary_function_result() {
    let fixture = fixture(
        r"
fn run_smoke() -> Result<Unit, AgentError> {
    return 1
}
",
        None,
    );

    let Err(FinalSemanticAnalysisError::TypeMismatch(mismatch)) = analyze(&fixture) else {
        panic!("a plain integer cannot be returned as a Result");
    };
    assert_eq!(
        &fixture.root_document.text()[mismatch.at.range().as_range()],
        "1"
    );
    let declaration = mismatch.declaration.expect("declared result type");
    assert_eq!(
        &fixture.root_document.text()[declaration.range().as_range()],
        "Result<Unit, AgentError>"
    );
}

#[test]
fn extern_capability_parameter_locals_receive_their_declared_types() {
    let fixture = fixture(
        r#"
extern capability fs {
    fn read_text(path: String) -> String effects { fs.read }
    fn read_metadata(path: String) -> String effects { fs.read }
    fn read_dormant(path: String) -> String effects { fs.read }
}

fn unrelated_read() -> String effects { fs.read } {
    fs.read_metadata(path = "unrelated.arcw")
}

fn unused_factory() -> ((Unit) -> String effects { fs.read }) {
    |_unit: Unit| -> String { fs.read_dormant(path = "dormant.arcw") }
}

fn load_story() -> String effects { fs.read } {
    fs.read_text(path = "story.arcw")
}
"#,
        None,
    );

    analyze(&fixture).expect("extern capability parameter types belong to final semantic facts");
}

#[test]
fn flow_effect_and_no_effect_operands_share_the_typed_effect_projection() {
    let fixture = fixture(
        r"
flow observed()
effects { agent.observe }
ensures no_effect network.request
{}
",
        None,
    );
    let report = analyze(&fixture)
        .expect("Flow effect/no_effect identities are seeded by the HIR inventory");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let flow = module
        .source_ordered_items()
        .iter()
        .copied()
        .find(|owner| {
            module
                .resolve_item(*owner)
                .is_ok_and(|item| matches!(item.kind(), HirItemKind::Flow(_)))
        })
        .expect("Flow owner");
    assert_eq!(
        report
            .item(flow)
            .expect("checked Flow item")
            .effects()
            .to_labels(),
        ["agent.observe"],
        "the exposed Flow row includes effects operands but not no_effect prohibitions"
    );
}

#[test]
fn test_and_bench_script_roots_stay_out_of_semantic_effects() {
    let fixture = fixture(
        r#"
fn helper() -> String { return "done" }
flow opening() -> String { return helper() }
test @test.script_partition scenario {
    result { let count: i64 = 1; || count }
    expect.no_assertion_failures()
}
test @test:.opening scenario {
    goto @flow.opening
    expect.no_assertion_failures()
}
bench @bench:.opening {
    measure iterations = 1 { opening() }
}
"#,
        None,
    );
    let project = fixture.project.analysis_view().expect("executable HIR");
    let topology = project
        .accept_symbol_generation(&fixture.symbols)
        .expect("accepted symbol generation")
        .into_evaluation_topology()
        .expect("project evaluation topology");
    let module = project
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let bench_call = module
        .expressions()
        .find_map(|(owner, expression)| {
            let is_call = matches!(expression.kind(), HirExprKind::Call(_));
            let path = topology.semantic_path(owner.into()).ok().flatten();
            (is_call
                && path.is_some_and(|path| {
                    matches!(
                        path.path().steps().first(),
                        Some(HirSemanticPathStep::DeclarationItem(
                            arcweft_lang_hir::project::HirDeclarationItemRootRole::BenchBody
                        ))
                    )
                }))
            .then_some(owner)
        })
        .expect("Bench script call root");
    let flow_body_call = module
        .expressions()
        .find_map(|(owner, expression)| {
            let is_call = matches!(expression.kind(), HirExprKind::Call(_));
            let path = topology.semantic_path(owner.into()).ok().flatten();
            (is_call
                && path.is_some_and(|path| {
                    matches!(
                        path.path().steps().first(),
                        Some(HirSemanticPathStep::DeclarationBody(
                            arcweft_lang_hir::project::HirDeclarationBodyRootRole::FlowBody
                        ))
                    )
                }))
            .then_some(owner)
        })
        .expect("Flow body call to the helper function");
    let (script_local, local) = module
        .locals()
        .find(|(_, local)| local.name().as_str() == "count")
        .expect("Test script local");
    let script_pattern = local.pattern().expect("Test script binding pattern");
    let script_annotation = local.annotation().expect("Test script type annotation");
    let (script_capture, _) = module
        .captures()
        .next()
        .expect("Test script closure capture");
    let (test_item, bench_item) = module
        .items()
        .fold((None, None), |mut items, (owner, item)| {
            match item.kind() {
                HirItemKind::Test(_) => items.0 = Some(owner),
                HirItemKind::Bench(_) => items.1 = Some(owner),
                _ => {}
            }
            items
        });
    let test_item = test_item.expect("Test item");
    let bench_item = bench_item.expect("Bench item");

    let report = analyze(&fixture).expect("script roots are owned by the HIR manifest");

    assert!(report.expression(bench_call).is_none());
    assert_eq!(
        report
            .expression(flow_body_call)
            .and_then(CheckedExpression::value_type),
        Some(&TypeKind::String),
        "the called Flow body and its Function call remain language-owned"
    );
    assert!(report.local(script_local).is_none());
    assert!(report.pattern(script_pattern).is_none());
    assert!(!report.types().any(|(owner, _)| owner == script_annotation));
    assert!(!report.captures().any(|(owner, _)| owner == script_capture));
    assert!(matches!(
        report.item(test_item).map(CheckedItem::role),
        Some(CheckedItemRole::Test)
    ));
    assert!(matches!(
        report.item(bench_item).map(CheckedItem::role),
        Some(CheckedItemRole::Bench)
    ));
}

#[test]
fn scoped_flow_effect_bound_covers_the_same_unscoped_runtime_operation() {
    let fixture = fixture(
        r#"
extern capability fs {
    fn read_text(path: String) -> String effects { fs.read }
}

flow main() effects { fs.read(save) } {
    let text = fs.read_text(path = "profile.json")
}
"#,
        None,
    );

    analyze(&fixture).expect("a scoped Flow effect bound covers its unscoped operation");
}

#[test]
fn explicit_empty_flow_effect_bound_rejects_a_function_value_effect() {
    let fixture = fixture(
        r#"
extern capability fs {
    fn read_text(path: String) -> String effects { fs.read }
}

fn make_loader(
    load: (String) -> String effects { fs.read }
) -> ((Unit) -> String effects { fs.read }) {
    |_unit: Unit| -> String { load("story.arcw") }
}

flow @flow.returned_closure_callback_call returned_closure_callback_call
effects { }
{
    let loader = make_loader(|path: String| -> String {
        fs.read_text(path = path)
    })
    let body = loader(())
}
"#,
        None,
    );

    let error = analyze(&fixture).expect_err("the authored empty Flow row is an upper bound");
    let FinalSemanticAnalysisError::EffectUpperBoundExceeded {
        callable,
        missing,
        contributions,
        ..
    } = error
    else {
        panic!("expected a Flow effect-bound rejection, got {error:?}")
    };
    assert_eq!(callable, "flow.returned_closure_callback_call");
    assert_eq!(missing.to_labels(), ["fs.read"]);
    use super::EffectContributionKind;
    let sites = contributions
        .iter()
        .map(|contribution| {
            assert!(missing.contains(&contribution.effect));
            let text = &fixture.root_document.text()[contribution.span.range().as_range()];
            (&contribution.kind, text)
        })
        .collect::<Vec<_>>();
    assert_eq!(sites.len(), 4, "{sites:#?}");
    assert!(sites.iter().any(|(kind, text)| matches!(kind,
        EffectContributionKind::FunctionValueCall(Some(name)) if name == "loader" && *text == "loader(())"
    )));
    assert!(sites.iter().any(|(kind, text)| matches!(kind,
        EffectContributionKind::ReturnedFunction(Some(name)) if name == "make_loader" && text.starts_with("make_loader(")
    )));
    assert!(sites.iter().any(|(kind, text)| matches!(kind,
        EffectContributionKind::CapturedBinding(name) if name == "load" && *text == "load"
    )));
    assert!(sites.iter().any(|(kind, text)| matches!(kind,
        EffectContributionKind::DirectCall(Some(name)) if name == "fs.read_text" && *text == "fs.read_text(path = path)"
    )));
}

#[test]
fn report_rejects_a_foreign_hir_or_symbol_generation() {
    let accepted = fixture("fn root() {}\n", None);
    let report = analyze(&accepted).expect("accepted report");
    let foreign = fixture("fn other() {}\n", None);

    assert!(matches!(
        report.validate_generation(
            foreign.project.analysis_view().expect("foreign HIR"),
            &foreign.symbols,
        ),
        Err(FinalSemanticAnalysisError::GenerationMismatch
            | FinalSemanticAnalysisError::SymbolGenerationMismatch
            | FinalSemanticAnalysisError::CatalogGenerationMismatch)
    ));
}

#[test]
fn project_index_preserves_canonical_ids_for_same_named_flows() {
    let fixture = fixture(
        "flow opening {\n    goto @flow.opening\n}\n",
        Some("flow opening {\n    goto @flow.child.opening\n}\n"),
    );
    let analysis = analyze(&fixture).expect("same-named module Flow analysis");
    let index = ProjectSemanticIndex::try_from_final_project(
        ProgramHash::new("same-named-module-flow"),
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        &analysis,
    )
    .expect("module-preserving project index");

    let flows = index
        .entities()
        .keys()
        .filter_map(|identity| match identity {
            ProjectEntityId::StructuralFlow(declaration) => Some((identity, declaration)),
            ProjectEntityId::Public(_) => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(flows.len(), 2);
    assert_eq!(
        flows
            .iter()
            .map(|(_, declaration)| declaration.public_id().as_str())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["flow.opening", "flow.child.opening"])
    );
    assert_ne!(flows[0].1.module(), flows[1].1.module());
    assert!(flows.iter().all(|(identity, _)| {
        index
            .flow_control_summary(identity)
            .is_some_and(|summary| summary.static_goto_count() == 1)
    }));

    assert_eq!(index.relations().len(), 2);
    assert!(index.relations().iter().all(|relation| {
        relation.from() == relation.to()
            && matches!(relation.from(), ProjectEntityId::StructuralFlow(_))
    }));
}

#[test]
fn view_has_checked_callable_and_project_index_rows_from_a_single_retained_binding() {
    let fixture = fixture("view Main(count: u32) {\n    Text(count)\n}\n", None);
    let analysis = analyze(&fixture).expect("View checked callable analysis");
    let symbol = fixture
        .symbols
        .callable_symbols()
        .find(|symbol| symbol.owner() == arcweft_lang_hir::symbol::CallableDeclarationOwner::View)
        .expect("View callable symbol");
    let facts = analysis
        .checked_callables()
        .project_callable(symbol.declaration())
        .expect("View checked callable facts");
    assert_eq!(
        facts.record().schema().value_type(),
        Some(&TypeKind::ViewValue)
    );
    assert_eq!(facts.record().schema().groups().len(), 1);
    assert_eq!(facts.record().schema().groups()[0].parameters().len(), 1);

    let index = ProjectSemanticIndex::try_from_final_project(
        ProgramHash::new("checked-view-callable"),
        fixture.project.analysis_view().expect("executable HIR"),
        &fixture.symbols,
        &analysis,
    )
    .expect("View project index");
    let indexed = index
        .project_callable_by_declaration(symbol.declaration())
        .expect("View callable index row");
    assert_eq!(indexed.kind(), ProjectCallableKind::View);
    assert_eq!(indexed.checked(), facts.id());
}

#[test]
fn unregistered_view_modifier_fails_at_the_call_owner() {
    let fixture = fixture(
        "view Main() {\n    Text(\"hello\").missing_modifier(10px)\n}\n",
        None,
    );
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| match expression.kind() {
            HirExprKind::Call(call) => match call.callee() {
                HirCallCallee::Value { value }
                    if module
                        .resolve_expr(*value)
                        .is_ok_and(|callee| matches!(callee.kind(), HirExprKind::Select(_))) =>
                {
                    Some(owner)
                }
                _ => None,
            },
            _ => None,
        })
        .expect("well-formed selected-member View call");

    let result = analyze(&fixture);
    assert!(
        matches!(
            &result,
            Err(FinalSemanticAnalysisError::UnknownCallTarget {
                owner: rejected,
                kind: UnknownCallKind::Method,
                name,
                ..
            }) if rejected == &owner && name == "missing_modifier"
        ),
        "{result:?}"
    );
}

#[test]
fn registered_on_click_selects_the_typed_modifier_and_exact_handler_contract() {
    let fixture = fixture(
        "view Main(dialogue: DialogueView) {\n    Button().on_click { dialogue.primary_action }\n}\n",
        None,
    );
    let analysis = analyze(&fixture).expect("registered on_click View modifier analysis");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let (owner, callee, handler, handler_type) = module
        .expressions()
        .find_map(|(owner, expression)| {
            let HirExprKind::Call(call) = expression.kind() else {
                return None;
            };
            let selected = analysis.call(owner)?.selected_application()?;
            if selected.core().candidates().selected().schema().validator()
                != &CallableValidator::ViewModifier(ViewModifierId::OnActivate)
            {
                return None;
            }
            let HirCallCallee::Value { value: callee } = call.callee() else {
                return None;
            };
            let [argument] = call.arguments() else {
                return None;
            };
            let [argument_input] = selected.core().execution().arguments() else {
                return None;
            };
            let [slot] = argument_input.slots() else {
                return None;
            };
            Some((owner, *callee, argument.value(), slot.expected()?.clone()))
        })
        .expect("typed on_click application");

    assert_eq!(
        analysis
            .expression(owner)
            .expect("modifier result")
            .value_type(),
        Some(&TypeKind::ViewValue)
    );
    assert!(matches!(
        analysis
            .expression(callee)
            .expect("modifier callee")
            .resolution(),
        CheckedExpressionResolution::Select(CheckedSelectResolution::Method(_))
    ));
    assert_eq!(
        analysis
            .expression(handler)
            .expect("handler closure")
            .value_type(),
        Some(&handler_type)
    );
}

#[test]
fn view_fx_seals_direct_and_repeated_parameter_reads_into_checked_programs() {
    let fixture = fixture(
        r#"
view Main(speed: f32) {
    Text("direct").fx(wave(speed = speed))
    Text("sum").fx(wave(speed = speed + speed))
}
"#,
        None,
    );
    let analysis = analyze(&fixture).expect("checked View Fx analysis");
    let mut applications = analysis
        .expressions()
        .filter_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::ViewFxApplication(application) => Some(application),
            _ => None,
        })
        .collect::<Vec<_>>();
    applications.sort_by_key(|application| application.ordinal());
    assert_eq!(applications.len(), 2);

    fn program(
        application: &crate::final_analysis::CheckedViewFxApplication,
    ) -> &crate::final_analysis::CheckedViewValueProgram {
        application
            .arguments()
            .iter()
            .find_map(|argument| match argument.decision() {
                crate::final_analysis::CheckedFxBindingDecision::Explicit(
                    crate::final_analysis::CheckedViewFxBinding::Reactive(program),
                ) => Some(program),
                _ => None,
            })
            .expect("speed is retained as one reactive binding")
    }
    let direct = program(applications[0]);
    let repeated = program(applications[1]);
    assert_eq!(direct.inputs().len(), 1);
    assert_eq!(repeated.inputs().len(), 1);
    assert_eq!(
        direct.inputs()[0].parameter(),
        arcweft_view::ViewParameterCoordinate::try_from_index(0).unwrap()
    );
    assert_eq!(
        repeated.inputs()[0].parameter(),
        arcweft_view::ViewParameterCoordinate::try_from_index(0).unwrap()
    );
    assert!(matches!(
        direct.program().instructions(),
        [
            arcweft_presentation::fx::ValueInstruction::LoadParameter { parameter },
            arcweft_presentation::fx::ValueInstruction::Return,
        ] if parameter.slot().get() == 0
    ));
    assert!(matches!(
        repeated.program().instructions(),
        [
            arcweft_presentation::fx::ValueInstruction::LoadParameter { parameter: left },
            arcweft_presentation::fx::ValueInstruction::LoadParameter { parameter: right },
            arcweft_presentation::fx::ValueInstruction::Add,
            arcweft_presentation::fx::ValueInstruction::Return,
        ] if left.slot().get() == 0 && right.slot().get() == 0
    ));
}

#[test]
fn view_fx_seals_reactive_project_producer_after_definition_catalog_phase() {
    let fixture = fixture(
        r#"
#[fx]
fn tint(accent: Color) -> Fx {
    Fx.text(color = accent)
}
view Main(accent: Color) {
    Text("project").fx(tint(accent = accent))
}
"#,
        None,
    );
    let analysis = analyze(&fixture).expect("checked project View Fx analysis");
    let application = analysis
        .expressions()
        .find_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::ViewFxApplication(application) => Some(application),
            _ => None,
        })
        .expect("checked project View Fx application");
    assert!(matches!(
        application.definition(),
        crate::final_analysis::CheckedFxDefinitionRef::Project { .. }
    ));
    let reactive = application
        .arguments()
        .iter()
        .find_map(|argument| match argument.decision() {
            crate::final_analysis::CheckedFxBindingDecision::Explicit(
                crate::final_analysis::CheckedViewFxBinding::Reactive(program),
            ) => Some(program),
            _ => None,
        })
        .expect("project Fx parameter is reactive");
    assert!(matches!(
        reactive.inputs(),
        [input]
            if input.parameter()
                == arcweft_view::ViewParameterCoordinate::try_from_index(0).unwrap()
                && input.value_type() == arcweft_presentation::fx::FxRuntimeType::Color
    ));
}

#[test]
fn fx_payload_edges_are_typed_without_dropping_content_children() {
    let fixture = fixture(
        r#"
pub character alice {}

fn opening() {
    alice[#fx(wave(amplitude=1px))[#strong()[text]]];
}

view Main(speed: f32) {
    Text("direct").fx(wave(speed = speed))
}
"#,
        None,
    );
    let analysis = analyze(&fixture).expect("typed Fx payload edge dispositions");
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");

    let content_owner = module
        .expressions()
        .find_map(|(owner, expression)| {
            if !matches!(expression.kind(), HirExprKind::AttachedContentApplication(_)) {
                return None;
            }
            let application = analysis.call(owner)?.selected_application()?;
            matches!(
                application.result().content_emission(),
                Some(crate::callable::ContentCallableIdentity::Language {
                    definition:
                        arcweft_presentation::rich_text::PresentationContentCallableDefinitionId::Fx,
                    ..
                })
            )
            .then_some(owner)
        })
        .expect("attached Fx content owner");
    let content_edges = analysis
        .checked_expression_edge_fact(content_owner)
        .expect("attached Fx edge fact");
    assert!(!content_edges.edges().is_empty());
    assert!(content_edges.edges().iter().any(|edge| {
        matches!(
            edge.role(),
            CheckedExpressionChildRole::Argument { ordinal: 0 }
        )
    }));
    assert!(content_edges.edges().iter().any(|edge| {
        matches!(
            edge.role(),
            CheckedExpressionChildRole::AttachedContentApplication { .. }
        )
    }));

    let view_owner = analysis
        .expressions()
        .find_map(|(owner, expression)| {
            matches!(
                expression.resolution(),
                CheckedExpressionResolution::ViewFxApplication(_)
            )
            .then_some(owner)
        })
        .expect("View Fx application owner");
    let view_edges = analysis
        .checked_expression_edge_fact(view_owner)
        .expect("View Fx edge fact");
    assert!(
        view_edges
            .edges()
            .iter()
            .any(|edge| { matches!(edge.role(), CheckedExpressionChildRole::Callee) })
    );
    assert!(view_edges.edges().iter().any(|edge| {
        matches!(
            edge.role(),
            CheckedExpressionChildRole::Argument { ordinal: 0 }
        )
    }));
}

#[test]
fn registered_on_click_rejects_a_non_action_handler() {
    let fixture = fixture(
        "view Main(dialogue: DialogueView) {\n    Button().on_click { \"not an action\" }\n}\n",
        None,
    );
    assert!(matches!(
        analyze(&fixture),
        Err(FinalSemanticAnalysisError::CallResolutionFailed { .. })
    ));
}

#[test]
fn registered_on_click_rejects_an_effectful_action_producer_at_the_call_owner() {
    const SOURCE: &str = r#"
extern capability fs {
    fn read_text(path: String) -> String effects { fs.read }
}

fn impure(value: DialogueAction) -> DialogueAction effects { fs.read } {
    value
}

view Main(dialogue: DialogueView) {
    Button().on_click { impure(dialogue.primary_action) }
}
"#;
    let fixture = fixture(SOURCE, None);
    let module = fixture
        .project
        .analysis_view()
        .expect("executable HIR")
        .module(&CanonicalModulePath::crate_root())
        .expect("root HIR module");
    let owner = module
        .expressions()
        .find_map(|(owner, expression)| match expression.kind() {
            HirExprKind::Call(call)
                if matches!(
                    call.callee(),
                    HirCallCallee::Value { value }
                        if module.resolve_expr(*value).is_ok_and(|callee| {
                            matches!(callee.kind(), HirExprKind::Select(select) if module.resolve_expr(select.target()).is_ok_and(|target| matches!(target.kind(), HirExprKind::Call(_))))
                        })
                ) => Some(owner),
            _ => None,
        })
        .expect("outer selected-member View call");

    let analysis =
        analyze(&fixture).expect("the rejected on_click handler retains source evidence");
    let call = analysis
        .call(owner)
        .expect("the outer on_click application owns the rejection");
    let CallAnalysisOutcome::Rejected(evidence) = call.outcome() else {
        panic!("the effectful handler must reject the on_click application: {call:?}");
    };
    let [candidate] = evidence.candidates() else {
        panic!("one registered on_click modifier candidate");
    };
    assert_eq!(
        candidate.schema().validator(),
        &CallableValidator::ViewModifier(ViewModifierId::OnActivate)
    );
    let [group] = candidate.schema().groups() else {
        panic!("one registered handler parameter group");
    };
    let [handler] = group.parameters() else {
        panic!("the on_click handler contract");
    };
    let Some(TypeKind::Function {
        params, effects, ..
    }) = handler.declared_type()
    else {
        panic!("the handler is a typed callback");
    };
    assert!(params.is_empty());
    assert!(effects.is_closed());
    assert!(
        effects
            .constant_effects()
            .expect("closed handler effects")
            .is_empty()
    );
    let [diagnostic] = call.diagnostics() else {
        panic!("one effectful-handler rejection diagnostic");
    };
    assert_eq!(diagnostic.code(), CallableDiagnosticCode::NoViableSignature);
    assert_eq!(
        diagnostic.severity(),
        crate::callable::CallableDiagnosticSeverity::Error
    );
    let expected_query = HirSourceQuery::Expr {
        owner,
        role: HirExprSourceRole::Whole,
    };
    assert_eq!(call.source_query(), expected_query);
    let expected_span = module.source_anchor(expected_query).unwrap().unwrap();
    assert_eq!(diagnostic.span(), Some(&expected_span));
    assert_eq!(
        &SOURCE[expected_span.range().as_range()],
        "Button().on_click { impure(dialogue.primary_action) }"
    );
    assert_eq!(
        analysis.call_diagnostics().collect::<Vec<_>>(),
        [diagnostic]
    );
    callable_values::assert_unselected_call_has_no_execution(&analysis, owner);
}

#[test]
fn catalog_asset_reference_keeps_its_exact_ref_asset_type() {
    for reference in ["@asset:.bg.pulse", "@asset.bg.pulse"] {
        let source = format!("fn image_asset() -> Ref<Asset> {{ {reference} }}\n");
        let fixture = fixture(&source, None);
        let view = fixture.project.analysis_view().expect("accepted final HIR");
        let module = view
            .module(&CanonicalModulePath::crate_root())
            .expect("root module");
        let report =
            analyze(&fixture).expect("catalog-owned Asset reference is a typed Ref<Asset>");
        let owner = module
            .expressions()
            .find_map(|(owner, expression)| {
                matches!(expression.kind(), HirExprKind::EntityReference(_)).then_some(owner)
            })
            .expect("actual typed source reference");
        let expression = report.expression(owner).expect("accepted reference fact");
        assert_eq!(
            expression.value_type(),
            Some(&TypeKind::entity_ref(EntityKind::Asset))
        );
        assert!(
            !matches!(
                expression.resolution(),
                CheckedExpressionResolution::Value(CheckedValueResolution::Constant(
                    arcweft_lang_hir::leaf::HirLiteral::String(_)
                ))
            ),
            "catalog identity must never become a scalar string"
        );
        assert_eq!(
            report.calls().count(),
            0,
            "catalog identity is a value, not a declaration callable"
        );
    }
}

fn host_target_catalog() -> Arc<crate::project_index::AcceptedProjectEntityCatalog> {
    use crate::project_index::{AcceptedProjectEntityCatalog, HostSignalPublicationInput};
    let environment = TypeCheckEnv::standard();
    let document = source_document(
        "arcweft-test://sema/explicit-host-signals",
        "signals.json",
        "{\"fixture\":1}",
    );
    let input = HostSignalPublicationInput::try_new(
        environment.nominal_catalog(),
        arcweft_id::PublicId::try_new("signal.fixture").expect("host signal ID"),
        TypeKind::I64,
        Arc::clone(&document),
        document
            .span(SourceRange::new(0, document.text().len()))
            .expect("config span"),
    )
    .expect("explicit typed host signal");
    let world = ProjectSymbolWorldId::try_new(
        CallablePackageId::try_new("host-signal-tests").expect("package"),
        document.identity().id().clone(),
        "explicit-signals",
    )
    .expect("host signal world");
    Arc::new(
        AcceptedProjectEntityCatalog::try_from_host_signals(world, &[input])
            .expect("host publication"),
    )
}

fn fixture_with_host_target_signal(source: &str) -> Fixture {
    try_fixture_with_target_catalogs(
        source,
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        TypeCheckEnv::standard(),
        &[host_target_catalog()],
    )
    .expect("target signal registration")
}

#[test]
fn imported_target_entities_are_checked_before_controller_analysis_with_exact_original_owners() {
    use crate::project_index::AcceptedProjectEntityCatalog;
    let native = fixture(
        "pub signal @signal.level Level: Watch<i64>\nflow @flow.opening opening() -> String { return \"opening\" }\nentry cli @entry.cli.primary { goto @flow.opening }\n",
        None,
    );
    let native_analysis = analyze(&native).expect("native analysis");
    let index = Arc::new(
        ProjectSemanticIndex::try_from_final_project(
            ProgramHash::new("native-entity-test"),
            native.project.analysis_view().expect("native HIR"),
            &native.symbols,
            &native_analysis,
        )
        .expect("native index"),
    );
    let catalog = Arc::new(
        AcceptedProjectEntityCatalog::try_from_final_project(
            Arc::clone(&index),
            native.project.analysis_view().expect("native HIR"),
            &native.symbols,
            &native_analysis,
        )
        .expect("native issuance"),
    );
    assert!(Arc::ptr_eq(
        catalog.source_index().expect("source index lease"),
        &index
    ));
    let controller = try_fixture_with_target_catalogs(
        "fn controller() { let signal_ref = @signal.level; let flow_ref = @flow.opening; let entry_ref: Ref<Entry> = @entry:.cli.primary; () }\n",
        None, Vec::new(), Vec::new(), Vec::new(), TypeCheckEnv::standard(), &[Arc::clone(&catalog)]).expect("controller registration");
    let analysis = analyze(&controller).expect("imported target analysis");
    let imported = analysis
        .expressions()
        .filter_map(|(_, expression)| match expression.resolution() {
            CheckedExpressionResolution::Value(CheckedValueResolution::ImportedProjectEntity(
                entity,
            )) => Some(entity),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(imported.len(), 3);
    for entity in imported {
        let original = index
            .entity(entity.target().identity())
            .expect("exact native inventory row");
        assert_eq!(entity.target().symbol(), original);
        assert_eq!(entity.ty(), TypeKind::Ref(original.ty().clone()));
        assert_eq!(entity.target().symbol().source(), original.source());
        assert_eq!(
            entity.target().symbol().semantic_hash(),
            original.semantic_hash()
        );
        assert!(
            entity
                .target()
                .catalog()
                .validate_generation(native_analysis.hir_generation())
                .is_ok()
        );
        assert!(
            entity
                .target()
                .catalog()
                .validate_generation(analysis.hir_generation())
                .is_err()
        );
        assert!(entity.has_valid_symbol_binding(&controller.symbols));
        if let ProjectEntityId::StructuralFlow(flow) = entity.target().identity() {
            assert_eq!(
                entity
                    .target()
                    .runtime_reference()
                    .flow()
                    .expect("exact Flow")
                    .canonical_label(),
                arcweft_core::plan::FlowRuntimeId::from_checked_declaration_digest(
                    flow.semantic_digest().into_bytes(),
                    flow.public_id().as_str()
                )
                .expect("checked Flow identity")
                .canonical_label()
            );
        }
    }
}

#[test]
fn imported_target_facts_reject_a_canonical_binding_collision_and_mismapped_seed() {
    let catalog = host_target_catalog();
    let report = try_fixture_with_target_catalogs(
        "fn root() {}\n",
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        TypeCheckEnv::standard(),
        &[Arc::clone(&catalog), Arc::clone(&catalog)],
    )
    .err()
    .expect("duplicate exact canonical publication is rejected");
    assert!(!report.diagnostics().is_empty());

    let identity = catalog.entities().keys().next().expect("signal row");
    let entity = catalog.entity(identity).expect("sealed signal owner");
    let document = Arc::clone(
        catalog
            .documents()
            .next()
            .expect("original config document"),
    );
    let source = entity.symbol().source().to_span();
    let wrong_binding_path = ProjectSymbolPath::new(
        ModulePathRoot::ImplicitCrate,
        vec![
            ProjectSymbolSegment::try_new("signal").expect("family segment"),
            ProjectSymbolSegment::try_new("other").expect("different entity segment"),
        ],
    )
    .expect("wrong canonical binding path");
    let wrong_path = SymbolPath::try_from(&wrong_binding_path).expect("wrong canonical identity");
    let binding = ProjectDirectBinding::try_new(
        CanonicalModulePath::crate_root(),
        wrong_binding_path,
        None,
        source.clone(),
        false,
    )
    .expect("valid implicit direct binding");
    let seed = ExternalDeclarationSeed::try_new(wrong_path, None, source.clone(), vec![binding])
        .expect("structurally valid mismapped external seed");
    let expected = crate::registration::CharacterRegistrationDiagnosticKind::UnknownOwner {
        owner: (&RegisteredExternalOwner::ProjectEntity(entity.clone())).into(),
    };
    let error = ProjectRegistrationFacts::try_new(
        catalog.world().clone(),
        vec![document],
        vec![ExternalRegistrationFact::new(
            seed,
            RegisteredExternalOwner::ProjectEntity(entity),
            source.clone(),
        )],
        Vec::new(),
        Vec::new(),
    )
    .expect_err("sealed owner cannot be remapped to another canonical identity");
    let [diagnostic] = error.diagnostics() else {
        panic!("one exact owner mapping rejection");
    };
    assert_eq!(diagnostic.kind(), &expected);
    assert_eq!(diagnostic.primary(), &source);
}

#[test]
fn imported_target_value_witness_cannot_be_used_with_a_foreign_controller_generation() {
    let source = "fn root() { let selected = @signal.fixture; () }\n";
    let left = fixture_with_host_target_signal(source);
    let left_analysis = analyze(&left).expect("left analysis");
    let witness = left_analysis
        .expressions()
        .find_map(|(_, row)| match row.resolution() {
            CheckedExpressionResolution::Value(CheckedValueResolution::ImportedProjectEntity(
                entity,
            )) => Some(entity),
            _ => None,
        })
        .expect("issued imported witness");
    let right = fixture_with_host_target_signal(source);
    let right_analysis = analyze(&right).expect("right analysis");
    assert!(
        !witness
            .generation()
            .same_generation(right_analysis.hir_generation())
    );
    assert!(!witness.has_valid_analysis_binding(&right.symbols, right_analysis.hir_generation()));
    assert!(witness.has_valid_analysis_binding(&left.symbols, left_analysis.hir_generation()));
    assert!(witness.has_valid_symbol_binding(&left.symbols));
}

#[test]
fn imported_target_entity_pattern_keeps_the_same_typed_owner_in_match_transcript() {
    let fixture = fixture_with_host_target_signal(
        "fn root() -> i64 { let selected = @signal.fixture; match selected { @signal.fixture => 1i64, _ => 0i64 } }\n",
    );
    let analysis = analyze(&fixture).expect("imported entity match");
    let pattern = analysis
        .patterns()
        .find_map(|(_, row)| match row.resolution() {
            CheckedPatternResolution::ImportedProjectEntity(entity) => Some((row, entity)),
            _ => None,
        })
        .expect("sealed imported pattern owner");
    assert_eq!(pattern.0.ty(), &pattern.1.ty());
    assert_eq!(
        pattern.1.target().symbol().public_id().as_str(),
        "signal.fixture"
    );
    assert!(pattern.1.has_valid_symbol_binding(&fixture.symbols));
    let value = analysis
        .expressions()
        .find_map(|(_, row)| match row.resolution() {
            CheckedExpressionResolution::Value(CheckedValueResolution::ImportedProjectEntity(
                entity,
            )) => Some(entity),
            _ => None,
        })
        .expect("same target value owner");
    assert_eq!(
        pattern.1.target().semantic_identity(),
        value.target().semantic_identity()
    );
    assert_eq!(
        pattern.1.target().runtime_reference(),
        value.target().runtime_reference()
    );
}

#[test]
fn signal_declaration_retains_each_exact_accepted_observable_carrier() {
    use crate::types::SignalObservableType;
    let fixture = fixture(
        "signal watched: Watch<i64>\nsignal streamed: Stream<i64, String>\nsignal sampled: Sample<i64>\n",
        None,
    );
    let analysis = analyze(&fixture).expect("all maintained Signal carriers");
    let index = ProjectSemanticIndex::try_from_final_project(
        ProgramHash::new("observable-carriers"),
        fixture.project.analysis_view().expect("HIR"),
        &fixture.symbols,
        &analysis,
    )
    .expect("typed Signal index");
    let mut kinds = BTreeSet::new();
    for entity in index
        .entities()
        .values()
        .filter(|row| row.ty().kind() == &EntityKind::Signal)
    {
        let original = entity.ty().value().expect("stored source carrier");
        match original
            .signal_observable()
            .expect("closed observable family")
        {
            SignalObservableType::Watch(payload) => {
                assert_eq!(payload, &TypeKind::I64);
                kinds.insert("Watch");
            }
            SignalObservableType::Stream { item, error } => {
                assert_eq!(item, &TypeKind::I64);
                assert_eq!(error, &TypeKind::String);
                kinds.insert("Stream");
            }
            SignalObservableType::Sample(payload) => {
                assert_eq!(payload, &TypeKind::I64);
                kinds.insert("Sample");
            }
        }
        assert_eq!(entity.ty().observable_payload(), Some(&TypeKind::I64));
    }
    assert_eq!(kinds, BTreeSet::from(["Watch", "Stream", "Sample"]));
}

#[test]
fn signal_declaration_rejects_noncarrier_type_at_its_exact_authored_type_owner() {
    for authored in ["bool", "Need<i64>"] {
        let fixture = fixture(&format!("signal invalid: {authored}\n"), None);
        let error = analyze(&fixture)
            .expect_err("a raw payload or other standard opaque type is not a Signal carrier");
        let FinalSemanticAnalysisError::SignalObservableType { owner, source_span } = &error else {
            panic!("expected owning Signal carrier rejection, found {error:?}")
        };
        let project = fixture.project.analysis_view().expect("source HIR");
        let module = project
            .module(&CanonicalModulePath::crate_root())
            .expect("root module");
        let expected = module
            .source_anchor(HirSourceQuery::Type {
                owner: *owner,
                role: arcweft_lang_hir::source_index::HirTypeSourceRole::Whole,
            })
            .expect("typed owner lookup")
            .expect("authored type span");
        assert_eq!(source_span, &expected);
        assert_eq!(
            &fixture.root_document.text()[source_span.range().start()..source_span.range().end()],
            authored
        );
        assert_eq!(error.diagnostic_code(), "sema.signal.observable_type");
        let diagnostic = error
            .source_diagnostic()
            .expect("retained source diagnostic");
        assert_eq!(diagnostic.labels().len(), 1);
        assert_eq!(diagnostic.labels()[0].span(), source_span);
        assert_eq!(
            diagnostic.labels()[0].style(),
            arcweft_source::DiagnosticLabelStyle::Primary
        );
    }
}

#[test]
fn imported_native_watch_flow_signal_closes_agent_probe_payload_from_original_catalog() {
    use crate::project_index::AcceptedProjectEntityCatalog;
    let native = fixture(
        "signal current_flow: Watch<Ref<Flow>>\nflow opening() -> String { return \"opening\" }\n",
        None,
    );
    let native_analysis = analyze(&native).expect("native Signal and exact Flow");
    let index = Arc::new(
        ProjectSemanticIndex::try_from_final_project(
            ProgramHash::new("native-wait"),
            native.project.analysis_view().expect("HIR"),
            &native.symbols,
            &native_analysis,
        )
        .expect("index"),
    );
    let catalog = Arc::new(
        AcceptedProjectEntityCatalog::try_from_final_project(
            index,
            native.project.analysis_view().expect("HIR"),
            &native.symbols,
            &native_analysis,
        )
        .expect("native issuer"),
    );
    let controller = try_fixture_with_target_catalogs(
        "fn flow_wait() -> Result<Unit, AgentError> effects { agent.observe, agent.wait } {\nwait(signal(@signal.current_flow).eq(@flow.opening), timeout = 5s, stable_frames = 1u32, poll_frames = 1u32)\nreturn Ok(())\n}\nentry agent @entry.agent.main { controller = flow_wait }\n",
        None, Vec::new(), Vec::new(), Vec::new(), TypeCheckEnv::standard(), &[catalog]).expect("native target publication");
    let analysis = analyze(&controller)
        .expect("original native wait controller has exact typed target inputs");
    let signal = analysis
        .calls()
        .map(|(_, call)| call)
        .find(|call| {
            call.selected_application().is_some_and(|application| {
                application.core().candidates().selected().id()
                    == &CallableCandidateId::Agent(AgentIntrinsicSignatureId::Signal)
            })
        })
        .expect("selected Signal probe");
    let flow_type = TypeKind::entity_ref(EntityKind::Flow);
    assert_eq!(
        selected_application(signal).result().value_type(),
        Some(&TypeKind::Probe(Box::new(flow_type.clone())))
    );
    let source_signal = analysis
        .expressions()
        .find_map(|(_, row)| match row.resolution() {
            CheckedExpressionResolution::Value(CheckedValueResolution::ImportedProjectEntity(
                entity,
            )) if entity.target().family() == arcweft_id::ProjectEntityReferenceFamily::Signal => {
                Some(entity)
            }
            _ => None,
        })
        .expect("exact original native Signal");
    assert_eq!(
        source_signal.target().symbol().ty().watch_payload(),
        Some(&flow_type)
    );
    assert!(matches!(
        source_signal.target().symbol().ty().value(),
        Some(TypeKind::AcceptedNominal(_))
    ));
}
