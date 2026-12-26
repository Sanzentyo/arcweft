import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join, normalize } from "node:path";
import { collectConsoleErrors, staticPath, webRoot as root, withPlayerBrowser } from "./player-server.mjs";
import { assertPlayerHealthy, readPlayerCanvas, waitForPlayerStartup } from "./player-canvas.mjs";
import { advanceLogicalClockSteps, installManualLogicalClock } from "./manual-logical-clock.mjs";

// Drives deterministic prepared-text checkpoints through the browser player.

const sample = process.env.ARW_TEXT_PARITY_SAMPLE ?? "native-style-parity";
const outputDir = process.env.ARW_TEXT_PARITY_DIR ??
  normalize(join(root, "..", "target", "native-style-parity"));
const checkpoints = (process.env.ARW_TEXT_PARITY_CHECKPOINTS ?? "default,compact")
  .split(",")
  .map((name) => name.trim())
  .filter(Boolean);
const bundleUrl = process.env.ARW_TEXT_PARITY_BUNDLE_URL ??
  "./local/native-style-parity.awfb";
const fontUrl = process.env.ARW_TEXT_PARITY_FONT_URL ??
  "./assets/arcweft-demo.ttf";
const additionalFontUrls = (
  process.env.ARW_TEXT_PARITY_ADDITIONAL_FONT_URLS ??
    "./assets/noto-sans-jp-native-style-parity.ttf"
)
  .split(",")
  .map((url) => url.trim())
  .filter(Boolean);
const defaultVisualTimeMillis = Number.parseInt(
  process.env.ARW_TEXT_PARITY_VISUAL_TIME_MILLIS ?? "9000",
  10,
);
const visualTimes = assignmentMap(
  process.env.ARW_TEXT_PARITY_VISUAL_TIMES,
  (value) => Number.parseInt(value, 10),
);
const advanceCounts = assignmentMap(
  process.env.ARW_TEXT_PARITY_ADVANCE_COUNTS,
  (value) => Number.parseInt(value, 10),
);
const globalRequiredText = splitValues(
  process.env.ARW_TEXT_PARITY_REQUIRED_TEXT ?? "DSL-styled text|wave motion",
  "|",
);
const requiredTextByCheckpoint = assignmentMap(
  process.env.ARW_TEXT_PARITY_REQUIRED_TEXT_BY_CHECKPOINT,
  (value) => splitValues(value, "|"),
  ";",
);
const minimumTextCount = Number.parseInt(
  process.env.ARW_TEXT_PARITY_MIN_TEXT_COUNT ?? "2",
  10,
);
const expectedImageCount = Number.parseInt(
  process.env.ARW_TEXT_PARITY_IMAGE_COUNT ?? "0",
  10,
);

function splitValues(value, separator) {
  return value.split(separator).map((item) => item.trim()).filter(Boolean);
}

function assignmentMap(raw, parseValue, separator = ",") {
  const values = new Map();
  for (const assignment of splitValues(raw ?? "", separator)) {
    const equals = assignment.indexOf("=");
    expect(equals > 0, `bad checkpoint assignment: ${assignment}`);
    const key = assignment.slice(0, equals).trim();
    const value = parseValue(assignment.slice(equals + 1).trim());
    expect(key.length > 0, `empty checkpoint assignment key: ${assignment}`);
    values.set(key, value);
  }
  return values;
}

function checkpointVisualTime(checkpoint) {
  return visualTimes.get(checkpoint) ?? defaultVisualTimeMillis;
}

function checkpointAdvanceCount(checkpoint) {
  return advanceCounts.get(checkpoint) ?? 0;
}

function checkpointRequiredText(checkpoint) {
  return requiredTextByCheckpoint.get(checkpoint) ?? globalRequiredText;
}

function expect(condition, message) {
  if (!condition) {
    throw new Error(message);
  }
}

async function advanceLogicalClockDuration(page, elapsedMillis) {
  const elapsedSteps = Math.ceil(elapsedMillis / 16);
  const { startTick, captureTick } = await advanceLogicalClockSteps(page, elapsedSteps);
  return {
    quantum_millis: 16,
    activation_tick: startTick,
    capture_tick: captureTick,
    elapsed_steps: elapsedSteps,
    elapsed_millis: elapsedSteps * 16,
  };
}

function checkpointOptions(name) {
  switch (name) {
    case "default":
      return { viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 };
    case "compact":
      return { viewport: { width: 960, height: 540 }, deviceScaleFactor: 1 };
    case "hidpi":
      return { viewport: { width: 640, height: 360 }, deviceScaleFactor: 2 };
    default:
      return { viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 };
  }
}

function frameText(frame) {
  return frame?.text?.map((item) => item.visible_text ?? item.text).join("") ?? "";
}

async function openReady(browser, baseUrl, checkpoint) {
  const options = checkpointOptions(checkpoint);
  const page = await browser.newPage(options);
  const visualTimeMillis = checkpointVisualTime(checkpoint);
  const requiredText = checkpointRequiredText(checkpoint);
  await installManualLogicalClock(page);
  await page.addInitScript(() => {
    document.addEventListener("arcweft-frame-observation", (event) => {
      window.__arcweftTextParityFrameJson = event.detail;
    });
  });
  const errors = collectConsoleErrors(page);
  const search = new URLSearchParams({
    bundle: bundleUrl,
    fonts: [...additionalFontUrls, fontUrl].join(","),
  });
  await page.goto(`${baseUrl}/index.html?${search}`);
  expect(await page.evaluate(() => Boolean(navigator.gpu)), "navigator.gpu is unavailable");
  await waitForPlayerStartup(page);
  await page.waitForFunction(
    () => Boolean(window.__arcweftFatal) ||
      Boolean(window.__arcweftLastFrameObservation?.text?.some((item) =>
        (item.owner?.kind?.kind === "dialogue_view" && item.owner.kind.role === "content")
      )),
    null,
    { timeout: 10_000 },
  );
  await assertPlayerHealthy(page);
  await advanceDialoguePages(page, checkpointAdvanceCount(checkpoint));
  const logicalClock = await advanceLogicalClockDuration(page, visualTimeMillis);
  try {
    await page.waitForFunction(
      ({ requiredText, expectedImageCount }) =>
        Boolean(window.__arcweftFatal) ||
        (Boolean(window.__arcweftLastObservation?.dialogue) &&
        window.__arcweftLastFrameObservation?.image_count === expectedImageCount &&
        (() => {
          const frame = window.__arcweftLastFrameObservation;
          const text = frame?.text
            ?.map((item) => item.visible_text ?? item.text)
            .join("") ?? "";
          return requiredText.every((token) => text.includes(token));
        })()),
      { requiredText, expectedImageCount },
      { timeout: 10_000 },
    );
    await assertPlayerHealthy(page);
  } catch (error) {
    const state = await page.evaluate(() => ({
      fatal: window.__arcweftFatal ?? null,
      observation: window.__arcweftLastObservation ?? null,
      frameObservation: window.__arcweftLastFrameObservation ?? null,
    }));
    throw new Error(
      `${error.message}\nconsoleErrors=${JSON.stringify(errors, null, 2)}\nstate=${JSON.stringify(state, null, 2)}`,
    );
  }
  return { page, errors, logicalClock };
}

async function advanceDialoguePages(page, count) {
  if (count > 0) {
    await page.locator("#arcweft-canvas").focus();
  }
  for (let index = 0; index < count; index += 1) {
    const before = await page.evaluate(() => {
      const item = window.__arcweftLastFrameObservation?.text?.find((candidate) =>
        (candidate.owner?.kind?.kind === "dialogue_view" && candidate.owner.kind.role === "content")
      );
      return item
        ? {
          identity: {
            owner: item.owner.kind,
            stage: item.text_context?.context?.frame?.stage_index,
            page: item.text_context?.context?.frame?.page_index,
          },
          allGlyphsVisible: item.visible_glyph_count === item.glyph_count,
        }
        : null;
    });
    expect(before, `missing dialogue body before advance ${index + 1}`);
    if (!before.allGlyphsVisible) {
      await page.keyboard.press("Enter");
      await advanceLogicalClockSteps(page, 1);
      await page.waitForFunction(
        (identity) => Boolean(window.__arcweftFatal) ||
          window.__arcweftLastFrameObservation?.text?.some((item) =>
            item.owner?.kind?.kind === "dialogue_view" && item.owner.kind.role === "content" &&
            item.owner.kind.dialogue === identity.owner.dialogue &&
            item.owner.kind.entry === identity.owner.entry &&
            item.owner.kind.mount === identity.owner.mount &&
            item.text_context?.context?.frame?.stage_index === identity.stage &&
            item.text_context?.context?.frame?.page_index === identity.page &&
            item.visible_glyph_count === item.glyph_count
          ),
        before.identity,
        { timeout: 2_000 },
      );
      await assertPlayerHealthy(page);
    }
    await page.keyboard.press("Enter");
    await advanceLogicalClockSteps(page, 1);
    await page.waitForFunction(
      (identity) => Boolean(window.__arcweftFatal) ||
        window.__arcweftLastFrameObservation?.text?.some((item) =>
          (item.owner?.kind?.kind === "dialogue_view" && item.owner.kind.role === "content") && (item.owner.kind.dialogue !== identity.owner.dialogue || item.owner.kind.entry !== identity.owner.entry || item.owner.kind.mount !== identity.owner.mount || item.text_context?.context?.frame?.stage_index !== identity.stage || item.text_context?.context?.frame?.page_index !== identity.page)
        ),
      before.identity,
      { timeout: 2_000 },
    );
    await assertPlayerHealthy(page);
  }
}

async function assertCanvasOnlySample(page, checkpoint) {
  expect(await page.locator("canvas#arcweft-canvas").isVisible(), "canvas is not visible");
  expect(
    await page.locator("button:not(#arcweft-resume-audio)").count() === 0,
    "DOM game button renderer is present",
  );
  expect(
    await page.locator("button#arcweft-resume-audio[type=button]").count() === 1,
    "browser audio activation button differs from the player shell",
  );
  const domGameText = await page
    .locator("[data-arcweft-speaker], [data-arcweft-dialogue], [data-arcweft-choice]")
    .count();
  expect(domGameText === 0, "DOM game text renderer is present");
  const frame = await page.evaluate(() => window.__arcweftLastFrameObservation);
  expect(frame?.schema_version === "arcweft.web_frame_observation.v1", "bad frame schema");
  expect(
    frame.image_count === expectedImageCount,
    `expected ${expectedImageCount} image assets, got ${frame.image_count}`,
  );
  expect(
    frame.text_count >= minimumTextCount,
    `expected canonical prepared text evidence, got ${frame.text_count}`,
  );
  const text = frameText(frame);
  for (const token of checkpointRequiredText(checkpoint)) {
    expect(text.includes(token), `missing ${JSON.stringify(token)} for ${checkpoint}`);
  }
  const paragraph = frame.text?.find((item) =>
    (item.owner?.kind?.kind === "dialogue_view" && item.owner.kind.role === "content")
  );
  expect(paragraph?.lines?.length > 0, `missing prepared text lines for ${checkpoint}`);
  expect(paragraph?.runs?.length > 0, `missing prepared text runs for ${checkpoint}`);
  expect(paragraph?.glyphs?.length > 0, `missing prepared text glyphs for ${checkpoint}`);
  expect(paragraph?.text_context?.kind === "display_stage", `missing admitted display context for ${checkpoint}`);
  expect(validPaintedBounds(paragraph?.painted_bounds), `missing painted text extent for ${checkpoint}`);
  expect(
    paragraph.glyphs.every((glyph) =>
      Number.isInteger(glyph.source_start) &&
      Number.isInteger(glyph.source_end) &&
      glyph.bounds &&
      glyph.ink_bounds &&
      validPaintedBounds(glyph.painted_bounds) &&
      validPaintedBounds(glyph.painted_visual_bounds) &&
      typeof glyph.visible === "boolean" &&
      glyph.rgba?.length === 4 &&
      glyph.transform?.matrix_milli?.length === 4 &&
      glyph.transform?.translate_milli?.length === 2
    ),
    `bad canonical prepared glyph evidence for ${checkpoint}`,
  );
  expect(
    paragraph.runs.every((run) =>
      run.style?.rgba?.length === 4 &&
      run.style?.font_families?.length > 0 &&
      (run.glyph_start === run.glyph_end || validPaintedBounds(run.painted_bounds)) &&
      typeof run.style?.writing_mode === "string"
    ),
    `bad canonical prepared run evidence for ${checkpoint}`,
  );
  assertParagraphFits(paragraph, frame.viewport, checkpoint);
  expect(paragraph.lines.every((line) => line.glyph_start === line.glyph_end || validPaintedBounds(line.painted_bounds)), `missing painted line extent for ${checkpoint}`);
  expect(paragraph.ruby.every((ruby) => ruby.glyph_count === 0 || (validPaintedBounds(ruby.painted_base_bounds) && validPaintedBounds(ruby.painted_annotation_bounds))), `missing painted ruby extent for ${checkpoint}`);
}

function assertParagraphFits(paragraph, viewport, checkpoint) {
  // A glyph can be reported as revealed even when its line is clipped.
  // Check the logical line boxes independently of effects, italics and ruby.
  // Side bearings can move the inline edge by a fraction of a device pixel.
  const scale = viewport.scale_factor_milli / 1_000;
  expect(scale > 0, "missing text viewport scale");
  const pixel = 1_000 / scale;
  const lines = paragraph.lines.filter(line => line.glyph_start !== line.glyph_end);
  for (const line of lines) {
    const horizontal = line.writing_mode === "horizontal_tb";
    const x = line.bounds.x_milli - paragraph.bounds.x_milli;
    const y = line.bounds.y_milli - paragraph.bounds.y_milli;
    const overflowX = Math.max(-x, x + line.bounds.width_milli - paragraph.bounds.width_milli);
    const overflowY = Math.max(-y, y + line.bounds.height_milli - paragraph.bounds.height_milli);
    const [inline, block] = horizontal ? [overflowX, overflowY] : [overflowY, overflowX];
    expect(block <= 0 && inline < pixel,
      `line at byte ${line.source_start} overflows the dialogue content area for ${checkpoint}`);
  }
  for (const ruby of paragraph.ruby) {
    if (!ruby.glyph_count) continue;
    expect(lines.every(line => !intersects(line.bounds, ruby.ruby_bounds)),
      `ruby at byte ${ruby.base_start} overlaps body text for ${checkpoint}`);
  }
}

function intersects(a, b) {
  return a.x_milli < b.x_milli + b.width_milli &&
    b.x_milli < a.x_milli + a.width_milli &&
    a.y_milli < b.y_milli + b.height_milli &&
    b.y_milli < a.y_milli + a.height_milli;
}

function validPaintedBounds(bounds) {
  return Boolean(bounds) &&
    ["x_milli", "y_milli", "width_milli", "height_milli"].every((field) => Number.isSafeInteger(bounds[field])) &&
    bounds.width_milli >= 0 && bounds.height_milli >= 0;
}

async function fontFingerprint(url) {
  const fullPath = staticPath(url);
  expect(fullPath, `font path is outside served fixture root: ${url}`);
  const bytes = await readFile(fullPath);
  return {
    url,
    path: fullPath,
    byte_len: bytes.byteLength,
    fnv1a64: fnv1a64(bytes),
  };
}

function fnv1a64(bytes) {
  let hash = 0xcbf29ce484222325n;
  const prime = 0x00000100000001b3n;
  const mask = 0xffffffffffffffffn;
  for (const byte of bytes) {
    hash ^= BigInt(byte);
    hash = (hash * prime) & mask;
  }
  return hash.toString(16).padStart(16, "0");
}

async function main() {
  await mkdir(outputDir, { recursive: true });
  const fonts = await Promise.all([...additionalFontUrls, fontUrl].map(fontFingerprint));
  await withPlayerBrowser(async (browser, baseUrl) => {
    for (const checkpoint of checkpoints) {
      const { page, errors, logicalClock } = await openReady(browser, baseUrl, checkpoint);
      try {
        await assertCanvasOnlySample(page, checkpoint);
        expect(errors.length === 0, `console errors: ${errors.join("\n")}`);
        const frameJson = await page.evaluate(() => window.__arcweftTextParityFrameJson.trim());
        const frame = JSON.parse(frameJson);
        expect(Array.isArray(frame.text) && frame.text.length === frame.text_count,
          `inconsistent text observation for ${checkpoint}`);
        const captureMetadata = {
          checkpoint,
          visual_time_millis: checkpointVisualTime(checkpoint),
          logical_clock: logicalClock,
          execution_path: {
            layout: "web-player-scene",
            raster: "web-shared-wgpu-canvas",
          },
          fonts,
        };
        // Preserve the Rust report's numeric tokens when adding capture metadata.
        const metadataJson = JSON.stringify(captureMetadata, null, 2);
        await writeFile(
          join(outputDir, `web-${checkpoint}.frame.json`),
          `${frameJson.slice(0, -1)},${metadataJson.slice(1)}\n`,
        );
        await writeFile(join(outputDir, `web-${checkpoint}.png`), await readPlayerCanvas(page));
        console.log(JSON.stringify({
          sample,
          checkpoint,
          advanceCount: checkpointAdvanceCount(checkpoint),
          textCount: frame.text_count,
          choiceCount: frame.choice_count,
          imageCount: frame.image_count,
          visualTimeMillis: checkpointVisualTime(checkpoint),
          fontHashes: fonts.map((font) => font.fnv1a64),
        }));
      } finally {
        await page.close();
      }
    }
  });
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
