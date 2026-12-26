import assert from "node:assert/strict";

// Startup and runtime failures share one published state. A failure can
// precede a frame, and the optional display text is not its discriminator.
export function assertNoPlayerFailure(fatal) {
  if (fatal != null) {
    throw new Error("Arcweft player failed", { cause: fatal });
  }
}

export async function assertPlayerHealthy(page) {
  assertNoPlayerFailure(await page.evaluate(() => window.__arcweftFatal));
}

// A cold Wasm module and its WebGPU pipelines can take longer to start than
// a single interaction. Report a player error as soon as it is published.
export async function waitForPlayerStartup(page) {
  await page.waitForFunction(
    () => window.__arcweftFatal || document.querySelector("#arcweft-canvas")?.dataset.arcweftReady === "true",
    null,
    { timeout: 120_000 },
  );
  await assertPlayerHealthy(page);
}

// With WebGPU the headless desktop compositor can deliver a solid black
// screenshot after a successful presentation. Read the actual canvas pixels.
export async function readPlayerCanvas(page) {
  const url = await page.locator("#arcweft-canvas").evaluate(canvas => {
    const rect = canvas.getBoundingClientRect();
    if (!canvas.width || !canvas.height || !rect.width || !rect.height ||
        !canvas.checkVisibility({ opacityProperty: true, visibilityProperty: true })) {
      throw new Error("the player canvas has no visible surface");
    }
    if (rect.left < 0 || rect.top < 0 || rect.right > innerWidth || rect.bottom > innerHeight) {
      throw new Error("the player canvas does not fit in the viewport");
    }
    return canvas.toDataURL("image/png");
  });
  const prefix = "data:image/png;base64,";
  assert.ok(url.startsWith(prefix), "expected a PNG from the WebGPU canvas");
  return Buffer.from(url.slice(prefix.length), "base64");
}
