import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFile, mkdir, realpath, stat, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { chromium } from "playwright";
import { assertNoPlayerFailure } from "../tests/player-canvas.mjs";
import { advanceLogicalClockSteps, installManualLogicalClock } from "../tests/manual-logical-clock.mjs";

const mime = new Map([
  [".css", "text/css"], [".html", "text/html"], [".js", "text/javascript"],
  [".ttf", "font/ttf"], [".wasm", "application/wasm"],
]);
const root = await realpath(fileURLToPath(new URL("../", import.meta.url)));
const canvasSelector = "#arcweft-canvas";
const tickMillis = 16;

async function startServer(bundle) {
  const server = createServer(async (request, response) => {
    try {
      const pathname = decodeURIComponent(new URL(request.url, "http://localhost").pathname);
      if (pathname === "/favicon.ico") {
        response.writeHead(204).end();
        return;
      }
      const file = pathname === "/capture.awfb" ? bundle : await realpath(resolve(root, `.${pathname}`));
      const rel = relative(root, file);
      if (pathname !== "/capture.awfb" && (isAbsolute(rel) || rel === ".." || rel.startsWith(`..${sep}`))) {
        response.writeHead(403).end();
        return;
      }
      const bytes = await readFile(file);
      response.writeHead(200, { "content-type": mime.get(extname(file)) ?? "application/octet-stream" });
      response.end(bytes);
    } catch (error) {
      response.writeHead(error.code === "ENOENT" ? 404 : 500).end();
    }
  });
  await new Promise((accept, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", accept);
  });
  return server;
}

async function readState(page) {
  const state = await page.evaluate(() => ({
    fatal: window.__arcweftFatal,
    tick: window.__arcweftLastObservation?.logical_tick,
    images: window.__arcweftLastFrameObservation?.images?.map((image) => ({
      id: image.authored_id, opacity_milli: image.opacity_milli,
    })),
    text: window.__arcweftLastFrameObservation?.text?.map((item) => ({
      text: item.text,
      target: item.owner?.semantic_id,
      bounds: item.owner?.object_bounds,
    })),
  }));
  assertNoPlayerFailure(state.fatal);
  if (!state.text) throw new Error("The player has no prepared frame");
  return state;
}

function findTarget(state, target) {
  return state.text.find((item) =>
    item.bounds && (item.target === target || item.target?.endsWith(`.${target}`))
  );
}

async function pointerPosition(page, state, target, [x, y]) {
  const item = findTarget(state, target);
  if (!item) throw new Error(`Target ${target} is not visible. Visible targets: ${state.text.map(({ target }) => target).filter(Boolean).join(", ")}`);
  const canvas = await page.locator(canvasSelector).boundingBox();
  const { x_milli, y_milli, width_milli, height_milli } = item.bounds;
  return [canvas.x + (x_milli + width_milli * x) / 1000, canvas.y + (y_milli + height_milli * y) / 1000];
}

async function perform(page, action, frame, frames) {
  switch (action.op) {
    case "seek": {
      await page.locator(canvasSelector).focus();
      for (let count = 0; count <= action.max_presses; count++) {
        if (findTarget(await readState(page), action.target)) return;
        if (count === action.max_presses) break;
        await page.keyboard.press("Enter");
        await advanceLogicalClockSteps(page, 1);
      }
      throw new Error(`Target ${action.target} did not appear within ${action.max_presses} advances`);
    }
    case "move": {
      const progress = frames === 1 ? 1 : frame / (frames - 1);
      const point = action.from.map((start, axis) => start + progress * (action.to[axis] - start));
      await page.mouse.move(...await pointerPosition(page, await readState(page), action.target, point));
      return;
    }
    case "click":
      await page.mouse.click(...await pointerPosition(page, await readState(page), action.target, action.at ?? [0.5, 0.5]));
      return;
    case "down": await page.mouse.down(); return;
    case "up": await page.mouse.up(); return;
    case "key": await page.keyboard.press(action.key); return;
    case "type": await page.keyboard.type(action.text); return;
    case "expect_text":
    case "expect_no_text": {
      const state = await readState(page);
      const items = action.target ? [findTarget(state, action.target)] : state.text;
      const found = items.some((item) => item?.text.includes(action.text));
      const expected = action.op === "expect_text";
      if (found !== expected) {
        const reason = expected ? "Missing rendered text" : "Unexpected rendered text";
        throw new Error(`${reason} ${JSON.stringify(action.text)}${action.target ? ` in ${action.target}` : ""}`);
      }
      return;
    }
    case "expect_image": {
      const state = await readState(page);
      if (!state.images?.some(({ id, opacity_milli }) => id === action.id && opacity_milli === action.opacity_milli)) {
        throw new Error(`Expected rendered image ${action.id} at opacity ${action.opacity_milli}/1000`);
      }
      return;
    }
    default: throw new Error(`Unknown operation ${action.op}`);
  }
}

const { values } = parseArgs({ options: {
  plan: { type: "string" }, bundle: { type: "string" }, out: { type: "string" },
  fps: { type: "string", default: "24" }, ffmpeg: { type: "string", default: "ffmpeg" },
  channel: { type: "string", default: "chrome" }, help: { type: "boolean" },
} });
if (values.help) {
  console.log("node web/tools/record-player.mjs --plan timeline.json --bundle game.awfb --out new-directory [--fps 24] [--ffmpeg executable] [--channel chrome]");
  process.exit(0);
}
if (!values.plan || !values.bundle || !values.out) throw new Error("Specify --plan, --bundle and --out");
const fps = Number(values.fps);
if (!Number.isSafeInteger(fps) || fps < 1 || fps > 60) throw new Error("--fps must be an integer from 1 to 60");
const plan = JSON.parse(await readFile(values.plan, "utf8"));
const { width, height, clips } = plan;
if (![width, height].every((value) => Number.isSafeInteger(value) && value > 0 && value % 2 === 0)) {
  throw new Error("The recording size must contain positive, even pixel dimensions");
}
if (!Array.isArray(clips) || clips.length === 0 || !clips.every(({ frames }) => Number.isSafeInteger(frames) && frames > 0)) {
  throw new Error("The recording needs clips with positive integer frame counts");
}
const bundle = await realpath(values.bundle);
if (!(await stat(bundle)).isFile()) throw new Error("--bundle must identify an AWFB file");
const ffmpegVersion = spawnSync(values.ffmpeg, ["-version"], { stdio: "ignore" });
if (ffmpegVersion.status !== 0) throw new Error("FFmpeg could not start. Specify its executable with --ffmpeg", { cause: ffmpegVersion.error });
const output = resolve(values.out);
await mkdir(output);

const server = await startServer(bundle);
const checkpoints = [];
let browser;
let index = 0;
try {
  const args = ["--enable-unsafe-webgpu"];
  if (process.platform === "win32") args.push("--use-angle=d3d11");
  browser = await chromium.launch({ channel: values.channel, headless: true, args });
  const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 1 });
  const cdp = await page.context().newCDPSession(page);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => { if (message.type() === "error") errors.push(message.text()); });
  await installManualLogicalClock(page);
  const query = new URLSearchParams({ bundle: "/capture.awfb", fonts: (plan.fonts ?? ["/assets/arcweft-demo.ttf"]).join(",") });
  await page.goto(`http://127.0.0.1:${server.address().port}/index.html?${query}`);
  await page.waitForFunction(() => window.__arcweftFatal || window.__arcweftLastFrameObservation, null, { timeout: 30_000 });
  await readState(page);
  const captureBounds = await page.locator(canvasSelector).boundingBox();
  if (!captureBounds || captureBounds.width !== width || captureBounds.height !== height) {
    throw new Error("Canvas dimensions differ from the recording dimensions");
  }
  for (const { label, frames, actions = [] } of clips) {
    const assertions = actions.filter(({ op }) => op.startsWith("expect_"));
    const inputs = actions.filter(({ op }) => !op.startsWith("expect_"));
    for (let local = 0; local < frames; local++, index++) {
      const previous = Math.round(index * 1000 / (fps * tickMillis));
      const next = Math.round((index + 1) * 1000 / (fps * tickMillis));
      for (const action of inputs) {
        if (local === 0 || action.op === "move") await perform(page, action, local, frames);
      }
      await advanceLogicalClockSteps(page, next - previous);
      if (local === 0) {
        for (const action of assertions) await perform(page, action, local, frames);
      }
      if (errors.length) throw new Error(errors.join("\n"));
      const state = await readState(page);
      const path = join(output, `frame-${String(index).padStart(5, "0")}.png`);
      const { data } = await cdp.send("Page.captureScreenshot", {
        format: "png", clip: { ...captureBounds, scale: 1 },
      });
      const png = Buffer.from(data, "base64");
      await writeFile(path, png);
      if (local === 0 || local === frames - 1) {
        checkpoints.push({ label, frame: index, logical_tick: state.tick, png_sha256: createHash("sha256").update(png).digest("hex"), text: state.text, images: state.images });
      }
    }
    console.log(`${label ?? "Clip"} · ${index} frames captured`);
  }
} finally {
  try {
    await browser?.close();
  } finally {
    await new Promise((accept) => server.close(accept));
  }
}

const video = join(output, "preview.mp4");
const result = spawnSync(values.ffmpeg, [
  "-n", "-hide_banner", "-loglevel", "error", "-framerate", String(fps), "-start_number", "0",
  "-i", join(output, "frame-%05d.png"), "-frames:v", String(index),
  "-c:v", "libx264", "-pix_fmt", "yuv420p", "-movflags", "+faststart", video,
], { stdio: "inherit" });
if (result.status !== 0) throw new Error("FFmpeg encoding failed", { cause: result.error });
await writeFile(join(output, "capture.json"), JSON.stringify({ width, height, fps, frames: index, checkpoints }, null, 2));
console.log(video);
