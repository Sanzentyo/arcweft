use crate::{
    config::{AgentControllerRunConfig, AgentRunnerConfig},
    effect_policy::AgentEffectPolicyError,
    error::{
        AgentHostRequestAdmissionErrorKind, AgentHostResponseAdmissionError,
        AgentHostResponseAdmissionErrorKind, AgentHostResponseKind, AgentRunError,
        AgentRuntimeValueSerializationErrorKind,
    },
    host_request::{agent_host_request_from_call, agent_host_request_from_task},
    label_parse::parse_capture_format,
    policy::{RuntimeAgentCapability, RuntimeAgentPolicy},
    runner::AgentRunner,
    runtime_payload::{
        project_graph_neighborhood, runtime_payload_from_response,
        runtime_project_graph_symbol_payload, runtime_resource_payload,
    },
    runtime_value::{runtime_field, runtime_predicate, runtime_value_to_json},
    session::{
        AgentSession, DisabledRagService, RagService, ReplayAgentSession, ReplayAgentSessionError,
    },
};
use arcweft_agent_protocol::protocol::ActionResult;
use arcweft_agent_protocol::{
    action::{AgentActionDispatch, AgentActionKind, AgentActionTarget},
    artifact::{
        AgentArtifactManifest, AgentBundleKind, EffectCapability, ProjectBinding,
        ProjectBindingMode, RequiredEntity, RequiredEntitySourceAnchor,
        RequiredEntitySourcePosition,
    },
    ids::StableHash,
    ids::{
        AgentProjectGraphSymbolId, AgentResourceUri, AgentRunId, CallableId, PublicId, SessionId,
    },
    predicate::{CompareOp, DebugStatePath, ObservationFieldPath, Predicate, Probe},
    protocol::{
        AgentAction, AgentAssertionKind, AgentAssertionRequest, AgentHostRequest,
        AgentHostResponse, AgentProjectFlowControlSummary, AgentProjectGraph,
        AgentProjectGraphEdge, AgentProjectGraphSummary, AgentProjectGraphSymbol, AgentSessionInfo,
        CaptureFormat, CaptureRequest, CaptureResult, CaptureTarget, ObservationEnvelope,
        ObserveRequest, PointerButton, RagRequest, WaitRequest,
    },
    resource::{AgentResource, AgentResourceBody, AgentResourceKind},
    trace::{AgentTraceKind, AgentTraceRecord},
    value::AgentValue,
    verified_effects::VerifiedEffectSummary,
};
use arcweft_bundle::resource_codec::SourceMapSection;
use arcweft_bundle::{ArcweftBundle, BundleManifest, BundleRuntimeBinding};
use arcweft_core::{
    awbc::schema::{
        AwbcAgentTypeShape, AwbcEntryKind, AwbcEntryTarget, AwbcProgram, AwbcRuntimeType,
        AwbcRuntimeTypeShape, AwbcTypeId,
    },
    effect::{
        LineEffectRequest, RuntimeAssertion, RuntimeAssertionGuardId, RuntimeAssertionProfile,
        RuntimeCall,
    },
    engine::FlowExit,
    entry::{
        AgentBudget, AgentPolicyHash, CallableContractHash, EntryBindingIdentity, FlowContractHash,
        RuntimeAgentEntryRoles, RuntimeCallableId, RuntimeCallableRole, RuntimeEntryRoles,
        RuntimeFlowExecutable, RuntimeFlowSchema,
    },
    pattern::{
        RuntimeBuiltinVariantCaseIdentity, RuntimeBuiltinVariantIdentity, RuntimeCheckedType,
        RuntimeCheckedVariantCase, RuntimeSemanticTypeId, RuntimeVariantIdentity,
    },
    plan::{
        EntryRuntimeId, FlowRuntimeId, RuntimeAgentOperationalType, RuntimeAgentTypeProjection,
        RuntimeAwaitTargetSeed, RuntimeCallableExecutableSeed, RuntimeCallableExecutableSeedCode,
        RuntimeEntryKind, RuntimeEntrySpec, RuntimeEntryTarget, RuntimeExprSeed,
        RuntimeExprSeedKind, RuntimeFieldProjectionSeed, RuntimeFlowOpSeed, RuntimeFlowSeed,
        RuntimeHostArgumentSeed, RuntimeHostCallTargetSeed, RuntimeLocalDeclarationSeed,
        RuntimeLocalReadSeed, RuntimeNeedProducerStartTargetSeed, RuntimePatternSeed,
        RuntimePatternSeedKind, RuntimePlanBuilder, RuntimePlanTypeProjection, RuntimePlanTypeSeed,
    },
    step::{HostCallContractDigest, RuntimeHostCallMode},
    task::{
        CancelScopeId, HostCapabilityId, HostRestartPolicy, HostTaskRequest,
        NeedProducerContractDigest, NeedProducerRequestProjection, NeedProducerSiteDigest,
        NeedProducerTaskPlan, RuntimeProgramOwner, TaskClass, TaskPolicy, TaskPriority,
    },
    time::LogicalDuration,
    value::{
        DenseSeq, DenseSeqStorage, RuntimeAgentCompareOp, RuntimeAgentField, RuntimeAgentPath,
        RuntimeAgentPredicate, RuntimeAgentProbe, RuntimeAgentValue, RuntimeDataShape,
        RuntimeFieldValue, RuntimeLocalReadMode, RuntimePayload, RuntimeSeq, RuntimeValue,
    },
};
use arcweft_debug_model::{
    chunk::{ChunkId, ChunkSourceKind, PrivacyClass},
    event::{DebugEvent, DebugEventKind},
    rag::{RagContextItem, RagContextPack, RagQuery, SearchChannel},
    sink::{DebugEventSink, NullDebugEventSink},
};
use arcweft_runtime_plan::awbc_lower::AwbcLowerer;
use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
use arcweft_text_model::DialogueContentCatalog;
use std::collections::BTreeMap;
use std::convert::Infallible;

fn runtime_record_get<'a>(
    fields: &'a arcweft_core::value::RuntimeRecordValue,
    name: &str,
) -> Result<&'a RuntimeValue, String> {
    fields
        .iter()
        .find(|field| field.name() == name)
        .map(RuntimeFieldValue::value)
        .ok_or_else(|| format!("record is missing `{name}`"))
}

fn runtime_record_string(
    fields: &arcweft_core::value::RuntimeRecordValue,
    name: &str,
) -> Result<String, String> {
    match runtime_record_get(fields, name)? {
        RuntimeValue::String(value) => Ok(value.clone()),
        RuntimeValue::EntityRef(value) => Ok(value.runtime_label()),
        value => Err(format!("record field `{name}` is not text: {value:?}")),
    }
}

fn runtime_option_some(value: &RuntimeValue) -> Option<&RuntimeValue> {
    match value.builtin_variant_case() {
        Some((RuntimeBuiltinVariantCaseIdentity::OptionSome, Some(payload))) => Some(payload),
        _ => None,
    }
}

fn runtime_option_is_none(value: &RuntimeValue) -> bool {
    matches!(
        value.builtin_variant_case(),
        Some((RuntimeBuiltinVariantCaseIdentity::OptionNone, None))
    )
}

fn controller_resource_body_checked_type() -> RuntimeCheckedType {
    let owner = RuntimeBuiltinVariantIdentity::AgentResourceBody;
    let payloads = [
        Some(RuntimeCheckedType::Tuple(vec![
            RuntimeCheckedType::AgentValue,
        ])),
        Some(RuntimeCheckedType::Tuple(vec![RuntimeCheckedType::String])),
        Some(RuntimeCheckedType::Tuple(vec![RuntimeCheckedType::Agent(
            arcweft_core::plan::RuntimeAgentTypeProjection::BinaryResourceBody,
        )])),
    ];
    RuntimeCheckedType::Variant {
        owner: RuntimeVariantIdentity::Builtin(owner),
        arguments: Vec::new(),
        cases: owner
            .cases()
            .iter()
            .zip(payloads)
            .map(|(schema, payload)| RuntimeCheckedVariantCase {
                name: schema.name().to_owned(),
                payload: payload.map(Box::new),
            })
            .collect(),
    }
}

fn observed_object_payload_fixture(
    id: &str,
    parent_id: Option<&str>,
    entity: Option<&str>,
    text: Option<&str>,
) -> serde_json::Value {
    let mut object = serde_json::json!({
        "id": id,
        "layer": "dialogue.rich_text",
        "role": "dialogue_view",
        "visible": true,
        "enabled": true,
        "bbox": {
            "space": "viewport",
            "x": 24,
            "y": 384,
            "width": 752,
            "height": 168
        },
        "polygon": [],
        "capture_refs": {
            "object_id_color": { "red": 0, "green": 0, "blue": 0, "alpha": 0 },
            "captures": []
        },
        "content": { "kind": "custom", "object_type": "fixture" }
    });
    let fields = object
        .as_object_mut()
        .expect("observed object fixture is an object");
    for (name, value) in [("parent_id", parent_id), ("entity", entity), ("text", text)] {
        if let Some(value) = value {
            fields.insert(name.to_owned(), serde_json::Value::String(value.to_owned()));
        }
    }
    object
}

fn fixture_runtime_artifact_fingerprint() -> arcweft_core::effect::RuntimeArtifactFingerprint {
    arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
        .expect("fixture runtime artifact fingerprint is non-zero")
}

fn flow_id(value: &str) -> FlowRuntimeId {
    FlowRuntimeId::from_runtime_target_value(value).expect("test flow ID is valid")
}

fn agent_entry_id(agent_id: &str) -> EntryRuntimeId {
    EntryRuntimeId::from_source_entity_body(&format!("entry.{agent_id}"))
        .expect("test Agent entry ID is valid")
}

const STRING_TY: u8 = 1;
const U32_TY: u8 = 2;
const U64_TY: u8 = 3;
const BOOL_TY: u8 = 4;
const DURATION_TY: u8 = 5;
const CAPTURE_TARGET_TY: u8 = 6;
const CAPTURE_REFERENCE_TY: u8 = 7;
const RESOURCE_TY: u8 = 8;
const RESOURCE_BODY_TY: u8 = 9;
const ENTITY_METADATA_TY: u8 = 10;
const PROJECT_NEIGHBORHOOD_TY: u8 = 11;
const OBSERVATION_TY: u8 = 12;
const PROBE_BOOL_TY: u8 = 13;
const PREDICATE_TY: u8 = 14;
const CAPTURE_RESULT_TY: u8 = 15;
const RESOURCE_RESULT_TY: u8 = 16;
const ENTITY_METADATA_RESULT_TY: u8 = 17;
const PROJECT_NEIGHBORHOOD_RESULT_TY: u8 = 18;
const OBSERVATION_RESULT_TY: u8 = 19;
const AGENT_VALUE_TY: u8 = 20;
const BINARY_BODY_TY: u8 = 21;
const CAPTURE_REFERENCE_PAYLOAD_TY: u8 = 22;
const RESOURCE_PAYLOAD_TY: u8 = 23;
const ENTITY_METADATA_PAYLOAD_TY: u8 = 24;
const PROJECT_NEIGHBORHOOD_PAYLOAD_TY: u8 = 25;
const OBSERVATION_PAYLOAD_TY: u8 = 26;
const STRING_PAYLOAD_TY: u8 = 27;
const AGENT_VALUE_PAYLOAD_TY: u8 = 28;
const BINARY_BODY_PAYLOAD_TY: u8 = 29;

fn controller_type(marker: u8) -> RuntimeSemanticTypeId {
    controller_checked_type(marker).semantic_identity_digest()
}

fn controller_checked_type(marker: u8) -> RuntimeCheckedType {
    let agent = |kind| {
        RuntimeCheckedType::Agent(
            arcweft_core::plan::RuntimeAgentTypeProjection::try_leaf(kind)
                .expect("fixture Agent leaf has no Probe result"),
        )
    };
    match marker {
        STRING_TY => RuntimeCheckedType::String,
        U32_TY => RuntimeCheckedType::Unsigned(arcweft_core::value::RuntimeUnsignedIntWidth::U32),
        U64_TY => RuntimeCheckedType::Unsigned(arcweft_core::value::RuntimeUnsignedIntWidth::U64),
        BOOL_TY => RuntimeCheckedType::Bool,
        DURATION_TY => RuntimeCheckedType::Duration,
        CAPTURE_TARGET_TY => agent(RuntimeAgentOperationalType::CaptureTarget),
        CAPTURE_REFERENCE_TY => agent(RuntimeAgentOperationalType::CaptureReference),
        RESOURCE_TY => agent(RuntimeAgentOperationalType::Resource),
        RESOURCE_BODY_TY => controller_resource_body_checked_type(),
        ENTITY_METADATA_TY => agent(RuntimeAgentOperationalType::EntityMetadata),
        PROJECT_NEIGHBORHOOD_TY => agent(RuntimeAgentOperationalType::ProjectGraphNeighborhood),
        OBSERVATION_TY => agent(RuntimeAgentOperationalType::Observation),
        PROBE_BOOL_TY => {
            RuntimeCheckedType::Agent(arcweft_core::plan::RuntimeAgentTypeProjection::Probe(
                Box::new(RuntimeCheckedType::Bool),
            ))
        }
        PREDICATE_TY => agent(RuntimeAgentOperationalType::Predicate),
        CAPTURE_RESULT_TY => RuntimeCheckedType::Result {
            ok: Box::new(controller_checked_type(CAPTURE_REFERENCE_TY)),
            error: Box::new(RuntimeCheckedType::String),
        },
        RESOURCE_RESULT_TY => RuntimeCheckedType::Result {
            ok: Box::new(controller_checked_type(RESOURCE_TY)),
            error: Box::new(RuntimeCheckedType::String),
        },
        ENTITY_METADATA_RESULT_TY => RuntimeCheckedType::Result {
            ok: Box::new(controller_checked_type(ENTITY_METADATA_TY)),
            error: Box::new(RuntimeCheckedType::String),
        },
        PROJECT_NEIGHBORHOOD_RESULT_TY => RuntimeCheckedType::Result {
            ok: Box::new(controller_checked_type(PROJECT_NEIGHBORHOOD_TY)),
            error: Box::new(RuntimeCheckedType::String),
        },
        OBSERVATION_RESULT_TY => RuntimeCheckedType::Result {
            ok: Box::new(controller_checked_type(OBSERVATION_TY)),
            error: Box::new(RuntimeCheckedType::String),
        },
        AGENT_VALUE_TY => RuntimeCheckedType::AgentValue,
        BINARY_BODY_TY => agent(RuntimeAgentOperationalType::BinaryResourceBody),
        CAPTURE_REFERENCE_PAYLOAD_TY => {
            RuntimeCheckedType::Tuple(vec![controller_checked_type(CAPTURE_REFERENCE_TY)])
        }
        RESOURCE_PAYLOAD_TY => {
            RuntimeCheckedType::Tuple(vec![controller_checked_type(RESOURCE_TY)])
        }
        ENTITY_METADATA_PAYLOAD_TY => {
            RuntimeCheckedType::Tuple(vec![controller_checked_type(ENTITY_METADATA_TY)])
        }
        PROJECT_NEIGHBORHOOD_PAYLOAD_TY => {
            RuntimeCheckedType::Tuple(vec![controller_checked_type(PROJECT_NEIGHBORHOOD_TY)])
        }
        OBSERVATION_PAYLOAD_TY => {
            RuntimeCheckedType::Tuple(vec![controller_checked_type(OBSERVATION_TY)])
        }
        STRING_PAYLOAD_TY => RuntimeCheckedType::Tuple(vec![RuntimeCheckedType::String]),
        AGENT_VALUE_PAYLOAD_TY => RuntimeCheckedType::Tuple(vec![RuntimeCheckedType::AgentValue]),
        BINARY_BODY_PAYLOAD_TY => {
            RuntimeCheckedType::Tuple(vec![agent(RuntimeAgentOperationalType::BinaryResourceBody)])
        }
        _ => panic!("unknown controller fixture type marker {marker}"),
    }
}

fn controller_expr(ty: u8, kind: RuntimeExprSeedKind) -> RuntimeExprSeed {
    RuntimeExprSeed::new(controller_type(ty), kind)
}

fn controller_agent_types() -> [RuntimePlanTypeSeed; 29] {
    [
        RuntimePlanTypeSeed::new(
            controller_type(STRING_TY),
            RuntimePlanTypeProjection::String,
        ),
        RuntimePlanTypeSeed::new(
            controller_type(U32_TY),
            RuntimePlanTypeProjection::Unsigned(arcweft_core::value::RuntimeUnsignedIntWidth::U32),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(U64_TY),
            RuntimePlanTypeProjection::Unsigned(arcweft_core::value::RuntimeUnsignedIntWidth::U64),
        ),
        RuntimePlanTypeSeed::new(controller_type(BOOL_TY), RuntimePlanTypeProjection::Bool),
        RuntimePlanTypeSeed::new(
            controller_type(DURATION_TY),
            RuntimePlanTypeProjection::Duration,
        ),
        RuntimePlanTypeSeed::new(
            controller_type(CAPTURE_TARGET_TY),
            RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::CaptureTarget),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(CAPTURE_REFERENCE_TY),
            RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::CaptureReference),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(RESOURCE_TY),
            RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::Resource),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(RESOURCE_BODY_TY),
            RuntimePlanTypeProjection::BuiltinVariant {
                owner: RuntimeBuiltinVariantIdentity::AgentResourceBody,
                cases: vec![
                    Some(controller_type(AGENT_VALUE_PAYLOAD_TY)),
                    Some(controller_type(STRING_PAYLOAD_TY)),
                    Some(controller_type(BINARY_BODY_PAYLOAD_TY)),
                ]
                .into_boxed_slice(),
            },
        ),
        RuntimePlanTypeSeed::new(
            controller_type(ENTITY_METADATA_TY),
            RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::EntityMetadata),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(PROJECT_NEIGHBORHOOD_TY),
            RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::ProjectGraphNeighborhood),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(OBSERVATION_TY),
            RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::Observation),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(PROBE_BOOL_TY),
            RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::Probe(controller_type(
                BOOL_TY,
            ))),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(PREDICATE_TY),
            RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::Predicate),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(CAPTURE_REFERENCE_PAYLOAD_TY),
            RuntimePlanTypeProjection::Tuple(
                vec![controller_type(CAPTURE_REFERENCE_TY)].into_boxed_slice(),
            ),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(RESOURCE_PAYLOAD_TY),
            RuntimePlanTypeProjection::Tuple(vec![controller_type(RESOURCE_TY)].into_boxed_slice()),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(ENTITY_METADATA_PAYLOAD_TY),
            RuntimePlanTypeProjection::Tuple(
                vec![controller_type(ENTITY_METADATA_TY)].into_boxed_slice(),
            ),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(PROJECT_NEIGHBORHOOD_PAYLOAD_TY),
            RuntimePlanTypeProjection::Tuple(
                vec![controller_type(PROJECT_NEIGHBORHOOD_TY)].into_boxed_slice(),
            ),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(OBSERVATION_PAYLOAD_TY),
            RuntimePlanTypeProjection::Tuple(
                vec![controller_type(OBSERVATION_TY)].into_boxed_slice(),
            ),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(STRING_PAYLOAD_TY),
            RuntimePlanTypeProjection::Tuple(vec![controller_type(STRING_TY)].into_boxed_slice()),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(CAPTURE_RESULT_TY),
            RuntimePlanTypeProjection::Result {
                value: controller_type(CAPTURE_REFERENCE_TY),
                error: controller_type(STRING_TY),
                value_payload: controller_type(CAPTURE_REFERENCE_PAYLOAD_TY),
                error_payload: controller_type(STRING_PAYLOAD_TY),
            },
        ),
        RuntimePlanTypeSeed::new(
            controller_type(RESOURCE_RESULT_TY),
            RuntimePlanTypeProjection::Result {
                value: controller_type(RESOURCE_TY),
                error: controller_type(STRING_TY),
                value_payload: controller_type(RESOURCE_PAYLOAD_TY),
                error_payload: controller_type(STRING_PAYLOAD_TY),
            },
        ),
        RuntimePlanTypeSeed::new(
            controller_type(ENTITY_METADATA_RESULT_TY),
            RuntimePlanTypeProjection::Result {
                value: controller_type(ENTITY_METADATA_TY),
                error: controller_type(STRING_TY),
                value_payload: controller_type(ENTITY_METADATA_PAYLOAD_TY),
                error_payload: controller_type(STRING_PAYLOAD_TY),
            },
        ),
        RuntimePlanTypeSeed::new(
            controller_type(PROJECT_NEIGHBORHOOD_RESULT_TY),
            RuntimePlanTypeProjection::Result {
                value: controller_type(PROJECT_NEIGHBORHOOD_TY),
                error: controller_type(STRING_TY),
                value_payload: controller_type(PROJECT_NEIGHBORHOOD_PAYLOAD_TY),
                error_payload: controller_type(STRING_PAYLOAD_TY),
            },
        ),
        RuntimePlanTypeSeed::new(
            controller_type(OBSERVATION_RESULT_TY),
            RuntimePlanTypeProjection::Result {
                value: controller_type(OBSERVATION_TY),
                error: controller_type(STRING_TY),
                value_payload: controller_type(OBSERVATION_PAYLOAD_TY),
                error_payload: controller_type(STRING_PAYLOAD_TY),
            },
        ),
        RuntimePlanTypeSeed::new(
            controller_type(AGENT_VALUE_TY),
            RuntimePlanTypeProjection::AgentValue,
        ),
        RuntimePlanTypeSeed::new(
            controller_type(BINARY_BODY_TY),
            RuntimePlanTypeProjection::Agent(RuntimeAgentTypeProjection::BinaryResourceBody),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(AGENT_VALUE_PAYLOAD_TY),
            RuntimePlanTypeProjection::Tuple(
                vec![controller_type(AGENT_VALUE_TY)].into_boxed_slice(),
            ),
        ),
        RuntimePlanTypeSeed::new(
            controller_type(BINARY_BODY_PAYLOAD_TY),
            RuntimePlanTypeProjection::Tuple(
                vec![controller_type(BINARY_BODY_TY)].into_boxed_slice(),
            ),
        ),
    ]
}

fn response_binding_pattern(
    ty: u8,
    local: arcweft_core::plan::RuntimeLocalSeedId,
) -> RuntimePatternSeed {
    RuntimePatternSeed::new(
        controller_type(ty),
        RuntimePatternSeedKind::Bind {
            mutable: false,
            local,
        },
    )
}

fn response_payload_type(response_ty: u8) -> u8 {
    match response_ty {
        CAPTURE_REFERENCE_TY => CAPTURE_REFERENCE_PAYLOAD_TY,
        RESOURCE_TY => RESOURCE_PAYLOAD_TY,
        ENTITY_METADATA_TY => ENTITY_METADATA_PAYLOAD_TY,
        PROJECT_NEIGHBORHOOD_TY => PROJECT_NEIGHBORHOOD_PAYLOAD_TY,
        OBSERVATION_TY => OBSERVATION_PAYLOAD_TY,
        _ => panic!("fixture response type {response_ty} has no Result payload type"),
    }
}

fn response_result_binding_pattern(
    result_ty: u8,
    response_ty: u8,
    local: arcweft_core::plan::RuntimeLocalSeedId,
) -> RuntimePatternSeed {
    RuntimePatternSeed::new(
        controller_type(result_ty),
        RuntimePatternSeedKind::Variant {
            ordinal: 0,
            payload: Some(Box::new(RuntimePatternSeed::new(
                controller_type(response_payload_type(response_ty)),
                RuntimePatternSeedKind::Tuple(Box::new([response_binding_pattern(
                    response_ty,
                    local,
                )])),
            ))),
        },
    )
}

fn response_need_type(response_result_ty: u8) -> RuntimeSemanticTypeId {
    RuntimeSemanticTypeId::from_bytes([response_result_ty.wrapping_add(64); 32])
}

fn admit_response_and_need_locals(
    builder: &mut RuntimePlanBuilder,
    response_ty: u8,
    response_result_ty: u8,
) -> (
    arcweft_core::plan::RuntimeLocalSeedId,
    arcweft_core::plan::RuntimeLocalSeedId,
) {
    let need_ty = response_need_type(response_result_ty);
    let locals = builder
        .admit_type_batch(
            controller_agent_types()
                .into_iter()
                .chain([RuntimePlanTypeSeed::new(
                    need_ty,
                    RuntimePlanTypeProjection::Need(controller_type(response_result_ty)),
                )]),
            [
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source(
                        "arcweft-agent-runner.fixture.tests.admit_response_and_need_locals.binding_a",
                    ),
                    controller_type(response_ty),
                ),
                RuntimeLocalDeclarationSeed::new(
                    manual_local_source(
                        "arcweft-agent-runner.fixture.tests.admit_response_and_need_locals.binding_b",
                    ),
                    need_ty,
                ),
            ],
        )
        .expect("response and Need locals admit");
    (locals.local_ids()[0].clone(), locals.local_ids()[1].clone())
}

fn agent_need_producer(
    response_result_ty: u8,
    operation: String,
    request_args: Vec<RuntimeHostArgumentSeed>,
) -> (NeedProducerTaskPlan, Vec<RuntimeHostArgumentSeed>) {
    let mut argument_names = Vec::with_capacity(request_args.len());
    let mut argument_types = Vec::with_capacity(request_args.len());
    let mut arguments = Vec::with_capacity(request_args.len());
    for argument in request_args {
        let (name, value) = match &argument {
            RuntimeHostArgumentSeed::Positional(_, value) => (None, value),
            RuntimeHostArgumentSeed::Named(_, argument) => {
                (Some(argument.name.clone()), &argument.value)
            }
            RuntimeHostArgumentSeed::Spread(..) => {
                panic!("Agent Need producer fixtures do not use spread arguments")
            }
        };
        argument_types.push(value.ty());
        argument_names.push(name);
        arguments.push(argument);
    }

    let contract_bytes = [response_result_ty; 32];
    let contract = HostCallContractDigest::from_bytes(contract_bytes);
    let plan = NeedProducerTaskPlan::try_new(
        NeedProducerContractDigest::from_bytes(contract_bytes),
        NeedProducerSiteDigest::from_bytes([response_result_ty.wrapping_add(32); 32]),
        NeedProducerRequestProjection::ExternCapability {
            capability: HostCapabilityId("agent".to_owned()),
            operation,
            contract,
            argument_names: argument_names.into_boxed_slice(),
        },
        argument_types.into_boxed_slice(),
        controller_type(response_result_ty),
        TaskPolicy::AlwaysStart,
        HostRestartPolicy::MustBeQuiescent,
        TaskClass::Background,
        TaskPriority(0),
        CancelScopeId("flow".to_owned()),
    )
    .expect("Agent Need producer plan admits");
    (plan, arguments)
}

fn agent_controller_program_seed(
    flow: RuntimeFlowSeed,
    controller_flow: FlowRuntimeId,
    agent_id: &str,
    budget: AgentBudget,
) -> AwbcProgram {
    let entry = agent_entry_id(agent_id);
    let binding = EntryBindingIdentity::from_bytes([1; 32]);
    let contract = CallableContractHash::from_bytes([2; 32]);
    let policy = AgentPolicyHash::from_bytes([3; 32]);
    let controller = RuntimeCallableRole {
        callable: RuntimeCallableId::try_new(format!("test::crate.{agent_id}"))
            .expect("test controller identity is valid"),
        contract,
    };
    let mut builder = RuntimePlanBuilder::new();
    builder
        .admit_type_batch(controller_agent_types(), [])
        .expect("controller signature types admit");
    builder
        .push_flow_seed(flow)
        .expect("test controller flow admits");
    builder
        .push_entry(RuntimeEntrySpec {
            id: entry,
            kind: RuntimeEntryKind::Agent,
            binding,
            target: RuntimeEntryTarget::Controller(controller_flow.clone()),
            roles: RuntimeEntryRoles::Agent(Box::new(RuntimeAgentEntryRoles {
                binding,
                controller: controller.clone(),
                policy,
                budget,
            })),
        })
        .expect("test Agent entry admits");
    builder
        .push_callable_executable_seed(RuntimeCallableExecutableSeed {
            callable: controller.callable.clone(),
            contract,
            code: RuntimeCallableExecutableSeedCode::ControllerFlow(controller_flow.clone()),
        })
        .expect("test Agent callable executable admits");
    builder
        .push_flow_schema(RuntimeFlowSchema {
            flow: controller_flow.clone(),
            parameters: Vec::new(),
        })
        .expect("test Agent flow schema admits");
    builder
        .push_flow_executable(RuntimeFlowExecutable {
            flow: controller_flow,
            contract: FlowContractHash::from_bytes(*contract.as_bytes()),
            controller: Some(controller),
        })
        .expect("test Agent flow executable admits");
    let plan = builder.finish().expect("test Agent controller plan seals");
    plan.verify()
        .expect("Agent controller runtime plan verifies");
    let dialogue_content = DialogueContentCatalog::new();
    AwbcLowerer::for_entry(
        &plan,
        &dialogue_content,
        "test.arcw",
        &agent_entry_id(agent_id),
    )
    .lower()
    .expect("Agent controller lowers to Product AWBC")
    .program
}

fn agent_controller_program_with_builder(
    mut builder: RuntimePlanBuilder,
    flow: RuntimeFlowSeed,
    controller_flow: FlowRuntimeId,
    agent_id: &str,
    budget: AgentBudget,
) -> AwbcProgram {
    let entry = agent_entry_id(agent_id);
    let binding = EntryBindingIdentity::from_bytes([1; 32]);
    let contract = CallableContractHash::from_bytes([2; 32]);
    let policy = AgentPolicyHash::from_bytes([3; 32]);
    let controller = RuntimeCallableRole {
        callable: RuntimeCallableId::try_new(format!("test::crate.{agent_id}"))
            .expect("test controller identity is valid"),
        contract,
    };
    builder
        .admit_type_batch(controller_agent_types(), [])
        .expect("controller signature types admit");
    builder
        .push_flow_seed(flow)
        .expect("test Agent controller flow admits");
    builder
        .push_entry(RuntimeEntrySpec {
            id: entry,
            kind: RuntimeEntryKind::Agent,
            binding,
            target: RuntimeEntryTarget::Controller(controller_flow.clone()),
            roles: RuntimeEntryRoles::Agent(Box::new(RuntimeAgentEntryRoles {
                binding,
                controller: controller.clone(),
                policy,
                budget,
            })),
        })
        .expect("test Agent entry admits");
    builder
        .push_callable_executable_seed(RuntimeCallableExecutableSeed {
            callable: controller.callable.clone(),
            contract,
            code: RuntimeCallableExecutableSeedCode::ControllerFlow(controller_flow.clone()),
        })
        .expect("test Agent callable executable admits");
    builder
        .push_flow_schema(RuntimeFlowSchema {
            flow: controller_flow.clone(),
            parameters: Vec::new(),
        })
        .expect("test Agent flow schema admits");
    builder
        .push_flow_executable(RuntimeFlowExecutable {
            flow: controller_flow,
            contract: FlowContractHash::from_bytes(*contract.as_bytes()),
            controller: Some(controller),
        })
        .expect("test Agent flow executable admits");
    let plan = builder.finish().expect("test Agent controller plan seals");
    plan.verify()
        .expect("Agent controller runtime plan verifies");
    let dialogue_content = DialogueContentCatalog::new();
    AwbcLowerer::for_entry(
        &plan,
        &dialogue_content,
        "test.arcw",
        &agent_entry_id(agent_id),
    )
    .lower()
    .expect("Agent controller lowers to Product AWBC")
    .program
}

#[derive(Default)]
struct TestSession {
    observations: Vec<ObservationEnvelope>,
}

struct MetadataSession {
    project_entities: Vec<RequiredEntity>,
    project_graph: AgentProjectGraph,
}

#[derive(Default)]
struct RecordingDebugSink {
    events: Vec<DebugEvent>,
}

fn graph_symbol_id(value: &str) -> AgentProjectGraphSymbolId {
    AgentProjectGraphSymbolId::new(value).expect("test graph symbol ID is valid")
}

fn project_neighbors_test_graph() -> AgentProjectGraph {
    AgentProjectGraph {
        symbols: vec![
            AgentProjectGraphSymbol {
                symbol_id: graph_symbol_id("project:summary"),
                public_id: None,
                qualified_name: Some("project".to_owned()),
                kind: "project_summary".to_owned(),
                semantic_hash: None,
                flow_control: None,
                project_summary: Some(AgentProjectGraphSummary {
                    entity_count: 1,
                    agent_action_count: 0,
                    project_callable_count: 0,
                    relation_count: 1,
                    dependency_edge_count: 0,
                    dynamic_control_flow_count: 1,
                    debug_query_count: 0,
                    entity_kind_counts: BTreeMap::from([("flow".to_owned(), 1)]),
                    relation_kind_counts: BTreeMap::from([("flow_goto".to_owned(), 1)]),
                    dependency_edge_kind_counts: BTreeMap::new(),
                }),
                summary: "Project".to_owned(),
            },
            AgentProjectGraphSymbol {
                symbol_id: graph_symbol_id("project:entity:flow.opening"),
                public_id: Some(PublicId::new("flow.opening").expect("valid id")),
                qualified_name: None,
                kind: "flow".to_owned(),
                semantic_hash: Some("hir:flow:flow.opening:_".to_owned()),
                flow_control: Some(AgentProjectFlowControlSummary {
                    has_dynamic_control: true,
                    static_goto_count: 1,
                    dynamic_goto_count: 1,
                    branch_count: 0,
                    loop_count: 0,
                    await_count: 0,
                    thread_count: 0,
                    select_branch_count: 0,
                }),
                project_summary: None,
                summary: "Opening flow".to_owned(),
            },
        ],
        edges: vec![AgentProjectGraphEdge {
            from_symbol_id: graph_symbol_id("project:summary"),
            to_symbol_id: graph_symbol_id("project:entity:flow.opening"),
            edge_kind: "contains_entity".to_owned(),
        }],
    }
}

impl DebugEventSink for RecordingDebugSink {
    type Error = Infallible;

    fn append(&mut self, event: &DebugEvent) -> Result<(), Self::Error> {
        self.events.push(event.clone());
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

impl AgentSession for TestSession {
    type Error = Infallible;

    fn info(&mut self) -> Result<AgentSessionInfo, Self::Error> {
        Ok(AgentSessionInfo {
            session_id: "session.test".to_owned(),
            program_hash: "hash".to_owned(),
            project_entities: Vec::new(),
            project_graph: AgentProjectGraph::default(),
            profile: None,
            capabilities: Vec::new(),
        })
    }

    fn observe(&mut self, _request: ObserveRequest) -> Result<ObservationEnvelope, Self::Error> {
        Ok(self.observations.remove(0))
    }

    fn act(&mut self, _action: AgentAction) -> Result<ActionResult, Self::Error> {
        Ok(ActionResult {
            accepted: true,
            before_tick: 1,
            after_tick: 2,
            before_state_hash: "a".to_owned(),
            after_state_hash: "b".to_owned(),
        })
    }

    fn capture(&mut self, _request: CaptureRequest) -> Result<CaptureResult, Self::Error> {
        Ok(CaptureResult {
            uri: AgentResourceUri::new("agent://capture/test").expect("valid uri"),
            content_hash: "hash".to_owned(),
            media_type: "image/png".to_owned(),
            byte_len: 4,
        })
    }

    fn read_resource(&mut self, uri: &str) -> Result<AgentResource, Self::Error> {
        Ok(AgentResource {
            uri: AgentResourceUri::new(uri).expect("test resource URI is nonempty"),
            kind: AgentResourceKind::ObservationLatest,
            mime_type: "application/json".to_owned(),
            hash: "resource.hash".to_owned(),
            image: None,
            body: AgentResourceBody::Json(serde_json::json!({ "uri": uri })),
        })
    }

    fn step_frames(&mut self, _count: u32) -> Result<ObservationEnvelope, Self::Error> {
        Ok(self.observations.remove(0))
    }
}

impl AgentSession for MetadataSession {
    type Error = Infallible;

    fn info(&mut self) -> Result<AgentSessionInfo, Self::Error> {
        Ok(AgentSessionInfo {
            session_id: "session.metadata".to_owned(),
            program_hash: "hash".to_owned(),
            project_entities: self.project_entities.clone(),
            project_graph: self.project_graph.clone(),
            profile: None,
            capabilities: vec!["debug.read".to_owned()],
        })
    }

    fn observe(&mut self, _request: ObserveRequest) -> Result<ObservationEnvelope, Self::Error> {
        unreachable!("metadata session only serves AgentSessionInfo")
    }

    fn act(&mut self, _action: AgentAction) -> Result<ActionResult, Self::Error> {
        unreachable!("metadata session only serves AgentSessionInfo")
    }

    fn capture(&mut self, _request: CaptureRequest) -> Result<CaptureResult, Self::Error> {
        unreachable!("metadata session only serves AgentSessionInfo")
    }

    fn read_resource(&mut self, _uri: &str) -> Result<AgentResource, Self::Error> {
        unreachable!("metadata session only serves AgentSessionInfo")
    }

    fn step_frames(&mut self, _count: u32) -> Result<ObservationEnvelope, Self::Error> {
        unreachable!("metadata session only serves AgentSessionInfo")
    }
}

fn observation(tick: u64, ready: bool) -> ObservationEnvelope {
    ObservationEnvelope {
        tick,
        frame_id: format!("frame.{tick}"),
        state_hash: format!("state.{tick}"),
        render_hash: format!("render.{tick}"),
        actions: Vec::new(),
        signals: BTreeMap::from([("signal.ready".to_owned(), AgentValue::Bool(ready))]),
        payload: serde_json::json!({"objects": []}),
    }
}

#[test]
fn capture_format_parser_accepts_only_raster_formats() {
    assert_eq!(
        parse_capture_format(".png").expect("png is accepted"),
        CaptureFormat::Png
    );
    assert_eq!(
        parse_capture_format(".raw_rgba").expect("raw rgba is accepted"),
        CaptureFormat::RawRgba
    );
    assert_eq!(
        parse_capture_format(".raw").expect("raw shorthand is accepted"),
        CaptureFormat::RawRgba
    );

    assert!(parse_capture_format(".svg").is_err());
}

fn observation_with_signal(
    tick: u64,
    signal: &'static str,
    value: AgentValue,
) -> ObservationEnvelope {
    ObservationEnvelope {
        tick,
        frame_id: format!("frame.{tick}"),
        state_hash: format!("state.{tick}"),
        render_hash: format!("render.{tick}"),
        actions: Vec::new(),
        signals: BTreeMap::from([(signal.to_owned(), value)]),
        payload: serde_json::json!({"objects": []}),
    }
}

fn observation_with_action_target(
    tick: u64,
    target: &'static str,
    enabled: bool,
) -> ObservationEnvelope {
    ObservationEnvelope {
        tick,
        frame_id: format!("frame.{tick}"),
        state_hash: format!("state.{tick}"),
        render_hash: format!("render.{tick}"),
        actions: vec![AgentActionTarget {
            id: format!("action.select_choice.{target}"),
            target: target.to_owned(),
            action: AgentActionKind::SelectChoice,
            kind: AgentActionDispatch::Semantic,
            enabled,
        }],
        signals: BTreeMap::new(),
        payload: serde_json::json!({"objects": []}),
    }
}

#[test]
fn replay_agent_session_replays_recorded_host_responses_in_order() {
    let observation = observation(7, true);
    let action = ActionResult {
        accepted: true,
        before_tick: 7,
        after_tick: 8,
        before_state_hash: "state.7".to_owned(),
        after_state_hash: "state.8".to_owned(),
    };
    let capture = CaptureResult {
        uri: AgentResourceUri::new("agent://capture/replay").expect("valid capture uri"),
        content_hash: "blake3:capture".to_owned(),
        media_type: "image/png".to_owned(),
        byte_len: 12,
    };
    let resource = AgentResource {
        uri: AgentResourceUri::new("agent://resource/replay")
            .expect("test resource URI is nonempty"),
        kind: AgentResourceKind::ObservationLatest,
        mime_type: "application/json".to_owned(),
        hash: "state.replay".to_owned(),
        image: None,
        body: AgentResourceBody::Json(serde_json::json!({ "ok": true })),
    };
    let mut session = ReplayAgentSession::from_trace_records(vec![
        replay_trace_record(AgentTraceKind::RunStarted, 0, serde_json::json!({})),
        replay_trace_record(
            AgentTraceKind::ObservationReceived,
            1,
            serde_json::to_value(&observation).expect("observation serializes"),
        ),
        replay_trace_record(
            AgentTraceKind::ActionCompleted,
            2,
            serde_json::to_value(&action).expect("action result serializes"),
        ),
        replay_trace_record(
            AgentTraceKind::CaptureStored,
            3,
            serde_json::to_value(&capture).expect("capture result serializes"),
        ),
        replay_trace_record(
            AgentTraceKind::ResourceReadCompleted,
            4,
            serde_json::to_value(&resource).expect("resource serializes"),
        ),
        replay_trace_record(AgentTraceKind::RunFinished, 5, serde_json::json!({})),
    ]);

    assert_eq!(
        session.info().expect("replay info").session_id,
        "session.test"
    );
    assert_eq!(
        session
            .observe(ObserveRequest::default())
            .expect("replay observe"),
        observation
    );
    assert_eq!(
        session
            .act(AgentAction::AdvanceText)
            .expect("replay action"),
        action
    );
    assert_eq!(
        session
            .capture(CaptureRequest {
                target: CaptureTarget::Viewport,
                format: CaptureFormat::Png,
                capture_kind: "color".to_owned(),
                name: "viewport".to_owned(),
            })
            .expect("replay capture"),
        capture
    );
    assert_eq!(
        session
            .read_resource("agent://resource/replay")
            .expect("replay resource read"),
        resource
    );
}

#[test]
fn replay_agent_session_rejects_out_of_order_host_response() {
    let action = ActionResult {
        accepted: true,
        before_tick: 1,
        after_tick: 2,
        before_state_hash: "state.1".to_owned(),
        after_state_hash: "state.2".to_owned(),
    };
    let mut session = ReplayAgentSession::from_trace_records(vec![replay_trace_record(
        AgentTraceKind::ActionCompleted,
        9,
        serde_json::to_value(action).expect("action result serializes"),
    )]);

    assert_eq!(
        session.observe(ObserveRequest::default()),
        Err(ReplayAgentSessionError::UnexpectedRecordKind {
            expected: AgentTraceKind::ObservationReceived,
            found: AgentTraceKind::ActionCompleted,
            sequence: 9,
        })
    );
}

fn replay_trace_record(
    kind: AgentTraceKind,
    sequence: u64,
    payload: serde_json::Value,
) -> AgentTraceRecord {
    AgentTraceRecord {
        schema_version: 1,
        run_id: AgentRunId::new("run.replay").expect("valid run id"),
        session_id: Some(SessionId::new("session.test").expect("valid session id")),
        sequence,
        tick: None,
        kind,
        payload_hash: StableHash::new(format!("payload.{sequence}")).expect("valid hash"),
        payload,
        blob_refs: Vec::new(),
    }
}

fn observe_checkpoint_program() -> AwbcProgram {
    let flow = flow_id("agent.observe_smoke");
    agent_controller_program_seed(
        RuntimeFlowSeed::new(
            flow.clone(),
            arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                    [61; 32],
                ),
                None,
                Box::new([]),
                controller_type(STRING_TY),
                arcweft_core::plan::RuntimeEffectSet::empty(),
            ),
            arcweft_core::plan::RuntimeExecutableBodySeed {
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::Effect(arcweft_core::plan::RuntimeLineEffectSeed::Static(
                        LineEffectRequest::Call(RuntimeCall {
                            callee: "observe".to_owned(),
                            args: vec!["include_objects = true".to_owned()],
                        }),
                    )),
                    RuntimeFlowOpSeed::Effect(arcweft_core::plan::RuntimeLineEffectSeed::Static(
                        LineEffectRequest::Call(RuntimeCall {
                            callee: "checkpoint".to_owned(),
                            args: vec!["\"after-observe\"".to_owned()],
                        }),
                    )),
                    RuntimeFlowOpSeed::Return("done".to_owned()),
                ])
                .into_boxed_slice(),
            },
        ),
        flow,
        "agent.observe_smoke",
        AgentBudget::default(),
    )
}

fn runtime_assertion_program() -> AwbcProgram {
    let flow = flow_id("agent.runtime_assertion");
    agent_controller_program_seed(
        RuntimeFlowSeed::new(
            flow.clone(),
            arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                    [61; 32],
                ),
                None,
                Box::new([]),
                controller_type(STRING_TY),
                arcweft_core::plan::RuntimeEffectSet::empty(),
            ),
            arcweft_core::plan::RuntimeExecutableBodySeed {
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::Effect(arcweft_core::plan::RuntimeLineEffectSeed::Static(
                        LineEffectRequest::Assert(RuntimeAssertion::new(
                            RuntimeAssertionGuardId::try_from_bytes([0x61; 16])
                                .expect("fixture runtime assertion guard"),
                            "ready".to_owned(),
                            "runtime condition failed".to_owned(),
                            RuntimeAssertionProfile::Always,
                        )),
                    )),
                    RuntimeFlowOpSeed::Return("done".to_owned()),
                ])
                .into_boxed_slice(),
            },
        ),
        flow,
        "agent.runtime_assertion",
        AgentBudget::default(),
    )
}

fn observe_checkpoint_bundle() -> ArcweftBundle {
    let program = observe_checkpoint_program();
    agent_controller_test_bundle(
        &program,
        "agent.observe_smoke",
        "agent.observe_smoke.awfagent",
        "fn observe_smoke() -> Result<Unit, AgentError> effects { agent.observe, debug.record } { observe() }\nentry agent @entry.agent.observe_smoke { controller = observe_smoke }",
        &["agent.observe", "debug.record"],
        AgentBudget::default(),
    )
}

fn capture_binding_bundle_with_budget(budget: AgentBudget) -> ArcweftBundle {
    agent_controller_test_bundle(
        &capture_binding_program_with_budget(budget),
        "agent.capture_binding",
        "agent.capture_binding.awfagent",
        "fn capture_binding() -> Result<Unit, AgentError> effects { agent.capture } { let shot = try capture(viewport()) }\nentry agent @entry.agent.capture_binding { controller = capture_binding }",
        &["agent.capture"],
        budget,
    )
}

fn agent_controller_test_bundle(
    program: &AwbcProgram,
    agent_id: &str,
    source_label: &str,
    source_text: &str,
    effects: &[&str],
    budget: AgentBudget,
) -> ArcweftBundle {
    let [entry] = program.entries.as_slice() else {
        panic!("test Agent artifact has exactly one entry");
    };
    assert_eq!(entry.runtime_id, agent_entry_id(agent_id));
    let AwbcEntryTarget::Function {
        function: controller,
    } = &entry.target
    else {
        panic!("test Agent entry targets a controller function");
    };
    let roles = entry.roles.agent().expect("test Agent roles exist");
    let flow_executable = program
        .flow_executables
        .iter()
        .find(|executable| executable.function == *controller)
        .expect("test Agent controller has Flow metadata");
    let dialogue_content = DialogueContentCatalog::new();
    let declared_effects = effects
        .iter()
        .copied()
        .map(EffectCapability::new)
        .collect::<Vec<_>>();
    let verified_effects = VerifiedEffectSummary::new(
        1,
        declared_effects.clone(),
        declared_effects.clone(),
        StableHash::new(format!("blake3:test-effects-{agent_id}")).expect("valid effect hash"),
    );
    ArcweftBundle::try_new(
        BundleManifest {
            profile_id: None,
            profile_kind: None,
            entry: Some(format!("entry.{agent_id}")),
            adapter: None,
            locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
            adapter_manifest_ids: Vec::new(),
            required_host_calls: Vec::new(),
            runtime: BundleRuntimeBinding {
                artifact_fingerprint: fixture_runtime_artifact_fingerprint(),
                entry_flow: Some(flow_executable.metadata.flow.public_label().into_string()),
            },
        },
        source_map(source_label, source_text),
        program.clone(),
        dialogue_content,
    )
    .expect("standard dialogue source joins source map")
    .with_agent_manifest(AgentArtifactManifest {
        schema_version: 1,
        bundle_kind: AgentBundleKind::AgentController,
        entry_id: PublicId::new(format!("entry.{agent_id}")).expect("valid entry id"),
        controller_id: CallableId::new(roles.controller.callable.as_str())
            .expect("valid controller id"),
        entry_binding_hash: StableHash::from_blake3_bytes(*entry.binding.as_bytes()),
        controller_contract_hash: StableHash::from_blake3_bytes(
            *roles.controller.contract.as_bytes(),
        ),
        policy_hash: StableHash::from_blake3_bytes(*roles.policy.as_bytes()),
        source_hash: StableHash::new("blake3:test").expect("valid source hash"),
        compiler_version: "test".to_owned(),
        project_binding: ProjectBinding {
            program_hash: StableHash::new("program-test").expect("valid program hash"),
            mode: ProjectBindingMode::Compatible,
            required_entities: Vec::new(),
        },
        declared_effects,
        verified_effects,
        budget,
        debug_map_hash: None,
    })
}

fn source_map(label: &str, text: &str) -> SourceMapSection {
    let document = SourceDocument::try_new(
        SourceDocumentId::try_new(label).expect("source ID"),
        SourceName::path(label),
        text,
    )
    .expect("source document");
    SourceMapSection::try_from_documents(&[&document]).expect("source map")
}

fn capture_binding_program() -> AwbcProgram {
    capture_binding_program_with_budget(AgentBudget::default())
}

fn capture_binding_program_with_budget(budget: AgentBudget) -> AwbcProgram {
    let mut builder = RuntimePlanBuilder::new();
    let (shot, need) =
        admit_response_and_need_locals(&mut builder, CAPTURE_REFERENCE_TY, CAPTURE_RESULT_TY);
    let need_ty = response_need_type(CAPTURE_RESULT_TY);
    let (producer_plan, producer_arguments) = agent_need_producer(
        CAPTURE_RESULT_TY,
        "capture".to_owned(),
        vec![RuntimeHostArgumentSeed::Positional(
            arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity([42; 32]),
            controller_expr(
                CAPTURE_TARGET_TY,
                RuntimeExprSeedKind::Agent(
                    arcweft_core::plan::RuntimeAgentExprSeed::CaptureViewport,
                ),
            ),
        )],
    );
    let flow = flow_id("agent.capture_binding");
    let task_coordinate = builder
        .task_plan_construction()
        .reserve_original_source()
        .unwrap();
    agent_controller_program_with_builder(
        builder,
        RuntimeFlowSeed::new(
            flow.clone(),
            arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                    [61; 32],
                ),
                None,
                Box::new([]),
                controller_type(STRING_TY),
                arcweft_core::plan::RuntimeEffectSet::empty(),
            ),
            arcweft_core::plan::RuntimeExecutableBodySeed {
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::StartNeedProducer {
                        binding: RuntimePatternSeed::new(
                            need_ty,
                            RuntimePatternSeedKind::Bind {
                                mutable: false,
                                local: need.clone(),
                            },
                        ),
                        target: RuntimeNeedProducerStartTargetSeed {
                            task_plan: task_coordinate.clone(),
                            plan: producer_plan,
                            arguments: producer_arguments,
                        },
                    },
                    RuntimeFlowOpSeed::Await {
                        binding: Some(response_result_binding_pattern(
                            CAPTURE_RESULT_TY,
                            CAPTURE_REFERENCE_TY,
                            shot.clone(),
                        )),
                        target: RuntimeAwaitTargetSeed {
                            source: RuntimeExprSeed::new(
                                need_ty,
                                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                    need,
                                    RuntimeLocalReadMode::Move,
                                )),
                            ),
                        },
                        observers: Vec::new(),
                    },
                    RuntimeFlowOpSeed::ReturnExpr(controller_expr(
                        STRING_TY,
                        RuntimeExprSeedKind::Field {
                            target: Box::new(controller_expr(
                                CAPTURE_REFERENCE_TY,
                                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                    shot,
                                    RuntimeLocalReadMode::Move,
                                )),
                            ))
                            .into(),
                            field: RuntimeFieldProjectionSeed::Agent(
                                RuntimeAgentField::CaptureReferenceUri,
                            ),
                        },
                    )),
                ])
                .into_boxed_slice(),
            },
        ),
        flow,
        "agent.capture_binding",
        budget,
    )
}

fn read_resource_binding_program() -> AwbcProgram {
    let mut builder = RuntimePlanBuilder::new();
    let (resource, need) =
        admit_response_and_need_locals(&mut builder, RESOURCE_TY, RESOURCE_RESULT_TY);
    let need_ty = response_need_type(RESOURCE_RESULT_TY);
    let (producer_plan, producer_arguments) = agent_need_producer(
        RESOURCE_RESULT_TY,
        "read_resource".to_owned(),
        vec![RuntimeHostArgumentSeed::Positional(
            arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity([42; 32]),
            controller_expr(
                STRING_TY,
                RuntimeExprSeedKind::Value(RuntimeValue::String(
                    "agent://resource/test".to_owned(),
                )),
            ),
        )],
    );
    let flow = flow_id("agent.read_resource_binding");
    let task_coordinate = builder
        .task_plan_construction()
        .reserve_original_source()
        .unwrap();
    agent_controller_program_with_builder(
        builder,
        RuntimeFlowSeed::new(
            flow.clone(),
            arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                    [61; 32],
                ),
                None,
                Box::new([]),
                controller_type(RESOURCE_BODY_TY),
                arcweft_core::plan::RuntimeEffectSet::empty(),
            ),
            arcweft_core::plan::RuntimeExecutableBodySeed {
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::StartNeedProducer {
                        binding: RuntimePatternSeed::new(
                            need_ty,
                            RuntimePatternSeedKind::Bind {
                                mutable: false,
                                local: need.clone(),
                            },
                        ),
                        target: RuntimeNeedProducerStartTargetSeed {
                            task_plan: task_coordinate.clone(),
                            plan: producer_plan,
                            arguments: producer_arguments,
                        },
                    },
                    RuntimeFlowOpSeed::Await {
                        binding: Some(response_result_binding_pattern(
                            RESOURCE_RESULT_TY,
                            RESOURCE_TY,
                            resource.clone(),
                        )),
                        target: RuntimeAwaitTargetSeed {
                            source: RuntimeExprSeed::new(
                                need_ty,
                                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                    need,
                                    RuntimeLocalReadMode::Move,
                                )),
                            ),
                        },
                        observers: Vec::new(),
                    },
                    RuntimeFlowOpSeed::ReturnExpr(controller_expr(
                        RESOURCE_BODY_TY,
                        RuntimeExprSeedKind::Field {
                            target: Box::new(controller_expr(
                                RESOURCE_TY,
                                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                    resource,
                                    RuntimeLocalReadMode::Move,
                                )),
                            ))
                            .into(),
                            field: RuntimeFieldProjectionSeed::Agent(
                                RuntimeAgentField::ResourceBody,
                            ),
                        },
                    )),
                ])
                .into_boxed_slice(),
            },
        ),
        flow,
        "agent.read_resource_binding",
        AgentBudget::default(),
    )
}

struct SingleResponseFieldRequest {
    flow: FlowRuntimeId,
    agent_id: &'static str,
    response_ty: u8,
    response_result_ty: u8,
    result_ty: u8,
    field: RuntimeAgentField,
    operation: &'static str,
    args: Vec<RuntimeHostArgumentSeed>,
}

fn single_response_field_program(request: SingleResponseFieldRequest) -> AwbcProgram {
    let SingleResponseFieldRequest {
        flow,
        agent_id,
        response_ty,
        response_result_ty,
        result_ty,
        field,
        operation,
        args,
    } = request;
    let mut builder = RuntimePlanBuilder::new();
    let (response, need) =
        admit_response_and_need_locals(&mut builder, response_ty, response_result_ty);
    let need_ty = response_need_type(response_result_ty);
    let (producer_plan, producer_arguments) =
        agent_need_producer(response_result_ty, operation.to_owned(), args);
    let task_coordinate = builder
        .task_plan_construction()
        .reserve_original_source()
        .unwrap();
    agent_controller_program_with_builder(
        builder,
        RuntimeFlowSeed::new(
            flow.clone(),
            arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                    [61; 32],
                ),
                None,
                Box::new([]),
                controller_type(result_ty),
                arcweft_core::plan::RuntimeEffectSet::empty(),
            ),
            arcweft_core::plan::RuntimeExecutableBodySeed {
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::StartNeedProducer {
                        binding: RuntimePatternSeed::new(
                            need_ty,
                            RuntimePatternSeedKind::Bind {
                                mutable: false,
                                local: need.clone(),
                            },
                        ),
                        target: RuntimeNeedProducerStartTargetSeed {
                            task_plan: task_coordinate.clone(),
                            plan: producer_plan,
                            arguments: producer_arguments,
                        },
                    },
                    RuntimeFlowOpSeed::Await {
                        binding: Some(response_result_binding_pattern(
                            response_result_ty,
                            response_ty,
                            response.clone(),
                        )),
                        target: RuntimeAwaitTargetSeed {
                            source: RuntimeExprSeed::new(
                                need_ty,
                                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                    need,
                                    RuntimeLocalReadMode::Move,
                                )),
                            ),
                        },
                        observers: Vec::new(),
                    },
                    RuntimeFlowOpSeed::ReturnExpr(controller_expr(
                        result_ty,
                        RuntimeExprSeedKind::Field {
                            target: Box::new(controller_expr(
                                response_ty,
                                RuntimeExprSeedKind::Local(RuntimeLocalReadSeed::new(
                                    response,
                                    RuntimeLocalReadMode::Move,
                                )),
                            ))
                            .into(),
                            field: RuntimeFieldProjectionSeed::Agent(field),
                        },
                    )),
                ])
                .into_boxed_slice(),
            },
        ),
        flow,
        agent_id,
        AgentBudget::default(),
    )
}

fn direct_observe_program() -> AwbcProgram {
    let mut builder = RuntimePlanBuilder::new();
    let locals = builder
        .admit_type_batch(
            controller_agent_types(),
            [RuntimeLocalDeclarationSeed::new(
                manual_local_source(
                    "arcweft-agent-runner.fixture.tests.direct_observe_program.binding_a",
                ),
                controller_type(OBSERVATION_TY),
            )],
        )
        .expect("controller types admit");
    let observation = locals.local_ids()[0].clone();
    let flow = flow_id("agent.direct_observe");
    let task_coordinate = builder
        .task_plan_construction()
        .reserve_original_source()
        .unwrap();
    agent_controller_program_with_builder(
        builder,
        RuntimeFlowSeed::new(
            flow.clone(),
            arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                    [61; 32],
                ),
                None,
                Box::new([]),
                controller_type(STRING_TY),
                arcweft_core::plan::RuntimeEffectSet::empty(),
            ),
            arcweft_core::plan::RuntimeExecutableBodySeed {
                effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                ops: (vec![
                    RuntimeFlowOpSeed::HostCall {
                        binding: Some(response_result_binding_pattern(
                            OBSERVATION_RESULT_TY,
                            OBSERVATION_TY,
                            observation,
                        )),
                        target: RuntimeHostCallTargetSeed {
                            producer: arcweft_core::task::HostCallProducerDefinition {
                                contract:
                                    arcweft_core::task::NeedProducerContractDigest::from_bytes(
                                        [1; 32],
                                    ),
                                plan: task_coordinate.clone(),
                                site: arcweft_core::task::NeedProducerSiteDigest::from_bytes(
                                    [3; 32],
                                ),
                            },
                            public_id: "agent.observe".to_owned(),
                            capability: "agent".to_owned(),
                            operation: "observe".to_owned(),
                            contract: None,
                            args: Vec::new(),
                            result: controller_type(OBSERVATION_RESULT_TY),
                            mode: RuntimeHostCallMode::Suspend,
                            deterministic: false,
                        },
                    },
                    RuntimeFlowOpSeed::ReturnExpr(controller_expr(
                        STRING_TY,
                        RuntimeExprSeedKind::Value(RuntimeValue::String("resumed".to_owned())),
                    )),
                ])
                .into_boxed_slice(),
            },
        ),
        flow,
        "agent.direct_observe",
        AgentBudget::default(),
    )
}

fn entity_metadata_binding_program() -> AwbcProgram {
    single_response_field_program(SingleResponseFieldRequest {
        flow: flow_id("agent.entity_metadata_binding"),
        agent_id: "agent.entity_metadata_binding",
        response_ty: ENTITY_METADATA_TY,
        response_result_ty: ENTITY_METADATA_RESULT_TY,
        result_ty: STRING_TY,
        field: RuntimeAgentField::EntityMetadataSemanticHash,
        operation: "entity_meta",
        args: vec![RuntimeHostArgumentSeed::Positional(
            arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity([42; 32]),
            controller_expr(
                STRING_TY,
                RuntimeExprSeedKind::Value(RuntimeValue::String("flow.opening".to_owned())),
            ),
        )],
    })
}

fn project_neighbors_binding_program() -> AwbcProgram {
    single_response_field_program(SingleResponseFieldRequest {
        flow: flow_id("agent.project_neighbors_binding"),
        agent_id: "agent.project_neighbors_binding",
        response_ty: PROJECT_NEIGHBORHOOD_TY,
        response_result_ty: PROJECT_NEIGHBORHOOD_RESULT_TY,
        result_ty: U32_TY,
        field: RuntimeAgentField::ProjectGraphNeighborhoodEdgeCount,
        operation: "project_neighbors",
        args: vec![
            RuntimeHostArgumentSeed::Positional(
                arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity([42; 32]),
                controller_expr(
                    STRING_TY,
                    RuntimeExprSeedKind::Value(RuntimeValue::String(
                        "project:entity:flow.opening".to_owned(),
                    )),
                ),
            ),
            RuntimeHostArgumentSeed::Named(
                arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity([42; 32]),
                arcweft_core::task::NamedHostArg {
                    name: "depth".to_owned(),
                    value: controller_expr(
                        U32_TY,
                        RuntimeExprSeedKind::Value(RuntimeValue::u32(1)),
                    ),
                },
            ),
        ],
    })
}

fn wait_binding_program() -> AwbcProgram {
    let predicate = controller_expr(
        PREDICATE_TY,
        RuntimeExprSeedKind::Agent(arcweft_core::plan::RuntimeAgentExprSeed::PredicateCompare {
            probe: Box::new(controller_expr(
                PROBE_BOOL_TY,
                RuntimeExprSeedKind::Agent(arcweft_core::plan::RuntimeAgentExprSeed::ProbeSignal {
                    target: Box::new(controller_expr(
                        STRING_TY,
                        RuntimeExprSeedKind::Value(RuntimeValue::String("signal.ready".to_owned())),
                    )),
                }),
            )),
            op: RuntimeAgentCompareOp::Eq,
            value: Box::new(controller_expr(
                BOOL_TY,
                RuntimeExprSeedKind::Value(RuntimeValue::Bool(true)),
            )),
        }),
    );
    single_response_field_program(SingleResponseFieldRequest {
        flow: flow_id("agent.wait_binding"),
        agent_id: "agent.wait_binding",
        response_ty: OBSERVATION_TY,
        response_result_ty: OBSERVATION_RESULT_TY,
        result_ty: U64_TY,
        field: RuntimeAgentField::ObservationTick,
        operation: "wait",
        args: vec![
            RuntimeHostArgumentSeed::Positional(
                arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity([42; 32]),
                predicate,
            ),
            RuntimeHostArgumentSeed::Named(
                arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity([42; 32]),
                arcweft_core::task::NamedHostArg {
                    name: "timeout".to_owned(),
                    value: controller_expr(
                        DURATION_TY,
                        RuntimeExprSeedKind::Value(RuntimeValue::Duration(
                            LogicalDuration::from_nanos(5_000_000),
                        )),
                    ),
                },
            ),
            RuntimeHostArgumentSeed::Named(
                arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity([42; 32]),
                arcweft_core::task::NamedHostArg {
                    name: "stable_frames".to_owned(),
                    value: controller_expr(
                        U32_TY,
                        RuntimeExprSeedKind::Value(RuntimeValue::u32(2)),
                    ),
                },
            ),
            RuntimeHostArgumentSeed::Named(
                arcweft_core::task::RuntimeRequestRoleIdentity::from_accepted_identity([42; 32]),
                arcweft_core::task::NamedHostArg {
                    name: "poll_frames".to_owned(),
                    value: controller_expr(
                        U32_TY,
                        RuntimeExprSeedKind::Value(RuntimeValue::u32(1)),
                    ),
                },
            ),
        ],
    })
}

#[test]
fn wait_requires_stable_predicate_matches() {
    let session = TestSession {
        observations: vec![
            observation(1, false),
            observation(2, true),
            observation(3, true),
        ],
    };
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::Observe]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let report = runner
        .handle_host_request(AgentHostRequest::Wait(Box::new(
            WaitRequest::try_new(
                Predicate::Compare {
                    probe: Probe::Signal {
                        target: PublicId::new("signal.ready").expect("valid public id"),
                    },
                    op: CompareOp::Eq,
                    value: Box::new(AgentValue::Bool(true)),
                },
                5,
                2,
                1,
            )
            .unwrap(),
        )))
        .expect("wait succeeds");

    assert!(matches!(
        report.response,
        AgentHostResponse::Observation(observation) if observation.tick == 3
    ));
}

#[test]
fn wait_matches_entity_probe_only_against_typed_entity_observation() {
    let session = TestSession {
        observations: vec![
            observation_with_signal(
                1,
                "signal.current_flow",
                AgentValue::String("flow.opening".to_owned()),
            ),
            observation_with_signal(
                2,
                "signal.current_flow",
                AgentValue::Entity(PublicId::new("flow.opening").unwrap()),
            ),
        ],
    };
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::Observe]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let report = runner
        .handle_host_request(AgentHostRequest::Wait(Box::new(
            WaitRequest::try_new(
                Predicate::Compare {
                    probe: Probe::Signal {
                        target: PublicId::new("signal.current_flow").expect("valid public id"),
                    },
                    op: CompareOp::Eq,
                    value: Box::new(AgentValue::Entity(
                        PublicId::new("flow.opening").expect("valid public id"),
                    )),
                },
                5,
                1,
                1,
            )
            .unwrap(),
        )))
        .expect("wait succeeds");

    assert!(matches!(
        report.response,
        AgentHostResponse::Observation(observation) if observation.tick == 2
    ));
}

#[test]
fn wait_matches_enabled_action_target_predicate() {
    let session = TestSession {
        observations: vec![
            observation_with_action_target(1, "choice.opening.listen", false),
            observation_with_action_target(2, "choice.opening.listen", true),
        ],
    };
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::Observe]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let report = runner
        .handle_host_request(AgentHostRequest::Wait(Box::new(
            WaitRequest::try_new(
                Predicate::ActionEnabled {
                    target: PublicId::new("choice.opening.listen").expect("valid public id"),
                },
                5,
                1,
                1,
            )
            .unwrap(),
        )))
        .expect("wait succeeds when target action becomes enabled");

    assert!(matches!(
        report.response,
        AgentHostResponse::Observation(observation) if observation.tick == 2
    ));
}

#[test]
fn effect_form_wait_call_lowers_to_host_wait_request() {
    let request = agent_host_request_from_call(&RuntimeCall {
        callee: "wait".to_owned(),
        args: vec![
            "signal(@signal.current_flow).eq(@flow.opening)".to_owned(),
            "timeout = 5s".to_owned(),
            "stable_frames = 2u32".to_owned(),
            "poll_frames = 1u32".to_owned(),
        ],
    })
    .expect("effect-form wait lowers");

    let AgentHostRequest::Wait(request) = request else {
        panic!("expected wait host request");
    };
    assert_eq!(request.timeout_millis.get(), 5_000);
    assert_eq!(request.stable_frames.get(), 2);
    assert_eq!(request.poll_frames.get(), 1);
    assert!(matches!(
        request.predicate,
        Predicate::Compare {
            probe: Probe::Signal { ref target },
            op: CompareOp::Eq,
            ref value,
        } if target.as_str() == "signal.current_flow"
            && matches!(
                value.as_ref(),
                AgentValue::Entity(value) if value.as_str() == "flow.opening"
        )
    ));
}

#[test]
fn wait_rejects_zero_arguments_and_rounds_durations_up_without_overflow() {
    use crate::runtime_value::runtime_duration_millis;
    for options in [
        vec!["timeout = 0ms"],
        vec!["timeout = 5s", "stable_frames = 0u32"],
        vec!["timeout = 5s", "poll_frames = 0u32"],
    ] {
        let mut args = vec!["signal(@signal.current_flow).eq(@flow.opening)".to_owned()];
        args.extend(options.into_iter().map(str::to_owned));
        let error = agent_host_request_from_call(&RuntimeCall {
            callee: "wait".to_owned(),
            args,
        })
        .unwrap_err();
        assert_eq!(
            error.kind(),
            AgentHostRequestAdmissionErrorKind::InvalidArguments
        );
    }
    for (nanos, millis) in [
        (0, 0),
        (1, 1),
        (1_000_000, 1),
        (1_000_001, 2),
        (u64::MAX, 18_446_744_073_710),
    ] {
        let value = RuntimeValue::Duration(LogicalDuration::from_nanos(nanos));
        assert_eq!(runtime_duration_millis(&value).unwrap(), millis);
    }
}

#[test]
fn effect_form_wait_call_lowers_action_enabled_predicate() {
    let request = agent_host_request_from_call(&RuntimeCall {
        callee: "wait".to_owned(),
        args: vec![
            "action_enabled(@choice.opening.listen)".to_owned(),
            "timeout = 5s".to_owned(),
        ],
    })
    .expect("effect-form action-enabled wait lowers");

    let AgentHostRequest::Wait(request) = request else {
        panic!("expected wait host request");
    };
    assert!(matches!(
        request.predicate,
        Predicate::ActionEnabled { ref target } if target.as_str() == "choice.opening.listen"
    ));
}

#[test]
fn effect_form_observe_defaults_to_object_payloads() {
    let request = agent_host_request_from_call(&RuntimeCall {
        callee: "observe".to_owned(),
        args: Vec::new(),
    })
    .expect("effect-form observe lowers");

    let AgentHostRequest::Observe(request) = request else {
        panic!("expected observe host request");
    };
    assert!(request.include_objects);
    assert!(!request.include_images);
    assert!(!request.include_logs);
}

#[test]
fn checkpoint_requires_an_explicit_name_on_both_controller_routes() {
    let effect_error = agent_host_request_from_call(&RuntimeCall {
        callee: "checkpoint".to_owned(),
        args: Vec::new(),
    })
    .expect_err("effect checkpoint without a name is rejected");
    assert_eq!(
        effect_error.kind(),
        AgentHostRequestAdmissionErrorKind::MissingArgument
    );

    let task_error = agent_host_request_from_task(&HostTaskRequest::Custom {
        capability: HostCapabilityId("agent".to_owned()),
        operation: "checkpoint".to_owned(),
        args: Vec::new(),
        named_args: Vec::new(),
        manifest_contract: None,
    })
    .expect_err("task checkpoint without a name is rejected");
    assert_eq!(
        task_error.kind(),
        AgentHostRequestAdmissionErrorKind::MissingArgument
    );
}

#[test]
fn disabled_rag_service_rejects_instead_of_fabricating_an_empty_context() {
    let error = DisabledRagService
        .query(RagRequest {
            query: "why?".to_owned(),
            roots: Vec::new(),
            graph_depth: 1,
            limit: 8,
        })
        .expect_err("disabled retrieval is a typed failure");

    assert_eq!(error, crate::session::DisabledRagServiceError);
}

#[test]
fn runtime_value_json_projection_rejects_non_finite_numbers() {
    let error = runtime_value_to_json(&RuntimeValue::F64(f64::NAN))
        .expect_err("non-finite JSON numbers are rejected");

    assert_eq!(
        error.kind(),
        AgentRuntimeValueSerializationErrorKind::NonFiniteNumber
    );
    assert_eq!(error.path(), "$runtime");

    let error = runtime_value_to_json(&RuntimeValue::Seq(RuntimeSeq::Dense(DenseSeq::F64(
        DenseSeqStorage::new(vec![f64::INFINITY]),
    ))))
    .expect_err("nested dense non-finite numbers are rejected before serde can emit null");
    assert_eq!(
        error.kind(),
        AgentRuntimeValueSerializationErrorKind::NonFiniteNumber
    );
    assert_eq!(error.path(), "$runtime.values[0]");
}

#[test]
fn runtime_value_json_projection_rejects_program_bound_data_shape_witness() {
    let value_type = RuntimeSemanticTypeId::from_bytes([191; 32]);
    let shape_type = RuntimeSemanticTypeId::from_bytes([192; 32]);
    let program = AwbcProgram {
        runtime_types: vec![
            AwbcRuntimeType::new(value_type, AwbcRuntimeTypeShape::Bool),
            AwbcRuntimeType::new(
                shape_type,
                AwbcRuntimeTypeShape::Agent(AwbcAgentTypeShape::DataShape(AwbcTypeId(0))),
            ),
        ],
        ..AwbcProgram::default()
    };
    let owner = RuntimeProgramOwner::Awbc(std::sync::Arc::new(program));
    let witness =
        RuntimeDataShape::bind(owner, shape_type).expect("program row binds a DataShape witness");

    let error = runtime_value_to_json(&RuntimeValue::Agent(RuntimeAgentValue::DataShape(witness)))
        .expect_err("program-bound DataShape witnesses cannot become Agent JSON");

    assert_eq!(
        error.kind(),
        AgentRuntimeValueSerializationErrorKind::InvalidRuntimeState
    );
    assert_eq!(error.path(), "$runtime");
}

#[test]
fn effect_form_advance_text_call_lowers_to_host_action() {
    let request = agent_host_request_from_call(&RuntimeCall {
        callee: "advance_text".to_owned(),
        args: Vec::new(),
    })
    .expect("effect-form advance_text lowers");

    assert!(matches!(
        request,
        AgentHostRequest::Act(action) if matches!(*action, AgentAction::AdvanceText)
    ));
}

#[test]
fn effect_form_invoke_call_lowers_to_host_action() {
    let request = agent_host_request_from_call(&RuntimeCall {
        callee: "invoke".to_owned(),
        args: vec![
            "@activity.inventory".to_owned(),
            ".open".to_owned(),
            r#"{ label = "main", index = 7u32, focused = true }"#.to_owned(),
        ],
    })
    .expect("effect-form invoke lowers");

    let AgentHostRequest::Act(action) = request else {
        panic!("expected action host request");
    };
    let AgentAction::Invoke(invoke) = *action else {
        panic!("expected invoke action");
    };
    assert_eq!(invoke.target.as_str(), "activity.inventory");
    assert_eq!(invoke.action, "open");
    assert_eq!(
        invoke.args.get("label"),
        Some(&AgentValue::String("main".to_owned()))
    );
    assert_eq!(invoke.args.get("index"), Some(&AgentValue::U64(7)));
    assert_eq!(invoke.args.get("focused"), Some(&AgentValue::Bool(true)));
}

#[test]
fn effect_form_pointer_click_lowers_to_physical_action() {
    let request = agent_host_request_from_call(&RuntimeCall {
        callee: "pointer.click".to_owned(),
        args: vec![
            "viewport_point(12u32, 34u32)".to_owned(),
            "button = .secondary".to_owned(),
        ],
    })
    .expect("effect-form pointer.click lowers");

    let AgentHostRequest::Act(action) = request else {
        panic!("expected action host request");
    };
    assert!(matches!(
        *action,
        AgentAction::PointerClick {
            x: 12,
            y: 34,
            button: PointerButton::Secondary
        }
    ));
}

#[test]
fn physical_pointer_click_requires_runtime_policy_grant() {
    let request = AgentHostRequest::Act(Box::new(AgentAction::PointerClick {
        x: 12,
        y: 34,
        button: PointerButton::Primary,
    }));
    let mut denied = AgentRunner::new(
        TestSession::default(),
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::Act]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let error = denied
        .handle_host_request(request.clone())
        .expect_err("physical action is denied without physical policy");
    assert!(matches!(
        error,
        AgentRunError::PolicyDenied("agent.act.physical")
    ));

    let mut granted = AgentRunner::new(
        TestSession::default(),
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::ActPhysical]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let report = granted
        .handle_host_request(request)
        .expect("physical policy allows pointer.click host action");
    assert!(matches!(report.response, AgentHostResponse::Action(_)));
}

#[test]
fn custom_task_attach_records_runtime_resource_payload() {
    let request = HostTaskRequest::Custom {
        capability: arcweft_core::task::HostCapabilityId("agent".to_owned()),
        operation: "attach".to_owned(),
        args: vec![RuntimePayload::new(
            RuntimeValue::try_record(vec![
                runtime_field(
                    "uri",
                    RuntimeValue::String(
                        "arcweft://session/cli/observation/latest.json".to_owned(),
                    ),
                ),
                runtime_field(
                    "kind",
                    RuntimeValue::String("observation_latest".to_owned()),
                ),
            ])
            .expect("test record fields are unique"),
        )],
        named_args: Vec::new(),
        manifest_contract: None,
    };
    let request = agent_host_request_from_task(&request).expect("attach task lowers");
    let mut runner = AgentRunner::new(
        TestSession::default(),
        RecordingDebugSink::default(),
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::DebugRecord]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let report = runner
        .handle_host_request(request)
        .expect("debug record policy allows attach");

    assert!(matches!(report.response, AgentHostResponse::Unit));
    assert!(
        runner
            .debug_mut()
            .events
            .iter()
            .any(|event| event.payload["attachment"]["uri"]
                == "arcweft://session/cli/observation/latest.json")
    );
}

#[test]
fn observation_payload_exposes_action_targets_for_contains_checks() {
    let response = AgentHostResponse::Observation(Box::new(ObservationEnvelope {
        tick: 7,
        frame_id: "frame.7".to_owned(),
        state_hash: "state.7".to_owned(),
        render_hash: "render.7".to_owned(),
        actions: vec![AgentActionTarget {
            id: "action.select_choice.choice.opening.listen".to_owned(),
            target: "choice.opening.listen".to_owned(),
            action: AgentActionKind::SelectChoice,
            kind: AgentActionDispatch::Semantic,
            enabled: true,
        }],
        signals: BTreeMap::new(),
        payload: serde_json::json!({"objects": []}),
    }));

    let RuntimeValue::Record(fields) = runtime_payload_from_response(&response)
        .expect("observation action targets pass typed admission")
        .0
    else {
        panic!("observation payload is a record");
    };
    let RuntimeValue::Seq(actions) =
        &runtime_record_get(&fields, "actions").expect("actions field exists")
    else {
        panic!("actions field is a sequence");
    };

    assert_eq!(actions.len(), 1);
    assert!(matches!(
        actions.value_at(0),
        RuntimeValue::Agent(arcweft_core::value::RuntimeAgentValue::ActionTarget(target))
            if target.target().as_str() == "choice.opening.listen"
    ));
}

#[test]
fn observation_payload_rejects_invalid_action_target_identity() {
    let response = AgentHostResponse::Observation(Box::new(ObservationEnvelope {
        tick: 7,
        frame_id: "frame.7".to_owned(),
        state_hash: "state.7".to_owned(),
        render_hash: "render.7".to_owned(),
        actions: vec![AgentActionTarget {
            id: String::new(),
            target: "choice.opening.listen".to_owned(),
            action: AgentActionKind::SelectChoice,
            kind: AgentActionDispatch::Semantic,
            enabled: true,
        }],
        signals: BTreeMap::new(),
        payload: serde_json::json!({"objects": []}),
    }));

    assert!(matches!(
        runtime_payload_from_response(&response),
        Err(AgentHostResponseAdmissionError::InvalidIdentity { path, .. })
            if path == "observation.actions[0].id"
    ));
}

#[test]
fn observation_payload_exposes_observed_objects_for_visual_regression_scripts() {
    let response = AgentHostResponse::Observation(Box::new(ObservationEnvelope {
        tick: 8,
        frame_id: "frame.8".to_owned(),
        state_hash: "state.8".to_owned(),
        render_hash: "render.8".to_owned(),
        actions: Vec::new(),
        signals: BTreeMap::new(),
        payload: serde_json::json!({
            "objects": [observed_object_payload_fixture(
                "object.dialogue.0.0",
                Some("object.dialogue.0"),
                Some("dialogue.main"),
                Some("Hello")
            )]
        }),
    }));

    let RuntimeValue::Record(fields) = runtime_payload_from_response(&response)
        .expect("observed objects pass typed admission")
        .0
    else {
        panic!("observation payload is a record");
    };
    let RuntimeValue::Seq(objects) =
        &runtime_record_get(&fields, "objects").expect("objects field exists")
    else {
        panic!("objects field is a sequence");
    };
    let RuntimeValue::Record(object_fields) = objects.value_at(0) else {
        panic!("object is a record");
    };
    let RuntimeValue::Record(bbox_fields) =
        runtime_record_get(&object_fields, "bbox").expect("bbox field exists")
    else {
        panic!("bbox field is a record");
    };

    assert_eq!(
        runtime_record_get(&object_fields, "role"),
        Ok(&RuntimeValue::String("dialogue_view".to_owned()))
    );
    assert_eq!(
        runtime_record_get(&object_fields, "parent_id")
            .ok()
            .and_then(runtime_option_some),
        Some(&RuntimeValue::String("object.dialogue.0".to_owned()))
    );
    assert_eq!(
        runtime_record_get(&object_fields, "entity")
            .ok()
            .and_then(runtime_option_some),
        Some(&RuntimeValue::String("dialogue.main".to_owned()))
    );
    assert_eq!(
        runtime_record_get(&object_fields, "text")
            .ok()
            .and_then(runtime_option_some),
        Some(&RuntimeValue::String("Hello".to_owned()))
    );
    assert_eq!(
        runtime_record_get(bbox_fields, "width"),
        Ok(&RuntimeValue::u32(752))
    );
    assert_eq!(
        runtime_record_get(bbox_fields, "height"),
        Ok(&RuntimeValue::u32(168))
    );
}

#[test]
fn observed_object_options_distinguish_absent_from_explicit_empty() {
    let response = AgentHostResponse::Observation(Box::new(ObservationEnvelope {
        tick: 9,
        frame_id: "frame.9".to_owned(),
        state_hash: "state.9".to_owned(),
        render_hash: "render.9".to_owned(),
        actions: Vec::new(),
        signals: BTreeMap::new(),
        payload: serde_json::json!({
            "objects": [
                observed_object_payload_fixture("object.absent", None, None, None),
                observed_object_payload_fixture("object.empty", Some(""), Some(""), Some(""))
            ]
        }),
    }));

    let RuntimeValue::Record(fields) = runtime_payload_from_response(&response)
        .expect("observed objects pass typed admission")
        .0
    else {
        panic!("observation payload is a record");
    };
    let RuntimeValue::Seq(objects) =
        runtime_record_get(&fields, "objects").expect("objects field exists")
    else {
        panic!("objects field is a sequence");
    };
    let RuntimeValue::Record(absent) = objects.value_at(0) else {
        panic!("absent fixture is a record");
    };
    let RuntimeValue::Record(explicit_empty) = objects.value_at(1) else {
        panic!("explicit-empty fixture is a record");
    };

    for field in ["parent_id", "entity", "text"] {
        assert!(runtime_option_is_none(
            runtime_record_get(&absent, field).expect("optional field exists")
        ));
        assert_eq!(
            runtime_record_get(&explicit_empty, field)
                .ok()
                .and_then(runtime_option_some),
            Some(&RuntimeValue::String(String::new()))
        );
    }
}

#[test]
fn effect_form_wait_call_lowers_composite_predicate() {
    let request = agent_host_request_from_call(&RuntimeCall {
        callee: "wait".to_owned(),
        args: vec![
            "all(exists(signal(@signal.ready)), not(metric(@metric.fps).lt(30.0f32)))".to_owned(),
            "timeout = 5s".to_owned(),
        ],
    })
    .expect("effect-form composite wait lowers");

    let AgentHostRequest::Wait(request) = request else {
        panic!("expected wait host request");
    };
    assert!(
        matches!(request.predicate, Predicate::All { ref predicates } if predicates.len() == 2)
    );
}

#[test]
fn effect_form_wait_rejects_empty_composite_predicates() {
    for predicate in [
        "any()",
        "any(,)",
        "any(exists(signal(@signal.ready)),)",
        "all()",
        "all(exists(signal(@signal.ready)),)",
    ] {
        let error = agent_host_request_from_call(&RuntimeCall {
            callee: "wait".to_owned(),
            args: vec![predicate.to_owned(), "timeout = 1ms".to_owned()],
        })
        .expect_err("empty composite predicate arguments are rejected");
        assert_eq!(
            error.kind(),
            AgentHostRequestAdmissionErrorKind::InvalidArguments
        );
    }
}

#[test]
fn wait_matches_composite_float_predicate() {
    let session = TestSession {
        observations: vec![ObservationEnvelope {
            tick: 1,
            frame_id: "frame.1".to_owned(),
            state_hash: "state.1".to_owned(),
            render_hash: "render.1".to_owned(),
            actions: Vec::new(),
            signals: BTreeMap::from([
                ("signal.ready".to_owned(), AgentValue::Bool(true)),
                ("metric.fps".to_owned(), AgentValue::F64(60.0)),
            ]),
            payload: serde_json::json!({"objects": []}),
        }],
    };
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::Observe]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let report = runner
        .handle_host_request(AgentHostRequest::Wait(Box::new(
            WaitRequest::try_new(
                Predicate::try_all(vec![
                    Predicate::Exists {
                        probe: Probe::Signal {
                            target: PublicId::new("signal.ready").expect("valid public id"),
                        },
                    },
                    Predicate::Not {
                        predicate: Box::new(Predicate::Compare {
                            probe: Probe::Metric {
                                target: PublicId::new("metric.fps").expect("valid public id"),
                            },
                            op: CompareOp::Less,
                            value: Box::new(AgentValue::F64(30.0)),
                        }),
                    },
                ])
                .expect("non-empty predicate collection"),
                5,
                1,
                1,
            )
            .unwrap(),
        )))
        .expect("composite wait succeeds");

    assert!(matches!(
        report.response,
        AgentHostResponse::Observation(observation) if observation.tick == 1
    ));
}

#[test]
fn wait_matches_state_and_observation_field_predicates() {
    let session = TestSession {
        observations: vec![ObservationEnvelope {
            tick: 2,
            frame_id: "frame.2".to_owned(),
            state_hash: "state.2".to_owned(),
            render_hash: "render.2".to_owned(),
            actions: Vec::new(),
            signals: BTreeMap::new(),
            payload: serde_json::json!({
                "objects": [],
                "state": {
                    "route.phase": "opening"
                }
            }),
        }],
    };
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let report = runner
        .handle_host_request(AgentHostRequest::Wait(Box::new(
            WaitRequest::try_new(
                Predicate::try_all(vec![
                    Predicate::Compare {
                        probe: Probe::StatePath {
                            path: DebugStatePath::new("route.phase").expect("valid state path"),
                        },
                        op: CompareOp::Eq,
                        value: Box::new(AgentValue::String("opening".to_owned())),
                    },
                    Predicate::Compare {
                        probe: Probe::ObservationField {
                            path: ObservationFieldPath::new("tick")
                                .expect("valid observation field path"),
                        },
                        op: CompareOp::GreaterOrEqual,
                        value: Box::new(AgentValue::I64(2)),
                    },
                ])
                .expect("non-empty predicate collection"),
                5,
                1,
                1,
            )
            .unwrap(),
        )))
        .expect("state and observation wait succeeds");

    assert!(matches!(
        report.response,
        AgentHostResponse::Observation(observation) if observation.tick == 2
    ));
}

#[test]
fn wait_matches_diagnostics_has_error_predicate() {
    let session = TestSession {
        observations: vec![
            ObservationEnvelope {
                tick: 1,
                frame_id: "frame.1".to_owned(),
                state_hash: "state.1".to_owned(),
                render_hash: "render.1".to_owned(),
                actions: Vec::new(),
                signals: BTreeMap::new(),
                payload: serde_json::json!({
                    "objects": [],
                    "diagnostics": [
                        { "severity": "warning", "message": "not fatal" }
                    ]
                }),
            },
            ObservationEnvelope {
                tick: 2,
                frame_id: "frame.2".to_owned(),
                state_hash: "state.2".to_owned(),
                render_hash: "render.2".to_owned(),
                actions: Vec::new(),
                signals: BTreeMap::new(),
                payload: serde_json::json!({
                    "objects": [],
                    "diagnostics": [
                        { "severity": "error", "message": "render mismatch" }
                    ]
                }),
            },
        ],
    };
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::Observe]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let report = runner
        .handle_host_request(AgentHostRequest::Wait(Box::new(
            WaitRequest::try_new(Predicate::DiagnosticsHasError, 5, 1, 1).unwrap(),
        )))
        .expect("diagnostic wait succeeds");

    assert!(matches!(
        report.response,
        AgentHostResponse::Observation(observation) if observation.tick == 2
    ));
}

#[test]
fn runtime_wait_predicate_accepts_only_the_typed_agent_algebra() {
    let typed = RuntimeValue::Agent(RuntimeAgentValue::Predicate(
        RuntimeAgentPredicate::Compare {
            probe: RuntimeAgentProbe::StatePath {
                path: RuntimeAgentPath::try_new("route.phase").expect("valid Agent path"),
            },
            op: RuntimeAgentCompareOp::Eq,
            value: Box::new(RuntimeValue::String("opening".to_owned())),
        },
    ));
    assert!(matches!(
        runtime_predicate(&typed),
        Ok(Predicate::Compare {
            probe: Probe::StatePath { ref path },
            op: CompareOp::Eq,
            ..
        }) if path.as_str() == "route.phase"
    ));

    let raw_record = RuntimeValue::try_record(vec![runtime_field(
        "kind",
        RuntimeValue::String("diagnostics_has_error".to_owned()),
    )])
    .expect("test record is valid");
    assert!(runtime_predicate(&raw_record).is_err());
}

#[test]
fn assertion_host_request_records_passed_expect() {
    let mut runner = AgentRunner::new(
        TestSession::default(),
        RecordingDebugSink::default(),
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let report = runner
        .handle_host_request(AgentHostRequest::Assert(Box::new(AgentAssertionRequest {
            kind: AgentAssertionKind::Expect,
            condition: true,
            message: "accepted should be true".to_owned(),
        })))
        .expect("passing assertion succeeds");

    assert!(matches!(report.response, AgentHostResponse::Unit));
    assert!(runner.debug_mut().events.iter().any(|event| {
        event.kind == DebugEventKind::Assertion
            && event.payload["kind"] == "expect"
            && event.payload["passed"] == serde_json::json!(true)
    }));
}

#[test]
fn assertion_host_request_fails_deny_with_structured_event() {
    let mut runner = AgentRunner::new(
        TestSession::default(),
        RecordingDebugSink::default(),
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let error = runner
        .handle_host_request(AgentHostRequest::Assert(Box::new(AgentAssertionRequest {
            kind: AgentAssertionKind::Deny,
            condition: true,
            message: "route should not be open".to_owned(),
        })))
        .expect_err("failing deny stops the controller");

    assert!(matches!(
        error,
        AgentRunError::AssertionFailed {
            kind: AgentAssertionKind::Deny,
            ref message,
        } if message == "route should not be open"
    ));
    assert!(runner.debug_mut().events.iter().any(|event| {
        event.kind == DebugEventKind::Assertion
            && event.payload["kind"] == "deny"
            && event.payload["passed"] == serde_json::json!(false)
    }));
}

#[test]
fn capture_requires_policy_capability() {
    let mut runner = AgentRunner::new(
        TestSession::default(),
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let error = runner
        .handle_host_request(AgentHostRequest::Capture(Box::new(CaptureRequest {
            target: CaptureTarget::Viewport,
            format: CaptureFormat::Png,
            capture_kind: "color".to_owned(),
            name: "viewport".to_owned(),
        })))
        .expect_err("capture is denied");

    assert!(matches!(
        error,
        AgentRunError::PolicyDenied("agent.capture")
    ));
}

#[test]
fn controller_awbc_dispatches_effect_calls_to_runner_host_boundary() {
    let session = TestSession {
        observations: vec![observation(1, true)],
    };
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([
            RuntimeAgentCapability::Observe,
            RuntimeAgentCapability::DebugRecord,
        ]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let program = observe_checkpoint_program();
    let entry = program.entries[0].runtime_id.clone();

    let report = runner
        .run_controller_awbc(program, &entry, AgentControllerRunConfig::default())
        .expect("controller Product AWBC runs");

    assert_eq!(report.steps, 1);
    assert_eq!(report.host_calls(), 2);
    assert!(matches!(
        &report.responses[0],
        AgentHostResponse::Observation(observation) if observation.tick == 1
    ));
    assert!(matches!(report.responses[1], AgentHostResponse::Unit));
}

#[test]
fn controller_awbc_propagates_invalid_host_response_admission() {
    let mut invalid = observation(1, true);
    invalid.actions.push(AgentActionTarget {
        id: String::new(),
        target: "choice.opening.listen".to_owned(),
        action: AgentActionKind::SelectChoice,
        kind: AgentActionDispatch::Semantic,
        enabled: true,
    });
    let mut runner = AgentRunner::new(
        TestSession {
            observations: vec![invalid],
        },
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([
            RuntimeAgentCapability::Observe,
            RuntimeAgentCapability::DebugRecord,
        ]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let program = observe_checkpoint_program();
    let entry = program.entries[0].runtime_id.clone();

    assert!(matches!(
        runner
            .run_controller_awbc(program, &entry, AgentControllerRunConfig::default())
            .expect_err("invalid host response must abort before runtime resumption"),
        AgentRunError::InvalidHostResponse(error)
            if error.kind() == AgentHostResponseAdmissionErrorKind::InvalidIdentity
                && error.path() == "observation.actions[0].id"
    ));
}

#[test]
fn controller_runtime_assertion_uses_typed_failure_report_not_agent_expect_request() {
    let mut runner = AgentRunner::new(
        TestSession::default(),
        RecordingDebugSink::default(),
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let program = runtime_assertion_program();
    let entry = program.entries[0].runtime_id.clone();

    let report = runner
        .run_controller_awbc(program, &entry, AgentControllerRunConfig::default())
        .expect("runtime assertion remains a typed runtime report");

    assert!(report.responses.is_empty());
    let [failure] = report.assertion_failures.as_slice() else {
        panic!("{report:?}")
    };
    assert_eq!(
        failure.assertion().guard(),
        arcweft_core::effect::RuntimeAssertionGuardId::try_from_bytes([0x61; 16]).unwrap()
    );
    assert_eq!(
        failure.assertion().profile(),
        arcweft_core::effect::RuntimeAssertionProfile::Always
    );
    assert_eq!(report.exit.returned(), Some("done"));
    assert!(runner.debug_mut().events.is_empty());
}

#[test]
fn controller_bundle_runs_through_product_awbc_host_boundary() {
    let session = TestSession {
        observations: vec![observation(1, true)],
    };
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([
            RuntimeAgentCapability::Observe,
            RuntimeAgentCapability::DebugRecord,
        ]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let bundle = observe_checkpoint_bundle();

    let report = runner
        .run_controller_bundle(&bundle, AgentControllerRunConfig::default())
        .expect("controller bundle runs");

    assert_eq!(report.host_calls(), 2);
    assert!(matches!(
        &report.responses[0],
        AgentHostResponse::Observation(observation) if observation.tick == 1
    ));
}

fn assert_agent_artifact_mismatch(bundle: &ArcweftBundle) {
    let mut runner = AgentRunner::new(
        TestSession {
            observations: vec![observation(1, true)],
        },
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([
            RuntimeAgentCapability::Observe,
            RuntimeAgentCapability::DebugRecord,
        ]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    assert!(matches!(
        runner.run_controller_bundle(bundle, AgentControllerRunConfig::default()),
        Err(AgentRunError::AgentArtifactMismatch { .. })
    ));
}

#[test]
fn controller_bundle_rejects_tampered_entry_bound_manifest_fields() {
    let original = observe_checkpoint_bundle();

    let mut entry = original.clone();
    entry.agent.as_mut().unwrap().entry_id =
        PublicId::new("entry.agent.other").expect("valid tampered entry");
    assert_agent_artifact_mismatch(&entry);

    let mut controller = original.clone();
    controller.agent.as_mut().unwrap().controller_id =
        CallableId::new("test::crate.other").expect("valid tampered controller");
    assert_agent_artifact_mismatch(&controller);

    let mut binding = original.clone();
    binding.agent.as_mut().unwrap().entry_binding_hash = StableHash::from_blake3_bytes([9; 32]);
    assert_agent_artifact_mismatch(&binding);

    let mut contract = original.clone();
    contract.agent.as_mut().unwrap().controller_contract_hash =
        StableHash::from_blake3_bytes([9; 32]);
    assert_agent_artifact_mismatch(&contract);

    let mut policy = original.clone();
    policy.agent.as_mut().unwrap().policy_hash = StableHash::from_blake3_bytes([9; 32]);
    assert_agent_artifact_mismatch(&policy);

    let mut budget = original;
    budget.agent.as_mut().unwrap().budget.max_vm_steps += 1;
    assert_agent_artifact_mismatch(&budget);
}

#[test]
fn controller_awbc_rejects_explicit_non_agent_entry_before_execution() {
    let mut program = observe_checkpoint_program();
    program.entries[0].kind = AwbcEntryKind::Game;
    let entry = program.entries[0].runtime_id.clone();
    let mut runner = AgentRunner::new(
        TestSession::default(),
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    assert!(matches!(
        runner.run_controller_awbc(program, &entry, AgentControllerRunConfig::default()),
        Err(AgentRunError::ProductAwbcVerification(_))
    ));
}

#[test]
fn controller_bundle_rejects_strict_project_binding_mismatch_before_execution() {
    let session = TestSession {
        observations: vec![observation(1, true)],
    };
    let mut runner = AgentRunner::new(
        session,
        RecordingDebugSink::default(),
        DisabledRagService,
        RuntimeAgentPolicy::new([
            RuntimeAgentCapability::Observe,
            RuntimeAgentCapability::DebugRecord,
        ]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let mut bundle = observe_checkpoint_bundle();
    let manifest = bundle.agent.as_mut().expect("agent manifest exists");
    manifest.project_binding.mode = ProjectBindingMode::Strict;
    manifest.project_binding.program_hash =
        StableHash::new("different-program").expect("valid program hash");

    let error = runner
        .run_controller_bundle(&bundle, AgentControllerRunConfig::default())
        .expect_err("strict binding mismatch is rejected");

    assert!(matches!(
        error,
        AgentRunError::ProjectBindingMismatch {
            expected_program_hash,
            actual_program_hash,
            mode: ProjectBindingMode::Strict,
            ..
        } if expected_program_hash == "different-program"
            && actual_program_hash == "hash"
    ));
    assert_eq!(runner.session_mut().observations.len(), 1);
    assert!(runner.debug_mut().events.is_empty());
    bundle.agent.as_mut().unwrap().project_binding.program_hash = StableHash::new("hash").unwrap();
    let admitted = runner
        .run_controller_bundle(&bundle, AgentControllerRunConfig::default())
        .expect("correcting only the strict program identity admits execution");
    assert_eq!(admitted.host_calls(), 2);
}

#[test]
fn controller_bundle_rejects_compatible_project_entity_mismatch_before_execution() {
    let session = TestSession {
        observations: vec![observation(1, true)],
    };
    let mut runner = AgentRunner::new(
        session,
        RecordingDebugSink::default(),
        DisabledRagService,
        RuntimeAgentPolicy::new([
            RuntimeAgentCapability::Observe,
            RuntimeAgentCapability::DebugRecord,
        ]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let mut bundle = observe_checkpoint_bundle();
    let manifest = bundle.agent.as_mut().expect("agent manifest exists");
    manifest.project_binding.required_entities = vec![RequiredEntity {
        public_id: PublicId::new("signal.ready").expect("valid public id"),
        kind: "signal".to_owned(),
        semantic_hash: StableHash::new("shape.signal.ready.v1").expect("valid semantic hash"),
        source_anchor: None,
    }];

    let error = runner
        .run_controller_bundle(&bundle, AgentControllerRunConfig::default())
        .expect_err("compatible entity mismatch is rejected");

    assert!(matches!(
        error,
        AgentRunError::ProjectBindingMismatch {
            expected_program_hash,
            actual_program_hash,
            mode: ProjectBindingMode::Compatible,
            ..
        } if expected_program_hash == "program-test"
            && actual_program_hash == "hash"
    ));
    assert_eq!(runner.session_mut().observations.len(), 1);
    assert!(runner.debug_mut().events.is_empty());
    bundle
        .agent
        .as_mut()
        .unwrap()
        .project_binding
        .required_entities
        .clear();
    let admitted = runner
        .run_controller_bundle(&bundle, AgentControllerRunConfig::default())
        .expect("removing only the absent entity requirement admits this compatible project");
    assert_eq!(admitted.host_calls(), 2);
}

#[test]
fn controller_bundle_requires_launch_grant_for_verified_effects_before_execution() {
    let mut runner = AgentRunner::new(
        TestSession::default(),
        RecordingDebugSink::default(),
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let bundle = capture_binding_bundle_with_budget(AgentBudget::default());

    let error = runner
        .run_controller_bundle(&bundle, AgentControllerRunConfig::default())
        .expect_err("verified capture effect requires launch grant");

    assert!(matches!(
        error,
        AgentRunError::EffectPolicy(AgentEffectPolicyError::MissingGrant {
            capability: "agent.capture",
        })
    ));
    assert!(runner.debug_mut().events.is_empty());
}

#[test]
fn controller_bundle_rejects_host_request_absent_from_verified_effects() {
    let session = TestSession {
        observations: vec![observation(1, true)],
    };
    let mut runner = AgentRunner::new(
        session,
        RecordingDebugSink::default(),
        DisabledRagService,
        RuntimeAgentPolicy::new([
            RuntimeAgentCapability::Observe,
            RuntimeAgentCapability::DebugRecord,
        ]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let mut bundle = observe_checkpoint_bundle();
    let manifest = bundle.agent.as_mut().expect("agent manifest exists");
    manifest.verified_effects = VerifiedEffectSummary::new(
        1,
        vec![EffectCapability::new("agent.observe")],
        vec![EffectCapability::new("agent.observe")],
        StableHash::new("blake3:test-observe-only").expect("valid effect hash"),
    );

    let error = runner
        .run_controller_bundle(&bundle, AgentControllerRunConfig::default())
        .expect_err("checkpoint requires a verified debug.record effect");

    assert!(matches!(
        error,
        AgentRunError::EffectPolicy(AgentEffectPolicyError::UndeclaredRequestEffect {
            effect: "debug.record",
        })
    ));
}

#[test]
fn controller_awbc_resumes_bound_capture_response() {
    let mut runner = AgentRunner::new(
        TestSession::default(),
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([
            RuntimeAgentCapability::Observe,
            RuntimeAgentCapability::Capture,
        ]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let program = capture_binding_program();
    let entry = program.entries[0].runtime_id.clone();

    let report = runner
        .run_controller_awbc(program, &entry, AgentControllerRunConfig::default())
        .expect("controller Product AWBC runs");

    assert_eq!(report.host_calls(), 1);
    assert!(matches!(
        &report.responses[0],
        AgentHostResponse::Capture(result) if result.uri.as_str() == "agent://capture/test"
    ));
    assert_eq!(
        report.exit,
        FlowExit::Return("agent://capture/test".to_owned())
    );
}

#[test]
fn controller_awbc_executes_and_resumes_direct_agent_host_call() {
    let mut runner = AgentRunner::new(
        TestSession {
            observations: vec![observation(1, true)],
        },
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::Observe]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let program = direct_observe_program();
    let entry = program.entries[0].runtime_id.clone();

    let report = runner
        .run_controller_awbc(program, &entry, AgentControllerRunConfig::default())
        .expect("direct Agent host call resumes through its runtime ID");

    assert_eq!(report.host_calls(), 1);
    assert!(matches!(
        report.responses[0],
        AgentHostResponse::Observation(_)
    ));
    assert_eq!(report.exit, FlowExit::Return("resumed".to_owned()));
}

#[test]
fn controller_bundle_enforces_agent_manifest_capture_budget() {
    let budget = AgentBudget {
        max_captures: 0,
        ..AgentBudget::default()
    };
    let bundle = capture_binding_bundle_with_budget(budget);
    let mut runner = AgentRunner::new(
        TestSession::default(),
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([
            RuntimeAgentCapability::Observe,
            RuntimeAgentCapability::Capture,
        ]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );

    let error = runner
        .run_controller_bundle(&bundle, AgentControllerRunConfig::default())
        .expect_err("capture budget stops controller bundle");

    assert!(matches!(
        error,
        AgentRunError::ControllerResourceBudgetExceeded {
            kind: "capture",
            limit: 0,
            attempted: 1,
        }
    ));
}

#[test]
fn controller_awbc_resumes_bound_resource_response_fields() {
    let mut runner = AgentRunner::new(
        TestSession::default(),
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::ResourceRead]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let program = read_resource_binding_program();
    let entry = program.entries[0].runtime_id.clone();

    let report = runner
        .run_controller_awbc(program, &entry, AgentControllerRunConfig::default())
        .expect("controller Product AWBC runs");

    assert_eq!(report.host_calls(), 1);
    assert!(matches!(
        &report.responses[0],
        AgentHostResponse::Resource(resource) if resource["uri"] == "agent://resource/test"
    ));
    assert!(matches!(report.exit, FlowExit::Return(_)));
}

#[test]
fn host_response_serialization_failure_maps_to_typed_runner_error() {
    let kind = AgentHostResponseKind::RagContext;
    let valid = std::collections::BTreeMap::from([("context", 42)]);
    assert_eq!(
        kind.serialize(&valid).unwrap(),
        serde_json::json!({"context": 42})
    );
    let compound_key = std::collections::BTreeMap::from([(("project", "context"), 42)]);
    let serialization_error = kind.serialize(&compound_key).unwrap_err();
    let category = serialization_error.source().classify();
    let AgentRunError::HostResponseSerialization(error) =
        AgentRunError::<Infallible, Infallible, Infallible>::from(serialization_error)
    else {
        panic!("host serialization failure must retain its typed error");
    };

    assert_eq!(error.kind(), kind);
    assert_eq!(error.source().classify(), category);
}

#[test]
fn controller_awbc_resumes_bound_entity_metadata_response_fields() {
    let mut runner = AgentRunner::new(
        MetadataSession {
            project_entities: vec![RequiredEntity {
                public_id: PublicId::new("flow.opening").expect("valid public id"),
                kind: "flow".to_owned(),
                semantic_hash: StableHash::new("hir:flow:flow.opening:_")
                    .expect("valid semantic hash"),
                source_anchor: Some(RequiredEntitySourceAnchor {
                    path: "game.arcw".to_owned(),
                    start_byte: 8,
                    end_byte: 21,
                    start: Some(RequiredEntitySourcePosition { line: 2, column: 1 }),
                    end: Some(RequiredEntitySourcePosition {
                        line: 2,
                        column: 14,
                    }),
                }),
            }],
            project_graph: AgentProjectGraph::default(),
        },
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::DebugRead]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let program = entity_metadata_binding_program();
    let entry = program.entries[0].runtime_id.clone();

    let report = runner
        .run_controller_awbc(program, &entry, AgentControllerRunConfig::default())
        .expect("controller Product AWBC runs");

    assert_eq!(report.host_calls(), 1);
    assert!(matches!(
        &report.responses[0],
        AgentHostResponse::EntityMetadata(metadata)
            if metadata.public_id.as_str() == "flow.opening"
                && metadata.semantic_hash.as_str() == "hir:flow:flow.opening:_"
                && metadata
                    .source_anchor
                    .as_ref()
                    .is_some_and(|source| source.path == "game.arcw")
    ));
    assert_eq!(
        report.exit,
        FlowExit::Return("hir:flow:flow.opening:_".to_owned())
    );
}

#[test]
fn controller_awbc_resumes_project_graph_neighborhood_fields() {
    let mut runner = AgentRunner::new(
        MetadataSession {
            project_entities: Vec::new(),
            project_graph: project_neighbors_test_graph(),
        },
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::DebugRead]),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let program = project_neighbors_binding_program();
    let entry = program.entries[0].runtime_id.clone();

    let report = runner
        .run_controller_awbc(program, &entry, AgentControllerRunConfig::default())
        .expect("controller Product AWBC runs");

    assert_eq!(report.host_calls(), 1);
    assert!(matches!(
        &report.responses[0],
        AgentHostResponse::ProjectGraphNeighborhood(neighborhood)
            if neighborhood.root.as_str() == "project:entity:flow.opening"
                && neighborhood.symbols.len() == 2
                && neighborhood.edges.len() == 1
                && neighborhood.edges[0].edge_kind == "contains_entity"
                && neighborhood.symbols.iter().any(|symbol| symbol.public_id.as_ref().is_some_and(|id| id.as_str() == "flow.opening")
                    && symbol.flow_control.is_some_and(|summary| summary.dynamic_goto_count == 1 && summary.has_dynamic_control))
    ));
    let flow_symbol = match &report.responses[0] {
        AgentHostResponse::ProjectGraphNeighborhood(neighborhood) => neighborhood
            .symbols
            .iter()
            .find(|symbol| {
                symbol
                    .public_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == "flow.opening")
            })
            .expect("flow symbol exists"),
        _ => panic!("project graph response"),
    };
    let RuntimeValue::Record(fields) = runtime_project_graph_symbol_payload(flow_symbol) else {
        panic!("symbol payload is a record");
    };
    let RuntimeValue::Record(flow_control_fields) = runtime_record_get(&fields, "flow_control")
        .ok()
        .and_then(runtime_option_some)
        .expect("flow-control summary is Some(record)")
    else {
        panic!("flow-control summary is a record");
    };
    assert!(matches!(
        runtime_record_get(flow_control_fields, "has_dynamic_control"),
        Ok(RuntimeValue::Bool(true))
    ));
    assert!(matches!(
        runtime_record_get(flow_control_fields, "dynamic_goto_count"),
        Ok(RuntimeValue::UInt(arcweft_core::value::RuntimeUInt::U32(1)))
    ));
    assert!(runtime_record_get(&fields, "has_flow_control").is_err());
    let summary_symbol = match &report.responses[0] {
        AgentHostResponse::ProjectGraphNeighborhood(neighborhood) => neighborhood
            .symbols
            .iter()
            .find(|symbol| symbol.kind == "project_summary")
            .expect("project summary symbol exists"),
        _ => panic!("project graph response"),
    };
    let RuntimeValue::Record(summary_fields) = runtime_project_graph_symbol_payload(summary_symbol)
    else {
        panic!("summary symbol payload is a record");
    };
    let RuntimeValue::Record(project_summary_fields) =
        runtime_record_get(&summary_fields, "project_summary")
            .ok()
            .and_then(runtime_option_some)
            .expect("project summary is Some(record)")
    else {
        panic!("project summary is a record");
    };
    assert!(matches!(
        runtime_record_get(project_summary_fields, "relation_count"),
        Ok(RuntimeValue::UInt(arcweft_core::value::RuntimeUInt::U32(1)))
    ));
    assert!(runtime_record_get(&summary_fields, "has_project_summary").is_err());
    for (field, expected) in [
        (
            "entity_kind_counts",
            vec![RuntimeValue::Tuple(vec![
                RuntimeValue::String("flow".to_owned()),
                RuntimeValue::u32(1),
            ])],
        ),
        (
            "relation_kind_counts",
            vec![RuntimeValue::Tuple(vec![
                RuntimeValue::String("flow_goto".to_owned()),
                RuntimeValue::u32(1),
            ])],
        ),
        ("dependency_edge_kind_counts", vec![]),
    ] {
        assert_eq!(
            runtime_record_get(project_summary_fields, field).unwrap(),
            &RuntimeValue::Seq(arcweft_core::value::RuntimeSeq::values(expected))
        );
    }
    assert!(matches!(report.exit, FlowExit::Return(_)));
}

#[test]
fn project_graph_neighborhood_uses_exact_symbol_identity_when_public_labels_match() {
    let public_id = PublicId::new("flow.opening").expect("shared public label");
    let first = AgentProjectGraphSymbol {
        symbol_id: graph_symbol_id("flow:1111111111111111"),
        public_id: Some(public_id.clone()),
        qualified_name: None,
        kind: "flow".to_owned(),
        semantic_hash: Some("hir:flow:first".to_owned()),
        flow_control: None,
        project_summary: None,
        summary: "First opening".to_owned(),
    };
    let second = AgentProjectGraphSymbol {
        symbol_id: graph_symbol_id("flow:2222222222222222"),
        public_id: Some(public_id),
        qualified_name: None,
        kind: "flow".to_owned(),
        semantic_hash: Some("hir:flow:second".to_owned()),
        flow_control: None,
        project_summary: None,
        summary: "Second opening".to_owned(),
    };
    let graph = AgentProjectGraph {
        symbols: vec![first.clone(), second],
        edges: Vec::new(),
    };

    let neighborhood = project_graph_neighborhood(&graph, &first.symbol_id, 1)
        .expect("exact graph identity resolves");

    assert_eq!(neighborhood.root, first.symbol_id);
    assert_eq!(neighborhood.symbols, vec![first]);
    assert!(neighborhood.edges.is_empty());
    assert!(project_graph_neighborhood(&graph, &graph_symbol_id("flow.opening"), 1).is_none());
}

#[test]
fn project_graph_symbol_options_distinguish_absent_from_explicit_empty() {
    let absent = AgentProjectGraphSymbol {
        symbol_id: graph_symbol_id("flow:optional-absent"),
        public_id: None,
        qualified_name: None,
        kind: "flow".to_owned(),
        semantic_hash: None,
        flow_control: None,
        project_summary: None,
        summary: String::new(),
    };
    let RuntimeValue::Record(absent_fields) = runtime_project_graph_symbol_payload(&absent) else {
        panic!("symbol payload is a record");
    };
    for field in ["id", "semantic_hash", "flow_control", "project_summary"] {
        assert!(runtime_option_is_none(
            runtime_record_get(&absent_fields, field).expect("optional field exists")
        ));
    }
    for removed in [
        "has_entity",
        "has_semantic_hash",
        "has_flow_control",
        "has_project_summary",
    ] {
        assert!(runtime_record_get(&absent_fields, removed).is_err());
    }

    let explicit_empty = AgentProjectGraphSymbol {
        semantic_hash: Some(String::new()),
        ..absent
    };
    let RuntimeValue::Record(explicit_fields) =
        runtime_project_graph_symbol_payload(&explicit_empty)
    else {
        panic!("symbol payload is a record");
    };
    assert_eq!(
        runtime_record_get(&explicit_fields, "semantic_hash")
            .ok()
            .and_then(runtime_option_some),
        Some(&RuntimeValue::String(String::new()))
    );
}

#[test]
fn entity_source_and_positions_retain_each_option_boundary() {
    let entity = RequiredEntity {
        public_id: PublicId::new("flow.optional-source").expect("valid public id"),
        kind: "flow".to_owned(),
        semantic_hash: StableHash::new("hir:flow:optional-source").expect("valid semantic hash"),
        source_anchor: None,
    };
    let RuntimeValue::Record(absent_fields) =
        runtime_payload_from_response(&AgentHostResponse::EntityMetadata(Box::new(entity.clone())))
            .expect("entity payload admits")
            .0
    else {
        panic!("entity payload is a record");
    };
    assert!(runtime_option_is_none(
        runtime_record_get(&absent_fields, "source").expect("source field exists")
    ));

    let with_source = RequiredEntity {
        source_anchor: Some(RequiredEntitySourceAnchor {
            path: String::new(),
            start_byte: 0,
            end_byte: 0,
            start: None,
            end: Some(RequiredEntitySourcePosition { line: 1, column: 1 }),
        }),
        ..entity
    };
    let RuntimeValue::Record(fields) =
        runtime_payload_from_response(&AgentHostResponse::EntityMetadata(Box::new(with_source)))
            .expect("entity payload admits")
            .0
    else {
        panic!("entity payload is a record");
    };
    let RuntimeValue::Record(source_fields) = runtime_record_get(&fields, "source")
        .ok()
        .and_then(runtime_option_some)
        .expect("source is Some(record)")
    else {
        panic!("source payload is a record");
    };
    assert_eq!(
        runtime_record_get(source_fields, "path"),
        Ok(&RuntimeValue::String(String::new()))
    );
    assert!(runtime_option_is_none(
        runtime_record_get(source_fields, "start").expect("start exists")
    ));
    let RuntimeValue::Record(end_fields) = runtime_record_get(source_fields, "end")
        .ok()
        .and_then(runtime_option_some)
        .expect("end is Some(record)")
    else {
        panic!("end payload is a record");
    };
    assert_eq!(
        runtime_record_get(end_fields, "line"),
        Ok(&RuntimeValue::u32(1))
    );
    assert!(runtime_record_get(source_fields, "has_source").is_err());
}

#[test]
fn resource_runtime_payload_preserves_json_body_value() {
    let json_payload = runtime_resource_payload(&serde_json::json!({
        "uri": "agent://resource/json",
        "kind": "observation_latest",
        "mime_type": "application/json",
        "hash": "json.hash",
        "body": {
            "body_kind": "json",
            "body": {
                "uri": "agent://resource/json",
                "tick": 3,
                "matched": true
            }
        }
    }))
    .expect("typed JSON resource is admitted");
    let RuntimeValue::Record(resource_fields) = json_payload else {
        panic!("resource payload is a record");
    };
    let body = runtime_record_get(&resource_fields, "body").expect("body field exists");
    let Some((RuntimeBuiltinVariantCaseIdentity::AgentResourceBodyJson, Some(body))) =
        body.builtin_variant_case()
    else {
        panic!("body payload is the canonical Json variant");
    };
    let RuntimeValue::Record(value_fields) = body else {
        panic!("json body payload is an AgentValue record");
    };
    assert_eq!(
        runtime_record_string(value_fields, "uri").expect("json uri is a string"),
        "agent://resource/json"
    );
    assert!(matches!(
        runtime_record_get(value_fields, "matched").expect("matched field exists"),
        RuntimeValue::Bool(true)
    ));
    assert_eq!(
        runtime_record_get(value_fields, "tick").expect("tick field exists"),
        &RuntimeValue::i64(3)
    );
}

#[test]
fn resource_runtime_payload_preserves_text_body_value() {
    let text_payload = runtime_resource_payload(&serde_json::json!({
        "uri": "agent://resource/text",
        "kind": "logs",
        "mime_type": "text/plain",
        "hash": "text.hash",
        "body": {
            "body_kind": "text",
            "body": "hello"
        }
    }))
    .expect("typed text resource is admitted");
    let RuntimeValue::Record(resource_fields) = text_payload else {
        panic!("resource payload is a record");
    };
    let body = runtime_record_get(&resource_fields, "body").expect("body field exists");
    assert!(matches!(
        body.builtin_variant_case(),
        Some((RuntimeBuiltinVariantCaseIdentity::AgentResourceBodyText, Some(RuntimeValue::String(value))))
            if value == "hello"
    ));
}

#[test]
fn resource_runtime_payload_preserves_bytes_body_value() {
    let bytes_payload = runtime_resource_payload(&serde_json::json!({
        "uri": "agent://resource/image",
        "kind": "image",
        "mime_type": "image/png",
        "hash": "image.hash",
        "body": {
            "body_kind": "bytes_base64",
            "body": {
                "encoding": "base64",
                "data": "aGVsbG8="
            }
        }
    }))
    .expect("typed binary resource is admitted");
    let RuntimeValue::Record(resource_fields) = bytes_payload else {
        panic!("resource payload is a record");
    };
    let body = runtime_record_get(&resource_fields, "body").expect("body field exists");
    let Some((RuntimeBuiltinVariantCaseIdentity::AgentResourceBodyBytesBase64, Some(body))) =
        body.builtin_variant_case()
    else {
        panic!("body payload is the canonical BytesBase64 variant");
    };
    let RuntimeValue::Record(binary_fields) = body else {
        panic!("binary body payload is a record");
    };
    assert_eq!(
        runtime_record_get(binary_fields, "encoding")
            .expect("encoding field exists")
            .builtin_variant_case()
            .map(|(case, payload)| (case, payload.is_none())),
        Some((
            RuntimeBuiltinVariantCaseIdentity::AgentBinaryEncodingBase64,
            true
        ))
    );
    assert!(matches!(
        runtime_record_get(binary_fields, "data").expect("data field exists"),
        RuntimeValue::Agent(arcweft_core::value::RuntimeAgentValue::BinaryData(data))
            if data == "aGVsbG8="
    ));
}

#[test]
fn resource_runtime_payload_rejects_missing_fields_and_unknown_body_kinds() {
    for value in [
        serde_json::json!({
            "uri": "agent://resource/missing-hash",
            "kind": "logs",
            "mime_type": "text/plain",
            "body": { "body_kind": "text", "body": "hello" }
        }),
        serde_json::json!({
            "uri": "agent://resource/unknown-body",
            "kind": "logs",
            "mime_type": "text/plain",
            "hash": "unknown.hash",
            "body": { "body_kind": "mystery", "body": "hello" }
        }),
    ] {
        let error = runtime_resource_payload(&value)
            .expect_err("malformed resource protocol shapes are rejected");
        assert_eq!(
            error.kind(),
            AgentHostResponseAdmissionErrorKind::InvalidShape
        );
        assert_eq!(error.response(), AgentHostResponseKind::Resource);
        assert_eq!(error.path(), "resource");
    }
}

#[test]
fn resource_json_null_is_the_explicit_runtime_unit_value() {
    let resource = serde_json::to_value(AgentResource::new(
        AgentResourceUri::new("agent://resource/null").expect("resource URI"),
        AgentResourceKind::ObservationLatest,
        "application/json",
        "null.hash",
        None,
        AgentResourceBody::Json(serde_json::Value::Null),
    ))
    .expect("typed resource serializes");
    let RuntimeValue::Record(resource_fields) =
        runtime_resource_payload(&resource).expect("typed resource is admitted")
    else {
        panic!("resource payload is a record");
    };
    let body = runtime_record_get(&resource_fields, "body").expect("body field exists");
    let Some((RuntimeBuiltinVariantCaseIdentity::AgentResourceBodyJson, Some(body))) =
        body.builtin_variant_case()
    else {
        panic!("body payload is the canonical Json variant");
    };

    assert!(matches!(body, RuntimeValue::Unit));
}

#[test]
fn observation_object_projection_rejects_invalid_protocol_shape_with_index_path() {
    let error = runtime_payload_from_response(&AgentHostResponse::Observation(Box::new(
        ObservationEnvelope {
            tick: 1,
            frame_id: "frame.1".to_owned(),
            state_hash: "state.1".to_owned(),
            render_hash: "render.1".to_owned(),
            actions: Vec::new(),
            signals: BTreeMap::new(),
            payload: serde_json::json!({ "objects": [{ "id": "object.incomplete" }] }),
        },
    )))
    .expect_err("incomplete observed object is rejected");

    assert_eq!(
        error.kind(),
        AgentHostResponseAdmissionErrorKind::InvalidShape
    );
    assert_eq!(error.response(), AgentHostResponseKind::Observation);
    assert_eq!(error.path(), "observation.payload.objects[0]");
}

#[test]
fn observation_signal_projection_rejects_non_finite_numbers() {
    let mut observation = observation(1, true);
    observation
        .signals
        .insert("metric.bad".to_owned(), AgentValue::F64(f64::NAN));
    let error =
        runtime_payload_from_response(&AgentHostResponse::Observation(Box::new(observation)))
            .expect_err("non-finite Agent signal is rejected");

    assert_eq!(
        error.kind(),
        AgentHostResponseAdmissionErrorKind::InvalidValue
    );
    assert_eq!(error.path(), "observation.signals.metric.bad");
}

fn opening_context() -> RagContextPack {
    let item = |id: &str, kind, privacy, channel, score| RagContextItem {
        chunk_id: ChunkId::new(id),
        kind,
        privacy,
        title: id.to_owned(),
        body: format!("context for {id}"),
        fused_score: score,
        channels: [channel].into(),
        entity_ids: Vec::new(),
        source_anchor: None,
    };
    RagContextPack {
        schema_version: 1,
        query: RagQuery {
            query_id: "query.opening".into(),
            text: "why did opening flow stall?".into(),
            program_hash: StableHash::new("program.opening").unwrap(),
            roots: Vec::new(),
            graph_depth: 1,
            limit: 2,
            max_context_bytes: 4096,
        },
        items: vec![
            item(
                "opening.source",
                ChunkSourceKind::Source,
                PrivacyClass::Project,
                SearchChannel::Lexical,
                1.0,
            ),
            item(
                "opening.guide",
                ChunkSourceKind::Documentation,
                PrivacyClass::Public,
                SearchChannel::Summary,
                0.5,
            ),
        ],
        truncated: true,
    }
}

fn project_rag_context(
    value: serde_json::Value,
) -> Result<RuntimePayload, AgentHostResponseAdmissionError> {
    runtime_payload_from_response(&AgentHostResponse::RagContext(Box::new(value)))
}

#[test]
fn rag_context_projection_requires_privacy_for_each_item() {
    let context = opening_context();
    let input = AgentHostResponseKind::RagContext
        .serialize(&context)
        .unwrap();
    for index in 0..context.items.len() {
        let mut missing = input.clone();
        missing["items"][index]
            .as_object_mut()
            .unwrap()
            .remove("privacy")
            .unwrap();
        let error = project_rag_context(missing).unwrap_err();
        assert_eq!(
            error.kind(),
            AgentHostResponseAdmissionErrorKind::InvalidShape
        );
        assert_eq!(error.response(), AgentHostResponseKind::RagContext);
        assert_eq!(error.path(), "rag_context");
    }
}

#[test]
fn rag_context_projection_rejects_noncanonical_schema_version() {
    let mut context = opening_context();
    context.schema_version = 0;
    let input = AgentHostResponseKind::RagContext
        .serialize(&context)
        .unwrap();
    let error = project_rag_context(input).unwrap_err();
    assert_eq!(
        error.kind(),
        AgentHostResponseAdmissionErrorKind::InvalidValue
    );
    assert_eq!(error.path(), "rag_context.schema_version");
}

#[test]
fn rag_context_runtime_payload_preserves_items_and_reports_truncation() {
    let full = opening_context();
    let mut empty = full.clone();
    empty.items.clear();
    empty.truncated = false;
    for context in [full, empty] {
        let input = AgentHostResponseKind::RagContext
            .serialize(&context)
            .unwrap();
        let RuntimePayload(RuntimeValue::Record(fields)) = project_rag_context(input).unwrap()
        else {
            panic!("expected a RAG context record");
        };
        assert_eq!(
            runtime_record_get(&fields, "item_count").unwrap(),
            &RuntimeValue::usize(u64::try_from(context.items.len()).unwrap())
        );
        assert_eq!(
            runtime_record_get(&fields, "truncated").unwrap(),
            &RuntimeValue::Bool(context.truncated)
        );
        let summary =
            runtime_record_get(&fields, RuntimeAgentField::RagContextPackSummary.as_label())
                .unwrap();
        assert!(matches!(summary, RuntimeValue::String(_)));
        let encoded = runtime_record_string(&fields, "json").unwrap();
        assert_eq!(
            serde_json::from_str::<RagContextPack>(&encoded).unwrap(),
            context
        );
    }
}

#[test]
fn controller_awbc_resumes_bound_wait_response() {
    let session = TestSession {
        observations: vec![
            observation(1, false),
            observation(2, true),
            observation(3, true),
        ],
    };
    let mut runner = AgentRunner::new(
        session,
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::default(),
        AgentRunnerConfig::new(SessionId::new("session.test").expect("valid session id")),
    );
    let program = wait_binding_program();
    let entry = program.entries[0].runtime_id.clone();

    let report = runner
        .run_controller_awbc(program, &entry, AgentControllerRunConfig::default())
        .expect("controller Product AWBC runs");

    assert_eq!(report.host_calls(), 1);
    assert!(matches!(
        &report.responses[0],
        AgentHostResponse::Observation(observation) if observation.tick == 3
    ));
    assert_eq!(report.exit, FlowExit::Return("3".to_owned()));
}

fn manual_local_source(declaration: &str) -> arcweft_core::plan::RuntimeLocalDeclarationSource {
    // This fixture declares a semantic binding name independent of its value,
    // type, source offset, and builder-issued local ordinal.
    let mut identity = blake3::Hasher::new();
    identity.update(b"arcweft.manual-fixture-binding.v1\0");
    identity.update(declaration.as_bytes());
    arcweft_core::plan::RuntimeLocalDeclarationSource::Binding {
        identity: *identity.finalize().as_bytes(),
        declaration: arcweft_core::plan::RuntimeLocalBindingDeclaration::new(
            arcweft_core::plan::RuntimeLocalBindingKind::PatternBinding,
            false,
            arcweft_core::plan::RuntimeLocalBindingStorage::Derived,
        ),
    }
}

#[test]
fn wait_rejects_same_text_string_for_an_entity_probe() {
    let mut runner = AgentRunner::new(
        TestSession {
            observations: vec![observation_with_signal(
                1,
                "signal.current_flow",
                AgentValue::String("flow.opening".to_owned()),
            )],
        },
        RecordingDebugSink::default(),
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::Observe]),
        AgentRunnerConfig::new(SessionId::new("session.test").unwrap()),
    );
    let error = runner
        .handle_host_request(AgentHostRequest::Wait(Box::new(
            WaitRequest::try_new(
                Predicate::Compare {
                    probe: Probe::Signal {
                        target: PublicId::new("signal.current_flow").unwrap(),
                    },
                    op: CompareOp::Eq,
                    value: Box::new(AgentValue::Entity(PublicId::new("flow.opening").unwrap())),
                },
                1,
                1,
                1,
            )
            .unwrap(),
        )))
        .expect_err("a literal String cannot satisfy an Entity wait");
    assert!(matches!(
        error,
        AgentRunError::WaitTimeout { timeout_millis: 1 }
    ));
    assert!(runner.session_mut().observations.is_empty());
    let observed = runner
        .debug_mut()
        .events
        .iter()
        .find(|event| event.kind == DebugEventKind::Observation)
        .expect("the unsuccessful observed value is retained in the trace");
    assert_eq!(
        observed.payload["signals"]["signal.current_flow"],
        serde_json::json!({
            "kind": "string", "value": "flow.opening",
        })
    );
}

#[test]
fn runner_predicate_equality_preserves_entity_and_string_kinds() {
    let entity = AgentValue::Entity(PublicId::new("flow.opening").unwrap());
    let string = AgentValue::String("flow.opening".to_owned());
    for (actual, expected) in [(&entity, &string), (&string, &entity)] {
        let observation = observation_with_signal(1, "signal.current_flow", actual.clone());
        let compare = |op| Predicate::Compare {
            probe: Probe::Signal {
                target: PublicId::new("signal.current_flow").unwrap(),
            },
            op,
            value: Box::new(expected.clone()),
        };
        assert!(!crate::predicate::predicate_matches(
            &compare(CompareOp::Eq),
            &observation
        ));
        assert!(crate::predicate::predicate_matches(
            &compare(CompareOp::NotEq),
            &observation
        ));
    }
}

#[test]
fn wait_matches_metric_and_typed_metric_observation_field() {
    let mut runner = AgentRunner::new(
        TestSession {
            observations: vec![
                observation_with_signal(1, "metric.fps", AgentValue::String("60".to_owned())),
                observation_with_signal(2, "metric.fps", AgentValue::F64(60.0)),
            ],
        },
        NullDebugEventSink,
        DisabledRagService,
        RuntimeAgentPolicy::new([RuntimeAgentCapability::Observe]),
        AgentRunnerConfig::new(SessionId::new("session.test").unwrap()),
    );
    let probes = [
        Probe::Metric {
            target: PublicId::new("metric.fps").unwrap(),
        },
        Probe::ObservationField {
            path: ObservationFieldPath::new("metrics.metric.fps").unwrap(),
        },
    ];
    let report = runner
        .handle_host_request(AgentHostRequest::Wait(Box::new(
            WaitRequest::try_new(
                Predicate::All {
                    predicates: probes
                        .into_iter()
                        .map(|probe| Predicate::Compare {
                            probe,
                            op: CompareOp::Eq,
                            value: Box::new(AgentValue::F64(60.0)),
                        })
                        .collect::<Vec<_>>()
                        .try_into()
                        .expect("two metric predicates fit the admitted operand domain"),
                },
                2,
                1,
                1,
            )
            .unwrap(),
        )))
        .expect("both metric probes use the same typed envelope map");
    let AgentHostResponse::Observation(observation) = report.response else {
        panic!("wait returns its matching observation");
    };
    assert_eq!(
        observation.tick, 2,
        "the numeric metric never matches the same-text String"
    );
    assert_eq!(observation.signals["metric.fps"], AgentValue::F64(60.0));
}
