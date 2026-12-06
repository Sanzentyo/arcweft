import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const [binary, bundle, output] = process.argv.slice(2).map(path => resolve(path));
assert.ok(binary && bundle && output, "Usage: retained-surface-native.mjs ARCW AWFB OUTPUT_DIR");
const replay = fileURLToPath(new URL("fixtures/retained-surface/native-replay.json", import.meta.url));
await mkdir(output, { recursive: true });

function run(mode, input = replay, ...options) {
  return JSON.parse(execFileSync(binary,
    ["play-native", bundle, "--replay", input, "--frames", join(output, mode), ...options],
    { encoding: "utf8" }));
}

const retained = run("retained");
const full = run("reference", replay, "--full-frame-reference");
const unprofiled = run("unprofiled", replay, "--replay-no-profile");
assert.equal(retained.captures, 8);
assert.equal(full.captures, retained.captures);
assert.equal(retained.cpu.schema, 1);
assert.equal(full.partial_frames, 0);
assert.ok(retained.partial_frames > 0);
assert.ok(retained.cpu.unchanged_frames >= 32);
assert.ok(retained.damage_pixels < full.damage_pixels);
assert.equal(retained.image_uploads, 2);
assert.equal(retained.image_bytes, 2048);
assert.deepEqual(retained.cpu.runtime, full.cpu.runtime);
assert.ok(!Object.hasOwn(unprofiled, "cpu"));
for (const field of ["logical_tick", "full_frames", "partial_frames", "damage_pixels", "image_uploads", "image_bytes", "captures"]) {
  assert.equal(unprofiled[field], retained[field]);
}
const images = [];
for (let i = 0; i < retained.captures; i++) {
  const filename = String(i).padStart(4, "0") + ".png";
  const actual = await readFile(join(output, "retained", filename));
  const reference = await readFile(join(output, "reference", filename));
  assert.ok(actual.equals(reference), "Native damage differs from full paint at " + filename);
  const noProfile = await readFile(join(output, "unprofiled", filename));
  assert.ok(actual.equals(noProfile), "Native instrumentation changes the pixels at " + filename);
  images.push(actual);
}
assert.ok(images[0].equals(images[1]), "static pixels changed");
assert.ok(!images[1].equals(images[2]), "the pointer did not change the glass reflection");
assert.ok(!images[2].equals(images[3]), "the image did not move behind the glass");
assert.ok(!images[3].equals(images[4]), "typewriter pixels did not change");
assert.ok(!images[4].equals(images[5]), "F2 did not show the backlog");
assert.ok(images[4].equals(images[6]), "closing the backlog did not restore the frame");
assert.ok(!images[6].equals(images[7]), "resize did not change the frame");

const { schema, width, height } = JSON.parse(await readFile(replay, "utf8"));
const idle = [];
for (const ticks of [0, 32]) {
  const name = "idle-" + ticks;
  const input = join(output, name + ".json");
  await writeFile(input, JSON.stringify({
    schema, width, height, commands: [
      { kind: "tick", count: 8 },
      { kind: "tick", count: ticks },
      { kind: "capture" },
    ],
  }));
  idle.push(run(name, input));
}
for (const key of ["full_frames", "partial_frames", "damage_pixels", "image_uploads", "image_bytes"]) {
  assert.equal(idle[0][key], idle[1][key], "idle changed " + key);
}
assert.equal(idle[1].logical_tick - idle[0].logical_tick, 32);
assert.equal(idle[1].cpu.unchanged_frames - idle[0].cpu.unchanged_frames, 32);
await writeFile(join(output, "render-results.json"), JSON.stringify({ retained, full, idle }, null, 2));
