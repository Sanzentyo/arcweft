use crate::app::project::CheckedModule;
use arcweft_core::engine::{Engine, FlowExit, FlowFiberStatus};
use arcweft_core::plan::{
    RuntimeRouteBindingSource, RuntimeRoutePath, RuntimeRoutePathSegment, RuntimeRouteSpec,
};
use arcweft_core::step::{
    RuntimeStepBudget, RuntimeStepInput, RuntimeStepMode, RuntimeStepOptions,
};
use arcweft_core::value::{RuntimeFlowParameterBinding, RuntimeValue};
use arcweft_host_adapter::HostCallPolicy;
use arcweft_runtime_accelerator::{RuntimePureAccelerator, RuntimePureAcceleratorConfig};
use arcweft_tooling::runtime_diagnostic::{
    RuntimeAssertionDiagnostic, project_runtime_assertion_fault,
};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NativeHttpServerConfig {
    pub(crate) listen: SocketAddr,
    pub(crate) once: bool,
    pub(crate) max_ops: usize,
    pub(crate) pure_config: RuntimePureAcceleratorConfig,
    pub(crate) host_policy: HostCallPolicy,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct NativeHttpServerReport {
    pub(crate) listen: String,
    pub(crate) handled_requests: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NativeHttpResponse {
    pub(crate) status: u16,
    pub(crate) body: String,
    pub(crate) assertion_diagnostics: Vec<RuntimeAssertionDiagnostic>,
}

impl NativeHttpResponse {
    fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            assertion_diagnostics: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub(crate) enum ServerAdapterError {
    #[error("native HTTP adapter failed to bind {addr}: {message}")]
    Bind { addr: SocketAddr, message: String },
    #[error("native HTTP adapter failed to accept a request: {0}")]
    Accept(String),
    #[error("native HTTP adapter failed to read a request: {0}")]
    Read(String),
    #[error("native HTTP adapter failed to write a response: {0}")]
    Write(String),
    #[error("native HTTP adapter requires host call `{0}` from the active adapter manifest")]
    MissingHostCall(String),
    #[error("invalid HTTP request")]
    InvalidRequest,
    #[error("checked route binding references absent capture coordinate {capture:?}")]
    InvalidRouteBinding {
        capture: arcweft_core::plan::RouteCaptureCoordinate,
    },
    #[error("fresh runtime assertion identity projection failed: {0}")]
    AssertionProjection(
        #[from] arcweft_runtime_plan::assertion_identity::RuntimeAssertionProjectionError,
    ),
}

pub(crate) fn serve_native_http(
    checked: &CheckedModule,
    routes: &[RuntimeRouteSpec],
    config: &NativeHttpServerConfig,
) -> Result<NativeHttpServerReport, ServerAdapterError> {
    let listener = TcpListener::bind(config.listen).map_err(|error| ServerAdapterError::Bind {
        addr: config.listen,
        message: error.to_string(),
    })?;
    let listen = listener
        .local_addr()
        .map_or_else(|_| config.listen.to_string(), |addr| addr.to_string());
    let mut handled_requests = 0;
    loop {
        let (stream, _) = listener
            .accept()
            .map_err(|error| ServerAdapterError::Accept(error.to_string()))?;
        serve_stream(stream, checked, routes, config)?;
        handled_requests += 1;
        if config.once {
            break;
        }
    }
    Ok(NativeHttpServerReport {
        listen,
        handled_requests,
    })
}

fn serve_stream(
    mut stream: TcpStream,
    checked: &CheckedModule,
    routes: &[RuntimeRouteSpec],
    config: &NativeHttpServerConfig,
) -> Result<(), ServerAdapterError> {
    let mut buffer = vec![0_u8; 64 * 1024];
    let read = stream
        .read(&mut buffer)
        .map_err(|error| ServerAdapterError::Read(error.to_string()))?;
    let request = String::from_utf8_lossy(&buffer[..read]);
    let response = handle_http_request(
        checked,
        routes,
        &request,
        config.max_ops,
        config.pure_config,
        &config.host_policy,
    )?;
    for diagnostic in &response.assertion_diagnostics {
        eprintln!("error[{}]: {}", diagnostic.code(), diagnostic.message());
    }
    stream
        .write_all(http_response_bytes(&response).as_bytes())
        .map_err(|error| ServerAdapterError::Write(error.to_string()))
}

pub(crate) fn handle_http_request(
    checked: &CheckedModule,
    routes: &[RuntimeRouteSpec],
    request: &str,
    max_ops: usize,
    pure_config: RuntimePureAcceleratorConfig,
    host_policy: &HostCallPolicy,
) -> Result<NativeHttpResponse, ServerAdapterError> {
    require_host_call(host_policy, "http.respond")?;
    let parsed = parse_http_request(request)?;
    let Some((route, params)) = routes
        .iter()
        .find_map(|route| route_match(route, &parsed).map(|params| (route, params)))
    else {
        return Ok(NativeHttpResponse::new(404, "not found"));
    };
    run_route_flow(checked, route, &params, max_ops, pure_config)
}

fn require_host_call(host_policy: &HostCallPolicy, id: &str) -> Result<(), ServerAdapterError> {
    if host_policy.contains(id) {
        Ok(())
    } else {
        Err(ServerAdapterError::MissingHostCall(id.to_owned()))
    }
}

fn run_route_flow(
    checked: &CheckedModule,
    route: &RuntimeRouteSpec,
    params: &[String],
    max_ops: usize,
    pure_config: RuntimePureAcceleratorConfig,
) -> Result<NativeHttpResponse, ServerAdapterError> {
    let flow_parameter_bindings = request_bindings(route, params)?;
    let invocation = match checked
        .runtime_plan()
        .plan
        .clone()
        .seal_flow_invocation(route.target.clone(), flow_parameter_bindings)
    {
        Ok(invocation) => invocation,
        Err(error) => {
            return Ok(NativeHttpResponse::new(
                500,
                format!("failed to seal server route invocation: {error}"),
            ));
        }
    };
    let mut pure = RuntimePureAccelerator::with_config(pure_config, invocation.plan());
    let mut executor = match Engine::for_flow_invocation(invocation) {
        Ok(executor) => executor,
        Err(error) => {
            return Ok(NativeHttpResponse::new(
                500,
                format!("failed to dispatch server route: {error}"),
            ));
        }
    };
    let result = executor.step_with_pure_backend(
        RuntimeStepInput::default(),
        RuntimeStepOptions {
            mode: RuntimeStepMode::Server,
            budget: RuntimeStepBudget { max_ops },
            ..RuntimeStepOptions::default()
        },
        &mut pure,
    );
    let assertion_diagnostics = result
        .output
        .effects
        .line
        .iter()
        .filter_map(arcweft_core::effect::LineEffectRequest::assertion_failure)
        .map(|failure| {
            checked
                .execution_diagnostics
                .project_assertion_failure(failure)
                .map(|fault| project_runtime_assertion_fault(&fault))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut response = if let Some(diagnostic) = result.output.diagnostics.first() {
        NativeHttpResponse::new(500, diagnostic.message.clone())
    } else {
        match &executor.fiber().frame.status {
            FlowFiberStatus::Done(FlowExit::Return(value)) => {
                NativeHttpResponse::new(200, value.clone())
            }
            FlowFiberStatus::Done(FlowExit::Done) => NativeHttpResponse::new(204, String::new()),
            FlowFiberStatus::Failed(diagnostic) => {
                NativeHttpResponse::new(500, diagnostic.message.clone())
            }
            FlowFiberStatus::Running
            | FlowFiberStatus::DurationWaiting(_)
            | FlowFiberStatus::Dialogue(_)
            | FlowFiberStatus::NeedWaiting(_)
            | FlowFiberStatus::ActionWaiting(_)
            | FlowFiberStatus::WaitingMany(_)
            | FlowFiberStatus::HostCall(_)
            | FlowFiberStatus::Choice(_) => {
                NativeHttpResponse::new(202, "route did not complete in this server step")
            }
        }
    };
    response.assertion_diagnostics = assertion_diagnostics;
    Ok(response)
}

fn request_bindings(
    route: &RuntimeRouteSpec,
    params: &[String],
) -> Result<Vec<RuntimeFlowParameterBinding>, ServerAdapterError> {
    route
        .bindings
        .iter()
        .map(|binding| match binding.source {
            RuntimeRouteBindingSource::PathCapture(capture) => {
                let index = capture
                    .index()
                    .map_err(|_| ServerAdapterError::InvalidRouteBinding { capture })?;
                let value = params
                    .get(index)
                    .ok_or(ServerAdapterError::InvalidRouteBinding { capture })?;
                Ok(RuntimeFlowParameterBinding {
                    parameter: binding.parameter,
                    value: RuntimeValue::String(value.clone()),
                })
            }
        })
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct HttpRequestHead {
    method: String,
    path: String,
    body: String,
}

fn parse_http_request(request: &str) -> Result<HttpRequestHead, ServerAdapterError> {
    let (head, body) = request.split_once("\r\n\r\n").unwrap_or((request, ""));
    let request_line = head
        .lines()
        .next()
        .ok_or(ServerAdapterError::InvalidRequest)?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or(ServerAdapterError::InvalidRequest)?
        .to_owned();
    let raw_path = parts
        .next()
        .ok_or(ServerAdapterError::InvalidRequest)?
        .to_owned();
    let path = raw_path
        .split_once('?')
        .map_or(raw_path.as_str(), |(path, _)| path)
        .to_owned();
    Ok(HttpRequestHead {
        method,
        path,
        body: body.to_owned(),
    })
}

fn route_match(route: &RuntimeRouteSpec, request: &HttpRequestHead) -> Option<Vec<String>> {
    let method_matches = route.method.as_str().eq_ignore_ascii_case(&request.method);
    if !method_matches {
        return None;
    }
    match_path(&route.path, &request.path)
}

fn match_path(pattern: &RuntimeRoutePath, path: &str) -> Option<Vec<String>> {
    let pattern_segments = pattern.segments();
    let path_segments = split_path(path);
    if pattern_segments.len() != path_segments.len() {
        return None;
    }
    pattern_segments.iter().zip(path_segments).try_fold(
        Vec::new(),
        |mut params, (pattern, value)| match pattern {
            RuntimeRoutePathSegment::Capture(coordinate) => {
                if coordinate.index().ok()? != params.len() {
                    return None;
                }
                params.push(value.to_owned());
                Some(params)
            }
            RuntimeRoutePathSegment::Literal(literal) if literal == value => Some(params),
            RuntimeRoutePathSegment::Literal(_) => None,
        },
    )
}

fn split_path(path: &str) -> Vec<&str> {
    path.trim_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

fn http_response_bytes(response: &NativeHttpResponse) -> String {
    let status_text = match response.status {
        202 => "Accepted",
        204 => "No Content",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };
    format!(
        "HTTP/1.1 {} {}\r\ncontent-length: {}\r\ncontent-type: text/plain; charset=utf-8\r\nconnection: close\r\n\r\n{}",
        response.status,
        status_text,
        response.body.len(),
        response.body
    )
}
