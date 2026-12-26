// Compile the documented inputs against the real CLI, including the contexts
// of fragments and the expected diagnosis of negative examples.
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const language = join(root, "docs", "01-language");
const contexts = join(root, "docs", "examples", "contexts");
const read = file => readFileSync(file, "utf8").replaceAll("\r\n", "\n");

function buildCompiler() {
    const build = spawnSync("cargo", [
        "build", "--locked", "-p", "arcweft-cli", "--bin", "arcw",
        "--no-default-features", "--message-format=json-render-diagnostics",
    ], {
        cwd: root, stdio: ["ignore", "pipe", "inherit"], encoding: "utf8",
        windowsHide: true, maxBuffer: 64 * 1024 * 1024,
    });
    if (build.error) throw build.error;
    if (build.status !== 0) throw new Error("Could not build the example compiler");
    for (const line of build.stdout.trim().split("\n")) {
        const item = JSON.parse(line);
        if (item.reason === "compiler-artifact" && item.target.name === "arcw" && item.executable) {
            return item.executable;
        }
    }
    throw new Error("Cargo did not report an arcw executable");
}

function* examples() {
    for (const name of readdirSync(language).filter(name => name.endsWith(".md")).sort()) {
        const lines = read(join(language, name)).split("\n");
        for (let i = 0; i < lines.length; ++i) {
            const header = /^ {0,3}(\x60{3,}|~{3,})(.*)$/.exec(lines[i]);
            if (!header) continue;
            const [, fence, info] = header;
            const end = new RegExp("^ {0,3}" + fence[0] + "{" + fence.length + ",}\\s*$");
            const start = i + 1;
            while (++i < lines.length && !end.test(lines[i])) { /* consume this block */ }
            const [languageName, ...tags] = info.trim().split(/\s+/);
            if (languageName !== "arcw") continue;
            const at = name + ":" + (start + 1);
            if (i === lines.length) throw new Error(at + " has an unclosed example");
            const mode = tags.shift();
            const context = mode === "fragment" || mode === "error" ? tags.shift() : null;
            const expected = mode === "error" ? tags.shift() : null;
            if (!["module", "fragment", "error", "design"].includes(mode) || tags.length ||
                context === undefined || expected === undefined || (context && !/^[a-z][a-z0-9-]*$/.test(context))) {
                throw new Error(at + " needs an example kind from docs/00-overview/code-fences.md");
            }
            yield { at, mode, context, expected, source: lines.slice(start, i).join("\n") };
        }
    }
}

const templates = new Map();
function sourceFor({ context, source }) {
    if (!context || context === "module") return source + "\n";
    if (!templates.has(context)) {
        const template = read(join(contexts, context + ".arcw"));
        const marks = [...template.matchAll(/^([ \t]*)\/\/ @example[ \t]*$/gm)];
        if (marks.length !== 1) throw new Error(context + " needs one example slot");
        const [mark] = marks;
        const before = template.slice(0, mark.index);
        const after = template.slice(mark.index + mark[0].length);
        templates.set(context, body => before +
            body.split("\n").map(line => line ? mark[1] + line : "").join("\n") + after);
    }
    return templates.get(context)(source);
}

function checkArguments(directory, example) {
    const source = sourceFor(example);
    if (example.context === "portrait") {
        const manifest = join(directory, "arcw.toml");
        if (!existsSync(manifest)) {
            mkdirSync(join(directory, "src"));
            cpSync(join(contexts, "portrait.toml"), manifest);
            cpSync(join(root, "samples", "visual-novel-mini", "assets", "alice.awchar"),
                join(directory, "assets", "alice.awchar"), { recursive: true });
        }
        writeFileSync(join(directory, "src", "main.arcw"), source);
        return ["check", "--manifest-path", manifest, "--profile", "main", "--json"];
    }
    const file = join(directory, "example.arcw");
    writeFileSync(file, source);
    return ["compile", file, "--emit", "check", "--json"];
}

function verify(binary, directory, example) {
    const run = spawnSync(binary, checkArguments(directory, example), {
        cwd: root, windowsHide: true, encoding: "utf8", timeout: 120000, maxBuffer: 8 * 1024 * 1024,
    });
    if (run.error) throw run.error;
    let report;
    try {
        report = JSON.parse(run.stdout);
    } catch {
        throw new Error("missing CLI report " + (run.stderr || run.stdout).slice(0, 600));
    }
    const errors = (report.diagnostics ?? []).map(row => row.diagnostic ?? row)
        .filter(diagnostic => diagnostic?.severity === "error");
    if (example.expected) {
        if (run.status > 0 && report.status === "denied" && errors[0]?.code === example.expected) return;
    } else if (run.status === 0 && report.status === "ok" && !errors.length) {
        return;
    }
    const reason = errors[0] ? errors[0].code + " " + errors[0].message : report.status;
    throw new Error("expected " + (example.expected ?? "success") + ", got " + reason);
}

const [, , executable, ...extra] = process.argv;
if (extra.length) throw new Error("Usage: node tools/check-language-examples.mjs [arcw]");
const binary = executable ? resolve(executable) : buildCompiler();
const directory = mkdtempSync(join(tmpdir(), "arcweft-examples-"));
const counts = { module: 0, fragment: 0, error: 0, design: 0 };
let failures = 0;
try {
    for (const example of examples()) {
        counts[example.mode]++;
        if (example.mode === "design") continue;
        try {
            verify(binary, directory, example);
        } catch (error) {
            console.error(example.at, error.message);
            failures++;
        }
    }
} finally {
    rmSync(directory, { recursive: true, force: true });
}
console.log(JSON.stringify({ ...counts, contexts: templates.size, failures }));
if (failures || !counts.module || !counts.fragment || !counts.error) process.exitCode = 1;
