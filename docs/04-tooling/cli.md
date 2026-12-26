# CLI

The CLI exposes syntax-normalization tools while preserving script-friendly source.

## Create a story

`arcw new my-game` creates a new directory with the
[first-letter](../../samples/first-letter/README.md) manifest and source.
It refuses an existing directory. The package defaults to `local.my-game`.
For a directory name outside the lower-kebab ASCII package grammar supply
a stable ID, for example `arcw new 手紙 --package-id org.example.letter`.
Run `arcw check --manifest-path my-game/arcw.toml --profile main` before
launching the same project with `arcw run`.

## Dialogue IDs and translation

```sh
arcw locale stabilize story.arcw --json
arcw locale stabilize story.arcw --write
arcw locale export story.arcw --out before.json
arcw locale export story.arcw --baseline before.json --format csv --out source.csv
```

Supply `--manifest-path arcw.toml --profile main` in place of the single source
to work across a project. Stabilization previews by default. It updates
resolved references and assigns absolute IDs after rechecking the proposed
changes. Export requires durable identities and distinct translation keys.
Save a JSON inventory as the baseline for later speaker, text and key checks.
An existing output path is preserved. The [localization chapter](../01-language/localization-dialogue.md)
defines the fields and failure cases.

## Check

`arcw check <file.arcw> [--json]` validates a source file and its checked project
context.
It keeps file I/O in the CLI adapter and runs the Sans I/O compiler stages over
the exact accepted source-document snapshot:

```text
SyntaxDatabase::parse_initial / reparse -> ParsedSource
LoweringRequest -> HirDatabase staging transaction
HirProject::try_new -> accepted module-preserving project
ProjectSymbolTable + final semantic analysis
checked RichText / Dialogue / runtime-plan projection
verify_project --mode dev
```

The CLI never asks syntax for a detached whole-tree view and never reparses a
source substring to recover HIR meaning. Project loading, compiler lowering,
verification, script-test/bench manifests, and runtime planning all borrow the
same accepted `ParsedSource`/`HirProject` generation.

Success prints a compact summary:

```bash
arcw check game/routes/opening.arcw
arcw check game/routes/opening.arcw --json
# ok: game/routes/opening.arcw (1 flow(s), 1 line task group(s), 0 warning(s), 0 obligation(s))
```

A compiler rejection or blocking verification diagnostic returns a nonzero
exit status. Human diagnostics go to stderr. With `--json`, direct and
project checks emit a version-1 rejection report on stdout with `status`,
`stage` and `diagnostics`. Each source label retains its document identity,
revision and UTF-8 byte range. Related labels, suggested edits and commands
refer to the same source generation. Syntax lints alone are warnings.
The verifier consumes the accepted semantic report, so checks surface
proof/drop/lifetime/thread obligations without duplicating those checks in the
CLI adapter. JSON output reports the successful pipeline summary, including
flow count, lowered line-task groups, syntax warnings, verifier diagnostics,
obligations, and unsafe audit count. Direct source JSON also exposes `semantic`
counts from the accepted final semantic report, using the same projection as
runtime and verifier profiling. It does not reconstruct separate typecheck and
borrow-check reports from source.

`arcw check` remains strict when a direct source path is used. It does not infer
adapter-provided symbols from source shape alone. If a project launch profile is
selected, the checker applies the adapter context declared by that profile:

```bash
arcw check game/routes/server.arcw
arcw check --manifest arcw.toml --profile server.dev
```

The second form is the canonical project-context check. `arcw.toml` profiles are
resolved before parsing and typechecking. The selected standard adapter and
exact generated external-module metadata contribute typed symbols, methods,
host calls, effect capabilities, and Rust ABI facts to semantic verification as
data rather than hard-coded language behavior.

```toml
[external-modules.truck-game]
mount = "mini_games.truck"
metadata = "generated/truck-game.json"
metadata-hash = "blake3:1111111111111111111111111111111111111111111111111111111111111111"
expected-package = "org.example.truck-game"
expected-version = "1.0.0"
expected-module = "truck_game"
expected-family = "rust"
expected-abi-hash = "blake3:2222222222222222222222222222222222222222222222222222222222222222"
visibility = "package"
demand = "required"

[profiles."server.dev"]
kind = "server"
source = "src/server.arcw"
entry = "http"
adapter = "native-http"
listen = "127.0.0.1:8787"
external-modules = ["truck-game"]

[profiles."server.dev".dialogue]
view = "view.server_dialogue"
style = "style.server_dialogue"

[profiles."server.dev".dialogue.inline-failure]
kind = "fail_line"

[profiles."server.dev".pure]
backend = "auto"
math_backend = "auto"
math_wgpu_min_elements = 67108864
workers = "auto"
batch_min_len = 1024
object_artifacts = false
```

Direct path and `--profile` are mutually exclusive. This keeps core source mode
reproducible for verifier, formatter, LSP, and CI use while still allowing
profile-aware checks for adapter-backed entries.

`[profiles.<id>.dialogue]` owns the dialogue presentation used by runtime
lowering, `run`/`cli`/`serve`/`test`/`bench`, bundle builds, and Agent observe.
It selects a typed View, optionally a typed base Style, and a structured
`inline-failure` policy. When no View is selected, runtime lowering uses the
reserved `std.view.dialogue` resource. Stream-producing capabilities never
supply an implicit project-wide dialogue owner.

`[external-modules.<id>]` paths are resolved relative to the manifest directory.
The loader verifies both the raw metadata digest and its expected
package/version/module/family/ABI identity before merging public exports into
the selected semantic adapter view. Direct source checks intentionally receive
no project external-module bindings. Dedicated profile commands such as
`arcw serve --manifest arcw.toml --profile server.dev` preserve the selected
metadata; an explicit command-line `--adapter` remains a standard-adapter
override and does not create source-authored external declarations.

## Verify

`arcw verify` is the command-line entry point for the Sans I/O verifier. The
CLI owns filesystem and optional solver process I/O. The verifier core owns
HIR-to-report analysis, query selection and discharge. Profile-selected adapter context is the same
`TypeCheckEnv` used by `arcw check`, so semantic obligations such as adapter
capability grants are verified against the selected profile instead of an empty
generic environment.

```bash
arcw verify game/routes/opening.arcw --mode test
arcw verify game/routes/opening.arcw --mode release --json
arcw verify game/routes/opening.arcw --backend oxiz
arcw verify game/routes/opening.arcw --backend z3 --solver-command z3
arcw verify game/routes/opening.arcw --emit-obligations obligations.json
arcw verify game/routes/opening.arcw --emit-smt out/proofs
arcw verify-types game/routes/opening.arcw --json
arcw unsafe game/routes/opening.arcw --json
arcw plan game/routes/opening.arcw --json
arcw run game/routes/opening.arcw --steps 4 --json
arcw cli game/routes/opening.arcw -- --dry-run
arcw serve game/routes/server.arcw --entry http --json
arcw test game/routes/opening.arcw --json
arcw bench game/routes/opening.arcw --json
arcw cli --manifest arcw.toml --profile cli.main -- --dry-run
arcw serve --manifest arcw.toml --profile server.plan --json
arcw test --manifest arcw.toml --profile test.opening --json
arcw bench --manifest arcw.toml --profile bench.opening --json
```

Modes:

```text
dev      collect obligations and warn on incomplete proofs
test     require formal proof for non-trivial obligations; audited unsafe warns
release  reject missing formal proof and undisclosed audited unsafe
```

Backends:

```text
emit  generate report / SMT-LIB without solving
oxiz  use the pure Rust OxiZ adapter
z3    use the external Z3 process adapter
```

Accepted verification JSON is shared with LSP and Agent tooling. If
project compilation rejects the source before verification, `--json` publishes
a version 1 compiler rejection report (`status: "denied"`, original `stage`,
canonical `diagnostics`) and exits unsuccessfully. Its source spans retain exact
document identity and revision. The optional `rejected_obligation_kind` is
projected from the original typed semantic error, never parsed from diagnostic
text. It does not imply that a verifier obligation or runtime plan was admitted.
The same requested compiler-rejection output is used by plan, serve, compile,
unsafe and the inspection path of verify-types. Setup and runtime-host failures
remain their own command boundaries. See [verification](verification.md) for
the complete rejected-analysis contract.

Parse-stage rows preserve the grammar's primary and related labels, notes,
suggestion applicability and revision-bound edits. A `maybe_incorrect` edit
requires review. For example, `10%3` has a percentage suffix followed by another
number. The proposed replacement of the percent sign with ` % ` expresses
remainder. A recovery hint without edits cannot be applied automatically.

Accepted-report diagnostics include a stable diagnostic id, obligation id,
severity, source span when available, related ids, and code-action descriptors.
[Accepted verifier report](verification.md#source-proof-items-and-unsafe-audits).

When `--backend oxiz` or `--backend z3` is selected, solver outcomes are also
recorded in `solver_checks`. In `test` and `release` mode, a required missing
obligation whose solver outcome is `sat`, `unknown`, or an adapter error is
reported as a verification error; `unsat` is the passing solver outcome for a
required check. The report distinguishes a missing encoding from an adapter
failure or an answered query; see [verification](verification.md#source-proof-items-and-unsafe-audits).

## Verify Types

`arcw verify-types <file.arcw> [--mode dev|test|release] [--run] [--executor bytecode-vm|aot|awbc-product] [--steps N] [--max-ops N] [--json]` is the
executable type-soundness inspection entry point. It runs the same checked
source pipeline as `arcw check`, keeps the full `TypeCheckReport`, lowers the
module to `RuntimePlan`, and validates the executable runtime IR against the
type-check evidence with `validate_runtime_plan_types`.

JSON output reports the source label without absolute host paths, syntax warning
count, lowered line task groups, typecheck counters, borrow-check counters,
runtime-plan type validation diagnostics and stats, plus semantic verifier
diagnostic/obligation counts. With `--run`, it also performs a bounded headless
runtime progress self-check through the selected executor and records per-step
runtime evidence plus executor stats such as AOT fast-path op count. The command
fails if type checking, runtime-plan type validation, semantic verification, or
the optional runtime progress check reports an error. It is intended for CI
gates and local regression checks that need stronger evidence than a green
runtime dry run.

## Runtime Plan Inspection

`arcw plan <file.arcw> [--json]` exposes the lowered Sans I/O runtime plan. It
runs the same parse, HIR, typecheck, verifier, and line-plan lowering path as
`arcw check`, then prints a compact line/task summary. JSON `lines` contains
each plan's root node tree and counts for child tasks, effects, initial inputs,
shared inputs, nodes, cancel rules, and cleanup actions. `initial_inputs` counts
the selected Copy/Move inputs to the activation frame; `shared_inputs` counts
the Copy inputs retained for work after reveal. Task nodes include trigger,
join/cancel policy, and the nested scope tree.

`dialogue_content_catalog.records` contains static, source-owned line records: line and
text-key identities, template identity and digest, checked character presentation
plan, accepted presentation profile and revision, and exact source identity.
`dialogue_content_catalog.templates` exposes their canonical typed Content trees,
selected by each record's template identity and digest. Each lexical style scope
retains its typed style, nested body and `origin`: `authored` carries a bounded
byte range in the exact product source revision; `generated` identifies a runtime
formatting wrapper with no authored location. Scope nesting expresses local
overrides; there is no independent flat contribution list or global
active/shadowed flag. Origin participates in the version-1 template digest and
survives Content materialization, resolved frames and their saved snapshots.
Runtime display-frame construction applies the current
`CharacterDialogue` value and resolves the style cascade. `streams` summarizes
each stream's identity, item/error types, operation count, and yield count.
Verifier diagnostic and obligation counts are included at the report root.

```bash
arcw plan game/routes/opening.arcw
arcw plan game/routes/opening.arcw --json
arcw plan --manifest arcw.toml --profile game.dev --json
```

This is an inspection command, not an executor. It performs file I/O only in the
CLI adapter and does not start renderer/audio/device backends.

## Runtime Dry Run

`arcw run <file.arcw> (--entry entry.id | --flow flow.id [--value name=value]...) [--executor bytecode-vm|aot|awbc-product] [--pure-backend auto|vm|aot|jit] [--pure-workers auto|N] [--pure-batch-min-len N] [--pure-object-artifacts] [--math-backend auto|scalar|glam|ndarray|wgpu] [--math-wgpu-min-elements N] [--steps N] [--mode one-op|drain|game|server] [--max-ops N] [--json]` is the first
headless execution entry point. It uses the same parse, HIR, reference
validation, typecheck, and line-plan lowering path as `arcw check`, then lowers
checked flows to `arcweft-core::RuntimePlan`, materializes bytecode, and steps
the selected executor for up to `N` runtime steps. `bytecode-vm` is the semantic
reference tier. `aot` builds the typed `arcweft-core::aot::AotProgram`
dispatch-shape artifact and uses the core-local linear fast path for supported
straight-line flow ops, falling back to the VM-compatible `RuntimeExecutor`
state machine for unsupported or stateful cases. `awbc-product` runs the source
bundle's canonical AWBC executable through the shared Product executor. Entry
selection uses its typed entry identity; explicit Flow inputs are checked again
against that program's function signature before execution. Repeated bench
invocations retain the same immutable AWBC program. Source bundle Content
execution also carries the validated dialogue catalog/template join.

Bounded `run`, `cli`, `profile` and `run-bundle` commands publish the report
before choosing an exit status. A failed execution returns 1. A completed
invocation or a bounded observation of a still-live invocation returns 0.
In JSON, `outcome` is `failed`, `completed` or `pending`. An explicit return also
includes `return_value` with the Flow's result text. For `profile` these fields
live under `runtime`. The `final_status` string is for display. A CLI application
that explicitly exits owns its process exit code and stdout.

Each step of a source or bundle run has a `fiber_status` object. Its `kind`
distinguishes `running`, `dialogue`, `host_call`, `choice`, `action_waiting`,
`duration_waiting`, `need_waiting`, `waiting_many`, `done` and `failed`.
Host calls carry the issued `id`. A timed wait carries `remaining_ns`,
a single need carries `need` and a fan-out carries `task`, `completed` and
`total`. A choice can carry an authored `id`. The continuation stays in
the runtime.

Source runs and the `runtime` member of `profile` include `flow_events` and
`task_requests` in each step. Each flow event has a `kind`. A `return` carries
a `value`. A `dialogue_line` carries its public `line` and `activation`, which
can be matched with `dialogue_abandoned`. Dialogue targets and bound
values stay private. A presented choice carries the offered instances.
Selection identifies the exact instance and option. Use `task_id` and
`task_key` to identify a submitted task, `class` and `execution` for scheduling,
and `operation` for a host operation. Match `task_deliveries[].task_id` to
`task_id` and `await_started.task`, then use `need` across the await events.
The bundle runner exposes the full events only through its Rust API.

JSON reports `executor = "bytecode_vm"`, `"aot"`, or `"awbc_product"` so performance and correctness
runs can confirm the execution tier. `--pure-backend auto` is the default and
lets ordinary flow code call lowered pure helpers through the runtime
accelerator cache. Supported deterministic `i64` helpers start on the cold AOT
tier, then promote large flat batches to JIT; unsupported helpers stay on the
VM. `--pure-backend vm|aot|jit` pins that selection for measurement.
Executable scalar completion still requires its full source-work cost to fit
the current caller dispatch. Calls that cannot fit, and OneOp calls, retain
the ordinary budgeted VM frame; a pinned backend does not increase `max_ops`.
Per-step JSON includes child fiber counts and `stats.pure` counters for scalar
and batch pure calls, batch item counts, backend call counts, stack-packed
integer arguments, copied argument/result bytes, thread-pool jobs, Vec argument
allocations, and fallback counts. Executor JSON also reports the selected pure backend, worker policy,
resolved worker count, per-worker batch threshold, helper acceleration summary,
compile attempts, Auto tier decisions/promotions, cache hits and misses, and
compile elapsed time. `--pure-object-artifacts` enables build-time AOT object
artifact emission for supported pure helpers and reports object attempt,
success, failure, and byte counters in JSON. It is off by default so ordinary
runtime startup avoids object generation cost. Built-in dense `math.*` calls use the selected
`--math-backend`; executor JSON records both that backend and the Auto GPU work
threshold. The same JSON includes `executor_stats.math` counters for selected
backend calls, borrowed/copy/upload/download bytes, GPU buffer creation/reuse,
staging-buffer reuse, and the last Auto policy reason. `--pure-workers auto|N` controls the runtime
accelerator's Rayon pool for batchable pure helpers. `--pure-batch-min-len N`
sets the minimum rows per resolved worker before the dedicated pool is used.
Source execution selects either one complete checked Entry or one explicit
low-level Flow; it never falls back to the first lowered Flow. `--value` is
accepted only with `--flow`. The tooling boundary resolves each supplied name
once against that Flow's checked parameter schema, emits complete bindings in
`FlowParameterCoordinate` order, and seals one affine `RuntimeFlowInvocation`
before the first operation. A Flow with an unnamed formal requires a positional
Source transfer or the typed runtime invocation API. Entry execution never
receives these values.
Use `--math-backend scalar|glam|ndarray|wgpu` when a run must explicitly pin a
backend for measurement or product policy. Use `--math-backend auto` with
`--math-wgpu-min-elements N` to express a policy threshold. Host-specific
threshold tuning should be collected through the checked-in profile/bench
harnesses rather than hard-coded into source.
The CLI owns a native task adapter for the first filesystem I/O slice:
`fs.read_text`, `fs.read_bytes`, `fs.write_text`, and `fs.write_bytes` complete
as `TaskEvent` input on the next VM step. Paths must be virtual path values such
as `path.save("profile.json")`; the adapter resolves them under a source-local
`.arcweft/<space>/...` root and rejects absolute or parent-relative paths.
Native task dispatch is gated by a manifest-derived `HostCallPolicy`. The CLI
native runner builds that policy from the standard `native-file` and
`system-info` manifests, plus the selected profile adapter manifest and an
internal scheduler-marker manifest. Concrete completion is a separate native
adapter registry. A task request whose stable host-call id is absent from the
policy returns an explicit task error, and a policy-allowed id without a
registered native implementation also returns an explicit task error instead of
being silently completed or left pending.

`arcw run --manifest arcw.toml --profile NAME` resolves the same launch profile
model used by dedicated commands. For `game` and `cli` profiles it runs the
selected entry through the bytecode VM. For `server`, `test`, and `bench`
profiles it dispatches to the corresponding planning/execution path so profile
selection stays the canonical context model.

Interactive player profiles may set a launch-time viewport fit default under
`[profiles.<name>.player.viewport]`. This default is host configuration: it
chooses the initial/native or web player design viewport and scale policy, but
runtime content can still override it through presentation effects or game
settings that emit the same runtime viewport contract.

```toml
[profiles.game.player.viewport]
design-width = 1280
design-height = 720
fit = "contain"
```

`fit` accepts `raw`, `contain`, `cover`, and `stretch`. `contain` is the normal
player default for design-space View. Runtime DSL can override or clear this
host default with `player_viewport(width = 1280px, height = 720px, fit =
contain)` or `player_viewport(fit = default)`.

```bash
arcw run game/routes/opening.arcw --entry entry.game.main --steps 8
arcw run game/routes/opening.arcw --entry entry.game.main --mode drain --steps 8
arcw run game/routes/opening.arcw --flow opening --mode drain --steps 8
arcw run game/routes/opening.arcw --mode drain --steps 8 --max-ops 32
arcw run game/routes/opening.arcw --executor aot --mode drain --steps 8 --json
arcw run game/routes/opening.arcw --pure-backend jit --mode drain --steps 8 --json
arcw run game/routes/opening.arcw --pure-backend aot --pure-workers 4 --pure-batch-min-len 512 --json
arcw run game/routes/opening.arcw --flow opening --steps 8 --value ready=true --value route=@flow.next
arcw run game/routes/opening.arcw --entry entry.game.main --steps 8 --json
```

The command is still Sans I/O at the runtime layer. The CLI reads the source
file and prints a report; `arcweft-core` only consumes `RuntimeStepInput` plus
`RuntimeStepOptions` and returns `RuntimeStepResult`. The report includes per-step
flow events, line effects, task
requests, normalized stream events, emitted stream events, stream close
requests, stream queue state, cumulative log/signal/metric/event
observations, diagnostics, and the final fiber status.

The CLI crate forwards the optional runtime accelerator `math-wgpu` feature.
Use `cargo run -p arcweft-cli --features math-wgpu -- ...` when a local CLI
run must exercise the wgpu backend; without that feature, explicit `wgpu`
requests report that the GPU backend is unavailable instead of silently
changing backend.

## Agent Script

Use `arcw agent script check FILE.awfagent --json` to validate a controller
or `arcw agent script build FILE.awfagent --output FILE.awfb --json` to emit it.
When the project compiler rejects the source, check, build and run return
`ok: false`, zero selected entries and a version 1 `failure` report. Its
`stage` identifies the phase that stopped publication. Each element of
`failure.diagnostics` retains its own stage, diagnostic code, severity,
revision-bound byte spans and any suggested edits. A recovered syntax error
can have stage `parse` when the enclosing phase is `readiness`.
The top-level `error` is intended for display.

Agent Script `wait` uses the same [polling rules](agent-debug-mcp-cli.md#bounded-waits)
as MCP. A positive duration rounds up to whole logical milliseconds. An
explicit zero timeout or frame count is invalid. The controller's time
budget can shorten the wait. A zero remaining allowance advances no frames.

`arcw agent script run <file.awfagent|file.awfb> [--controller-entry entry.agent.*] [--signal id=value]... [--state path=value]... [--native-source <file.arcw> --entry entry.id|--profile <id>] [--trace-out <file.arcwx>] [--blob-dir <dir>] [--json]`
executes one compiled Agent controller through `arcweft-agent-runner`. Without a
native source or launch profile, it uses the deterministic CLI session adapter
for parser/compiler/runner smoke coverage. `--signal signal.ready=true` injects
a typed deterministic observation signal for non-native runs, which lets CLI
smokes exercise `wait(all(...), timeout=...)` and other structured predicates
without creating a native project. `--state route.phase=opening` injects a
deterministic debug-state payload value for `state("route.phase")` probes;
`observation("tick")`, `observation("state_hash")`, and
`observation("signals.signal.ready")` read the current observation envelope.
An `.awfagent` file uses the same Arcweft grammar as `.arcw`: it declares an
ordinary zero-argument function and an explicit `entry agent` that binds that
function as `controller`. `--controller-entry` selects that complete entry ID;
the default is `entry.agent.main`. There is no Agent-only parser dialect or
implicit first-controller discovery.
`read_resource("arcweft://...")` is typed as `AgentResource`, requires
`agent.resource.read`, and dispatches through the same resource-read host
boundary used by native and deterministic CLI sessions. Agent scripts can read
resource metadata fields such as `resource.uri`, `resource.kind`,
`resource.mime_type`, and `resource.hash`, plus body fields such as
`resource.body.kind`, string/debug projections `resource.body.json`,
`resource.body.text`, `resource.body.base64`, `resource.body.encoding`, and
typed payload projection `resource.body.value`.
`--trace-out <file.arcwx>` records successful resource reads as
`resource_read_completed` trace records, so read-only trace replay can service
later `read_resource(...)` controller requests without consulting the live
target.
For deterministic CLI captures and native image captures,
`--blob-dir .arcweft/cache/agent-blobs` writes byte-backed capture blobs under
their `blake3:` content hash. `arcw agent script trace <file.arcwx> --blob-dir
<dir>` validates each capture record's `blob_refs`, payload `content_hash`,
payload `byte_len`, and stored blob bytes together.
A failed trace check exits with status 1. Its JSON report sets `ok` to false,
reports zero admitted records and verified blobs, and includes `failure.kind`.
For a logical error, `failure.kind` is `invalid_trace` and `failure.reason`
identifies the failed check, such as `missing_blob_reference` with the
sequence and content hash. Host checks distinguish a missing or invalid
length (`invalid_blob_length`), a different size (`blob_length`) and a
different digest (`blob_hash`). The `error` field is display text.
`arcw debug db validate --blob-dir <dir>` validates the debug-store blob index
against byte-backed files by checking each stored `relative_path` is safe under
the root, exists, and matches the indexed byte length. `arcw debug db delete
--unreferenced-blobs --blob-dir <dir>` deletes unreferenced blob records and
their corresponding safe relative files while preserving files still referenced
by captures. `arcw debug db vacuum [--json]` compacts the SQLite cache and
reports page and freelist counts before and after the operation.
`arcw debug db close-stale-sessions --stale-after <duration> [--reason <text>]
[--dry-run] [--json]` applies the debug-store session lifecycle policy for
long-lived product sessions. It finds `running` sessions whose start time is
older than the cutoff and, unless `--dry-run` is supplied, closes them with
status `abandoned` while recording a `lifecycle_policy` entry in session
metadata. Finished and failed sessions are left untouched.
`arcw debug db search --query <text>
[--max-privacy public|project|sensitive|secret] [--limit N] [--json]` searches
the rebuildable debug-store chunk FTS index using a quoted literal query. The
privacy ceiling is applied inside the SQLite query before `--limit`, so
disallowed chunks cannot push allowed public/project hits out of the result
window.
`arcw debug db search --query-vector <f32,...> --model-id <id>
--model-revision <rev> [--max-privacy public|project|sensitive|secret]
[--limit N] [--json]` runs the stored-vector channel. It loads normalized
embedding rows for the exact model descriptor, applies the privacy ceiling
before ranking, and uses deterministic cosine ranking from `arcweft-rag`.
`arcw debug db embed [--provider local-hash|remote] [--model-id <id>]
[--model-revision <rev>] [--dimensions N]
[--remote-command <cmd>] [--remote-arg <arg>]...
[--max-privacy public|project|sensitive|secret] [--json]` populates stored
embeddings through an explicit provider adapter. The default `local-hash`
provider is deterministic and offline. The command loads provider inputs
through the debug-store embedding privacy policy, never sends `secret` chunks
to any provider, withholds `sensitive` chunks from remote providers, writes
normalized vectors with the source chunk `content_hash`, and reports
embedded/skipped chunk ids. `--provider remote` uses an explicit command
adapter: Arcweft writes a JSON request to the command's stdin and reads a JSON
response from stdout. The request has `schema_version`, `model`, and
privacy-filtered `inputs`; the response must contain
`{"embeddings":[{"chunk_id":"...","values":[...]}]}` for every supplied input.
Arcweft validates chunk ids, vector dimensions, finite values, and non-zero
norms before storing normalized vectors. If `--provider remote` is selected
without `--remote-command`, the command records a searchable
`AGENT_DEBUG_EMBEDDING_PROVIDER_UNAVAILABLE` diagnostic instead of generating
placeholder vectors. Provider SDKs and HTTP clients belong in that external
bridge process, not in Sans I/O debug/RAG crates.
`arcw debug db search --graph-query <text> [--graph-depth N]
[--max-privacy public|project|sensitive|secret] [--limit N] [--json]` searches
indexed `symbols` and `graph_edges` by public id, qualified name, symbol kind,
summary, and edge kind. Depth `1` returns directly adjacent graph edges.
Higher depths expand through connected symbols and rank farther edges lower.
The JSON `graph_edge` object carries `from_symbol_id`, `to_symbol_id`,
`edge_kind` and `distance`. Direct edge-kind matches have distance zero.
Graph rows are treated as project-private until the graph index has explicit privacy
labels, so `--max-privacy public` returns no graph hits.
`arcw debug db search --history-query <text>
[--max-privacy public|project|sensitive|secret] [--limit N] [--json]` searches
`history_entries` by change ID, operation ID, and summary. History rows are
treated as project-private until an explicit history privacy column exists, so
`--max-privacy public` returns no history hits. `--query`, `--query-vector`,
`--graph-query`, and `--history-query` are mutually exclusive.
`arcw agent rag query --debug-db <path> --query <text> --local-embedding`
uses the same local hash query embedding to add stored-vector hits to the
RRF-selected context pack. If no matching embedding rows exist, the command
continues with the existing lexical/graph/history/diagnostic/test channels, so
the vector channel is an explicit enrichment rather than a required query path.
When this local vector path falls back because it produced no hits, the command
records an `AGENT_RAG_EMBEDDING_FALLBACK` warning diagnostic in the same debug
store so `debug db search --diagnostic-query AGENT_RAG_EMBEDDING_FALLBACK` can
explain why the selected context came only from non-vector channels.
The stdio MCP server exposes the same rebuildable-store channels as
`arcweft.debug.search`. The tool accepts exactly one of `query`, `query_vector`
with `model_id` and `model_revision`, `graph_query` with optional
`graph_depth`, `history_query`, `diagnostic_query` or `test_query`.
The optional `path`, `limit` and `max_privacy` arguments apply to every selector.
The store path defaults to `.arcweft/cache/agent-debug.sqlite3`.
This search returns chunk IDs plus source metadata without requiring a native
observation.
`arcweft.debug.script.runs` reads persisted Agent Script run lifecycle rows
from the same store with optional `path`, `session_id`, `limit`, and
`max_privacy`, mirroring `arcw debug db runs` for MCP clients. `arcw debug db
sessions`, `arcw debug db runs`, and `arcweft.debug.script.runs` expose a
top-level `project` summary when persisted lifecycle metadata contains Agent
Script project shape data and the selected privacy ceiling permits project
metadata. The summary repeats only scheduler/readback-friendly counters: entity
count and kind histogram, graph symbol/edge counts, symbol/edge-kind
histograms, `project:summary` id, and aggregate project-summary counters.
Consumers do not need to parse the raw lifecycle `metadata.project_graph`
object to make product scheduling or context-pruning decisions. With
`--max-privacy public` / `max_privacy = "public"`, the lifecycle row remains
discoverable but project-private `metadata` and the lifted `project` summary
are omitted.
`arcw debug db timeline [--session-id ID] [--run-id ID]
[--max-privacy public|project|sensitive|secret] [--limit N] [--json]` reads
persisted debug events in session order and applies payload privacy filtering
before the limit, matching `arcweft.debug.session.timeline`.
`arcw debug db repl-cells --session-id ID [--limit N] [--json]` reads typed
Agent REPL cell rows persisted in `repl_cells`, including source hashes,
status, display JSON, diagnostics, and effectfulness.
Finite binary64 coordinates in the stored display retain their exact value
when read back. The decimal spelling can change.
MCP `arcweft.rag.query` uses the same `RagContextPack` output shape and can
combine cached observation context, cached `.arcwx` trace context, and
source/project context. `source` still observes that `.arcw` file before
querying and also indexes the source/project chunks; `sources` accepts a string
or array of `.arcw` files/directories to parse and lower only for RAG context.
Directory entries expand recursively to `.arcw` files in deterministic path
order. When `path` is supplied, MCP first searches privacy-allowed pre-indexed
chunks already present in that debug store using the query text and explicit
roots, then upserts all observation/trace/source candidates into the debug store
and records the selected query audit for later
`arcweft.rag.explain`, `arcweft.rag.context.read`,
`arcw debug db rag --query-id <id>`, and `arcweft.debug.search` readback.
`arcw agent rag index --source <file-or-dir> ... --debug-db <path> [--changed]`
can populate those source/project chunks without running a query. With
`--changed`, the program, chunk ID, content hash and privacy class must match
a stored row before the indexer can skip it. Each index
operation also records a finished `sessions` row with `profile = rag`, so
`arcw debug db sessions --path <path>` can show which product/debug session
created or skipped the index chunks. `arcw agent rag query
[--trace <file.arcwx>] [--source <file-or-dir> ...]
[--debug-db <path>] --query <text> [--root <entity-id>]... [--graph-depth N]
[--limit N] [--max-context-bytes N] [--max-privacy public|project|sensitive|secret] [--json]`
builds the same explainable `RagContextPack` shape used by Agent MCP. At least
one of `--trace`, `--source`, or `--debug-db` is required, and they can be
combined to fuse trace-derived, source/project-derived, and pre-indexed
debug-store context in one pack. Repeat `--root` to seed graph traversal from
explicit entity IDs. MCP uses `roots`, an array of those IDs. The default
depth is 1, the item limit is 8 and the byte limit is 32 KiB. The query ID
covers the text, program, admitted candidates, roots, limits, privacy ceiling
and any local embedding model descriptor. The default ceiling is `project`.
Use `--max-privacy public` to select only records explicitly classified as public.
The same [identity and privacy rules](graph-rag-git.md#rag) apply to MCP and the CLI.

Source indexing parses and lowers each `.arcw` file, builds the Agent project
semantic index for each source, and emits `source` chunks with byte-range anchors plus `symbol` /
`graph_summary` chunks for project entities, debug queries, and the project
semantic summary. It also upserts project summary, entity, Agent action, and
debug-query graph symbols plus ownership/action graph edges into the debug
store, so `arcw debug db search --graph-query <id>` can retrieve indexed
project symbols and their source-owned graph relationships even before a RAG
query runs. `--source` can be supplied multiple times; a directory source
recursively expands to `.arcw` files in deterministic path order. Each source
gets its own RAG chunk namespace so repeated text or repeated entity names from
different source inputs do not overwrite each other in the debug store.
Graph identifiers include the input file and program scope. Public IDs retain
their authored spelling. A search from an explicit root uses identity matching.
Free-text searches can still find partial names. When
`--debug-db` is supplied, all selected-source candidates are upserted into the
rebuildable debug store, the index operation is attached to a typed product
session, and the selected RAG query is recorded for later
`arcweft.rag.explain` / `arcweft.rag.context.read` readback. `arcw debug db rag
--query-id <id> [--max-privacy public|project|sensitive|secret] [--json]`
reconstructs the same persisted `RagContextPack` audit from `rag_queries` and
`rag_query_hits`, reapplying the requested ceiling to selected items.
`arcw agent rag explain` returns item metadata and selected byte counts.
`arcw agent rag context-read` returns a UTF-8 prefix for an admitted chunk.
Pass the query ID as the first positional argument and, for context reads, the
chunk ID as the second. Both commands require `--debug-db` and accept
`--max-privacy`. A context read can also specify `--max-bytes`.

The project summary graph symbol, persisted Source summary and RAG program
summary carry the same typed `AgentProjectGraphSummary`. Its
`entity_kind_counts`, `relation_kind_counts` and `dependency_edge_kind_counts`
map canonical registry names to checked `u32` counts in sorted order. Empty
inventories remain empty maps. Agent controller fields expose these as
`BTreeMap<String, u32>` through the shared Native/AWBC field contract; the CLI
does not maintain a second semantic histogram or infer kind names from Debug
formatting. These shapes evolve in place under schema version `1`.

With `native-capture` enabled and a native source or launch profile, the
controller observes, captures, and reads resources through the same native Agent
Debug Bus path as `arcw agent observe`. Native capture results return
`arcweft://session/...` resource URIs, native resource hashes, media types, and
byte lengths; `.arcwx` trace records carry the capture content hash in
`blob_refs`.
Native Agent Script actions are semantic-first. `choose(@choice...)`,
`advance_text()`, and `invoke(target, action, args?)` are accepted only when the
latest observation exposes a matching enabled semantic action target; the
native session then emits a runtime input for that semantic action instead of
synthesizing a pointer click. Inline presentation image actions projected from
`image(... target=..., action=...)` can therefore be exercised headlessly with
`invoke(@target..., "action...")`.

`arcw agent repl [<file.arcw>|--profile <id>|--connect <target>] --input <session.txt> [--debug-db <path>] [--trace <file.arcwx> [--read-only]] [--json]`
is the deterministic first REPL frontend. It reads cells from a file or stdin,
reserves meta commands under `:`, and currently supports `:help`, `:type`,
`:ast`, `:hir`, `:bytecode`, `:parse`, `:classify`, `:observe`, `:actions`,
`:tasks`, `:cancel`, `:trace`, `:capture`, `:complete`, `:highlight`, `:query TEXT`, `:history`,
`:cells`, `:bindings`, `:drop`, `:load`, `:reload`, `:save`, `:undo`, `:reset`, `:step`,
`:capabilities`, `:generations`, `:warm`, `:codegen`, `:connect`, and `:quit`. `:observe` uses the same native Agent
observation path as `arcw agent observe`; `:actions` reports the enabled
semantic action targets from the latest REPL observation. `:capture
[viewport|view ID|layer ID|object ID]` reuses the native Agent image capture path and
returns Agent image/resource metadata. `:tasks` lists the current native
session's runtime tasks. `:tasks --all` includes completed tasks. `:cancel`
forwards the selected task, scope, or all tasks to that same session and returns
its typed cancellation result. `:complete SOURCE_BEFORE_CURSOR` exposes
the shared Sans I/O completion candidates,
including Agent Prelude functions, named parameters, live bindings, observed
action targets, layer IDs, object IDs, effect capability names, and
kind-filtered entity IDs such as `choose(@...)` returning only choice options.
`:highlight SOURCE` exposes Sans I/O byte-range highlight tokens for editor
clients, including meta commands, keywords, Prelude calls, entity
IDs, effect capability selectors, literals, comments, punctuation, and lexical
errors such as unterminated strings. `:classify SOURCE` exposes the shared Agent
fragment parser's cell completeness report and selected fragment family so
editor clients share bracket, string, and item/statement boundary rules.
A missing delimiter or expression leaves the entire cell incomplete, even
after earlier complete statements. For example, `:classify let value =`
reports `incomplete` and expects an expression. For
`:classify while true { let x = 1;` the expected token is `}`. A raw string
that starts with `r##"` expects `"##`, and an open block comment expects `*/`.
An error before this boundary makes the fragment invalid. The generated
controller cannot supply a missing operand or an unfinished branch. A submitted
incomplete cell returns a transaction error with phase `classify_parse`,
kind `incomplete`, and an `expected` list. Recovered syntax is rejected
even when there is no diagnostic to display.
This REPL remains an Agent/runtime interaction frontend rather than a general
Arcweft language REPL. Ordinary `use` stays name introduction, while compiler
demand and REPL commands decide when interfaces, bodies, tool schemas, or
runtime artifacts are prepared. Enter an expression to inspect its value. Source
calls preserve their declared `Result` types and can be handled with `try` or
pattern matching.
`:connect source PATH` and `:connect profile ID [--manifest PATH]` switch the
scripted REPL's native observation target for later `:observe` and `:capture`
cells. `--connect <target>` accepts the same `current`, `source PATH`, direct
`.arcw` path, profile target, or retained request/response MCP stdio endpoint
at startup. `stdio:PROGRAM [ARG...]` and `mcp:PROGRAM [ARG...]` spawn the
program without shell interpretation, run the MCP initialize/tools/session
handshake, and install the resulting typed `McpAgentSession` only after the
handshake succeeds. Remote Agent cells then execute through the same
`arcweft-agent-runner` controller path against that session; `:observe` and
`:capture` call the remote typed Agent session directly. `--trace <file.arcwx>` validates a saved Agent execution trace
through the same `.arcwx` reader used by `agent script trace`, caches it as an
Agent trace resource, and exposes the loaded resource through `:trace`.
`:query TEXT` requires either a prior observation or a loaded trace and reuses
the same `RagContextPack` builder used by Agent MCP RAG query. A query without
matches returns an empty `items` array. In the rich text showcase, `:query advance`
finds the text advance action reported by `:actions`.

`--read-only`
requires `--trace`. The CLI keeps the trace available for `:trace`, inspection,
highlighting, history, bindings and trace-backed queries. It rejects cells,
live observation and stepping, capture, cancellation, background compilation,
connections, saves and session changes before preparing a target or submitting
work. A host embedding the REPL can explicitly supply a recorded replay
session. In that case `:observe` and `:step` read the next recorded observation.
A profile name alone grants no replay access.

In scripted sessions, `cells[].index` is the zero-based line number in the input.
Blank lines and lines starting with `//` after optional whitespace count toward
line numbers but produce no cell. `:history` lists earlier outcomes, including
meta commands, with their original line numbers. For a persisted cell, the
debug database uses the same number as its `ordinal`.

`:cells` reports committed cell records,
including execution evidence. `:cells --all` includes invalidated records.
Read `value.evidence.total_cells` and `value.evidence.truncated` before
assuming the displayed list is complete. A rejected command has cell status `error` and
`value.status` set to `rejected`. Read `value.diagnostics[].code` and the
optional `field` for the cause. The cell's `message` is a human summary.
The JSON result omits terminal formatting. Post-commit failures
carry `value.execution.failure.kind` and retain the host effects observed
during execution. An assertion recorded as a diagnostic can coexist with
an executed cell.

`:type`, `:hir` and `:bytecode` compile against the session's live bindings
without executing a controller or committing a cell. `:type` reports the
submitted expression's source type. `:ast` parses without requiring a
successful type check and returns nodes in source order. Each node carries
its grammar kind, a revision-bound span and a nullable index of its parent
in the same list. These coordinates cover the submitted fragment, excluding
the meta command and any generated code.

A failed submission before commit exposes `value.transaction_error`.
For an inspection failure the same object appears in
`value.evidence.value.transaction_error`. Its `kind` identifies the cause and
`phase` the cell transaction stage. The `project` case carries the compiler's
version 1 `failure` and a `coordinate_space`. All labels, primary spans and
edits are translated together. If they lie within the exact cell, coordinates
are `source_utf8_bytes`. A location in the generated controller keeps the
entire report in `synthetic_source` coordinates. The session keeps its
previous bindings and next cell number after a rejected submission.

Non-meta cells follow the [function body and declaration rules](../01-language/grammar.md).
The REPL wraps complete cells in an Agent controller, compiles them
through `arcweft-compiler`, and executes them through `arcweft-agent-runner`'s
deterministic CLI session path. Successful cells are recorded as in-session
`cell.N` binding artifacts shown by `:bindings`; successful `let` statement
cells also expose VM-local binding names extracted from the parsed pattern as
local binding artifacts tied to the same executed cell. Primitive, string,
absolute entity-ref, and supported-literal bracket-sequence locals are stored
with a normalized `serialized_source`. Self-contained `observe(...)` and
`read_resource(...)` let-bindings plus self-contained `rag.query(...)`
let-bindings are stored as `observation`, `resource`, or `rag_context`
snapshot expressions with their original source. Serializable locals are
reintroduced as explicit `let` bindings before later REPL cells. If an
otherwise successful `let` cell would expose a local that cannot be represented
as a supported snapshot, the REPL reports a snapshot escape error, persists the
cell as failed, marks it `partially_effectful` when host calls already ran, and
does not commit that local into `:bindings`. With `--debug-db
<path>`, non-meta cells are also persisted to the rebuildable debug SQLite
`repl_cells` table with their source, stable source hash, status, display JSON,
and partial-effect marker. The same parser determines whether a cell ends with a direct return when
executed or exported. `:save` preserves the bytes inside each successful
cell, skips invalidated and failed cells, and checks the generated controller
before writing it.

## Agent Observation

`arcw agent observe (<file.arcw> --entry entry.id | --profile ID) [--steps N] [--capture-step N] [--mode one-op|drain|game|server] [--max-ops N] [--view-value name=value] [--viewport-width PX] [--viewport-height PX] [--image overlay|png|raw-rgba] [--capture color|object-id|mask] [--view VIEW_ID|--layer LAYER|--object OBJECT_ID] [--page N] [--capture-time SECONDS] [--resource observation|objects|overlay|image|logs|signals|audio|all] [--read-uri URI] [--mcp] [--mcp-format read|list|tool-result] [--out PATH] [--json]`
is the first Agent Debug Bus CLI slice. `arcw agent mcp` exposes the same
observation and resource-read path as a minimal line-delimited JSON-RPC stdio
MCP server for local Agent debugging. The stdio server supports
`resources/templates/list` before observation, so a client can discover the
stable `arcweft://` URI families for observation JSON, object JSON,
viewport, View, layer and object PNG or raw RGBA captures before the first
observation. Both `resources/read` and `arcweft.resource.read` apply
`max_privacy` to fresh and cached reads. The default is `project`. Images and
capture blobs require `sensitive` clearance. A trace resource requires the
highest clearance of its records. An opaque URI issued by the content policy
retains the original classification. When `arcweft.resource.read` receives a debug SQLite `path`, allowed
and blocked reads are also written as `resource_read` debug events with URI,
resource kind, privacy ceiling, and outcome payloads so product-mode clients can
audit sensitive readback decisions. `--viewport-width` and `--viewport-height`
set the observed screen size used by Agent geometry and native PNG/raw
framebuffer capture. Dialogue layout comes from the selected authored View and
cannot be overridden by a second Agent-only geometry input.

The stdio endpoint uses [MCP messages](https://modelcontextprotocol.io/specification/2024-11-05/basic/messages)
and the [stdio lifecycle](https://modelcontextprotocol.io/specification/2024-11-05/basic/lifecycle)
for protocol revision `2024-11-05`. Send one JSON object per line. For example,
a client can initialize, acknowledge the negotiated revision, then list tools.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","clientInfo":{"name":"example","version":"1"},"capabilities":{}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}
```

Wait for the response to request 1 before sending the second line. The initial
request requires `protocolVersion`, `clientInfo` and `capabilities`. Empty
initialization parameters produce error `-32602`. Requests have a string or
integer ID. Notifications omit it entirely. They produce no reply and cannot
invoke tools. An explicit null ID is invalid.

The `arcweft.repl.command` tool and
[`arcweft/replCommand`](lsp.md#custom-requests) use
[the same request](../../crates/arcweft-agent-repl/src/command/endpoint.rs).
Pass `input` as a string. The `trace_policy` field defaults to `read_write` and can
be set to `read_only_trace`. The positive integers `command_id`, `max_items`
and `max_string_bytes` default to 1, 32 and 240 respectively. Limits on
summarized strings use UTF-8 byte offsets. Setting `include_diagnostics` to
`false` suppresses diagnostic rows and preserves the command ID and status.
Missing input, an unknown policy and zero limits produce JSON-RPC error `-32602`. A valid command
rejected by policy returns a tool result with `isError` set to `true` and
command status `rejected`.

The REPL client sends one request at a time. It checks the ID and accepts
exactly one result or error. Notifications can arrive before a reply and
do not reset the response timeout (30 seconds by default). Closing the input
stream signals the end of the session.

Native Agent observation, hit-testing, REPL and controller runs use the
product AWBC session and its VM. Use `arcw run` for explicit executor,
pure-call worker or math backend selection. A direct launch requires an
exact `entry.*` ID. A launch profile owns its entry.
A scoped capture accepts a single view, layer or object. When the observed
frame lacks the requested target, the `AGENT_CAPTURE_MISSING_SCOPE`
diagnostic includes `capture_scope.kind` and `capture_scope.id`.

`--view-value` supplies only the named View evaluation environment used by
observation. It is not a Flow argument adapter. Explicit low-level source Flow
invocation uses `arcw run --flow ... --value ...`; Entry and Agent observation
do not ambiently bind those values into Flow parameters.

`arcw agent hit-test (<file.arcw> --entry entry.id | --profile ID) --x PX --y PX [--steps N] [--capture-step N] [--capture-time SECONDS] [--viewport-width PX] [--viewport-height PX] [--json]`
runs the same bounded observation path, then resolves the viewport coordinate
against observed `rich_text_ref.hit_regions`. The JSON result is an
`AgentHitTestReport` with `top_object_id` and a ranked `hits` array. Hits are
ordered by resolved depth descending, then by semantic specificity
(`text_object_proxy` before glyph/cluster/run/line/page regions), then by
smaller hit bbox and stable object id. This makes nested custom text proxies
usable as real headless hit targets: a deeper `HoverHit` proxy over the same
visible glyphs ranks before the shallower `KeywordHit` proxy, while both remain
available for debugging. Proxy layer metadata is reported as
`rich_text_ref.object_layer` on the object and `region.proxy_layer` on the hit
region. The hit's top-level `layer` resolves through `region.proxy_layer`,
`rich_text_ref.object_layer`, then the render layer, so input debuggers can treat
text proxies and ordinary content applications as image/model-like semantic layer
targets. Semantic object layers do not rewrite the parent framebuffer layer
capture. Each hit also carries the observed object's `capture_refs`, including
object-id color and color/object-id/mask resource URIs, so a debugger can crop
or identify the selected text object without first walking the observation
object list. Hit entries preserve the observed object's viewport `polygon`
alongside `bbox`, matching the geometry exposed by object capture metadata.
They also include `object`, the same object descriptor shape used by
object-scoped image metadata, so clients can reuse hit results as typed text
object descriptors.

It uses the same checked-source and runtime execution path as `arcw run`, but it
also keeps the `LineDisplayCatalog` produced during runtime-plan lowering. When
execution emits a dialogue-line event, the command resolves that line against
the runtime binding snapshot and returns an `arcweft-agent-protocol`
observation:

- `viewport`, `state_hash`, and `render_hash`
- `images` with a color PNG/raw RGBA or overlay SVG resource URI shared with MCP
- `layers` for visible render layers, including viewport bbox, object count, and
  layer-local color/object-id/mask capture refs in PNG and raw RGBA forms
- `objects` for visible dialogue View mounts, including viewport bbox, polygon,
  resolved text, structured rich-text nodes, base styles, host events, inline
  failures, unresolved interpolation names, object-local capture refs, and
  object-id debug colors. The rich-text frame also includes a `display_map` that
  maps resolved text byte ranges back to text, interpolation, ruby base, and
  control nodes. Visible rich-text text runs, text glyphs, ruby annotations,
  and glyph clusters are also emitted as `dialogue.rich_text` child objects with
  their own bbox, capture refs, and `rich_text_ref` metadata that records the
  parent display-map element kind, index, byte range, source category, and node
  index.
- `actions` with a semantic `advance_text` target
- `scroll_regions` with one target per live Scroll occurrence, internal
  viewport/content metadata, offsets/ranges, and effective policies; matching
  `actions` entries use semantic `scroll` without creating internal actionable
  nodes
- runtime logs, signals, metrics, events, diagnostics, and final fiber status

`--image overlay` embeds the deterministic overlay SVG in JSON. `--image png` and `--image raw-rgba` use the native `wgpu`/`glyphon` offscreen renderer. `--capture color` is the default for PNG/raw and returns the native framebuffer or selected native crop.
`--capture object-id` fills each observed object with a stable object color;
`--capture mask` emits a white/transparent selection mask. With no selector, the
capture covers the whole viewport. With no selector it
returns the full viewport; with `--layer` or `--object` it returns a crop of the
native framebuffer at the selected layer/object bbox. When the selected color
scope cannot be redrawn from rich-text elements, the native fallback masks the
framebuffer to the selected object rectangles before cropping and reports
`composition = "masked_framebuffer_crop"`, so layer/object image resources do
not carry unrelated pixels from outside the selected scope. Rich-text child
object crops use the native text layout bounds measured from the same glyphon
layout used for drawing, so ruby, text-run, text-glyph, and glyph-cluster
element captures can be inspected against the actual framebuffer. It currently
requires `--image png` or `--image raw-rgba`. With `--capture object-id` or
`--capture mask`, the native renderer uses the same native scope/layout bounds.
Text/ruby/text-glyph/glyph-cluster-backed scopes render selected glyphs through
the offscreen text framebuffer; non-text fallback scopes still emit explicit
debug geometry. In both cases object-id and mask captures stay aligned with
native rich-text element crops before non-text renderer ID/mask attachments
exist.
`--layer LAYER` crops the capture to that layer's observed object bounds.
For rich-text child objects, layer selection also matches
`rich_text_ref.object_layer`, so semantic text-object layers such as `hud` or
`view` can be captured without changing the parent render layer.
`--object OBJECT_ID` crops the capture to one observed object's bbox. Native
color capture uses resolved display text plus `display_map` ruby annotations,
so interpolation output, ruby annotations, and inline element crops are based
on the same byte ranges reported in observation JSON.
Each observed view or layer carries `capture_refs` with stable crop URIs for
color, object-id, and mask captures in PNG and raw RGBA forms. Each observed
object also carries `capture_refs` with stable object-crop URIs for color,
object-id, and mask captures in PNG and raw RGBA forms, plus the object-id debug
color used by object-id images. Agent/MCP clients can inspect `latest.json` for
layer captures or `objects.json` for object captures, then request the exact
image they need.
Object-scoped image metadata keeps `image.object.layer` as the render layer and
also exposes semantic rich-text `image.object.object_layer` / `object_depth`
when present, so a crop remains usable as a typed text object without walking
back to the full observation. It preserves the captured object's viewport
`bbox`/`polygon` and repeats its `capture_refs`, allowing a debugger to move
from a color crop to object-id or mask resources for the same text object
directly from the returned metadata.
For inline debugging, this includes child object URIs such as
`arcweft://session/cli/frame/0/object.object.dialogue.0.0.ruby.0.png`.
The `rich_text.display_map` field lets debuggers correlate those captures with
the resolved text stream: ruby annotations point at their base byte ranges, and
text runs preserve the source category and active style stack used to render
that range. Rich-text child objects also carry `rich_text_ref`, so clients can
map a returned crop directly back to the display-map entry without parsing the
object id. When native layout metrics are available, those child object bboxes
are refined from the same glyph/ruby/cluster bounds used by native captures, so
`crop_origin`, width, and height line up with the observed object metadata.
Glyph-cluster refs additionally expose `orientation` and `vertical_form`, which
let debugging tools see whether the native renderer requested sideways
rotation, text-combine-upright placement, or a vertical alternate.
Ruby refs expose `ruby_base_bbox` and `ruby_annotation_bbox` separately from the
object crop bbox, allowing CLI/MCP debuggers to inspect annotation placement and
collision separation directly.
`--read-uri URI` reads one `arcweft://` Agent resource URI from the current
observation, including layer-local and object-local capture refs, and returns an
`AgentResource` or MCP `resources/read` / tool-result output when paired with
`--mcp`. If the same invocation generated an image with `--image`, reading the
matching `images[0].uri` returns that cached image body and metadata, preserving
native renderer/composition choices such as framebuffer crops, isolated
rich-text regions, and debug-geometry captures. If `--read-uri` targets a capture URI and no cached image matches it, that URI is reconstructed through the native capture path.
`--out` writes the selected image bytes to disk and must be paired with
`--image`. `--resource image` returns the selected image as an MCP-style
`AgentResource` with a base64 body; `--resource all` includes that image
resource when `--image` is present and also materializes layer-local and
object-local color/object-id/mask capture refs for dialogue View and rich-text child
objects. Add
`--mcp` with `--resource` to emit MCP `resources/read` compatible output (`text`
for textual resources and base64 `blob` for PNG/raw images) through
`arcweft-agent-mcp`. `--mcp-format read` is the default and returns
`resources/read`-style contents, `list` returns `resources/list`-style
descriptors for the selected resources, and `tool-result` returns MCP
tool-result content blocks. Image descriptors include the image kind, renderer,
scope, composition, and dimensions in the MCP description field, giving clients
a cheap way to select a viewport, layer, or object capture before reading image
bytes. A single image resource in `tool-result` form is
emitted as a compact JSON metadata text block followed by an image content block
for multimodal clients. The metadata includes the resource URI, image kind,
producing `renderer` (`native`), structured capture `scope`
(`viewport`, `layer`, or `object`), `composition` (`overlay_vector`, `framebuffer`, `framebuffer_crop`,
`masked_framebuffer_crop`, `isolated_regions`, or `debug_geometry`), width,
height, and, for raw RGBA captures,
`pixel_format = "rgba8_unorm"` and
`row_stride_bytes = width * 4`. Raster captures also report `content_bbox` and
`content_viewport_bbox` plus `content_pixels`, measured against the capture
background, so debuggers can detect empty crops or unexpected bbox expansion
without decoding the image. `content_bbox` is image-local; when the image maps
to viewport coordinates, `content_viewport_bbox` gives the same non-background
pixel bounds directly in viewport space.
The stdio MCP server exposed by `arcw agent mcp` also provides
`arcweft.capture`, which captures the latest observed viewport, layer, or object
as `png` or `raw-rgba` with `color`, `object-id`, or `mask` content and returns
the metadata plus image/blob directly as a tool result. The tool also accepts a
listed image `uri` directly; that URI determines PNG versus raw RGBA, color
versus object-id versus mask, and viewport versus layer versus object scope,
using the native renderer.
`arcweft.session.info` returns typed Agent session fields (`session_id`,
`program_hash`, `profile`, `capabilities`, `project_entities`, and
`project_graph`) together with the latest frame identifiers, resources, images,
observed layers, observed objects, resource templates, and latest capture
metadata. That lets a client discover rich-text child object ids and their
capture refs before choosing an image URI. When a capture has already run,
session info also includes `latest_capture_uri` and `latest_capture_resource`
for immediate readback or recapture. If `source` is supplied to
`arcweft.capture`, or `manifest` plus `profile` are supplied for project-context
observation, the server first runs the bounded observation and updates the
latest resource set, so a client can request a layer/object image in one tool
call without a separate `arcweft.observe`. `arcweft.observe` accepts the same
direct-source or launch-profile selection model, keeping the profile-owned
dialogue presentation available to MCP debuggers. `arcweft.observe` and
`arcweft.capture` use the same native full-viewport,
layer-crop, and object-crop PNG/raw RGBA capture path exposed by the CLI flag.
`arcweft.action` dispatches one enabled semantic action from the latest native
observation, or observes a supplied `source`/`profile` first. `arcweft.act` is
the same typed action surface under the shorter Agent verb. Clients can pass an
observed `action_id`, or a direct semantic `kind` with the required target
fields; direct invoke calls can include a JSON object `args` payload lowered to
Agent protocol values. Direct `scroll` calls use `region`, `delta_x_milli`, and
`delta_y_milli`; both deltas are checked i32 milli-logical-pixel values and at
least one must be non-zero. The tool returns accepted before/after ticks and state
hashes plus the post-action frame summary. It intentionally does not synthesize
physical pointer actions. `arcweft.session.step_frames` advances the persistent
native runtime by an explicit frame count and returns the resulting frame
summary, avoiding wait/poll loops for deterministic stepping.
Both tools accept a non-negative capture time in seconds (`--capture-time` on
the CLI, `capture_time` in MCP) as the native animation sample time for
rich-text effects, shaders, registry-backed motion functions, typewriter
visibility, animated proxy bounds, animated image frame selection, hit-testing,
and image capture. Source ranges and object ids remain stable across capture
times, while visual bboxes, hit regions, glyph alpha, active image frames,
object-id/mask attachments, and object crops use the sampled native
presentation geometry for the requested time. When `--capture-step` /
MCP `capture_step` is supplied without an explicit capture time, native image
capture uses that step number as the default animation sample time in seconds
and records the non-zero value in `images[].capture_time_millis`.
Observation reports also keep optional root-level `capture_time_millis` for
explicit or step-derived visual time, allowing later `arcweft.capture` and URI
readback to reproduce the same animation state.
`resources/templates/list` returns the corresponding URI template families,
including the color special cases where layer/object color captures omit the
`.color` suffix.
The latest `arcweft.capture` result is kept as the current resource body for
its URI, replacing any generated fallback resource with the same URI, so later
MCP `resources/read`, `arcweft.resource.read`, and `resources/list` stay aligned
with the capture renderer and composition.
After `arcweft.observe`, both MCP `resources/read` and
`arcweft.resource.read` return the cached selected image when the requested URI
matches the latest image, so multimodal clients can list a native layer/object
image and read the exact same pixels instead of an implicitly reconstructed
native capture path.

The PNG/raw path uses native offscreen readback. It fills the same `images`
slots for full-viewport, layer-crop, and object-crop color readback, and
text/ruby/text-glyph/glyph-cluster-backed native object-id/mask captures are
rendered through the offscreen text framebuffer before optional cropping.
Rich-text-only native color captures and dialogue-View parent object/layer color captures report
`composition = "isolated_regions"` because they redraw selected glyph regions
with original styling before cropping. Native dialogue-View parent object-id/mask
captures expand through the rich-text display map, so the image contains glyph
geometry rather than a filled panel bbox and reports `framebuffer` or
`framebuffer_crop`. Native color scopes that have no rich-text element mapping
now use `masked_framebuffer_crop`; native object-id/mask scopes without a
rich-text mapping still fall back to `debug_geometry`.

```bash
arcw agent observe game/routes/opening.arcw --entry entry.main --json
arcw agent observe game/routes/opening.arcw --entry entry.main --json --image overlay
arcw agent observe game/routes/opening.arcw --entry entry.main --image overlay --out overlay.svg
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --out native.png --json
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --layer dialogue --out dialogue.png --json
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --capture object-id --layer dialogue --out object-id.png --json
arcw agent observe game/routes/opening.arcw --entry entry.main --image raw-rgba --capture mask --object object.dialogue.0.0 --out object-mask.rgba --json
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --layer dialogue --resource image
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --layer dialogue --resource image --mcp
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --capture object-id --layer dialogue --resource all --mcp --mcp-format list
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --layer dialogue --resource image --mcp --mcp-format tool-result
arcw agent observe game/routes/opening.arcw --entry entry.main --read-uri arcweft://session/cli/frame/0/object.object.dialogue.0.0.mask.rgba
arcw agent observe game/routes/opening.arcw --entry entry.main --read-uri arcweft://session/cli/frame/0/object.object.dialogue.0.0.png --mcp --mcp-format tool-result
arcw agent observe game/routes/opening.arcw --entry entry.main --image raw-rgba --object object.dialogue.0.0 --out object.rgba --json
arcw agent observe --manifest-path arcw.toml --profile game.dev --json
```

Runtime lowering is strict and bounded. It supports this headless flow surface:
dialogue lines, line task groups, `choice`, `await with`, `let`, `let else`,
`if`, `if let`, `match`, `loop`, `while`, `while let`, `for`, `scope`, dynamic
`goto`, dynamic `return`, `out`, ordinary call-shaped effects, and line
`cancel on` rules. Typed `RuntimeStepInput` stream events feed stream queues,
and stream plans drain those queues and emit stream events under a deterministic
per-step budget.
External capability calls remain ordinary host-call operations. Explicit
`--flow --value` inputs are sealed once into the selected Flow invocation;
`RuntimeStepInput` does not carry Flow arguments and later steps cannot rebind
parameter locals. Matrix/tensor low-level inputs use
`matrix/f32/<rows>x<cols>:<csv>` and `tensor/f32/<dims>:<csv>`; for example
`--value lhs=matrix/f32/4x4:1,0,...`. Unsupported flow syntax fails with a
runtime-lowering error instead of being silently dropped.

## Build

`arcw build [--manifest arcw.toml] [--profile PROFILE] [--target-dir DIR]
[--release] [--watch] [--patch-base old.awfb] [--json]` is the
profile-aware project build route. It loads the package selected by
`arcw.toml`, verifies it in dev or release mode, and writes the product AWFB
plus project metadata, the lowered runtime plan, and a build snapshot under the
selected target directory:

```text
target/arcweft/debug/<package>.awfb
target/arcweft/debug/<package>.project.json
target/arcweft/debug/<package>.plan
target/arcweft/debug/<package>.snapshot.json
```

`--target-dir` replaces the `target/arcweft` root before the debug/release
profile segment is appended. `--patch-base old.awfb` also writes a patch AWFB
under `patches/<package>-<base-root>-<target-root>.awfb`.

The project report uses package-relative names for `manifest`,
`selected_source` and each module's `source`. These names use `/` between
components. The same fields appear in `.project.json`. Diagnostics, output
artifact paths and the local cache root still identify locations on the host.

The bundle cache key covers the accepted runtime plan and its compilation
options, logical source identities, the selected profile's resources and the
included virtual files. The CLI collects each virtual file once. Its space,
relative path and bytes contribute to the key, and a cache miss packages the
same captured bytes. Moving an unchanged package preserves the key. Changing
an included asset invalidates it even if the source text stays the same.
Watch notifications trigger a new check of the inputs. Cache hit and rebuild
statuses in a snapshot describe that particular invocation.

Launch profiles may carry typed build and packaging policy. The manifest parser
accepts `[profiles.NAME.build]` values such as `incremental`, `tree_shake`,
`debug = "none"|"line-tables"|"full"`, `source =
"none"|"normalized"|"full"`, and `shared_hoist_threshold_bytes`. It also
accepts `[profiles.NAME.hot_reload]` (`mode`, `fallback`, `state`) and
profile-level content policy tables such as
`[profiles.release.content."content.chapter_two"]` with typed `residency`,
`placement`, and `compression` values.

Project and launch manifests resolve authored inputs in `assets/` and
`content/` beside `arcw.toml`. Mutable `save`, `temp`, and `export` files live
under the project-local `.arcweft/` state directory. See
[Authored resource and local state storage](../05-build-and-security/authored-resource-storage.md).

Release-mode project verification rejects dynamic `goto` targets, so release
builds require statically referenced flows.

`arcw build --watch` keeps the same build outputs current, watches the selected
project source, manifest/profile inputs, and the authored `assets/` and
`content/` roots, and emits patch AWFB artifacts whenever the
rebuilt target differs from the active base. Each rebuild compares the previous
and current build snapshots and reports module/query invalidation counts beside
the emitted patch. It is the artifact-writing watch path; `arcw run --watch`
additionally targets a local player/dev transport. With `--runner native`, the
run watch loop keeps an in-process native patch endpoint alive and applies each
emitted patch bundle to that endpoint; the sidecar `.transport.json` remains
available for tools or the standalone native player binary's
`--patch-transport` startup path.

An embedded Web player created with `create_arcweft_player_with_options` can
apply the same canonical patch through `handle.applyPatch(bytes)` with a
`Uint8Array`. The result exposes `applied`, the committed `generation` as a
JavaScript `bigint`, and the compatibility label. The patch leaves a running
original Flow and its presentation resources available when it is generational.
The Web player reports `restart_required` as a typed error when the session
requires a fresh player. `wrong_patch_base` reports a patch bound to a different
active artifact. Rejection preserves the session and its published input frame.

```bash
arcw build --manifest arcw.toml --profile game.release --target-dir dist
arcw build --manifest arcw.toml --watch
arcw build --manifest arcw.toml --patch-base dist/debug/game.awfb
```

## Bundle

`arcw bundle [<file.arcw>] [--manifest-path arcw.toml] [--profile NAME] --output game.awfb [--include-save] [--include-temp] [--include-export] [--json]`
packages the current source, executable bytecode, a runtime binding, required
host-call ids, adapter manifest bodies, adapter manifest ids, and selected
virtual files into an AWFB v1 product container by default. It is the explicit
single-source bundling route; `arcw build` is the profile-aware project route.
The bundle crate is Sans I/O; the CLI owns reading the source, reading
the authored asset/content roots and selected local-state virtual spaces, and
writing the artifact. Direct single-source commands resolve `assets/`,
`content/`, and `.arcweft/` next to the source; manifest/profile commands
resolve them from the manifest directory. Artifact paths are source
labels and relative virtual paths only, so generated bundle artifacts must not
carry host absolute paths. Inspection exports remain available with
`--format json`, `.awfb.json`, or the explicit TOML/YAML/MessagePack/CBOR/Avro
formats.

The runtime binding retains the compiler artifact fingerprint and the selected
entry Flow, if any. The build profile has its own field in the key.
In `bundle --json`, the runtime summary counts the executable Flow rows,
instructions, line-task groups and stream plans after linking the standard
View code. The top-level `bytecode_instructions` in both `bundle` and
`run-bundle` reports counts that same final instruction table.
With the same target, profile, package, source names, contents and included
resources, changing a parent directory or the output path preserves the
bundle bytes. For a standalone file the file stem supplies the package name,
so renaming the file can change its identity.
If a program has code but no more specific source locations, its bytecode
source map uses the authored path of the root module. The working directory
contributes no path components.

`asset` files are included by default. `save`, `temp`, and `export` spaces are
opt-in because they may contain local state. All packaged virtual file paths are
validated as normal relative components before encoding.

```bash
arcw bundle game/main.arcw --output dist/game.awfb --json
arcw bundle game/main.arcw --output dist/game.awfb --include-save --json
arcw build --manifest arcw.toml --profile game.release --target-dir dist
```

`arcw patch --base old.awfb --next new.awfb --output update.awfb [--json]`
is the offline patch-generation path. It compares two AWFB section indexes,
emits a `BundleKind::Patch` AWFB with a manifest, `PatchPlan`, conservative
compatibility class, and embedded changed-section payloads where available.
JSON output reports the base/target content roots, operation count, changed
section payload count, and compatibility label.

```bash
arcw patch --base dist/game-old.awfb --next dist/game-new.awfb --output dist/patches/game.awfb --json
```

`arcw sign-bundle --input unsigned.awfb --output signed.awfb --signer-id
release-key-main (--signing-key-file key.hex | --signing-key-hex <hex>)
[--key-epoch N] [--json]` appends a release signature envelope as the trailing
AWFB signature block. The envelope records the signer id, Ed25519 v1 algorithm,
deterministic key epoch, content root, bundle kind, and canonical AWFB signing
digest; the private signing key is read only by the CLI adapter. JSON output
reports the signed bundle path, content root, signing digest, key epoch, and
public key that release manifests can place in `trusted_public_keys`.

```bash
arcw sign-bundle --input dist/content/chapter-two.awfb --output dist/content/chapter-two.signed.awfb --signer-id release-key-main --signing-key-file keys/release-main.hex --key-epoch 4 --json
```

`arcw inspect <game.awfb> [--manifest] [--json]` verifies the AWFB
magic/version/header, manifest digest, section-index digest, bounds, duplicate
section ids, required sections, and section payload digests, then reports the
bundle kind, content root, manifest byte length, skipped optional-section
count, and section descriptors. `--manifest` includes the canonical manifest
bytes as UTF-8 text when possible. The command is an inspection path only; it
does not parse or execute bundled source.

```bash
arcw inspect dist/game.awfb --json
arcw inspect dist/content/chapter-two.awfb --manifest
```

`arcw cache stats [--root target/arcweft/cache/v1] [--json]` reports the
filesystem cache inventory: immutable object files and bytes, immutable record
files and bytes, lock files, temp files, and other files. `arcw cache verify
[--root target/arcweft/cache/v1] [--json]` verifies object path digests,
record path keys, record JSON schema, referenced object digest/length, and
reports every issue before returning a failing status for a corrupt cache.
Missing cache roots are treated as empty caches. `arcw cache explain <digest>
[--root target/arcweft/cache/v1] [--json]` explains cache entries matching one
64-character BLAKE3 artifact-key or object digest. `arcw cache explain
--logical <item> [--root target/arcweft/cache/v1] [--json]` searches records
that stored an explicit logical item label, such as release-bundle
`content-root:<digest>` records. `arcw cache prune [--root
target/arcweft/cache/v1]
[--apply] [--json]` reports safe removal candidates and removes them only when
`--apply` is present. The current prune set is intentionally conservative:
temporary files, object files not referenced by any valid record, and empty
cache shard/record/lock directories under known cache cleanup roots. `arcw
cache fetch --manifest game.awfr --content-root <digest> [--root
target/arcweft/cache/v1] [--json]` fetches one release-manifest bundle through
deterministic mirrors. The current adapter supports `arcweft-cache:` cache
hits, `file:` mirrors resolved relative to the `.awfr` file, plain `http://`
mirrors, and `https://` mirrors through the TLS-validating network adapter. It
verifies byte length and whole-file digest, stores the AWFB bytes as a
content-addressed object, enforces manifest-required AWFB signature-block
presence/size, and writes a release-bundle cache record so `prune` keeps the
fetched object. If the manifest lists trusted signer ids, the
signature block must decode as a release signature envelope with a trusted
`signer_id`. If the manifest lists trusted Ed25519 public keys, the envelope
signature payload must also verify against a matching key and deterministic
key epoch. Manifest `allowed_algorithms` defaults to `ed25519-v1` and is
validated before trusted-signer or trusted-public-key checks. HTTP and HTTPS
share the request adapter. Both apply the retry count, timeout from
`cancel_after_millis`, response-body byte budget, user-agent policy, and
HTTPS-only policy. Network mirrors that require unresolved proxy/auth/client
profiles are rejected by the default cache adapter instead of being fetched
without those policy requirements. Release signature envelopes are also bound
to the fetched bundle content root, bundle kind, and canonical AWFB signing
digest.

The cache fetch report records each mirror's URI, one-based attempt number
and status. A failed attempt carries `failure.kind` and the relevant data.
For instance, `candidate_too_large` reports `limit` and `observed_at_least`.
Files and network responses are read through the same byte limit even
when the size is unknown. If all mirrors fail, the loader error retains
the attempt history. Remote publication events use `retry_after_attempt`
to identify retries and retain the destination and staging keys of the
same artifact throughout the operation.

```bash
arcw cache stats --json
arcw cache verify --root target/arcweft/cache/v1
arcw cache explain 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef --json
arcw cache explain --logical content-root:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef --json
arcw cache prune --json
arcw cache prune --apply
arcw cache fetch --manifest dist/game.awfr --content-root 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef --json
```

`arcw run-bundle <game.awfb> [--patch update.awfb] [--entry entry.id] [--steps N] [--mode one-op|drain|game|server] [--max-ops N] [--json]`
checks AWFB magic/version before decoding the packaged bytecode, materializes
the packaged source and virtual files into a temporary CLI workspace for
source-local virtual I/O roots, then runs the same native task bridge used by
`arcw run`. It does not parse, typecheck, or lower the source again. `--entry`
may select another complete Entry already present in the bundle; bundle
execution does not rewrite an Entry into a Flow target or inject ambient Flow
parameters. The current implementation supports the standard CLI native file,
system-info, and internal scheduler adapters; custom profile adapter
implementations require an embedding runner to provide concrete host code.
Embedding runners use
`arcweft_runtime_host::run_bundle_file_with_native_adapters` or
`arcweft_runtime_host::run_bundle_with_native_adapters` with concrete
`HostAdapter` registrars. The bundle supplies the manifest host-call surface and
policy; the runner supplies executable host code for matching ids and receives a
typed `BundleRunnerReport` with phases, executor stats, native I/O stats, step
summaries, and final status.

`--patch update.awfb` expects an AWFB patch artifact whose base content root
matches the input bundle. The CLI validates and materializes embedded
add/replace/remove section payloads into patched AWFB bytes, then executes the
patched bundle through the normal runner. In this cut, patch application keeps
the base manifest bytes; JSON reports include the optional `patch` path when
this route is used.

JSON output includes `phases` for compile/package work on `bundle` and
read/decode/materialize/bytecode/run work on `run-bundle`. These counters let
CI and benchmark fixtures compare source execution against bytecode-bundle
execution without recording host absolute paths.

```bash
arcw run-bundle dist/game.awfb --mode drain --steps 8 --json
arcw run-bundle dist/game.awfb --entry entry.game.main --mode drain --steps 8 --json
arcw run-bundle dist/game.awfb --patch dist/game.update.awfb --mode drain --steps 8 --json
```

## CLI Entry Dry Run

`arcw cli <file.arcw> [--entry entry.id] [--steps N] [--mode one-op|drain|game|server] [--max-ops N] [--json] -- ARGS...`
executes a source-declared `entry cli` through the same Sans I/O runtime as
`arcw run`. If `--entry` is omitted, the source must contain exactly one
`entry cli`; multiple CLI entries require an explicit complete Entry ID. The
selected Entry's Flow remains zero-parameter. Trailing process arguments are
owned by the native CLI adapter and are available only through the checked
`cli.args() -> Vec<String>` capability. There is no ambient `args`/`argc`
binding and no `--value` path for Entry execution; `args.len()` derives the
count without a second value authority.

```bash
arcw cli tools/build.arcw -- --profile debug
arcw cli tools/build.arcw --entry entry.cli.main --json -- --profile release
arcw cli --manifest arcw.toml --profile cli.main --json -- --profile release
```

When `--profile` is used, `arcw cli` requires a `kind = "cli"` profile. The
command is a user-facing alias for the launch-profile context plus the typed
native CLI capability.

## Server Entry Plan

`arcw serve <file.arcw> [--entry entry.id] [--adapter NAME] [--listen ADDR] [--once] [--pure-backend auto|vm|aot|jit] [--pure-workers auto|N] [--pure-batch-min-len N] [--max-ops N] [--json]`
validates and exposes a source-declared `entry server`. Without `--listen`, it
is a Sans I/O adapter-plan command: it selects a server entry, lowers its routes,
verifies that route targets exist, and prints the method/path/flow table that a
host adapter should bind.

If `--entry` is omitted, the first `entry server` is selected. A server entry
must own a nonempty checked `route METHOD "PATH" -> @flow.id` plan. A `goto`
target is not converted into a synthetic wildcard route.

Routes that capture path parameters bind them explicitly to target flow
parameters:

```arcw
entry server @entry.http {
    route GET "/hello/:name" -> @flow.hello(name = :name)
}

flow hello(name: String) -> String {
    return name
}
```

Entry sealing resolves every authored destination to a checked Flow parameter
coordinate and every capture source to a route-segment capture coordinate.
The native HTTP adapter matches typed segments and produces the canonical
coordinate-addressed invocation; it performs no Flow-parameter name lookup and
does not provide an ambient `route_params` local.

```bash
arcw serve game/routes/server.arcw
arcw serve game/routes/server.arcw --entry http --adapter native-http --json
arcw serve game/routes/server.arcw --entry http --adapter native-http --listen 127.0.0.1:8080
arcw serve game/routes/server.arcw --entry http --adapter native-http --listen 127.0.0.1:0 --once --json
arcw serve --manifest arcw.toml --profile server.plan --json
```

When `--profile` is used, `arcw serve` requires a `kind = "server"` profile and
uses the profile's `source`, `entry`, `adapter`, and optional `listen` data. A
direct source path can still pass `--adapter native-http` to synthesize the same
temporary context explicitly.

With `--listen`, the CLI owns a minimal native HTTP adapter using `std::net`.
The adapter parses the request line, matches exact routes and `:param` path
segments, binds request data into the runtime as pure values, runs the target
flow in `RuntimeStepMode::Server`, and writes a plain-text HTTP response from
the returned flow value. Native HTTP binding remains outside `arcweft-core`; core
only sees deterministic `RuntimeStepInput` and produces deterministic runtime
output. The same pure backend selection used by `arcw run` is applied to route
flow execution. A listening native server requires the active adapter manifest
to provide the `http.respond` host call; otherwise the adapter reports a
manifest mismatch instead of writing a response. The route-plan report uses
`status = "planned"` to make that boundary explicit.

## Test / Bench

`arcw test` and `arcw bench` expose Sans I/O script test data. They parse,
lower, resolve, and typecheck the module before reporting test or bench status.
`arcw test` executes `scenario` tests through the headless runtime when the test
contains `goto @flow.id`; non-headless categories such as `visual` and `audio`
are reported as skipped until a player adapter owns those backends.
`arcw bench` validates bench declarations as headless plans. It requires a
`measure` section, accepts `setup`, `measure`, `assert`, and `report` sections,
measures headless `measure` bodies that name `goto @flow...`, and reports
per-bench `measured`, `validated`, `skipped`, or `failed` status in JSON.
An unqualified declaration, `bench @bench.id { ... }`, selects the headless
runner. An optional adapter registry name after the ID explicitly selects a
different execution owner, for example `bench @bench.audio audio { ... }`.
The accepted HIR target is retained directly in the script manifest and JSON
report. Headless execution reports adapter-targeted sections as `skipped`
without starting or measuring them. It still rejects malformed section plans
and missing `measure` sections. Unknown commands in a headless declaration
remain errors; command names never imply an adapter target.
`--value name=typed-value` supplies the complete input inventory of each measured
Flow, using the same parser and plan-owned parameter/type admission as
`arcw run --flow`. Missing, duplicate, unknown, or incorrectly typed inputs fail
before execution. Each warmup and measured iteration starts from the same
admitted unrestricted values; affine or linear inputs cannot be repeated.
`--iterations` and `--samples` require positive counts. Every warmup and
measured Flow iteration must reach Core's normal terminal state within
`--steps`; exhausting that limit or reaching a failed runtime state fails the
section. Diagnostics identify the phase, iteration, and cause. A failed section
publishes no partial timing or counter summary, even if earlier iterations
completed. Completion on the last permitted step is accepted. A separate
correctness run for `assert` sections must also complete normally before its
observations can satisfy expectations.
The actual matching `entry bench` declaration remains required. Pure-helper
measurements use their generated checked input series and reject `--value`.
The same native file task bridge used by `arcw run` and `arcw test` is active
inside measured headless bench iterations, so `fs.read_text`, `fs.read_bytes`,
`fs.write_text`, and `fs.write_bytes` can participate in correctness and timing
runs through source-local virtual paths. Bench deterministic counters include
median task requests, task events consumed, pure call counts, pure batch item
counts, pure thread-pool jobs, pure argument Vec allocations, pure batch
parallel policy checks, weighted work units, backend/small-batch skips, and
thread-pool build time in addition to executed VM ops. Native I/O counters include scheduler submitted/dispatched
task counts and `max_in_flight`, so `traverse(...).parallel(limit = N)` bench
sections expose both total task volume and bounded fanout behavior.
Measured bench runs go through the bytecode VM artifact boundary, and that
artifact preserves pure-helper metadata. This lets natural flow code such as
`for` loops that call `#[pure] fn` helpers report the same JIT/AOT compile and
zero-argument-Vec scalar-call counters as `arcw run --pure-backend ...`.
Renderer/audio driving, offline rendering/audio, and allocation counters remain
adapter work; adapter-only sections are reported as skipped.

`arcw toolchain-profile` measures cargo-based workspace toolchain commands
without recording host paths. `--command fmt`, `--command check`,
`--command check-full`, `--command clippy`, `--command test-build`, and
`--command test` can be repeated with `--repeat N`; JSON reports per-sample
timings plus median/min/max summaries for compile, typecheck, borrow-check,
lint, test build, and test regression tracking. It also accepts
`--command bench-003`, `--command bench-009`,
`--command bench-009-aot-object`, and mixed-width
`bench-033-width-{jit,aot,vm}` / `bench-040-width-{jit,aot,vm}`, optimized
`bench-033-width-{jit,aot,vm}-release` /
`bench-040-width-{jit,aot,vm}-release`, plus
`bench-033-width-aot-object` / `bench-040-width-aot-object` commands for local
path-free trend tracking of scalar pure JIT, nonuniform flat-batch pure JIT,
AOT object-artifact overhead, and exact-width integer/floating VM/AOT/JIT
behavior. Those commands keep benchmark stdout out of the profile JSON but
parse the benchmark JSON into an `arcweft_bench` summary with source label,
bench id, executor, runtime median elapsed time, per-op timing, JIT/AOT/VM call
counts, fallback count, argument-vector allocation count, borrowed argument
bytes, pure compile elapsed time, and object artifact
attempts/successes/failures/bytes. Flow-level `flow-math-*` commands also
record math call counts, selected backend counters, data movement counters, GPU
reuse counters, and the last Auto-policy reason in the same `arcweft_bench`
summary.

`arcw profile --json` reports compiler phase timings plus deterministic compiler and VM counters.
The `profile` member is the version 1 profile shared with the Native and Web players. It groups elapsed host time by source loading, HIR lowering, semantic analysis, verification, View and runtime-plan lowering, bytecode/AOT lowering, execution, and host ingress and dispatch. Each phase gives the sample count, total milliseconds, and maximum milliseconds. It keeps operation, pure-call backend, host ingress and request, and stop-reason counts alongside those wall times. An enclosing runtime update includes its child phases, so summing all phase times would double-count that work.

Use `arcw profile --coarse-only --json` as the calibration control. It uses the
same input, compilation, execution, and coarse timings and omits the detailed
`profile` member. Compare `runtime.steps`, `runtime.outcome` and any
`runtime.return_value` before comparing elapsed time. `--session-load` and
`--session-save-out` use the same native source checkpoint as the headless
runner. With detailed recording, `session_restore` covers checkpoint file
read, decode, and restoration. `session_capture` covers snapshot capture,
encoding, and file write. A restore with `--steps 0` reports the restored
status before executing the continuation.
Stop counts follow the VM's wait state. For example, an input wait lowered to a host call contributes to the host-call wait count even when the player resolves it locally.
The JSON includes read, parse, lint, HIR lowering, reference resolution,
readiness, typecheck, line-task lowering, runtime-plan lowering, and VM run
phases, plus AOT and bytecode lowering before execution. CLI runtime execution
goes through the selected executor boundary. Runtime-plan type validation runs
between runtime-plan lowering and executor-artifact lowering. The JSON also includes
`compiler.typecheck` counters for HIR items,
statements, expressions, type judgments, rule-family judgment counts, and a
bounded judgment sample for inspection, plus `compiler.borrow_check` counters
for borrow binding groups, borrow state snapshots/restores/merges, boundary
checks, escape checks, maximum active borrows, `compiler.bytecode` counters for
flow and instruction counts, and `compiler.aot` counters for linear/mixed
dispatch shape plus operation classes. `compiler.runtime_type_validation` reports
runtime flow op, expression, condition, guard, target, return, and judgment
counters. Runtime steps include executed op counts, event counts, emitted
source/stream events, line effects, diagnostics, and queue depths.
When runtime steps emit supported native file tasks, profile mode feeds the
completed task events into subsequent VM steps and records the resulting task
event counters.
Profile and bench JSON must not persist absolute local source paths. Runtime
pure configuration from `[profiles.NAME.pure]` is applied to `run`, `cli`,
`serve`, `test`, `bench`, and `verify-types --run`; explicit CLI flags override
the profile's `backend`, `workers`, `batch_min_len`, `object_artifacts`,
`math_backend`, and `math_wgpu_min_elements` values. `math_backend` controls built-in dense
matrix/tensor calls through the same runtime adapter boundary as pure helpers;
valid values are `auto`, `scalar`, `glam`, `ndarray`, and `wgpu`.
Native file task execution, line-plan child task markers, and source-level flow
`thread` markers go through the deterministic runtime scheduler before the CLI
adapter performs completion work. `native_io.scheduler` reports submitted,
joined, joined-completed, dispatched, completed, failed, cancelled, requested
cancel, current in-flight, and maximum in-flight task counts without recording
host paths. Read-only dispatched batches are completed on the native worker
pool, while writes stay ordered; `native_io.parallel_batches`,
`parallel_tasks`, `parallel_io_tasks`, `parallel_marker_tasks`, and
`parallel_workers` expose that adapter-side fanout without mixing real I/O and
scheduler marker volume.
Awaited `system.core_count()`, `system.thread_count()`, and
`system.available_parallelism()` calls are completed by the CLI adapter as
path-free system-info tasks. The native adapter reports physical cores for
`core_count`, logical CPUs for `thread_count`, and the current process
parallelism limit for `available_parallelism`.

The `arcweft-cli` crate also exposes a library runner:

```rust
arcweft_cli::run(std::env::args_os());
arcweft_cli::run_with_native_adapters(std::env::args_os(), &[register_adapter]);

let report = arcweft_runtime_host::run_bundle_file_with_native_adapters(
    "dist/game.awfb",
    &arcweft_runtime_host::BundleRunnerOptions::default(),
    &[register_adapter],
)?;
```

Additional static adapter registration functions receive the source path and a
`HostAdapterRegistryBuilder`; they register concrete implementations only.
Permission remains manifest-driven through the selected profile adapter context.
Bundle runner APIs return typed errors and reports instead of printing or
requiring CLI argument vectors.
LSP and other tooling can depend on `arcweft-runtime-host` for the same typed
runner options, adapter registrar signature, stats, and report shapes without
depending on the CLI argument parser or binary target.

## JIT

`arcw jit check` runs both the typed AOT pure-helper plan and the native
Cranelift pure-helper adapter against the VM reference backend. The current
executable subset covers deterministic `i64` arithmetic, integer comparisons,
value-producing `if`, lexical `let` bindings, and selected local bindings
passed as runtime `i64` inputs. The native call boundary currently supports 0
to 4 runtime integer inputs. This bounded subset defines the current
conformance and timing surface for
pure-helper lowering:

```bash
arcw jit check --json --iterations 1000 --warmup 10 --samples 5 --input-seed 0
arcw jit check --case branch-mix --json --julia --iterations 1000 --warmup 10 --samples 5 --input-seed 11
arcw jit check --case let-chain --json --iterations 1000 --warmup 10 --samples 5 --input-seed 17
arcw jit check --case four-input-mix --json --iterations 1000 --warmup 10 --samples 5 --input-seed 13
arcw jit check game/scripts/math.arcw --helper score --json --input-seed 7
```

The builtin cases cover a small score function, a branch-heavy arithmetic mix,
a lexical `let` chain, and a four-input arithmetic/branch mix. The JSON includes
workload metadata, VM/AOT/JIT result equality, AOT and JIT compile elapsed time,
repeated AOT/native-call elapsed time, a JIT-compiled batch loop over the same
deterministic input series, VM elapsed time, sample min/median/max,
per-iteration median time, speedup ratios, deterministic accumulators, dynamic
input binding names, and pure helper stats. The measurement loop sends
deterministic varying integer inputs through the typed AOT plan, compiled
native function, JIT batch loop, and VM reference.
`--input-seed` selects the deterministic input series and is emitted in JSON so
repeated runs can be compared without embedding local paths. It does not include
source paths.

With a source path, `arcw jit check` checks the module normally, selects a
`#[pure] fn` helper by `--helper` or by uniqueness, lowers its expression body
or simple local-`let` statement body with a final value or tail `return` to a
pure-helper request, and reports `"helper_source": "source"` without including
the local path in JSON.

```bash
arcw test game/routes/opening.arcw
arcw test game/routes/opening.arcw --json
arcw test game/routes/opening.arcw --steps 32 --json
arcw bench game/routes/opening.arcw
arcw bench game/routes/opening.arcw --json
arcw test --manifest arcw.toml --profile test.opening --json
arcw bench --manifest arcw.toml --profile bench.opening --json
```

Profile mode requires matching `kind = "test"` or `kind = "bench"` respectively.
Dedicated commands remain convenient user-facing aliases, but their semantic
source, entry, and adapter context comes from the resolved launch profile.

Headless scenarios support `expect.no_assertion_failures()`,
`expect.signal(@signal.id, value)`, `expect.log(.level, contains="text")`,
and `expect.file(path.save("output.txt"), equals="expected")`. A file
expectation uses the same virtual file roots as the executed source.
A failed read and a successful read with different contents have distinct
diagnostic codes.

In `arcw test --json` and `arcw bench --json`, each script or section
`diagnostics` entry is an object. Use `code` and the associated fields for
automation. `message` is the human-readable explanation.

| Code | Data for callers |
| --- | --- |
| `unsupported_command` | `name` of the unhandled command |
| `unsupported_expectation` | `method` if available |
| `expectation_mismatch` | The typed `expectation`, including its `kind` |
| `file_read` | Virtual `path` that could not be read |
| `pure_helper` | `helper` and `failure.kind`, including `missing`, `ambiguous`, `external_effects`, `unsupported_abi`, or `budget_exhausted`. Budget errors include `failure.max_ops` |
| `bench_iteration` | `phase` (`warmup` or `measured`), one-based `iteration`, and `failure.kind`. A `step_limit` carries the limit. A `failed` iteration carries `steps_run` and the runtime `diagnostic` |
| `sample_capacity` | Number of requested `iterations` |

A failed warm-up or measured iteration discards partial timing samples.
A failed assertion after successful measurement retains the completed
measurement and identifies the assertion that failed.

Bench declarations use the same expectation calls inside
`assert { expect.*(...) }` sections. After a runnable
`measure { goto @flow.id }` section is measured, `arcw bench` performs one
additional headless correctness run and fails the bench if any assert section
does not match the runtime observations. Bench JSON also includes the same
compiler phase timings and type, borrow, runtime-type, bytecode, and AOT counters as
`arcw profile`, so runtime measurements can be interpreted alongside
compilation and checking cost. `arcw bench --executor aot` uses the same
typed AOT runtime boundary as `arcw run --executor aot`, and measured
runtime sections record the selected executor in JSON.

Bench `measure` sections can also target a checked pure helper:

```arcw
#[pure]
fn score(base: i64, bonus: i64) -> i64 {
    if base >= 3 { base * add(bonus, 2) } else { 0 }
}

bench @bench.score {
    measure iterations = 1000 { pure(score) }
}
```

For `pure(name)` measurements, the compiler selects exactly one accepted
function declaration in the current semantic generation. Unknown or ambiguous
selectors, external effects, suspension, and unsupported measurement ABIs fail
explicitly. The native conformance workload supports the complete direct `i64`
ABI with zero to four inputs; a zero-input helper is still invoked once per row.
`--max-ops` is the per-invocation VM control budget, including executable VM
fallback in the configured runtime batch. The configured batch admits physical
completion only when the existing owning total/control-cost projection fits the
budget; otherwise it invokes the bounded VM and reports actual VM/fallback
counters. Native timing measurements follow the same successfully bounded VM
input series, including conformance and warmup. The JSON records `input_seed`
and `vm_max_ops`; warmup executions are excluded from timing and measured batch
counters. Unsupported native conformance fails the requested measurement; it
never substitutes a VM result under an AOT/JIT label.
For `pure(name)` measurements, `arcw bench --json` runs the VM reference, the
typed AOT plan, the native Cranelift JIT, and the JIT batch loop with
deterministic generated integer inputs. The report includes conformance,
per-backend timing samples, compile time, accumulators, and speedup ratios
without recording the host source path. It also includes a `runtime_batch`
section driven by `--pure-backend`, `--pure-workers`, and
`--pure-batch-min-len`; that section uses the normal runtime accelerator batch
API and reports compile counters, resolved workers, thread-pool jobs, argument
allocations, and timing samples. The manifest preserves the declaration ID,
kind, source span, and call-based body rows so CLI, LSP, headless player
adapters, and Agent tooling can share one planning schema without reparsing
source text.

Line-plan lowering must not silently drop parsed syntax. Cue syntax such as
`at(0.35s): ...` is lowered into Sans I/O line task data. Items not represented
in the runtime model fail `arcw check` with a `LinePlanLowerError`.

## Formatting

`arcw fmt` is syntax-only and preserves authoring sugar such as `with:`. Its
rich-text output uses the current typed content-call surface:

```bash
arcw fmt game/routes/opening.arcw
```

Typed content calls include `#strong()[...]`, `#layout(.vertical_rl)[...]`,
`#fx(shake(...))[...]`, and
`#object(id = @.id, type = Type, ...)[...]`. Unknown selectors and malformed
input use ordinary current grammar and semantic diagnostics; the formatter has
no removed-spelling reader or rewrite. Markers and host/timeline point actions
remain bracket actions, while `#[expr]` and the retained natural/ASCII ruby
forms are preserved.
The runtime/debug form keeps the originating proxy declaration as typed
metadata. Agent observe and hit-test report both the resolved proxy `type_name`
and the declaration provenance (`struct_name` plus `text_proxy` /
`rich_text_proxy` attribute family), so CLI clients can debug custom text
objects without guessing whether a value came from inline attributes or a
declared proxy default.

Declaration linting uses the same diagnostic names as LSP. Source-level
lint names are domain namespaces, while JSON diagnostics and CI logs also carry
stable numeric codes:

```text
AWF0101 style::redundant_decl_identity
AWF0102 identity::decl_binding_mismatch
AWF0103 style::explicit_decl_id
AWF0104 style::generated_surface_form
```

Default CLI labels are `warning` for `style::redundant_decl_identity`, `error`
for `identity::decl_binding_mismatch`, `hint` for `style::explicit_decl_id`, and
`info` for `style::generated_surface_form`.

`flow @flow.opening opening(...)` and
`source @source.http_requests http_requests: ...` are fully elaborated source
forms. The parser accepts them, while check and LSP report
`style::redundant_decl_identity` for hand-written source. Generated source can opt in with `#[generated]` or
source-level `#![generated(...)]`; specific lint rewrites can be suppressed with
`#[allow(style::redundant_decl_identity)]` or source-level `#![allow(...)]`. A mismatch such as
`flow @flow.opening start(...)` reports `identity::decl_binding_mismatch` and is
not rewritten automatically.

The flow/module warning (`AWF0002`) requires an explicit `mod` declaration
with a different final segment. `#[allow(AWF0002)]` and
`#[allow(id::flow_module_mismatch)]` select the same warning. Warnings
counted by `arcw check --json` exclude hints and informational diagnostics.
See [attribute syntax](../01-language/grammar.md) for the scope of a directive.

Proof headers follow the same policy: `proof @proof:.opening opening(...)` is
accepted as an explicit identity form, while `proof opening(...)` is the
canonical hand-written spelling. A redundant explicit identity produces the
same warning; it is not rejected by parsing.

The formatting command must preserve IDs, source anchors where possible, comments,
and stable child entity slots. They must never renumber dialogue or choice IDs
as a side effect of editing.

Relative IDs remain author-facing source syntax and are not expanded by default.
The CLI exposes no ID-materialization command. `arcw fmt` remains a dry run by
default and writes only with `--write`.
