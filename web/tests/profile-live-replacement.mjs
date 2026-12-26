import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cp, mkdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { assertPlayerHealthy, readPlayerCanvas } from "./player-canvas.mjs";
import { advanceLogicalClockSteps, installManualLogicalClock } from "./manual-logical-clock.mjs";
import { launchRetainedSurfaceBrowser, primeRetainedSurface, serveRetainedSurface } from "./retained-surface-browser.mjs";

const [arcw, wasm, outputArgument, count = "15"] = process.argv.slice(2);
const trials = Number(count);
assert.ok(arcw && wasm && outputArgument && Number.isSafeInteger(trials) && trials > 0,
  "Usage: node web/tests/profile-live-replacement.mjs ARCW WASM_DIRECTORY OUTPUT [TRIALS]");
const output = resolve(outputArgument);
const fixture = fileURLToPath(new URL("fixtures/retained-surface/", import.meta.url));
const base = join(output, "base.awfb");
await mkdir(output, { recursive: true });

function compile(directory, destination) {
  execFileSync(resolve(arcw), ["bundle", "--manifest-path", join(directory, "arcw.toml"),
    "--profile", "main", "--output", destination]);
}

async function preparePatch(kind, compatibility, edit) {
  const directory = join(output, kind + "-source");
  const target = join(output, kind + "-target.awfb");
  const patch = join(output, kind + ".awfb.patch");
  await cp(fixture, directory, { recursive: true });
  await edit(directory);
  compile(directory, target);
  const report = JSON.parse(execFileSync(resolve(arcw), [
    "patch", "--base", base, "--next", target, "--output", patch, "--json",
  ], { encoding: "utf8" }));
  assert.equal(report.compatibility, compatibility.replaceAll("-", "_"));
  assert.ok(report.operations > 0);
  if (kind === "asset") assert.equal(report.operations, 1);
  return { kind, compatibility, operations: report.operations, bytes: await readFile(patch) };
}

compile(fixture, base);
const patches = [
  await preparePatch("code", "code-generational", async directory => {
    const sourcePath = join(directory, "src/main.arcw");
    const source = await readFile(sourcePath, "utf8");
    const next = source.replace("ガラスを動かす", "ガラスをずらす");
    assert.notEqual(next, source);
    await writeFile(sourcePath, next);
  }),
  await preparePatch("asset", "content-only", directory =>
    cp(new URL("../../samples/assets/bg/room.png", import.meta.url), join(directory, "assets/checker.png"))),
];
const server = await serveRetainedSurface(base, resolve(wasm));
let browser;
try {
  browser = await launchRetainedSurfaceBrowser();
  const warmups = 3;
  const cases = Object.fromEntries(patches.map(({ kind, compatibility, operations, bytes }) =>
    [kind, { compatibility, operations, patch_bytes: bytes.length, samples: [] }]));
  for (let index = -warmups; index < trials; index++) {
    // Alternate order so neither kind always pays the cost of starting first.
    for (const patch of index % 2 === 0 ? patches : patches.toReversed()) {
      const result = await measureReplacement(browser, server.url, patch, index);
      if (index >= 0) cases[patch.kind].samples.push(result);
    }
    if (index >= 0) {
      await writeFile(join(output, "replacement-baseline.json"), JSON.stringify({
        schema: 1, browser: browser.version(), trials, warmups, cases,
      }, null, 2));
    }
  }
} finally {
  await browser?.close();
  await server.close();
}

async function measureReplacement(browser, url, patch, index) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 });
  try {
    await installManualLogicalClock(page);
    await page.addInitScript(() => { window.__arcweftWebPlayerAutostart = false; });
    await page.goto(url);
    await page.evaluate(async kind => {
      const { loadArcweftWasm } = await import("/player.js");
      const [module, ...bytes] = await Promise.all([
        loadArcweftWasm("/pkg/arcweft_player_web.js", "/pkg/arcweft_player_web_bg.wasm"),
        ...["/frame-test.awfb", "/assets/noto-sans-jp-vf.ttf", "/assets/noto-emoji-regular.ttf", "/assets/arcweft-demo.ttf"]
          .map(async url => new Uint8Array(await (await fetch(url)).arrayBuffer())),
      ]);
      const [bundle, font, ...additionalFontBytes] = bytes;
      window.profilePlayer = module.create_arcweft_player_with_options("arcweft-canvas", bundle, font, {
        additionalFontBytes, renderStats: true,
      });
      document.addEventListener("arcweft-render-observation", event => {
        window.surfaceRenderStats = JSON.parse(event.detail);
      });
      document.addEventListener("arcweft-frame-observation", () => {
        if (window.patchStart === undefined || window.patchPublication !== undefined) return;
        const changed = kind === "asset"
          ? window.surfaceRenderStats.image_uploads > window.uploadsBefore
          : window.__arcweftLastFrameObservation?.text.some(text => text.text === "ガラスをずらす");
        if (changed) window.patchPublication = performance.now() - window.patchStart;
      });
    }, patch.kind);
    await page.waitForFunction(() => window.__arcweftFatal || window.surfaceRenderStats?.image_uploads > 0);
    await assertPlayerHealthy(page);
    await primeRetainedSurface(page);
    const initial = await page.evaluate(() => ({
      tick: window.__arcweftLastObservation.logical_tick,
      images: window.__arcweftLastFrameObservation.images.map(image => image.authored_id),
    }));
    const beforeImage = index === -1 ? await readPlayerCanvas(page) : null;
    const result = await page.evaluate((encoded) => {
      const data = Uint8Array.from(atob(encoded), character => character.charCodeAt(0));
      window.uploadsBefore = window.surfaceRenderStats.image_uploads;
      const start = performance.now();
      window.patchStart = start;
      const result = window.profilePlayer.applyPatch(data);
      const apply_ms = performance.now() - start;
      const observation = { apply_ms, generation: String(result.generation), compatibility: result.compatibility, applied: result.applied };
      result.free();
      return observation;
    }, patch.bytes.toString("base64"));
    assert.equal(result.applied, true);
    assert.equal(result.compatibility, patch.compatibility);
    assert.ok(BigInt(result.generation) > 0n);
    await page.waitForFunction(() => window.__arcweftFatal || window.patchPublication !== undefined);
    await assertPlayerHealthy(page);
    const publication_ms = await page.evaluate(() => window.patchPublication);
    assert.equal(await page.evaluate(() => window.__arcweftLastObservation.logical_tick), initial.tick);
    assert.deepEqual(await page.evaluate(() => window.__arcweftLastFrameObservation.images.map(image => image.authored_id)), initial.images);
    if (beforeImage) {
      const afterImage = await readPlayerCanvas(page);
      assert.ok(!afterImage.equals(beforeImage), patch.kind + " change left the displayed pixels unchanged");
      await writeFile(join(output, patch.kind + "-before.png"), beforeImage);
      await writeFile(join(output, patch.kind + "-after.png"), afterImage);
    }
    await page.mouse.click(178, 101);
    await advanceLogicalClockSteps(page, 12);
    await page.waitForFunction(() => window.__arcweftFatal || window.__arcweftLastFrameObservation?.images.some(image => image.authored_id === "image.after"));
    await assertPlayerHealthy(page);
    return { index, ...result, publication_ms, paused_tick: initial.tick, resumed_steps: 12 };
  } finally {
    await page.close();
  }
}
