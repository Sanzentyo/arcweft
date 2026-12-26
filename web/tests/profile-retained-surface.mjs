import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { assertPlayerHealthy, readPlayerCanvas } from "./player-canvas.mjs";
import { advanceLogicalClockSteps, installManualLogicalClock } from "./manual-logical-clock.mjs";
import {
  launchRetainedSurfaceBrowser, primeRetainedSurface,
  retainedSurfaceBrowserArgs, serveRetainedSurface,
} from "./retained-surface-browser.mjs";

const [bundle, wasm, resultDirectory, trialCount = "15", warmups = "3"] = process.argv.slice(2);
assert.ok(bundle && wasm && resultDirectory,
  "Usage: node web/tests/profile-retained-surface.mjs AWFB WASM_DIRECTORY OUTPUT [TRIALS] [WARMUPS]");
const trials = Number(trialCount);
const warmupCount = Number(warmups);
assert.ok(Number.isSafeInteger(trials) && trials > 0);
assert.ok(Number.isSafeInteger(warmupCount) && warmupCount >= 0);
const output = resolve(resultDirectory);
await mkdir(output, { recursive: true });

const server = await serveRetainedSurface(resolve(bundle), resolve(wasm));
const modes = ["plain", "profile", "capture"];
const samples = [];
try {
  for (let index = 0; index < trials + warmupCount; index++) {
    const trialModes = index % 2 ? [...modes].reverse() : modes;
    for (const mode of trialModes) {
      const sample = await measure(index, mode);
      samples.push(sample);
      const reference = samples.find(value => value.mode === "plain");
      assert.deepEqual(sample.outcome, reference.outcome);
      if (index >= warmupCount) {
        await writeFile(join(output, "web-baseline.json"), JSON.stringify({
          schema: 1,
          browser_args: retainedSurfaceBrowserArgs,
          trials,
          trial_counts: Object.fromEntries(modes.map(mode => [mode, trials])),
          warmups: warmupCount,
          samples: samples.filter(value => value.index >= warmupCount),
        }, null, 2));
      }
      console.log(JSON.stringify({ index, mode, startup_ms: sample.startup_ms, replay_ms: sample.replay_ms }));
    }
  }
} finally {
  await server.close();
}

async function measure(index, mode) {
  const browserStart = performance.now();
  const browser = await launchRetainedSurfaceBrowser();
  const browserLaunch = performance.now() - browserStart;
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 });
    const failures = [];
    page.on("pageerror", error => failures.push(error.message));
    page.on("console", message => { if (message.type() === "error") failures.push(message.text()); });
    await installManualLogicalClock(page);
    await page.addInitScript(profile => {
      window.__arcweftWebPlayerAutostartOptions = { renderStats: profile };
      document.addEventListener("arcweft-render-observation", event => {
        window.surfaceRenderStats = JSON.parse(event.detail);
      });
    }, mode === "profile");
    const begin = performance.now();
    await page.goto(server.url);
    await observe(page, () => window.__arcweftFatal || (window.__arcweftLastFrameObservation && window.__arcweftLastObservation));
    const startup = performance.now() - begin;
    const stages = {};
    const replayStart = performance.now();
    await primeRetainedSurface(page);
    await photograph("initial");
    const idleStart = performance.now();
    const beforeIdle = await report(page);
    await advanceLogicalClockSteps(page, 32);
    const afterIdle = await report(page);
    stages.idle_32_ms = performance.now() - idleStart;
    if (mode === "profile") {
      for (const field of ["full_frames", "partial_frames", "image_uploads", "image_bytes"]) {
        assert.equal(afterIdle[field], beforeIdle[field]);
      }
    }
    const activeStart = performance.now();
    await page.mouse.move(178, 101);
    await advanceLogicalClockSteps(page, 2);
    await photograph("glass-pointer");
    await page.mouse.down();
    await advanceLogicalClockSteps(page, 1);
    await page.mouse.up();
    await advanceLogicalClockSteps(page, 12);
    await observe(page, () => window.__arcweftFatal || window.__arcweftLastFrameObservation?.images.some(image => image.authored_id === "image.after"));
    await photograph("image-move");
    const afterInput = await report(page);
    await advanceLogicalClockSteps(page, 14);
    await photograph("typewriter");
    const afterReveal = await report(page);
    await page.keyboard.press("F2");
    await observe(page, () => window.__arcweftFatal || window.__arcweftLastFrameObservation?.text.some(text => text.text === "Dialogue backlog"));
    await photograph("backlog-open");
    await page.keyboard.press("Escape");
    await observe(page, () => window.__arcweftFatal || window.__arcweftLastFrameObservation?.text.every(text => text.text !== "Dialogue backlog"));
    await photograph("backlog-close");
    await page.setViewportSize({ width: 960, height: 540 });
    await observe(page, () => window.__arcweftFatal || window.__arcweftLastFrameObservation?.viewport.physical_width === 960);
    await photograph("resize");
    stages.active_ms = performance.now() - activeStart;
    const elapsed = performance.now() - replayStart;
    const outcome = await page.evaluate(() => {
      const frame = window.__arcweftLastFrameObservation;
      return {
        tick: window.__arcweftLastObservation.logical_tick,
        viewport: frame.viewport,
        images: frame.images.map(image => image.authored_id),
        text: frame.text.map(line => line.text),
      };
    });
    assert.deepEqual(failures, []);
    const finalProfile = await report(page);
    assert.equal(!!finalProfile?.cpu, mode === "profile");
    const cdp = await browser.newBrowserCDPSession();
    const { gpu } = await cdp.send("SystemInfo.getInfo");
    const { processInfo } = await cdp.send("SystemInfo.getProcessInfo");
    const memory = process.platform === "win32" ? windowsMemory(processInfo.map(process => process.id)) : {};
    return {
      index, mode, browser: browser.version(), browser_launch_ms: browserLaunch, startup_ms: startup,
      replay_ms: elapsed, stages, outcome, profile: finalProfile,
      cpuMarks: mode === "profile" ? {
        ready: beforeIdle.cpu, idleEnd: afterIdle.cpu,
        inputEnd: afterInput.cpu, revealEnd: afterReveal.cpu,
      } : undefined,
      devices: gpu.devices.map(({ vendorString, deviceString, driverVersion }) => ({ vendorString, deviceString, driverVersion })),
      processes: processInfo.map(({ id, type, cpuTime }) => ({ type, cpu_seconds: cpuTime, ...memory[id] })),
    };

    async function photograph(label) {
      if (mode === "capture") {
        await writeFile(join(output, `trial-${index}-${label}.png`), await readPlayerCanvas(page));
      }
    }
  } finally {
    await browser.close();
  }
}

async function observe(page, condition) {
  await page.waitForFunction(condition, undefined, { timeout: 30_000 });
  await assertPlayerHealthy(page);
}

function report(page) {
  return page.evaluate(() => window.surfaceRenderStats ?? null);
}

function windowsMemory(ids) {
  assert.ok(ids.every(Number.isSafeInteger));
  const cmd = `Get-Process -Id ${ids.join(",")} -ErrorAction SilentlyContinue | `
    + "Select-Object Id,PeakWorkingSet64,PrivateMemorySize64 | ConvertTo-Json -AsArray -Compress";
  const entries = JSON.parse(execFileSync("pwsh", ["-NoProfile", "-Command", cmd], { encoding: "utf8" }));
  return Object.fromEntries(entries.map(process => [process.Id, {
    peak_working_set_bytes: process.PeakWorkingSet64,
    final_private_bytes: process.PrivateMemorySize64,
  }]));
}
