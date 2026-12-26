# 非同期・scheduler・Need

## TaskSpec

```rust
pub struct TaskSpec {
    pub generation: GenerationId,
    pub producer: NeedProducerInstance,
    pub class: TaskClass,
    pub priority: TaskPriority,
    pub cancel_scope: CancelScopeId,
    pub policy: TaskPolicy,
    pub outcome: TaskOutcomeContract,
    pub request: TaskRequest,
    pub debug_label: String,
}

pub enum TaskRequest<P = RuntimePayload, S = RuntimeTaskSource> {
    Host(HostTaskRequest<P>),
    Program(S),
}
```

Runtime adapter tasks are created through `ensure_task`; same-key tasks join
instead of creating duplicate backend work. Arcweft source-level `thread`
blocks execute as program-owned fibers whose task requests retain their original
Source. They do not require an adapter host-call declaration.

`NeedProducerDefinition` owns the shared original function, family, contract,
task-plan coordinate, site, handle type and scheduling policy. `TaskHandleType`
contains the language carrier (`Need` or `ThreadHandle`) and its exact payload
identity. The producer-instance transcript and version-one source codec commit
both fields. `FlowOp::ProgramTask` stores
that definition directly and checks its result binding against the declared
carrier and payload. The operation also owns an explicit `ProgramTaskDelivery`:
`HostMetadata` (tag 0) publishes launch/retirement metadata, while `LocalOnly`
(tag 1) keeps both inside Core. This choice is independent of the carrier and
backend. It participates in the original semantic transcript and version-one
source grammar; AWBC rows must carry and match it before a Source lease is
returned. Missing fields and unknown delivery tags are rejected.
Source-level Thread producers declare `ThreadHandle<T>`;
ordinary Program Need producers declare `Need<T>` on the same operation.

The owned Core preflight operations preserve this distinction between a value's
type and its actual custody. `CoreRequireUnrestricted` has a pure identity
signature `T -> T`: it checks the complete retained value graph and returns the
same owned value, without allocating a replacement or duplicating captures.
Only successful execution supplies the verifier's unrestricted Copy proof.
Native evaluation, pure evaluation and the AWBC VM execute this check in Core;
the VM cannot delegate its authority to an intrinsic host.

`CoreFanoutInputs` takes an owned finite collection and a positive `u32` limit,
and returns that exact collection with its count and limit as `usize` values.
It rejects zero or an invalid input packet before consuming the packet, moves
affine elements without copying them, and starts no task. Source and AWBC ABI
admission preserve the exact collection identity, limit width and result shape.
Traversal's positional representation exposes its exact source and callback
field types to construction, matching, projection and Copy-proof propagation;
destructuring the pair does not grant Copy permission to its callback.

`NeedProducerTemplate` combines the same definition
with a Host request only for producers that actually construct Host arguments.
Program task semantic endpoints and private source encoding contain no synthetic Host
capability, operation or request arguments; their captures retain their original
program roles. AWBC Host request kernels admit only actual Host templates;
they cannot certify a program body by returning an empty Host argument tuple.
The common Q definition records each Program capture's original type, source
order and local/capture/Need provenance through capture roles. It checks the
complete role allowance before constructing those metadata rows.

AWBC task plans keep scheduling and `TaskHandleType<AwbcTypeId>` in one common
row. This retains both the language carrier and its exact Ready payload type;
execution kind does not determine the carrier. Host rows require `Need<T>`.
`AwbcTaskPlanExecution::Host` owns the Host request projection, signature,
arguments and closed Host plan kind. `Program` owns the original expected
task-plan key, its `ProgramTask` kernel and the source-ordered capture transfer
modes. The version-one wire grammar encodes
this distinction directly; a Program row has no synthetic Host argument packet.
Its Source admission resolves the key in the retained original executable and
checks the Program task operation, generated task-body definition, scheduling,
carrier, payload, and complete capture type relation. The carrier must match
before capture types are traversed or an original Source lease is returned.
Capture metadata must preserve the original local, source order and
`ExternalBinding` kernel ingress. Each original Program capture separately
declares `Copy` or `Move`; its version-one semantic and wire tag is respectively
0 or 1, and other tags are rejected. AWBC rows must carry the complete mode
inventory and match the original Source before capture types are traversed.
Owned kernel input does not grant a language Copy or Move operation. One caller-owned semantic
meter bounds this work before a Source lease is copied. An assertion or decoded
row alone grants no execution authority, and ordinary function roots and calls
cannot enter a `ProgramTask` kernel.

`RuntimePlan::task_program_body` gives code generators a borrowed projection of
the actual sealed Program task operation and its enclosing declaration. Its shared
`RuntimeTaskSourceReadContext` bounds cumulative Source lookup work and remains
rejected after an invalid lookup. The projection contains the original capture
order, body and producer; it grants neither a launch receipt nor a runtime task.

Generated AWBC Program kernels use `AwbcFunctionTypeContext::ProgramBody` to
retain the enclosing invocation's type and effect binding while accepting the
original capture ABI. Ordinary callables use `Signature`; these contexts are
not interchangeable. The original Source checks both the lexical owner and
the complete invocation effect set.

`StartProgram` names the admitted task-plan row and a typed destination whose
carrier and payload match that row. A Thread Source declares `ThreadHandle<T>`;
changing only the AWBC row to `Need<T>` fails original Source admission.
Source-level Thread captures select Copy and require actual unrestricted custody.

`RuntimeProgramTaskTemplate` owns a Program's producer, delivery, capture ABI,
and executable body together. Construction seeds and admitted operations use
the same template shape with their respective local and operation coordinates.
Compiler body reads and runtime launch admission borrow that template from
the actual Source endpoint. This ownership does not change the version-one
Source field grammar or grant capture Copy permission.
An explicit Program Move capture stays owned by the parent during preparation.
The product executor prepares the child, authenticates the original Source and
captures, and admits the actual launch receipt before committing the parent
write, child queue, quota and identity cursors. Only then does it move captured
values into the prepared child frame. A rejected Source, capture, receipt or
result binding preserves the parent values and launch state. Duplicate moves
from one register are rejected; successful moves clear the source registers
before the destination handle is written, including when those registers alias.
Copy requires actual value custody and is never inferred from a type identity,
language carrier or backend. Program kernels require a Task
fiber root owned by that accepted launch. A returning child retains its result
until attached descendants retire, then transfers the value to the common
producer registry. Saved child metadata records the handle and parent identity;
restore must resolve the actual executing launch and validate the original
Program row, generation, code owner and parent relation.

Product value restoration carries the admitted original Source and the same
retained-group allowance through registers, suspended waits, callbacks, Root
state and producer results. Nested values borrow that context; they do not
decode another executable or receive a new Source allowance per handle. A
retained task uses its actual original executable with the enclosing group's
remaining allowance. A newly accepted Thread handle enters its destination as
an owned value; this transfer does not grant Copy custody.

Native Thread operations also own a checked `ThreadHandle<T>` result pattern.
Statement use has a typed discard pattern; value use binds the actual accepted
task receipt. Child preparation checks the original Source and captures without
changing the parent environment. The journal admits the receipt and runs the
fallible result binding before inserting its Program launch. Binding rejection
or unwind rolls back the receipt and ordinal frontier. Successful admission
then transfers explicit Move captures and publishes the prepared child, parent
bindings, quota and continuation. TaskSpec retains checked metadata rather than
copies of live captured values. The child lexical root contains only its
declared captures and retains the enclosing authenticated type/effect context;
uncaptured parent locals and parent control frames do not enter it.
The result pattern participates in the common operation traversal and the
version-one source grammar, including counted preflight and materialization.

The value boundary checks the producer's `TaskHandleType` for `Need<T>` or
`ThreadHandle<T>`, independently of Host or Program execution. A Host request
can issue only an ordinary Need. A Program launch requires an actual program
body Source and must agree with its attested handle type; the Thread operation declares a
ThreadHandle. A ThreadHandle also requires accepted-launch producer custody.
An inert Source locator grants no such authority: restoration must resolve the
original Source and check its declared handle type before a value becomes live.
Both task handle types require the declared payload type. The convenience
methods on `TaskOutcomeContract` bind a `Standalone` contract before admitting
a payload. A `Program` contract needs its executable and any required
invocation binding. Its producer publishes through the resulting
`BoundTaskOutcome`. The variants of `TaskOutcomeValueError` distinguish a
binding failure, a resource limit, a type mismatch and a missing `Result` carrier.
A domain `Result::Err` is a valid Ready value when it matches that contract.
Await projects the payload from either checked source type.

During restoration, an inert handle must agree with its saved task identity
before any callable in the request can be rebuilt. Invocation sequences and
launch ordinals must agree with the accepted journal. A missing, duplicate or
inconsistent frontier rejects the image before publication. The registry can
then accept a corrected image with a fresh admission context. Errors retain the
original handle or producer failure across the snapshot boundary.
Native rollback resolves a saved Program handle through its retained original
plan lease and source namespace.

```rust
pub trait TaskHost {
    fn ensure_task(&mut self, spec: TaskSpec) -> Result<TaskHandle, TaskEnsureError>;
    fn cancel_scope(&mut self, scope: CancelScopeId);
    fn poll_frame(&mut self, budget: SchedulerBudget) -> Vec<TaskEvent>;
}
```

`arcweft-core` keeps this interface as Sans I/O data. The task body lives in the
compiled runtime plan or in a host adapter table. `TaskRequest::Host` selects the
closed 14-family host grammar. `TaskRequest::Program` retains an actual Source
lease; admission checks its executable owner and expected task-plan key before
copying the frame or captures. Class, priority, cancellation scope and the issued
producer contract identify the scheduled work. `debug_label` is for diagnostics only and is never an execution
discriminator. Backends such as Tokio, Rayon, web workers, or a cooperative test
executor sit outside core.

Every execution frame retains its immutable original executable lease, including
dormant frames, suspended dialogue execution and the AWBC public facade. A Native
Engine executes one immutable plan; replacement constructs a new Engine. An
in-memory rollback image retains that same lease and checks exact instance
identity before projecting or restoring frame values. Equal program contents do
not authorize rebinding a frame to another executable. Frames have no ownerless
default, and public persistence does not serialize this executable lease.

Private fiber checkpoints retain that exact executable lease with inert value
DTOs and cannot be serialized. Restoring one requires the matching admitted
Product program; another allocation with equal code rejects before replacing
the current fiber. The admitted program supplies its actual original Source
and one retained-value admission for both preflight and materialization,
including Program handles. The public fiber-save DTO remains the version-one
wire grammar and carries no executable authority.

Native root execution keeps one code position within that original executable.
The position records its function owner and an original expression or operation
range; it carries no independent executable authority. Function calls install
their own position and retain the caller's position in the return continuation.
Root restoration rejects a current position that disagrees with the original
body or retained function context. AOT Flow blocks resolve by the same function
identity, independently of the order of Flow wrappers in the plan.

Program dispatch remains in flight while Core executes its body and joins its
attached descendants. For `HostMetadata`, Core issues `ProgramTaskCompletion` on
actual retirement. The host binds the report's issuing Source to the accepted
request, original dispatch identity and first publication revision. The bound
packet requires a live Core retirement proof. Duplicate or foreign batches reject
before advancing the scheduler, publication frontiers or completion counters.
Equal deterministic task coordinates from another executable are insufficient.
Re-ensuring the same live Web dispatch preserves its pending work and frontier.

`LocalOnly` executes the same admitted body, capture transfers, scope cleanup,
child joins and Ready-value transfer. It emits neither launch metadata nor a
retirement report and needs no Host acknowledgement. Actual retirement enters
the registry's `Local` phase; only this phase and `Executing` are valid for a
local Source. A metadata-delivering Source cannot restore `Local`, and a local
Source cannot restore an acknowledgement/replay phase. Restore validates this
relation against the resolved original Source before committing the live
registry. Local retirements are not replayed, and forged Host terminal packets
are rejected without changing the local result or publication frontier.

The common producer registry owns a Program task's returned value in its
`Ready` state. Its Program origin retains the accepted launch, with no synthetic
Host invocation token, restart policy, argument packet or initial publication
cursor. Native and Product AWBC Await read this local terminal state without
requiring a Host round trip. `AlwaysStart` transfers the value once into its waiter and retains
`ReadyTransferred`; an acknowledgement cannot restore a consumed value.

Await observations distinguish an adapter's `TaskPublicationCursor` from a
Program task's value phase: Pending, Terminal, or Transferred. The accepted
producer's existing state supplies that phase; it has no independent counter or
synthetic Host publication. Product persistence retains the observation with
its waiter and complete task correlation in the version-one save grammar.
Restore rejects a future phase, a different publication source, or a Program
observation without its accepted local producer. The public Native facade's
adapter cursor remains an adapter observation; Product owns its Program phase.

`RuntimeTaskIngress::Program` retains the bound Source proof and the original
dispatch through the host, Driver and Core admission boundaries. Core admits the
acknowledgement only after authenticating its retained retirement. The Driver
requires the complete active dispatch before advancing its projection or releasing
its generation pin. The Ready payload stays in the local producer. Core validates
the actual returned value before scope cleanup,
keeps it on its returning frame through joins and rollback, and moves it into
the registry on retirement. Empty bodies and implicit fallthrough admit Unit
through the same original result contract; they cannot manufacture success for
a non-Unit task.

Result ownership and retirement delivery have distinct state. Rollback preserves
the current delivery phase. Public restore re-presents the original dispatch of
an executing or unacknowledged `HostMetadata` task. An unacknowledged task emits
one retirement report after re-registration. The body and returned value keep
their existing owners. The version-one registry persists the launch origin and
delivery phase and resolves the specification from the accepted task journal.

One runtime step can issue a program request and retire its actual body before
the executor reaches a terminal status. Hosts register the step's issued task
requests before publishing its program completions, including in that terminal
step. Direct host-call requests use the same output-draining boundary. The
terminal flag is applied after the step's accepted outputs have been processed.

Core retirement order does not have to match replay publication order. The
Native host binds reports to their accepted dispatches while constructing one
ordered packet with `TaskEvent::publication_order`; the scheduler receives that
whole atomic packet. Ordered-tree insertion still costs O(log n) per report and
is included in event-construction timing. Scheduler sort counters measure its
own normalization work; already ordered singleton packets also count as skipped
sort items. Native completion totals include both scheduled work and direct
runtime host calls, with `completed_host_calls` exposing the direct-call subset.
The internal `flow_thread.run_child` and `line_task.run_child` host-call routes
are absent from adapter manifests, policies and bundle requirements.

The producer contract identifies the selected callable schema or registered
host manifest contract. Standard Agent host operations use their selected
`CallableSignatureSchema`; changing an evaluated argument or its source
expression does not redefine that contract. Manifest-backed operations retain
their manifest-owned host-call contract.

Source admission retains the exact accepted expression, generation, execution
instance and canonical site. It must not mint or rehash a final
`TaskPlanSemanticDigest`. That key is issued only by the completed original
Core program's executable seal and its common function/request/control
semantics. Arguments remain part of producer-instance identity, and changed
executable expressions remain part of the completed plan's identity.

Source admission checks the producer's original declaration effect instantiation.
Instance identity includes an explicit absent/present tag, the function's
semantic type context, and its ordered effect-binding rows with canonical
effect labels. Equal Source and argument values with different admitted
instantiations must produce distinct instances. Repeating the same complete
binding is deterministic. The issued instance retains this immutable binding;
its task specification and bound outcome use that same declaration solution.
Ready states and queued events are validated against the complete accepted task
specification, including its invocation, rather than a result type in isolation.
Before the Driver advances a publication cursor or releases a task generation
pin, Core admits the borrowed host batch against its original task specifications.
The batch shares one resource allowance. A producer retains its issuing program
and Source across replacement. A rejected batch leaves the accepted cursors and
generation pins available for the next valid publication.
Result construction uses this binding for both cases. A scoped outcome without
its original binding is rejected before accepting an outcome authority.

Retained descriptors count the invocation's context, rows and labels in the
enclosing resource allowance. Absent invocation metadata adds no logical node or
encoded bytes; the issued instance key already commits its absence or presence.
The version-one descriptor stores policy in bit 0 and handle carrier in bit 1
of one control byte; the remaining bits are zero. This preserves both choices
without charging an additional logical scalar node or byte for the carrier.
Immutable rows may share storage; resource
admission still checks every row before a producer or retained field copies its
lease. Version-one saves retain the binding in the producer instance rather than
an independent launch column. Restore checks the saved instance against the
original Source and the complete launch journal before admitting queued Ready
payloads; decoded binding metadata does not itself grant Source authority.

View task construction binds the exact original Core coordinates to the accepted
View program, source site and complete Match admission transcript. After every
Core slot seals, the View resource publishes inert link assertions containing
the expected task keys and those original site/admission identities. This
publication shares one immutable slot across resource clones and does not copy
the retained View source graph. Generated link assertions do not change the
accepted View semantic revision.

Complete Source decoding creates a fresh Core coordinate namespace. Its View
authority checks the resource's complete current source set before indexing
link assertions, then uses an expected key only to select an accepted binding.
The common seal recomputes the actual E/F/Q/C and upper View transcript, consumes
the one-use completion capability and compares the final expected key. A decoded
assertion cannot issue a task key or rebind the construction authority to a
foreign candidate. Core retains the actual checked prefix and its original sticky
meter inside that capability. The upper owner supplies the accepted program,
site and admission binding; it cannot replace the prefix or provide a hash state.
Core admits the complete binding's work and bytes before hashing or issuing a key.
AWBC execution retains the admitted executable and original
Source together. Entry and Flow activation, View invocation, compatible code
replacement, continuation rollback and owned restore retain that complete lease.
The saved Need registry resolves its inert Source assertions through the retained
admitted program; a raw code/type lease cannot authorize Source reconstruction.

Bundle admission returns that executable authority using the complete View
product accepted by the same bundle validation. The Core admitted AWBC program
also retains the optional plain-text context proof checked against the actual
dialogue catalog. Activation, pure invocation, continuation, compatible replacement
and owned restore retain that same complete program authority. The proof is not
an independent executor, session or rollback column. A program without that
catalog fact does not authorize String context conversion. Borrowed View
candidates enter
source and resource validation before canonical codec materialization. Agent
controllers and native bundle runners retain the returned executable/Source
lease through activation. The pure accelerator's cache owns either its exact
Native plan or its admitted AWBC program; Native cache slots require a function
capability from the matching Native plan.

Program-bound external calls transfer a `RuntimeProgramExecutionContext` with
that complete executable authority and the current formatter context. Product
VM entry, child, dialogue activation, root callable, choice-condition and task
request execution retain this context. Nested data-field defaults execute
through the same authority and locale. Raw program owners remain nominal
type/value-codec leases and cannot construct this AWBC execution context.

Backend-taking View evaluation and event dispatch also require the caller's
explicit formatter context. A Session supplies its selected locale. Expression
memoization and handler seals include that context as an execution dependency;
changing it invalidates an expression result and reseals handler routes. Event
dispatch rejects a formatter different from the presented seal before executing
or copying captures. These derived caches and seals are rebuilt after restore.
Their locale metadata enters the existing retained-metadata admission before
cloning. Cached expression hits still charge the original operation count to
the same shared frame value budget.

Cross-tier pure execution returns RuntimeProgramExecutionError with the actual
Native or AWBC cause. Its large executor errors remain boxed at the owning
boundary; no string-only generic failure replaces their kinds or source chains.

Borrowed pure-program inputs use the same activation admission as owned inputs.
Custody, the complete positional ABI, binding patterns and the selected frame
must be prepared before copying a borrowed packet. Copy permission is checked
for every transitive input graph. Rejection preserves owned inputs or releases
the original borrow; constructing an error must not copy an unadmitted value.
AWBC pure-call statistics advance only after activation is accepted. This
boundary does not grant a fresh argument, frame or execution-budget allowance.

The current Rust implementation keeps the deterministic scheduling layer in
`arcweft-runtime-scheduler`. It depends only on `arcweft-core`, accepts
`BoundTaskSpec` values, joins in-flight `JoinSameKey` tasks, sorts dispatch by
priority and stable submission order, records cancellation requests as data,
and normalizes completed `TaskEvent` values.

Adapter completions pass a mutable event slice to the scheduler's single
completion boundary. The scheduler preflights the complete batch before
reordering packets, replacing invalid Ready outcomes, or advancing its state
and counters. A rejected batch retains its original packet order and owned
payloads with the caller; no payload clone or independently reusable admission
token is required. Successful completion normalizes the same packets in place.
CLI native file tasks and source-level flow `thread` work use this scheduler. Joinable source
`thread name { ... }` lowers to `FlowOp::ProgramTask`; entering the op publishes its
admitted Program submission and spawns the body as a scoped VM child fiber.
The scheduler retains that submission until Core's actual terminal report.
Child fibers are stepped
cooperatively by the VM and are deterministic runtime scheduling data, not OS
thread creation. Detached `thread` blocks are rejected by runtime-plan lowering
until detached capture and cancellation contracts are checked explicitly.

The session resolves Host cancellation against its active dispatches and owns
the terminal event that enters Core. Native and Web remove only buffered
publications for those dispatches. Native retires each live attempt through the
scheduler before asking its owning adapter to cancel it. Late publications
from that same physical attempt are discarded, and the other dispatches still
enter normal batch admission. A cancelled attempt's fence carries no authority
over a new worker with identical saved coordinates.

A task's terminal return, expression root, or body completion stays at its
original frame position while its attached descendants run. Selecting a child
does not execute or requeue the parent's return and does not charge an operation
for polling the join. Return expressions are evaluated after the join. Ordinary
function returns resume their caller in the same task without joining its
children. Cancellation still enters the owning fiber to unwind its scopes.

The closed Host request families and their complete argument fields are owned by
[`HostTaskRequest`](../../crates/arcweft-core/src/task.rs#L1443). Host requests retain
typed payloads, named arguments, and the accepted adapter manifest contract.

The standard `system` capability declares `system.core_count()`,
`system.thread_count()`, and `system.available_parallelism()` with the
`system.read` effect and result `Need<Result<String, SystemError>>`. The
request retains the selected manifest contract. The Native and Web host
registries admit the same contract and the shared adapter completes the Need
with a decimal string. Native `core_count` reports physical cores,
`thread_count` reports logical CPUs, and `available_parallelism` reports Rust's
runtime parallelism limit for the process. The cooperative Web broker reports
one for each operation.

## Task class

```rust
pub enum TaskClass {
    LocalView,
    Io,
    Cpu,
    GpuPrepare,
    ShaderCompile,
    WasmCall,
    AssetDecode,
    AudioDecode,
    AudioRender,
    TtsSynthesis,
    BgmPrecompose,
    Lsp,
    Background,
}
```

## 完了順の正規化

`TaskEvent` stores `TaskCorrelation`, `TaskPublicationCursor`, and the event kind. `TaskEvent::publication_order()` orders by cursor logical epoch, task correlation, and cursor sequence. `normalize_task_events` preserves an already ordered packet and sorts an unordered one by that key. See [TaskEvent and publication order](../../crates/arcweft-core/src/task.rs#L1685) and [event normalization](../../crates/arcweft-core/src/task.rs#L2271).

The event kinds are:

- `Ready(payload)` carries a host task's admitted result.
- `ProgramTerminal(ProgramTaskTerminal)` describes a retirement and is delivered through `RuntimeTaskIngress::Program`.
- `InfrastructureFailure(RuntimeTaskFailure)` reports an infrastructure fault.
- `Cancelled` reports cancellation.
- `Progress(progress)` reports nonterminal progress.

See the [TaskEventKind definition](../../crates/arcweft-core/src/task.rs#L1938). A Program terminal acknowledgement describes status only.

## Host execution strategies

Core remains Sans I/O: it issues deterministic task requests and consumes deterministic task events. A host may use native workers or cooperative scheduling. Worker pools, browser frame callbacks, clocks, and I/O remain in host adapters. The core request/event boundary stays deterministic across these strategies.

The browser broker returns `RuntimeHostCallErrorKind::UnsupportedCapability`
for external direct host calls. The result carries the original issued ID and
enters the next session step as a host-call result. Manifest-selected Need tasks
use the task dispatch and publication path described below.

The `native-file` manifest provides Native filesystem operations. The browser's
virtual filesystem handles the four typed file tasks against bundle files and
player-local writes using the virtual path grammar.

The Native windowed owner queues direct host results alongside task events for
the next step. A suspended adapter retains its exact receipt and advances its
publication revision when it reports progress. Re-presenting the same pending
call leaves that worker in charge. A new foreground continues the session's
host-call sequence so a result from a prior foreground cannot match a new call.

Native bundle execution reads asset space from the accepted artifact for the
dispatch generation. A retained Flow keeps reading its original artifact after
a generational replacement, including after cold restore with that artifact.
Save, temporary, and export files use the host session's mutable file roots.

Scheduler JSON counters are adapter-visible and path-free:

```text
submitted
joined
joined_completed
dispatched
completed
failed
cancelled
cancel_requested
in_flight
max_in_flight
```

## Need handling

unary `Need<T>` は `T` へ暗黙変換しない。domain failureは
`Need<Result<T, E>>`のpayloadが所有する。

Generic wait limits use the resolved standard combinator
`timeout(Need<T>, Duration) -> Need<Result<T, Timeout>>`. Timeout is a derived
Need producer driven only by `RuntimeStepInput.dt`; it is not an Await branch
and does not cancel the source producer. Same-step ordering is scope
cancellation, source terminal publication, timeout expiration, then Pending.
See [Deterministic Need timeout](need-timeout.md) for start, race, progress,
snapshot, and AWBC rules.

flow:

```arcw
let data = try await load() with {
    pending p => scene.show(@scene.loading); progress.set(p.ratio)
}
```

View:

```arcw
match load_avatar(user) {
    .pending(progress) => SkeletonCircle(progress = progress)
    .ready(.Ok(image)) => Image(image)
    .ready(.Err(error)) => ErrorMessage(error)
}
```

`await ... with` lowers to `FlowOp::Await` with an optional binding, a `RuntimeNeedAwaitTarget`, and pending observers. The target retains the source expression; runtime execution evaluates it and suspends on the checked `Need<T>` or `ThreadHandle<T>` source. The admitted source supplies the task request and execution authority. See [FlowOp::Await](../../crates/arcweft-core/src/plan.rs#L1094) and [RuntimeNeedAwaitTarget](../../crates/arcweft-core/src/plan.rs#L1209).

Bounded effectful traversal constructs an ordinary Need whose Program producer
executes the shared `AwaitMany` operation:

```arcw
let texts = try await paths.traverse(fs.read_text).parallel(limit = 4) with {
    pending p => progress.set(p.ratio)
}
```

The Need can be bound or passed before it is awaited. Its checked producer
policy determines when work starts; the Need carrier does not imply a cold
descriptor. `AlwaysStart` Program producers move consumed inputs into their
execution frame when the launch is admitted. The returned Need retains that
accepted launch authority. Preparation and rejection preserve the caller's
input custody. Await removes the temporal layer and does not reconstruct a
producer from the spelling of its source expression.

`AwaitMany` evaluates its source once, creates no more than `limit` in-flight child requests, and assembles ready values in source order. The runtime-plan source accepts a sequence, an array, or a homogeneous tuple. The source-facing `traverse` contract in [Traits and Seq](../01-language/traits-seq-ranges.md#traversable) retains the exact collection type. Child results retain their source indices, so same-key joining can share host work without merging waiting positions. See [AwaitManyTarget](../../crates/arcweft-core/src/task.rs#L789) and [source type validation](../../crates/arcweft-core/src/plan/construction/lower.rs#L4548). The VM owns bounded fanout; thread pools, async runtimes, and I/O remain adapter responsibilities.

The original aggregate and child payload rows determine collection behavior.
`Sequence<Child>` retains each complete child value, including a child `Result`.
`Result<Sequence<U>, E>` with child `Result<U, E>` collects domain results and
transposes them: empty input gives `Ok([])`, success preserves source order, and
the lowest source index with `Err` supplies the error after collection.
Completion order does not change that choice. Native and both Product fiber
completion paths use one original-program admission before moving any slots;
output headers share the retained children's node, byte, depth and relation-work
allowance. Pattern/ownership refusal preserves the original result slots until
the owning execution boundary can commit or authorize their drop.

Child publications survive parent or sibling scheduling steps. Native fanout
uses the existing Need publication queue and retains an observed cursor per
in-flight child; rollback checks that cursor against the retained frontier.
Program children initialize their suspension before polling it, including empty
fanout, and use the actual child frame's binding and generation for admission.

```text
TaskEventKind::Ready(value)                  -> validate and resume with the exact admitted Host Need payload
TaskEventKind::ProgramTerminal(report)       -> acknowledge the accepted Program launch; consume its local producer result
TaskEventKind::InfrastructureFailure(error)  -> runtime fault; never fabricate a domain Result error
TaskEventKind::Progress(value)               -> keep waiting and publish canonical Progress
TaskEventKind::Cancelled                     -> non-returning cancellation transfer
```

Actual asset loading, worker execution, clocks, renderer progress View, and audio
work remain outside `arcweft-core`. Core only produces deterministic task
requests and consumes deterministic task events.
The native CLI adapter completes read-only dispatch batches on a worker pool and
reports path-free `native_io.parallel_*` counters; write tasks stay ordered so
benchmarks can distinguish scheduler fanout from host-side mutation ordering.
Native dispatch is constrained by adapter manifests: each `HostTaskRequest`
exposes a stable host-call id, manifest data forms the active `HostCallPolicy`,
and a separate host-adapter registry maps allowed ids to concrete
implementations. Missing policy ids produce deterministic task error events.
Allowed ids without a registered native implementation also produce
deterministic task error events, so an adapter mismatch is observable instead of
becoming an implicit compatibility fallback.

An original Host task template selects a typed operation. The selection and
its ordered argument roles participate in the original executable seal. Native
and AWBC evaluate the arguments, then construct the same request through that
original template. An AWBC template row carries a capability assertion checked
against the original selection. Custom templates explicitly declare their
capability and operation.
Native rollback and AWBC checkpoint admission compare each retained base and
child request with the original template operation before accepting the restored
handle. The comparison preserves built-in variants, their subkinds, and the
explicit custom capability and operation.
The producer instance identity for a template launch commits the admitted source
operands and the evaluated request together. The shared descriptor supplies the
request metadata and its ordered payloads in both live and saved storage. A
complete rollback or save restore reconciles each retained AwaitMany handle with
its accepted task receipt before materializing the executor state.
Restoration rejects in-flight AwaitMany saves whose issued identities commit
only the source operands. The save format version is 1.

Selected `asset.image` and `voice.load` callables construct `AssetLoad`
requests from checked catalog references. Selected extern calls retain the
manifest contract alongside their structured arguments in a custom request.

