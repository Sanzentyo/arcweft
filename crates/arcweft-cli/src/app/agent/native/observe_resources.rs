use super::*;

#[derive(Clone, Debug, serde::Serialize)]
#[serde(untagged)]
pub(super) enum AgentObserveResourceOutput {
    One(Box<AgentResource>),
    Many(Vec<AgentResource>),
}

impl AgentObserveResourceOutput {
    fn into_resources(self) -> Vec<AgentResource> {
        match self {
            Self::One(resource) => vec![*resource],
            Self::Many(resources) => resources,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(untagged)]
pub(super) enum AgentObserveMcpResourceOutput {
    OneRead(McpReadResourceResult),
    ManyRead(Vec<McpReadResourceResult>),
    List(McpListResourcesResult),
    ToolResult(McpCallToolResult),
}

pub(super) fn agent_observe_mcp_resource_output(
    resource: AgentObserveResourceOutput,
    format: AgentObserveMcpFormat,
    content_policy_mode: AgentContentPolicyMode,
) -> Result<AgentObserveMcpResourceOutput, ExitCode> {
    let resources = resource
        .into_resources()
        .into_iter()
        .map(|resource| {
            agent_publish_resource_with_mode(content_policy_mode, resource).map_err(|error| {
                eprintln!("error: {error}");
                ExitCode::FAILURE
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    match format {
        AgentObserveMcpFormat::Read => {
            let mut read_results = resources
                .into_iter()
                .map(|resource| {
                    read_resource_result(&resource).map_err(|error| agent_json_error(&error))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if read_results.len() == 1 {
                Ok(AgentObserveMcpResourceOutput::OneRead(
                    read_results.remove(0),
                ))
            } else {
                Ok(AgentObserveMcpResourceOutput::ManyRead(read_results))
            }
        }
        AgentObserveMcpFormat::List => Ok(AgentObserveMcpResourceOutput::List(
            list_resources_result(&resources),
        )),
        AgentObserveMcpFormat::ToolResult => {
            if resources.len() == 1 {
                let resource = resources.first().expect("length checked");
                Ok(AgentObserveMcpResourceOutput::ToolResult(
                    tool_result_for_resource(resource).map_err(|error| agent_json_error(&error))?,
                ))
            } else {
                Ok(AgentObserveMcpResourceOutput::ToolResult(
                    tool_result_for_resources(&resources),
                ))
            }
        }
    }
}

pub(super) fn agent_observe_resource(
    report: &AgentObservationReport,
    image_output: Option<&AgentImageOutput>,
    resource: AgentObserveResourceKind,
) -> Result<AgentObserveResourceOutput, ExitCode> {
    let resource = match resource {
        AgentObserveResourceKind::Observation => AgentObserveResourceOutput::One(Box::new(
            report
                .observation_resource()
                .map_err(|error| agent_json_error(&error))?,
        )),
        AgentObserveResourceKind::Objects => AgentObserveResourceOutput::One(Box::new(
            report
                .objects_resource()
                .map_err(|error| agent_json_error(&error))?,
        )),
        AgentObserveResourceKind::Views => AgentObserveResourceOutput::One(Box::new(
            report
                .views_resource()
                .map_err(|error| agent_json_error(&error))?,
        )),
        AgentObserveResourceKind::PresentationTree => AgentObserveResourceOutput::One(Box::new(
            report
                .presentation_tree_resource()
                .map_err(|error| agent_json_error(&error))?,
        )),
        AgentObserveResourceKind::Overlay => {
            let Some(resource) = report.overlay_svg_resource() else {
                eprintln!("error: overlay resource was not generated");
                return Err(ExitCode::from(2));
            };
            AgentObserveResourceOutput::One(Box::new(resource))
        }
        AgentObserveResourceKind::Image => {
            let Some(resource) = agent_observe_image_resource(report, image_output)? else {
                eprintln!("error: --resource image requires --image");
                return Err(ExitCode::from(2));
            };
            AgentObserveResourceOutput::One(Box::new(resource))
        }
        AgentObserveResourceKind::Logs => AgentObserveResourceOutput::One(Box::new(
            report
                .logs_resource()
                .map_err(|error| agent_json_error(&error))?,
        )),
        AgentObserveResourceKind::Signals => AgentObserveResourceOutput::One(Box::new(
            report
                .signals_resource()
                .map_err(|error| agent_json_error(&error))?,
        )),
        AgentObserveResourceKind::Audio => AgentObserveResourceOutput::One(Box::new(
            report
                .audio_resource()
                .map_err(|error| agent_json_error(&error))?,
        )),
        AgentObserveResourceKind::All => {
            AgentObserveResourceOutput::Many(agent_observe_all_resources(report, image_output)?)
        }
    };
    Ok(resource)
}

pub(super) fn agent_observe_all_resources(
    report: &AgentObservationReport,
    image_output: Option<&AgentImageOutput>,
) -> Result<Vec<AgentResource>, ExitCode> {
    let mut resources = agent_observe_base_resources(report, image_output)?;
    let mut known = resources
        .iter()
        .map(|resource| resource.uri.as_str().to_owned())
        .collect::<BTreeSet<_>>();
    for (capture, _) in capture_references(report) {
        if known.insert(capture.uri.clone()) {
            resources.push(agent_observe_resource_by_uri(report, &capture.uri)?);
        }
    }
    Ok(resources)
}

#[derive(Clone, Copy)]
enum ObservedTarget<'a> {
    Layer(&'a AgentObservedLayer),
    View(&'a AgentObservedView),
    Object(&'a AgentObservedObject),
}

fn capture_references(
    report: &AgentObservationReport,
) -> impl Iterator<Item = (&AgentCaptureRef, ObservedTarget<'_>)> {
    report
        .layers
        .iter()
        .flat_map(|layer| {
            layer
                .capture_refs
                .captures
                .iter()
                .map(move |capture| (capture, ObservedTarget::Layer(layer)))
        })
        .chain(report.views.iter().flat_map(|view| {
            view.capture_refs
                .captures
                .iter()
                .map(move |capture| (capture, ObservedTarget::View(view)))
        }))
        .chain(report.objects.iter().flat_map(|object| {
            object
                .capture_refs
                .captures
                .iter()
                .map(move |capture| (capture, ObservedTarget::Object(object)))
        }))
}

pub(super) fn agent_observe_list_resources(
    report: &AgentObservationReport,
    image_output: Option<&AgentImageOutput>,
) -> Result<Vec<AgentResource>, ExitCode> {
    let mut resources = agent_observe_base_resources(report, image_output)?;
    let mut known = resources
        .iter()
        .map(|resource| resource.uri.as_str().to_owned())
        .collect::<BTreeSet<_>>();
    for (capture, target) in capture_references(report) {
        if known.insert(capture.uri.clone()) {
            resources.push(agent_capture_ref_resource(report, target, capture)?);
        }
    }
    Ok(resources)
}

pub(super) fn agent_observe_base_resources(
    report: &AgentObservationReport,
    image_output: Option<&AgentImageOutput>,
) -> Result<Vec<AgentResource>, ExitCode> {
    let mut resources = vec![
        report
            .observation_resource()
            .map_err(|error| agent_json_error(&error))?,
        report
            .objects_resource()
            .map_err(|error| agent_json_error(&error))?,
        report
            .views_resource()
            .map_err(|error| agent_json_error(&error))?,
        report
            .presentation_tree_resource()
            .map_err(|error| agent_json_error(&error))?,
        report
            .logs_resource()
            .map_err(|error| agent_json_error(&error))?,
        report
            .signals_resource()
            .map_err(|error| agent_json_error(&error))?,
        report
            .audio_resource()
            .map_err(|error| agent_json_error(&error))?,
    ];
    if let Some(overlay) = report.overlay_svg_resource() {
        resources.push(overlay);
    }
    if let Some(image) = agent_observe_image_resource(report, image_output)? {
        resources.push(image);
    }
    Ok(resources)
}

fn agent_capture_ref_resource(
    report: &AgentObservationReport,
    target: ObservedTarget<'_>,
    capture: &AgentCaptureRef,
) -> Result<AgentResource, ExitCode> {
    let (scope, object, view) = match target {
        ObservedTarget::Layer(layer) => (
            AgentImageScope::Layer {
                id: layer.id.clone(),
            },
            None,
            None,
        ),
        ObservedTarget::Object(object) => (
            AgentImageScope::Object {
                id: object.id.clone(),
            },
            Some(AgentImageObjectRef::from_observed(object)),
            None,
        ),
        ObservedTarget::View(view) => (
            AgentImageScope::View {
                id: view.id.clone(),
            },
            None,
            Some(AgentImageViewRef::from_observed(view)),
        ),
    };
    let row_stride_bytes = arcweft_agent_protocol::image::validate_agent_image_format(
        capture.pixel_format,
        &capture.mime_type,
        capture.width,
        capture.height,
    )
    .map_err(|error| {
        eprintln!("error: capture reference format: {error}");
        ExitCode::FAILURE
    })?;
    let text_contexts = object
        .as_ref()
        .and_then(|object| object.text_context.as_ref())
        .map(|reference| {
            report
                .text_contexts
                .selected([reference])
                .expect("capture reference belongs to the observation catalog")
        });
    Ok(AgentResource {
        uri: AgentResourceUri::new(capture.uri.clone()).expect("capture reference URI is nonempty"),
        kind: AgentResourceKind::Image,
        mime_type: capture.mime_type.clone(),
        hash: report.render_hash.clone(),
        image: Some(AgentImageMetadata {
            text_contexts,
            kind: capture.kind,
            renderer: AgentImageRenderer::Native,
            scope,
            composition: capture.kind.default_capture_composition(),
            page: capture.page,
            capture_step: report.steps,
            capture_time_millis: agent_capture_time_millis(agent_report_capture_time_seconds(
                report,
            )),
            width: capture.width,
            height: capture.height,
            crop_origin: None,
            pixel_format: capture.pixel_format,
            row_stride_bytes,
            content_bbox: None,
            content_viewport_bbox: None,
            content_pixels: None,
            object,
            view,
            selected_capture: capture.selected_capture.clone(),
            diagnostics: Vec::new(),
        }),
        body: AgentResourceBody::Text(String::new()),
    })
}

pub(super) fn agent_observe_image_resource(
    report: &AgentObservationReport,
    image_output: Option<&AgentImageOutput>,
) -> Result<Option<AgentResource>, ExitCode> {
    let (Some(image), Some(output)) = (report.images.first(), image_output) else {
        return Ok(None);
    };
    if image.uri != output.uri {
        return Ok(None);
    }
    report
        .image_resource(image, agent_binary_resource_body(&output.bytes))
        .map(Some)
        .map_err(|error| agent_json_error(&error))
}

pub(super) fn agent_observe_cached_image_resource(
    report: &AgentObservationReport,
    image_output: Option<&AgentImageOutput>,
    uri: &str,
) -> Result<Option<AgentResource>, ExitCode> {
    let Some(output) = image_output else {
        return Ok(None);
    };
    if output.uri != uri {
        return Ok(None);
    }
    let Some(image) = report.images.iter().find(|image| image.uri == uri) else {
        return Ok(None);
    };
    report
        .image_resource(image, agent_binary_resource_body(&output.bytes))
        .map(Some)
        .map_err(|error| agent_json_error(&error))
}

pub(super) fn agent_json_error(error: &serde_json::Error) -> ExitCode {
    eprintln!("error: failed to build agent resource JSON: {error}");
    ExitCode::FAILURE
}
