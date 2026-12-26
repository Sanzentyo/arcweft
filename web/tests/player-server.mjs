import { createReadStream } from "node:fs";
import { stat } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, isAbsolute, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";

export const webRoot = fileURLToPath(new URL("../", import.meta.url));

const contentTypes = new Map([
  [".css", "text/css; charset=utf-8"],
  [".gif", "image/gif"],
  [".html", "text/html; charset=utf-8"],
  [".js", "text/javascript; charset=utf-8"],
  [".json", "application/json; charset=utf-8"],
  [".mjs", "text/javascript; charset=utf-8"],
  [".otf", "font/otf"],
  [".png", "image/png"],
  [".ttf", "font/ttf"],
  [".wasm", "application/wasm"],
  [".webp", "image/webp"],
  [".woff", "font/woff"],
  [".woff2", "font/woff2"],
]);

function requestPath(url) {
  try {
    const pathname = decodeURIComponent(new URL(url, "http://127.0.0.1").pathname);
    return pathname.startsWith("/") && !pathname.includes("\0") ? pathname : null;
  } catch {
    return null;
  }
}

function underWebRoot(pathname) {
  const file = resolve(webRoot, "." + pathname);
  const local = relative(webRoot, file);
  return local === ".." || local.startsWith(".." + sep) || isAbsolute(local) ? null : file;
}

// Fingerprint exactly the file served for a project font URL.
export function staticPath(url) {
  const pathname = requestPath(url);
  return pathname && underWebRoot(pathname);
}

async function serve(request, response, { index = "index.html", pages, files }) {
  const pathname = requestPath(request.url);
  if (!pathname) return response.writeHead(400).end();
  if (pathname === "/favicon.ico") return response.writeHead(204).end();
  if (pages?.has(pathname)) {
    return response.writeHead(200, { "content-type": contentTypes.get(".html") }).end(pages.get(pathname));
  }

  const file = files?.get(pathname) ?? underWebRoot(pathname === "/" ? "/" + index : pathname);
  if (!file) return response.writeHead(403).end();
  const info = await stat(file).catch(() => null);
  if (!info?.isFile()) return response.writeHead(404).end();
  if (response.destroyed) return;
  response.writeHead(200, {
    "content-type": contentTypes.get(extname(file).toLowerCase()) ?? "application/octet-stream",
    "content-length": info.size,
  });
  const body = createReadStream(file);
  body.on("error", (error) => response.destroy(error));
  response.on("close", () => body.destroy());
  body.pipe(response);
}

export async function withPlayerServer(run, options = {}) {
  const server = createServer((request, response) => {
    serve(request, response, options).catch((error) => response.destroy(error));
  });
  await new Promise((ready, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", ready);
  });
  try {
    return await run("http://127.0.0.1:" + server.address().port);
  } finally {
    await new Promise((closed, reject) => {
      server.close((error) => error ? reject(error) : closed());
      server.closeAllConnections();
    });
  }
}

function webGpuLaunch() {
  const args = ["--enable-unsafe-webgpu"];
  if (process.platform === "win32") args.push("--use-angle=d3d11");
  return { channel: process.env.ARW_PLAYWRIGHT_CHANNEL || "chrome", headless: true, args };
}

export async function withPlayerBrowser(run, { launch = webGpuLaunch(), ...options } = {}) {
  const browser = await chromium.launch(launch);
  try {
    return await withPlayerServer((baseUrl) => run(browser, baseUrl), options);
  } finally {
    await browser.close();
  }
}

export function collectConsoleErrors(page) {
  const errors = [];
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  page.on("pageerror", (error) => errors.push(error.message));
  return errors;
}
