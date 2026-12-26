import { collectConsoleErrors, withPlayerBrowser } from "./player-server.mjs";
import { assertPlayerHealthy } from "./player-canvas.mjs";

function geometryCommands(commands) {
  return commands.flatMap((envelope) => envelope?.commands ?? [])
    .filter((command) => command.kind === "activate" || command.kind === "update_geometry");
}

await withPlayerBrowser(async (browser, baseUrl) => {
  const page = await browser.newPage({ viewport: { width: 960, height: 640 } });
  const errors = collectConsoleErrors(page);
  page.on("response", (response) => {
    if (response.status() >= 400) {
      errors.push(`HTTP ${response.status()} ${response.url()}`);
    }
  });
  await page.goto(`${baseUrl}/ime-sample.html`);

  const sourceShape = await page.evaluate(() => ({
    canvasCount: document.querySelectorAll("canvas#arcweft-canvas").length,
    forbiddenActiveNodeCount: document.querySelectorAll(
      "input, textarea, [contenteditable], [role='textbox'], .caret, .committed-text, .composition-text, #ime-sample-status, #ime-sample-selection, #ime-sample-fonts",
    ).length,
    sample: window.__arcweftImeSample,
  }));
  if (sourceShape.canvasCount !== 1 || sourceShape.forbiddenActiveNodeCount !== 0) {
    throw new Error(`active sample is not canvas-only: ${JSON.stringify(sourceShape)}`);
  }
  if (sourceShape.sample?.boundary !== "player-rendered") {
    throw new Error(`sample did not declare player-rendered boundary: ${JSON.stringify(sourceShape.sample)}`);
  }

  const webGpuAvailable = await page.evaluate(async () => {
    if (!navigator.gpu) {
      return false;
    }
    try {
      return Boolean(await navigator.gpu.requestAdapter());
    } catch {
      return false;
    }
  });

  await page.waitForFunction(() => (
    Boolean(window.__arcweftFatal) ||
    Boolean(window.__arcweftImeSample?.fatal) ||
    Boolean(window.__arcweftLastFrameObservation)
  ), null, { timeout: 15_000 });

  const fatal = await page.evaluate(() => window.__arcweftFatal ?? window.__arcweftImeSample?.fatal ?? null);
  const gpuBlocked = !webGpuAvailable && fatal?.kind === "startup_fatal" &&
    ["web_player.webgpu_unavailable", "web_player.webgpu"].includes(fatal.code);
  if (fatal && !gpuBlocked) {
    throw new Error("player failed", { cause: fatal });
  }
  if (!webGpuAvailable) {
    console.log(JSON.stringify({
      sample: "web-ime-player-rendered-smoke",
      status: "environment_blocked",
      reason: "browser WebGPU adapter is unavailable",
      fatal,
      forbiddenActiveNodeCount: sourceShape.forbiddenActiveNodeCount,
    }));
  } else {
    await page.locator("#arcweft-canvas").click({ position: { x: 96, y: 24 } });
    const waitForSnapshot = async (kind, text) => {
      await page.waitForFunction(({ kind, text }) => window.__arcweftFatal ||
        window.__arcweftImeSample.runtimeCommands.some(({ commands }) => commands.some((command) =>
          command.kind === kind && command.snapshot.target.endsWith(".input.jp_text_field") &&
          (text === undefined || command.snapshot.text.includes(text))
        )), { kind, text });
      await assertPlayerHealthy(page);
    };
    await waitForSnapshot("activate");
    await page.keyboard.type("abc");
    await waitForSnapshot("update_snapshot", "abc");

    const evidence = await page.evaluate(() => ({
      owner: window.__arcweftImeSampleGlueOwner,
      fallbackInstalled: window.__arcweftImeSampleFallbackInstalled,
      frame: window.__arcweftLastFrameObservation,
      commands: window.__arcweftImeSample?.runtimeCommands ?? [],
    }));
    const geometry = geometryCommands(evidence.commands);
    const caretRects = geometry
      .map((command) => command.geometry?.caretRect ?? command.snapshot?.caretRect)
      .filter(Boolean);

    if (evidence.fallbackInstalled !== false) {
      throw new Error("sample installed a forbidden fallback");
    }
    const controlIds = ["input.jp_text_field", "input.long_latin_area", "input.secret_secure_field"];
    const controlBounds = controlIds.map((id) => evidence.frame.text.find((item) =>
      item.owner?.semantic_id.endsWith(`.${id}`)
    )?.owner.object_bounds);
    for (const [index, bounds] of controlBounds.entries()) {
      const previous = controlBounds[index - 1];
      if (!bounds || bounds.width_milli <= 0 || bounds.height_milli <= 0
        || (previous && previous.y_milli + previous.height_milli > bounds.y_milli)) {
        throw new Error(`rendered IME controls must have distinct vertical bounds: ${JSON.stringify(controlBounds)}`);
      }
    }
    if (JSON.stringify(evidence.frame).includes("arcweft-secret-1234")) {
      throw new Error("frame observation exposed secure input plaintext");
    }
    if (caretRects.length === 0 || !caretRects.every((rect) => rect.height > 8 && rect.width >= 0)) {
      throw new Error(`invalid caret geometry evidence: ${JSON.stringify(caretRects)}`);
    }
    if (errors.length > 0) {
      throw new Error(`browser console errors:\n${errors.join("\n")}`);
    }
    console.log(JSON.stringify({
      sample: "web-ime-player-rendered-smoke",
      status: "passed",
      owner: evidence.owner,
      targets: [...new Set(evidence.commands.flatMap((envelope) => envelope?.commands ?? []).map((command) => command.snapshot?.target).filter(Boolean))],
      geometryCommandCount: geometry.length,
      caretRects,
    }));
  }
}, { index: "ime-sample.html" });
