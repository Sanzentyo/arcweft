use arcweft_bundle::{ArcweftBundle, BundleCodecError, BundleFormat};
use arcweft_player_native::{NativePatchEndpoint, run_bundle_headless, run_bundle_windowed};
use arcweft_player_native::{NativePatchEndpointError, NativePlayerError};
#[cfg(feature = "dev-capture")]
use arcweft_player_native::{
    NativePlayerCaptureMetadata, NativePlayerCaptureRequest, NativePlayerFrameCapture,
    capture_bundle_frame,
};
use arcweft_runtime_driver::session::BundleSessionOptions;
use clap::Parser;
#[cfg(feature = "dev-capture")]
use clap::ValueEnum;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(name = "arcweft-player-native")]
struct Args {
    /// Run without opening a native window.
    #[arg(long)]
    headless: bool,
    /// Emit JSON in headless mode.
    #[arg(long, requires = "headless")]
    json: bool,
    /// Maximum runtime steps.
    #[arg(long, default_value_t = 64)]
    steps: usize,
    /// Capture the first resolved frame through native offscreen readback.
    #[cfg(feature = "dev-capture")]
    #[arg(long, value_enum, requires_all = ["capture_out", "headless"])]
    capture: Option<NativeCaptureFormat>,
    /// Capture output path for --capture.
    #[cfg(feature = "dev-capture")]
    #[arg(long, requires = "capture")]
    capture_out: Option<PathBuf>,
    /// Native capture width in pixels.
    #[cfg(feature = "dev-capture")]
    #[arg(long, requires = "capture", default_value_t = 960)]
    capture_width: u32,
    /// Native capture height in pixels.
    #[cfg(feature = "dev-capture")]
    #[arg(long, requires = "capture", default_value_t = 540)]
    capture_height: u32,
    /// Apply an `arcw run --watch` patch transport sidecar before running.
    #[arg(long)]
    patch_transport: Option<PathBuf>,
    /// Arcweft product bundle file.
    path: PathBuf,
}

#[cfg(feature = "dev-capture")]
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum NativeCaptureFormat {
    Png,
    RawRgba,
}

fn main() -> ExitCode {
    let args = Args::parse();
    match run(&args, io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum CommandError {
    #[error(transparent)]
    Bundle(#[from] BundleCodecError),
    #[error(transparent)]
    Patch(Box<NativePatchEndpointError>),
    #[error(transparent)]
    Player(#[from] NativePlayerError),
    #[error("failed to read bundle {path}: {source}")]
    ReadBundle { path: PathBuf, source: io::Error },
    #[error("failed to write headless report: {0}")]
    Report(#[from] io::Error),
    #[error("failed to write JSON report: {0}")]
    Json(#[from] serde_json::Error),
    #[cfg(feature = "dev-capture")]
    #[error(transparent)]
    Capture(#[from] arcweft_player_native::NativePlayerCaptureError),
    #[cfg(feature = "dev-capture")]
    #[error("failed to encode PNG capture: {0}")]
    Png(#[from] png::EncodingError),
    #[cfg(feature = "dev-capture")]
    #[error("failed to write capture {path}: {source}")]
    WriteCapture { path: PathBuf, source: io::Error },
}

impl From<NativePatchEndpointError> for CommandError {
    fn from(error: NativePatchEndpointError) -> Self {
        Self::Patch(Box::new(error))
    }
}

fn run(args: &Args, mut out: impl Write) -> Result<(), CommandError> {
    BundleFormat::require_product_path(&args.path)?;
    let bytes = fs::read(&args.path).map_err(|source| CommandError::ReadBundle {
        path: args.path.clone(),
        source,
    })?;
    let options = BundleSessionOptions::for_player();
    let mut endpoint;
    let product = if let Some(transport) = &args.patch_transport {
        endpoint = NativePatchEndpoint::from_awfb_bytes(bytes, options.clone())?;
        endpoint.apply_patch_transport_path(transport)?;
        endpoint.active_awfb_bytes()
    } else {
        &bytes
    };
    let bundle = ArcweftBundle::from_awfb_slice_with_resource_types(
        product,
        &options.engine_resource_types,
    )?;
    if !args.headless {
        run_bundle_windowed(bundle, args.steps)?;
        return Ok(());
    }
    let report = run_bundle_headless(&bundle, args.steps)?;
    #[cfg(feature = "dev-capture")]
    let report = attach_native_capture(args, &bundle, report)?;
    if args.json {
        serde_json::to_writer_pretty(&mut out, &report)?;
        writeln!(out)?;
    } else {
        for frame in &report.frames {
            writeln!(out, "{} {}", frame.line.public_label(), frame.text)?;
        }
    }
    out.flush()?;
    Ok(())
}

#[cfg(feature = "dev-capture")]
fn attach_native_capture(
    args: &Args,
    bundle: &ArcweftBundle,
    mut report: arcweft_player_native::HeadlessPlayerReport,
) -> Result<arcweft_player_native::HeadlessPlayerReport, CommandError> {
    if let Some((format, capture_out)) = args.capture.zip(args.capture_out.as_ref()) {
        let capture = capture_bundle_frame(
            bundle,
            NativePlayerCaptureRequest::new(args.capture_width, args.capture_height, args.steps),
        )?;
        let bytes = match format {
            NativeCaptureFormat::Png => encode_png(&capture)?,
            NativeCaptureFormat::RawRgba => capture.rgba,
        };
        fs::write(capture_out, bytes).map_err(|source| CommandError::WriteCapture {
            path: capture_out.clone(),
            source,
        })?;
        report.native_capture = Some(NativePlayerCaptureMetadata {
            renderer: "shared_offscreen_wgpu".to_owned(),
            format: format.resource_name().to_owned(),
            width: capture.width,
            height: capture.height,
            pixel_format: "rgba8_unorm_srgb".to_owned(),
            row_stride_bytes: capture.width.saturating_mul(4),
            content_bbox: capture.content_bbox,
            content_pixels: capture.content_pixels,
            written: capture_out.display().to_string(),
        });
    }
    Ok(report)
}

#[cfg(feature = "dev-capture")]
fn encode_png(capture: &NativePlayerFrameCapture) -> Result<Vec<u8>, png::EncodingError> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, capture.width, capture.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&capture.rgba)?;
        writer.finish()?;
    }
    Ok(bytes)
}

#[cfg(feature = "dev-capture")]
impl NativeCaptureFormat {
    const fn resource_name(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::RawRgba => "raw-rgba",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_bundle::resource_codec::SourceMapSection;
    use arcweft_bundle::{BundleManifest, BundleRuntimeBinding, container::ContainerError};
    use arcweft_core::entry::{FlowContractHash, RuntimeFlowExecutable, RuntimeFlowSchema};
    use arcweft_core::plan::{
        FlowRuntimeId, RuntimeFlowOpSeed, RuntimeFlowSeed, RuntimePlanBuilder,
    };
    use arcweft_runtime_plan::awbc_lower::AwbcLowerer;
    use arcweft_source::{SourceDocument, SourceDocumentId, SourceName};
    use arcweft_text_model::DialogueContentCatalog;
    use clap::error::ErrorKind;
    use std::path::Path;

    fn fixture_runtime_artifact_fingerprint() -> arcweft_core::effect::RuntimeArtifactFingerprint {
        arcweft_core::effect::RuntimeArtifactFingerprint::try_from_bytes([0x6a; 32])
            .expect("fixture runtime artifact fingerprint is non-zero")
    }

    fn headless(path: &Path) -> Result<Vec<u8>, CommandError> {
        let args = Args::try_parse_from([
            Path::new("arcweft-player-native"),
            Path::new("--headless"),
            Path::new("--json"),
            path,
        ])
        .unwrap();
        let mut output = Vec::new();
        run(&args, &mut output)?;
        Ok(output)
    }

    #[test]
    fn source_input_is_rejected_before_reading_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("game.arcw");
        assert!(matches!(headless(&source),
            Err(CommandError::Bundle(BundleCodecError::ExpectedProductAwfbPath { path })) if path == source
        ));
        let product = dir.path().join("game.awfb");
        assert!(matches!(headless(&product),
            Err(CommandError::ReadBundle { path, source }) if path == product && source.kind() == io::ErrorKind::NotFound
        ));
    }

    #[test]
    fn json_output_requires_headless_mode() {
        let error = Args::try_parse_from(["player", "--json", "game.awfb"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
    }

    #[cfg(not(feature = "dev-capture"))]
    #[test]
    fn capture_option_requires_dev_capture_feature() {
        let error = Args::try_parse_from(["player", "--headless", "--capture", "png", "game.awfb"])
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnknownArgument);
    }

    #[test]
    fn awfb_input_runs_the_embedded_program_and_rejects_inspection_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.awfb");
        let bundle = minimal_bundle();
        fs::write(&path, bundle.to_format_bytes(BundleFormat::Awfb).unwrap()).unwrap();
        let report: serde_json::Value = serde_json::from_slice(&headless(&path).unwrap()).unwrap();
        assert_eq!(report["runtime"]["executor"], "awbc_product");
        assert_eq!(
            report["runtime"]["bytecode_instructions"],
            bundle.product_awbc().program().instructions.len()
        );
        assert_eq!(report["diagnostics"], serde_json::json!([]));

        fs::write(&path, bundle.to_json_bytes().unwrap()).unwrap();
        assert!(matches!(
            headless(&path),
            Err(CommandError::Bundle(BundleCodecError::Container(
                ContainerError::BadMagic
            )))
        ));
    }

    #[cfg(feature = "dev-capture")]
    #[test]
    fn capture_requires_a_headless_format_and_destination_together() {
        let parse = |options: &[&str]| {
            Args::try_parse_from(
                ["player", "game.awfb"]
                    .into_iter()
                    .chain(options.iter().copied()),
            )
        };
        for options in [
            &["--headless", "--capture", "png"][..],
            &["--headless", "--capture-out", "frame.png"],
            &["--capture", "png", "--capture-out", "frame.png"],
            &["--headless", "--capture-width", "512"],
            &["--headless", "--capture-height", "512"],
        ] {
            assert_eq!(
                parse(options).unwrap_err().kind(),
                ErrorKind::MissingRequiredArgument,
                "{options:?}"
            );
        }
        let args = parse(&[
            "--headless",
            "--capture",
            "png",
            "--capture-out",
            "frame.png",
        ])
        .unwrap();
        assert_eq!(args.capture, Some(NativeCaptureFormat::Png));
        assert_eq!(args.capture_out.as_deref(), Some(Path::new("frame.png")));
    }

    fn minimal_bundle() -> ArcweftBundle {
        let flow = FlowRuntimeId::from_runtime_target_value("flow.main").expect("flow runtime id");
        let mut builder = RuntimePlanBuilder::new();
        builder
            .admit_type_batch(
                [arcweft_core::plan::RuntimePlanTypeSeed::new(
                    arcweft_core::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
                    arcweft_core::plan::RuntimePlanTypeProjection::String,
                )],
                [],
            )
            .expect("Flow result type admits");
        builder
            .push_flow_seed(RuntimeFlowSeed::new(
                flow.clone(),
                arcweft_core::plan::RuntimeFunctionSiteDeclarationSeed::flow(
                    arcweft_core::plan::RuntimeFunctionDefinitionIdentity::from_accepted_identity(
                        [61; 32],
                    ),
                    None,
                    Box::new([]),
                    arcweft_core::pattern::RuntimeCheckedType::String.semantic_identity_digest(),
                    arcweft_core::plan::RuntimeEffectSet::empty(),
                ),
                arcweft_core::plan::RuntimeExecutableBodySeed {
                    effects: arcweft_core::plan::RuntimeEffectSet::empty(),
                    ops: (vec![RuntimeFlowOpSeed::Return("done".to_owned())]).into_boxed_slice(),
                },
            ))
            .expect("flow admits");
        builder
            .push_flow_schema(RuntimeFlowSchema {
                flow: flow.clone(),
                parameters: Vec::new(),
            })
            .expect("flow schema admits");
        builder
            .push_flow_executable(RuntimeFlowExecutable {
                flow: flow.clone(),
                contract: FlowContractHash::from_bytes([0x76; 32]),
                controller: None,
            })
            .expect("flow executable admits");
        builder
            .push_entry(arcweft_core::plan::RuntimeEntrySpec {
                id: arcweft_core::plan::EntryRuntimeId::from_source_entity_body("entry.main")
                    .expect("test entry ID is valid"),
                kind: arcweft_core::plan::RuntimeEntryKind::Cli,
                binding: arcweft_core::entry::EntryBindingIdentity::from_bytes([1; 32]),
                target: arcweft_core::plan::RuntimeEntryTarget::Flow(flow),
                roles: arcweft_core::entry::RuntimeEntryRoles::None,
            })
            .expect("entry admits");
        let plan = builder.finish().expect("runtime plan is valid");
        let dialogue_content = DialogueContentCatalog::new();
        let product_awbc = AwbcLowerer::new(&plan, &dialogue_content, "bundle-mode-runs.arcw")
            .lower()
            .expect("product AWBC lowers")
            .program;
        ArcweftBundle::try_new(
            BundleManifest {
                profile_id: None,
                profile_kind: None,
                entry: Some("entry.main".to_owned()),
                adapter: None,
                locale: arcweft_manifest_model::ProjectLocaleSpec::default(),
                adapter_manifest_ids: Vec::new(),
                required_host_calls: Vec::new(),
                runtime: BundleRuntimeBinding {
                    artifact_fingerprint: fixture_runtime_artifact_fingerprint(),
                    entry_flow: Some("flow.main".to_owned()),
                },
            },
            source_map("bundle-mode-runs.arcw", "flow main { return \"done\" }"),
            product_awbc,
            dialogue_content,
        )
        .expect("standard dialogue source joins source map")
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
}
