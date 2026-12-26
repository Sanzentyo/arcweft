use std::collections::BTreeMap;

use arcweft_agent_protocol::protocol::{AgentProjectGraph, AgentSessionInfo, ObservationEnvelope};
use arcweft_agent_repl::command::{
    AgentSessionReplCommandHost, BuiltinReplCommandHandler, CancelCommand, ReplCancelOutcome,
    ReplCommandContext, ReplCommandDiagnosticCode, ReplCommandEvidence, ReplCommandHandler,
    ReplCommandHost, ReplCommandHostResult, ReplCommandStatus, ReplInput, ReplTracePolicy,
    parse_repl_command, parse_repl_input,
};
use arcweft_agent_repl::{ReplBaseSnapshot, ReplSession, ReplSessionOptions};
use arcweft_lang_sema::project_index::ProgramHash;

fn test_session() -> ReplSession {
    ReplSession::new(
        ReplBaseSnapshot::new(
            "trace.base",
            &ProgramHash::new("hash.trace.base"),
            std::sync::Arc::new(arcweft_lang_sema::env::TypeCheckEnv::standard()),
            [],
        ),
        ReplSessionOptions::default(),
    )
}

#[test]
fn repl_trace_rejects_cell_submission_before_execution() {
    let mut session = test_session();
    let input = match parse_repl_input("observe()").expect("input parses") {
        ReplInput::Cell(input) => input,
        other => panic!("expected cell input, got {other:?}"),
    };
    let mut context =
        ReplCommandContext::new(&mut session).with_trace_policy(ReplTracePolicy::ReadOnlyTrace);

    let result = context
        .reject_cell_submission_if_read_only(&input)
        .expect("read-only trace rejects cells");

    assert_eq!(result.status, ReplCommandStatus::Rejected);
    assert_eq!(
        result.diagnostics[0].code,
        ReplCommandDiagnosticCode::ReadOnlyTraceRejected
    );
    assert!(matches!(
        result.evidence,
        ReplCommandEvidence::CellSubmissionRejected(evidence)
            if evidence.source_len == "observe()".len()
                && evidence.policy == ReplTracePolicy::ReadOnlyTrace
    ));
}

#[test]
fn repl_trace_rejects_mutating_session_commands() {
    let mut session = test_session();
    let mut context =
        ReplCommandContext::new(&mut session).with_trace_policy(ReplTracePolicy::ReadOnlyTrace);
    let mut handler = BuiltinReplCommandHandler;

    let result = handler.handle(&mut context, parse_repl_command(":reset").unwrap());

    assert_eq!(result.status, ReplCommandStatus::Rejected);
    assert_eq!(
        result.diagnostics[0].code,
        ReplCommandDiagnosticCode::ReadOnlyTraceRejected
    );
}

#[test]
fn repl_trace_allows_read_only_inspection_commands() {
    let mut session = test_session();
    let mut context =
        ReplCommandContext::new(&mut session).with_trace_policy(ReplTracePolicy::ReadOnlyTrace);
    let mut handler = BuiltinReplCommandHandler;

    let result = handler.handle(
        &mut context,
        parse_repl_command(":generations --tiers").unwrap(),
    );

    assert_eq!(result.status, ReplCommandStatus::Ok);
    assert!(matches!(
        result.evidence,
        ReplCommandEvidence::Generations(evidence)
            if evidence.generation.committed_cells == 0 && evidence.tiers.is_some()
    ));
}

#[test]
fn repl_trace_observation_reads_the_recorded_frames_without_overlay_mutation() {
    use arcweft_agent_protocol::{
        ids::AgentRunId,
        trace::{AgentTraceKind, AgentTraceRecord},
    };
    use arcweft_agent_runner::session::ReplayAgentSession;

    let mut session = test_session();
    let before = session.generation_evidence();
    let records = [11, 48]
        .into_iter()
        .enumerate()
        .map(|(sequence, tick)| {
            AgentTraceRecord::try_new(
                AgentRunId::new("run.replay").unwrap(),
                None,
                u64::try_from(sequence).unwrap(),
                Some(tick),
                AgentTraceKind::ObservationReceived,
                serde_json::to_value(observation(tick)).unwrap(),
            )
            .unwrap()
        })
        .collect();
    let mut replay = ReplayAgentSession::from_trace_records(records);
    let mut host = AgentSessionReplCommandHost::new(&mut replay);
    let mut context = ReplCommandContext::new(&mut session)
        .with_trace_policy(ReplTracePolicy::ReadOnlyTrace)
        .with_host(&mut host);
    let mut handler = BuiltinReplCommandHandler;
    let first = handler.handle(&mut context, parse_repl_command(":observe").unwrap());
    assert!(matches!(first.evidence, ReplCommandEvidence::Observation(row) if row.tick == 11));
    let next = handler.handle(&mut context, parse_repl_command(":step 2").unwrap());
    assert!(matches!(next.evidence, ReplCommandEvidence::Step(row)
        if row.frames == 2 && row.observation.tick == 48));
    assert_eq!(replay.cursor(), 2);
    assert_eq!(session.generation_evidence(), before);
}

#[test]
fn repl_trace_blocks_live_calls_even_when_the_profile_is_named_like_a_replay() {
    #[derive(Default)]
    struct TrackingHost {
        observations: usize,
        steps: u32,
        cancels: usize,
    }

    impl ReplCommandHost for TrackingHost {
        fn session_info(&mut self) -> ReplCommandHostResult<AgentSessionInfo> {
            Ok(AgentSessionInfo {
                session_id: "trace.session".to_owned(),
                program_hash: "hash.trace.base".to_owned(),
                project_entities: Vec::new(),
                project_graph: AgentProjectGraph::default(),
                profile: Some("trace.replay".to_owned()),
                capabilities: vec!["observe".to_owned()],
            })
        }

        fn observe(
            &mut self,
            _command: &arcweft_agent_repl::command::ObserveCommand,
        ) -> ReplCommandHostResult<ObservationEnvelope> {
            self.observations += 1;
            Ok(observation(1))
        }

        fn step(
            &mut self,
            command: &arcweft_agent_repl::command::StepCommand,
        ) -> ReplCommandHostResult<ObservationEnvelope> {
            self.steps += command.frames;
            Ok(observation(u64::from(self.steps)))
        }

        fn cancel(&mut self, command: &CancelCommand) -> ReplCommandHostResult<ReplCancelOutcome> {
            self.cancels += 1;
            Ok(ReplCancelOutcome {
                target: command.target.clone(),
                cancelled: 1,
                pending_after: 0,
            })
        }
    }

    let mut session = test_session();
    let mut host = TrackingHost::default();
    let mut handler = BuiltinReplCommandHandler;
    for policy in [ReplTracePolicy::ReadOnlyTrace, ReplTracePolicy::ReadWrite] {
        let mut context = ReplCommandContext::new(&mut session)
            .with_trace_policy(policy)
            .with_host(&mut host);
        for input in [":observe", ":step 2", ":cancel all"] {
            let result = handler.handle(&mut context, parse_repl_command(input).unwrap());
            if policy == ReplTracePolicy::ReadOnlyTrace {
                assert_eq!(result.status, ReplCommandStatus::Rejected);
                assert_eq!(
                    result.diagnostics[0].code,
                    ReplCommandDiagnosticCode::ReadOnlyTraceRejected
                );
            } else {
                assert_eq!(result.status, ReplCommandStatus::Ok);
            }
        }
        let counts = (host.observations, host.steps, host.cancels);
        match policy {
            ReplTracePolicy::ReadOnlyTrace => assert_eq!(counts, (0, 0, 0)),
            ReplTracePolicy::ReadWrite => assert_eq!(counts, (1, 2, 1)),
        }
    }
}

fn observation(tick: u64) -> ObservationEnvelope {
    ObservationEnvelope {
        tick,
        frame_id: format!("trace.frame.{tick}"),
        state_hash: format!("trace.state.{tick}"),
        render_hash: format!("trace.render.{tick}"),
        actions: Vec::new(),
        signals: BTreeMap::new(),
        payload: serde_json::json!({ "trace_tick": tick }),
    }
}
