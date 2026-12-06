import assert from "node:assert/strict";
import { readFile, readdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

const [nativeDirectory, webResult, languageDirectory, replacementResult, output, compilerDirectory] = process.argv.slice(2);
assert.ok(output, "Usage: node tools/summarize-profile-baseline.mjs NATIVE_DIR WEB_JSON LANGUAGE_DIR REPLACEMENT_JSON OUTPUT_JSON [COMPILER_REPEATS_DIR]");
const native = await readRuns(nativeDirectory);
const language = await readRuns(languageDirectory);
const web = await readJson(webResult);
const replacement = await readJson(replacementResult);
const compiler = compilerDirectory ? await readRuns(compilerDirectory) : language;

const summary = { schema: 1, native: {}, web: {}, language: {}, replacement: {} };
summary.environment = {
  native: await readJson(join(nativeDirectory, "metadata.json")),
  language: await readJson(join(languageDirectory, "metadata.json")),
  chrome: web.samples[0].browser,
  chrome_args: web.browser_args,
  chrome_devices: web.samples[0].devices,
};
for (const [name, rows] of Object.entries(Object.groupBy(native, row => row.case))) {
  summary.native[name] = {
    ...processStats(rows),
    first_frame_submitted_ms: stats(rows.map(row => row.report.first_frame_submitted_ms)),
    idle_32_ms: stats(rows.map(row => row.report.marks[1].elapsed_ms - row.report.marks[0].elapsed_ms)),
    post_init_ms: stats(rows.map(row => row.report.marks.at(-1).elapsed_ms - row.report.first_frame_submitted_ms)),
    cpu_phases_ms: nativePhases(rows.map(row => row.report.cpu)),
    paint: Object.fromEntries(["logical_tick", "full_frames", "partial_frames", "damage_pixels", "image_uploads", "image_bytes", "captures"]
      .map(key => [key, rows[0].report[key]])),
  };
}
for (const [name, rows] of Object.entries(Object.groupBy(web.samples, row => row.mode))) {
  summary.web[name] = {
    browser_launch_ms: stats(rows.map(row => row.browser_launch_ms)),
    startup_ms: stats(rows.map(row => row.startup_ms)),
    replay_ms: stats(rows.map(row => row.replay_ms)),
    idle_32_ms: stats(rows.map(row => row.stages.idle_32_ms)),
    active_ms: stats(rows.map(row => row.stages.active_ms)),
    renderer_peak_working_set_bytes: stats(rows.map(row => largestProcessPeak(row, "renderer"))),
    gpu_peak_working_set_bytes: stats(rows.map(row => largestProcessPeak(row, "GPU"))),
    cpu_phases_ms: nativePhases(rows.map(row => row.profile?.cpu)),
    outcome: rows[0].outcome,
  };
}
for (const [name, rows] of Object.entries(Object.groupBy(language, row => row.case))) {
  const detailed = rows.map(row => row.report.profile);
  const coarse = rows.map(row => Object.fromEntries((row.report.phases ?? [])
    .map(({ name, elapsed_ns }) => [name, elapsed_ns / 1e6])));
  summary.language[name] = {
    ...processStats(rows),
    cpu_phases_ms: nativePhases(detailed),
    coarse_ms: columnStats(coarse),
    work: detailed.find(Boolean)?.runtime,
    final_status: rows[0].report.runtime?.final_status,
    host: rows[0].report.runtime?.native_io,
    bench_measurement_ns: stats(rows.map(row => row.report.benches?.[0]?.sections?.[0]?.measurement?.elapsed_ns?.median)),
    pure: rows[0].report.benches ?? rows[0].report.benchmarks,
    proofs: rows[0].report.proofs?.map(({ id, trust }) => ({ id, trust })),
  };
}
summary.replacement = {
  patch_bytes: replacement.patch_bytes,
  apply_ms: stats(replacement.samples.map(row => row.apply_ms)),
  publication_ms: stats(replacement.samples.map(row => row.publication_ms)),
  compatibility: replacement.samples[0].compatibility,
};
summary.calibration_percent = {
  native_recording_process: relative(summary.native["native-profile"].elapsed_ms, summary.native["native-plain"].elapsed_ms),
  native_capture_process: relative(summary.native["native-capture"].elapsed_ms, summary.native["native-plain"].elapsed_ms),
  web_recording_replay: relative(summary.web.profile.replay_ms, summary.web.plain.replay_ms),
  web_capture_replay: relative(summary.web.capture.replay_ms, summary.web.plain.replay_ms),
  compiler_recording_process: relative(summary.language["compiler-profile"].elapsed_ms, summary.language["compiler-coarse"].elapsed_ms),
};
summary.calibration_paired_percent = {
  native_recording_process: paired(native, "native-profile", "native-plain", "case", "elapsed_ms"),
  native_capture_process: paired(native, "native-capture", "native-plain", "case", "elapsed_ms"),
  web_recording_replay: paired(web.samples, "profile", "plain", "mode", "replay_ms"),
  web_capture_replay: paired(web.samples, "capture", "plain", "mode", "replay_ms"),
  compiler_recording_process: paired(language, "compiler-profile", "compiler-coarse", "case", "elapsed_ms"),
};
const compilerRows = compiler.filter(row => row.case === "compiler-profile" || row.case === "compiler-coarse");
summary.compiler_calibration = {
  plain_process_ms: stats(compilerRows.filter(row => row.case === "compiler-coarse").map(row => row.elapsed_ms)),
  recorded_process_ms: stats(compilerRows.filter(row => row.case === "compiler-profile").map(row => row.elapsed_ms)),
  process_paired_percent: paired(compilerRows, "compiler-profile", "compiler-coarse", "case", "elapsed_ms"),
  compilation_paired_percent: paired(compilerRows.map(row => ({
    ...row, project_compile_ns: row.report.phases.find(phase => phase.name === "project_compile").elapsed_ns,
  })), "compiler-profile", "compiler-coarse", "case", "project_compile_ns"),
};
await writeFile(output, JSON.stringify(summary, null, 2) + "\n");

async function readJson(path) {
  return JSON.parse(await readFile(path, "utf8"));
}

async function readRuns(directory) {
  const entries = (await readdir(directory)).filter(name => /-\d+\.json$/.test(name));
  return (await Promise.all(entries.map(name => readJson(join(directory, name)))))
    .filter(row => Object.hasOwn(row, "case"));
}

function stats(raw) {
  const values = raw.filter(Number.isFinite).sort((a, b) => a - b);
  if (values.length === 0) return null;
  const quantile = fraction => {
    const at = fraction * (values.length - 1);
    const index = Math.floor(at);
    return values[index] + (values[Math.ceil(at)] - values[index]) * (at - index);
  };
  return {
    n: values.length, min: values[0], median: quantile(0.5),
    iqr: quantile(0.75) - quantile(0.25), p95: quantile(0.95), max: values.at(-1),
  };
}

function processStats(rows) {
  return {
    elapsed_ms: stats(rows.map(row => row.elapsed_ms)),
    peak_working_set_bytes: stats(rows.map(row => row.peak_working_set_bytes)),
    max_sampled_private_bytes: stats(rows.map(row => row.max_sampled_private_bytes)),
  };
}

function columnStats(rows) {
  const columns = new Set(rows.flatMap(Object.keys));
  return Object.fromEntries([...columns].map(column => [column, stats(rows.map(row => row[column]))]));
}

function nativePhases(reports) {
  return columnStats(reports.map(report => Object.fromEntries(Object.entries(report?.phases ?? {})
    .map(([phase, timing]) => [phase, timing.total_millis]))));
}

function largestProcessPeak(row, type) {
  const peaks = row.processes.filter(process => process.type === type)
    .map(process => process.peak_working_set_bytes).filter(Number.isFinite);
  return peaks.length ? Math.max(...peaks) : null;
}

function relative(measured, control) {
  return 100 * (measured.median / control.median - 1);
}

function paired(rows, measured, control, group, metric) {
  const baselines = new Map(rows.filter(row => row[group] === control).map(row => [row.index, row[metric]]));
  const differences = rows.filter(row => row[group] === measured).map(row => {
    assert.ok(baselines.has(row.index), `missing calibration control for ${row.index}`);
    return 100 * (row[metric] / baselines.get(row.index) - 1);
  });
  assert.equal(differences.length, baselines.size);
  return stats(differences);
}
