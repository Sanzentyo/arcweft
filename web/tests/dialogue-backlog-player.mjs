import assert from "node:assert/strict";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { advanceLogicalClockSteps, installManualLogicalClock } from "./manual-logical-clock.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const out = process.argv[2];
const prefix = "std.player.dialogue_backlog.";
const mime = new Map([
  [".css", "text/css"], [".html", "text/html"], [".js", "text/javascript"],
  [".ttf", "font/ttf"], [".wasm", "application/wasm"],
]);
const server = createServer(async (request, response) => {
  const url = new URL(request.url, "http://127.0.0.1");
  const path = resolve(root, "." + decodeURIComponent(url.pathname));
  if (url.pathname === "/favicon.ico") return response.writeHead(204).end();
  if (!path.startsWith(resolve(root) + sep)) return response.writeHead(403).end();
  try {
    const body = await readFile(path);
    response.writeHead(200, { "content-type": mime.get(extname(path)) ?? "application/octet-stream" }).end(body);
  } catch {
    response.writeHead(404).end();
  }
});
await new Promise((ready) => server.listen(0, "127.0.0.1", ready));
let browser;
try {
  const args = ["--enable-unsafe-webgpu"];
  if (process.platform === "win32") args.push("--use-angle=d3d11");
  browser = await chromium.launch({ channel: "chrome", headless: true, args });
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => { if (message.type() === "error") errors.push(message.text()); });
  await installManualLogicalClock(page);
  await page.goto(`http://127.0.0.1:${server.address().port}/index.html?bundle=/modern-feedback-view.awfb`);
  const canvas = page.locator("#arcweft-canvas");
  const frame = () => page.evaluate(() => ({
    fatal: window.__arcweftFatal?.message,
    tick: window.__arcweftLastObservation?.logical_tick,
    text: window.__arcweftLastFrameObservation?.text?.map(({ text, visible_text, owner }) => ({
      text, visible: visible_text, id: owner?.semantic_id, bounds: owner?.object_bounds,
    })),
  }));
  const waitText = async (text, visible = true) => {
    await page.waitForFunction(([t, expected]) => window.__arcweftFatal ||
      ((window.__arcweftLastFrameObservation?.text?.some((item) => item.text.includes(t)) ?? false) === expected),
      [text, visible], { timeout: 30_000 });
    assert.equal((await frame()).fatal, undefined);
  };
  const click = async (label) => {
    const f = await frame();
    const item = f.text.find((item) => item.text.trim() === label && item.bounds);
    assert.ok(item, JSON.stringify(f));
    const canvasBox = await canvas.boundingBox();
    const { x_milli, y_milli, width_milli, height_milli } = item.bounds;
    await page.mouse.click(canvasBox.x + (x_milli + width_milli / 2) / 1000,
      canvasBox.y + (y_milli + height_milli / 2) / 1000);
  };
  const advanceToControl = async (label) => {
    for (let index = 0; index < 10; index++) {
      if ((await frame()).text.some((item) => item.text === label)) return;
      await page.keyboard.press("Enter");
      await advanceLogicalClockSteps(page, 1);
    }
    await waitText(label);
  };
  await waitText("Backlog");
  await click("Backlog");
  await waitText("No dialogue has been shown yet.");
  await page.keyboard.press("Escape");
  await waitText("Dialogue backlog", false);
  await click("Start feedback");
  await advanceLogicalClockSteps(page, 6);
  await waitText("Let’s save a product idea.");
  const dialogue = (f) => f.text.find((t) => t.text.includes("Let’s save a product idea."));
  const before = await frame();
  const shown = dialogue(before).visible;
  assert.ok(shown.trim().length > 0 && shown.length < dialogue(before).text.length, JSON.stringify(before));
  await page.keyboard.press("F2");
  await waitText("Dialogue backlog");
  const modal = await frame();
  const row = modal.text.find((t) => t.id?.startsWith(prefix + "occurrence_") && t.id.endsWith("_body"));
  assert.equal(row?.text.trim(), shown.trim(), JSON.stringify(modal));
  assert.equal(modal.tick, before.tick);
  assert.ok(modal.text.every((t) => t.id?.startsWith(prefix)), JSON.stringify(modal));
  await page.mouse.click(80, 80);
  await page.keyboard.press("Backspace");
  await page.mouse.wheel(0, 400);
  await page.evaluate(() => window.__arcweftGrantLogicalClockSteps(100));
  await page.waitForFunction(() => window.__arcweftRemainingLogicalClockSteps() === 0);
  const paused = await frame();
  assert.deepEqual(paused, modal);
  if (out) {
    await mkdir(out, { recursive: true });
    await canvas.screenshot({ path: join(out, "web-backlog.png") });
  }
  await click("Close");
  await waitText("Dialogue backlog", false);
  const closed = await frame();
  assert.equal(closed.tick, before.tick);
  assert.equal(dialogue(closed).visible, shown);
  await advanceLogicalClockSteps(page, 6);
  const resumed = await frame();
  assert.ok(dialogue(resumed).visible.length > shown.length);
  await advanceToControl("Continue");
  await click("Continue");
  await advanceLogicalClockSteps(page, 10);
  await page.keyboard.press("F2");
  await waitText("Dialogue backlog");
  const history = await frame();
  const historyRows = history.text.filter((t) => t.id?.startsWith(prefix + "occurrence_") && t.id.endsWith("_body"));
  assert.ok(historyRows.length >= 2, JSON.stringify(history));
  assert.ok(historyRows[0].text.includes("Enter your name, then press Continue."));
  assert.ok(historyRows.at(-1).text.trim().startsWith("We"));
  if (out) await canvas.screenshot({ path: join(out, "web-backlog-history.png") });

  await click("Close");
  await waitText("Dialogue backlog", false);
  await advanceToControl("Send brief");
  await click("Send brief");
  await advanceLogicalClockSteps(page, 4);
  await advanceToControl("Back to menu");
  await click("Back to menu");
  await advanceLogicalClockSteps(page, 4);
  await click("Start feedback");
  await advanceLogicalClockSteps(page, 6);
  await advanceToControl("Continue");
  await click("Continue");
  await advanceLogicalClockSteps(page, 6);
  await advanceToControl("Send brief");
  await page.keyboard.press("F2");
  await waitText("Dialogue backlog");
  const oldest = prefix + "occurrence_0_body";
  const waitOccurrence = async (present) => {
    await page.waitForFunction(([id, expected]) => window.__arcweftFatal ||
      (window.__arcweftLastFrameObservation?.text?.some((item) => item.owner?.semantic_id === id) ?? false) === expected,
      [oldest, present], { timeout: 10_000 });
    assert.equal((await frame()).fatal, undefined);
  };
  await waitOccurrence(false);
  await click("Earlier");
  await waitOccurrence(true);
  const earlier = await frame();
  await click("Later");
  await waitOccurrence(false);

  assert.deepEqual(errors, []);
  const evidence = { before, modal, paused, closed, resumed, history, earlier };
  if (out) await writeFile(join(out, "web-backlog.json"), JSON.stringify(evidence, null, 2));
  console.log(JSON.stringify({ before: before.tick, paused: paused.tick, closed: closed.tick, resumed: resumed.tick, shown, resumedText: dialogue(resumed).visible }));
} finally {
  await browser?.close();
  await new Promise((closed) => server.close(closed));
}
