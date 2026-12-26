# Product AWBC `RuntimeStepResult` Parity Contract

## Status and scope

This document defines the durable product-runtime contract for executing canonical
AWBC through the shared `RuntimeStepResult` boundary. Canonical AWBC remains the
only executable payload of a decoded Game-product AWFB. Structured bytecode
remains a development/source compatibility tier and is not consulted as product
executable truth.

The contract is Sans I/O. `arcweft-core` advances deterministic state and emits
typed requests. Runtime-driver, runtime-host, and player adapters perform host
work and return typed results in a later step.

## Ownership

| Concern | Owner | Reason |
|---|---|---|
| Canonical executable tables, IDs, resume points, maps | `arcweft-core::awbc` | AWBC is a core data/runtime ABI. |
| Compact fiber registers, frames, suspension state | `arcweft-core::awbc::fiber` | The state is part of canonical execution, not host orchestration. |
| Opcode and terminator execution | `arcweft-core::awbc::vm` | VM behavior is independent of product hosts. |
| Projection into `RuntimeStepResult` | `arcweft-core::awbc::product_step` | One adapter owns ordering, status, requests, diagnostics, and statistics. |
| Runtime-plan to AWBC lowering | `arcweft-runtime-plan::awbc_lower` | Lowering requires inventory, source maps, display maps, and diagnostics. |
| I/O and capability fulfillment | runtime host/player adapters | Core emits data; adapters perform side effects. |

`arcweft-bundle` remains a data/codec crate. It neither lowers source nor drives
execution.

Callback owners and scheduled capture packets have one live owner. The product
adapter checks the complete callback invocation and line-command batch before
moving either owner into a child. A failed preflight leaves the source packet
and callback in place and publishes no partial child or callback activation.

## Entry and Flow invocation ABI

The selected `AwbcEntry` owns an exact checked target. A direct Entry target is
zero-parameter; it does not receive ambient host values. A checked route owns a
complete mapping from typed route-capture coordinates to typed target Flow
parameter coordinates. Explicit low-level Flow tooling likewise resolves its
adapter input once, emits a complete canonical coordinate inventory, and seals
an affine `RuntimeFlowInvocation` before executor construction.

The structured executor validates the complete coordinate inventory against its
plan-owned Flow parameter schema. Product execution resolves the typed Flow
identity through its original AWBC Flow binding and revalidates the moved input
packet against that executable's function signature. Both initialize the first
frame transactionally. An explicit Flow starts with its actual function origin;
it does not manufacture an Entry or select a route. The Product executor retains
the original program Arc and any validated bundle Content template proof.
`RuntimeStepInput` contains event/result ingress only: it does
not carry Flow arguments, cannot overwrite parameter locals, and cannot retry a
different invocation after execution begins. AWBC derives the expected
parameter types from the selected target function signature; Entry and route
records do not retain a second signature copy.

Native Flow roots derive their joint type/effect instantiation from the actual
FunctionSite input ABI, including an empty parameter tuple. Formal patterns
transfer the admitted input owners by the same rule as ordinary function calls;
the root environment retains that exact function context through suspension and
restore. Stateful startup uses the same boundary for its initial state input.
A goto carrying no arguments validates the target's empty input ABI before
unwinding. After the old Flow's cleanups finish, it discards the old root locals
and installs the target function context before executing a target operation.

Ordinary internal call frames use their own checked positional call ABI. Tail
calls replace the active frame only after that argument validation succeeds.

### Fiber origin and admitted programs

`AwbcFiberRoot` retains the invocation origin independently of the current
callee cursor: an actual Entry, an admitted `RuntimePureProgramId`, a standalone
internal function, or an empty execution. Internal functions and admitted
programs do not synthesize an Entry ID. Entry invocation retains its complete
target validation; program invocation resolves the unique verified program
binding and its complete function signature.

Product admission keeps the [verified resume conditions](../05-build-and-security/product-awfb-bytecode.md#resume-conditions)
with the immutable executable. A checkpoint uses the current cursor of the
active frame and the exact return cursor of each caller. It checks the values
that would occupy the registers after a projected instruction against the
conditions at its next cursor. During unwinding the remaining scopes must
form a prefix of the verified stack. Other frames require an exact match.
A change of program also changes the authority for these checks, while all
retained values continue to share the enclosing resource allowance.

A private instruction checkpoint records the declared register count and
each occupied place with its original index. A record with moved fields
retains its identity and remaining children, even when every child has moved.
Rollback reinstates the gaps and trailing vacant slots before replacing the
live frame. This also applies to the destination frame of a pending Flow
transfer. The full register inventory is checked and charged before capture.
The private checkpoint has no decoder and cannot be cloned. A public save
still contains every register in layout order.

A directly launched Flow keeps its original function origin across `goto`.
The current root frame may then belong to another exact Flow binding in the
same program. Live checkpoints, inert restore, and terminal-result admission
apply this same rule; ordinary function and program origins still require their
exact declared root. Selected-entry lowering discovers static Flow targets
through the function-body emission queue, including transfers inside called
Flows, closures, and line-task functions. A dynamic Flow target requires the
complete admitted Flow inventory.

An independently spawned child retains its actual function root. Its existing
typed execution owner carries its parent, dialogue and task relationship;
the child's function is not substituted for the parent's original program.

Owned program activation preflights all inputs before moving any value into the
frame. Rejection returns the complete owned input packet. Execution and backend
calls begin only during budgeted stepping. Borrowed adapters require transitively
unrestricted inputs before copying them into this same owned activation path.

A raw owned input carries a detached value, not a published line ledger.
`RuntimeValue::validate_detached_custody` traverses the complete value graph and
rejects line handles before that input packet is consumed. External Need
identities remain valid. The detached result-taking API returns a typed error
for a resource-bearing value and retains both the value and its owning executor;
it cannot export a line handle while leaving its ledger behind.

The retained executor's producer registry also owns the context of its admitted
Needs. Detached result export rejects any such Need, including one nested in a
value or closure, with its original path. External Need identities that have no
producer in this executor remain detached inputs/results. This classification
shares the value resource-graph traversal with line-handle custody checking.

`continue_program` consumes a completed executor and an ordered
`RuntimeProgramInput` packet into another admitted program on the same executable
lease. `PreviousResult` consumes the complete old result exactly once;
`Detached(value)` supplies other positional inputs after custody preflight.
The complete ABI and binding patterns are checked by borrowing that packet.
The executor retains its published ledgers, Need producers, publication
frontiers, generation, observations, streams and identity counters. Completed
AWBC frames may retain Copy values; affine values or unfinished cleanup in those
frames prevent continuation. A fresh AWBC root frame advances the retained
frame-instance frontier instead of reusing an earlier frame identity.

Registry ownership is authenticated even when before/after slots are equal;
an authenticated no-op does not advance a revision. Argument placement and
ledger reconciliation form one transaction. Rejection after placement drops
the candidate before restoring the original executor and external inputs from
inert rollback images. No backend or host execution occurs during activation.
The Need registry uses `Resume` for public saves and `Rollback` for private
transactions on both tiers. `Resume` prepares the original dispatches for
restartable Host work and executing or unacknowledged `HostMetadata` Programs.
`Rollback` preserves the accepted submission frontier of the current process.

Live admission, private rollback and public save restore use the same
dialogue receiver check. The activation ID identifies the receiving fiber.
Its original Dialogue instruction authenticates the content, target type and
result binding. An activation fiber must be allocated after its receiver.
Each waiting receiver must have its matching activation before restore can
reconstruct owned values.

An activation can suspend at another Dialogue instruction. Product follows
the receiver chain to drive the innermost activation, retaining the suspended
parent's original result binding and resume point. The version-one save
retains both the pending dialogue packet and the active receiver relation at
their respective step boundaries. A Line registry belongs to its activation,
and Flow registry access follows that activation's receiver ancestry.
An optional read of an absent row produces `None`. A required read or drop
of an absent row traps with `MissingRegistryValue` (wire tag `11`, parity
label `missing_registry_value`). The step reports a runtime diagnostic.
The absence of the execution scope itself is a separate admission error.

A line handle returned to an activation retains the issuing dialogue's
identity. Moves and drops update the exact receiving fiber slot and the
issuer's published ledger together. A release command remains correlated
with the issuing dialogue even when the receiving activation triggers it.
Restore checks a published handle in a receiving activation against its
physical slot before constructing the live frame.

A pending stage operation can retain an affine value while awaiting its
host receipt. Save admission checks the original instruction, destination,
issued command and lease together. In the version-one JSON save, lease
journals use the site and issuance ordinal as the object key, and command
journals use the command sequence. The row retains the complete identity,
and the decoder checks the key against it.

Published dialogue registry metadata has one movable owner independent of the
executor's released frame type. A registry may enter that published transfer
phase only when every activation is published. Active or in-flight state rejects
the transition with the original owner intact. The transition moves ledger,
revision, issuance and command-result history together and does not clone a live
value or create another registry authority.

The fiber terminal owns a completed program result until the caller takes it
once. Status labels carry no live result owner. The result participates in
`ProgramResult` ownership reconciliation and the inert save snapshot. Restore
authenticates the origin against the retained executable tables and verifies
the original program/function frame even while its current cursor is in a callee.
The saved root must match the selected invocation, and a retained program result
must match that root's exact function result type. Unit is a typed return value;
an absent program result is rejected rather than synthesized.
Foreground session restore requires an actual Entry origin; it does not treat a
program or internal function as an Entry. Snapshot shapes evolve in place at
contract version `1`.

## Pure helpers and intrinsics

Product execution receives the caller-provided `RuntimeCallBackend` through the
same facade method as structured execution.

- Intrinsics are resolved from their canonical AWBC public identity and routed
  through the existing runtime call evaluator.
- External call identities retain the exact checked callable ID and the selected
  registration declaration: provider, export kind/key and overload. Method keys
  retain their semantic receiver identity. Canonical AWBC and Native body
  metadata preserve this linkage; adapters select their declared exports from
  it. An authored alias or display label is not an implementation selector.
- Pure helpers expose a `RuntimeCompactPureHelper` descriptor containing stable
  helper ID, public name, arity, and scalar-evaluation capability.
- A backend may return `Some(result)` from `call_compact_values` to select an
  accelerated implementation.
- Returning `None` selects the verified compact-function fallback.
- Backend failures remain deterministic runtime failures.
- Per-step backend deltas and compact-fallback counters are combined with
  saturating arithmetic in `RuntimeStepStats::pure`.

No product adapter reconstructs a structured helper expression and no product
player depends on compiler crates.

## Explicit progression

Dialogue and choice never auto-resume.

### Dialogue

A dialogue terminator:

- emits the line event and mapped line effects once;
- records `FlowFiberStatus::Dialogue` with line identity and task-group state;
- starts eligible line-task nodes in deterministic node order;
- returns `RuntimeStepStopReason::Output` when presentation or host work is
  emitted;
- resumes only after an explicit routed input whose trigger denotes dialogue
  advance and whose optional payload matches the active line;
- runs cancel/cleanup nodes exactly once when progression cancels the active
  line-task group.

### Choice

The Flow evaluates each visited condition once into a typed boolean local.
A branch that was skipped has neither outcome. The terminator reads these
locals from its active frame and freezes one state per original source row.
Only visible rows are presented. A disabled row has no selection action.
A menu with no eligible row transfers to its fallback or fails before
suspending. The [language rules](../01-language/grammar.md#choice)
define the difference between absence, visibility and eligibility.

Each presentation receives a fresh nonzero `ChoiceInstanceId`. The
`choice` event carries `InteractionPayload::Choice` with that instance and
the selected option’s public ID. A stale, disabled, hidden, unknown or
ambiguous selection emits an input diagnostic and leaves the wait intact.
Re-entering the same Flow issues a new instance. The runtime uses the
original source ordinal for transfer and effects. A successful selection
emits a single `ChoiceSelected` event and resumes once.

Text-driven tools first check for an exact public ID. Otherwise a unique
visible label may be resolved to a selection. A disabled match fails and
an ambiguous label cannot pick the first row. Automated input and replay
retain the resolved selection. A restored menu must agree with its issuing
operation, saved activation, retained booleans and active suspension.
Restoration evaluates no authored conditions and imports no executable
targets from the presentation.

## Await and await-many

`AwbcTaskPlan` carries both a stable task public ID and a stable need ID. This is
part of AWBC codec version 1.

Single await:

- emits a task request at most once for a stable task ID;
- preserves task and need IDs in flow events/status;
- consumes normalized progress, ready, error, and cancellation events;
- binds ready values through the suspended pattern transactionally;
- retains the suspension on non-terminal progress;
- maps terminal errors/cancellation to deterministic diagnostics and status.

Await-many:

- owns item order, result slots, next index, in-flight entries, and concurrency
  limit in compact fiber state;
- fills free slots in ascending item index order;
- correlates events by stable task ID;
- retains partial results and deterministic progress;
- resumes only when the configured completion rule is satisfied;
- writes the result sequence in input item order.

## Host calls and effects

`RuntimeStepInput` carries typed `RuntimeHostCallResult` values and
`HostRequestBatch` carries typed `RuntimeHostCallRequest` values. A request has a
stable generated ID, capability, operation, arguments, mode, and deterministic
flag.

- Immediate mode may be fulfilled from the current input or suspends if no
  matching result is available.
- Suspending mode always returns control to the host until a matching result is
  supplied.
- Stale results do not resume a different call.
- Unsupported, rejected, and failed outcomes retain their typed error kind and
  become host/capability diagnostics.

Every `AwbcEffectKind` is handled explicitly by its inherent mapping method.
Existing line-effect variants are projected directly. Effects requiring a host
capability but lacking a typed payload produce a typed unsupported-capability
diagnostic; no variant is silently dropped.

## Content and stream state

Ensure-content observations are de-duplicated by canonical content ID and emit a
typed request containing public content identity and resource metadata.

External capability operations returning `Stream<T, E>` are ordinary host-call
requests. Capability adapters normalize permission, cancellation, queue, and
replay behavior before returning typed stream events; the product step does not
own a second Source state machine or handler table.

Stream behavior:

- every stream owns a monotonic sequence counter;
- yield and close observations are projected in VM observation order;
- close is idempotent in both compact and facade state;
- resuming after a budget or host suspension does not re-emit prior stream
  observations.

## Budget and stop reasons

Host `max_ops` and compact fiber quantum are separate limits.

- The product adapter asks the VM to execute one compact instruction at a time so
  output and suspension boundaries can be observed without duplication.
- Fiber quantum may cause the VM to emit `BudgetYield`; host `max_ops` limits the
  amount of work performed by one `RuntimeStepResult` call.
- `OneOp` returns after one attempted operation.
- drain/game/server modes stop at visible output, host request, blocking
  suspension, terminal state, or host budget exhaustion according to their
  policy.
- `BudgetYield` returns `BudgetExhausted`, resumes through its canonical resume
  point on the next step, replenishes the quantum, and does not replay prior
  observations.

The only valid stop reasons are `OneOp`, `Output`, `Blocked`,
`BudgetExhausted`, `Done`, and `Failed`.

## Traps, maps, and partial output

VM runtime failures are converted into a typed `FiberTrap`. A trap records the
compact source-map ID attached to the current block/instruction when available.
The product adapter resolves that ID through AWBC source tables and produces a
`RuntimeDiagnostic` containing:

- stable category (`Input`, `Type`, `Pattern`, `Host`, `Capability`, `Budget`,
  `Internal`, or ordinary runtime);
- message;
- source label;
- byte range;
- optional source anchor.

Output already emitted before a verifier-safe runtime trap is retained in the
same `RuntimeStepResult`; the fiber becomes failed and cannot accidentally
resume through a stale host event.

## Statistics and facade state

After every step, the adapter synchronizes the shared `FlowFiber` facade:

- status;
- root environment;
- observation state;
- stream states;
- line cursor.

`RuntimeStepStats` reports executed operations, pending work before/after, child
fibers, pure/backend counters, input event counts, emitted stream/line and audio
counts, and diagnostics. Counts are derived after output projection so
host-visible vectors and counters cannot disagree.

## Product safety gates

A product merge must retain all of these gates:

1. decoded Game-product AWFB execution selects `ArcweftExecutionTier::AwbcProduct`;
2. product execution never reads `bundle.bytecode.program` as executable truth;
3. product hosts do not construct `BytecodeVmExecutor` directly;
4. `arcweft-bundle` remains Sans I/O and compiler-independent;
5. ordinary source fixtures lower to AWBC with an empty product-step blocker
   inventory;
6. every unblocked family has differential coverage at the
   `RuntimeStepResult` boundary.
