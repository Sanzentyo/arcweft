const intervals = [
  ["idle", "ready", "idleEnd"],
  ["input", "idleEnd", "inputEnd"],
  ["typewriter", "inputEnd", "revealEnd"],
];

// Marks carry cumulative, bounded counters. Difference each trial first.
// A maximum and a percentile cannot be recovered by subtracting snapshots.
export function frameIntervals(marks) {
  return Object.fromEntries(intervals.map(([name, start, end]) => {
    const a = marks[start], b = marks[end];
    if (!a?.phases?.publish_frame || !b?.phases?.publish_frame) {
      throw new TypeError(`Missing CPU snapshot for ${name}`);
    }
    const delta = (left, right, field, valid = Number.isSafeInteger) => {
      if (!valid(left) || !valid(right)) {
        throw new TypeError(`Invalid ${field} counter in ${name}`);
      }
      if (left < 0 || right < left) {
        throw new RangeError(`Out-of-range ${field} counter in ${name}`);
      }
      return right - left;
    };
    const frames = delta(a.phases.publish_frame.samples, b.phases.publish_frame.samples, "frames");
    if (frames === 0) throw new RangeError(`No published frames in ${name}`);
    const work = {
      frames,
      unchanged: delta(a.unchanged_frames, b.unchanged_frames, "unchanged"),
      revealing: delta(a.revealing_frames, b.revealing_frames, "revealing"),
      steps: delta(a.runtime?.steps, b.runtime?.steps, "steps"),
    };
    const phases = {};
    for (const key of new Set([...Object.keys(a.phases), ...Object.keys(b.phases)])) {
      const before = Object.hasOwn(a.phases, key) ? a.phases[key] : { samples: 0, total_millis: 0 };
      const after = b.phases[key];
      const samples = delta(before?.samples, after?.samples, `${key}.samples`);
      const total = delta(before?.total_millis, after?.total_millis, `${key}.total_millis`, Number.isFinite);
      if (samples > 0) phases[key] = { samples, total_ms: total, ms_per_frame: total / frames };
    }
    return [name, { work, phases }];
  }));
}

export function nativeFrameIntervals(report) {
  const byName = new Map(report.marks.map(mark => [mark.name, mark.cpu]));
  if (byName.size !== report.marks.length) throw new RangeError("Duplicate frame marker");
  return frameIntervals({
    ready: byName.get("frame-0"),
    idleEnd: byName.get("frame-1"),
    inputEnd: byName.get("frame-3"),
    revealEnd: byName.get("frame-4"),
  });
}

export function summarizeIntervals(trials, stats) {
  return Object.fromEntries(intervals.map(([name]) => {
    const rows = trials.map(trial => trial[name]);
    const work = Object.fromEntries(Object.keys(rows[0].work).map(key =>
      [key, stats(rows.map(row => row.work[key]))]));
    const keys = new Set(rows.flatMap(row => Object.keys(row.phases)));
    const phases = Object.fromEntries([...keys].map(key => [key, {
      samples: stats(rows.map(row => row.phases[key]?.samples ?? 0)),
      total_ms: stats(rows.map(row => row.phases[key]?.total_ms ?? 0)),
      ms_per_frame: stats(rows.map(row => row.phases[key]?.ms_per_frame ?? 0)),
    }]));
    return [name, { work, phases }];
  }));
}

// Order by trial identity before pairing modes. File order and the alternating
// execution order are independent of measurement order.
export function groupTrials(rows, key, counts, first = 0) {
  const expected = Object.entries(counts);
  if (!expected.length || !Number.isSafeInteger(first) || first < 0) {
    throw new RangeError("Missing or invalid measurement inventory");
  }
  const groups = Object.groupBy(rows, row => {
    const name = row[key];
    if (typeof name !== "string" || !Object.hasOwn(counts, name)) {
      throw new TypeError("Unknown trial group");
    }
    return name;
  });
  for (const [name, count] of expected) {
    const trials = groups[name];
    if (!Number.isSafeInteger(count) || count <= 0 || trials?.length !== count) {
      throw new RangeError("Incomplete trial group " + name);
    }
    trials.sort((a, b) => a.index - b.index);
    if (trials.some((trial, index) => trial.index !== first + index)) {
      throw new RangeError("Missing or duplicate trial index in " + name);
    }
  }
  return groups;
}

export function pairedChanges(groups, measured, control, metric) {
  const samples = groups[measured];
  const baselines = groups[control];
  if (!samples?.length || samples.length !== baselines?.length) {
    throw new RangeError("Incomplete calibration pairs");
  }
  return samples.map((sample, i) => {
    const baseline = baselines[i];
    if (sample.index !== baseline.index) throw new RangeError("Mismatched trial indices");
    const value = metric(sample);
    const reference = metric(baseline);
    if (!Number.isFinite(value) || value < 0 || !Number.isFinite(reference) || reference <= 0) {
      throw new RangeError("Invalid calibration timing");
    }
    return 100 * (value / reference - 1);
  });
}
