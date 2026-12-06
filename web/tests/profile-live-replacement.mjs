import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cp, mkdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { advanceLogicalClockSteps, installManualLogicalClock } from "./manual-logical-clock.mjs";
import { launchRetainedSurfaceBrowser, serveRetainedSurface } from "./retained-surface-browser.mjs";

const [arcw, wasm, outputArgument, count = "15"] = process.argv.slice(2);
const trials = Number(count);
assert.ok(arcw && wasm && outputArgument && Number.isSafeInteger(trials) && trials > 0,
  "Usage: node web/tests/profile-live-replacement.mjs ARCW WASM_DIRECTORY OUTPUT [TRIALS]");
const output = resolve(outputArgument);
const fixture = fileURLToPath(new URL("fixtures/retained-surface/", import.meta.url));
const replacement = join(output, "replacement-source");
const base = join(output, "base.awfb");
const target = join(output, "target.awfb");
const patch = join(output, "replacement.awfb");
await mkdir(output, { recursive: true });
await cp(fixture, replacement, { recursive: true });
const sourcePath = join(replacement, "src/main.arcw");
const compilerArguments = ["bundle", "--manifest-path", join(replacement, "arcw.toml"), "--profile", "main", "--output"];
execFileSync(resolve(arcw), [...compilerArguments, base]);
const source = await readFile(sourcePath, "utf8");
const nextSource = source.replace("ガラスを動かす", "ガラスをずらす");
assert.notEqual(nextSource, source);
await writeFile(sourcePath, nextSource);
execFileSync(resolve(arcw), [...compilerArguments, target]);
execFileSync(resolve(arcw), ["patch", "--base", base, "--next", target, "--output", patch]);
const patchBytes = await readFile(patch);
const server = await serveRetainedSurface(base, resolve(wasm));
let browser;
try {
  browser = await launchRetainedSurfaceBrowser();
  const samples = [];
  for (let index = -3; index < trials; index++) {
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 });
    try {
      await installManualLogicalClock(page);
      await page.addInitScript(() => { window.__arcweftWebPlayerAutostart = false; });
      await page.goto(server.url);
      await page.evaluate(async () => {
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
          if (window.patchStart !== undefined && window.patchPublication === undefined
            && window.__arcweftLastFrameObservation?.text.some(text => text.text === "ガラスをずらす")) {
            window.patchPublication = performance.now() - window.patchStart;
          }
        });
      });
      await page.waitForFunction(() => window.surfaceRenderStats?.image_uploads > 0);
      await advanceLogicalClockSteps(page, 8);
      const initial = await page.evaluate(() => ({
        tick: window.__arcweftLastObservation.logical_tick,
        images: window.__arcweftLastFrameObservation.images.map(image => image.authored_id),
      }));
      const canvas = page.locator("#arcweft-canvas");
      const beforeImage = index === -1 ? await canvas.screenshot() : null;
      const result = await page.evaluate((encoded) => {
        const data = Uint8Array.from(atob(encoded), character => character.charCodeAt(0));
        const start = performance.now();
        window.patchStart = start;
        const result = window.profilePlayer.applyPatch(data);
        const apply_ms = performance.now() - start;
        const observation = { apply_ms, generation: String(result.generation), compatibility: result.compatibility, applied: result.applied };
        result.free();
        return observation;
      }, patchBytes.toString("base64"));
      assert.equal(result.applied, true);
      assert.equal(result.compatibility, "code-generational");
      assert.ok(BigInt(result.generation) > 0n);
      await page.waitForFunction(() => window.patchPublication !== undefined);
      const publication_ms = await page.evaluate(() => window.patchPublication);
      assert.equal(await page.evaluate(() => window.__arcweftLastObservation.logical_tick), initial.tick);
      assert.deepEqual(await page.evaluate(() => window.__arcweftLastFrameObservation.images.map(image => image.authored_id)), initial.images);
      if (beforeImage) {
        const afterImage = await canvas.screenshot();
        assert.ok(!afterImage.equals(beforeImage), "the updated control did not change the displayed pixels");
        await writeFile(join(output, "before.png"), beforeImage);
        await writeFile(join(output, "after.png"), afterImage);
      }
      await page.mouse.click(178, 101);
      await advanceLogicalClockSteps(page, 12);
      await page.waitForFunction(() => window.__arcweftLastFrameObservation?.images.some(image => image.authored_id === "image.after"));
      assert.equal(await page.evaluate(() => window.__arcweftFatal), undefined);
      if (index >= 0) {
        samples.push({ index, ...result, publication_ms, paused_tick: initial.tick, resumed_steps: 12 });
        await writeFile(join(output, "replacement-baseline.json"), JSON.stringify({
          schema: 1, browser: browser.version(), patch_bytes: patchBytes.length, samples,
        }, null, 2));
      }
    } finally { await page.close(); }
  }
} finally {
  await browser?.close();
  await server.close();
}
