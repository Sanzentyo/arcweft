#!/usr/bin/env -S cargo +nightly -Zscript
---
[package]
name = "capture-seq06-13e1-inset-shadow-native-frame"
version = "0.1.0"
edition = "2024"
rust-version = "1.96"
publish = false

[dependencies]
arcweft-player-web = { path = "../crates/arcweft-player-web" }
png = "0.18.1"
pollster = "0.4.0"
serde_json = "1"
wgpu = { version = "29.0.3", default-features = false, features = ["std", "wgsl", "dx12", "metal", "vulkan"] }

[patch.crates-io]
glyphon = { path = "../vendor/glyphon" }
---

/*
Captures the native seq06.13e.1 inset box-shadow compositor fixture.

This script writes only target/ evidence artifacts. It never promotes checked-in
goldens and must not be used to claim a pinned run unless the caller provides the
seq06.13e.1 pinned environment variables and keeps the command log.

cargo +nightly -Zscript tools/capture-seq06-13e1-inset-shadow-native-frame.rs --root . --out-dir target/seq06.13e.1-inset-box-shadow-golden
*/

use arcweft_player_web::parity::inset_shadow::{HEIGHT, WIDTH, prepare_inset_shadow_exact_frame};
use png::{BitDepth, ColorType, Encoder};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const REQUIRED_ENV: &str = "ARW_SEQ06_13E1_INSET_SHADOW_GOLDEN_REQUIRED";
const PINNED_ENV: &str = "ARW_SEQ06_13E1_INSET_SHADOW_GOLDEN_PINNED";
const NATIVE_BACKEND_ENV: &str = "ARW_SEQ06_13E1_INSET_SHADOW_NATIVE_BACKEND";
const NATIVE_BACKEND: &str = "wgpu_offscreen_compositor";

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = Args::parse(env::args().skip(1))?;
    if args.help {
        print_help();
        return Ok(());
    }

    let root = args
        .root
        .canonicalize()
        .map_err(|error| format!("canonicalize {}: {error}", args.root.display()))?;
    let out_dir = if args.out_dir.is_absolute() {
        args.out_dir
    } else {
        root.join(args.out_dir)
    };
    let target_dir = out_dir.join("native");
    fs::create_dir_all(&target_dir)
        .map_err(|error| format!("create {}: {error}", target_dir.display()))?;

    let candidate = target_dir.join("seq06_13e1_inset_box_shadow.candidate.png");
    let observe = target_dir.join("seq06_13e1_inset_box_shadow.observe.json");

    let bundle_path = args
        .bundle
        .map_or_else(|| out_dir.join("fixture.awfb"), |path| root.join(path));
    let bytes = fs::read(&bundle_path)
        .map_err(|error| format!("read {}: {error}", bundle_path.display()))?;
    let frame = prepare_inset_shadow_exact_frame(&bytes).map_err(|error| error.to_string())?;
    let capture = pollster::block_on(frame.capture(args.target_format.wgpu()))
        .map_err(|error| error.to_string())?;
    write_png(&candidate, WIDTH, HEIGHT, capture.rgba())?;
    let mut record = capture.observation(unix_seconds());
    record["candidate_png"] = serde_json::json!(display_path(&candidate));
    record["environment"] = environment(&root);
    let json = serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?;
    fs::write(&observe, json).map_err(|error| format!("write {}: {error}", observe.display()))?;
    println!(
        "wrote seq06.13e.1 native candidate {} and observe {}",
        candidate.display(),
        observe.display()
    );
    Ok(())
}

fn print_help() {
    println!(
        "capture-seq06-13e1-inset-shadow-native-frame\n\n\
         Usage:\n  cargo +nightly -Zscript tools/capture-seq06-13e1-inset-shadow-native-frame.rs --root . [--out-dir DIR] [--bundle FILE] [--target-format rgba8unorm|rgba8unorm-srgb]\n\n\
         Options:\n  --root <repo-root>\n  --out-dir <dir>        Default: target/seq06.13e.1-inset-box-shadow-golden\n  --bundle <file>        Default: fixture.awfb in the output directory\n  --target-format <fmt> Default: rgba8unorm\n  -h, --help            Print this help."
    );
}

#[derive(Clone, Debug)]
struct Args {
    root: PathBuf,
    out_dir: PathBuf,
    bundle: Option<PathBuf>,
    target_format: CaptureTargetFormat,
    help: bool,
}

impl Args {
    fn parse(values: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut root = None;
        let mut out_dir = PathBuf::from("target/seq06.13e.1-inset-box-shadow-golden");
        let mut bundle = None;
        let mut target_format = CaptureTargetFormat::Rgba8Unorm;
        let mut help = false;
        let mut values = values.peekable();

        while let Some(arg) = values.next() {
            match arg.as_str() {
                "--root" => root = Some(PathBuf::from(next_arg(&mut values, "--root")?)),
                "--out-dir" => out_dir = PathBuf::from(next_arg(&mut values, "--out-dir")?),
                "--bundle" => bundle = Some(PathBuf::from(next_arg(&mut values, "--bundle")?)),
                "--target-format" => {
                    target_format =
                        CaptureTargetFormat::parse(&next_arg(&mut values, "--target-format")?)?;
                }
                "--help" | "-h" => help = true,
                unknown => return Err(format!("unknown argument `{unknown}`")),
            }
        }

        Ok(Self {
            root: if help {
                root.unwrap_or_else(|| PathBuf::from("."))
            } else {
                root.ok_or_else(|| String::from("missing --root"))?
            },
            out_dir,
            bundle,
            target_format,
            help,
        })
    }
}

fn next_arg(
    values: &mut std::iter::Peekable<impl Iterator<Item = String>>,
    name: &str,
) -> Result<String, String> {
    values
        .next()
        .ok_or_else(|| format!("{name} requires a value"))
}

#[derive(Clone, Copy, Debug)]
enum CaptureTargetFormat {
    Rgba8Unorm,
    Rgba8UnormSrgb,
}

impl CaptureTargetFormat {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "rgba8unorm" => Ok(Self::Rgba8Unorm),
            "rgba8unorm-srgb" | "rgba8unorm_srgb" => Ok(Self::Rgba8UnormSrgb),
            _ => Err(format!("unsupported target format `{value}`")),
        }
    }

    const fn wgpu(self) -> wgpu::TextureFormat {
        match self {
            Self::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
            Self::Rgba8UnormSrgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        }
    }
}

fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, width, height);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|error| format!("write PNG header: {error}"))?;
    writer
        .write_image_data(rgba)
        .map_err(|error| format!("write PNG data: {error}"))?;
    writer
        .finish()
        .map_err(|error| format!("finish PNG: {error}"))?;
    fs::write(path, bytes).map_err(|error| format!("write {}: {error}", path.display()))
}

fn environment(root: &Path) -> serde_json::Value {
    let git = |args: &[&str]| command_stdout(Command::new("git").arg("-C").arg(root).args(args));
    serde_json::json!({
        "required": env_enabled(REQUIRED_ENV),
        "pinned": env_enabled(PINNED_ENV),
        "native_backend_env": env::var(NATIVE_BACKEND_ENV).ok(),
        "native_backend_expected": NATIVE_BACKEND,
        "arcweft_commit": git(&["rev-parse", "HEAD"]),
        "arcweft_dirty": git(&["status", "--short"]).map(|status| !status.is_empty()),
    })
}

fn env_enabled(name: &str) -> bool {
    env::var(name).as_deref() == Ok("1")
}

fn command_stdout(command: &mut Command) -> Option<String> {
    let output = command.stderr(Stdio::null()).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn display_path(path: &Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}
