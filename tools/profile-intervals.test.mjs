import assert from "node:assert/strict";
import test from "node:test";
import { frameIntervals, groupTrials, nativeFrameIntervals, pairedChanges, summarizeIntervals } from "./profile-intervals.mjs";

function mark(samples, unchanged, revealing, total_millis) {
  return {
    phases: { publish_frame: { samples, total_millis } },
    runtime: { steps: samples },
    unchanged_frames: unchanged, revealing_frames: revealing,
  };
}

const marks = {
  ready: mark(2, 0, 0, 1),
  idleEnd: mark(34, 32, 0, 17),
  inputEnd: mark(38, 33, 1, 25),
  revealEnd: mark(44, 35, 7, 37),
};

test("intervals exclude startup, retain actual work and normalize before aggregating", () => {
  const ordered = Object.values(marks).map((cpu, i) => ({ name: ["frame-0","frame-1","frame-3","frame-4"][i], cpu }));
  const sample = nativeFrameIntervals({ marks: ordered });
  assert.deepEqual(sample, frameIntervals(marks));
  assert.deepEqual(sample.idle.work, { frames: 32, unchanged: 32, revealing: 0, steps: 32 });
  assert.equal(sample.input.phases.publish_frame.ms_per_frame, 2);
  assert.equal(sample.typewriter.work.revealing, 6);
  const alternate = frameIntervals({ ...marks, revealEnd: mark(40, 34, 3, 33) });
  const summary = summarizeIntervals([sample, alternate], rows => rows);
  assert.deepEqual(summary.typewriter.phases.publish_frame.ms_per_frame, [2, 4]);
});

test("incomplete snapshots and invalid counter types fail before aggregation", () => {
  assert.throws(() => frameIntervals({ ...marks, idleEnd: undefined }), TypeError);
  for (const field of [NaN, Infinity, "37"]) {
    assert.throws(() => frameIntervals({ ...marks, revealEnd: mark(44, 35, 7, field) }), TypeError);
  }
  assert.throws(() => frameIntervals({ ...marks, revealEnd: mark(44.5, 35, 7, 37) }), TypeError);
});

test("cumulative counters cannot regress and the frame interval must be positive", () => {
  for (const revealEnd of [
    mark(44, 32, 7, 37),
    mark(44, 35, 7, 24),
    marks.inputEnd,
  ]) {
    assert.throws(() => frameIntervals({ ...marks, revealEnd }), RangeError);
  }
});

test("new phases start at zero but a malformed earlier phase cannot be treated as absent", () => {
  const sample = structuredClone(marks);
  sample.revealEnd.phases.layout = { samples: 2, total_millis: 1.5 };
  assert.deepEqual(frameIntervals(sample).typewriter.phases.layout, {
    samples: 2, total_ms: 1.5, ms_per_frame: 0.25,
  });
  sample.inputEnd.phases.layout = { samples: 1 };
  assert.throws(() => frameIntervals(sample), TypeError);
});

test("calibration pairs use the recorded trial index and exclude warmups", () => {
  const rows = [
    { mode: "profile", index: 4, time: 1 },
    { mode: "plain", index: 3, time: 2 },
    { mode: "profile", index: 3, time: 3 },
    { mode: "plain", index: 4, time: 4 },
  ];
  const counts = { plain: 2, profile: 2 };
  const groups = groupTrials(rows, "mode", counts, 3);
  assert.deepEqual(pairedChanges(groups, "profile", "plain", row => row.time), [50, -75]);
  for (const partial of [
    rows.slice(1),
    rows.filter(row => row.mode === "plain"),
    [rows[0], rows[1], rows[0], rows[3]],
    [...rows.slice(0, 3), { ...rows[3], index: 2 }],
  ]) {
    assert.throws(() => groupTrials(partial, "mode", counts, 3), RangeError);
  }
  assert.throws(() => groupTrials(rows, "mode", {}, 3), RangeError);
  assert.throws(() => groupTrials(rows, "mode", { plain: 2 }, 3), TypeError);
  for (const bad of [0, -1, undefined, Infinity, NaN]) {
    assert.throws(() => pairedChanges(groups, "profile", "plain",
      row => row.time === 2 ? bad : row.time), RangeError);
  }
});

test("duplicate frame marks cannot replace a baseline snapshot", () => {
  const frames = ["frame-0", "frame-1", "frame-3", "frame-4"].map(
    (name, i) => ({ name, cpu: Object.values(marks)[i] }),
  );
  assert.throws(() => nativeFrameIntervals({ marks: [...frames, frames[0]] }), RangeError);
});
