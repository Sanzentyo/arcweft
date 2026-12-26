use arcweft_agent_protocol::ids::SessionId;
use arcweft_agent_protocol::protocol::{
    ActionResult, AgentAction, AgentProjectGraph, AgentSessionInfo, CaptureRequest, CaptureResult,
    ObservationEnvelope, ObserveRequest,
};
use arcweft_agent_protocol::resource::AgentResource;
use arcweft_agent_repl::{
    ReplBaseSnapshot, ReplBindingSnapshotKind, ReplCellFilter, ReplCellInput, ReplCellKind,
    ReplSession, ReplSessionOptions,
};
use arcweft_agent_runner::config::{AgentControllerRunConfig, AgentRunnerConfig};
use arcweft_agent_runner::session::{AgentSession, DisabledRagService};
use arcweft_debug_model::sink::NullDebugEventSink;
use arcweft_lang_sema::project_index::ProgramHash;

#[test]
fn repl_cell_command_input_is_not_committed() {
    let mut repl = test_repl("test.program.command");
    let before = repl.cells(ReplCellFilter::default()).cells.len();
    let mut host = StaticAgentSession::new("test.program.command");
    let mut debug = NullDebugEventSink;
    let mut rag = DisabledRagService;
    let error = repl
        .evaluate_cell(
            &ReplCellInput::source(":history"),
            test_runtime(&mut host, &mut debug, &mut rag),
        )
        .expect_err("command-only input is delegated to seq05.2");
    assert_eq!(
        error.phase(),
        arcweft_agent_repl::ReplTransactionPhase::ClassifyParse
    );
    let rejected = arcweft_agent_repl::command::repl_transaction_error_json(&error);
    assert_eq!(rejected["kind"], "command_input");
    assert_eq!(rejected["command"], ":history");
    assert_eq!(repl.cells(ReplCellFilter::default()).cells.len(), before);
}

#[test]
fn incomplete_input_never_consumes_the_generated_success_value_or_a_cell_ordinal() {
    let mut repl = test_repl("test.program.incomplete");
    let mut host = StaticAgentSession::new("test.program.incomplete");
    let mut debug = NullDebugEventSink;
    let mut rag = DisabledRagService;
    let initial = repl.generation_evidence();
    for source in [
        "let value =",
        "let a = 1i64; let b =",
        "if true { 1i64 } else",
        "let n = // pending",
    ] {
        for cell in [
            ReplCellInput::source(source),
            ReplCellInput::statement(source),
        ] {
            let failure = repl
                .evaluate_cell(&cell, test_runtime(&mut host, &mut debug, &mut rag))
                .unwrap_err();
            let report = arcweft_agent_repl::command::repl_transaction_error_json(&failure);
            assert_eq!(report["phase"], "classify_parse", "{source}");
            assert_eq!(report["kind"], "incomplete", "{source}");
            assert_eq!(
                report["expected"],
                serde_json::json!(["expression"]),
                "{source}"
            );
        }
    }
    assert!(repl.cells(ReplCellFilter::default()).cells.is_empty());
    assert_eq!(repl.generation_evidence(), initial);
    let accepted = repl
        .evaluate_cell(
            &ReplCellInput::source("let value = 33u32"),
            test_runtime(&mut host, &mut debug, &mut rag),
        )
        .unwrap();
    assert_eq!(accepted.record.ordinal, 0);
    assert!(accepted.committed);
}

#[test]
fn rejected_cell_preserves_the_compiler_failure_in_authored_bytes() {
    let mut repl = test_repl("test.program.diagnostics");
    let mut host = StaticAgentSession::new("test.program.diagnostics");
    let mut debug = NullDebugEventSink;
    let mut rag = DisabledRagService;
    let source =
        "/* 前 */\r\nfn sum(x: i64)(y: i64) -> i64 { x + y }\r\nfn caller() { sum(1i64)(true); }";
    let error = repl
        .evaluate_cell(
            &ReplCellInput::item(source),
            test_runtime(&mut host, &mut debug, &mut rag),
        )
        .expect_err("the outer argument has the wrong type");
    let arcweft_agent_repl::ReplTransactionError::Project {
        error: compiler,
        mapping,
    } = &error
    else {
        panic!("expected a project rejection: {error:?}");
    };
    assert_eq!(
        compiler.stage(),
        arcweft_compiler::project::ProjectCompileStage::TypeCheck
    );
    let issue = compiler
        .diagnostics()
        .iter()
        .find(|row| {
            row.diagnostic()
                .code()
                .is_some_and(|code| code.as_str() == "sema.call.no_viable_signature")
        })
        .unwrap();
    let local = mapping
        .input_span(issue.diagnostic().span().unwrap())
        .unwrap();
    assert_eq!(&source[local.range().as_range()], "sum(1i64)(true)");
    let rejected = arcweft_agent_repl::command::repl_transaction_error_json(&error);
    assert_eq!(rejected["phase"], "semantic_effect_checks");
    assert_eq!(rejected["kind"], "project");
    assert_eq!(rejected["coordinate_space"], "source_utf8_bytes");
    let failure = &rejected["failure"];
    assert_eq!(failure["stage"], compiler.stage().as_str());
    let issue = failure["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["diagnostic"]["code"] == "sema.call.no_viable_signature")
        .unwrap();
    let span = serde_json::to_value(local).unwrap();
    assert_eq!(issue["diagnostic"]["span"], span);
    assert_eq!(issue["diagnostic"]["labels"][0]["span"], span);
    assert!(repl.cells(ReplCellFilter::default()).cells.is_empty());
    let accepted = repl
        .evaluate_cell(
            &ReplCellInput::item(source.replace("true", "2i64")),
            test_runtime(&mut host, &mut debug, &mut rag),
        )
        .unwrap();
    assert_eq!(accepted.record.ordinal, 0);
    assert!(accepted.committed);
}

#[test]
fn inspection_and_export_use_the_parsed_body_and_preserve_cell_bytes() {
    use arcweft_agent_repl::ReplCellExecutionStatus;
    use arcweft_lang_sema::types::TypeKind;
    use arcweft_lang_syntax::{
        incremental::{ParseStatus, SyntaxDatabase},
        parser::ParseOptions,
    };
    use arcweft_source::{
        SourceDocument, SourceDocumentId, SourceName, identity::SourceSnapshotId,
    };

    let mut repl = test_repl("test.program.inspect");
    let mut host = StaticAgentSession::new("test.program.inspect");
    let mut debug = NullDebugEventSink;
    let mut rag = DisabledRagService;
    let source = "    let left = 40i64\r\n    let right = 2i64";
    let record = repl
        .evaluate_cell(
            &ReplCellInput::statement(source),
            test_runtime(&mut host, &mut debug, &mut rag),
        )
        .unwrap()
        .record;
    assert_eq!(record.execution.status, ReplCellExecutionStatus::Executed);
    let snapshot = repl.generation_evidence();
    let cell = ReplCellInput::expression("/* 前 */ left + right");
    let parsed = repl.parse_cell(&cell).unwrap();
    let nodes = parsed.syntax_nodes().unwrap();
    let sum = nodes
        .iter()
        .find(|node| node.kind == arcweft_lang_syntax::grammar::SyntaxKind::BinaryExpression)
        .unwrap();
    assert_eq!(
        &cell.source_text()[sum.span.range().as_range()],
        "left + right"
    );
    for (index, node) in nodes.iter().enumerate() {
        assert!(node.parent.is_none_or(|parent| parent < index));
        assert_eq!(
            node.span.source().source_len(),
            u64::try_from(cell.source_text().len()).unwrap()
        );
    }
    let inspected = repl.inspect_cell(&cell).unwrap();
    assert_eq!(inspected.expression_type(), Some(&TypeKind::I64));
    assert_eq!(repl.generation_evidence(), snapshot);

    let returned = "  /* lexical trivia */ return Ok(())";
    let record = repl
        .evaluate_cell(
            &ReplCellInput::source(returned),
            test_runtime(&mut host, &mut debug, &mut rag),
        )
        .unwrap()
        .record;
    assert_eq!(record.execution.status, ReplCellExecutionStatus::Executed);
    let saved = repl.saved_source();
    let document = std::sync::Arc::new(
        SourceDocument::try_new(
            SourceDocumentId::try_new("arcweft-test://repl/saved").unwrap(),
            SourceName::path("saved.awfagent"),
            saved,
        )
        .unwrap(),
    );
    let mut database = SyntaxDatabase::try_new().unwrap();
    let syntax = database
        .parse_initial(
            SourceSnapshotId::initial(document.display_name().clone()),
            document,
            ParseOptions::default(),
        )
        .unwrap();
    assert_eq!(
        syntax.status(),
        ParseStatus::Clean,
        "{:?}",
        syntax.diagnostics()
    );
    use arcweft_lang_syntax::attachment::{AttachedFunctionBody, BlockTailNode, TypedItemNode};
    use arcweft_lang_syntax::grammar::SyntaxKind;
    let items = syntax.items().unwrap();
    let TypedItemNode::Function(controller) = &items[0] else {
        panic!("saved controller")
    };
    let controller = controller.semantics().unwrap();
    let AttachedFunctionBody::Block { block, .. } = controller.body() else {
        panic!("controller body")
    };
    let statements = block.statements().unwrap();
    let [left, right, exit] = statements.as_slice() else {
        panic!("two declarations and an exit")
    };
    assert_eq!(left.kind(), SyntaxKind::LetStatement);
    assert_eq!(right.kind(), SyntaxKind::LetStatement);
    assert_eq!(exit.kind(), SyntaxKind::ReturnStatement);
    assert!(matches!(block.tail().unwrap(), BlockTailNode::Omitted(_)));
    assert_eq!(
        &syntax.source()[left.range().start()..right.range().end()],
        source.trim_start()
    );
}

#[test]
fn repl_cell_records_literal_binding_evidence() {
    let mut repl = test_repl("test.program.binding");
    let mut host = StaticAgentSession::new("test.program.binding");
    let mut debug = NullDebugEventSink;
    let mut rag = DisabledRagService;
    let outcome = repl
        .evaluate_cell(
            &ReplCellInput::statement("let greeting = \"hello\""),
            test_runtime(&mut host, &mut debug, &mut rag),
        )
        .expect("literal statement cell should compile, commit, and execute");
    assert_eq!(outcome.record.kind, ReplCellKind::Statement);
    assert!(outcome.record.bindings.iter().any(|binding| {
        binding.name == "greeting" && binding.snapshot_kind == ReplBindingSnapshotKind::Literal
    }));
}

#[test]
fn repl_item_cell_compiles_through_a_synthetic_controller_entry() {
    let mut repl = test_repl("test.program.item");
    let mut host = StaticAgentSession::new("test.program.item");
    let mut debug = NullDebugEventSink;
    let mut rag = DisabledRagService;
    let outcome = repl
        .evaluate_cell(
            &ReplCellInput::item("fn helper() -> i64 { 1 }"),
            test_runtime(&mut host, &mut debug, &mut rag),
        )
        .expect("item cell should compile and execute through its exact Agent entry");

    assert_eq!(outcome.record.kind, ReplCellKind::Item);
    assert_eq!(outcome.record.synthetic_controller_name, "repl_cell_0");
    assert_eq!(
        outcome.record.entry.as_deref(),
        Some("entry.agent.repl.cell_0")
    );
}

#[test]
fn committed_cells_retain_observed_guards_and_exact_input_spans() {
    use arcweft_agent_repl::{ReplCellExecutionStatus, RuntimeAssertionDebugContext};
    use arcweft_core::effect::{RuntimeArtifactFingerprint, RuntimeAssertionFailure};
    use arcweft_runtime_plan::assertion_identity::RuntimeAssertionMode;
    use arcweft_tooling::runtime_diagnostic::{
        RUNTIME_ASSERTION_FAILED_CODE, RuntimeAssertionDiagnosticIdentity,
    };

    let program = "test.program.assertion";
    let mut repl = test_repl(program);
    let mut host = StaticAgentSession::new(program);
    let mut debug = NullDebugEventSink;
    let mut rag = DisabledRagService;
    for input in [
        ReplCellInput::source("assert.check(false)"),
        ReplCellInput::source("assert.check(false);"),
        ReplCellInput::source("/* 前 */ let x = 1i64;\r\n    assert.check(false)\r\n"),
        ReplCellInput::statement("  /* 後 */ assert.check(false)"),
    ] {
        let source = input.source_text();
        let outcome = repl
            .evaluate_cell(&input, test_runtime(&mut host, &mut debug, &mut rag))
            .unwrap();
        assert_eq!(outcome.record.kind, ReplCellKind::Statement);
        let execution = &outcome.record.execution;
        assert_eq!(execution.status, ReplCellExecutionStatus::Executed);
        assert!(execution.exit.is_some());
        assert_eq!(execution.host_calls, 0);
        let [observed] = execution.assertion_diagnostics.as_slice() else {
            panic!("{execution:?}")
        };
        let diagnostic = observed.diagnostic();
        assert_eq!(diagnostic.code(), RUNTIME_ASSERTION_FAILED_CODE);
        assert_eq!(diagnostic.guard(), observed.failure().assertion().guard());
        assert_eq!(
            diagnostic.identity(),
            &RuntimeAssertionDiagnosticIdentity::Session {
                mode: RuntimeAssertionMode::Check,
                condition_index: 0,
            }
        );
        let primary = diagnostic.primary().unwrap().span();
        assert_eq!(
            primary.source().revision(),
            arcweft_source::SourceRevision::for_utf8(source)
        );
        assert_eq!(&source[primary.range().as_range()], "false");
        let [secondary] = diagnostic.secondary() else {
            panic!("{diagnostic:?}")
        };
        let statement = secondary.span();
        assert_eq!(statement.source(), primary.source());
        assert_eq!(
            statement.range().start(),
            source.find("assert.check").unwrap()
        );
        assert!(statement.range().end() > primary.range().end());
        let shared = diagnostic.to_source_diagnostic();
        assert_eq!(shared.labels()[0].span(), primary);
        assert_eq!(shared.labels()[1].span(), statement);

        let projected = observed.to_debug_diagnostic(RuntimeAssertionDebugContext::new(
            "diagnostic.assert",
            None,
            None,
            None,
            Some(1),
            0,
        ));
        let payload = &projected.payload;
        let failure: RuntimeAssertionFailure =
            serde_json::from_value(payload["failure"].clone()).unwrap();
        let artifact: RuntimeArtifactFingerprint =
            serde_json::from_value(payload["artifact_fingerprint"].clone()).unwrap();
        assert_eq!(&failure, observed.failure());
        assert_eq!(artifact, observed.artifact());
        assert_eq!(
            payload["source_evidence"]["primary"]["start_byte"],
            primary.range().start()
        );
        assert_eq!(
            payload["source_evidence"]["secondary"][0]["end_byte"],
            statement.range().end()
        );
        assert_eq!(
            repl.cells(ReplCellFilter::default()).cells.last(),
            Some(&outcome.record)
        );
    }

    for source in [
        "assert.check(true)",
        "/* 前 */ return Ok(())",
        "let y = 2;\r\n  return Ok(())",
    ] {
        let outcome = repl
            .evaluate_cell(
                &ReplCellInput::source(source),
                test_runtime(&mut host, &mut debug, &mut rag),
            )
            .unwrap();
        assert_eq!(outcome.record.kind, ReplCellKind::Statement);
        assert_eq!(
            outcome.record.execution.status,
            ReplCellExecutionStatus::Executed
        );
        assert!(outcome.record.execution.assertion_diagnostics.is_empty());
    }
}

#[test]
fn repeated_assertions_are_matched_by_guard_and_position_with_bounded_history_output() {
    use arcweft_agent_repl::command::{ReplCommandJsonOptions, repl_execution_json};
    let program = "test.program.ordered";
    let mut repl = test_repl(program);
    let mut host = StaticAgentSession::new(program);
    let mut debug = NullDebugEventSink;
    let mut rag = DisabledRagService;
    let source = "assert.check(false); assert.check(false)";
    let outcome = repl
        .evaluate_cell(
            &ReplCellInput::source(source),
            test_runtime(&mut host, &mut debug, &mut rag),
        )
        .unwrap();
    let execution = &outcome.record.execution;
    let [first, second] = execution.assertion_diagnostics.as_slice() else {
        panic!("{execution:?}")
    };
    assert_ne!(first.diagnostic().guard(), second.diagnostic().guard());
    assert_eq!(
        first.diagnostic().primary().unwrap().span().range().start(),
        source.find("false").unwrap()
    );
    assert_eq!(
        second
            .diagnostic()
            .primary()
            .unwrap()
            .span()
            .range()
            .start(),
        source.rfind("false").unwrap()
    );

    for (include, count) in [(true, 1), (false, 0)] {
        let value = repl_execution_json(
            execution,
            &ReplCommandJsonOptions {
                max_items: std::num::NonZeroUsize::MIN,
                max_string_bytes: std::num::NonZeroUsize::new(3).unwrap(),
                include_diagnostics: include,
            },
        );
        assert_eq!(value["assertion_failure_count"], 2);
        assert_eq!(value["assertion_diagnostics_truncated"], true);
        let rows = value["assertion_diagnostics"].as_array().unwrap();
        assert_eq!(rows.len(), count);
        if include {
            assert_eq!(rows[0]["condition_index"], 0);
            assert_eq!(rows[0]["mode"], "check");
            assert!(rows[0]["message"].as_str().unwrap().len() <= 3);
        }
    }
}

fn test_repl(program_hash: &str) -> ReplSession {
    ReplSession::new(
        ReplBaseSnapshot::new(
            "test",
            &ProgramHash::new(program_hash),
            std::sync::Arc::new(arcweft_lang_sema::env::TypeCheckEnv::standard()),
            [],
        ),
        ReplSessionOptions::default(),
    )
}

fn test_runtime<'a>(
    host: &'a mut StaticAgentSession,
    debug: &'a mut NullDebugEventSink,
    rag: &'a mut DisabledRagService,
) -> arcweft_agent_repl::ReplEvaluationRuntime<
    'a,
    StaticAgentSession,
    NullDebugEventSink,
    DisabledRagService,
> {
    arcweft_agent_repl::ReplEvaluationRuntime::new(
        host,
        debug,
        rag,
        AgentRunnerConfig::new(SessionId::new("session.repl.test").unwrap()),
    )
    .with_run_config(AgentControllerRunConfig {
        max_steps: 16,
        max_ops_per_step: 128,
    })
}

#[derive(Clone, Debug)]
struct StaticAgentSession {
    program_hash: String,
}

impl StaticAgentSession {
    fn new(program_hash: &str) -> Self {
        Self {
            program_hash: program_hash.to_owned(),
        }
    }
}

impl AgentSession for StaticAgentSession {
    type Error = std::convert::Infallible;

    fn info(&mut self) -> Result<AgentSessionInfo, Self::Error> {
        Ok(AgentSessionInfo {
            session_id: "session.repl.test".to_owned(),
            program_hash: self.program_hash.clone(),
            project_entities: Vec::new(),
            project_graph: AgentProjectGraph::default(),
            profile: None,
            capabilities: Vec::new(),
        })
    }

    fn observe(&mut self, _request: ObserveRequest) -> Result<ObservationEnvelope, Self::Error> {
        unreachable!("test cells do not request observations")
    }

    fn act(&mut self, _action: AgentAction) -> Result<ActionResult, Self::Error> {
        unreachable!("test cells do not request actions")
    }

    fn capture(&mut self, _request: CaptureRequest) -> Result<CaptureResult, Self::Error> {
        unreachable!("test cells do not request captures")
    }

    fn read_resource(&mut self, _uri: &str) -> Result<AgentResource, Self::Error> {
        unreachable!("test cells do not request resource reads")
    }

    fn step_frames(&mut self, _count: u32) -> Result<ObservationEnvelope, Self::Error> {
        unreachable!("test cells do not wait")
    }
}
