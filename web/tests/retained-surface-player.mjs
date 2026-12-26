import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { assertPlayerHealthy, readPlayerCanvas, waitForPlayerStartup } from "./player-canvas.mjs";
import { advanceLogicalClockSteps, installManualLogicalClock } from "./manual-logical-clock.mjs";
import {
  launchRetainedSurfaceBrowser, primeRetainedSurface, serveRetainedSurface,
} from "./retained-surface-browser.mjs";

const [bundleArgument, moduleArgument, outputArgument] = process.argv.slice(2);
assert.ok(bundleArgument && moduleArgument && outputArgument,
  "Usage: node web/tests/retained-surface-player.mjs FIXTURE_AWFB WASM_BINDGEN_DIR OUTPUT_DIR");
const output = resolve(outputArgument);
const bundle = resolve(bundleArgument);
const module = resolve(moduleArgument);
await mkdir(output, { recursive: true });
const server = await serveRetainedSurface(bundle, module);
let browser;
try {
  browser = await launchRetainedSurfaceBrowser();
  const errors = [];
  const pages = await Promise.all([false, true].map(async (fullFrameReference) => {
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 });
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (message) => { if (message.type() === "error") errors.push(message.text()); });
    await installManualLogicalClock(page);
    await page.addInitScript((reference) => {
      window.__arcweftWebPlayerAutostartOptions = { fullFrameReference: reference, renderStats: true };
      document.addEventListener("arcweft-render-observation", (event) => {
        window.surfaceRenderStats = JSON.parse(event.detail);
      });
    }, fullFrameReference);
    await page.goto(server.url);
    await waitForPlayerStartup(page);
    await page.waitForFunction(() => window.__arcweftFatal || window.surfaceRenderStats?.full_frames > 0);
    await assertPlayerHealthy(page);
    await primeRetainedSurface(page);
    return page;
  }));

  const stats = (page) => page.evaluate(() => {
    const { cpu, ...paint } = window.surfaceRenderStats;
    return paint;
  });
  const profile = (page) => page.evaluate(() => window.surfaceRenderStats.cpu);
  const each = (action) => Promise.all(pages.map(action));
  const steps = (count) => each((page) => advanceLogicalClockSteps(page, count));
  const receipt = [];

  let previousPixels;
  async function compare(label) {
    await each(assertPlayerHealthy);
    const [actual, reference] = await each(readPlayerCanvas);
    await writeFile(join(output, label + ".png"), actual);
    if (!actual.equals(reference)) {
      await writeFile(join(output, label + "-reference.png"), reference);
      assert.fail(label + " differs from the whole-frame reference");
    }
    if (previousPixels && actual.equals(previousPixels)) {
      assert.fail(label + " did not change the displayed pixels");
    }
    previousPixels = actual;
    const [incremental, full] = await each(stats);
    assert.equal(full.partial_frames, 0);
    receipt.push({ label, incremental, full });
    return incremental;
  }

  const before = await compare("initial");
  assert.ok(before.image_uploads > 0, "fixture uploaded actual PNG pixels");
  const idleStart = await profile(pages[0]);
  await steps(32);
  assert.deepEqual(await stats(pages[0]), before, "idle updates submit no paint or image bytes");
  const idleEnd = await profile(pages[0]);
  assert.ok(idleEnd.unchanged_frames > idleStart.unchanged_frames);
  assert.equal(idleEnd.phases.acquire_and_encode.samples, idleStart.phases.acquire_and_encode.samples);

  await each((page) => page.mouse.move(178, 101));
  await steps(2);
  const hover = await compare("glass-pointer");
  assert.ok(hover.partial_frames > before.partial_frames, "glass reflection uses a damage update");
  assert.equal(hover.image_bytes, before.image_bytes);

  await each((page) => page.mouse.down());
  await steps(1);
  await each((page) => page.mouse.up());
  await steps(12);
  await each((page) => page.waitForFunction(() => window.__arcweftFatal ||
    window.__arcweftLastFrameObservation?.images.some((image) => image.authored_id === "image.after")));
  const moved = await compare("moved-behind-glass");
  assert.ok(moved.partial_frames > hover.partial_frames, "image movement and glyphs use damage updates");
  assert.equal(moved.image_bytes, before.image_bytes, "moving an existing texture does not upload");
  await steps(14);
  await compare("typewriter-progress");

  await each((page) => page.keyboard.press("F2"));
  await each((page) => waitBacklog(page, true));
  await compare("backlog-open");
  await each((page) => page.keyboard.press("Escape"));
  await each((page) => waitBacklog(page, false));
  await compare("backlog-close");

  await each((page) => page.setViewportSize({ width: 960, height: 540 }));
  await each((page) => page.waitForFunction(() =>
    window.__arcweftFatal || window.__arcweftLastFrameObservation?.viewport.physical_width === 960));
  await compare("resized");
  assert.deepEqual(errors, []);
  const cpu = await each(profile);
  assert.ok(cpu.every(value =>
    value.schema === 1
    && value.phases.prepare_frame.samples > value.phases.acquire_and_encode.samples
    && value.phases.runtime_execution.samples === value.runtime.steps
    && value.runtime.executed_ops > 0));
  await writeFile(join(output, "render-results.json"), JSON.stringify({
    frames: receipt, idle: { before: idleStart, after: idleEnd }, cpu,
  }, null, 2));
  console.log(JSON.stringify(receipt));
} finally {
  await browser?.close();
  await server.close();
}

async function waitBacklog(page, open) {
  await page.waitForFunction((open) => window.__arcweftFatal ||
    window.__arcweftLastFrameObservation?.text.some((text) => text.text === "Dialogue backlog") === open, open);
}
