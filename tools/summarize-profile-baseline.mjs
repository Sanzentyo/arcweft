import { frameIntervals, groupTrials, nativeFrameIntervals, pairedChanges, summarizeIntervals } from "./profile-intervals.mjs";
import assert from "node:assert/strict";
import { readFile, readdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

const [nativeDirectory, webResult, languageDirectory, replacementResult, output, compilerDirectory] = process.argv.slice(2);
assert.ok(output, "Usage: node tools/summarize-profile-baseline.mjs NATIVE_DIR WEB_JSON LANGUAGE_DIR REPLACEMENT_JSON OUTPUT_JSON [COMPILER_REPEATS_DIR]");
const nativeRun = await readRuns(nativeDirectory, "Native");
const languageRun = await readRuns(languageDirectory, "Language");
const compilerRun = compilerDirectory ? await readRuns(compilerDirectory, "Compiler") : languageRun;
const native = nativeRun.groups;
const language = languageRun.groups;
const compiler = compilerRun.groups;
const web = await readJson(webResult);
assert.equal(web.schema, 1);
assert.ok(Number.isSafeInteger(web.trials) && web.trials > 0);
assert.ok(Object.values(web.trial_counts).every(count => count === web.trials));
const browser = groupTrials(web.samples, "mode", web.trial_counts, web.warmups);
const replacement = await readJson(replacementResult);
for (const run of [languageRun, compilerRun]) {
  for (const field of ["arcw_sha256", "bundle_sha256"]) {
    assert.equal(run.metadata[field], nativeRun.metadata[field], "measurement input changed: " + field);
  }
}

const summary = { schema: 1, native: {}, web: {}, language: {}, replacement: {} };
summary.environment = {
  native: nativeRun.metadata,
  language: languageRun.metadata,
  compiler: compilerRun.metadata,
  chrome: web.samples[0].browser,
  chrome_args: web.browser_args,
  chrome_devices: web.samples[0].devices,
};
for (const [name, rows] of Object.entries(native)) {
  summary.native[name] = {
    ...processStats(rows),
    first_frame_submitted_ms: stats(rows.map(row => row.report.first_frame_submitted_ms)),
    idle_32_ms: stats(rows.map(row => row.report.marks[1].elapsed_ms - row.report.marks[0].elapsed_ms)),
    post_init_ms: stats(rows.map(row => row.report.marks.at(-1).elapsed_ms - row.report.first_frame_submitted_ms)),
    cpu_phases_ms: nativePhases(rows.map(row => row.report.cpu)),
    intervals: name === "native-profile" ? summarizeIntervals(rows.map(row => nativeFrameIntervals(row.report)), stats) : undefined,
    paint: Object.fromEntries(["logical_tick", "full_frames", "partial_frames", "damage_pixels", "image_uploads", "image_bytes", "captures"]
      .map(key => [key, rows[0].report[key]])),
  };
}
for (const [name, rows] of Object.entries(browser)) {
  summary.web[name] = {
    browser_launch_ms: stats(rows.map(row => row.browser_launch_ms)),
    startup_ms: stats(rows.map(row => row.startup_ms)),
    replay_ms: stats(rows.map(row => row.replay_ms)),
    idle_32_ms: stats(rows.map(row => row.stages.idle_32_ms)),
    active_ms: stats(rows.map(row => row.stages.active_ms)),
    renderer_peak_working_set_bytes: stats(rows.map(row => largestProcessPeak(row, "renderer"))),
    gpu_peak_working_set_bytes: stats(rows.map(row => largestProcessPeak(row, "GPU"))),
    cpu_phases_ms: nativePhases(rows.map(row => row.profile?.cpu)),
    intervals: name === "profile" ? summarizeIntervals(rows.map(row => frameIntervals(row.cpuMarks)), stats) : undefined,
    outcome: rows[0].outcome,
  };
}
for (const [name, rows] of Object.entries(language)) {
  const detailed = rows.map(row => row.report.profile);
  const coarse = rows.map(row => Object.fromEntries((row.report.phases ?? [])
    .map(({ name, elapsed_ns }) => [name, elapsed_ns / 1e6])));
  summary.language[name] = {
    ...processStats(rows),
    cpu_phases_ms: nativePhases(detailed),
    coarse_ms: columnStats(coarse),
    work: detailed.find(Boolean)?.runtime,
    outcome: rows[0].report.runtime?.outcome,
    return_value: rows[0].report.runtime?.return_value,
    host: rows[0].report.runtime?.native_io,
    bench_measurement_ns: stats(rows.map(row => row.report.benches?.[0]?.sections?.[0]?.measurement?.elapsed_ns?.median)),
    pure: rows[0].report.benches ?? rows[0].report.benchmarks,
    proofs: rows[0].report.proofs?.map(({ id, trust }) => ({ id, trust })),
  };
}
assert.equal(replacement.schema, 1);
assert.ok(Number.isSafeInteger(replacement.trials) && replacement.trials > 0);
for (const kind of ["code", "asset"]) {
  const { patch_bytes, operations, compatibility, samples } = replacement.cases[kind];
  assert.equal(samples.length, replacement.trials, "incomplete replacement run for " + kind);
  for (const [index, row] of samples.entries()) {
    assert.equal(row.index, index);
    assert.equal(row.applied, true);
    assert.equal(row.compatibility, compatibility);
    assert.ok(Number.isFinite(row.apply_ms) && Number.isFinite(row.publication_ms));
  }
  summary.replacement[kind] = {
    patch_bytes, operations, compatibility,
    apply_ms: stats(samples.map(row => row.apply_ms)),
    publication_ms: stats(samples.map(row => row.publication_ms)),
  };
}
summary.calibration_percent = {
  native_recording_process: relative(summary.native["native-profile"].elapsed_ms, summary.native["native-plain"].elapsed_ms),
  native_capture_process: relative(summary.native["native-capture"].elapsed_ms, summary.native["native-plain"].elapsed_ms),
  web_recording_replay: relative(summary.web.profile.replay_ms, summary.web.plain.replay_ms),
  web_capture_replay: relative(summary.web.capture.replay_ms, summary.web.plain.replay_ms),
  compiler_recording_process: relative(summary.language["compiler-profile"].elapsed_ms, summary.language["compiler-coarse"].elapsed_ms),
};
const elapsed = row => row.elapsed_ms;
const replay = row => row.replay_ms;
const compilation = row => row.report.phases.find(phase => phase.name === "project_compile").elapsed_ns;
summary.calibration_paired_percent = {
  native_recording_process: stats(pairedChanges(native, "native-profile", "native-plain", elapsed)),
  native_capture_process: stats(pairedChanges(native, "native-capture", "native-plain", elapsed)),
  web_recording_replay: stats(pairedChanges(browser, "profile", "plain", replay)),
  web_capture_replay: stats(pairedChanges(browser, "capture", "plain", replay)),
  compiler_recording_process: stats(pairedChanges(language, "compiler-profile", "compiler-coarse", elapsed)),
};
summary.compiler_calibration = {
  plain_process_ms: stats(compiler["compiler-coarse"].map(elapsed)),
  recorded_process_ms: stats(compiler["compiler-profile"].map(elapsed)),
  process_paired_percent: stats(pairedChanges(compiler, "compiler-profile", "compiler-coarse", elapsed)),
  compilation_paired_percent: stats(pairedChanges(compiler, "compiler-profile", "compiler-coarse", compilation)),
};
await writeFile(output, JSON.stringify(summary, null, 2) + "\n");

async function readJson(path) {
  return JSON.parse(await readFile(path, "utf8"));
}

async function readRuns(directory, phase) {
  const metadata = await readJson(join(directory, "metadata.json"));
  assert.equal(metadata.schema, 1);
  assert.equal(metadata.phase.toLowerCase(), phase.toLowerCase());
  const entries = (await readdir(directory)).filter(name => /-\d+\.json$/.test(name));
  const samples = await Promise.all(entries.map(name => readJson(join(directory, name))));
  const groups = groupTrials(samples, "case", metadata.trial_counts);
  return { groups, metadata };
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
