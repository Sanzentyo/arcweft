import assert from "node:assert/strict";
import { createReadStream } from "node:fs";
import { stat } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, isAbsolute, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { advanceLogicalClockSteps } from "./manual-logical-clock.mjs";

const web = fileURLToPath(new URL("../", import.meta.url));
const mediaTypes = new Map([
  [".css", "text/css"], [".html", "text/html"], [".js", "text/javascript"],
  [".ttf", "font/ttf"], [".wasm", "application/wasm"],
]);

export async function serveRetainedSurface(bundle, module) {
  const server = createServer(async (request, response) => {
    try {
      const path = decodeURIComponent(new URL(request.url, "http://localhost").pathname);
      if (path === "/favicon.ico") return response.writeHead(204).end();
      const isModule = path.startsWith("/pkg/");
      const root = isModule ? module : web;
      const file = path === "/frame-test.awfb" ? bundle : resolve(root, "." + (isModule ? path.slice(4) : path));
      const inside = relative(root, file);
      if (file !== bundle && (isAbsolute(inside) || inside === ".." || inside.startsWith(".." + sep))) {
        return response.writeHead(403).end();
      }
      const info = await stat(file);
      if (!info.isFile()) return response.writeHead(404).end();
      response.writeHead(200, {
        "content-type": mediaTypes.get(extname(file)) ?? "application/octet-stream",
        "content-length": info.size,
      });
      const stream = createReadStream(file);
      stream.on("error", () => response.destroy());
      response.on("close", () => stream.destroy());
      stream.pipe(response);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise((ready, reject) => server.listen(0, "127.0.0.1", ready).once("error", reject));
  return {
    url: `http://127.0.0.1:${server.address().port}/index.html?bundle=/frame-test.awfb`,
    close: () => new Promise((closed) => server.close(closed)),
  };
}

export const retainedSurfaceBrowserArgs = ["--enable-unsafe-webgpu"];
if (process.platform === "win32") retainedSurfaceBrowserArgs.push("--use-angle=d3d11");

export function launchRetainedSurfaceBrowser() {
  return chromium.launch({ channel: "chrome", headless: true, args: retainedSurfaceBrowserArgs });
}

// The first tick may exhaust its instruction budget before either image
// appears. Use the same logical prelude for pixel checks and measurements.
export async function primeRetainedSurface(page) {
  await advanceLogicalClockSteps(page, 8);
  const images = await page.evaluate(() =>
    window.__arcweftLastFrameObservation?.images.map(image => image.authored_id) ?? []);
  assert.equal(images.length, 2, "expected background and foreground images");
  assert.notEqual(images[0], images[1], "foreground must have a distinct identity");
  assert.ok(images.includes("image.background"), "fixture must have a visible background");
}
