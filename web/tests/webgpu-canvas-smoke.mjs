import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { collectConsoleErrors, withPlayerBrowser } from "./player-server.mjs";
import { readPlayerCanvas, waitForPlayerStartup } from "./player-canvas.mjs";
import { advanceLogicalClockSteps, installManualLogicalClock } from "./manual-logical-clock.mjs";

const maxBlockedAdvances = 16;

function fail(message) {
  throw new Error(message);
}

function expect(condition, message) {
  if (!condition) {
    fail(message);
  }
}

async function openReady(browser, baseUrl, options = {}) {
  const { page, errors } = await openBooted(browser, baseUrl, options);
  if (options.deterministicClock) {
    await advanceParityDialogueToChoices(page);
  } else {
    await advanceDialogueToChoices(page);
  }
  try {
    await page.waitForFunction(
      () =>
        window.__arcweftLastObservation?.choice_count > 0 &&
        window.__arcweftLastObservation?.image_count >= 4 &&
        window.__arcweftLastFrameObservation?.choice_count === 2 &&
        window.__arcweftLastFrameObservation?.image_count === 4,
      null,
      { timeout: 10_000 },
    );
    await assertFrameObservation(page, await canvasViewport(page));
  } catch (error) {
    const state = await page.evaluate(() => ({
      fatal: document.querySelector("#arcweft-fatal")?.textContent ?? null,
      ready: document.querySelector("#arcweft-canvas")?.dataset.arcweftReady ?? null,
      observation: window.__arcweftLastObservation ?? null,
      frameObservation: window.__arcweftLastFrameObservation ?? null,
    }));
    throw new Error(`${error.message}\nstate=${JSON.stringify(state)}`);
  }
  return { page, errors };
}

async function openBooted(browser, baseUrl, options = {}) {
  const viewport = options.viewport ?? { width: 1280, height: 720 };
  const page = await browser.newPage({
    viewport,
    deviceScaleFactor: options.deviceScaleFactor ?? 1,
  });
  if (options.deterministicClock) {
    await installManualLogicalClock(page);
  }
  const errors = collectConsoleErrors(page);
  await page.goto(`${baseUrl}/index.html`);
  expect(await page.evaluate(() => Boolean(navigator.gpu)), "navigator.gpu is unavailable");
  try {
    await waitForPlayerStartup(page);
  } catch (error) {
    const state = await page.evaluate(() => ({
      fatal: document.querySelector("#arcweft-fatal")?.textContent ?? null,
      loadingHidden: document.querySelector("#arcweft-loading")?.hidden ?? null,
      ready: document.querySelector("#arcweft-canvas")?.dataset.arcweftReady ?? null,
      observation: window.__arcweftLastObservation ?? null,
    }));
    throw new Error(`${error.message}\nstate=${JSON.stringify(state)}`);
  }
  return { page, errors };
}

async function advanceToDialoguePage(page, instance, pageIndex) {
  await page.locator("#arcweft-canvas").focus();
  for (let attempt = 0; attempt < maxBlockedAdvances; attempt += 1) {
    const reached = await page.evaluate(
      ({ expectedInstance, expectedPage }) => {
        const dialogue = window.__arcweftLastObservation?.dialogue;
        return dialogue?.instance === expectedInstance && dialogue?.page_index === expectedPage;
      },
      { expectedInstance: instance, expectedPage: pageIndex },
    );
    if (reached) {
      return;
    }
    await page.keyboard.press("Enter");
    await page.waitForTimeout(50);
  }
  fail(`dialogue instance ${instance} did not reach page ${pageIndex}`);
}

async function advanceDialogueToChoices(page) {
  await page.locator("#arcweft-canvas").focus();
  for (let attempt = 0; attempt < maxBlockedAdvances; attempt += 1) {
    const state = await page.evaluate(() => ({
      dialoguePresent: Boolean(window.__arcweftLastObservation?.dialogue),
      choiceCount: window.__arcweftLastObservation?.choice_count ?? 0,
      stopReason: window.__arcweftLastObservation?.stop_reason ?? null,
    }));
    if (state.choiceCount > 0) {
      return;
    }
    if (!state.dialoguePresent || state.stopReason !== "Blocked") {
      return;
    }
    await page.keyboard.press("Enter");
    await page.waitForTimeout(50);
  }
}

async function finishBlockedDialogue(page) {
  await page.locator("#arcweft-canvas").focus();
  for (let attempt = 0; attempt < maxBlockedAdvances; attempt += 1) {
    const state = await page.evaluate(() => ({
      dialoguePresent: Boolean(window.__arcweftLastObservation?.dialogue),
      choiceCount: window.__arcweftLastObservation?.choice_count ?? 0,
      finished: window.__arcweftLastObservation?.finished === true,
      stopReason: window.__arcweftLastObservation?.stop_reason ?? null,
    }));
    if (state.finished) {
      return;
    }
    if (!state.dialoguePresent || state.choiceCount > 0 || state.stopReason !== "Blocked") {
      break;
    }
    await page.keyboard.press("Enter");
    await page.waitForTimeout(50);
  }
  await page.waitForFunction(() => window.__arcweftLastObservation?.finished === true);
}

async function advanceParityDialogueToChoices(page) {
  const captureTick = 10;
  await page.locator("#arcweft-canvas").focus();
  for (let attempt = 0; attempt < maxBlockedAdvances; attempt += 1) {
    const observation = await page.evaluate(() => window.__arcweftLastObservation);
    expect(Number.isSafeInteger(observation?.logical_tick), "runtime observation has no logical tick");
    if (observation.choice_count > 0) {
      expect(
        observation.logical_tick <= captureTick,
        `choice exceeds the parity capture tick: ${observation.logical_tick}`,
      );
      await advanceLogicalClockSteps(page, captureTick - observation.logical_tick);
      return;
    }
    expect(observation.logical_tick < captureTick, "choices did not reach the parity capture tick");
    if (observation.dialogue && observation.stop_reason === "Blocked") {
      await page.keyboard.press("Enter");
    }
    await advanceLogicalClockSteps(page, 1);
  }
  fail("manual parity clock did not reach choices");
}

async function assertFrameObservation(page, expected) {
  const frame = await page.evaluate(() => window.__arcweftLastFrameObservation);
  expect(
    frame?.schema_version === "arcweft.web_frame_observation.v1",
    "unexpected frame observation schema",
  );
  expect(
    frame.viewport.logical_width_milli === expected.logicalWidth * 1_000,
    "logical width mismatch",
  );
  expect(
    frame.viewport.logical_height_milli === expected.logicalHeight * 1_000,
    "logical height mismatch",
  );
  expect(frame.viewport.physical_width === expected.physicalWidth, "physical width mismatch");
  expect(frame.viewport.physical_height === expected.physicalHeight, "physical height mismatch");
  expect(
    frame.viewport.scale_factor_milli === Math.round(expected.scaleFactor * 1_000),
    "scale factor mismatch",
  );
  assert.deepEqual(frame.images.map((image) => image.authored_id), [
    "image.generated.background",
    "image.generated.character_stand",
    "image.generated.gif_pulse",
    "image.generated.webp_pulse",
  ]);
  expect(new Set(frame.images.map((image) => image.id)).size === 4, "image occurrences collide");
  const expectedChoices = expectedChoiceGeometry(expected);
  expect(
    frame.choices.length === expectedChoices.length &&
      frame.choices.every(
        (choice, index) =>
          choice.option_id === expectedChoices[index].optionId &&
          Math.abs(choice.bounds.y_milli - expectedChoices[index].yMilli) <= 1,
      ),
    `unexpected choice geometry: ${JSON.stringify(frame.choices)}`,
  );
}

function expectedChoiceGeometry(expected) {
  const referenceWidth = 1280;
  const referenceHeight = 720;
  const scale = Math.min(
    expected.logicalWidth / referenceWidth,
    expected.logicalHeight / referenceHeight,
  );
  const offsetY = (expected.logicalHeight - referenceHeight * scale) / 2;
  const itemHeight = 60;
  const gap = 12;
  // The two choices leave 22 design pixels above the retained dialogue Panel.
  const panelTop = 460.8;
  const total = 2 * itemHeight + gap;
  const top = panelTop - total - 22;
  return [
    {
      optionId: "choice.web_demo.continue",
      yMilli: Math.round((offsetY + top * scale) * 1_000),
    },
    {
      optionId: "choice.web_demo.alternate",
      yMilli: Math.round((offsetY + (top + itemHeight + gap) * scale) * 1_000),
    },
  ];
}

async function canvasViewport(page) {
  return await page.evaluate(() => {
    const canvas = document.querySelector("#arcweft-canvas");
    return {
      logicalWidth: canvas.clientWidth,
      logicalHeight: canvas.clientHeight,
      physicalWidth: canvas.width,
      physicalHeight: canvas.height,
      scaleFactor: window.devicePixelRatio,
    };
  });
}

async function runSmoke(name, test) {
  const started = performance.now();
  try {
    await test();
    console.log(`ok ${name} (${Math.round(performance.now() - started)}ms)`);
  } catch (error) {
    console.error(`not ok ${name}`);
    throw error;
  }
}

async function playerShellAudioButton(page) {
  expect(await page.locator("button").count() === 1, "unexpected DOM button count");
  const button = page.locator("#arcweft-host > button#arcweft-resume-audio[type=button]");
  expect(await button.count() === 1, "the sole DOM button must be the browser audio activation control");
  return button;
}

async function observeHostSteps(browser, baseUrl, bundle) {
  const page = await browser.newPage();
  const errors = collectConsoleErrors(page);
  try {
    await page.addInitScript(() => {
      window.hostSteps = [];
      document.addEventListener("arcweft-runtime-observation", (event) => {
        window.hostSteps.push(JSON.parse(event.detail));
      });
    });
    const url = new URL("/index.html", baseUrl);
    url.searchParams.set("bundle", bundle);
    await page.goto(url.href);
    await page.waitForFunction(() =>
      window.hostSteps.some((step) => step.finished) ||
      (window.__arcweftLastObservation?.dialogue && window.__arcweftLastFrameObservation?.text?.length),
    null, { timeout: 10_000 });
    const result = await page.evaluate(() => ({
      steps: window.hostSteps,
      text: window.__arcweftLastFrameObservation?.text?.map((item) => item.text.trim()) ?? [],
    }));
    assert.deepEqual(errors, []);
    return result;
  } finally {
    await page.close();
  }
}

async function main() {
  await withPlayerBrowser(async (browser, baseUrl) => {
    const systemInfoBundle = process.env.ARW_WEB_SYSTEM_INFO_BUNDLE;
    if (systemInfoBundle) {
      await runSmoke("manifest-selected SystemInfo completes all three typed requests", async () => {
        const { steps, text } = await observeHostSteps(browser, baseUrl, systemInfoBundle);
        const requests = steps.flatMap((step) => step.task_requests ?? []);
        assert.deepEqual(requests.map((request) => request.operation), [
          "system.core_count",
          "system.thread_count",
          "system.available_parallelism",
        ]);
        const keys = requests.map((request) => JSON.stringify(request.task_id));
        assert.equal(new Set(keys).size, requests.length);
        const outstanding = new Set();
        for (const step of steps) {
          for (const delivery of step.task_deliveries ?? []) {
            assert.equal(delivery.cursor.sequence, 1);
            assert.ok(outstanding.delete(JSON.stringify(delivery.task_id)), "unmatched or duplicate delivery");
          }
          for (const request of step.task_requests ?? []) {
            outstanding.add(JSON.stringify(request.task_id));
          }
        }
        assert.equal(outstanding.size, 0);
        assert.ok(steps.some((step) => step.dialogue));
        assert.ok(text.includes("All system queries were ready."));
      });
    }

    const unsupportedHostCallBundle = process.env.ARW_WEB_UNSUPPORTED_HOST_CALL_BUNDLE;
    if (unsupportedHostCallBundle) {
      await runSmoke("unsupported direct host calls finish with a refusal", async () => {
        const { steps } = await observeHostSteps(browser, baseUrl, unsupportedHostCallBundle);
        const calls = steps.flatMap((step) => step.host_calls ?? []);
        assert.deepEqual(calls.map((call) => call.operation), ["path.save"]);
        const refusal = steps.find((step) => step.finished);
        assert.equal(refusal?.stop_reason, "Failed");
        assert.equal(refusal.dialogue, null);
        assert.ok(refusal.diagnostics.some((diagnostic) =>
          diagnostic.reason?.trap === "capability_denied"));
      });
    }

    await runSmoke("[p] advances within the same dialogue line before the next line", async () => {
      const { page, errors } = await openBooted(browser, baseUrl);
      try {
        await page.waitForFunction(
          () =>
            window.__arcweftLastObservation?.dialogue?.page_count === 2 &&
            window.__arcweftLastObservation?.dialogue?.page_index === 0,
        );
        const first = await page.evaluate(() => window.__arcweftLastObservation.dialogue);
        await advanceToDialoguePage(page, first.instance, 1);
        const second = await page.evaluate(() => window.__arcweftLastObservation.dialogue);
        expect(second.instance === first.instance, "[p] replaced the dialogue occurrence");
        expect(second.stage_index > first.stage_index, "[p] did not advance the dialogue stage");
        const visibleText = await page.evaluate(() => {
          const frame = window.__arcweftLastFrameObservation;
          return [
            ...(frame?.text?.map((item) => item.text) ?? []),
            ...(frame?.text?.map((item) => item.visible_text ?? item.text) ?? []),
          ].join("");
        });
        expect(visibleText.includes("同じdialogue lineの2ページ目"), "second page is not visible");
        expect(!visibleText.includes("語り手は明朝体"), "first page remained visible after [p]");
        expect(errors.length === 0, `console errors: ${errors.join("\n")}`);
      } finally {
        await page.close();
      }
    });

    await runSmoke("dialogue and choice are WebGPU canvas content, not DOM game View", async () => {
      const { page, errors } = await openReady(browser, baseUrl, {
        deterministicClock: Boolean(process.env.ARW_WEB_PARITY_DIR),
      });
      try {
        expect(await page.locator("canvas#arcweft-canvas").isVisible(), "canvas is not visible");
        await playerShellAudioButton(page);
        const domText = await page
          .locator("[data-arcweft-speaker], [data-arcweft-dialogue], [data-arcweft-choice]")
          .count();
        expect(domText === 0, "DOM game text renderer is present");
        expect(errors.length === 0, `console errors: ${errors.join("\n")}`);
      } finally {
        await page.close();
      }
    });

    await runSmoke("canvas keeps a 16:9 aspect ratio inside non-16:9 viewports", async () => {
      const { page, errors } = await openReady(browser, baseUrl, {
        viewport: { width: 1000, height: 800 },
      });
      try {
        const metrics = await canvasViewport(page);
        expect(metrics.logicalWidth === 1000, `unexpected canvas width: ${metrics.logicalWidth}`);
        expect(metrics.logicalHeight < 800, `canvas did not letterbox: ${metrics.logicalHeight}`);
        expect(
          Math.abs(metrics.logicalWidth / metrics.logicalHeight - 16 / 9) < 0.005,
          `canvas is not 16:9: ${JSON.stringify(metrics)}`,
        );
        expect(errors.length === 0, `console errors: ${errors.join("\n")}`);
      } finally {
        await page.close();
      }
    });

    if (process.env.ARW_WEB_PARITY_DIR) {
      await runSmoke("native/web visual parity checkpoints are capturable", async () => {
        await writeCanvasParityScreenshots(browser, baseUrl);
      });
    }

    await runSmoke("pointer hit-test selects a canvas choice and advances runtime", async () => {
      const { page, errors } = await openReady(browser, baseUrl);
      try {
        const point = await choiceCenter(page, 0);
        await page.mouse.click(point.x, point.y);
        await finishBlockedDialogue(page);
        expect(errors.length === 0, `console errors: ${errors.join("\n")}`);
      } finally {
        await page.close();
      }
    });

    await runSmoke("keyboard focus navigation and activation select a canvas choice", async () => {
      const { page, errors } = await openReady(browser, baseUrl);
      try {
        await page.locator("#arcweft-canvas").focus();
        await page.keyboard.press("ArrowDown");
        await page.keyboard.press("Enter");
        await finishBlockedDialogue(page);
        expect(errors.length === 0, `console errors: ${errors.join("\n")}`);
      } finally {
        await page.close();
      }
    });

    await runSmoke("resize keeps WebGPU viewport and hit-test geometry aligned", async () => {
      const { page, errors } = await openReady(browser, baseUrl);
      try {
        await page.setViewportSize({ width: 960, height: 540 });
        await page.waitForTimeout(100);
        const box = await page.locator("#arcweft-canvas").boundingBox();
        expect(Boolean(box), "canvas has no bounding box after resize");
        await assertFrameObservation(page, await canvasViewport(page));
        const point = await choiceCenter(page, 0);
        await page.mouse.click(point.x, point.y);
        await finishBlockedDialogue(page);
        expect(errors.length === 0, `console errors: ${errors.join("\n")}`);
      } finally {
        await page.close();
      }
    });

    for (const [mode, code, kind = "startup_fatal"] of [
      ["gpu", "web_player.webgpu_unavailable"],
      ["secure", "web_player.insecure_context"],
      ["bundle", "web_player.bundle_decode"],
      ["adapter", "web_player.webgpu"],
      ["runtime", "web_player.geometry", "runtime_fatal"],
    ]) {
      await runSmoke(`${mode} failure publishes ${kind} once for the affected canvas`, async () => {
        const page = await browser.newPage({ viewport: { width: 960, height: 640 } });
        try {
          await page.addInitScript((mode) => {
            const probe = { ready: [], failures: [] };
            window.failureProbe = probe;
            document.addEventListener("arcweft-player-ready", ({ detail }) => probe.ready.push(detail.canvas));
            document.addEventListener("arcweft-player-fatal", ({ detail }) => probe.failures.push(detail));
            if (mode === "gpu") {
              Object.defineProperty(Navigator.prototype, "gpu", { configurable: true, get: () => undefined });
            } else if (mode === "secure") {
              Object.defineProperty(globalThis, "isSecureContext", { configurable: true, value: false });
            } else if (mode === "adapter") {
              Object.defineProperty(navigator.gpu, "requestAdapter", { configurable: true, value: async () => null });
            }
          }, mode);
          const url = new URL(mode === "gpu" ? "/ime-sample.html" : "/index.html", baseUrl);
          if (mode === "bundle") url.searchParams.set("bundle", "./index.html");
          await page.goto(url.href);
          if (mode === "runtime") {
            await waitForPlayerStartup(page);
            await page.waitForFunction(() => window.__arcweftLastFrameObservation);
            await page.evaluate(() => {
              const canvas = document.getElementById("arcweft-canvas");
              Object.defineProperty(canvas, "clientWidth", { configurable: true, value: -1 });
              window.dispatchEvent(new Event("resize"));
            });
            await page.setViewportSize({ width: 790, height: 560 });
          }
          await page.waitForSelector("#arcweft-fatal:not([hidden])");
          const result = await page.evaluate(() => {
            const { ready, failures } = window.failureProbe;
            const { kind, code, canvas } = window.__arcweftFatal;
            return {
              ready, kind, code, canvas,
              count: failures.length,
              published: failures[0] === window.__arcweftFatal,
              sample: window.__arcweftImeSample?.fatal === failures[0],
              readyFlag: document.getElementById(canvas).dataset.arcweftReady,
            };
          });
          assert.deepEqual(result, {
            ready: mode === "runtime" ? ["arcweft-canvas"] : [],
            kind, code, canvas: "arcweft-canvas",
            count: 1, published: true, sample: mode === "gpu", readyFlag: undefined,
          });
          assert.ok(await page.locator("#arcweft-loading").isHidden());
          if (mode !== "gpu") {
            const audio = await playerShellAudioButton(page);
            assert.ok(await audio.isHidden());
          }
        } finally {
          await page.close();
        }
      });
    }
  });
}

async function writeCanvasParityScreenshots(browser, baseUrl) {
  const directory = process.env.ARW_WEB_PARITY_DIR;
  if (!directory) {
    return;
  }
  await mkdir(directory, { recursive: true });
  const names = (process.env.ARW_WEB_PARITY_CHECKPOINTS ??
    "focus-first-choice,hover-second-choice,press-first-choice,compact-focus-first-choice,hidpi-focus-first-choice")
    .split(",")
    .map((name) => name.trim())
    .filter(Boolean);
  for (const name of names) {
    const checkpoint = parityCheckpoint(name);
    const { page, errors } = await openReady(browser, baseUrl, {
      deterministicClock: true,
      viewport: checkpoint.viewport,
      deviceScaleFactor: checkpoint.deviceScaleFactor,
    });
    try {
      await checkpoint.apply(page);
      expect(errors.length === 0, `console errors: ${errors.join("\n")}`);
      await writeFile(join(directory, `web-${name}.png`), await readPlayerCanvas(page));
    } finally {
      await page.close();
    }
  }
}

function parityCheckpoint(name) {
  const base = {
    viewport: { width: 1280, height: 720 },
    deviceScaleFactor: 1,
  };
  switch (name) {
    case "focus-first-choice":
      return { ...base, apply: async () => {} };
    case "hover-first-choice":
      return { ...base, apply: hoverFirstChoice };
    case "hover-second-choice":
      return { ...base, apply: hoverSecondChoice };
    case "press-first-choice":
      return { ...base, apply: pressFirstChoice };
    case "compact-focus-first-choice":
      return {
        viewport: { width: 960, height: 540 },
        deviceScaleFactor: 1,
        apply: async () => {},
      };
    case "hidpi-focus-first-choice":
      return {
        viewport: { width: 640, height: 360 },
        deviceScaleFactor: 2,
        apply: async () => {},
      };
    default:
      throw new Error(`unknown parity checkpoint: ${name}`);
  }
}

async function hoverFirstChoice(page) {
  const point = await choiceCenter(page, 0);
  await page.mouse.move(point.x, point.y);
  await page.waitForTimeout(100);
}

async function hoverSecondChoice(page) {
  const point = await choiceCenter(page, 1);
  await page.mouse.move(point.x, point.y);
  await page.waitForTimeout(100);
}

async function pressFirstChoice(page) {
  const point = await choiceCenter(page, 0);
  await page.mouse.move(point.x, point.y);
  await page.mouse.down();
  await page.waitForTimeout(100);
}

async function choiceCenter(page, index) {
  const frame = await page.evaluate(() => window.__arcweftLastFrameObservation);
  const choice = frame?.choices?.[index];
  expect(Boolean(choice), `choice ${index} is not available`);
  const box = await page.locator("#arcweft-canvas").boundingBox();
  expect(Boolean(box), "canvas has no bounding box");
  return {
    x: box.x + (choice.bounds.x_milli + choice.bounds.width_milli / 2) / 1_000,
    y: box.y + (choice.bounds.y_milli + choice.bounds.height_milli / 2) / 1_000,
  };
}

await main().catch((error) => {
  console.error(error instanceof Error ? error.stack || error.message : error);
  process.exitCode = 1;
});
