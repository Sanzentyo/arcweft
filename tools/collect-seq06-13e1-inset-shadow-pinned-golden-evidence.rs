#!/usr/bin/env -S cargo +nightly -Zscript
---
[package]
name = "collect-seq06-13e1-inset-shadow-pinned-golden-evidence"
version = "0.1.0"
edition = "2024"
rust-version = "1.96"
publish = false

[dependencies]
png = "0.18.1"
serde_json = "1.0.150"
sha2 = "0.10.9"
---

/*
Collects seq06.13e.1 pinned inset box-shadow exact PNG evidence.

The script writes evidence under --out-dir and never copies candidates into
checked-in baseline paths. Baseline promotion remains a documented review action.

Default mode is a dry preflight. Use --run only in the pinned visual-golden job.
The Web --run path builds the wasm player, runs the repo-owned browser/WebGPU
exact readback capture, and then runs the generic Web smoke as a separate sanity
check. The visual source for the exact packet is never a DOM/CSS screenshot.
*/

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const FIXTURE_SOURCE: &str = "docs/fixtures/native-style/seq06.13e-inset-box-shadow-card.arcw";
const REQUIRED_ENV: &str = "ARW_SEQ06_13E1_INSET_SHADOW_GOLDEN_REQUIRED";
const PINNED_ENV: &str = "ARW_SEQ06_13E1_INSET_SHADOW_GOLDEN_PINNED";
const NATIVE_BACKEND_ENV: &str = "ARW_SEQ06_13E1_INSET_SHADOW_NATIVE_BACKEND";
const WEBGPU_ENV: &str = "ARW_SEQ06_13E1_INSET_SHADOW_WEBGPU";
const NATIVE_BACKEND: &str = "wgpu_offscreen_compositor";
const METRICS: &str = "psnr,ssim,mse,mae,maxae";
const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;
const MAX_MSE: f64 = 0.002;
const MAX_MAE: f64 = 0.003;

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
    fs::create_dir_all(&out_dir)
        .map_err(|error| format!("create {}: {error}", out_dir.display()))?;

    let mut classifications = Vec::new();
    for &target in args.mode.targets() {
        let classification = classify_environment(&root, target);
        write_environment(&root, &out_dir, &classification)?;
        classifications.push(classification);
    }
    write_review_decision(&out_dir, &classifications, args.run)?;

    if !args.run {
        println!(
            "wrote dry-run seq06.13e.1 evidence preflight to {}",
            out_dir.display()
        );
        return Ok(());
    }

    for classification in &classifications {
        if classification.is_blocking() {
            return Err(format!(
                "{} blocked pinned evidence collection: {}",
                classification.target.as_str(),
                classification.message
            ));
        }
    }

    build_fixture(&root, &out_dir)?;
    let mut captured = Vec::new();
    let mut failures = Vec::new();
    for &target in args.mode.targets() {
        match run_smoke_and_capture_commands(&root, &out_dir, target) {
            Ok(()) => captured.push(target),
            Err(error) => failures.push(error),
        }
    }
    if captured.len() == 2
        && let Err(error) = compare_same_run(&out_dir)
    {
        failures.push(error);
    }
    for target in captured {
        if let Err(error) = validate_existing_artifact_packet(&root, &out_dir, target) {
            failures.push(error);
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

fn print_help() {
    println!(
        "collect-seq06-13e1-inset-shadow-pinned-golden-evidence\n\n\
         Usage:\n  cargo +nightly -Zscript tools/collect-seq06-13e1-inset-shadow-pinned-golden-evidence.rs --root . [--out-dir DIR] [--mode native|web|both] [--run]\n\n\
         Options:\n  --root <repo-root>\n  --out-dir <dir>\n  --mode <native|web|both>\n  --run                 Execute pinned commands; default only writes dry-run fingerprints.\n  -h, --help            Print this help."
    );
}

#[derive(Debug)]
struct Args {
    root: PathBuf,
    out_dir: PathBuf,
    mode: Mode,
    run: bool,
    help: bool,
}

impl Args {
    fn parse(values: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut root = None;
        let mut out_dir = PathBuf::from("target/seq06.13e.1-inset-box-shadow-golden");
        let mut mode = Mode::Both;
        let mut run = false;
        let mut help = false;
        let mut values = values.peekable();

        while let Some(arg) = values.next() {
            match arg.as_str() {
                "--root" => root = Some(PathBuf::from(next_arg(&mut values, "--root")?)),
                "--out-dir" => out_dir = PathBuf::from(next_arg(&mut values, "--out-dir")?),
                "--mode" => mode = Mode::parse(&next_arg(&mut values, "--mode")?)?,
                "--run" => run = true,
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
            mode,
            run,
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
enum Mode {
    Native,
    Web,
    Both,
}

impl Mode {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "native" => Ok(Self::Native),
            "web" => Ok(Self::Web),
            "both" => Ok(Self::Both),
            _ => Err(format!(
                "unknown mode `{value}`; expected native, web, or both"
            )),
        }
    }

    const fn targets(self) -> &'static [Target] {
        match self {
            Self::Native => &[Target::Native],
            Self::Web => &[Target::Web],
            Self::Both => &[Target::Native, Target::Web],
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Target {
    Native,
    Web,
}

impl Target {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Web => "web",
        }
    }

    const fn schema(self) -> &'static str {
        match self {
            Self::Native => "arcweft.seq06.13e1.inset_box_shadow.native_environment.v1",
            Self::Web => "arcweft.seq06.13e1.inset_box_shadow.web_environment.v1",
        }
    }

    fn dir(self, out_dir: &Path) -> PathBuf {
        out_dir.join(self.as_str())
    }
}

#[derive(Clone, Debug)]
struct Classification {
    target: Target,
    status: &'static str,
    code: &'static str,
    message: String,
}

impl Classification {
    fn is_blocking(&self) -> bool {
        matches!(
            self.status,
            "environment_not_pinned"
                | "environment_blocker"
                | "baseline_missing"
                | "hard_visual_regression"
        )
    }
}

fn classify_environment(root: &Path, target: Target) -> Classification {
    if env_enabled(REQUIRED_ENV) && !env_enabled(PINNED_ENV) {
        return Classification {
            target,
            status: "environment_not_pinned",
            code: "missing_required_pin",
            message: format!("{PINNED_ENV}=1 is required when {REQUIRED_ENV} is set"),
        };
    }
    if !command_available("imq") {
        return Classification {
            target,
            status: if env_enabled(REQUIRED_ENV) {
                "environment_blocker"
            } else {
                "expected_skip"
            },
            code: "missing_imq",
            message: String::from("imq is required for exact PNG metrics"),
        };
    }
    match target {
        Target::Native => classify_native_environment(),
        Target::Web => classify_web_environment(root),
    }
}

fn classify_native_environment() -> Classification {
    if !cfg!(windows) {
        return Classification {
            target: Target::Native,
            status: if env_enabled(REQUIRED_ENV) {
                "environment_blocker"
            } else {
                "expected_skip"
            },
            code: "unsupported_os",
            message: String::from(
                "native exact inset box-shadow golden requires the pinned Windows native GPU job",
            ),
        };
    }
    if env::var(NATIVE_BACKEND_ENV).ok().as_deref() != Some(NATIVE_BACKEND) {
        return Classification {
            target: Target::Native,
            status: if env_enabled(REQUIRED_ENV) {
                "environment_blocker"
            } else {
                "expected_skip"
            },
            code: "unsupported_backend",
            message: format!("{NATIVE_BACKEND_ENV} must be {NATIVE_BACKEND}"),
        };
    }
    if !pinned_font_available() {
        return Classification {
            target: Target::Native,
            status: if env_enabled(REQUIRED_ENV) {
                "environment_blocker"
            } else {
                "expected_skip"
            },
            code: "missing_pinned_font_probe",
            message: String::from(
                "MS Mincho font probe is required to preserve the existing native exact visual policy",
            ),
        };
    }
    Classification {
        target: Target::Native,
        status: "preflight_passed",
        code: "ready",
        message: String::from(
            "native pinned preflight passed; artifact packet still must be validated",
        ),
    }
}

fn classify_web_environment(root: &Path) -> Classification {
    if !env_enabled(WEBGPU_ENV) {
        return Classification {
            target: Target::Web,
            status: if env_enabled(REQUIRED_ENV) {
                "environment_blocker"
            } else {
                "expected_skip"
            },
            code: "webgpu_pin_missing",
            message: format!("{WEBGPU_ENV}=1 is required for pinned WebGPU exact evidence"),
        };
    }
    for command in ["node", "npm", "wasm-bindgen"] {
        if !command_available(command) {
            return Classification {
                target: Target::Web,
                status: if env_enabled(REQUIRED_ENV) {
                    "environment_blocker"
                } else {
                    "expected_skip"
                },
                code: "missing_web_runtime_tool",
                message: format!("required Web runtime command `{command}` is unavailable"),
            };
        }
    }
    if npm_playwright_version(root).is_none() {
        return Classification {
            target: Target::Web,
            status: if env_enabled(REQUIRED_ENV) {
                "environment_blocker"
            } else {
                "expected_skip"
            },
            code: "missing_browser_runtime",
            message: String::from(
                "Playwright browser runtime is unavailable; run npm --prefix web install and install the pinned browser channel",
            ),
        };
    }
    Classification {
        target: Target::Web,
        status: "preflight_passed",
        code: "ready",
        message: String::from(
            "web pinned preflight passed; exact WebGPU readback packet still must be validated",
        ),
    }
}

fn write_environment(
    root: &Path,
    out_dir: &Path,
    classification: &Classification,
) -> Result<(), String> {
    let target = classification.target;
    let dir = target.dir(out_dir);
    fs::create_dir_all(&dir).map_err(|error| format!("create {}: {error}", dir.display()))?;
    let environment = match target {
        Target::Native => native_environment(root, classification),
        Target::Web => web_environment(root, classification),
    };
    fs::write(
        dir.join("seq06_13e1_inset_box_shadow.environment.json"),
        serde_json::to_string_pretty(&environment).map_err(|error| error.to_string())? + "\n",
    )
    .map_err(|error| format!("write {} environment: {error}", target.as_str()))
}

fn native_environment(root: &Path, classification: &Classification) -> Value {
    json!({
        "schema": Target::Native.schema(),
        "generated_unix_seconds": unix_seconds(),
        "target": "native",
        "status": classification.status,
        "classification_code": classification.code,
        "message": classification.message.as_str(),
        "environment": {
            "required": env_enabled(REQUIRED_ENV),
            "pinned": env_enabled(PINNED_ENV),
            "os": {"family": env::consts::OS, "arch": env::consts::ARCH, "version_family": os_version()},
            "arcweft": {"commit": git_head(root), "dirty": git_dirty(root)},
            "imq": {"available": command_available("imq"), "version": command_stdout(tool_command("imq").arg("--version")), "metrics": METRICS},
            "renderer": {"backend_path": "wgpu_offscreen_compositor", "backend_env": env::var(NATIVE_BACKEND_ENV).ok()},
            "font": {"requested_family": "MS Mincho", "windows_font_file_exists": pinned_font_available()},
            "viewport": {"width": 320, "height": 180, "device_pixel_ratio": 1.0}
        },
        "artifacts": artifact_packet_json(Target::Native),
    })
}

fn web_environment(root: &Path, classification: &Classification) -> Value {
    json!({
        "schema": Target::Web.schema(),
        "generated_unix_seconds": unix_seconds(),
        "target": "web",
        "status": classification.status,
        "classification_code": classification.code,
        "message": classification.message.as_str(),
        "environment": {
            "required": env_enabled(REQUIRED_ENV),
            "pinned": env_enabled(PINNED_ENV),
            "os": {"family": env::consts::OS, "arch": env::consts::ARCH, "version_family": os_version()},
            "arcweft": {"commit": git_head(root), "dirty": git_dirty(root)},
            "runtime": {
                "name": "Playwright browser test harness",
                "node_version": command_stdout(tool_command("node").arg("--version")),
                "npm_version": command_stdout(tool_command("npm").arg("--version")),
                "playwright_version": npm_playwright_version(root),
                "wasm_bindgen_version": command_stdout(tool_command("wasm-bindgen").arg("--version")),
            },
            "browser": {"name": null, "version": null, "channel": env::var("ARW_PLAYWRIGHT_CHANNEL").ok().unwrap_or_else(|| "chrome".to_owned())},
            "webgpu": {"required_env": env::var(WEBGPU_ENV).ok(), "adapter_label": null, "backend": null, "driver": null},
            "canvas": {"width": 320, "height": 180, "device_pixel_ratio": 1.0},
            "feature_flags": ["WebGPU enabled", "deterministic Arcweft WGPU texture copy/readback enabled"],
            "imq": {"available": command_available("imq"), "version": command_stdout(tool_command("imq").arg("--version")), "metrics": METRICS}
        },
        "artifacts": artifact_packet_json(Target::Web),
    })
}

fn artifact_packet_json(target: Target) -> Value {
    let prefix = target.as_str();
    json!({
        "candidate_png": format!("target/seq06.13e.1-inset-box-shadow-golden/{prefix}/seq06_13e1_inset_box_shadow.candidate.png"),
        "reference_png": format!("fixtures/visual-smoke-goldens/seq06.13e.1-inset-box-shadow/{prefix}/seq06_13e1_inset_box_shadow.png"),
        "observation_json": format!("target/seq06.13e.1-inset-box-shadow-golden/{prefix}/seq06_13e1_inset_box_shadow.observe.json"),
        "environment_json": format!("target/seq06.13e.1-inset-box-shadow-golden/{prefix}/seq06_13e1_inset_box_shadow.environment.json"),
        "imq_json": format!("target/seq06.13e.1-inset-box-shadow-golden/{prefix}/seq06_13e1_inset_box_shadow.imq.json"),
        "command_logs": format!("target/seq06.13e.1-inset-box-shadow-golden/{prefix}/command-logs/")
    })
}

fn write_review_decision(
    out_dir: &Path,
    classifications: &[Classification],
    run_requested: bool,
) -> Result<(), String> {
    let review_dir = out_dir.join("review");
    fs::create_dir_all(&review_dir)
        .map_err(|error| format!("create {}: {error}", review_dir.display()))?;
    let status = if classifications.iter().any(Classification::is_blocking) {
        "no_promotion"
    } else if run_requested {
        "awaiting_artifact_packet_validation"
    } else {
        "dry_run_preflight"
    };
    let decision = json!({
        "schema": "arcweft.seq06.13e1.inset_box_shadow.promotion_decision.v1",
        "status": status,
        "run_requested": run_requested,
        "promoted": false,
        "classifications": classifications.iter().map(|classification| json!({
            "target": classification.target.as_str(),
            "status": classification.status,
            "code": classification.code,
            "message": classification.message.as_str(),
        })).collect::<Vec<_>>()
    });
    fs::write(
        review_dir.join("seq06_13e1_promotion_decision.json"),
        serde_json::to_string_pretty(&decision).map_err(|error| error.to_string())? + "\n",
    )
    .map_err(|error| format!("write review decision: {error}"))
}

fn build_fixture(root: &Path, out_dir: &Path) -> Result<(), String> {
    let source = root.join(FIXTURE_SOURCE);
    let bundle = out_dir.join("fixture.awfb");
    let output = cargo_command()
        .current_dir(root)
        .args(["run", "--locked", "-p", "arcweft-cli", "--", "bundle"])
        // Match the native capture recipe's source spelling in the AWFB.
        .arg(FIXTURE_SOURCE)
        .arg("--output")
        .arg(&bundle)
        .output()
        .map_err(|error| format!("compile exact fixture AWFB: {error}"))?;
    write_command_log(
        &out_dir.join("fixture-build.log"),
        "cargo run --locked -p arcweft-cli -- bundle FIXTURE --output fixture.awfb",
        &output,
    )?;
    if !output.status.success() {
        return Err("compiling the shared exact fixture failed; see fixture-build.log".to_owned());
    }
    let receipt = json!({
        "schema": "arcweft.seq06.13e1.inset_box_shadow.bundle.v1",
        "commit": git_head(root),
        "source_sha256": sha256_file(&source).map_err(|error| error.to_string())?,
        "bundle_sha256": sha256_file(&bundle).map_err(|error| error.to_string())?,
    });
    fs::write(
        out_dir.join("fixture.json"),
        serde_json::to_vec_pretty(&receipt).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("write exact fixture receipt: {error}"))
}

fn compare_same_run(out_dir: &Path) -> Result<(), String> {
    const PNG: &str = "seq06_13e1_inset_box_shadow.candidate.png";
    const OBSERVE: &str = "seq06_13e1_inset_box_shadow.observe.json";
    let native = Target::Native.dir(out_dir);
    let web = Target::Web.dir(out_dir);
    let native_observe = read_json(&native.join(OBSERVE))?;
    let web_observe = read_json(&web.join(OBSERVE))?;
    let native_id = capture_artifact(Target::Native, &native_observe)?;
    let web_id = capture_artifact(Target::Web, &web_observe)?;
    if native_id != web_id || native_observe["stats"] != web_observe["stats"] {
        return Err(
            "native and Web captures differ in fixture identity or prepared scene".to_owned(),
        );
    }
    let measured = compare_pngs(
        &native.join(PNG),
        &web.join(PNG),
        &out_dir.join("native-web.imq.json"),
    )?;
    let MetricSummary { mse, mae } = measured;
    if !measured.passes() {
        return Err(format!(
            "same-run native/Web PNG difference exceeds limits: mse={mse}, mae={mae}"
        ));
    }
    println!("same-run native/Web PNG comparison passed: mse={mse}, mae={mae}");
    Ok(())
}

fn run_smoke_and_capture_commands(
    root: &Path,
    out_dir: &Path,
    target: Target,
) -> Result<(), String> {
    let log_dir = target.dir(out_dir).join("command-logs");
    fs::create_dir_all(&log_dir)
        .map_err(|error| format!("create {}: {error}", log_dir.display()))?;
    match target {
        Target::Native => run_native_commands(root, out_dir, &log_dir),
        Target::Web => run_web_commands(root, out_dir, &log_dir),
    }
}

fn run_native_commands(root: &Path, out_dir: &Path, log_dir: &Path) -> Result<(), String> {
    let capture_output = cargo_command()
        .current_dir(root)
        .args([
            "+nightly",
            "-Zscript",
            "tools/capture-seq06-13e1-inset-shadow-native-frame.rs",
            "--root",
        ])
        .arg(root)
        .arg("--out-dir")
        .arg(out_dir)
        .env(NATIVE_BACKEND_ENV, NATIVE_BACKEND)
        .output()
        .map_err(|error| format!("run native exact PNG capture: {error}"))?;
    write_command_log(
        &log_dir.join("native-exact-png-capture.log"),
        "cargo +nightly -Zscript tools/capture-seq06-13e1-inset-shadow-native-frame.rs --root . --out-dir target/seq06.13e.1-inset-box-shadow-golden",
        &capture_output,
    )?;
    if !capture_output.status.success() {
        return Err(String::from(
            "native exact PNG capture failed; exact PNG packet is not valid",
        ));
    }

    let output = cargo_command()
        .current_dir(root)
        .args([
            "nextest",
            "run",
            "--locked",
            "-p",
            "arcweft-render-wgpu",
            "--test",
            "view_box_shadow_gpu_smoke",
            "--all-features",
            "--run-ignored",
            "only",
            "--no-tests",
            "fail",
        ])
        .output()
        .map_err(|error| format!("run native compositor smoke: {error}"))?;
    write_command_log(
        &log_dir.join("native-compositor-smoke.log"),
        "cargo nextest run --locked -p arcweft-render-wgpu --test view_box_shadow_gpu_smoke --all-features --run-ignored only --no-tests fail",
        &output,
    )?;
    if !output.status.success() {
        return Err(String::from(
            "native compositor smoke failed; exact PNG capture is not valid",
        ));
    }
    Ok(())
}

fn run_web_commands(root: &Path, out_dir: &Path, log_dir: &Path) -> Result<(), String> {
    let build_output = cargo_command()
        .current_dir(root)
        .args([
            "build",
            "--locked",
            "--release",
            "-p",
            "arcweft-player-web",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .output()
        .map_err(|error| format!("build web wasm player: {error}"))?;
    write_command_log(
        &log_dir.join("web-wasm-cargo-build.log"),
        "cargo build --locked --release -p arcweft-player-web --target wasm32-unknown-unknown",
        &build_output,
    )?;
    if !build_output.status.success() {
        return Err(String::from(
            "web wasm player build failed; exact PNG packet is not valid",
        ));
    }

    let bindgen_output = tool_command("wasm-bindgen")
        .current_dir(root)
        .args([
            "--target",
            "web",
            "--out-dir",
            "web/pkg",
            "--out-name",
            "arcweft_player_web",
        ])
        .arg(root.join("target/wasm32-unknown-unknown/release/arcweft_player_web.wasm"))
        .output()
        .map_err(|error| format!("run wasm-bindgen for web player: {error}"))?;
    write_command_log(
        &log_dir.join("web-wasm-bindgen.log"),
        "wasm-bindgen --target web --out-dir web/pkg --out-name arcweft_player_web target/wasm32-unknown-unknown/release/arcweft_player_web.wasm",
        &bindgen_output,
    )?;
    if !bindgen_output.status.success() {
        return Err(String::from(
            "web wasm-bindgen failed; exact PNG packet is not valid",
        ));
    }

    let capture_output = tool_command("node")
        .current_dir(root)
        .arg("web/tests/seq06-13e1-inset-shadow-exact-capture.mjs")
        .arg("--root")
        .arg(display_path(root))
        .arg("--out-dir")
        .arg(display_path(out_dir))
        .env(WEBGPU_ENV, "1")
        .output()
        .map_err(|error| format!("run web exact PNG capture: {error}"))?;
    write_command_log(
        &log_dir.join("web-exact-png-capture.log"),
        "node web/tests/seq06-13e1-inset-shadow-exact-capture.mjs --root . --out-dir target/seq06.13e.1-inset-box-shadow-golden",
        &capture_output,
    )?;
    if !capture_output.status.success() {
        return Err(format!(
            "web exact PNG capture failed; classification={}; exact PNG packet is not valid",
            match capture_output.status.code() {
                Some(2) => "missing_browser_runtime",
                Some(3) => "missing_webgpu",
                _ => "web_capture_failed",
            }
        ));
    }

    let smoke_output = tool_command("npm")
        .current_dir(root.join("web"))
        .args(["test"])
        .env(WEBGPU_ENV, "1")
        .output()
        .map_err(|error| format!("run web smoke: {error}"))?;
    write_command_log(
        &log_dir.join("webgpu-smoke.log"),
        "npm --prefix web test",
        &smoke_output,
    )?;
    if !smoke_output.status.success() {
        eprintln!(
            "warning: webgpu smoke failed; keeping exact PNG packet validation because this smoke is supporting evidence only; log={}",
            log_dir.join("webgpu-smoke.log").display()
        );
    }
    Ok(())
}

fn validate_existing_artifact_packet(
    root: &Path,
    out_dir: &Path,
    target: Target,
) -> Result<(), String> {
    let dir = target.dir(out_dir);
    let candidate = dir.join("seq06_13e1_inset_box_shadow.candidate.png");
    let observe = dir.join("seq06_13e1_inset_box_shadow.observe.json");
    let metrics = dir.join("seq06_13e1_inset_box_shadow.imq.json");
    let environment = dir.join("seq06_13e1_inset_box_shadow.environment.json");
    let reference = root
        .join("fixtures/visual-smoke-goldens/seq06.13e.1-inset-box-shadow")
        .join(target.as_str())
        .join("seq06_13e1_inset_box_shadow.png");
    let paths = PacketPaths {
        candidate: &candidate,
        reference: &reference,
        observe: &observe,
        metrics: &metrics,
        environment: &environment,
    };

    let mut packet = PacketCheck {
        target,
        paths,
        candidate_dimensions: None,
        reference_dimensions: None,
    };
    let decision = packet
        .inspect(root, out_dir)
        .unwrap_or_else(PacketDecision::Invalid);
    write_packet_review_decision(root, out_dir, &packet, decision)
}

struct PacketCheck<'a> {
    target: Target,
    paths: PacketPaths<'a>,
    candidate_dimensions: Option<PngDimensions>,
    reference_dimensions: Option<PngDimensions>,
}

enum PacketDecision {
    Invalid(String),
    EnvironmentBlocked(String),
    MissingBaseline,
    Compared(MetricSummary),
}

impl PacketCheck<'_> {
    fn inspect(&mut self, root: &Path, out_dir: &Path) -> Result<PacketDecision, String> {
        let target = self.target;
        let paths = &self.paths;
        let log = target
            .dir(out_dir)
            .join("command-logs")
            .join(format!("{}-exact-png-capture.log", target.as_str()));
        for path in [paths.candidate, paths.observe, paths.environment, &log] {
            if !path.is_file() {
                return Err(format!("missing capture artifact {}", path.display()));
            }
        }
        // The capture command and the collector must agree on the exact input.
        let receipt = read_json(&out_dir.join("fixture.json"))?;
        for (key, path) in [
            ("source_sha256", root.join(FIXTURE_SOURCE)),
            ("bundle_sha256", out_dir.join("fixture.awfb")),
        ] {
            let actual =
                sha256_file(&path).map_err(|error| format!("hash {}: {error}", path.display()))?;
            if receipt[key].as_str() != Some(actual.as_str()) {
                return Err(format!("fixture receipt does not match {}", path.display()));
            }
        }

        let candidate = validate_capture(target, paths)?;
        self.candidate_dimensions = Some(candidate);
        if candidate.width != WIDTH || candidate.height != HEIGHT {
            return Err(format!(
                "expected {WIDTH}x{HEIGHT}, got {}x{}",
                candidate.width, candidate.height
            ));
        }
        if matches!(target, Target::Native) {
            write_native_capture_fingerprint(root, paths)?;
        }
        if env_enabled(REQUIRED_ENV)
            && let Err(reason) = validate_required_fingerprint(target, paths)
        {
            return Ok(PacketDecision::EnvironmentBlocked(reason));
        }
        if !paths
            .reference
            .try_exists()
            .map_err(|error| error.to_string())?
        {
            write_baseline_missing_metrics(root, target, paths, candidate)?;
            return Ok(PacketDecision::MissingBaseline);
        }
        let reference = png_dimensions(paths.reference)?;
        self.reference_dimensions = Some(reference);
        if candidate != reference {
            return Err(format!(
                "baseline size {}x{} differs from the capture",
                reference.width, reference.height
            ));
        }
        compare_pngs(paths.reference, paths.candidate, paths.metrics).map(PacketDecision::Compared)
    }
}

fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("parse {}: {error}", path.display()))
}

fn write_native_capture_fingerprint(root: &Path, paths: &PacketPaths<'_>) -> Result<(), String> {
    let mut fingerprint = read_json(paths.environment)?;
    let observe = read_json(paths.observe)?;
    let adapter = &observe["adapter"];
    let environment = &mut fingerprint["environment"];
    environment["gpu"] = json!({
        "backend": adapter["backend"],
        "adapter_label": adapter["name"],
        "adapter_vendor": adapter["vendor"],
        "adapter_device": adapter["device"],
        "driver": adapter["driver_info"],
        "driver_vendor": adapter["driver"],
    });
    environment["fixture"]["source_hash"] =
        json!(git_hash_object_path(root, &root.join(FIXTURE_SOURCE)));
    for (name, png) in [
        ("candidate", paths.candidate),
        ("reference", paths.reference),
    ] {
        environment[name] = json!({
            "path": display_path(png),
            "exists": png.exists(),
            "hash": sha256_file(png).ok(),
        });
    }
    fingerprint["generated_unix_seconds"] = json!(unix_seconds());
    fingerprint["status"] = json!("artifacts_complete");
    fingerprint["classification_code"] = json!("ready_for_packet_validation");
    fingerprint["message"] = json!("native capture supplied its adapter and PNG fingerprints");
    fs::write(
        paths.environment,
        serde_json::to_string_pretty(&fingerprint).map_err(|error| error.to_string())? + "\n",
    )
    .map_err(|error| format!("write {}: {error}", paths.environment.display()))
}

fn validate_required_fingerprint(target: Target, paths: &PacketPaths<'_>) -> Result<(), String> {
    let fingerprint = read_json(paths.environment)?;
    let target_fields: &[&str] = match target {
        Target::Native => &[
            "/environment/gpu/adapter_label",
            "/environment/gpu/backend",
            "/environment/gpu/driver",
        ],
        Target::Web => &[
            "/environment/browser/name",
            "/environment/browser/version",
            "/environment/runtime/version",
            "/environment/webgpu/adapter_label",
            "/environment/webgpu/backend",
            "/environment/webgpu/driver",
        ],
    };
    let missing = target_fields
        .iter()
        .copied()
        .chain([
            "/environment/imq/version",
            "/environment/fixture/source_hash",
        ])
        .filter(|field| {
            !fingerprint
                .pointer(field)
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
        })
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(format!(
            "{} fingerprint fields are missing: {}",
            target.as_str(),
            missing.join(", ")
        ));
    }
    for (field, png) in [
        ("/environment/candidate/hash", paths.candidate),
        ("/environment/reference/hash", paths.reference),
    ] {
        if png == paths.reference && !png.exists() {
            continue;
        }
        let actual =
            sha256_file(png).map_err(|error| format!("hash {}: {error}", png.display()))?;
        if fingerprint.pointer(field).and_then(Value::as_str) != Some(actual.as_str()) {
            return Err(format!(
                "{} fingerprint {field} does not match {}",
                target.as_str(),
                png.display()
            ));
        }
    }
    Ok(())
}

fn capture_artifact(target: Target, record: &Value) -> Result<&str, String> {
    let name = target.as_str();
    if record["target"] != name
        || record["schema"] != format!("arcweft.seq06.13e1.inset_box_shadow.{name}_observe.v1")
        || record["fixture"] != "seq06_13e1_inset_box_shadow"
    {
        return Err(format!("unexpected {name} capture record"));
    }
    let viewport = &record["viewport"];
    if viewport["width"] != WIDTH
        || viewport["height"] != HEIGHT
        || viewport["device_pixel_ratio"].as_f64() != Some(1.0)
    {
        return Err(format!("unexpected {name} capture viewport"));
    }
    let stats = &record["stats"];
    if stats["runtime_surfaces"] != 2
        || stats["player_view_scenes"] != 1
        || stats["primitives"] != 2
        || stats["paint_nodes"] != 2
        || stats["inset_shadows"] != 2
        || stats["outer_shadows"] != 1
    {
        return Err(format!("{name} did not prepare both shadow cards"));
    }
    let backend = record["adapter"]["backend"].as_str();
    let device_readback = match target {
        Target::Native => matches!(backend, Some("Dx12" | "Vulkan" | "Metal")),
        Target::Web => backend == Some("BrowserWebGpu"),
    };
    if !device_readback
        || record["readback"]["operation"] != "copy_texture_to_buffer"
        || record["readback"]["format"] != "rgba8unorm"
    {
        return Err(format!("unexpected {name} capture backend or readback"));
    }
    record["bundle_artifact"]
        .as_str()
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| format!("{name} capture omitted its AWFB artifact identity"))
}

fn validate_capture(target: Target, paths: &PacketPaths<'_>) -> Result<PngDimensions, String> {
    let observe = read_json(paths.observe)?;
    capture_artifact(target, &observe)?;
    let file = File::open(paths.candidate).map_err(|error| error.to_string())?;
    let mut reader = png::Decoder::new(io::BufReader::new(file))
        .read_info()
        .map_err(|error| error.to_string())?;
    let header = reader.info();
    let dimensions = PngDimensions {
        width: header.width,
        height: header.height,
    };
    if header.color_type != png::ColorType::Rgba
        || header.bit_depth != png::BitDepth::Eight
        || header.animation_control.is_some()
    {
        return Err(String::from("candidate must be a single RGBA8 frame"));
    }
    if dimensions.width != WIDTH || dimensions.height != HEIGHT {
        return Ok(dimensions);
    }
    let mut bytes = vec![0; (WIDTH * HEIGHT * 4) as usize];
    let frame = reader
        .next_frame(&mut bytes)
        .map_err(|error| error.to_string())?;
    reader.finish().map_err(|error| error.to_string())?;
    let pixels = bytes[..frame.buffer_size()].as_chunks::<4>().0;
    let mut covered = 0;
    let mut max_alpha = 0;
    let mut max_channel = 0;
    for &[red, green, blue, alpha] in pixels {
        covered += u32::from(alpha > 0);
        max_alpha = max_alpha.max(alpha);
        max_channel = max_channel.max(red).max(green).max(blue);
    }
    let content = &observe["content"];
    if covered == 0
        || max_channel == 0
        || content["non_transparent_pixels"] != covered
        || content["max_alpha"] != max_alpha
        || content["max_channel"] != max_channel
    {
        return Err(format!(
            "{} capture and decoded pixels disagree",
            target.as_str()
        ));
    }
    Ok(dimensions)
}

#[derive(Clone, Copy)]
struct PacketPaths<'a> {
    candidate: &'a Path,
    reference: &'a Path,
    observe: &'a Path,
    metrics: &'a Path,
    environment: &'a Path,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PngDimensions {
    width: u32,
    height: u32,
}

#[derive(Clone, Copy, Debug)]
struct MetricSummary {
    mse: f64,
    mae: f64,
}

fn write_baseline_missing_metrics(
    root: &Path,
    target: Target,
    paths: &PacketPaths<'_>,
    candidate_dimensions: PngDimensions,
) -> Result<(), String> {
    let report = json!({
        "schema": "arcweft.seq06.13e1.inset_box_shadow.imq_report.v1",
        "status": "baseline_missing",
        "target": target.as_str(),
        "reason": "checked-in reference PNG is absent; imq comparison is deferred until first-promotion review copies the candidate into the reference path",
        "metric_set": ["psnr", "ssim", "mse", "mae", "maxae"],
        "metrics": null,
        "thresholds": {"max_mse": MAX_MSE, "max_mae": MAX_MAE},
        "candidate_dimensions": {"width": candidate_dimensions.width, "height": candidate_dimensions.height},
        "artifacts": {"candidate": artifact_review_json(root, paths.candidate), "reference": artifact_review_json(root, paths.reference)},
    });
    fs::write(
        paths.metrics,
        serde_json::to_string_pretty(&report).map_err(|error| error.to_string())? + "\n",
    )
    .map_err(|error| format!("write {}: {error}", paths.metrics.display()))
}

fn write_packet_review_decision(
    root: &Path,
    out_dir: &Path,
    packet: &PacketCheck<'_>,
    outcome: PacketDecision,
) -> Result<(), String> {
    let PacketCheck {
        target,
        paths,
        candidate_dimensions,
        reference_dimensions,
    } = *packet;
    let (status, reason, metrics, accepted) = match outcome {
        PacketDecision::Invalid(reason) => ("hard_visual_regression", reason, None, false),
        PacketDecision::EnvironmentBlocked(reason) => ("environment_blocker", reason, None, false),
        PacketDecision::MissingBaseline => (
            "ready_for_first_promotion_review",
            String::from(
                "No reference image exists. Review the measured candidate before promotion.",
            ),
            None,
            true,
        ),
        PacketDecision::Compared(summary) if summary.passes() => (
            "passed_existing_baseline_gate",
            String::from("The measured candidate satisfies both error limits."),
            Some(summary),
            true,
        ),
        PacketDecision::Compared(summary) => (
            "baseline_drift",
            format!(
                "MSE {} or MAE {} exceeds the fixture limits ({MAX_MSE}, {MAX_MAE})",
                summary.mse, summary.mae
            ),
            Some(summary),
            false,
        ),
    };
    let review_dir = out_dir.join("review");
    fs::create_dir_all(&review_dir)
        .map_err(|error| format!("create {}: {error}", review_dir.display()))?;
    let decision = json!({
        "schema": "arcweft.seq06.13e1.inset_box_shadow.promotion_decision.v1",
        "target": target.as_str(),
        "status": status,
        "reason": reason,
        "promoted": false,
        "thresholds": {"max_mse": MAX_MSE, "max_mae": MAX_MAE},
        "metrics": metrics.map(|summary| json!({"mse": summary.mse, "mae": summary.mae, "passed": summary.passes()})),
        "dimensions": {
            "candidate": candidate_dimensions.map(|dimensions| json!({"width": dimensions.width, "height": dimensions.height})),
            "reference": reference_dimensions.map(|dimensions| json!({"width": dimensions.width, "height": dimensions.height})),
        },
        "source_hashes": {
            "policy_git": git_hash_object_path(root, &root.join("fixtures/visual-smoke-goldens/seq06.13e.1-inset-box-shadow-exact-png-policy.json")),
            "fixture_doc_git": git_hash_object_path(root, &fixture_doc_path(root, target)),
            "source_style_git": git_hash_object_path(root, &root.join(FIXTURE_SOURCE)),
        },
        "artifacts": {
            "candidate": artifact_review_json(root, paths.candidate),
            "reference": artifact_review_json(root, paths.reference),
            "observe_json": artifact_review_json(root, paths.observe),
            "metrics_json": artifact_review_json(root, paths.metrics),
            "environment_json": artifact_review_json(root, paths.environment),
        },
    });
    fs::write(
        review_dir.join(format!(
            "seq06_13e1_{}_promotion_decision.json",
            target.as_str()
        )),
        serde_json::to_string_pretty(&decision).map_err(|error| error.to_string())? + "\n",
    )
    .map_err(|error| format!("write packet review decision: {error}"))?;
    if accepted {
        println!("{}: {status}", target.as_str());
        Ok(())
    } else {
        Err(format!("{}: {status}: {reason}", target.as_str()))
    }
}

fn fixture_doc_path(root: &Path, target: Target) -> PathBuf {
    root.join("docs/fixtures")
        .join(target.as_str())
        .join("seq06_13e1_inset_box_shadow_exact_golden.json")
}

fn artifact_review_json(root: &Path, path: &Path) -> Value {
    json!({
        "path": display_path(path),
        "exists": path.exists(),
        "sha256": sha256_file(path).ok(),
        "git_hash_object": git_hash_object_path(root, path),
    })
}

fn png_dimensions(path: &Path) -> Result<PngDimensions, String> {
    let file = File::open(path).map_err(|error| format!("open {}: {error}", path.display()))?;
    let reader = png::Decoder::new(io::BufReader::new(file))
        .read_info()
        .map_err(|error| format!("decode {}: {error}", path.display()))?;
    let info = reader.info();
    Ok(PngDimensions {
        width: info.width,
        height: info.height,
    })
}

impl MetricSummary {
    fn from_report(report: &Value) -> Result<Self, String> {
        if report["dimensions"]["width"] != WIDTH || report["dimensions"]["height"] != HEIGHT {
            return Err(String::from("imq compared a different image size"));
        }
        let metrics = report["metrics"]
            .as_array()
            .ok_or("missing imq measurements")?;
        let score = |name: &str| {
            let mut matching = metrics.iter().filter(|metric| metric["name"] == name);
            let value = matching.next().and_then(|metric| metric.get("score"));
            match (value, matching.next()) {
                (Some(value), None) => Ok(value),
                _ => Err(format!("missing or ambiguous imq measurement: {name}")),
            }
        };
        let nonnegative = |name: &str| {
            score(name)?
                .as_f64()
                .filter(|value| *value >= 0.0)
                .ok_or_else(|| format!("invalid imq measurement: {name}"))
        };
        let mse = nonnegative("mse")?;
        let mae = nonnegative("mae")?;
        let maxae = nonnegative("maxae")?;
        if mse == 0.0 && (mae != 0.0 || maxae != 0.0) {
            return Err(String::from(
                "inconsistent imq measurements for an exact match",
            ));
        }
        let psnr = score("psnr")?;
        if !(psnr.is_number() || (mse == 0.0 && psnr.is_null())) || !score("ssim")?.is_number() {
            return Err(String::from("invalid imq PSNR or SSIM measurement"));
        }
        Ok(Self { mse, mae })
    }

    fn passes(self) -> bool {
        self.mse <= MAX_MSE && self.mae <= MAX_MAE
    }
}

fn compare_pngs(
    reference: &Path,
    candidate: &Path,
    report: &Path,
) -> Result<MetricSummary, String> {
    let output = tool_command("imq")
        .arg("compare")
        .arg(reference)
        .arg(candidate)
        .args(["--metrics", METRICS, "--format", "json"])
        .output()
        .map_err(|error| format!("run imq: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "imq failed for {} and {}: {}",
            reference.display(),
            candidate.display(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let metrics = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("parse imq JSON: {error}"))?;
    let measured = MetricSummary::from_report(&metrics)?;
    fs::write(report, &output.stdout)
        .map_err(|error| format!("write {}: {error}", report.display()))?;
    Ok(measured)
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn git_hash_object_path(root: &Path, path: &Path) -> Option<String> {
    if !path.exists() {
        return None;
    }
    command_stdout(
        Command::new("git")
            .arg("-C")
            .arg(display_path(root))
            .arg("hash-object")
            .arg(display_path(path)),
    )
}

fn write_command_log(path: &Path, command: &str, output: &Output) -> Result<(), String> {
    let mut log = String::new();
    log.push_str(&format!("# command: {command}\n"));
    log.push_str(&format!(
        "# exit: {}\n\n## stdout\n\n",
        exit_code_text(output)
    ));
    log.push_str(&String::from_utf8_lossy(&output.stdout));
    log.push_str("\n## stderr\n\n");
    log.push_str(&String::from_utf8_lossy(&output.stderr));
    fs::write(path, log).map_err(|error| format!("write {}: {error}", path.display()))
}

fn os_version() -> Option<String> {
    if cfg!(windows) {
        command_stdout(Command::new("cmd").arg("/C").arg("ver"))
    } else if cfg!(target_os = "macos") {
        command_stdout(Command::new("sw_vers").arg("-productVersion"))
    } else {
        command_stdout(Command::new("uname").arg("-srv"))
    }
}

fn npm_playwright_version(root: &Path) -> Option<String> {
    command_stdout(
        tool_command("npm")
            .arg("--prefix")
            .arg(display_path(&root.join("web")))
            .arg("exec")
            .arg("--")
            .arg("playwright")
            .arg("--version"),
    )
}

fn command_available(command: &str) -> bool {
    tool_command(command)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn tool_command(command: &str) -> Command {
    Command::new(tool_program(command))
}

fn cargo_command() -> Command {
    let mut command = tool_command("cargo");
    command.env_remove("RUSTUP_TOOLCHAIN");
    command
}

fn tool_program(command: &str) -> String {
    if cfg!(windows) {
        match command {
            "cargo" => String::from("cargo.exe"),
            "node" => String::from("node.exe"),
            "npm" => String::from("npm.cmd"),
            "wasm-bindgen" => String::from("wasm-bindgen.exe"),
            "imq" => String::from("imq.exe"),
            other => other.to_owned(),
        }
    } else {
        command.to_owned()
    }
}

fn command_stdout(command: &mut Command) -> Option<String> {
    let output = command.stderr(Stdio::null()).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

fn git_head(root: &Path) -> Option<String> {
    command_stdout(
        Command::new("git")
            .arg("-C")
            .arg(display_path(root))
            .arg("rev-parse")
            .arg("HEAD"),
    )
}

fn git_dirty(root: &Path) -> Option<bool> {
    command_stdout(
        Command::new("git")
            .arg("-C")
            .arg(display_path(root))
            .arg("status")
            .arg("--short"),
    )
    .map(|status| !status.is_empty())
}

fn env_enabled(name: &str) -> bool {
    env::var(name).as_deref() == Ok("1")
}

#[cfg(windows)]
fn pinned_font_available() -> bool {
    env::var_os("WINDIR")
        .map(|windir| PathBuf::from(windir).join("Fonts").join("msmincho.ttc"))
        .is_some_and(|path| path.exists())
}

#[cfg(not(windows))]
fn pinned_font_available() -> bool {
    false
}

fn exit_code_text(output: &Output) -> String {
    output.status.code().map_or_else(
        || String::from("terminated-by-signal"),
        |code| code.to_string(),
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scores(mse: f64, mae: f64) -> Value {
        json!({
            "dimensions": {"width": WIDTH, "height": HEIGHT},
            "metrics": [
                {"name": "mae", "score": mae},
                {"name": "maxae", "score": if mse == 0.0 { 0.0 } else { 1.0 }},
                {"name": "ssim", "score": if mse == 0.0 { 1.0 } else { 0.98 }},
                {"name": "mse", "score": mse},
                {"name": "psnr", "score": (mse > 0.0).then(|| -10.0 * mse.log10())},
            ]
        })
    }

    #[test]
    fn both_error_limits_are_inclusive_and_independent() {
        let passes = |mse, mae| {
            MetricSummary::from_report(&scores(mse, mae))
                .unwrap()
                .passes()
        };
        assert!(passes(MAX_MSE, MAX_MAE));
        assert!(!passes(MAX_MSE.next_up(), MAX_MAE));
        assert!(!passes(MAX_MSE, MAX_MAE.next_up()));
    }

    #[test]
    fn an_exact_match_has_null_psnr_and_zero_error() {
        let mut report = scores(0.0, 0.0);
        assert!(MetricSummary::from_report(&report).unwrap().passes());
        report["metrics"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["name"] == "mse")
            .unwrap()["score"] = json!(0.001);
        assert!(MetricSummary::from_report(&report).is_err());
    }

    #[test]
    fn ambiguous_or_invalid_measurements_cannot_pass_by_order() {
        let mut report = scores(0.0, 0.0);
        report["metrics"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"mae","score":0.1}));
        assert!(MetricSummary::from_report(&report).is_err());
        let report = scores(0.0, -1.0);
        assert!(MetricSummary::from_report(&report).is_err());
    }
}
