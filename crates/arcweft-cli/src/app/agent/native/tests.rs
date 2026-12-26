use super::image_mapping::agent_observed_views;
use super::mcp_protocol::{
    agent_mcp_action_argument, agent_mcp_call_get_state, agent_mcp_call_log_query,
    agent_mcp_call_session_info, agent_mcp_call_signal_get, agent_mcp_resource_list,
    agent_mcp_resource_read, agent_mcp_script_run_options,
};
use super::mcp_resources::agent_mcp_capture_time_seconds;
use super::observe::{
    NativeAgentScriptSessionError, native_agent_invoke_input_events,
    native_agent_observation_envelope, native_agent_observation_payload,
    native_runtime_input_event, validate_agent_observe_output_extension,
};
use super::repl::{
    AgentReplBinding, AgentReplConnection, AgentReplState, agent_repl_apply_connection,
};
#[cfg(feature = "agent-repl")]
use super::repl::{AgentReplReedlineCompleter, AgentReplReedlineValidator};
use super::repl_cli_command::{CliConnectError, parse_connection};
use super::repl_project_binding::agent_repl_reconcile_project_bound_bindings;
use super::runtime_observation::agent_observe_layout_scene_graph;
use super::*;
use arcweft_agent_protocol::protocol::{AgentProjectGraph, AgentScrollAction, AgentSessionInfo};
use arcweft_agent_protocol::{
    presentation::AgentPresentationTree, session::AgentAudioState, view::AgentViewTree,
};
use arcweft_agent_runner::error::AgentHostResponseKind;
use arcweft_debug_model::chunk::{ChunkId, DebugChunk};
use arcweft_debug_model::rag::RagQuery;
use arcweft_debug_model::{
    diagnostic::DebugDiagnostic,
    graph::{DebugGraphEdge, DebugGraphSymbol},
    history::DebugHistoryEntry,
    script::DebugScriptRunOutcome,
    test_result::DebugTestResult,
};
use arcweft_interaction_model::input::{InputEpoch, InputSequence};
use arcweft_text_model::LineDisplayFrame;
use serde::Serialize;

fn test_agent_resource_uri(value: impl Into<String>) -> AgentResourceUri {
    AgentResourceUri::new(value).expect("test resource URI is nonempty")
}

#[test]
fn agent_mcp_script_run_options_accept_native_runtime_arguments() {
    let options = agent_mcp_script_run_options(&serde_json::json!({
        "path": "samples/agent-script/cli-run-smoke.awfagent",
        "native_source": "samples/rich-text-showcase/src/main.arcw",
        "entry": "entry.main",
        "native_steps": 3,
        "native_max_ops": 32,
        "signals": {"@signal.test": "true", "signal.label": "key=\"a\"\nβ"},
        "state": {"score": 12},
        "native_mode": "game",
        "view_values": {
            "ready": true,
            "route": "@flow.opening",
            "count": 3
        }
    }))
    .expect("script.run options parse native runtime arguments");

    assert_eq!(options.entry.as_deref(), Some("entry.main"));
    assert_eq!(options.native_steps, 3);
    assert_eq!(options.native_max_ops, 32);
    assert_eq!(options.signals[0].id, "signal.label");
    assert_eq!(
        options.signals[0].value,
        AgentValue::String("key=\"a\"\nβ".into())
    );
    assert_eq!(options.signals[1].id, "signal.test");
    assert_eq!(options.signals[1].value, AgentValue::String("true".into()));
    assert_eq!(options.states[0].value, AgentValue::I64(12));
    assert!(matches!(options.native_mode, CliRuntimeStepMode::Game));
    assert_eq!(options.view_values.len(), 3);
    assert!(
        options
            .view_values
            .iter()
            .any(|binding| binding.name == "ready"
                && matches!(binding.value, arcweft_core::value::RuntimeValue::Bool(true)))
    );
    assert!(
        options
            .view_values
            .iter()
            .any(|binding| binding.name == "route"
                && matches!(
                    &binding.value,
                    arcweft_core::value::RuntimeValue::String(value) if value == "flow.opening"
                ))
    );
    assert!(
        options
            .view_values
            .iter()
            .any(|binding| binding.name == "count"
                && matches!(
                    binding.value,
                    arcweft_core::value::RuntimeValue::Int(arcweft_core::value::RuntimeInt::I64(3))
                ))
    );
}

#[test]
fn agent_mcp_script_run_rejects_invalid_view_binding_without_starting_a_session() {
    use arcweft_agent_mcp::tools::{AgentScriptRunArgument, ScriptRunArgumentError};
    let arguments = serde_json::json!({
        "path":"story.awfagent",
        "view_values": {"position": "seq/f16:bad,2"}
    });
    assert_eq!(
        agent_mcp_script_run_options(&arguments).unwrap_err(),
        ScriptRunArgumentError::Binding {
            field: AgentScriptRunArgument::ViewValues,
            key: "position".into()
        }
    );
}

pub(super) fn test_agent_observation_report(
    capture_time_millis: Option<u32>,
) -> AgentObservationReport {
    AgentObservationReport {
        status: "ok".to_owned(),
        session_id: "cli".to_owned(),
        tick: 3,
        frame_id: "frame.3".to_owned(),
        state_hash: "state".to_owned(),
        render_hash: "render".to_owned(),
        source: "test.arcw".to_owned(),
        viewport: AgentViewport {
            width: 1280,
            height: 720,
            scale: 1.0,
        },
        images: Vec::new(),
        layers: Vec::new(),
        views: Vec::new(),
        objects: Vec::new(),
        text_contexts: arcweft_agent_protocol::text_context::AgentTextContextCatalog::empty(
            arcweft_agent_protocol::text_context::AgentTextContextScope {
                session_id: "cli".to_owned(),
                frame_id: "frame.3".to_owned(),
                tick: 3,
                capture_time_millis,
            },
        )
        .unwrap(),
        presentation_tree: AgentPresentationTree::from_layers_and_objects(&[], &[]),
        actions: Vec::new(),
        scroll_regions: Vec::new(),
        virtual_lists: Vec::new(),
        view_tree: AgentViewTree {
            root: "view.root".to_owned(),
            children: Vec::new(),
        },
        scene_graph: Vec::new(),
        audio_state: AgentAudioState {
            active_voices: Vec::new(),
            pending_events: Vec::new(),
        },
        logs: Vec::new(),
        signals: Vec::new(),
        metrics: Vec::new(),
        events: Vec::new(),
        diagnostics: Vec::new(),
        steps: 3,
        capture_time_millis,
        task_requests: 0,
        final_status: "done".to_owned(),
        overlay_svg: None,
    }
}

struct ObservationSerializationFailure;

impl Serialize for ObservationSerializationFailure {
    fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        Err(serde::ser::Error::custom(
            "test observation serialization failure",
        ))
    }
}

#[test]
fn native_observation_payload_rejects_serialization_failure() {
    let error = native_agent_observation_payload(&ObservationSerializationFailure)
        .expect_err("invalid observation JSON is rejected");
    let NativeAgentScriptSessionError::ObservationSerialization(error) = error else {
        panic!("serialization failure keeps its typed session error");
    };
    assert_eq!(error.kind(), AgentHostResponseKind::Observation);
}

#[test]
fn agent_observe_output_extension_must_match_image_mime() {
    assert!(
        validate_agent_observe_output_extension(
            std::path::Path::new("frame.svg"),
            AgentObserveImageKind::Overlay,
        )
        .is_ok()
    );
    assert!(
        validate_agent_observe_output_extension(
            std::path::Path::new("frame.PNG"),
            AgentObserveImageKind::Png,
        )
        .is_ok()
    );
    assert!(
        validate_agent_observe_output_extension(
            std::path::Path::new("frame.rgba"),
            AgentObserveImageKind::RawRgba,
        )
        .is_ok()
    );
    assert!(
        validate_agent_observe_output_extension(
            std::path::Path::new("frame.png"),
            AgentObserveImageKind::Overlay,
        )
        .is_err()
    );
}

#[test]
fn agent_observe_layout_scene_graph_records_raw_content_rect() {
    let metadata = agent_observe_layout_scene_graph(&AgentViewport {
        width: 1000,
        height: 800,
        scale: 1.0,
    });

    assert_eq!(metadata["kind"], serde_json::json!("layout.viewport_scale"));
    assert_eq!(
        metadata["renderer_kind"],
        serde_json::json!("shared_wgpu_prepared_frame")
    );
    assert_eq!(metadata["scale_policy"], serde_json::json!("raw"));
    assert_eq!(metadata["raw_pixel_mode"], serde_json::json!(true));
    assert_eq!(
        metadata["output_viewport"]["width"],
        serde_json::json!(1000)
    );
    assert_eq!(
        metadata["output_viewport"]["height"],
        serde_json::json!(800)
    );
    assert_eq!(
        metadata["design_viewport"]["width"],
        serde_json::json!(1280)
    );
    assert_eq!(
        metadata["design_viewport"]["height"],
        serde_json::json!(720)
    );
    assert_eq!(metadata["content_rect"]["x"], serde_json::json!(0.0));
    assert_eq!(metadata["content_rect"]["y"], serde_json::json!(0.0));
    assert_eq!(metadata["content_rect"]["width"], serde_json::json!(1280.0));
    assert_eq!(metadata["content_rect"]["height"], serde_json::json!(720.0));
}

pub(super) fn test_line_display_frame() -> LineDisplayFrame {
    LineDisplayFrame {
        line: arcweft_core::plan::RuntimeLineId::from_runtime_line_value("line.test")
            .expect("runtime line id"),
        character: arcweft_text_model::DialoguePresentationCharacter {
            id: arcweft_character::id::CharacterId::try_new("character.test")
                .expect("character id"),
            display_name: "Test".to_owned(),
        },
        text_key: arcweft_id::TextKey::try_new("text.test").expect("text key"),
        effective: arcweft_text_model::CharacterDialoguePresentationConfig::standalone(
            arcweft_id::view::ViewId::try_new("view.dialogue.test").expect("View id"),
            arcweft_dialogue::InlineFailurePolicy::FailLine,
        ),
        text: String::new(),
        base_styles: Vec::new(),
        nodes: Vec::new(),
        display_map: arcweft_text_model::RichTextDisplayMap::default(),
        host_events: Vec::new(),
        inline_failures: Vec::new(),
        unresolved: Vec::new(),
        content: arcweft_core::value::RuntimeDialogueContentValue::try_new(
            arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x71; 32])
                .expect("fixture artifact"),
            arcweft_core::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
                .expect("fixture template"),
            arcweft_core::entry::RuntimeDialogueContentTemplateDigest::from_bytes([0x72; 32]),
            [],
        )
        .expect("fixture Content envelope"),
    }
}

fn assert_seconds_close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < f32::EPSILON,
        "expected {expected} seconds, got {actual}"
    );
}

#[test]
fn mcp_capture_time_prefers_explicit_time_then_capture_step_then_report_time() {
    let report = test_agent_observation_report(Some(2500));

    assert_seconds_close(
        agent_mcp_capture_time_seconds(
            &serde_json::json!({"capture_time": 0.125, "capture_step": 9}),
            &report,
            "arcweft.capture",
        )
        .expect("explicit capture time is valid"),
        0.125,
    );
    assert_seconds_close(
        agent_mcp_capture_time_seconds(
            &serde_json::json!({"capture_step": 9}),
            &report,
            "arcweft.capture",
        )
        .expect("capture step time is valid"),
        9.0,
    );
    assert_seconds_close(
        agent_mcp_capture_time_seconds(&serde_json::json!({}), &report, "arcweft.capture")
            .expect("report capture time is valid"),
        2.5,
    );
    assert_seconds_close(
        agent_mcp_capture_time_seconds(
            &serde_json::json!({}),
            &test_agent_observation_report(None),
            "arcweft.capture",
        )
        .expect("default capture time is valid"),
        60.0,
    );
}

#[test]
fn native_agent_choice_requires_the_exact_enabled_presentation() {
    use super::observe::native_agent_select_choice_input_events as select;
    use arcweft_interaction_model::choice::{ChoiceInstanceId, PresentedChoiceOption};
    use std::num::NonZeroU64;
    let id = PublicId::new("choice.listen").unwrap();
    let mut report = test_agent_observation_report(None);
    let mut snapshot = arcweft_runtime_driver::display::BundlePresentationSnapshot::default();
    let mut row = PresentedChoiceOption {
        id: arcweft_id::PublicId::try_new(id.as_str()).unwrap(),
        instance: ChoiceInstanceId::new(NonZeroU64::MIN),
        label: "Listen".into(),
        enabled: false,
    };
    report.actions = vec![super::runtime_observation::choice_action(&row)];
    snapshot.choices = vec![row.clone()];
    assert!(!report.actions[0].enabled);
    assert!(select(&report, &snapshot, &id).is_err());
    row.enabled = true;
    report.actions = vec![super::runtime_observation::choice_action(&row)];
    snapshot.choices = vec![row.clone()];
    assert_eq!(
        select(&report, &snapshot, &id).unwrap(),
        vec![
            row.selection()
                .unwrap()
                .into_input(InputEpoch::default(), InputSequence::default())
        ]
    );
    snapshot.choices[0].instance = ChoiceInstanceId::new(NonZeroU64::new(2).unwrap());
    assert!(select(&report, &snapshot, &id).is_err());
}

#[test]
fn native_agent_invoke_requires_enabled_semantic_action() {
    let mut report = test_agent_observation_report(None);
    let target = PublicId::new("target.sample.pulse").expect("valid target id");
    report.actions.push(AgentActionTarget {
        id: "action.inspect.pulse".to_owned(),
        target: "target.sample.pulse".to_owned(),
        action: AgentActionKind::Invoke,
        kind: AgentActionDispatch::Semantic,
        enabled: false,
    });

    assert!(matches!(
        native_agent_invoke_input_events(&report, &target, "action.inspect.pulse"),
        Err(NativeAgentScriptSessionError::ActionUnavailable)
    ));

    report.actions[0].enabled = true;
    let events = native_agent_invoke_input_events(&report, &target, "action.inspect.pulse")
        .expect("enabled semantic invoke action dispatches");
    assert_eq!(
        events,
        vec![native_runtime_input_event(
            "invoke",
            Some("action.inspect.pulse"),
        )]
    );

    assert!(matches!(
        native_agent_invoke_input_events(&report, &target, "action.inspect.other"),
        Err(NativeAgentScriptSessionError::ActionUnavailable)
    ));
}

#[test]
fn agent_mcp_scroll_action_uses_observed_region_and_checked_i32_deltas() {
    let mut report = test_agent_observation_report(None);
    report.actions.push(AgentActionTarget {
        id: "action.scroll.scroll.Inventory.0".to_owned(),
        target: "scroll.Inventory.0".to_owned(),
        action: AgentActionKind::Scroll,
        kind: AgentActionDispatch::Semantic,
        enabled: true,
    });

    let direct = agent_mcp_action_argument(
        &serde_json::json!({
            "kind": "scroll",
            "region": "scroll.Inventory.0",
            "delta_x_milli": 0,
            "delta_y_milli": -90000
        }),
        &report,
    )
    .expect("direct scroll action parses");
    let observed = agent_mcp_action_argument(
        &serde_json::json!({
            "action_id": "action.scroll.scroll.Inventory.0",
            "delta_x_milli": 0,
            "delta_y_milli": -90000
        }),
        &report,
    )
    .expect("observed scroll action parses");

    assert_eq!(
        direct,
        AgentAction::Scroll(AgentScrollAction {
            region: "scroll.Inventory.0".to_owned(),
            delta_x_milli: 0,
            delta_y_milli: -90_000,
        })
    );
    assert_eq!(observed, direct);
    assert!(
        agent_mcp_action_argument(
            &serde_json::json!({
                "kind": "scroll",
                "region": "scroll.Inventory.0",
                "delta_x_milli": 2_147_483_648_i64,
                "delta_y_milli": 0
            }),
            &report,
        )
        .is_err()
    );
    assert!(
        agent_mcp_action_argument(
            &serde_json::json!({
                "kind": "scroll",
                "region": "scroll.Inventory.0",
                "delta_x_milli": 0,
                "delta_y_milli": 0
            }),
            &report,
        )
        .is_err()
    );
}

#[test]
fn agent_mcp_debug_read_tools_return_cached_observation_data() {
    let mut report = test_agent_observation_report(None);
    report.final_status = "running".to_owned();
    report.signals.push(AgentAssignment {
        name: "signal.current_flow".to_owned(),
        value: arcweft_agent_protocol::value::AgentValue::Entity(
            arcweft_agent_protocol::ids::PublicId::new("flow.opening").unwrap(),
        ),
    });
    report.logs.push(arcweft_core::effect::RuntimeLog {
        level: "info".to_owned(),
        message: "opened route".to_owned(),
        fields: Vec::new(),
    });
    report.logs.push(arcweft_core::effect::RuntimeLog {
        level: "debug".to_owned(),
        message: "layout pass".to_owned(),
        fields: Vec::new(),
    });
    let mut state = AgentMcpState {
        report: Some(report),
        ..AgentMcpState::default()
    };

    let state_result = agent_mcp_call_get_state(
        &serde_json::json!({"path": "final_status"}),
        &mut state,
        &[],
    )
    .expect("state read succeeds");
    assert_eq!(
        mcp_text_json(&state_result)["value"],
        serde_json::json!("running")
    );

    let signal_result = agent_mcp_call_signal_get(
        &serde_json::json!({"name": "signal.current_flow"}),
        &mut state,
        &[],
    )
    .expect("signal read succeeds");
    assert_eq!(
        mcp_text_json(&signal_result)["value"],
        serde_json::json!({"kind": "entity", "value": "flow.opening"})
    );

    let log_result = agent_mcp_call_log_query(
        &serde_json::json!({"level": "info", "contains": "route", "limit": 5}),
        &mut state,
        &[],
    )
    .expect("log query succeeds");
    let logs = mcp_text_json(&log_result);
    assert_eq!(logs["count"], serde_json::json!(1));
    assert_eq!(
        logs["logs"][0]["message"],
        serde_json::json!("opened route")
    );
}

#[test]
fn agent_mcp_debug_read_tools_enforce_max_privacy() {
    let mut report = test_agent_observation_report(None);
    report.final_status = "running".to_owned();
    report.signals.push(AgentAssignment {
        name: "signal.current_flow".to_owned(),
        value: arcweft_agent_protocol::value::AgentValue::Entity(
            arcweft_agent_protocol::ids::PublicId::new("flow.opening").unwrap(),
        ),
    });
    report.logs.push(arcweft_core::effect::RuntimeLog {
        level: "info".to_owned(),
        message: "opened route".to_owned(),
        fields: Vec::new(),
    });
    let mut state = AgentMcpState {
        report: Some(report),
        ..AgentMcpState::default()
    };

    let state_result = agent_mcp_call_get_state(
        &serde_json::json!({"path": "final_status", "max_privacy": "public"}),
        &mut state,
        &[],
    )
    .expect("state privacy block serializes");
    assert!(state_result.is_error);
    assert_eq!(
        mcp_text_json(&state_result)["max_privacy"],
        serde_json::json!("public")
    );

    let signal_result = agent_mcp_call_signal_get(
        &serde_json::json!({"name": "signal.current_flow", "max_privacy": "public"}),
        &mut state,
        &[],
    )
    .expect("signal privacy block serializes");
    assert!(signal_result.is_error);
    assert_eq!(
        mcp_text_json(&signal_result)["privacy"],
        serde_json::json!("project")
    );

    let log_result = agent_mcp_call_log_query(
        &serde_json::json!({"level": "info", "max_privacy": "public"}),
        &mut state,
        &[],
    )
    .expect("log privacy block serializes");
    assert!(log_result.is_error);
}

#[test]
fn agent_mcp_resource_read_enforces_capture_privacy() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let mut state = AgentMcpState {
        report: Some(test_agent_observation_report(None)),
        capture_resources: vec![AgentResource {
            uri: test_agent_resource_uri("arcweft://session/cli/frame/0/color.png"),
            kind: AgentResourceKind::Image,
            mime_type: "image/png".to_owned(),
            hash: "blake3:test".to_owned(),
            image: None,
            body: AgentResourceBody::BytesBase64(
                arcweft_agent_protocol::resource::AgentBinaryResourceBody {
                    encoding: AgentBinaryEncoding::Base64,
                    data: "iVBORw0KGgo=".to_owned(),
                },
            ),
        }],
        ..AgentMcpState::default()
    };

    let default_result = agent_mcp_call_resource_read(
        &serde_json::json!({
            "uri": "arcweft://session/cli/frame/0/color.png",
            "path": db_path.display().to_string()
        }),
        &mut state,
    )
    .expect("resource privacy block serializes");
    assert!(default_result.is_error);
    let default_error = mcp_text_json(&default_result);
    assert_eq!(default_error["privacy"], serde_json::json!("sensitive"));
    assert_eq!(default_error["max_privacy"], serde_json::json!("project"));

    assert_listed_moderated_uri_reads(&mut state);

    let allowed_result = agent_mcp_call_resource_read(
        &serde_json::json!({
            "uri": "arcweft://session/cli/frame/0/color.png",
            "max_privacy": "sensitive",
            "path": db_path.display().to_string()
        }),
        &mut state,
    )
    .expect("sensitive resource read succeeds");
    assert!(!allowed_result.is_error);
    assert_missing_image_metadata_tool_result(&allowed_result);
    assert_resource_read_audit(&db_path);

    let direct_default = agent_mcp_resource_read(
        &serde_json::json!({"uri": "arcweft://session/cli/frame/0/color.png"}),
        &mut state,
    )
    .expect_err("direct resources/read blocks sensitive resources by default");
    assert!(matches!(
        &direct_default,
        ResourceReadError::Blocked { uri, privacy: PrivacyClass::Sensitive, max_privacy: PrivacyClass::Project }
            if uri == &state.capture_resources[0].uri
    ));
    let request = serde_json::json!({
        "jsonrpc": "2.0", "id": 9, "method": "resources/read",
        "params": {"uri": state.capture_resources[0].uri},
    });
    let response =
        super::mcp_protocol::agent_mcp_handle_message(&request.to_string(), &mut state, &[])
            .unwrap();
    assert_eq!(response["id"], 9);
    assert!(response.get("result").is_none());
    for key in ["status", "resource", "privacy", "max_privacy"] {
        assert_eq!(response["error"]["data"][key], default_error[key]);
    }

    let direct_allowed = agent_mcp_resource_read(
        &serde_json::json!({
            "uri": "arcweft://session/cli/frame/0/color.png",
            "max_privacy": "sensitive"
        }),
        &mut state,
    )
    .expect("direct resources/read accepts explicit sensitive read");
    let moderated_uri = direct_allowed["contents"][0]["uri"]
        .as_str()
        .expect("moderated resource uri");
    let capture = &state.capture_resources[0];
    let cached = state
        .published_resources
        .get_by_source_uri(&capture.uri)
        .unwrap();
    assert_eq!(moderated_uri, cached.resource().uri.as_str());
    assert_ne!(moderated_uri, capture.uri.as_str());
    assert_missing_image_metadata_read(&direct_allowed);
    assert!(matches!(
        agent_mcp_resource_read(&serde_json::json!({"uri": moderated_uri}), &mut state),
        Err(ResourceReadError::Blocked {
            privacy: PrivacyClass::Sensitive,
            max_privacy: PrivacyClass::Project,
            ..
        })
    ));
    let moderated_read = agent_mcp_resource_read(
        &serde_json::json!({
            "uri": moderated_uri,
            "max_privacy": "sensitive"
        }),
        &mut state,
    )
    .expect("raw read caches moderated URI for follow-up read");
    assert_eq!(
        moderated_read["contents"][0]["uri"],
        serde_json::json!(moderated_uri)
    );
}

#[test]
fn agent_mcp_strict_mode_withholds_color_capture_without_visual_classifier() {
    let mut state = AgentMcpState {
        report: Some(test_agent_observation_report(None)),
        capture_resources: vec![test_agent_raw_rgba_capture_resource(AgentImageKind::Color)],
        ..AgentMcpState::default()
    };

    let result = agent_mcp_call_resource_read(
        &serde_json::json!({
            "uri": "arcweft://session/cli/frame/0/object.customer.secret.color.rgba",
            "max_privacy": "sensitive"
        }),
        &mut state,
    )
    .expect("strict mode returns a policy placeholder");

    assert!(!result.is_error);
    let metadata = mcp_tool_metadata_json(&result);
    assert_eq!(
        metadata["content_policy"]["disposition"],
        serde_json::json!("review")
    );
    assert!(
        metadata["content_policy"]["reason_codes"]
            .as_array()
            .expect("reason codes")
            .contains(&serde_json::json!("classifier_no_applicable_run"))
    );
    let body = mcp_tool_resource_text_json(&result);
    assert_eq!(
        body["content_policy"]["disposition"],
        serde_json::json!("review")
    );
}

#[test]
fn agent_mcp_local_dev_mode_allows_color_capture_and_preserves_admitted_metadata() {
    let capture = test_agent_raw_rgba_capture_resource(AgentImageKind::Color);
    let expected_metadata =
        serde_json::to_value(&capture.image).expect("issued metadata serializes");
    let mut state = AgentMcpState {
        content_policy_mode: AgentContentPolicyMode::LocalDev,
        report: Some(test_agent_observation_report(None)),
        capture_resources: vec![capture],
        ..AgentMcpState::default()
    };

    let result = agent_mcp_call_resource_read(
        &serde_json::json!({
            "uri": "arcweft://session/cli/frame/0/object.customer.secret.color.rgba",
            "max_privacy": "sensitive"
        }),
        &mut state,
    )
    .expect("local-dev mode publishes color capture");

    assert!(!result.is_error);
    let metadata = mcp_tool_metadata_json(&result);
    assert_eq!(
        metadata["content_policy"]["disposition"],
        serde_json::json!("allow")
    );
    assert_eq!(metadata["image"]["kind"], serde_json::json!("color"));
    assert_eq!(
        metadata["image"]["scope"]["kind"],
        serde_json::json!("object")
    );
    assert_eq!(metadata["image"], expected_metadata);
    let resource = mcp_tool_resource_value(&result);
    assert!(
        resource["resource"]["uri"]
            .as_str()
            .expect("published URI")
            .starts_with("arcweft://moderated/")
    );
    assert!(
        !resource["resource"]["uri"]
            .as_str()
            .unwrap()
            .contains("customer.secret")
    );
    assert_eq!(
        resource["resource"]["mimeType"],
        serde_json::json!("application/octet-stream")
    );
    assert_eq!(resource["resource"]["blob"], serde_json::json!("IECA/w=="));
}

#[test]
fn agent_mcp_local_dev_mode_withholds_secret_image_metadata() {
    let mut capture = test_agent_raw_rgba_capture_resource(AgentImageKind::Color);
    capture.image.as_mut().unwrap().scope = AgentImageScope::Object {
        id: "api_key=not-a-real-key".into(),
    };
    let uri = capture.uri.clone();
    let mut state = AgentMcpState {
        content_policy_mode: AgentContentPolicyMode::LocalDev,
        report: Some(test_agent_observation_report(None)),
        capture_resources: vec![capture],
        ..AgentMcpState::default()
    };
    let result = agent_mcp_call_resource_read(
        &serde_json::json!({"uri": uri, "max_privacy": "sensitive"}),
        &mut state,
    )
    .expect("policy returns a structured publication decision");
    let metadata = mcp_tool_metadata_json(&result);
    assert_eq!(metadata["content_policy"]["disposition"], "block");
    assert!(metadata["image"].is_null());
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains("api_key=not-a-real-key")
    );
    let resource = mcp_tool_resource_value(&result);
    assert_eq!(resource["resource"]["mimeType"], "application/json");
    assert!(resource["resource"]["blob"].is_null());
}

#[test]
fn agent_mcp_local_dev_mode_still_withholds_auxiliary_captures() {
    let mut state = AgentMcpState {
        content_policy_mode: AgentContentPolicyMode::LocalDev,
        report: Some(test_agent_observation_report(None)),
        capture_resources: vec![test_agent_raw_rgba_capture_resource(
            AgentImageKind::ObjectId,
        )],
        ..AgentMcpState::default()
    };

    let result = agent_mcp_call_resource_read(
        &serde_json::json!({
            "uri": "arcweft://session/cli/frame/0/object.customer.secret.object_id.rgba",
            "max_privacy": "sensitive"
        }),
        &mut state,
    )
    .expect("local-dev mode returns a policy placeholder for auxiliary captures");

    assert!(!result.is_error);
    let metadata = mcp_tool_metadata_json(&result);
    assert!(
        metadata["content_policy"]["reason_codes"]
            .as_array()
            .expect("reason codes")
            .contains(&serde_json::json!("auxiliary_capture_not_publishable"))
    );
    let body = mcp_tool_resource_text_json(&result);
    assert_eq!(
        body["content_policy"]["code"],
        serde_json::json!("auxiliary_capture_not_publishable")
    );
}

#[test]
fn agent_mcp_session_context_resource_redacts_source_and_enforces_privacy() {
    let mut report = test_agent_observation_report(Some(1500));
    report.source = "C:\\Users\\sanze\\secret\\game.arcw".to_owned();
    report.signals.push(AgentAssignment {
        name: "signal.current_flow".to_owned(),
        value: arcweft_agent_protocol::value::AgentValue::Entity(
            arcweft_agent_protocol::ids::PublicId::new("flow.opening").unwrap(),
        ),
    });
    let mut state = AgentMcpState {
        report: Some(report),
        project_context: Some(test_agent_mcp_project_context()),
        trace_resources: vec![AgentResource {
            uri: test_agent_resource_uri("arcweft://run/run.test/trace.arcwx"),
            kind: AgentResourceKind::Trace,
            mime_type: "application/vnd.arcweft.agent-trace+json".to_owned(),
            hash: "trace:test".to_owned(),
            image: None,
            body: AgentResourceBody::Json(serde_json::json!([])),
        }],
        ..AgentMcpState::default()
    };

    let resources = agent_mcp_current_resources(&state).expect("resources build");
    let context = resources
        .iter()
        .find(|resource| resource.kind == AgentResourceKind::SessionContext)
        .expect("session context resource is listed");
    assert_eq!(context.uri, "arcweft://session/cli/context.json");
    let AgentResourceBody::Json(body) = &context.body else {
        panic!("session context is JSON");
    };
    assert_eq!(body["privacy_class"], serde_json::json!("project"));
    assert_eq!(body["latest_observation"]["tick"], serde_json::json!(3));
    assert_eq!(
        body["latest_observation"]["source_present"],
        serde_json::json!(true)
    );
    assert_eq!(
        body["resources"]["trace_resource_count"],
        serde_json::json!(1)
    );
    assert_eq!(
        body["project"]["project_graph"]["summary_symbol_id"],
        serde_json::json!("project:summary")
    );
    assert_eq!(
        body["project"]["project_graph"]["project_summary"]["entity_count"],
        serde_json::json!(2)
    );
    assert!(
        !serde_json::to_string(body)
            .expect("context serializes")
            .contains("secret")
    );

    let blocked = agent_mcp_call_resource_read(
        &serde_json::json!({
            "uri": "arcweft://session/cli/context.json",
            "max_privacy": "public"
        }),
        &mut state,
    )
    .expect("privacy block serializes");
    assert!(blocked.is_error);
    assert_eq!(
        mcp_text_json(&blocked)["privacy"],
        serde_json::json!("project")
    );

    let allowed = agent_mcp_call_resource_read(
        &serde_json::json!({
            "uri": "arcweft://session/cli/context.json",
            "max_privacy": "project"
        }),
        &mut state,
    )
    .expect("project context read succeeds");
    assert!(!allowed.is_error);

    let session_info = agent_mcp_call_session_info(&mut state).expect("session info reads");
    let info = mcp_text_json(&session_info);
    assert_eq!(
        info["project"]["project_graph"]["project_summary"]["agent_action_count"],
        serde_json::json!(1)
    );
}

fn test_agent_mcp_project_context() -> AgentMcpProjectContext {
    AgentMcpProjectContext {
        project_entities: serde_json::json!({
            "count": 2,
            "kind_counts": {
                "flow": 1,
                "choice_option": 1,
            },
        }),
        project_graph: serde_json::json!({
            "symbol_count": 3,
            "edge_count": 2,
            "summary_symbol_id": "project:summary",
            "project_summary": {
                "entity_count": 2,
                "agent_action_count": 1,
                "project_callable_count": 0,
                "relation_count": 1,
                "dependency_edge_count": 0,
                "dynamic_control_flow_count": 0,
                "debug_query_count": 0,
            },
            "symbol_kind_counts": {
                "project_summary": 1,
                "flow": 1,
                "choice_option": 1,
            },
            "edge_kind_counts": {
                "contains_entity": 2,
            },
        }),
    }
}

#[test]
fn agent_mcp_session_context_resource_is_available_for_trace_only_session() {
    let mut state = AgentMcpState {
        trace_resources: vec![AgentResource {
            uri: test_agent_resource_uri("arcweft://run/run.trace/trace.arcwx"),
            kind: AgentResourceKind::Trace,
            mime_type: "application/vnd.arcweft.agent-trace+json".to_owned(),
            hash: "trace:run.trace".to_owned(),
            image: None,
            body: AgentResourceBody::Json(serde_json::json!([])),
        }],
        ..AgentMcpState::default()
    };

    let resources = agent_mcp_current_resources(&state).expect("resources build");
    assert!(resources.iter().any(|resource| {
        resource.kind == AgentResourceKind::SessionContext
            && resource.uri == "arcweft://session/mcp/context.json"
    }));
    let read = agent_mcp_resource_read(
        &serde_json::json!({"uri": "arcweft://session/mcp/context.json"}),
        &mut state,
    )
    .expect("trace-only context reads through resources/read");
    let contents = read["contents"].as_array().expect("contents array");
    let context: serde_json::Value =
        serde_json::from_str(contents[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(context["kind"], "session_context");
    assert_eq!(context["observed"], false);
    assert_eq!(
        context.get("latest_observation"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(context["resources"]["trace_resource_count"], 1);
    assert_eq!(
        context["resources"]["trace_resources"][0]["uri"],
        "arcweft://run/run.trace/trace.arcwx"
    );
    assert_eq!(context["resources"]["capture_resource_count"], 0);
}

#[test]
fn agent_mcp_allowed_trace_keeps_canonical_uri_across_list_and_read() {
    let canonical_uri = "arcweft://run/run.trace/trace.arcwx";
    let trace = trace_resource(&[AgentTraceRecord {
        schema_version: 1,
        run_id: AgentRunId::new("run.trace").expect("test run ID is canonical"),
        session_id: None,
        sequence: 0,
        tick: None,
        kind: arcweft_agent_protocol::trace::AgentTraceKind::RunFinished,
        payload_hash: StableHash::new("blake3:trace-run-finished")
            .expect("test payload hash is nonempty"),
        payload: serde_json::json!({
            "status": "ok"
        }),
        blob_refs: Vec::new(),
    }])
    .expect("same-run typed trace resource serializes");
    assert_eq!(trace.uri, canonical_uri);
    let mut state = AgentMcpState {
        trace_resources: vec![trace],
        ..AgentMcpState::default()
    };

    let listed = agent_mcp_resource_list(&mut state).expect("resource list serializes");
    let trace_descriptor = listed["resources"]
        .as_array()
        .expect("resources array")
        .iter()
        .find(|descriptor| descriptor["uri"] == canonical_uri)
        .expect("canonical trace URI is listed");
    assert_eq!(
        trace_descriptor["mimeType"],
        serde_json::json!("application/vnd.arcweft.agent-trace+json")
    );
    let published = state
        .published_resources
        .get(canonical_uri)
        .expect("canonical trace publication is cached");
    let published = &published.published;
    assert_eq!(
        published.policy().disposition,
        arcweft_content_policy::PolicyDisposition::Allow
    );
    assert!(published.policy().reason_codes.is_empty());

    let read = agent_mcp_resource_read(
        &serde_json::json!({
            "uri": canonical_uri,
            "max_privacy": "project"
        }),
        &mut state,
    )
    .expect("canonical trace URI reads");
    assert_eq!(read["contents"][0]["uri"], serde_json::json!(canonical_uri));
    assert_eq!(
        read["contents"][0]["mimeType"],
        serde_json::json!("application/vnd.arcweft.agent-trace+json")
    );
    assert_eq!(
        mcp_read_text_json(&read)[0]["payload"]["status"],
        serde_json::json!("ok")
    );
}

#[test]
fn agent_mcp_trace_resource_read_audits_allowed_and_sensitive_denied() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let allowed_uri = "arcweft://run/run.trace_audit/trace.arcwx";
    let sensitive_uri = "arcweft://run/run.trace_sensitive/trace.arcwx";
    let mut state = AgentMcpState {
        trace_resources: vec![AgentResource {
            uri: test_agent_resource_uri(allowed_uri),
            kind: AgentResourceKind::Trace,
            mime_type: "application/vnd.arcweft.agent-trace+json".to_owned(),
            hash: "trace:audit:allowed".to_owned(),
            image: None,
            body: AgentResourceBody::Json(serde_json::json!([{
                "kind": "run_finished",
                "privacy_class": "project",
                "payload": {"status": "ok"}
            }])),
        }],
        ..AgentMcpState::default()
    };

    let allowed = agent_mcp_call_resource_read(
        &serde_json::json!({
            "uri": allowed_uri,
            "max_privacy": "project",
            "path": db_path.display().to_string()
        }),
        &mut state,
    )
    .expect("allowed trace read succeeds");
    assert!(!allowed.is_error);

    state.trace_resources = vec![AgentResource {
        uri: test_agent_resource_uri(sensitive_uri),
        kind: AgentResourceKind::Trace,
        mime_type: "application/vnd.arcweft.agent-trace+json".to_owned(),
        hash: "trace:audit:sensitive".to_owned(),
        image: None,
        body: AgentResourceBody::Json(serde_json::json!([{
            "kind": "diagnostic_emitted",
            "privacy_class": "sensitive",
            "payload": {"message": "restricted trace detail"}
        }])),
    }];
    let denied = agent_mcp_call_resource_read(
        &serde_json::json!({
            "uri": sensitive_uri,
            "max_privacy": "project",
            "path": db_path.display().to_string()
        }),
        &mut state,
    )
    .expect("privacy denial serializes");
    assert!(denied.is_error);
    assert_eq!(
        mcp_text_json(&denied)["privacy"],
        serde_json::json!("sensitive")
    );

    let store = DebugStore::open(&db_path).expect("debug store opens");
    let events = store
        .session_timeline_with_max_privacy(
            Some("session.mcp.resource_read"),
            None,
            10,
            PrivacyClass::Sensitive,
        )
        .expect("trace resource read audit timeline");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].payload["surface"], "arcweft.resource.read");
    assert_eq!(events[0].payload["requested_uri"], allowed_uri);
    assert_eq!(events[0].payload["outcome"], "allowed");
    assert_eq!(events[1].payload["requested_uri"], sensitive_uri);
    assert_eq!(events[1].payload["privacy"], "sensitive");
    assert_eq!(events[1].payload["max_privacy"], "project");
    assert_eq!(events[1].payload["outcome"], "blocked");
    drop(store);
}

#[test]
fn agent_mcp_rag_query_returns_explainable_context_pack() {
    let mut report = test_agent_observation_report(None);
    report.final_status = "running".to_owned();
    report.signals.push(AgentAssignment {
        name: "signal.current_flow".to_owned(),
        value: arcweft_agent_protocol::value::AgentValue::Entity(
            arcweft_agent_protocol::ids::PublicId::new("flow.opening").unwrap(),
        ),
    });
    report.logs.push(arcweft_core::effect::RuntimeLog {
        level: "info".to_owned(),
        message: "opened route".to_owned(),
        fields: Vec::new(),
    });
    report.diagnostics.push(AgentDiagnostic {
        step: 3,
        severity: AgentDiagnosticSeverity::Warning,
        source: Some("flow.opening".to_owned()),
        code: Some("layout-warning".to_owned()),
        capture_scope: None,
        effect_id: None,
        message: "route label needs layout review".to_owned(),
    });
    let mut state = AgentMcpState {
        report: Some(report),
        ..AgentMcpState::default()
    };

    let rag_result = agent_mcp_call_rag_query(
        &serde_json::json!({
            "query": "current_flow route",
            "roots": ["  signal.current_flow  "],
            "limit": 4,
            "max_context_bytes": 4096
        }),
        &mut state,
        &[],
    )
    .expect("RAG query succeeds");
    let pack = mcp_text_json(&rag_result);

    assert_eq!(pack["schema_version"], serde_json::json!(1));
    assert_eq!(
        pack["query"]["text"],
        serde_json::json!("current_flow route")
    );
    assert_eq!(
        pack["query"]["roots"],
        serde_json::json!(["signal.current_flow"])
    );
    assert!(
        pack["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    );
    assert!(pack["items"].as_array().unwrap().iter().any(|item| {
        item["entity_ids"] == serde_json::json!(["signal.current_flow"])
            && item["channels"]
                .as_array()
                .is_some_and(|channels| channels.contains(&serde_json::json!("exact_entity")))
    }));
    assert_eq!(state.rag_context_packs.len(), 1);
}

#[test]
fn agent_mcp_rag_explain_and_context_read_use_cached_pack() {
    let mut report = test_agent_observation_report(None);
    report.logs.push(arcweft_core::effect::RuntimeLog {
        level: "info".to_owned(),
        message: "opening route debug context body".to_owned(),
        fields: Vec::new(),
    });
    let mut state = AgentMcpState {
        report: Some(report),
        ..AgentMcpState::default()
    };
    let rag_result = agent_mcp_call_rag_query(
        &serde_json::json!({
            "query": "opening route debug",
            "limit": 4,
            "max_context_bytes": 4096
        }),
        &mut state,
        &[],
    )
    .expect("RAG query succeeds");
    let pack = mcp_text_json(&rag_result);
    let chunk_id = pack["items"][0]["chunk_id"]
        .as_str()
        .expect("first item chunk id")
        .to_owned();

    let explain_result =
        agent_mcp_call_rag_explain(&serde_json::json!({}), &state).expect("explain succeeds");
    let explain = mcp_text_json(&explain_result);
    assert_eq!(
        explain["query"]["text"],
        serde_json::json!("opening route debug")
    );
    assert!(explain["items"][0].get("body").is_none());
    assert!(
        explain["items"][0]["body_bytes"]
            .as_u64()
            .is_some_and(|bytes| bytes > 0)
    );

    let read_result = agent_mcp_call_rag_context_read(
        &serde_json::json!({
            "chunk_id": chunk_id,
            "max_bytes": 12
        }),
        &state,
    )
    .expect("context read succeeds");
    let read = mcp_text_json(&read_result);
    assert_eq!(read["returned_bytes"], serde_json::json!(12));
    assert_eq!(read["truncated"], serde_json::json!(true));
}

#[test]
fn agent_mcp_rag_query_persists_observation_context_to_debug_store() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let mut report = test_agent_observation_report(None);
    report.logs.push(arcweft_core::effect::RuntimeLog {
        level: "info".to_owned(),
        message: "persisted observation route context body".to_owned(),
        fields: Vec::new(),
    });
    let mut state = AgentMcpState {
        report: Some(report),
        ..AgentMcpState::default()
    };
    let query_result = agent_mcp_call_rag_query(
        &serde_json::json!({
            "query": "persisted observation route",
            "path": db_path.display().to_string(),
            "limit": 4,
            "max_context_bytes": 4096,
            "max_privacy": "project"
        }),
        &mut state,
        &[],
    )
    .expect("persisted MCP RAG query succeeds");
    let pack = mcp_text_json(&query_result);
    let query_id = pack["query"]["query_id"]
        .as_str()
        .expect("query id")
        .to_owned();
    let expected = serde_json::to_value(&state.report.as_ref().unwrap().logs[0]).unwrap();
    let selected = pack["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| {
            item["kind"] == "agent_trace"
                && item["body"]
                    .as_str()
                    .and_then(|body| serde_json::from_str::<serde_json::Value>(body).ok())
                    .as_ref()
                    == Some(&expected)
        })
        .expect("selected runtime log");
    let chunk_id = selected["chunk_id"].as_str().unwrap();
    assert_eq!(state.rag_context_packs.len(), 1);
    let store = DebugStore::open(&db_path).expect("debug store opens");
    let db_counts = store.stats().expect("debug stats");
    assert_eq!(db_counts.rag_queries, 1);
    assert!(db_counts.chunks > 0);
    drop(store);

    let empty_state = AgentMcpState::default();
    let explain_result = agent_mcp_call_rag_explain(
        &serde_json::json!({
            "query_id": query_id,
            "path": db_path.display().to_string(),
            "max_privacy": "project"
        }),
        &empty_state,
    )
    .expect("persisted MCP RAG explain succeeds");
    let explain = mcp_text_json(&explain_result);
    assert_eq!(explain["source"], serde_json::json!("debug_store"));
    assert_eq!(
        explain["query"]["text"],
        serde_json::json!("persisted observation route")
    );

    let read_result = agent_mcp_call_rag_context_read(
        &serde_json::json!({
            "query_id": explain["query"]["query_id"].as_str().unwrap(),
            "chunk_id": chunk_id,
            "path": db_path.display().to_string(),
            "max_privacy": "project",
            "max_bytes": 4096
        }),
        &empty_state,
    )
    .expect("persisted MCP RAG context read succeeds");
    let read = mcp_text_json(&read_result);
    assert_eq!(read["body"], selected["body"]);
    assert_eq!(read["privacy"], selected["privacy"]);
    assert_eq!(read["truncated"], serde_json::json!(false));
}

#[test]
fn agent_mcp_rag_query_reads_preindexed_debug_store_chunks() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("debug store");
    let program_hash = StableHash::new("blake3:mcp-rag-preindexed-program").expect("hash");
    store
        .upsert_program(&program_hash, None, Some("."), 0)
        .expect("program");
    store
        .upsert_chunk(&DebugChunk {
            id: ChunkId::new("chunk:mcp-preindexed-choice"),
            program_hash: Some(program_hash.clone()),
            source_kind: ChunkSourceKind::Symbol,
            source_key: "choice.opening.listen".to_owned(),
            title: "choice.opening.listen".to_owned(),
            body: "Preindexed source symbol for opening choice listen action".to_owned(),
            content_hash: StableHash::new("blake3:mcp-rag-preindexed-chunk").expect("hash"),
            semantic_hash: None,
            source_anchor: None,
            entity_ids: vec![PublicId::new("choice.opening.listen").expect("public id")],
            privacy: PrivacyClass::Project,
            metadata: BTreeMap::new(),
            created_unix_ms: 0,
        })
        .expect("chunk");
    drop(store);

    let mut state = AgentMcpState::default();
    let query_result = agent_mcp_call_rag_query(
        &serde_json::json!({
            "query": "choice.opening",
            "roots": ["choice.opening.listen"],
            "path": db_path.display().to_string(),
            "limit": 4,
            "max_context_bytes": 4096,
            "max_privacy": "project"
        }),
        &mut state,
        &[],
    )
    .expect("MCP RAG query reads preindexed chunks");
    let pack = mcp_text_json(&query_result);
    assert!(
        pack["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["chunk_id"] == "chunk:mcp-preindexed-choice"
                    && item["kind"] == "symbol"
                    && item["channels"].as_array().is_some_and(|channels| {
                        channels.contains(&serde_json::json!("exact_entity"))
                    })
            })
        }),
        "MCP RAG query should return the preindexed project symbol chunk: {pack}"
    );
    assert_eq!(state.rag_context_packs.len(), 1);
    let store = DebugStore::open(&db_path).expect("debug store reopens");
    assert_eq!(store.stats().expect("stats").rag_queries, 1);
}

#[test]
fn agent_mcp_rag_query_uses_local_embedding_debug_store_channel() {
    use crate::app::local_embedding::LocalHashEmbeddingProvider;
    use arcweft_debug_model::embedding::{EmbeddingInput, EmbeddingProvider};

    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("debug store");
    let program_hash = StableHash::new("blake3:mcp-rag-local-embedding-program").expect("hash");
    store
        .upsert_program(&program_hash, None, Some("."), 0)
        .expect("program");
    let chunk = DebugChunk {
        id: ChunkId::new("chunk:mcp-local-embedding"),
        program_hash: Some(program_hash),
        source_kind: ChunkSourceKind::Documentation,
        source_key: "mcp-local-embedding".to_owned(),
        title: "MCP local embedding context".to_owned(),
        body: "MCP local vector body for Agent RAG".to_owned(),
        content_hash: StableHash::new("blake3:mcp-rag-local-embedding-chunk").expect("hash"),
        semantic_hash: None,
        source_anchor: None,
        entity_ids: Vec::new(),
        privacy: PrivacyClass::Project,
        metadata: BTreeMap::new(),
        created_unix_ms: 0,
    };
    store.upsert_chunk(&chunk).expect("chunk");
    let model = EmbeddingModelDescriptor {
        model_id: "fixture-local-hash".to_owned(),
        model_revision: "1".to_owned(),
        dimensions: 8,
    };
    let mut provider = LocalHashEmbeddingProvider::new(model);
    let embeddings = provider
        .embed(&[EmbeddingInput::from_chunk(&chunk)])
        .expect("local embedding");
    for embedding in &embeddings {
        store.upsert_embedding(embedding).expect("embedding");
    }
    drop(store);

    let mut state = AgentMcpState::default();
    let query_result = agent_mcp_call_rag_query(
        &serde_json::json!({
            "query": "MCP local vector body",
            "path": db_path.display().to_string(),
            "local_embedding": true,
            "local_embedding_model_id": "fixture-local-hash",
            "local_embedding_model_revision": "1",
            "local_embedding_dimensions": 8,
            "limit": 4,
            "max_context_bytes": 4096,
            "max_privacy": "project"
        }),
        &mut state,
        &[],
    )
    .expect("MCP RAG query uses local embedding channel");
    let pack = mcp_text_json(&query_result);
    assert!(
        pack["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["chunk_id"] == "chunk:mcp-local-embedding"
                    && item["channels"]
                        .as_array()
                        .is_some_and(|channels| channels.contains(&serde_json::json!("vector")))
            })
        }),
        "MCP RAG query should return vector-enriched context: {pack}"
    );
    let store = DebugStore::open(&db_path).expect("debug store reopens");
    let query_id = pack["query"]["query_id"].as_str().expect("query id");
    let audit = store
        .rag_query_audit_with_max_privacy(query_id, PrivacyClass::Project)
        .expect("RAG audit");
    let session_id = audit.session_id.expect("MCP RAG session id");
    assert_eq!(audit.run_id, None);
    let session = store
        .session(&session_id)
        .expect("read MCP RAG session")
        .expect("persisted MCP RAG session");
    assert_eq!(session.profile, "rag");
    assert_eq!(session.transport, "mcp");
    assert_eq!(session.status, DebugSessionStatus::Finished);
    assert_eq!(session.metadata["query_id"], query_id);
}

#[test]
fn agent_mcp_rag_query_records_local_embedding_fallback_diagnostic() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("debug store");
    let program_hash =
        StableHash::new("blake3:mcp-rag-local-embedding-fallback-program").expect("hash");
    store
        .upsert_program(&program_hash, None, Some("."), 0)
        .expect("program");
    store
        .upsert_chunk(&DebugChunk {
            id: ChunkId::new("chunk:mcp-local-embedding-fallback"),
            program_hash: Some(program_hash),
            source_kind: ChunkSourceKind::Documentation,
            source_key: "mcp-local-embedding-fallback".to_owned(),
            title: "MCP local embedding fallback context".to_owned(),
            body: "MCP local fallback lexical body".to_owned(),
            content_hash: StableHash::new("blake3:mcp-rag-local-embedding-fallback-chunk")
                .expect("hash"),
            semantic_hash: None,
            source_anchor: None,
            entity_ids: Vec::new(),
            privacy: PrivacyClass::Project,
            metadata: BTreeMap::new(),
            created_unix_ms: 0,
        })
        .expect("chunk");
    drop(store);

    let mut state = AgentMcpState::default();
    let query_result = agent_mcp_call_rag_query(
        &serde_json::json!({
            "query": "MCP local fallback lexical body",
            "path": db_path.display().to_string(),
            "local_embedding": true,
            "local_embedding_model_id": "fixture-local-hash",
            "local_embedding_model_revision": "1",
            "local_embedding_dimensions": 8,
            "limit": 4,
            "max_context_bytes": 4096,
            "max_privacy": "project"
        }),
        &mut state,
        &[],
    )
    .expect("MCP RAG query falls back from missing local embeddings");
    let pack = mcp_text_json(&query_result);
    assert!(
        pack["items"].as_array().is_some_and(|items| {
            items
                .iter()
                .any(|item| item["chunk_id"] == "chunk:mcp-local-embedding-fallback")
        }),
        "MCP RAG query should still return lexical context: {pack}"
    );
    let store = DebugStore::open(&db_path).expect("debug store reopens");
    let diagnostics = store
        .diagnostic_search_with_max_privacy(
            "AGENT_RAG_EMBEDDING_FALLBACK",
            4,
            PrivacyClass::Project,
        )
        .expect("diagnostic search");
    assert_eq!(diagnostics.len(), 1);
    assert!(matches!(&diagnostics[0].source_kind,
        arcweft_debug_sqlite::store::SearchSource::Diagnostic { code }
            if code.as_deref() == Some("AGENT_RAG_EMBEDDING_FALLBACK")));
    assert_eq!(diagnostics[0].hit.channel, SearchChannel::Diagnostics);
}

#[test]
fn agent_mcp_rag_query_reads_debug_store_graph_and_history_channels() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    seed_mcp_rag_graph_history_debug_store(&db_path);
    let hits = DebugStore::open(&db_path)
        .unwrap()
        .graph_search_with_max_privacy("offers_choice", 1, PrivacyClass::Project)
        .unwrap();
    let [edge] = hits.as_slice() else {
        panic!("matching graph edge")
    };

    let mut state = AgentMcpState::default();
    assert_mcp_rag_debug_store_item(
        &db_path,
        &mut state,
        "offers_choice",
        "graph_summary",
        edge.hit.chunk_id.as_str(),
        "graph",
    );
    assert_mcp_rag_debug_store_item(
        &db_path,
        &mut state,
        "change-opening-route-fix",
        "history",
        "history:history:opening-route-fix",
        "history",
    );
    assert_mcp_rag_debug_store_item(
        &db_path,
        &mut state,
        "glyph_wobble",
        "diagnostic",
        "diagnostic:diag:mcp-missing-shader",
        "diagnostics",
    );
    assert_mcp_rag_debug_store_item(
        &db_path,
        &mut state,
        "mcp-rich-text-visual",
        "test_result",
        "test_result:test:mcp-visual-regression",
        "diagnostics",
    );
}

fn assert_mcp_rag_debug_store_item(
    db_path: &std::path::Path,
    state: &mut AgentMcpState,
    query: &str,
    kind: &str,
    chunk_id: &str,
    channel: &str,
) {
    let result = agent_mcp_call_rag_query(
        &serde_json::json!({
            "query": query,
            "path": db_path.display().to_string(),
            "limit": 4,
            "max_context_bytes": 4096,
            "max_privacy": "project"
        }),
        state,
        &[],
    )
    .unwrap_or_else(|error| panic!("MCP RAG query `{query}` succeeds: {error}"));
    let pack = mcp_text_json(&result);
    assert!(
        pack["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["kind"] == kind
                    && item["chunk_id"] == chunk_id
                    && item["channels"]
                        .as_array()
                        .is_some_and(|channels| channels.contains(&serde_json::json!(channel)))
            })
        }),
        "MCP RAG query should expose {kind} debug-store context: {pack}"
    );
}

fn seed_mcp_rag_graph_history_debug_store(path: &std::path::Path) {
    let store = DebugStore::open(path).expect("debug store");
    let program_hash = StableHash::new("blake3:mcp-rag-graph-history-program").expect("hash");
    store
        .upsert_program(&program_hash, None, Some("."), 0)
        .expect("program");
    seed_mcp_rag_graph(&store, &program_hash);
    store
        .upsert_history_entry(&DebugHistoryEntry {
            history_id: "history:opening-route-fix".to_owned(),
            program_hash: Some(program_hash.clone()),
            symbol_id: Some("symbol:choice.listen".to_owned()),
            change_id: "change-opening-route-fix".to_owned(),
            operation_id: Some("op.route".to_owned()),
            ordinal: 9,
            semantic_hash_before: None,
            semantic_hash_after: None,
            summary: "Fixed opening route choice action".to_owned(),
            metadata: BTreeMap::new(),
            created_unix_ms: 0,
        })
        .expect("history entry");
    store
        .upsert_diagnostic(&DebugDiagnostic {
            diagnostic_id: "diag:mcp-missing-shader".to_owned(),
            program_hash: Some(program_hash.clone()),
            session_id: None,
            run_id: None,
            sequence: Some(5),
            code: Some("MCP_SHADER_MISSING".to_owned()),
            severity: "error".to_owned(),
            phase: "render".to_owned(),
            message: "missing MCP glyph wobble shader".to_owned(),
            source_path: Some("samples/rich-text-effects-animation/src/main.arcw".to_owned()),
            start_byte: Some(20),
            end_byte: Some(40),
            related_ids: vec![PublicId::new("@effect.wobble").expect("public id")],
            payload: serde_json::json!({ "shader": "glyph_wobble" }),
            created_unix_ms: 0,
        })
        .expect("diagnostic");
    store
        .upsert_test_result(&DebugTestResult {
            test_result_id: "test:mcp-visual-regression".to_owned(),
            program_hash: Some(program_hash),
            run_id: None,
            test_id: "mcp-rich-text-visual".to_owned(),
            kind: "visual".to_owned(),
            outcome: "failed".to_owned(),
            duration_millis: Some(88),
            diagnostic_ids: vec!["diag:mcp-missing-shader".to_owned()],
            artifact_refs: vec!["blob:mcp-visual-diff".to_owned()],
            summary: "MCP visual regression detected missing shader output".to_owned(),
            created_unix_ms: 0,
        })
        .expect("test result");
}

fn seed_mcp_rag_graph(store: &DebugStore, program_hash: &StableHash) {
    store
        .upsert_graph_symbol(&DebugGraphSymbol {
            symbol_id: "symbol:flow.opening".to_owned(),
            program_hash: program_hash.clone(),
            public_id: Some(PublicId::new("flow.opening").expect("public id")),
            qualified_name: Some("flow.opening".to_owned()),
            kind: "flow".to_owned(),
            type_json: None,
            source_path: None,
            source_content_hash: None,
            start_byte: None,
            end_byte: None,
            semantic_hash: None,
            summary: "Opening flow".to_owned(),
            metadata: BTreeMap::new(),
        })
        .expect("graph source");
    store
        .upsert_graph_symbol(&DebugGraphSymbol {
            symbol_id: "symbol:choice.listen".to_owned(),
            program_hash: program_hash.clone(),
            public_id: Some(PublicId::new("choice.opening.listen").expect("public id")),
            qualified_name: Some("choice.opening.listen".to_owned()),
            kind: "choice".to_owned(),
            type_json: None,
            source_path: None,
            source_content_hash: None,
            start_byte: None,
            end_byte: None,
            semantic_hash: None,
            summary: "Listen choice target".to_owned(),
            metadata: BTreeMap::new(),
        })
        .expect("graph target");
    store
        .upsert_graph_edge(&DebugGraphEdge {
            program_hash: program_hash.clone(),
            from_symbol_id: "symbol:flow.opening".to_owned(),
            to_symbol_id: "symbol:choice.listen".to_owned(),
            edge_kind: "offers_choice".to_owned(),
            weight: 1.25,
            metadata: BTreeMap::new(),
        })
        .expect("graph edge");
}

#[test]
fn agent_mcp_rag_explain_and_context_read_use_persisted_audit() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("debug store");
    let program_hash = StableHash::new("blake3:mcp-rag-audit-program").expect("hash");
    store
        .upsert_program(&program_hash, None, Some("."), 0)
        .expect("program");
    let chunk = DebugChunk {
        id: ChunkId::new("chunk:mcp-rag-audit"),
        program_hash: Some(program_hash.clone()),
        source_kind: ChunkSourceKind::Documentation,
        source_key: "docs.mcp".to_owned(),
        title: "MCP RAG persisted audit".to_owned(),
        body: "persisted debug store context body".to_owned(),
        content_hash: StableHash::new("blake3:mcp-rag-audit-chunk").expect("hash"),
        semantic_hash: None,
        source_anchor: None,
        entity_ids: vec![PublicId::new("@flow.persisted").expect("public id")],
        privacy: PrivacyClass::Public,
        metadata: BTreeMap::new(),
        created_unix_ms: 0,
    };
    store.upsert_chunk(&chunk).expect("chunk");
    let pack = RagContextPack {
        schema_version: 1,
        query: RagQuery {
            query_id: "rag:mcp:persisted".to_owned(),
            text: "persisted context".to_owned(),
            program_hash,
            roots: vec![PublicId::new("@flow.persisted").expect("root")],
            graph_depth: 1,
            limit: 4,
            max_context_bytes: 4096,
        },
        items: vec![RagContextItem {
            chunk_id: chunk.id.clone(),
            kind: chunk.source_kind,
            privacy: chunk.privacy,
            title: chunk.title.clone(),
            body: chunk.body.clone(),
            fused_score: 3.5,
            channels: BTreeSet::from([SearchChannel::Lexical]),
            entity_ids: chunk.entity_ids.clone(),
            source_anchor: None,
        }],
        truncated: false,
    };
    store
        .record_rag_context_pack(&pack, None, None, None, "selected", 77)
        .expect("record audit");
    drop(store);

    let state = AgentMcpState::default();
    let explain_result = agent_mcp_call_rag_explain(
        &serde_json::json!({
            "query_id": "rag:mcp:persisted",
            "path": db_path.display().to_string(),
            "max_privacy": "public"
        }),
        &state,
    )
    .expect("persisted explain succeeds");
    let explain = mcp_text_json(&explain_result);
    assert_eq!(explain["source"], serde_json::json!("debug_store"));
    assert_eq!(explain["status"], serde_json::json!("selected"));
    assert_eq!(explain["created_unix_ms"], serde_json::json!(77));
    assert_eq!(
        explain["query"]["text"],
        serde_json::json!("persisted context")
    );
    assert_eq!(
        explain["items"][0]["chunk_id"],
        serde_json::json!("chunk:mcp-rag-audit")
    );
    assert!(explain["items"][0].get("body").is_none());

    let read_result = agent_mcp_call_rag_context_read(
        &serde_json::json!({
            "query_id": "rag:mcp:persisted",
            "chunk_id": "chunk:mcp-rag-audit",
            "path": db_path.display().to_string(),
            "max_privacy": "public",
            "max_bytes": 9
        }),
        &state,
    )
    .expect("persisted context read succeeds");
    let read = mcp_text_json(&read_result);
    assert_eq!(read["body"], serde_json::json!("persisted"));
    assert_eq!(read["truncated"], serde_json::json!(true));
    assert_eq!(read["returned_bytes"], serde_json::json!(9));
}

#[cfg(feature = "agent-repl")]
#[test]
fn agent_repl_reedline_validator_uses_fragment_completion() {
    assert!(matches!(
        reedline::Validator::validate(&AgentReplReedlineValidator, "let value ="),
        reedline::ValidationResult::Incomplete
    ));
    assert!(matches!(
        reedline::Validator::validate(&AgentReplReedlineValidator, "let value = 1u32"),
        reedline::ValidationResult::Complete
    ));
}

#[cfg(feature = "agent-repl")]
#[test]
fn agent_repl_reedline_completer_uses_tooling_candidates() {
    let mut completer = AgentReplReedlineCompleter {
        context: AgentReplCompletionContext::default(),
    };

    let suggestions = reedline::Completer::complete(&mut completer, "state_", 6);

    assert!(suggestions.iter().any(|suggestion| {
        suggestion.value == "state_path"
            && suggestion.display_value() == "state_path"
            && suggestion.span.start == 0
            && suggestion.span.end == 6
    }));
}

#[test]
fn agent_repl_startup_and_command_accept_the_same_typed_endpoints() {
    let options = test_repl_options();
    for target in [
        "stdio:arcw agent mcp",
        "stdio arcw agent mcp",
        "mcp:arcw agent mcp",
    ] {
        assert_eq!(
            parse_connection(target, &options).unwrap(),
            Some(AgentReplConnection::StdioMcp {
                program: "arcw".into(),
                args: vec!["agent".into(), "mcp".into()]
            })
        );
    }
    for source in ["story book.arcw", "source story book.arcw"] {
        assert_eq!(
            parse_connection(source, &options).unwrap(),
            Some(AgentReplConnection::Source {
                path: "story book.arcw".into()
            })
        );
    }
    assert_eq!(
        parse_connection("current", &options),
        Err(CliConnectError::NoCurrentSource)
    );
    assert_eq!(
        parse_connection("stdio:arcw agent mcp | tee out", &options),
        Err(CliConnectError::ShellMetacharacter {
            segment: "|".into()
        })
    );
    assert_eq!(
        parse_connection("profile test --manifest story.toml", &options).unwrap(),
        Some(AgentReplConnection::Profile {
            id: "test".into(),
            manifest: "story.toml".into()
        })
    );
    let mut options = options;
    options.path = Some("story.arcw".into());
    assert_eq!(parse_connection("current", &options), Ok(None));
}

#[test]
fn agent_repl_project_hash_change_preserves_only_literal_bindings() {
    let mut state = AgentReplState::default();
    state.bindings.insert(
        "count".to_owned(),
        test_repl_binding("count", "local", true, Some("literal")),
    );
    state.bindings.insert(
        "hero".to_owned(),
        test_repl_binding("hero", "local", true, Some("project_ref")),
    );
    state.bindings.insert(
        "screen".to_owned(),
        test_repl_binding("screen", "local", true, Some("observation")),
    );
    state.bindings.insert(
        "doc".to_owned(),
        test_repl_binding("doc", "local", true, Some("resource")),
    );
    state.bindings.insert(
        "ctx".to_owned(),
        test_repl_binding("ctx", "local", true, Some("rag_context")),
    );
    state.bindings.insert(
        "tmp".to_owned(),
        test_repl_binding("tmp", "cell", false, None),
    );
    state.bindings.insert(
        "loaded".to_owned(),
        test_repl_binding("loaded", "loaded_agent", false, None),
    );

    let mut before = state.bindings.clone();
    let decisions = agent_repl_reconcile_project_bound_bindings(
        &mut state,
        Some("program.old"),
        Some("program.new"),
    );

    assert_eq!(state.bindings.len(), 1);
    assert!(state.bindings.contains_key("count"));
    for decision in decisions {
        let binding = before
            .remove(&decision.name)
            .expect("one decision per binding");
        assert_eq!(decision.binding_kind, binding.binding_kind);
        assert_eq!(decision.snapshot_kind, binding.snapshot_kind);
        assert_eq!(decision.status, binding.status);
        assert_eq!(decision.old_program_hash, "program.old");
        assert_eq!(decision.new_program_hash, "program.new");
        let kept = state.bindings.contains_key(&decision.name);
        assert_eq!(
            decision.decision,
            if kept { "preserved" } else { "dropped" }
        );
    }
    assert!(before.is_empty());
}

#[test]
fn agent_repl_project_hash_unchanged_keeps_bindings_without_decisions() {
    let mut state = AgentReplState::default();
    state.bindings.insert(
        "screen".to_owned(),
        test_repl_binding("screen", "local", true, Some("observation")),
    );

    let decisions = agent_repl_reconcile_project_bound_bindings(
        &mut state,
        Some("program.same"),
        Some("program.same"),
    );

    assert!(decisions.is_empty());
    assert!(state.bindings.contains_key("screen"));
}

#[test]
fn agent_repl_stdio_connect_reports_project_hash_binding_policy() {
    let mut state = AgentReplState::default();
    let first = agent_repl_apply_connection(
        1,
        ":connect first",
        Some(fake_repl_mcp_connection("program.old")),
        &mut state,
    );
    assert_eq!(first.status, "ok");
    assert_eq!(state.remote_program_hash.as_deref(), Some("program.old"));

    state.bindings.insert(
        "answer".to_owned(),
        test_repl_binding("answer", "local", true, Some("literal")),
    );
    state.bindings.insert(
        "frame".to_owned(),
        test_repl_binding("frame", "local", true, Some("observation")),
    );

    let second = agent_repl_apply_connection(
        2,
        ":connect second",
        Some(fake_repl_mcp_connection("program.new")),
        &mut state,
    );

    assert_eq!(second.status, "ok");
    assert_eq!(state.remote_program_hash.as_deref(), Some("program.new"));
    assert!(state.bindings.contains_key("answer"));
    assert!(!state.bindings.contains_key("frame"));
    let value = second.value.expect("connect report value");
    assert_eq!(
        value["binding_policy"]["program_hash_changed"],
        serde_json::json!(true)
    );
    assert_eq!(
        value["binding_policy"]["old_program_hash"],
        serde_json::json!("program.old")
    );
    assert_eq!(
        value["binding_policy"]["new_program_hash"],
        serde_json::json!("program.new")
    );
    let decisions = value["binding_policy"]["decisions"]
        .as_array()
        .expect("binding decisions are reported");
    assert!(
        decisions.iter().any(|decision| {
            decision["name"] == "answer" && decision["decision"] == "preserved"
        })
    );
    assert!(
        decisions
            .iter()
            .any(|decision| { decision["name"] == "frame" && decision["decision"] == "dropped" })
    );
}

fn test_repl_binding(
    name: &str,
    binding_kind: &str,
    serializable: bool,
    snapshot_kind: Option<&str>,
) -> AgentReplBinding {
    AgentReplBinding {
        name: name.to_owned(),
        binding_kind: binding_kind.to_owned(),
        source: "let value = 1".to_owned(),
        status: "ok".to_owned(),
        final_status: None,
        host_calls: 0,
        responses: 0,
        serializable,
        serialized_source: serializable.then(|| "1".to_owned()),
        snapshot_kind: snapshot_kind.map(str::to_owned),
        non_serializable_reason: (!serializable)
            .then(|| "test binding is intentionally not serializable".to_owned()),
    }
}

fn fake_repl_mcp_connection(program_hash: &str) -> AgentReplConnection {
    let info = AgentSessionInfo {
        session_id: format!("session.{program_hash}"),
        program_hash: program_hash.to_owned(),
        project_entities: Vec::new(),
        project_graph: AgentProjectGraph::default(),
        profile: Some("fake".to_owned()),
        capabilities: Vec::new(),
    };
    let StdioMcpEndpoint { program, args } = StdioMcpEndpoint::session_fixture(&info, []);
    AgentReplConnection::StdioMcp { program, args }
}

fn test_repl_options() -> AgentReplOptions {
    AgentReplOptions {
        path: None,
        profile: ProfileOptions::default(),
        entry: None,
        steps: 1,
        capture_step: None,
        mode: CliRuntimeStepMode::Drain,
        max_ops: 64,
        view_values: Vec::new(),
        viewport_width: AGENT_OBSERVE_DEFAULT_VIEWPORT_WIDTH,
        viewport_height: AGENT_OBSERVE_DEFAULT_VIEWPORT_HEIGHT,
        capture_time_seconds: None,
        debug_db: None,
        trace: None,
        read_only: false,
        connect: None,
        input: None,
        json: true,
    }
}

#[test]
fn agent_mcp_debug_repl_cells_reads_persisted_cells() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("debug store");
    let session_id = SessionId::new("session.mcp.repl").expect("session id");
    store
        .start_session(&session_id, None, "repl", "mcp", 0)
        .expect("session");
    for (ordinal, source) in [(1, "let observed = observe()"), (2, ":bindings")] {
        store
            .upsert_repl_cell(&DebugReplCell {
                cell_id: format!("repl:{}:{ordinal}", session_id.as_str()),
                session_id: session_id.clone(),
                run_id: None,
                ordinal,
                source: source.to_owned(),
                source_hash: StableHash::new(format!("blake3:mcp-repl-cell-{ordinal}"))
                    .expect("hash"),
                status: "ok".to_owned(),
                inferred_type: None,
                display: Some(serde_json::json!({ "ordinal": ordinal })),
                partially_effectful: ordinal == 1,
                diagnostic_ids: vec![format!("diag.{ordinal}")],
                created_unix_ms: ordinal,
            })
            .expect("repl cell");
    }
    drop(store);

    let result = agent_mcp_call_debug_repl_cells(&serde_json::json!({
        "path": db_path.display().to_string(),
        "session_id": "session.mcp.repl",
        "limit": 1
    }))
    .expect("debug REPL cells succeeds");
    let value = mcp_text_json(&result);
    assert_eq!(value["session_id"], serde_json::json!("session.mcp.repl"));
    assert_eq!(value["limit"], serde_json::json!(1));
    assert_eq!(value["cells"].as_array().expect("cells").len(), 1);
    assert_eq!(
        value["cells"][0]["cell_id"],
        serde_json::json!("repl:session.mcp.repl:1")
    );
    assert_eq!(
        value["cells"][0]["source"],
        serde_json::json!("let observed = observe()")
    );
    assert_eq!(
        value["cells"][0]["display"]["ordinal"],
        serde_json::json!(1)
    );
    assert_eq!(
        value["cells"][0]["partially_effectful"],
        serde_json::json!(true)
    );
    assert_eq!(
        value["cells"][0]["diagnostic_ids"][0],
        serde_json::json!("diag.1")
    );
}

#[test]
fn agent_mcp_debug_source_files_reads_program_inventory() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let program_hash = StableHash::new("blake3:mcp-source-program").expect("program hash");
    let content_hash = StableHash::new("blake3:mcp-source-content").expect("content hash");
    let store = DebugStore::open(&db_path).expect("debug store");
    store
        .upsert_program(&program_hash, None, Some("."), 0)
        .expect("program");
    store
        .upsert_source_file(&DebugSourceFile {
            program_hash: program_hash.clone(),
            path: "samples/agent-script/native-choice-dispatch.arcw".to_owned(),
            language: "arcw".to_owned(),
            content_hash: content_hash.clone(),
            byte_len: 1234,
            metadata: BTreeMap::from([("extension".to_owned(), serde_json::json!("arcw"))]),
        })
        .expect("source file");
    drop(store);

    let result = agent_mcp_call_debug_source_files(&serde_json::json!({
        "path": db_path.display().to_string(),
        "program_hash": program_hash.as_str()
    }))
    .expect("debug source files succeeds");
    let value = mcp_text_json(&result);
    assert_eq!(
        value["program_hash"],
        serde_json::json!(program_hash.as_str())
    );
    assert_eq!(value["max_privacy"], serde_json::json!("project"));
    let sources = value["sources"].as_array().expect("sources");
    assert_eq!(sources.len(), 1);
    assert_eq!(
        sources[0]["path"],
        serde_json::json!("samples/agent-script/native-choice-dispatch.arcw")
    );
    assert_eq!(sources[0]["language"], serde_json::json!("arcw"));
    assert_eq!(
        sources[0]["content_hash"],
        serde_json::json!(content_hash.as_str())
    );
    assert_eq!(sources[0]["byte_len"], serde_json::json!(1234));
    assert_eq!(
        sources[0]["metadata"]["extension"],
        serde_json::json!("arcw")
    );

    let public_result = agent_mcp_call_debug_source_files(&serde_json::json!({
        "path": db_path.display().to_string(),
        "program_hash": program_hash.as_str(),
        "max_privacy": "public"
    }))
    .expect("public debug source files succeeds");
    let public_value = mcp_text_json(&public_result);
    assert_eq!(public_value["max_privacy"], serde_json::json!("public"));
    assert_eq!(
        public_value["sources"].as_array().map(Vec::len),
        Some(0),
        "project-private source inventory should be omitted at public ceiling"
    );
}

#[test]
fn agent_mcp_debug_script_runs_enforces_max_privacy() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("debug store");
    let session_id = SessionId::new("session.mcp.script").expect("session id");
    store
        .start_session(&session_id, None, "script", "mcp", 0)
        .expect("session");
    let metadata = BTreeMap::from([
        (
            "project_entities".to_owned(),
            serde_json::json!({
                "count": 1,
                "kind_counts": { "flow": 1 }
            }),
        ),
        (
            "project_graph".to_owned(),
            serde_json::json!({
                "symbol_count": 2,
                "edge_count": 1,
                "summary_symbol_id": "project:summary",
                "project_summary": {
                    "agent_action_count": 1
                }
            }),
        ),
        ("steps".to_owned(), serde_json::json!(2)),
    ]);
    store
        .upsert_script_run(&DebugScriptRun {
            run_id: AgentRunId::new("run.mcp.script").expect("run id"),
            session_id: session_id.clone(),
            agent_id: Some(PublicId::new("agent.mcp").expect("agent id")),
            artifact_hash: None,
            source_hash: Some(StableHash::new("blake3:mcp-script-source").expect("hash")),
            project_binding_mode: "strict".to_owned(),
            started_sequence: 1,
            finished_sequence: Some(2),
            outcome: DebugScriptRunOutcome::Done,
            partially_effectful: false,
            trace_uri: Some("target/run.mcp.script.arcwx".to_owned()),
            error: None,
            metadata,
        })
        .expect("script run");
    drop(store);

    let result = agent_mcp_call_debug_script_runs(&serde_json::json!({
        "path": db_path.display().to_string(),
        "session_id": "session.mcp.script"
    }))
    .expect("debug script runs succeeds");
    let value = mcp_text_json(&result);
    assert_eq!(value["max_privacy"], serde_json::json!("project"));
    assert_eq!(value["runs"][0]["metadata"]["steps"], serde_json::json!(2));
    assert_eq!(
        value["runs"][0]["project"]["graph_summary_symbol_id"],
        serde_json::json!("project:summary")
    );

    let public_result = agent_mcp_call_debug_script_runs(&serde_json::json!({
        "path": db_path.display().to_string(),
        "session_id": "session.mcp.script",
        "max_privacy": "public"
    }))
    .expect("public debug script runs succeeds");
    let public_value = mcp_text_json(&public_result);
    assert_eq!(public_value["max_privacy"], serde_json::json!("public"));
    assert!(public_value["runs"][0]["project"].is_null());
    assert_eq!(
        public_value["runs"][0]["metadata"]
            .as_object()
            .map(serde_json::Map::len),
        Some(0),
        "project-private script run metadata should be omitted at public ceiling"
    );
}

fn seed_mcp_debug_graph_inventory(db_path: &std::path::Path) -> (StableHash, StableHash) {
    let program_hash = StableHash::new("blake3:mcp-graph-program").expect("program hash");
    let content_hash = StableHash::new("blake3:mcp-graph-content").expect("content hash");
    let store = DebugStore::open(db_path).expect("debug store");
    store
        .upsert_program(&program_hash, None, Some("."), 0)
        .expect("program");
    store
        .upsert_source_file(&DebugSourceFile {
            program_hash: program_hash.clone(),
            path: "samples/agent-script/native-choice-dispatch.arcw".to_owned(),
            language: "arcw".to_owned(),
            content_hash: content_hash.clone(),
            byte_len: 1234,
            metadata: BTreeMap::new(),
        })
        .expect("source file");
    store
        .upsert_graph_symbol(&DebugGraphSymbol {
            symbol_id: "symbol:flow.opening".to_owned(),
            program_hash: program_hash.clone(),
            public_id: Some(PublicId::new("flow.opening").expect("public id")),
            qualified_name: Some("flow.opening".to_owned()),
            kind: "flow".to_owned(),
            type_json: Some(serde_json::json!({"returns": "String"})),
            source_path: Some("samples/agent-script/native-choice-dispatch.arcw".to_owned()),
            source_content_hash: Some(content_hash.clone()),
            start_byte: Some(8),
            end_byte: Some(40),
            semantic_hash: Some(StableHash::new("blake3:mcp-graph-symbol").expect("hash")),
            summary: "Opening flow".to_owned(),
            metadata: BTreeMap::from([("role".to_owned(), serde_json::json!("entry"))]),
        })
        .expect("flow symbol");
    store
        .upsert_graph_symbol(&DebugGraphSymbol {
            symbol_id: "symbol:choice.listen".to_owned(),
            program_hash: program_hash.clone(),
            public_id: Some(PublicId::new("choice.listen").expect("public id")),
            qualified_name: Some("choice.listen".to_owned()),
            kind: "choice".to_owned(),
            type_json: None,
            source_path: None,
            source_content_hash: None,
            start_byte: None,
            end_byte: None,
            semantic_hash: None,
            summary: "Listen choice".to_owned(),
            metadata: BTreeMap::new(),
        })
        .expect("choice symbol");
    store
        .upsert_graph_edge(&DebugGraphEdge {
            program_hash: program_hash.clone(),
            from_symbol_id: "symbol:flow.opening".to_owned(),
            to_symbol_id: "symbol:choice.listen".to_owned(),
            edge_kind: "offers_choice".to_owned(),
            weight: 0.75,
            metadata: BTreeMap::from([("via".to_owned(), serde_json::json!("test"))]),
        })
        .expect("edge");
    drop(store);
    (program_hash, content_hash)
}

#[test]
fn agent_mcp_debug_graph_inventory_reads_program_symbols_and_edges() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let (program_hash, content_hash) = seed_mcp_debug_graph_inventory(&db_path);

    let result = agent_mcp_call_debug_graph_inventory(&serde_json::json!({
        "path": db_path.display().to_string(),
        "program_hash": program_hash.as_str()
    }))
    .expect("debug graph inventory succeeds");
    let value = mcp_text_json(&result);
    assert_eq!(
        value["program_hash"],
        serde_json::json!(program_hash.as_str())
    );
    assert_eq!(value["max_privacy"], serde_json::json!("project"));
    assert_eq!(value["symbol_count"], serde_json::json!(2));
    assert_eq!(value["edge_count"], serde_json::json!(1));
    assert!(
        value["symbols"]
            .as_array()
            .expect("symbols")
            .iter()
            .any(|symbol| {
                symbol["symbol_id"] == "symbol:flow.opening"
                    && symbol["source_content_hash"] == content_hash.as_str()
                    && symbol["metadata"]["role"] == "entry"
            })
    );
    assert_eq!(
        value["edges"][0]["edge_kind"],
        serde_json::json!("offers_choice")
    );
    assert_eq!(
        value["edges"][0]["metadata"]["via"],
        serde_json::json!("test")
    );

    let public_result = agent_mcp_call_debug_graph_inventory(&serde_json::json!({
        "path": db_path.display().to_string(),
        "program_hash": program_hash.as_str(),
        "max_privacy": "public"
    }))
    .expect("public debug graph inventory succeeds");
    let public_value = mcp_text_json(&public_result);
    assert_eq!(public_value["max_privacy"], serde_json::json!("public"));
    assert_eq!(public_value["symbol_count"], serde_json::json!(0));
    assert_eq!(public_value["edge_count"], serde_json::json!(0));
    assert_eq!(
        public_value["symbols"].as_array().map(Vec::len),
        Some(0),
        "project-private graph symbols should be omitted at public ceiling"
    );
    assert_eq!(
        public_value["edges"].as_array().map(Vec::len),
        Some(0),
        "project-private graph edges should be omitted at public ceiling"
    );
}

#[test]
fn agent_mcp_debug_close_stale_sessions_abandons_running_sessions() {
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("debug.sqlite3");
    let store = DebugStore::open(&db_path).expect("debug store");
    let stale = SessionId::new("session.mcp.stale").expect("stale session id");
    let fresh = SessionId::new("session.mcp.fresh").expect("fresh session id");
    store
        .start_session(&stale, None, "agent", "mcp", 0)
        .expect("stale session");
    store
        .start_session(&fresh, None, "agent", "mcp", i64::MAX / 2)
        .expect("fresh session");
    drop(store);

    let dry_run = agent_mcp_call_debug_close_stale_sessions(&serde_json::json!({
        "path": db_path.display().to_string(),
        "stale_after_millis": 1,
        "reason": "mcp-test-stale",
        "dry_run": true
    }))
    .expect("debug close stale dry-run succeeds");
    let dry_value = mcp_text_json(&dry_run);
    assert_eq!(dry_value["dry_run"], serde_json::json!(true));
    assert_eq!(
        dry_value["matched_sessions"][0]["session_id"],
        serde_json::json!("session.mcp.stale")
    );
    assert!(
        dry_value["closed_sessions"]
            .as_array()
            .expect("closed sessions")
            .is_empty()
    );

    let result = agent_mcp_call_debug_close_stale_sessions(&serde_json::json!({
        "path": db_path.display().to_string(),
        "stale_after_millis": 1,
        "reason": "mcp-test-stale"
    }))
    .expect("debug close stale succeeds");
    let value = mcp_text_json(&result);
    assert_eq!(value["dry_run"], serde_json::json!(false));
    assert_eq!(
        value["closed_sessions"][0]["status"],
        serde_json::json!("abandoned")
    );
    assert_eq!(
        value["closed_sessions"][0]["metadata"]["lifecycle_policy"]["reason"],
        serde_json::json!("mcp-test-stale")
    );

    let store = DebugStore::open(&db_path).expect("debug store reopens");
    assert_eq!(
        store
            .session(&stale)
            .expect("read stale")
            .expect("stale exists")
            .status,
        DebugSessionStatus::Abandoned
    );
    assert_eq!(
        store
            .session(&fresh)
            .expect("read fresh")
            .expect("fresh exists")
            .status,
        DebugSessionStatus::Running
    );
}

fn trace_records(uri: &str, records: serde_json::Value) -> AgentResource {
    AgentResource {
        uri: test_agent_resource_uri(uri),
        kind: AgentResourceKind::Trace,
        mime_type: "application/vnd.arcweft.agent-trace+json".to_owned(),
        hash: agent_content_hash(serde_json::to_vec(&records).unwrap()),
        image: None,
        body: AgentResourceBody::Json(records),
    }
}

#[test]
fn agent_mcp_rag_rechecks_privacy_for_cached_and_persisted_selections() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace.sqlite3");
    let mut state = AgentMcpState {
        trace_resources: vec![trace_records(
            "arcweft://run/run.test/trace.arcwx",
            serde_json::json!([
                { "kind": "diagnostic_emitted", "payload": { "privacy": "public", "message": "visible" } },
                { "kind": "diagnostic_emitted", "privacy_class": "public", "payload": {
                    "payload": { "privacy": "secret", "message": "restricted" }
                }}
            ]),
        )],
        ..AgentMcpState::default()
    };
    let mut request = serde_json::json!({
        "query": "diagnostic_emitted", "max_privacy": "public", "limit": 8
    });
    let public = agent_mcp_call_rag_query(&request, &mut state, &[]).unwrap();
    let public_pack: RagContextPack = serde_json::from_value(mcp_text_json(&public)).unwrap();
    let [visible] = public_pack.items.as_slice() else {
        panic!("one public record expected")
    };
    assert_eq!(visible.privacy, PrivacyClass::Public);
    assert!(visible.channels.contains(&SearchChannel::ExactEntity));
    request["max_privacy"] = serde_json::json!("secret");
    request["path"] = serde_json::json!(path);
    let full = agent_mcp_call_rag_query(&request, &mut state, &[]).unwrap();
    let full_pack: RagContextPack = serde_json::from_value(mcp_text_json(&full)).unwrap();
    assert_ne!(full_pack.query.query_id, public_pack.query.query_id);
    assert_eq!(full_pack.items.len(), 2);
    let secret = full_pack
        .items
        .iter()
        .find(|item| item.privacy == PrivacyClass::Secret)
        .unwrap();
    let empty = AgentMcpState::default();
    for state in [&state, &empty] {
        let mut read = serde_json::json!({
            "path": path, "query_id": full_pack.query.query_id, "max_privacy": "public",
        });
        let explained = mcp_text_json(&agent_mcp_call_rag_explain(&read, state).unwrap());
        assert_eq!(explained["item_count"], 1);
        assert_eq!(explained["items"].as_array().unwrap().len(), 1);
        assert_eq!(explained["items"][0]["chunk_id"], visible.chunk_id.as_str());
        assert_eq!(explained["items"][0]["privacy"], "public");
        assert!(explained["items"][0].get("body").is_none());
        read["chunk_id"] = serde_json::json!(visible.chunk_id);
        let item = mcp_text_json(&agent_mcp_call_rag_context_read(&read, state).unwrap());
        assert_eq!(item["body"], visible.body);
        read["chunk_id"] = serde_json::json!(secret.chunk_id);
        assert!(agent_mcp_call_rag_context_read(&read, state).is_err());
        read.as_object_mut().unwrap().remove("max_privacy");
        assert!(agent_mcp_call_rag_context_read(&read, state).is_err());
        read["max_privacy"] = serde_json::json!("unrecognized");
        assert!(agent_mcp_call_rag_explain(&read, state).is_err());
        assert!(agent_mcp_call_rag_context_read(&read, state).is_err());
        read["max_privacy"] = serde_json::json!("secret");
        let item = mcp_text_json(&agent_mcp_call_rag_context_read(&read, state).unwrap());
        assert_eq!(item["body"], secret.body);
    }
}

#[test]
fn equal_trace_bodies_keep_distinct_query_provenance() {
    let mut state = AgentMcpState::default();
    let records = serde_json::json!([{ "kind": "run_started", "payload": { "tick": 1 } }]);
    let query = serde_json::json!({ "query": "run_started" });
    let [first, second] = ["run.first", "run.second"].map(|run| {
        state.trace_resources = vec![trace_records(
            &format!("arcweft://run/{run}/trace.arcwx"),
            records.clone(),
        )];
        let result = agent_mcp_call_rag_query(&query, &mut state, &[]).unwrap();
        serde_json::from_value::<RagContextPack>(mcp_text_json(&result)).unwrap()
    });
    assert_eq!(first.items[0].body, second.items[0].body);
    assert_ne!(first.items[0].chunk_id, second.items[0].chunk_id);
    assert_ne!(first.query.query_id, second.query.query_id);
    let read = serde_json::json!({
        "query_id": first.query.query_id,
        "chunk_id": first.items[0].chunk_id,
    });
    let item = mcp_text_json(&agent_mcp_call_rag_context_read(&read, &state).unwrap());
    assert_eq!(item["chunk_id"], first.items[0].chunk_id.as_str());
    assert_eq!(item["body"], first.items[0].body);
}

fn mcp_text_json(result: &McpCallToolResult) -> serde_json::Value {
    let [McpContentBlock::Text { text }] = result.content.as_slice() else {
        panic!("expected one text block");
    };
    serde_json::from_str(text).expect("MCP text block is JSON")
}

fn mcp_tool_metadata_json(result: &McpCallToolResult) -> serde_json::Value {
    let Some(McpContentBlock::Text { text }) = result.content.first() else {
        panic!("expected leading metadata text block");
    };
    serde_json::from_str(text).expect("MCP metadata text block is JSON")
}

fn mcp_tool_resource_value(result: &McpCallToolResult) -> serde_json::Value {
    let Some(resource) = result.content.get(1) else {
        panic!("expected resource content block");
    };
    serde_json::to_value(resource).expect("MCP resource content serializes")
}

fn mcp_tool_resource_text_json(result: &McpCallToolResult) -> serde_json::Value {
    let resource = mcp_tool_resource_value(result);
    let text = resource["resource"]["text"]
        .as_str()
        .expect("resource content carries text");
    serde_json::from_str(text).expect("resource text is JSON")
}

fn mcp_read_text_json(read: &serde_json::Value) -> serde_json::Value {
    let text = read["contents"][0]["text"]
        .as_str()
        .expect("read result text");
    serde_json::from_str(text).expect("read text is JSON")
}

fn assert_listed_moderated_uri_reads(state: &mut AgentMcpState) {
    let listed = agent_mcp_resource_list(state).expect("resource list serializes");
    let expected = state
        .published_resources
        .get_by_source_uri(&state.capture_resources[0].uri)
        .expect("listed capture is cached")
        .resource()
        .uri
        .as_str()
        .to_owned();
    let listed_uri = listed["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|resource| resource["uri"].as_str().filter(|uri| *uri == expected))
        .expect("listed capture uses its published URI");
    let listed_read = agent_mcp_resource_read(
        &serde_json::json!({
            "uri": listed_uri,
            "max_privacy": "sensitive"
        }),
        state,
    )
    .expect("listed moderated URI reads through cache");
    assert_eq!(
        listed_read["contents"][0]["uri"],
        serde_json::json!(listed_uri)
    );
}

fn assert_missing_image_metadata_tool_result(result: &McpCallToolResult) {
    let metadata = mcp_tool_metadata_json(result);
    assert_eq!(
        metadata["content_policy"]["disposition"],
        serde_json::json!("review")
    );
    assert!(
        metadata["content_policy"]["reason_codes"]
            .as_array()
            .expect("reason codes")
            .contains(&serde_json::json!("missing_image_metadata"))
    );
    let body = mcp_tool_resource_text_json(result);
    assert_eq!(
        body["content_policy"]["code"],
        serde_json::json!("missing_image_metadata")
    );
}

fn assert_missing_image_metadata_read(read: &serde_json::Value) {
    let body = mcp_read_text_json(read);
    assert_eq!(
        body["content_policy"]["code"],
        serde_json::json!("missing_image_metadata")
    );
}

fn assert_resource_read_audit(db_path: &std::path::Path) {
    let store = DebugStore::open(db_path).expect("debug store opens");
    let events = store
        .session_timeline_with_max_privacy(
            Some("session.mcp.resource_read"),
            None,
            10,
            PrivacyClass::Sensitive,
        )
        .expect("resource read audit timeline");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].event_kind, "resource_read");
    assert_eq!(events[0].payload["outcome"], serde_json::json!("blocked"));
    assert_eq!(events[0].payload["privacy"], serde_json::json!("sensitive"));
    assert_eq!(
        events[0].payload["max_privacy"],
        serde_json::json!("project")
    );
    assert_eq!(events[1].payload["outcome"], serde_json::json!("allowed"));
}

fn test_agent_raw_rgba_capture_resource(kind: AgentImageKind) -> AgentResource {
    let capture_name = kind.as_str();
    AgentResource {
        uri: test_agent_resource_uri(format!(
            "arcweft://session/cli/frame/0/object.customer.secret.{capture_name}.rgba"
        )),
        kind: AgentResourceKind::Image,
        mime_type: "application/octet-stream".to_owned(),
        hash: "blake3:raw-rgba-test".to_owned(),
        image: Some(AgentImageMetadata {
            kind,
            text_contexts: None,
            renderer: AgentImageRenderer::Native,
            scope: AgentImageScope::Object {
                id: "object.customer.secret".to_owned(),
            },
            composition: kind.default_capture_composition(),
            page: 0,
            capture_step: 0,
            capture_time_millis: 0,
            width: 1,
            height: 1,
            crop_origin: None,
            pixel_format: Some(arcweft_agent_protocol::image::AgentImagePixelFormat::Rgba8Unorm),
            row_stride_bytes: Some(4),
            content_bbox: None,
            content_viewport_bbox: None,
            content_pixels: None,
            object: None,
            view: None,
            selected_capture: None,
            diagnostics: Vec::new(),
        }),
        body: AgentResourceBody::BytesBase64(
            arcweft_agent_protocol::resource::AgentBinaryResourceBody {
                encoding: AgentBinaryEncoding::Base64,
                data: "IECA/w==".to_owned(),
            },
        ),
    }
}

#[test]
fn issued_capture_uris_round_trip_scope_attachment_format_and_page() {
    use super::image_mapping::{
        agent_layer_capture_refs, agent_view_capture_refs, with_object_captures,
    };
    let report = test_agent_observation_report(Some(1250));
    let mut issued = BTreeSet::new();
    for id in [
        "mask",
        "object-id",
        "view.mask",
        "part.object-id",
        "顔/歯%20? #",
        "a%2Fb",
        "a/b",
    ] {
        let object = with_object_captures(test_observed_object(id, 1, 2, 3, 4), report.tick, 2);
        let layer = agent_layer_capture_refs(&report.session_id, report.tick, id, &object.bbox, 1);
        let view = agent_view_capture_refs(
            &report.session_id,
            report.tick,
            id,
            &object.bbox,
            vec![object.id.clone()],
        );
        for (captures, expected, page) in [
            (&layer.captures, AgentImageScope::Layer { id: id.into() }, 0),
            (&view.captures, AgentImageScope::View { id: id.into() }, 0),
            (
                &object.capture_refs.captures,
                AgentImageScope::Object { id: id.into() },
                2,
            ),
        ] {
            assert_eq!(captures.len(), 6);
            for capture in captures {
                assert!(issued.insert(capture.uri.clone()), "duplicate capture URI");
                let request =
                    agent_capture_request_from_uri(&report, &capture.uri).expect("published URI");
                assert_eq!(request.scope, expected);
                assert_eq!(request.page, page);
                assert_eq!(capture.page, page);
                assert_eq!(agent_image_kind(request.capture_kind), capture.kind);
                assert_eq!(request.image_kind.mime_type(), capture.mime_type);
                assert_eq!(request.image_kind.pixel_format(), capture.pixel_format);
                let selected = capture.selected_capture.as_ref().unwrap();
                assert_eq!(selected.scope, expected);
                assert_eq!(selected.source.scope(), expected);
            }
        }
    }
    for invalid in [
        "object..png",
        "object.%FF.rgba",
        "layer.%.png",
        "view.x.png?page=1&page=2",
    ] {
        let uri = format!("arcweft://session/cli/frame/3/{invalid}");
        assert!(agent_capture_request_from_uri(&report, &uri).is_none());
    }
}

#[test]
fn uri_capture_request_preserves_report_capture_time() {
    let report = test_agent_observation_report(Some(2000));
    let request = agent_capture_request_from_uri(
        &report,
        "arcweft://session/cli/frame/3/object.object.dialogue.0.0.mask.rgba",
    )
    .expect("object mask URI should parse");

    assert_eq!(request.capture_step, 3);
    assert_seconds_close(request.capture_time_seconds, 2.0);
    assert_eq!(request.image_kind, AgentObserveImageKind::RawRgba);
    assert_eq!(request.capture_kind, AgentObserveCaptureKind::Mask);
    let AgentImageScope::Object { id: object_id } = request.scope else {
        panic!("request should target an object scope");
    };
    assert_eq!(object_id, "object.dialogue.0.0");
}

#[test]
fn view_uri_capture_request_parses_scope_and_kind() {
    let report = test_agent_observation_report(Some(1250));
    let request = agent_capture_request_from_uri(
        &report,
        "arcweft://session/cli/frame/3/view.view.login_form.object-id.png",
    )
    .expect("view object-id URI should parse");

    assert_seconds_close(request.capture_time_seconds, 1.25);
    assert_eq!(request.image_kind, AgentObserveImageKind::Png);
    assert_eq!(request.capture_kind, AgentObserveCaptureKind::ObjectId);
    let AgentImageScope::View { id: view_id } = request.scope else {
        panic!("request should target a view scope");
    };
    assert_eq!(view_id, "view.login_form");
}

#[test]
fn observed_views_group_visible_objects_by_parent_id() {
    let mut label = test_observed_object("object.input.label", 10, 20, 40, 12);
    label.parent_id = Some("view.login_form".to_owned());
    let mut field = test_observed_object("object.input.field", 20, 40, 80, 20);
    field.parent_id = Some("view.login_form".to_owned());
    let mut hidden = test_observed_object("object.hidden", 200, 200, 10, 10);
    hidden.parent_id = Some("view.login_form".to_owned());
    hidden.visible = false;

    let views = agent_observed_views("cli", 3, &[label, field, hidden]);

    assert_eq!(views.len(), 1);
    let view = &views[0];
    assert_eq!(view.id, "view.login_form");
    assert_eq!(view.object_count, 2);
    assert_eq!(
        view.object_refs,
        vec![
            "object.input.label".to_owned(),
            "object.input.field".to_owned()
        ]
    );
    assert_eq!(view.bbox.x, 10);
    assert_eq!(view.bbox.y, 20);
    assert_eq!(view.bbox.width, 90);
    assert_eq!(view.bbox.height, 40);
    assert!(
        view.capture_refs
            .captures
            .iter()
            .any(|capture| capture.uri.ends_with("/view.view.login_form.mask.rgba"))
    );
}

#[test]
fn observed_views_drop_hidden_only_parent_scope() {
    let mut hidden = test_observed_object("object.hidden", 200, 200, 10, 10);
    hidden.parent_id = Some("view.hidden_panel".to_owned());
    hidden.visible = false;

    let views = agent_observed_views("cli", 3, &[hidden]);

    assert!(views.is_empty());
}

fn test_observed_object(id: &str, x: u32, y: u32, width: u32, height: u32) -> AgentObservedObject {
    let bbox = AgentBBox {
        space: AgentCoordinateSpace::Viewport,
        x,
        y,
        width,
        height,
    };
    AgentObservedObject {
        id: id.to_owned(),
        parent_id: None,
        entity: None,
        layer: "view".to_owned(),
        role: "panel".to_owned(),
        visible: true,
        enabled: true,
        polygon: bbox.polygon(),
        bbox,
        capture_refs: AgentObjectCaptureRefs {
            object_id_color: AgentRgbaColor {
                red: 1,
                green: 2,
                blue: 3,
                alpha: 255,
            },
            captures: Vec::new(),
        },
        object_layer: None,
        object_depth: None,
        text: None,
        text_context: None,
        rich_text_ref: None,
        content: AgentObservedObjectContent::Custom {
            object_type: "test_panel".to_owned(),
        },
    }
}

#[test]
fn agent_hit_test_reports_generic_image_object_bbox_hit() {
    let mut object = test_observed_object("object.image.logo", 10, 20, 30, 40);
    object.role = "image".to_owned();
    object.object_layer = Some("hud.foreground".to_owned());
    object.object_depth = Some(2500);
    let mut report = test_agent_observation_report(None);
    report.objects = vec![object];

    let hit_report = agent_hit_test_report(&report, 20, 30);

    assert_eq!(
        hit_report.top_object_id.as_deref(),
        Some("object.image.logo")
    );
    assert_eq!(hit_report.hits.len(), 1);
    assert_eq!(hit_report.hits[0].layer, "hud.foreground");
    assert_eq!(hit_report.hits[0].role, "image");
    assert_eq!(hit_report.hits[0].depth, Some(2500));
    assert_eq!(hit_report.hits[0].region.kind, AgentHitRegionKind::Object);
    assert_eq!(
        hit_report.hits[0].object.object_layer.as_deref(),
        Some("hud.foreground")
    );
    assert!(hit_report.hits[0].rich_text_ref.is_none());
}

#[test]
fn agent_hit_test_uses_image_object_polygon_inside_bbox() {
    let mut object = test_observed_object("object.image.diamond", 0, 0, 100, 100);
    object.role = "image".to_owned();
    object.polygon = vec![
        AgentPoint { x: 50, y: 0 },
        AgentPoint { x: 100, y: 50 },
        AgentPoint { x: 50, y: 100 },
        AgentPoint { x: 0, y: 50 },
    ];
    let mut report = test_agent_observation_report(None);
    report.objects = vec![object];

    assert!(
        agent_hit_test_report(&report, 50, 50)
            .top_object_id
            .is_some()
    );
    assert!(agent_hit_test_report(&report, 5, 5).top_object_id.is_none());
}

#[test]
fn shared_capture_mask_filters_a_view_to_its_member_objects() {
    let mut left = test_observed_object("object.view.left", 1, 1, 2, 2);
    left.parent_id = Some("view.panel".to_owned());
    let mut right = test_observed_object("object.view.right", 5, 1, 2, 2);
    right.parent_id = Some("view.panel".to_owned());
    let outside = test_observed_object("object.outside", 3, 1, 1, 2);
    let mut report = test_agent_observation_report(None);
    report.viewport = AgentViewport {
        width: 8,
        height: 4,
        scale: 1.0,
    };
    report.objects = vec![left, outside, right];
    report.views = agent_observed_views("cli", 3, &report.objects);
    let frames = test_shared_attachment_store(&report, [9, 8, 7, 255]);

    let result = agent_capture_image(
        &report,
        &AgentCaptureReadRequest {
            uri: "arcweft://session/cli/frame/3/view.view.panel.mask.rgba".to_owned(),
            image_kind: AgentObserveImageKind::RawRgba,
            capture_kind: AgentObserveCaptureKind::Mask,
            scope: AgentImageScope::View {
                id: "view.panel".to_owned(),
            },
            page: 0,
            capture_step: 3,
            capture_time_seconds: 60.0,
        },
        &frames,
    )
    .unwrap();

    assert_eq!(
        result.image.composition,
        AgentImageComposition::MaskAttachment
    );
    assert_eq!(result.image.width, 6);
    assert_eq!(result.image.height, 2);
    assert_eq!(
        result.image.crop_origin,
        Some(AgentImageCropOrigin {
            space: AgentCoordinateSpace::Viewport,
            x: 1,
            y: 1,
        })
    );
    assert_eq!(rgba_pixel(&result.bytes, 6, 0, 0), &[255, 255, 255, 255]);
    assert_eq!(rgba_pixel(&result.bytes, 6, 2, 0), &[0, 0, 0, 0]);
    assert_eq!(rgba_pixel(&result.bytes, 6, 4, 1), &[255, 255, 255, 255]);
}

#[test]
fn shared_capture_object_id_preserves_supplied_painter_order() {
    let lower = test_observed_object("object.lower", 1, 1, 3, 2);
    let upper = test_observed_object("object.upper", 2, 1, 3, 2);
    let mut report = test_agent_observation_report(None);
    report.viewport = AgentViewport {
        width: 6,
        height: 4,
        scale: 1.0,
    };
    report.objects = vec![lower, upper];
    let frames = test_shared_attachment_store(&report, [0, 0, 0, 255]);

    let result = agent_capture_image(
        &report,
        &AgentCaptureReadRequest {
            uri: "arcweft://session/cli/frame/3/object-id.rgba".to_owned(),
            image_kind: AgentObserveImageKind::RawRgba,
            capture_kind: AgentObserveCaptureKind::ObjectId,
            scope: AgentImageScope::Viewport,
            page: 0,
            capture_step: 3,
            capture_time_seconds: 60.0,
        },
        &frames,
    )
    .unwrap();

    assert_eq!(
        rgba_pixel(&result.bytes, 6, 1, 1),
        agent_object_id_color("object.lower").as_slice()
    );
    assert_eq!(
        rgba_pixel(&result.bytes, 6, 2, 1),
        agent_object_id_color("object.upper").as_slice()
    );
}

#[test]
fn shared_layer_object_id_uses_direct_object_identity_for_descendant_coverage() {
    let mut dialogue = test_observed_object("object.dialogue.0.0", 1, 1, 4, 2);
    dialogue.layer = "dialogue".to_owned();
    let mut cluster = test_observed_object("object.dialogue.0.0.cluster.0", 2, 1, 1, 2);
    cluster.parent_id = Some(dialogue.id.clone());
    cluster.layer = "dialogue.rich_text".to_owned();
    let mut report = test_agent_observation_report(None);
    report.viewport = AgentViewport {
        width: 6,
        height: 4,
        scale: 1.0,
    };
    report.objects = vec![dialogue, cluster];
    report.layers = agent_observed_layers("cli", 3, &report.objects);
    let frames = test_shared_attachment_store(&report, [9, 8, 7, 255]);

    let result = agent_capture_image(
        &report,
        &AgentCaptureReadRequest {
            uri: "arcweft://session/cli/frame/3/layer.dialogue.object-id.rgba".to_owned(),
            image_kind: AgentObserveImageKind::RawRgba,
            capture_kind: AgentObserveCaptureKind::ObjectId,
            scope: AgentImageScope::Layer {
                id: "dialogue".to_owned(),
            },
            page: 0,
            capture_step: 3,
            capture_time_seconds: 60.0,
        },
        &frames,
    )
    .unwrap();

    let dialogue_color = agent_object_id_color("object.dialogue.0.0");
    assert_eq!(rgba_pixel(&result.bytes, 4, 0, 0), dialogue_color);
    assert_eq!(rgba_pixel(&result.bytes, 4, 1, 0), dialogue_color);
    let mask = result
        .image
        .selected_capture
        .as_ref()
        .and_then(|selected| selected.mask.as_ref())
        .expect("layer capture carries mask metadata");
    assert_eq!(mask.object_ids, ["object.dialogue.0.0"]);
}

#[test]
fn shared_capture_viewport_color_is_the_exact_retained_frame() {
    let object = test_observed_object("object.panel", 1, 1, 2, 2);
    let mut report = test_agent_observation_report(None);
    report.viewport = AgentViewport {
        width: 4,
        height: 3,
        scale: 1.0,
    };
    report.objects = vec![object];
    let mut expected = Vec::new();
    for index in 0..12_u8 {
        expected.extend_from_slice(&[index, index.wrapping_add(1), 31, 255]);
    }
    let (_, object_id, mask) = test_attachment_bytes(&report);
    let frames = AgentImageFrameStore::from_full_attachments(
        report.text_contexts.scope().clone(),
        4,
        3,
        expected.clone(),
        object_id,
        mask,
    )
    .unwrap();

    let result = agent_capture_image(
        &report,
        &AgentCaptureReadRequest {
            uri: "arcweft://session/cli/frame/3/color.rgba".to_owned(),
            image_kind: AgentObserveImageKind::RawRgba,
            capture_kind: AgentObserveCaptureKind::Color,
            scope: AgentImageScope::Viewport,
            page: 0,
            capture_step: 3,
            capture_time_seconds: 60.0,
        },
        &frames,
    )
    .unwrap();

    assert_eq!(result.image.composition, AgentImageComposition::Framebuffer);
    assert_eq!(result.bytes, expected);
}

#[test]
fn shared_capture_scoped_color_uses_the_object_id_attachment_as_its_mask() {
    let selected = test_observed_object("object.selected", 1, 1, 3, 2);
    let covering = test_observed_object("object.covering", 2, 1, 1, 2);
    let mut report = test_agent_observation_report(None);
    report.viewport = AgentViewport {
        width: 5,
        height: 4,
        scale: 1.0,
    };
    report.objects = vec![selected, covering];
    let frames = test_shared_attachment_store(&report, [12, 34, 56, 255]);

    let result = agent_capture_image(
        &report,
        &AgentCaptureReadRequest {
            uri: "arcweft://session/cli/frame/3/object.object.selected.rgba".to_owned(),
            image_kind: AgentObserveImageKind::RawRgba,
            capture_kind: AgentObserveCaptureKind::Color,
            scope: AgentImageScope::Object {
                id: "object.selected".to_owned(),
            },
            page: 0,
            capture_step: 3,
            capture_time_seconds: 60.0,
        },
        &frames,
    )
    .unwrap();

    assert_eq!(
        result.image.composition,
        AgentImageComposition::MaskedFramebufferCrop
    );
    assert_eq!(result.image.width, 3);
    assert_eq!(result.image.height, 2);
    assert_eq!(rgba_pixel(&result.bytes, 3, 0, 0), &[12, 34, 56, 255]);
    assert_eq!(rgba_pixel(&result.bytes, 3, 1, 0), &[0, 0, 0, 0]);
    assert_eq!(rgba_pixel(&result.bytes, 3, 2, 1), &[12, 34, 56, 255]);
}

#[test]
fn raster_capture_requires_retained_prepared_frame_attachments() {
    let report = test_agent_observation_report(None);
    let result = agent_capture_image(
        &report,
        &AgentCaptureReadRequest {
            uri: "arcweft://session/cli/frame/3/color.rgba".to_owned(),
            image_kind: AgentObserveImageKind::RawRgba,
            capture_kind: AgentObserveCaptureKind::Color,
            scope: AgentImageScope::Viewport,
            page: 0,
            capture_step: 3,
            capture_time_seconds: 60.0,
        },
        &AgentImageFrameStore::default(),
    );

    assert!(result.is_err());
}

fn test_shared_attachment_store(
    report: &AgentObservationReport,
    color: [u8; 4],
) -> AgentImageFrameStore {
    let (pixel_count, object_id, mask) = test_attachment_bytes(report);
    AgentImageFrameStore::from_full_attachments(
        report.text_contexts.scope().clone(),
        report.viewport.width,
        report.viewport.height,
        color.repeat(pixel_count),
        object_id,
        mask,
    )
    .unwrap()
}

fn test_attachment_bytes(report: &AgentObservationReport) -> (usize, Vec<u8>, Vec<u8>) {
    let width = usize::try_from(report.viewport.width).unwrap();
    let height = usize::try_from(report.viewport.height).unwrap();
    let pixel_count = width.saturating_mul(height);
    let mut object_id = vec![0; pixel_count.saturating_mul(4)];
    let mut mask = vec![0; pixel_count.saturating_mul(4)];
    for object in report.objects.iter().filter(|object| object.visible) {
        let color = agent_object_id_color(&object.id);
        let right = object
            .bbox
            .x
            .saturating_add(object.bbox.width)
            .min(report.viewport.width);
        let bottom = object
            .bbox
            .y
            .saturating_add(object.bbox.height)
            .min(report.viewport.height);
        for y in object.bbox.y.min(report.viewport.height)..bottom {
            for x in object.bbox.x.min(report.viewport.width)..right {
                let index = usize::try_from(y)
                    .unwrap()
                    .saturating_mul(width)
                    .saturating_add(usize::try_from(x).unwrap())
                    .saturating_mul(4);
                object_id[index..index + 4].copy_from_slice(&color);
                mask[index..index + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
    }
    (pixel_count, object_id, mask)
}

fn rgba_pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> &[u8] {
    let index = usize::try_from(y)
        .unwrap()
        .saturating_mul(usize::try_from(width).unwrap())
        .saturating_add(usize::try_from(x).unwrap())
        .saturating_mul(4);
    &rgba[index..index + 4]
}

#[test]
fn native_observation_envelope_preserves_typed_assignments_and_metrics() {
    let mut report = test_agent_observation_report(None);
    report.signals = vec![
        AgentAssignment {
            name: "@signal.current_flow".to_owned(),
            value: AgentValue::Entity(PublicId::new("flow.opening").unwrap()),
        },
        AgentAssignment {
            name: "signal.literal".to_owned(),
            value: AgentValue::String("flow.opening".to_owned()),
        },
        AgentAssignment {
            name: "signal.prefixed".to_owned(),
            value: AgentValue::String("@flow.opening".to_owned()),
        },
        AgentAssignment {
            name: "signal.bool_text".to_owned(),
            value: AgentValue::String("true".to_owned()),
        },
        AgentAssignment {
            name: "signal.number_text".to_owned(),
            value: AgentValue::String("42".to_owned()),
        },
        AgentAssignment {
            name: "signal.ready".to_owned(),
            value: AgentValue::Bool(true),
        },
        AgentAssignment {
            name: "signal.count".to_owned(),
            value: AgentValue::U64(u64::MAX),
        },
    ];
    report.metrics.push(AgentAssignment {
        name: "metric.fps".to_owned(),
        value: AgentValue::F64(60.0),
    });
    let envelope = native_agent_observation_envelope(&report).unwrap();
    assert_eq!(
        envelope.signals.len(),
        report.signals.len() + report.metrics.len()
    );
    for assignment in report.signals.iter().chain(&report.metrics) {
        assert_eq!(
            envelope.signals[assignment.name.trim_start_matches('@')],
            assignment.value
        );
    }
    assert_eq!(
        envelope.signals["signal.current_flow"],
        AgentValue::Entity(PublicId::new("flow.opening").unwrap())
    );
    assert_eq!(
        envelope.signals["signal.literal"],
        AgentValue::String("flow.opening".to_owned())
    );
    assert_eq!(envelope.signals["metric.fps"], AgentValue::F64(60.0));
    let decoded: AgentObservationReport = serde_json::from_value(envelope.payload).unwrap();
    assert_eq!(decoded.signals, report.signals);
    assert_eq!(decoded.metrics, report.metrics);
}

#[test]
fn native_observation_envelope_rejects_duplicate_assignment_identities() {
    for cross_kind in [false, true] {
        let mut report = test_agent_observation_report(None);
        report.signals.push(AgentAssignment {
            name: "signal.ready".to_owned(),
            value: AgentValue::Bool(true),
        });
        let duplicate = AgentAssignment {
            name: "@signal.ready".to_owned(),
            value: AgentValue::Bool(false),
        };
        if cross_kind {
            report.metrics.push(duplicate);
        } else {
            report.signals.push(duplicate);
        }
        let error = native_agent_observation_envelope(&report)
            .expect_err("duplicates cannot select an arbitrary value");
        assert!(
            matches!(error, NativeAgentScriptSessionError::DuplicateObservationAssignment { target }
            if target.as_str() == "signal.ready")
        );
    }
    let mut report = test_agent_observation_report(None);
    report.signals.push(AgentAssignment {
        name: "@".to_owned(),
        value: AgentValue::Bool(true),
    });
    assert!(matches!(
        native_agent_observation_envelope(&report),
        Err(
            NativeAgentScriptSessionError::InvalidObservationAssignment {
                source: arcweft_agent_protocol::ids::IdentifierError::Empty,
                ..
            }
        )
    ));
    report.signals = ["signal.first", "signal.second"]
        .into_iter()
        .map(|name| AgentAssignment {
            name: name.to_owned(),
            value: AgentValue::String("same content".to_owned()),
        })
        .collect();
    assert_eq!(
        native_agent_observation_envelope(&report)
            .unwrap()
            .signals
            .len(),
        2
    );
}

#[test]
fn native_assignment_predicates_preserve_kinds_and_metric_probes() {
    use super::mcp_resources::agent_mcp_probe_value;
    use arcweft_agent_protocol::predicate::CompareOp;
    let entity = AgentValue::Entity(PublicId::new("flow.opening").unwrap());
    let string = AgentValue::String("flow.opening".to_owned());
    assert!(CompareOp::Eq.matches(&entity, &entity));
    assert!(CompareOp::Eq.matches(&string, &string));
    for (left, right) in [(&entity, &string), (&string, &entity)] {
        assert!(!CompareOp::Eq.matches(left, right));
        assert!(CompareOp::NotEq.matches(left, right));
    }
    let mut report = test_agent_observation_report(None);
    report.signals.push(AgentAssignment {
        name: "signal.current_flow".to_owned(),
        value: entity.clone(),
    });
    report.metrics.push(AgentAssignment {
        name: "metric.fps".to_owned(),
        value: AgentValue::F64(60.0),
    });
    for probe in [
        Probe::Signal {
            target: PublicId::new("signal.current_flow").unwrap(),
        },
        Probe::ObservationField {
            path: arcweft_agent_protocol::predicate::ObservationFieldPath::new(
                "signals.signal.current_flow",
            )
            .unwrap(),
        },
    ] {
        assert_eq!(agent_mcp_probe_value(&probe, &report), Some(entity.clone()));
    }
    for probe in [
        Probe::Metric {
            target: PublicId::new("metric.fps").unwrap(),
        },
        Probe::ObservationField {
            path: arcweft_agent_protocol::predicate::ObservationFieldPath::new(
                "metrics.metric.fps",
            )
            .unwrap(),
        },
    ] {
        assert_eq!(
            agent_mcp_probe_value(&probe, &report),
            Some(AgentValue::F64(60.0))
        );
        let actual = agent_mcp_probe_value(&probe, &report).unwrap();
        assert!(!CompareOp::Eq.matches(&actual, &AgentValue::String("60".to_owned())));
    }
    report.signals.push(AgentAssignment {
        name: "@signal.current_flow".to_owned(),
        value: string,
    });
    assert_eq!(
        agent_mcp_probe_value(
            &Probe::Signal {
                target: PublicId::new("signal.current_flow").unwrap()
            },
            &report
        ),
        None
    );
}

#[test]
fn native_wait_json_preserves_signal_and_metric_value_kinds() {
    let mut report = test_agent_observation_report(None);
    report.signals.push(AgentAssignment {
        name: "signal.current_flow".to_owned(),
        value: AgentValue::Entity(PublicId::new("flow.opening").unwrap()),
    });
    report.metrics.push(AgentAssignment {
        name: "metric.fps".to_owned(),
        value: AgentValue::F64(60.0),
    });
    let json = super::mcp_resources::agent_mcp_wait_report_value(&report, true, 1, 2);
    assert_eq!(
        json["signals"][0]["value"],
        serde_json::json!({"kind": "entity", "value": "flow.opening"})
    );
    assert_eq!(
        json["metrics"][0]["value"],
        serde_json::json!({"kind": "f64", "value": 60.0})
    );
    assert_eq!(json["matched"], true);
    assert_eq!(json["stable_seen_before"], 1);
    assert_eq!(json["polls"], 2);
    assert_eq!(json["state_hash"], report.state_hash);
}

#[test]
fn stdio_only_replies_to_requests_and_preserves_their_id_type() {
    use super::mcp_protocol::agent_mcp_handle_message;
    use serde_json::json;

    let mut state = AgentMcpState::default();
    for method in [
        "notifications/initialized",
        "tools/list",
        "tools/call",
        "ping",
    ] {
        let notice = json!({"jsonrpc":"2.0", "method":method, "params":{}});
        assert!(agent_mcp_handle_message(&notice.to_string(), &mut state, &[]).is_none());
    }
    for id in [json!(7), json!("7"), json!(-1)] {
        let request = json!({"jsonrpc":"2.0", "id":id, "method":"ping"});
        let reply = agent_mcp_handle_message(&request.to_string(), &mut state, &[]).unwrap();
        assert_eq!(reply, json!({"jsonrpc":"2.0", "id":id, "result":{}}));
    }
    for (request, code, id) in [
        ("{", -32700, json!(null)),
        (
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
            -32600,
            json!(null),
        ),
        (
            r#"{"jsonrpc":"2.0","id":"caller","method":"unavailable"}"#,
            -32601,
            json!("caller"),
        ),
        (
            r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}"#,
            -32602,
            json!(2),
        ),
    ] {
        let response = agent_mcp_handle_message(request, &mut state, &[]).unwrap();
        assert_eq!(response["error"]["code"], code);
        assert_eq!(response["id"], id);
        assert!(response.get("result").is_none());
    }
}
