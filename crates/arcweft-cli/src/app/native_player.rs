use arcweft_bundle::ArcweftBundle;
use clap::Args;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Args, Clone, Debug)]
pub(in crate::app) struct NativePlayerOptions {
    bundle: PathBuf,
    #[arg(long, default_value_t = 64)]
    steps: usize,
    /// Print renderer counters as JSON on exit.
    #[arg(long)]
    render_stats: bool,
    /// Repaint the whole surface on each visual change for pixel comparison.
    #[arg(long)]
    full_frame_reference: bool,
    /// Replay a schema-1 input script on the Native renderer without opening a window.
    #[arg(long, requires = "frames")]
    replay: Option<PathBuf>,
    /// Directory for the replay's requested PNG frames.
    #[arg(long, requires = "replay")]
    frames: Option<PathBuf>,
    /// Skip detailed CPU recording while replaying the same input and paint.
    #[arg(long, requires = "replay")]
    replay_no_profile: bool,
}

pub(super) fn native_player_command(options: &NativePlayerOptions) -> Result<(), ExitCode> {
    let bytes = fs::read(&options.bundle).map_err(|error| {
        eprintln!(
            "error: could not read bundle {}: {error}",
            options.bundle.display()
        );
        ExitCode::FAILURE
    })?;
    let engine_resource_types = arcweft_resource_model::registry::ResourceTypeRegistry::empty();
    let bundle = ArcweftBundle::from_product_path_slice_with_resource_types(
        &options.bundle,
        &bytes,
        &engine_resource_types,
    )
    .map_err(|error| {
        eprintln!(
            "error: could not decode bundle {}: {error}",
            options.bundle.display()
        );
        ExitCode::FAILURE
    })?;
    if let (Some(replay), Some(frames)) = (&options.replay, &options.frames) {
        return replay_native(&bundle, replay, frames, options);
    }
    let player = arcweft_player_native::NativePlayerOptions::default()
        .with_render_stats(options.render_stats)
        .with_full_frame_reference(options.full_frame_reference);
    arcweft_player_native::run_bundle_windowed_with_options(bundle, options.steps, player).map_err(
        |error| {
            eprintln!("error: native player failed: {error}");
            ExitCode::FAILURE
        },
    )
}

fn replay_native(
    bundle: &ArcweftBundle,
    replay: &std::path::Path,
    frames: &std::path::Path,
    options: &NativePlayerOptions,
) -> Result<(), ExitCode> {
    let replay = fs::read(replay)
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(std::io::Error::other))
        .map_err(|error| {
            eprintln!("error: Native replay input failed: {error}");
            ExitCode::FAILURE
        })?;
    fs::create_dir_all(frames).map_err(|error| {
        eprintln!(
            "error: could not create replay frame directory {}: {error}",
            frames.display()
        );
        ExitCode::FAILURE
    })?;
    let report = arcweft_player_native::replay_capture::capture_native_replay(
        bundle,
        replay,
        arcweft_player_native::replay_capture::NativeReplayOptions {
            full_frame_reference: options.full_frame_reference,
            cpu_profile: !options.replay_no_profile,
        },
        |index, width, height, rgba| {
            let path = frames.join(format!("{index:04}.png"));
            let file = fs::File::options()
                .write(true)
                .create_new(true)
                .open(path)?;
            let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .map_err(std::io::Error::other)?
                .write_image_data(rgba)
                .map_err(std::io::Error::other)?;
            Ok(())
        },
    )
    .map_err(|error| {
        eprintln!("error: Native headless replay failed: {error}");
        ExitCode::FAILURE
    })?;
    super::shared::print_json(&report)
}
