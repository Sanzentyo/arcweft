use std::{
    collections::VecDeque,
    fmt::{self, Display, Formatter},
    io::{BufRead as _, BufReader, Read as _, Write as _},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Condvar, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use arcweft_agent_mcp::model::{McpCallToolResult, McpReadResourceResult, McpToolDescriptor};
use arcweft_agent_mcp::rpc::{InitializeResult, Message, ReplyError};
use arcweft_agent_mcp_client::{ConnectOptions, McpClientTransport};
use serde::Deserialize;
use serde_json::json;
use thiserror::Error;

pub(in crate::app::agent) struct StdioMcpEndpoint {
    pub(in crate::app::agent) program: String,
    pub(in crate::app::agent) args: Vec<String>,
}

#[derive(Debug)]
pub(in crate::app::agent) struct StdioMcpTransport {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout_rx: mpsc::Receiver<std::io::Result<String>>,
    stderr_tail: Arc<StderrCollector>,
    policy: StdioMcpTransportPolicy,
    next_id: u64,
}

#[derive(Debug, Clone, Copy)]
struct StdioMcpTransportPolicy {
    request_timeout: Duration,
    shutdown_grace_timeout: Duration,
    stderr_tail_bytes: usize,
}

impl Default for StdioMcpTransportPolicy {
    fn default() -> Self {
        Self {
            request_timeout: ConnectOptions::default().timeout,
            shutdown_grace_timeout: Duration::from_secs(2),
            stderr_tail_bytes: 16 * 1024,
        }
    }
}

#[derive(Debug)]
struct BoundedStderrTail {
    bytes: VecDeque<u8>,
    capacity: usize,
}

#[derive(Debug)]
enum StderrReadState {
    Reading,
    Eof,
    Failed(Arc<std::io::Error>),
}

#[derive(Debug, Error)]
pub(in crate::app::agent) enum StderrCollectionError {
    #[error("stderr read failed: {0}")]
    Read(#[source] Arc<std::io::Error>),
    #[error("stderr publication deadline expired")]
    DeadlineExpired,
    #[error("stderr collector state is poisoned")]
    Poisoned,
}

#[derive(Debug)]
pub(in crate::app::agent) enum StderrCaptureOutcome {
    Complete,
    ChildStatus(std::io::Error),
    ChildTermination(std::io::Error),
    ChildExitDeadline,
    Collection(StderrCollectionError),
}

impl Display for StderrCaptureOutcome {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Complete => formatter.write_str("complete"),
            Self::ChildStatus(message) => write!(formatter, "child status read failed: {message}"),
            Self::ChildTermination(message) => {
                write!(formatter, "child termination failed: {message}")
            }
            Self::ChildExitDeadline => formatter.write_str("child termination deadline expired"),
            Self::Collection(error) => Display::fmt(error, formatter),
        }
    }
}

#[derive(Debug)]
struct StderrCollection {
    tail: BoundedStderrTail,
    state: StderrReadState,
}

#[derive(Debug)]
struct StderrCollector {
    collection: Mutex<StderrCollection>,
    changed: Condvar,
}

impl StderrCollector {
    fn new(capacity: usize) -> Self {
        Self {
            collection: Mutex::new(StderrCollection {
                tail: BoundedStderrTail::new(capacity),
                state: StderrReadState::Reading,
            }),
            changed: Condvar::new(),
        }
    }

    fn text(&self) -> String {
        self.collection
            .lock()
            .map(|collection| collection.tail.text())
            .unwrap_or_default()
    }

    fn push(&self, bytes: &[u8]) {
        if let Ok(mut collection) = self.collection.lock() {
            collection.tail.push(bytes);
        }
    }

    fn finish(&self, state: StderrReadState) {
        if let Ok(mut collection) = self.collection.lock() {
            collection.state = state;
        }
        self.changed.notify_all();
    }

    /// Publishes only a completed stream or an explicit deadline/read failure.
    /// The buffer remains bounded even while a descendant still holds a pipe.
    fn finish_capture(&self, deadline: Instant) -> Result<(), StderrCollectionError> {
        let collection = self
            .collection
            .lock()
            .map_err(|_| StderrCollectionError::Poisoned)?;
        let (collection, _) = self
            .changed
            .wait_timeout_while(
                collection,
                deadline.saturating_duration_since(Instant::now()),
                |collection| matches!(collection.state, StderrReadState::Reading),
            )
            .map_err(|_| StderrCollectionError::Poisoned)?;
        match &collection.state {
            StderrReadState::Eof => Ok(()),
            StderrReadState::Failed(error) => Err(StderrCollectionError::Read(Arc::clone(error))),
            StderrReadState::Reading => Err(StderrCollectionError::DeadlineExpired),
        }
    }
}

impl BoundedStderrTail {
    fn new(capacity: usize) -> Self {
        Self {
            bytes: VecDeque::with_capacity(capacity.min(1024)),
            capacity,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        if chunk.len() >= self.capacity {
            self.bytes.clear();
            self.bytes.extend(&chunk[chunk.len() - self.capacity..]);
            return;
        }
        let overflow = self.bytes.len().saturating_sub(self.capacity - chunk.len());
        self.bytes.drain(..overflow);
        self.bytes.extend(chunk);
    }

    fn text(&self) -> String {
        let bytes = self.bytes.iter().copied().collect::<Vec<_>>();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

impl StdioMcpTransport {
    pub(in crate::app::agent) fn spawn(
        endpoint: &StdioMcpEndpoint,
    ) -> Result<Self, StdioMcpTransportError> {
        Self::spawn_with_policy(endpoint, StdioMcpTransportPolicy::default())
    }

    fn from_child(
        child: Child,
        stdin: ChildStdin,
        stdout: ChildStdout,
        stderr: ChildStderr,
        policy: StdioMcpTransportPolicy,
    ) -> Self {
        let stdout_rx = spawn_stdout_reader(stdout);
        let stderr_tail = Arc::new(StderrCollector::new(policy.stderr_tail_bytes));
        spawn_stderr_reader(stderr, Arc::clone(&stderr_tail));
        Self {
            child,
            stdin: Some(stdin),
            stdout_rx,
            stderr_tail,
            policy,
            next_id: 1,
        }
    }

    fn request<T>(
        &mut self,
        method: &'static str,
        params: &serde_json::Value,
    ) -> Result<T, StdioMcpTransportError>
    where
        T: serde::de::DeserializeOwned,
    {
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or(StdioMcpTransportError::IdExhausted)?;
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.write_message(method, &request)?;

        let timeout = self.policy.request_timeout;
        let started = Instant::now();
        loop {
            // Notifications share the response stream. Receiving one must
            // neither fulfill the request nor extend its original deadline.
            let remaining = timeout.saturating_sub(started.elapsed());
            let next = if remaining.is_zero() {
                Err(mpsc::RecvTimeoutError::Timeout)
            } else {
                self.stdout_rx.recv_timeout(remaining)
            };
            let line = match next {
                Ok(Ok(line)) => line,
                Ok(Err(source)) => {
                    return Err(StdioMcpTransportError::Read {
                        operation: method,
                        source,
                        stderr_tail: self.stderr_tail_text(),
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let stderr_completion = self.abort_timed_out_request();
                    return Err(StdioMcpTransportError::Timeout {
                        operation: method,
                        timeout_millis: timeout.as_millis(),
                        stderr_tail: self.stderr_tail_text(),
                        stderr_completion,
                    });
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(StdioMcpTransportError::Closed {
                        operation: method,
                        stderr_tail: self.stderr_tail_text(),
                    });
                }
            };
            let decode = |source| StdioMcpTransportError::Decode {
                operation: method,
                source,
            };
            let message = serde_json::from_str::<Message>(&line).map_err(decode)?;
            if let Some(result) =
                message
                    .reply_to(id)
                    .map_err(|source| StdioMcpTransportError::Reply {
                        operation: method,
                        source,
                    })?
            {
                return serde_json::from_value(result).map_err(decode);
            }
        }
    }

    fn write_message(
        &mut self,
        operation: &'static str,
        message: &serde_json::Value,
    ) -> Result<(), StdioMcpTransportError> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(StdioMcpTransportError::Closed {
                operation,
                stderr_tail: self.stderr_tail_text(),
            });
        };
        stdin
            .write_all(&line)
            .and_then(|()| stdin.flush())
            .map_err(|source| StdioMcpTransportError::Write {
                operation,
                source,
                stderr_tail: self.stderr_tail_text(),
            })
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.child.try_wait().ok().flatten().is_some() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn stderr_tail_text(&self) -> String {
        self.stderr_tail.text()
    }

    fn abort_timed_out_request(&mut self) -> StderrCaptureOutcome {
        self.stdin.take();
        let deadline = Instant::now() + self.policy.shutdown_grace_timeout;
        match self.child.try_wait() {
            Ok(Some(_)) => {}
            Ok(None) => {
                if let Err(error) = self.child.kill() {
                    return StderrCaptureOutcome::ChildTermination(error);
                }
                if !self.wait_for_exit(deadline.saturating_duration_since(Instant::now())) {
                    return StderrCaptureOutcome::ChildExitDeadline;
                }
            }
            Err(error) => return StderrCaptureOutcome::ChildStatus(error),
        }
        match self.stderr_tail.finish_capture(deadline) {
            Ok(()) => StderrCaptureOutcome::Complete,
            Err(error) => StderrCaptureOutcome::Collection(error),
        }
    }

    fn spawn_with_policy(
        endpoint: &StdioMcpEndpoint,
        policy: StdioMcpTransportPolicy,
    ) -> Result<Self, StdioMcpTransportError> {
        let mut child = Command::new(&endpoint.program)
            .args(&endpoint.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| StdioMcpTransportError::Spawn {
                program: endpoint.program.clone(),
                source: error,
            })?;
        let stdin = child
            .stdin
            .take()
            .ok_or(StdioMcpTransportError::MissingPipe { pipe: "stdin" })?;
        let stdout = child
            .stdout
            .take()
            .ok_or(StdioMcpTransportError::MissingPipe { pipe: "stdout" })?;
        let stderr = child
            .stderr
            .take()
            .ok_or(StdioMcpTransportError::MissingPipe { pipe: "stderr" })?;
        Ok(Self::from_child(child, stdin, stdout, stderr, policy))
    }
}

impl McpClientTransport for StdioMcpTransport {
    type Error = StdioMcpTransportError;

    fn initialize(&mut self, options: &ConnectOptions) -> Result<InitializeResult, Self::Error> {
        self.policy.request_timeout = options.timeout;
        self.request("initialize", &serde_json::to_value(&options.initialize)?)
    }

    fn initialized(&mut self) -> Result<(), Self::Error> {
        self.write_message(
            "notifications/initialized",
            &json!({
                "jsonrpc": "2.0", "method": "notifications/initialized"
            }),
        )
    }

    fn list_tools(&mut self) -> Result<Vec<McpToolDescriptor>, Self::Error> {
        #[derive(Deserialize)]
        struct ToolsList {
            tools: Vec<McpToolDescriptor>,
        }
        self.request::<ToolsList>("tools/list", &json!({}))
            .map(|list| list.tools)
    }

    fn call_tool(
        &mut self,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<McpCallToolResult, Self::Error> {
        self.request(
            "tools/call",
            &json!({
                "name": name,
                "arguments": arguments,
            }),
        )
    }

    fn read_resource(&mut self, uri: &str) -> Result<McpReadResourceResult, Self::Error> {
        self.request("resources/read", &json!({ "uri": uri }))
    }
}

impl Drop for StdioMcpTransport {
    fn drop(&mut self) {
        // EOF is the MCP stdio shutdown signal. Timed-out requests already
        // own termination and a separate bounded stderr collection deadline.
        if self.stdin.take().is_some() && !self.wait_for_exit(self.policy.shutdown_grace_timeout) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn spawn_stdout_reader(stdout: ChildStdout) -> mpsc::Receiver<std::io::Result<String>> {
    let (tx, rx) = mpsc::sync_channel(16);
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if tx.send(Ok(line)).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = tx.send(Err(error));
                    break;
                }
            }
        }
    });
    rx
}

fn spawn_stderr_reader(stderr: ChildStderr, tail: Arc<StderrCollector>) {
    thread::spawn(move || collect_stderr(stderr, &tail));
}

fn collect_stderr(stderr: impl std::io::Read, tail: &StderrCollector) {
    let mut reader = BufReader::new(stderr);
    let mut chunk = [0_u8; 1024];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => {
                tail.finish(StderrReadState::Eof);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => {
                tail.finish(StderrReadState::Failed(Arc::new(error)));
                break;
            }
            Ok(read) => {
                tail.push(&chunk[..read]);
            }
        }
    }
}

#[derive(Debug, Error)]
pub(in crate::app::agent) enum StdioMcpTransportError {
    #[error("failed to spawn MCP stdio endpoint `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("MCP stdio child did not expose {pipe}")]
    MissingPipe { pipe: &'static str },
    #[error("failed to write MCP {operation} request: {source}")]
    Write {
        operation: &'static str,
        #[source]
        source: std::io::Error,
        stderr_tail: String,
    },
    #[error("failed to read MCP {operation} response: {source}; stderr tail: {stderr_tail}")]
    Read {
        operation: &'static str,
        #[source]
        source: std::io::Error,
        stderr_tail: String,
    },
    #[error(
        "MCP stdio endpoint timed out during {operation} after {timeout_millis}ms; stderr tail: {stderr_tail}; stderr capture: {stderr_completion}"
    )]
    Timeout {
        operation: &'static str,
        timeout_millis: u128,
        stderr_tail: String,
        stderr_completion: StderrCaptureOutcome,
    },
    #[error("MCP stdio endpoint closed during {operation}; stderr tail: {stderr_tail}")]
    Closed {
        operation: &'static str,
        stderr_tail: String,
    },
    #[error("failed to decode MCP {operation} response: {source}")]
    Decode {
        operation: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("MCP request IDs exhausted")]
    IdExhausted,
    #[error("MCP {operation} reply failed: {source}")]
    Reply {
        operation: &'static str,
        #[source]
        source: ReplyError,
    },
    #[error("failed to encode MCP request params: {0}")]
    Encode(#[from] serde_json::Error),
}

impl Display for StdioMcpEndpoint {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(windows))]
    use crate::app::agent::mcp_fixture::sh_quote;
    use crate::app::agent::mcp_fixture::tool_result;
    use arcweft_agent_mcp_client::McpAgentSession;
    use arcweft_agent_protocol::{
        ids::AgentResourceUri,
        protocol::{
            ActionResult, AgentAction, AgentProjectGraph, AgentSessionInfo, CaptureFormat,
            CaptureRequest, CaptureResult, CaptureTarget, ObservationEnvelope, ObserveRequest,
        },
        resource::AgentResourceBody,
    };
    use arcweft_agent_runner::session::AgentSession;
    use std::{collections::BTreeMap, fs, path::Path};

    #[test]
    fn spawn_error_identifies_the_program_without_echoing_its_arguments() {
        let fixture = tempfile::tempdir().unwrap();
        let endpoint = StdioMcpEndpoint {
            program: fixture
                .path()
                .join("absent-agent.exe")
                .display()
                .to_string(),
            args: vec!["--private".into(), "sensitive-value".into()],
        };
        let failure = StdioMcpTransport::spawn(&endpoint).unwrap_err();
        let StdioMcpTransportError::Spawn { program, source } = failure else {
            panic!("absent executable should fail at spawn")
        };
        assert_eq!(program, endpoint.program);
        assert_eq!(endpoint.to_string(), program);
        assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn stdio_transport_roundtrips_agent_session_calls_through_fake_child() {
        let info = AgentSessionInfo {
            session_id: "session.fake".to_owned(),
            program_hash: "program.fake".to_owned(),
            project_entities: Vec::new(),
            project_graph: AgentProjectGraph::default(),
            profile: Some("fake".to_owned()),
            capabilities: vec![
                "observe".to_owned(),
                "act".to_owned(),
                "capture".to_owned(),
                "resource_read".to_owned(),
                "step_frames".to_owned(),
            ],
        };
        let observation = ObservationEnvelope {
            tick: 4,
            frame_id: "frame.4".to_owned(),
            state_hash: "state.4".to_owned(),
            render_hash: "render.4".to_owned(),
            actions: Vec::new(),
            signals: BTreeMap::new(),
            payload: serde_json::json!({ "source": "fake-child" }),
        };
        let action = ActionResult {
            accepted: true,
            before_tick: 4,
            after_tick: 5,
            before_state_hash: "state.4".to_owned(),
            after_state_hash: "state.5".to_owned(),
        };
        let capture = CaptureResult {
            uri: AgentResourceUri::new("agent://capture/fake/viewport.png")
                .expect("valid resource uri"),
            content_hash: "hash.capture".to_owned(),
            media_type: "image/png".to_owned(),
            byte_len: 7,
        };
        let endpoint = StdioMcpEndpoint::session_fixture(
            &info,
            [
                tool_result(&observation),
                tool_result(&action),
                tool_result(&observation),
                tool_result(&capture),
                json!({
                    "contents": [{
                        "uri": "agent://capture/fake/viewport.png",
                        "mimeType": "text/plain",
                        "text": "fake resource"
                    }]
                }),
            ],
        );
        let transport = StdioMcpTransport::spawn(&endpoint).expect("fake child spawns");
        let mut session =
            McpAgentSession::connect(transport, ConnectOptions::default()).expect("connect");

        assert_eq!(session.info().expect("info"), info);
        assert_eq!(
            session.observe(ObserveRequest::default()).expect("observe"),
            observation
        );
        assert_eq!(session.act(AgentAction::AdvanceText).expect("act"), action);
        assert_eq!(session.step_frames(1).expect("step"), observation);
        assert_eq!(
            session
                .capture(CaptureRequest {
                    target: CaptureTarget::Viewport,
                    format: CaptureFormat::Png,
                    capture_kind: "color".to_owned(),
                    name: "fake".to_owned(),
                })
                .expect("capture"),
            capture
        );
        assert!(matches!(
            session
                .read_resource("agent://capture/fake/viewport.png")
                .expect("resource")
                .body,
            AgentResourceBody::Text(_)
        ));
    }

    #[test]
    fn stderr_collector_distinguishes_completion_read_failure_and_deadline() {
        struct InterruptedOnce(bool);
        impl std::io::Read for InterruptedOnce {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                if std::mem::take(&mut self.0) {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
        }

        let collector = StderrCollector::new(4);
        assert!(matches!(
            collector.finish_capture(Instant::now()),
            Err(StderrCollectionError::DeadlineExpired)
        ));

        collect_stderr(InterruptedOnce(true), &collector);
        assert!(matches!(
            collector.finish_capture(Instant::now()),
            Err(StderrCollectionError::Read(source)) if source.kind() == std::io::ErrorKind::BrokenPipe
        ));
        let closed = StderrCollector::new(4);
        collect_stderr(std::io::empty(), &closed);
        closed.finish_capture(Instant::now()).unwrap();
    }

    #[test]
    fn stderr_tail_keeps_the_last_bytes_regardless_of_read_boundaries() {
        let bytes = "日本語 / abcdef".as_bytes();
        for capacity in 0..=bytes.len() + 1 {
            for split in 0..=bytes.len() {
                let mut tail = BoundedStderrTail::new(capacity);
                tail.push(&bytes[..split]);
                tail.push(&bytes[split..]);
                let expected = &bytes[bytes.len().saturating_sub(capacity)..];
                assert_eq!(tail.bytes.make_contiguous(), expected);
                assert_eq!(tail.text(), String::from_utf8_lossy(expected));
            }
        }
    }

    #[test]
    fn stdio_transport_times_out_and_retains_bounded_stderr_tail() {
        let fixture = tempfile::tempdir().expect("child fixture directory");
        let stderr = "0123456789abcdef".repeat(9);
        let policy = StdioMcpTransportPolicy {
            stderr_tail_bytes: 32,
            ..StdioMcpTransportPolicy::default()
        };
        let options = ConnectOptions {
            timeout: Duration::from_millis(250),
            ..ConnectOptions::default()
        };
        let mut transport = StdioMcpTransport::spawn_with_policy(
            &hanging_child_endpoint(fixture.path(), &stderr),
            policy,
        )
        .expect("fake child spawns");

        let deadline = Instant::now() + Duration::from_secs(2);
        let ready = transport
            .stdout_rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        assert!(
            matches!(&ready, Ok(Ok(line)) if line.trim() == "READY"),
            "child must publish readiness before the request; ready={ready:?}, child={:?}, stderr={}",
            transport.child.try_wait(),
            transport.stderr_tail_text()
        );
        let error = transport
            .initialize(&options)
            .expect_err("request should time out");

        let StdioMcpTransportError::Timeout {
            operation,
            timeout_millis,
            stderr_tail,
            stderr_completion,
        } = error
        else {
            panic!("expected timeout, got {error}");
        };
        assert_eq!(operation, "initialize");
        assert_eq!(timeout_millis, options.timeout.as_millis());
        assert!(matches!(stderr_completion, StderrCaptureOutcome::Complete));
        assert_eq!(
            stderr_tail.as_bytes(),
            &stderr.as_bytes()[stderr.len() - policy.stderr_tail_bytes..]
        );
    }

    #[test]
    fn stdio_transport_shutdown_closes_stdin_before_kill() {
        let fixture = tempfile::tempdir().expect("child fixture directory");
        let marker = fixture.path().join("graceful-shutdown.txt");
        let transport = StdioMcpTransport::spawn(&graceful_shutdown_endpoint(&marker))
            .expect("fake child spawns");
        drop(transport);

        let marker_text = fs::read_to_string(&marker).expect("shutdown marker");
        assert_eq!(marker_text.trim(), "graceful");
    }

    #[cfg(windows)]
    fn hanging_child_endpoint(directory: &Path, stderr: &str) -> StdioMcpEndpoint {
        // Publish the original no-newline stderr fixture before readiness.
        fs::write(directory.join("stderr.txt"), stderr).expect("Windows fixture stderr");
        let script = "@echo off\r\ntype \"%~dp0stderr.txt\" >&2\r\necho READY\r\n\
                      :read\r\nset /p \"line=\" || exit /b 0\r\ngoto read\r\n";
        cmd_fixture(&directory.join("hanging.cmd"), script)
    }

    #[cfg(windows)]
    fn graceful_shutdown_endpoint(marker: &Path) -> StdioMcpEndpoint {
        let marker_path = marker.to_string_lossy().replace('%', "%%");
        let script = format!(
            "@echo off\r\nset /p \"line=\" && exit /b 1\r\n> \"{marker_path}\" echo graceful\r\n"
        );
        cmd_fixture(&marker.with_extension("cmd"), &script)
    }

    #[cfg(windows)]
    fn cmd_fixture(path: &Path, script: &str) -> StdioMcpEndpoint {
        fs::write(path, script).expect("Windows fixture script");
        StdioMcpEndpoint {
            program: "cmd.exe".to_owned(),
            args: vec![
                "/D".to_owned(),
                "/Q".to_owned(),
                "/C".to_owned(),
                path.to_string_lossy().into_owned(),
            ],
        }
    }

    #[cfg(not(windows))]
    fn hanging_child_endpoint(_directory: &Path, stderr: &str) -> StdioMcpEndpoint {
        StdioMcpEndpoint {
            program: "/bin/sh".to_owned(),
            args: vec![
                "-c".to_owned(),
                format!(
                    "printf '%s' '{}' >&2; printf 'READY\\n'; while IFS= read -r line; do :; done",
                    sh_quote(stderr)
                ),
            ],
        }
    }

    #[cfg(not(windows))]
    fn graceful_shutdown_endpoint(marker: &Path) -> StdioMcpEndpoint {
        StdioMcpEndpoint {
            program: "/bin/sh".to_owned(),
            args: vec![
                "-c".to_owned(),
                format!(
                    "if IFS= read -r line; then exit 1; fi; printf '%s' graceful > '{}'",
                    sh_quote(&marker.display().to_string())
                ),
            ],
        }
    }
}
