# Arcweft Executable Runtime Core

This contract defines one executable model. AWBC, the compact VM, fiber state, and
compiled regions do not own parallel representations of frames, control flow,
suspension, source identity, or host calls.

## 1. Decision summary

1. **AWBC v1 is the sole product executable representation.** It is a typed,
   register-based control-flow graph stored as canonical index tables. Product
   `.awfb` files contain canonical AWBC and have no structured execution fallback.
   Source/development execution uses the admitted `RuntimePlan` through its
   separate executor boundary. Product payload rules are in [Product AWFB bytecode](../05-build-and-security/product-awfb-bytecode.md);
   product stepping is in [Product AWBC RuntimeStepResult parity](product-awbc-runtime-step-parity.md).
2. **All table identities are implicit zero-based indices.** Rust newtypes make
   cross-table mistakes visible. Product bytes do not repeat string IDs or
   carry stringly opcode records.
3. **A function owns a contiguous range of global blocks, and each block owns a
   contiguous range of global non-terminator instructions.** Every block has
   exactly one typed terminator.
4. **Suspending operations are terminators.** Dialogue, choice, await,
   await-many, suspending host calls, callable boundaries, and budget yields
   reference a verified `AwbcResumePointId`.
5. **`FiberState` is the only mutable execution state exchanged between
   executors.** A compiled region receives the same frame/register/scope/source
   state that the compact VM uses; no marshal/unmarshal compatibility frame is
   permitted.
6. **The binary codec is purpose-built, canonical, and allocation-budgeted.** It
   uses a fixed envelope, fixed table order, minimal ULEB128 for counts/indices,
   fixed little-endian scalars, one-byte enum tags, and strict rejection of
   unknown tags or trailing bytes.
7. **Compiled code performs no host I/O.** Its safe Rust ABI returns a
   `CompiledStepExit`; the runtime dispatcher materializes suspension, host
   requests, traps, returns, budget accounting, or transactional VM fallback.
8. **Fallback is effect-free and consumes zero instruction budget.** The
   dispatcher restores a `FiberCheckpoint` before returning control to the VM.
9. **Persistent code-cache identity excludes generation.** Program/region
   semantics, AWBC ABI/codec, runtime and host layout digests, target features,
   backend identity/revision, optimization, and artifact kind form the cache
   key. Generation belongs only to dispatch/hot-swap identity.

## 2. Owner and dependency boundaries

The dependency direction is:

```text
syntax / HIR / sema / verify
          |
          v
arcweft-runtime-plan (compiler-side RuntimePlan -> AWBC lowering)
          |
          v
arcweft-core::awbc
  schema + codec + verifier + FiberState + compact VM
          |
          +--------------------------+
          |                          |
          v                          v
arcweft-runtime-driver       arcweft-runtime-codegen
executor selection          region metadata/cache/ABI
          |                          |
          +-------------+------------+
                        v
              runtime-host / players
```

`arcweft-core` stays Sans I/O. Product players need only product bundle decode,
`arcweft-core`, runtime driver/host, and their adapter/render/audio layers. They
do not gain syntax, HIR, sema, compiler, verifier-front-end, CLI, or LSP
artifacts.

### Compiler-side execution input evidence

Final sema issues a closed execution context for an accepted lexical owner and
the exact callable instance which supplies its type and local-use evidence.
`CheckedExecutionSource` distinguishes evaluating a value from invoking a
callable or declaration body. A body root is retained in the shared selected
execution DAG, including a Flow body with no expression anchor. Its stable
coordinate retains the invocation intent and accepted body role; arena IDs are
lookup handles rather than semantic identities. Declaration parameter defaults
remain separate phases and are not eager children of body invocation.

The context-issued input ABI retains the complete formal layout, patterns,
unused binding slots, attached content and implicit parameters. Incoming locals
carry accepted binding coordinates, closed types and exact selected transfer or
place-access occurrences. Synthetic `_` and pipe reads retain their own access
and Copy ingress evidence. Occurrences inside a latent body are not evaluated
when constructing its callable value. Formal layout projection authenticates
the final HIR parameter owner against the same generation; it does not build
another execution traversal or stored local-use index.

Input evidence alone does not admit an extracted executable program. Program
admission must bind the actual owning runtime boundary, check its relative
control and suspension contract, discharge Copy ingress obligations against
supplied values, and retain inputs on failed preflight. Body-result metadata
preserves value and content-emission roles rather than inventing a value type
for a semantic operation. The compiler-side evidence and native/AWBC execution
consumers must agree before that program is published.

## 3. Canonical AWBC v1 payload

### 3.1 Envelope

A standalone canonical AWBC payload is:

| Offset | Size | Field |
|---:|---:|---|
| 0 | 8 | magic `41 57 42 43 0d 0a 1a 0a` (`AWBC\r\n\x1a\n`) |
| 8 | 2 | codec version, little-endian; v1 is `1` |
| 10 | 2 | reserved, must be zero |
| 12 | 8 | payload byte length, little-endian `u64` |
| 20 | N | canonical table payload |

`AwbcHeader` inside the table payload contains the executable ABI, minimum
runtime ABI, feature bits, runtime-layout digest, and host-ABI digest. Codec
and executable ABI are distinct contracts. Arcweft-owned version markers remain
at `1`; their shapes evolve in place and unknown fields or tags are rejected.

### 3.2 Fixed table order

The payload stores these fields in exactly this canonical order. Schema changes
update the producer, verifier and consumers together with the version fixed at `1`.

1. `header`
2. `strings`
3. `runtime_types`
4. `constants`
5. `effect_sets`
6. `signatures`
7. `frame_layouts`
8. `functions`
9. `blocks`
10. `instructions`
11. `resume_points`
12. `patterns`
13. `match_arms`
14. `intrinsics`
15. `host_calls`
16. `task_plans`
17. `effect_plans`
18. `choices`
19. `choice_options`
20. `content_units`
21. `line_task_groups`
22. `line_task_nodes`
23. `stream_plans`
24. `pure_helpers`
25. `display_map`
26. `source_map`
27. `resources`
28. `entries`

All IDs are `u32` table indices represented by distinct Rust newtypes. A
half-open table range is `{ start: u32, len: u32 }`; overflow and bounds are
verified before slicing.

### 3.3 Header and canonical string policy

```rust
struct AwbcHeader {
    abi_version: u32,
    minimum_runtime_abi: u32,
    feature_bits: u64,
    runtime_layout_digest: AwbcDigest, // [u8; 32]
    host_abi_digest: AwbcDigest,       // [u8; 32]
}
```

The string table is UTF-8 and strictly byte-lexicographically sorted with no
duplicates. Producers intern all stable public IDs, field/case names,
capability/operation names, source file IDs, display keys, and resource IDs
before assigning indices. This makes independently produced equivalent payloads
byte-identical.

### 3.4 Runtime type, constant, signature, and frame tables

`AwbcRuntimeType` covers the runtime value domain without host pointers:

- unit, bool;
- signed `i8/i16/i32/i64/i128/isize` and unsigned
  `u8/u16/u32/u64/u128/usize`;
- `f16`, `bf16`, `f32`, `f64`, `f128`, string, char, logical duration, entity reference,
- tuple, homogeneous sequence, named-layout record, named-layout variant;
- matrices and tensors in all five floating-point formats,
- task handle, need handle, and explicit `Dynamic`.

Records store `{ public_id?, fields: [{ field, name, ty }] }`; variants store
`{ owner, arguments, cases: [{ name, payload? }] }`. Each complete runtime type
row retains its semantic identity. An executable nominal record also retains
its public ID, source layout digest, ordered arguments, and record shape.

Nominal rows also retain a source declaration identity independent of their
instantiated arguments. The source graph supplies it during the same atomic
type/domain admission; a later proof cannot replace it for an admitted instance.
Plan-to-AWBC lowering and the version-one row codec preserve this identity.
An Action declaration identity retains both its producer-owned digest and its
original validated `action.*` public ID. It identifies exactly one non-generic
named record payload; a structural variant or generic record cannot substitute
for that payload. Schema layout, source type rows and semantic body transcripts
commit the same declaration tuple, and source/wire preflight validates its
family and shape before materialization. This metadata alone grants no channel
execution capability; live operations still require their original program.

Action delivery uses the owning program and session, without a Host task or
LineEffect packet. A queued message retains its semantic payload type and
original nominal declaration identity as an address claim. Before checkpoint
copying, restore materialization or program replacement, that claim must match
the selected program's existing type authority; an unchanged semantic type ID
and layout cannot authorize a different Action declaration. Queues participate
in the session's retained allowance and owning rollback/save image. Destination
and capacity admission precede operand transfer. Execution refusal preserves
message and operand custody.

`receive(channel)` creates an ordinary LocalOnly Program Need. The caller
evaluates the channel once and captures that typed reference. Its original
receive instruction relates the selected Action declaration to its result
slot under the frame's lexical type binding. It moves the first matching
message only after complete admission, preserving other channels and FIFO
order. An empty queue parks the original instruction without a Host request
or repeated operand evaluation. A matching message makes that owner runnable.
Save/restore authenticates the stored wait key against the original instruction,
captured channel and result type before constructing a live continuation.

Every Program task template owns the effects of its independently executed
body. A Thread launch requires `control.spawn`; it does not invoke the child's
body in the parent. The child's effect signature must match its actual original
Source template. A Program body's enclosing function context supplies lexical
type/effect bindings, while the body template supplies execution permissions.
Native child selection retains the actual main fiber inside the session, so
whole-session admission and rollback include both owners during child execution.

Relations between instances require the same declaration and domain kind, then
compare ordered arguments in both directions under their respective scopes.
This invariant argument relation also applies to callback effect rows.

Live nominal admission first resolves the carrier's semantic identity in the
selected executable and authenticates its public ID, layout, field/case shape
and arity against that actual row. The active type context then relates that
row to the expected declaration template. It does not substitute the expected
template's layout into the carrier. A carrier with an open nominal header needs
its own origin instantiation; the destination frame alone cannot supply it.

Record shape uses the shared core `RuntimeNominalRecordShape`:
Unit, Tuple, Record, and Newtype have wire tags 0, 1, 2, and 3. Each field
encodes its explicit one-based ID, optional string-table name, and type ID.
Anonymous and named-record fields require nonempty unique names; tuple and
newtype fields are unnamed. Unit has no fields, and Newtype has exactly one.
Empty Tuple, empty Record, and Unit remain distinct. All IDs use the existing
shortest-u32-varint encoding, and the contract version remains 1.

The canonical source schema proof establishes the layout digest before plan
publication. Executable projection preserves that digest. It cannot recompute
the source layout from erased metadata: for example, the same executable
Bytes type can participate in source schemas with Binary, Base64, Hex, or
Array presentation. AWBC validates field coordinates, shapes, references and
structural cycles against its own type table; value and restore checks use
the active program's declared type and layout. Nominal body back-edges are
permitted, while generic-argument and other structural cycles are rejected.

Project declarations and joined Rust ADTs use the same source graph projection.
Edges identify the exact instantiated nominal; recursive edges do not become
named schema leaves. Compiler semantic facts carry the source document through
runtime-plan lowering. Before publication, plan construction correlates every
definition, ordered field/case, child type and layout with the candidate type
and domain tables, then discards the proof. Combining source documents retains
equal definitions once and rejects conflicting definitions atomically.

A function-valued nominal member retains an `ExecutableRef` to its exact
semantic type row in the selected program. Source-schema correlation and
diagnostic type projection preserve that identity; executable admission uses
the referenced row and the active frame's type context. Such a reference is
not a standalone data schema or value predicate. Standalone codec admission
rejects it. The existing version-one schema codecs encode the reference in
place, without a separate function schema or compatibility reader.

Type-directed retention of a joined Rust ADT uses its original accepted schema
graph and generation lease. It checks ordered type arguments and every reachable
field/case, closing nominal body back-edges by semantic identity. Graph projection
and retention consume the same enclosing type-node and nominal-edge allowances;
nested nominal requests do not reset them. Recursion depth and evidence rows are
bounded before admitting the ownership certificate. Executable members still
require a value certificate, and affine members cannot receive a type-only
retention certificate.

A Rust ADT containing executable members may have an admitted executable schema
without a standalone data codec. The absent codec does not reject its type
projection or skip validation of later field defaults. Default bindings remain
owned by the original accepted declaration; executable references do not acquire
a data codec through this distinction.

The semantic Copy/Move capability check also uses the original joined Rust
declaration, substituting all arguments and visiting every field and case under
one bounded traversal. An exact nominal body back-edge adds no new leaves.
Unrestricted data members permit Copy; executable members remain value-dependent,
and an affine member makes the complete aggregate unavailable for Copy. This
possibility check supplies no permission to duplicate a value-dependent carrier;
its actual producer or exact ingress must provide the existing value proof.

Entry state/event roles contain nominal identity, semantic identity and layout;
their version-one encoding contains no copied schema. Initializer values,
incoming events, committed reducer state and restored root values are admitted
through the selected native or AWBC program's type rows. The Entry nominal
schema digest is distinct from the executable layout digest and must preserve
binding identity across implementation-only callable changes. Source-generation
provenance must not turn such a change into a changed data contract.
Root state must be deeply Copy because startup, reducer commit, and restore
retain it for later transitions. Incoming events are owned live values: their
nominal shape is checked against the same program, but an affine descendant may
move once into the reducer without requiring persistent-value admission.
Project nominal type identity commits the declaration's world, module, owner
path, kind, name and instantiated arguments. The source-set revision belongs
to generation admission, not that identity. Definition changes still change
the source graph layout, while an old checked declaration is rejected by the
current generation even when its semantic type identity is unchanged.

Structural record contracts retain declaration-order field coordinates and
names. A field's coordinate, exact name, and recursive type participate in
checked-contract equality and identity. Value admission requires the same
field count, coordinates, names, and order as the descriptor. Renaming or
reordering fields changes this contract even when their child types are equal.

The sealed semantic field projection owns the source name, declaration
coordinate, runtime field ID, and instantiated type together. Compiler record
emission reads that complete relation directly when constructing executable
fields and layout descriptors.

For builtin variants, the core case registry owns payload presence and Tuple
arity. Runtime-plan type admission requires every payload-bearing case to use
the registry's one-item Tuple wrapper. Option and Result also require that
Tuple's child reference to match the corresponding declared type argument.
Invalid definitions reject the candidate batch before publication; finite
checked predicates are projected from these admitted rows.
AWBC table verification and checked-type projection apply the same registry
rules before consuming payloads. Optional field and callable consumers resolve
the payload's item through the owning program, including the Tuple container.

`AwbcConstant` stores exact value bits: signed/unsigned integers use 16-byte
little-endian payloads plus width kind; floats use IEEE bit patterns; aggregate
constants reference other constants; records/variants include their type ID;
tensors store shape and exact scalar bits. Cycles are rejected.

Record constants contain only their type ID and ordered child constant IDs.
Variant constants contain only their type ID, case ordinal, and optional
payload constant ID. Names come from the selected type row. `MakeRecord`
likewise carries only its destination, type ID, and ordered value registers.
The removed duplicate name fields are rejected by structured decoding.

```rust
struct AwbcEffectSet { effects: Vec<AwbcStringId> } // sorted, unique
struct AwbcSignature {
    params: Vec<AwbcTypeId>,
    result: Option<AwbcTypeId>,
    effects: AwbcEffectSetId,
}
struct AwbcFrameLayout {
    slots: Vec<AwbcFrameSlot>,
    max_scope_depth: u32,
}
struct AwbcFrameSlot {
    name: Option<AwbcStringId>,
    ty: AwbcTypeId,
    role: Parameter | Local | Temporary | ReturnValue | RuntimeState,
    scope_depth: u32,
}
```

Parameters must occupy the leading slots and match the function signature in
order. The single slot vector is simultaneously the VM register file and the
compiled-region frame contract. A slot never changes type within a function.
Each function owns its frame layout through its typed function identity.
Diagnostic paths and display labels cannot identify or merge frame owners;
conflicting layouts for one owner are a lowering error.

### 3.5 Functions, blocks, instructions, and resume points

```rust
struct AwbcFunction {
    public_id: Option<AwbcStringId>,
    kind: Flow | Ordinary | PureHelper | TraitMethod | Synthetic
        | GeneratorProducer | StreamTransform | LineActivation | LineTask,
    signature: AwbcSignatureId,
    frame_layout: AwbcFrameLayoutId,
    blocks: AwbcTableRange,
    entry_block: AwbcBlockId,
    flags: AwbcFunctionFlags,
}

struct AwbcBlock {
    owner: AwbcFunctionId,
    instructions: AwbcTableRange,
    terminator: AwbcTerminator,
    safe_point: AwbcSafePointKind,
    source_map: Option<AwbcSourceMapId>,
}

struct AwbcResumePoint {
    function: AwbcFunctionId,
    block: AwbcBlockId,
    frame_layout: AwbcFrameLayoutId,
    kind: AwbcSafePointKind,
}
```

Function-kind tags are the dense semantic order below.

| Tag | Kind |
|---:|---|
| `0` | `Flow` |
| `1` | `Ordinary` |
| `2` | `PureHelper` |
| `3` | `TraitMethod` |
| `4` | `Synthetic` |
| `5` | `GeneratorProducer` |
| `6` | `StreamTransform` |
| `7` | `LineActivation` |
| `8` | `LineTask` |

Function-flag bit positions are `DETERMINISTIC=0`, `MAY_ALLOCATE=1`,
`MAY_SUSPEND=2`, `HAS_DYNAMIC_TARGET=3`, `NEED_PRODUCER=4`, and
`OWNS_STREAM_PRODUCER=5`. Unknown kinds and flag bits reject.

`AwbcFunctionKind` and `AwbcFunctionFlag` are `#[repr(u8)]` closed enums.
`AwbcFunctionFlags` is a validated private-field `u32` bitset whose masks are
derived from `AwbcFunctionFlag`, not copied into consumers. Need producers are
deterministic, allocating, non-suspending `Synthetic` functions with only the
Need producer role. Stream producers are `GeneratorProducer` functions with
only the Stream producer role.

`safe_point` describes the block **entry**. A suspending
terminator references the destination entry through a resume point. Thus a flow
entry may immediately terminate in a host call without trying to encode two
safe-point kinds on one block.

Resume points are first-class table rows rather than raw block indices because
they bind function, frame layout, and reason. Both VM and compiled dispatcher
validate all four facts before resuming.

## 4. Complete compact opcode set

Opcode bytes below are the one final version-1 allocation. The high bit still
separates ordinary instructions from terminators, while fixed subranges group
semantic families. Unassigned bytes are future capacity for that family and
reject until an owning enum variant is implemented; they are not compatibility
tombstones.

This is an unreleased version-1 renumber. All earlier current/document/package
numbers are superseded together; the decoder recognizes only the table below
and has no old-number reader or translation map.

`AwbcOpcode` is a `#[repr(u8)]` closed enum and is the sole numeric authority.
Its discriminants contain each byte once; inherent `encoded`, `from_encoded`,
and `family` behavior drives direct numeric Serde and the private wire codec.
Instruction and terminator variants map only to `AwbcOpcode` variants and do
not copy numeric values into feature-local tables.

### 4.1 Non-terminators

| Family | Code | Typed instruction | Semantics |
|---|---:|---|---|
| Value | `00` | `Nop` | no state change |
|  | `01` | `LoadConst { dst, constant }` | load canonical constant |
|  | `02` | `MakeTuple { dst, items }` | construct typed tuple |
|  | `03` | `MakeSequence { dst, items }` | construct homogeneous sequence |
|  | `04` | `RepeatSequence { dst, value, len }` | repeat a value |
|  | `05` | `MakeRecord { dst, ty, fields }` | construct record in layout order |
|  | `06` | `MakeVariant { dst, ty, case, payload }` | construct typed variant |
|  | `07` | `MakeFunction { dst, function, captures }` | construct owning function value |
|  | `08` | `MakeAgent { dst, plan, captures }` | construct owning Agent value |
|  | `09` | `MakeReductionUnchanged { dst }` | construct unchanged reduction result |
|  | `0a` | `SequenceLen { dst, sequence }` | sequence length |
|  | `0b` | `SequenceGet { dst, sequence, index }` | checked element access |
|  | `0c` | `SequenceSlice { dst, sequence, start }` | checked tail slice |
|  | `0d` | `SequencePush { sequence, value }` | append typed element |
|  | `0e` | `ProjectTuple { dst, target, ordinal }` | checked tuple projection |
|  | `0f` | `ProjectRecord { dst, target, ordinal }` | checked layout projection |
|  | `10` | `ProjectField { dst, target, field }` | checked named projection |
|  | `11` | `Assign { place, value, displacement }` | sealed post-RHS cleanup contour; initializes a local or a child of an existing aggregate and discards remaining initialized owners |
|  | `12` | `TestPattern { dst, pattern, value }` | test without binding |
|  | `13` | `Unary { dst, op, src }` | `Not` or `Neg` |
|  | `14` | `Binary { dst, op, lhs, rhs }` | typed binary operation |
|  | `15` | `SpecializeCallable { ... }` | exact checked callable specialization |
|  | `16` | `SequencePopFront { dst, place }` | mutate an initialized Vec place |
|  | `17` | `VecPush { place, value }` | append to an initialized Vec place |
|  | `18` | `VecPop { dst, place }` | remove from an initialized Vec place |
|  | `19` | `ReadPlace { dst, root, fields, mode }` | Copy or Move one initialized schema-selected record child while retaining siblings |
|  | `1a` | `ArrayFromVec { dst, value }` | validate the instantiated exact Array type, then consume the same owned Vec storage without copying elements |
|  | `1b` | `ReadRegistry { dst, key, kind }` | copy a checked value from the reached lifetime registry |
|  | `1c..1f` | unassigned | reject |
| Call/task | `20` | `CallPureHelper { dst, helper, args }` | deterministic helper call |
|  | `21` | `CallIntrinsic { dst?, intrinsic, args }` | typed registry intrinsic |
|  | `22` | `CallTraitMethod { dst?, method, args }` | exact trait dispatch |
|  | `23` | `ApplyFunction { dst?, function, args }` | invoke function value |
|  | `24` | `EnsureContent { content }` | stage content readiness |
|  | `25` | `EmitEffect { effect, args }` | append typed effect request |
|  | `26` | `StartTask { dst, plan, args }` | create/ensure host task request |
|  | `27` | `SpawnFiber { dst?, function, args }` | spawn child fiber |
|  | `28` | `MakeNeedHandle { dst, plan, site, args }` | construct typed Need handle |
|  | `29` | `NeedTimeout { dst, source, limit, site }` | construct derived timeout Need |
|  | `2a..2f` | unassigned | reject |
| Stream/line | `30` | `ApplyExternalStreamGroup { ... }` | apply verified external Stream group |
|  | `31` | `OpenStream { ... }` | open verified Stream producer |
|  | `32` | `StreamYield { stream, value }` | enqueue deterministic output |
|  | `33` | `FinishStream { ... }` | finish producer execution |
|  | `34` | `StreamClose { stream }` | close Stream state |
|  | `35` | `ExecuteLineOperation { dst, operation, args }` | execute typed line operation |
|  | `36` | `CommitDialogueResult { source }` | commit typed dialogue result |
|  | `37..3f` | unassigned | reject |
| Ownership | `40` | `Move { dst, src }` | consume source into destination |
|  | `41` | `CopyValue { dst, src }` | checked unrestricted copy |
|  | `42` | `Clear { register }` | mark slot uninitialized |
|  | `43` | `Drop { register }` | deterministic drop/uninitialize |
|  | `44` | `EnterScope { scope }` | push lexical scope |
|  | `45` | `ExitScope { scope }` | pop scope and clear deeper locals |
|  | `46` | `BindPattern { pattern, value, mode }` | declare/assign owned bindings or materialize proven Copy guard bindings without consuming the candidate |
|  | `47` | `RegisterCleanup { ... }` | register cleanup ownership |
|  | `48` | `CancelCleanup { ... }` | cancel registered cleanup |
|  | `49` | `RegisterDefer { ... }` | register a typed scoped defer at its original instruction |
|  | `4a` | `RequireUnrestricted { value }` | validate transitive Copy ownership without copying or consuming |
|  | `4b..7f` | unassigned | reject |

`SpecializeCallable` uses the same state relation in RuntimePlan and AWBC.
A retaining group may bind its current parameters while transferring the
remaining type, const, and effect parameters to the returned function. The
relation checks the applied group's parameter types and invocation effects,
then checks the returned function under the transferred binder, including its
effect predicate. This form requires the exact source and target state pair
for that group. The target retains the admitted values and advances to the
next group under the same callable origin.

`RequireUnrestricted` checks the complete runtime graph before the verifier's
value-dependent Copy proof may be used by `CopyValue`. A function carrier alone
does not establish that proof. Writes and mutations update the same ownership
dataflow; the check grants no permanent exemption to a register. Saved frames
revalidate the original program's ownership obligations at their exact resume
coordinates before constructing or copying retained values. Ownership observation
shares the cumulative value-resource traversal with ordinary storage admission.

Resume admission retains the same verifier proof for mixed aggregates as well:
tuple/record fields, callable captures, variant payloads and sequence elements
can carry Copy guarantees beside affine siblings. Producer-known shape and
sequence cardinality are checked before construction, including when a later
removal will expose the Copy guarantee. An unknown-length unrestricted sequence
does not imply an existing prefix element. Slicing retains only a guarantee
common to every possible remaining element; front/back removal updates the
corresponding end. These borrowed proof relations use the existing value grammar
and remaining validation-work allowance without charging node/byte quotas again.

`EmitEffect` is for already modeled Sans I/O effect requests. A call that must
cross a host ABI boundary uses `HostCall` below. There is no generic “execute
string opcode”.

### 4.2 Terminators

| Family | Code | Typed terminator | Successor / exit |
|---|---:|---|---|
| CFG | `80` | `Jump { target }` | one CFG successor |
|  | `81` | `Branch { condition, then_block, else_block }` | bool branch |
|  | `82` | `Match { scrutinee, arms, default }` | pattern dispatch |
|  | `83` | `CallFunction { function, args, dst?, resume }` | push frame/call |
|  | `84` | `GotoStatic { function, args }` | verified static tail transfer |
|  | `85` | `GotoDynamic { target, args }` | verified dynamic tail transfer |
|  | `86` | `Return { value? }` | pop frame or terminate root |
|  | `87` | unassigned | reject |
| Suspension | `88` | `HostCall { call, args, dst?, resume }` | structured host request |
|  | `89` | `Await { need, binding?, resume }` | await unary Need |
|  | `8a` | `AwaitMany { plan, source, binding?, resume }` | bounded task fan-out |
|  | `8b` | `BudgetYield { resume }` | cooperative preemption |
|  | `8c` | `SelectDialogueResult { value }` | commit a selected dialogue result |
| CFG | `8d` | `SequenceNext { sequence, item, some_block, none_block }` | move the front item from an owned Vec, Seq, or Slice into a vacant slot on the nonempty edge; preserve the sequence in place |
|  | `8e..8f` | unassigned | reject |
| Stream | `90` | `NextStream { ... }` | consume next Stream item |
|  | `91` | `YieldStream { ... }` | generator safe-point yield |
|  | `92..97` | unassigned | reject |
| Presentation | `98` | `Dialogue { content, line_task_group, resume }` | suspend for presentation |
|  | `99` | `Choice { choice, dst, resume }` | suspend for selection |
|  | `9a..9f` | unassigned | reject |
| Fault | `a0` | `Trap { code, message? }` | typed terminal failure |
|  | `a1` | `Unreachable` | verifier-known dead endpoint |
|  | `a2..ff` | unassigned | reject |

Loops are CFG, not one-off opcodes. A loop header is a block entry marked
`LoopBackedge`; every backward edge targets such an entry. `break` and
`continue` lower to jumps selected from an explicit lowering-time loop stack.
Match, scoped bindings, dynamic targets, return, traps, and budget yielding are
therefore covered without embedding structured AST nodes into instructions.
Standard Array, Vec, Seq, and Slice maps use ordinary iterator CFG. Each
successful next step moves one item into the callback; the loop finishes only
when the iterator returns None. Array Map accumulates owned outputs in a Vec,
then `ArrayFromVec` checks the exact Array result under the active type context
before publication. Its locals and callback body do not grow with the source
length. Each call duplicates the callback only when its value has unrestricted
copy proof. A fused reduction may elide Array construction only after proving
the output item identity and complete length, in addition to the existing
budget, totality, copy, capture, and later-observer conditions.

`NeedTimeout` constructs a derived unary Need and never suspends by itself.
The later `Await` observes that Need through the ordinary single Await
terminator. The verifier requires source `Need<T>`, a Duration limit, and
destination `Need<Result<T, Timeout>>` with the exact standard Timeout nominal
identity and one program-owned producer site.

Static host-call and Thread producer definitions belong to the same scoped
executable catalog as their checked call, type and ownership facts. A closed
function, closure, program or trait-method instance must carry its own accepted
producer evidence; lowering must not consult a global expression map as a
fallback. Admission checks the expression family, source owner, accepted HIR
generation and exact frozen instance. The sealed expression partition records
required Thread producer roles, so a missing or wrong-family producer is rejected
before lowering; closed-scope producers are not duplicated in the global catalog.
The canonical site path remains stable.
The parent plan commits the complete checked expression transcript and any
semantic type/const/effect substitution; an empty monomorphic substitution adds
no incidental instance coordinate. Proof ownership remains instance-specific
even when two instances have the same semantic plan. Generation and physical
dispatch coordinates do not enter that semantic plan.

### 4.3 ConstEval execution profile

`const { ... }` uses the same AWBC schema under a restricted verifier profile.
ConstEval admits deterministic value operations, typed CFG, exact direct calls,
and registered const intrinsics. It rejects host/effect/task/Need/stream/
dialogue/presentation operations, runtime capabilities, dynamic call targets,
and escaping Function values. The temporary program runs with deterministic
fuel and value budgets and is then discarded; only its typed constant result
enters product AWBC through `LoadConst`.

ConstEval, NeedTimeout, constants, and their codecs evolve AWBC version `1` in
place. They do not introduce a v2 domain or compatibility reader.

## 5. Remaining executable tables

### 5.1 Patterns and match arms

`AwbcPattern` is an acyclic graph with variants for bind, discard, literal,
entity, tuple, record, sequence with rest slot, variant, and whole-value bind.
Record pattern fields store layout ordinals, not names. A match arm is
`{ pattern, guard: Option<AwbcFunctionId>, target: AwbcBlockId }`; guards are
pure `(scrutinee) -> bool` functions.

Synthetic Try cases select their payloads from the normalized type and the
core builtin case schema. Result/Option tuple payloads retain the exact declared
item identities, including unselected cases. This selection does not require
the payload to fit the smaller checked-value projection used by other runtime
contracts; Agent, range and function payloads still use their admitted plan
types. The aggregate type inventory validates each identity's full definition.

After plan admission, variant case selection reads the plan type and its
nominal domain through one typed query. Construction, runtime matching, pure
and native evaluation, and AWBC lowering share its owner identity, case name,
and exact payload type ID for Option, Result, core builtin variants, and
nominal variants. They do not maintain separate ordinal/name tables.

The Agent Prelude's CaptureFormat, CaptureKind, PointerButton and
AgentBinaryEncoding are core builtin variants. Their source inventories,
runtime values, ownership checks and codecs use that case authority; these
enums are not operational Agent DTO leaves. Host adapters consume the admitted
semantic case identities. A string label or malformed variant cannot stand in
for a typed enum argument.

### 5.2 Intrinsics, host calls, tasks, and effects

Host-call signatures retain the preflighted RuntimePlan type identities of every
materialized argument expression and the result, including nested identities.
The host-call lowerer does not reconstruct those types from a checked shape or
replace known argument types with `Dynamic`. Structural inspection of a type
does not authorize creation of a second program type with a different identity.
Host descriptors are interned by their complete typed row, including the
signature and argument naming/spread metadata. Evaluated values belong to the
call instructions, so different values can share the same descriptor.

A successful host transport response supplies the complete value declared by
that signature. For a result type `Result<T, E>`, that value includes its
`Ok`/`Err` variant; transport success alone is not the language-level `Ok`.
Checked payload construction belongs to `RuntimeCheckedType` and is shared by
task outcome contracts and Agent host response admission. The Agent adapter
selects result wrapping from the declared type before validation. Infallible
results such as Unit are admitted directly; a rejected Result payload is an
error. Infrastructure failures remain host control outcomes.

Flow runtime contracts retain an identity path and a separate public label.
Product decoding validates the identity through the runtime ID owner and
preserves the label as text. A generated controller's label is not reparsed as
an authored Flow name, and a label does not reconstruct a checked identity.
The accepted Flow table indexes that label as a dynamic-target selector. Its
binding participates in executable semantics alongside the identity path;
debug-only text does not. Engines and rollback images borrow the table's
lookup authority rather than retaining another Flow-position map.

```rust
struct AwbcIntrinsic {
    public_id: AwbcStringId,
    registry_code: u32,
    signature: AwbcSignatureId,
    revision: u32,
}
struct AwbcHostCall {
    public_id: AwbcStringId,
    capability: AwbcStringId,
    operation: AwbcStringId,
    signature: AwbcSignatureId,
    mode: Immediate | Suspend,
    deterministic: bool,
}
struct AwbcEffectPlan {
    signature: AwbcSignatureId,
    capability: Option<AwbcStringId>,
    payload: AwbcEffectPayload,
    resources: Vec<AwbcResourceAccess>,
}
```

Task rows own class, priority, cancellation scope, policy, and the complete
language handle carrier and Ready payload. Execution is a closed Host/Program
contract. A Program row asserts its original Source key, kernel, delivery and
ordered capture modes; these assertions grant no authority without that Source.
Its body is Flow or Fanout. Fanout names its actual Program worker and the source
collection and dynamic U32 limit by parent capture positions. Each worker input
is the next owned item or an explicitly positioned parent capture. Those ABI
positions are independent of physical registers and are checked against the
original Source before input movement. The worker is Flow, AlwaysStart, and has
Move capture ingress. Aggregate and child payloads retain their exact type
relationship. This shape evolves in place in AWBC version 1.

Task classes preserve the current LocalView/Io/Cpu/GPU/shader/Wasm/asset/audio/TTS/
BGM/LSP/background set. Effect kinds preserve wait, audio,
call, log, signal/metric/event/out, return/goto, panic/fail/bail, ensure/assert,
close/select, loop control, and typed registry writes and drops. The closed
effect payload owns the kind and its static data. Audio carries an
`AwbcAudioCommandId`.
`RegistryWrite` carries an Id-owned `LifetimeRegistryKey` and the original RHS
`AwbcTypeId`. `RegistryDrop` carries the key, presence mode, original item
`AwbcTypeId`, and drop policy. A write accepts the RHS value. A Stop drop accepts
one `Duration` operand, and other drop policies have no operands. Both registry
signatures have no result. The payload determines its effect kind. The verifier
requires the `state.write` host capability and declared effect coverage for the
exact scoped key. A static key
grants no active-scope lease. The canonical version-one codec decodes this same
payload grammar and admits every key name against the enclosing cumulative
resource budget before retaining it.

An executable `'flow` write selects the nearest reached Flow invocation in
the current execution stack. An `include` opens a separate Flow invocation,
and ordinary same-stack calls use the enclosing Flow's storage. The original
RHS type and invocation binding admit an unrestricted value into replay-safe
data before commit. Returning from or replacing the Flow retires its entries.
Native rollback and the AWBC version-one save retain the entries on the original
frame. AWBC restore verifies the saved invocation coordinates and checks the
key and type against the original effect declaration before restoring it.

A drop selects the reached Flow or Line with its typed key. It validates the
registered item's type and removes the admitted row. A required drop rejects
absence, and an optional drop accepts it. Cancellation code in a Line can
select that Line or its reached parent Flow.

A Line write that moves an issued handle records the receiving activation,
key, and structural value path as its destination. After admitting the input
type and resource limits, the writer checks each handle's original slot and
issuer before constructing the saved row. The same prepared step updates the
row and the original issuer's ledger. The version-one save
retains each owning row and its ledger slot. Restore checks both directions
of that relationship, including handles whose work has already ended. Row
removal records a separate issuer retirement and leaves pending host responses
with that issuer. For a scheduled cue, the scheduler cancels an unstarted
packet or joins the exact running child before the issuer releases the cue.
An unstarted packet owns its captures until the child takes them. Restore
matches that packet's custody separately from the live child's slots.
Line closure consumes the captures still held by the line when it commits
cleanup. The issuer's ledger and command journal retain pending releases
until the corresponding host acknowledgements arrive. A resumed publication
applies the same cleanup to any capture slots still held by the line.

A pending stage look authenticates the actor in its original borrowed slot.
The cue retains that actor token and character when it issues the command.
Once the look is accepted or superseded, save admission compares the journal
with the cue's retained origin. The actor can move or finish release while the
cue still awaits its own completion or cancellation acknowledgement.

Context-free effect dispatch checks that requirement before evaluating or moving
operands. A rejected write terminates execution before subsequent instructions
or a successful return. Static cleanup packets carry no active registry owner;
their original declaration therefore rejects registry payloads in both live and
inert phases, before argument transfer or image construction. Registry work in
`defer` uses an executable body with its owning execution context.

A typed RuntimePlan registry read carries the same key and a presence mode.
Native evaluates it in the reached Flow or Line scope, and AWBC lowering uses
`ReadRegistry` with a register of the expression result type. Required reads
fail on absence. Optional reads return a typed `Option` within a reached scope.
During type inference, a checked write supersedes earlier writes on the same
ordered path to the read. The ownership flow checks item type and presence on
all reaching paths, including possible writes by scheduled children.
An exact same-stack project call can establish the item type of a Flow
registration for its caller. The ownership flow checks every normal return,
including explicit return and `try` propagation. Calls with no established
postcondition invalidate the facts covered by their checked write effects.

The result, including any optional payload, must permit copying. Both
evaluators check this requirement and the original invocation before
materializing the result. The private expression source retains the key and
mode in the version-one grammar.

A Native registry read admits the retained session and the reached row before
copying the result. Inline dialogue execution uses the actual withdrawn
transactions. It counts the suspended parent, each executing or suspended
dialogue frame, and the other retained dialogue values once in the same
allowance. A nested read uses its own Line and the nearest enclosing Flow.

Resource access stores resource ID, access mode,
and typed conflict policy (`Error`, `Append`, priority LWW, merge patch, or a
fixed reduce operator).

The host-ABI digest is computed by the producer from the canonical catalog of
`(public_id, capability, operation, signature, mode, revision/policy)`. The
runtime supplies its expected digest to the verifier. Individual capability
names are additionally checked against product policy.

### 5.3 Choice, content, and line-task tables

```rust
struct AwbcChoice { public_id: Option<StringId>, options: TableRange }
struct AwbcChoiceOption {
    public_id: Option<StringId>, label: StringId,
    condition: Option<FunctionId>, target: Option<FunctionId>,
    out_effect: Option<EffectPlanId>, effects: Vec<EffectPlanId>,
}
struct AwbcContentUnit {
    public_id: StringId,
    line_task_group: Option<LineTaskGroupId>,
    display: Option<DisplayMapId>, source: Option<SourceMapId>,
    resources: Vec<ResourceId>,
}
```

A line-task group contains a root node, constant options, optional binding/out
functions, cancellation handlers, and cleanup policy. Line nodes are sequence,
start, join-all parallel, child task, or effect. Child nodes preserve trigger,
join, cancellation, and nested scope. This removes the current line plan’s
string expressions from the product boundary: executable expressions lower to
functions/registers, while only stable display/config strings remain strings.

### 5.4 Streams

```rust
struct AwbcStreamPlan {
    public_id: StringId, item_type: TypeId, error_type: TypeId,
    transform: FunctionId,
}
```

External capability operations returning `Stream<T, E>` are represented by the
ordinary callable catalog and host-call tables. Authored/local producers use
`GeneratorProducer`; transforms use `StreamTransform`. Both execute the shared
CFG/value model, while the closed kinds and producer flag let the verifier
enforce their distinct safe-point and ownership rules. There is no second
Stream VM or string opcode path.

### 5.5 Pure helpers, maps, resources, and entries

Pure helpers store public ID, signature, function, scalar-fast-path flag, and
annotated/inferred origin. They are ordinary AWBC functions; a backend may
compile them separately, but the compact VM can always execute them.

Display maps are `{ content, display_key }` with unique content identity. Source
maps are `{ location, source_file, start, end, anchor? }`, where location is an
instruction, block, or resume point. Source spans are byte offsets and must be
ordered and budget-bounded. A trap reports an optional `AwbcSourceMapId`, so VM
and compiled code produce the same failure location.

Resource rows are `{ public_id, kind, digest, decoded_len, residency }` with
startup/on-demand/streaming residency. No bytes or filesystem paths are opened
inside core.

Entrypoints preserve game/CLI/server/activity/test/bench/custom kind, signature,
and either a function or typed routes. A route stores method, path, target
function, and explicit register bindings from path parameters.

## 6. Canonical binary codec and decode budgets

### 6.1 Primitive encoding

- `u8`, fixed arrays, and digests are exact bytes.
- Every ordinary `u32`—table count, vector/string length, ID, register, site,
  ordinal, range component, source offset, tensor dimension, and Char
  scalar—uses **minimal unsigned LEB128**. A sixth byte, overflow,
  unterminated input, and redundant encodings such as `80 00` reject. There is
  no fixed-little-endian `u32` integer exception.
- Fixed widths are limited to schema-declared `u16`, `u64`, `i32`, raw
  16/32-byte integer or digest payloads, and 4/8-byte IEEE float bit patterns.
  Tensor shape dimensions use the ordinary `u32` varint; only tensor elements
  remain fixed-width float bits. `usize` never enters product wire.
- Enums use one-byte stable tags defined by their owning enum implementation.
  Unknown tags are errors; they are not skipped as extensions in v1.
- `Option<T>` uses tag `0`/`1`; booleans use `0`/`1`; other tags are rejected.
- Strings are length-prefixed UTF-8 without NUL termination.
- There is no padding, native alignment, serde/bincode layout, map iteration, or
  platform-width integer in product bytes.
- A decoder must consume the declared payload exactly.

The encoder writes envelope and payload directly into one final buffer and
patches the payload length in place; it does not build a payload buffer and
copy it into a second output. The borrowed decoder reads the input slice
directly into final `AwbcProgram` values. Tags, opcodes, kinds, flags, IDs, and
scalars allocate nothing; Vec/String allocate only their final owned storage.
Serde remains a structured-data boundary and is not the canonical executable
identity codec.

The encoder emits tables in stored order. Producers canonicalize strings,
effect sets, function/block/instruction ownership order, source/display rows,
and any semantically unordered collections before encoding. The verifier rejects
noncanonical forms rather than silently sorting attacker-controlled payloads.

### 6.2 Default decode budgets

All limits are checked before allocation and are caller-overridable downward.

| Budget | Default |
|---|---:|
| encoded bytes | 256 MiB |
| strings | 1,000,000 |
| total UTF-8 bytes | 64 MiB |
| runtime types / effect sets / signatures / frame layouts | 262,144 each |
| constants | 1,000,000 |
| functions | 262,144 |
| blocks | 1,000,000 |
| instructions | 8,000,000 |
| resume points | 2,000,000 |
| patterns | 1,000,000 |
| match arms | 2,000,000 |
| intrinsics / host calls / task plans | 262,144 each |
| effect plans | 1,000,000 |
| choices | 262,144 |
| choice options | 1,000,000 |
| content units / line task groups | 1,000,000 each |
| line task nodes | 4,000,000 |
| stream plans | 262,144 |
| pure helpers | 262,144 |
| display-map rows | 2,000,000 |
| source-map rows | 8,000,000 |
| resources | 1,000,000 |
| entries | 262,144 |
| aggregate collection items | 16,000,000 |
| tensor elements | 16,000,000 |
| nesting depth | 64 |

A product profile may set smaller values. Raising defaults requires a resource
analysis and a codec-version-compatible implementation review.

## 7. Lowering `RuntimePlan`, `FlowOp`, and `RuntimeExpr`

Lowering lives compiler-side in `arcweft-runtime-plan::awbc_lower`, not in a
player. It uses four deterministic passes:

1. **Inventory:** collect and sort strings, public IDs, resources, capabilities,
   runtime types, signatures, and callable identities.
2. **Function planning:** assign every flow, pure helper, stream transform,
   line-task helper, condition/guard, and synthetic expression body a function
   and frame layout. Allocate stable slots by parameter order, lexical local
   declaration order, then deterministic temporary order.
3. **CFG lowering:** lower structured operations/expressions to blocks,
   instructions, terminators, patterns, and resume points. Emit explicit scope
   and loop stacks only in the lowering context; they do not survive as AST
   payloads.
4. **Canonicalization and proof:** flatten function-local blocks/instructions to
   global contiguous tables, resolve IDs, canonicalize maps/sets, verify, encode,
   decode, and verify again in compiler tests.

### 7.1 `FlowOp` mapping

| Structured operation | AWBC lowering |
|---|---|
| `Let { pattern, expr }` | lower expression to temp; `BindPattern(Declare)` |
| `LetElse` | temp + `TestPattern`; branch to bind/body or explicit else CFG |
| `Dialogue` | `EnsureContent`; `Dialogue` terminator and dialogue resume block |
| `Choice` | choice/option rows; optional pure condition functions; `Choice` terminator; resume block dispatches selected option effects/target |
| `Await` | lower pending effects; materialize task plan/start; `Await` terminator with optional pattern |
| `AwaitMany` | lower source sequence and bounded task plan; `AwaitMany` terminator; persisted `FiberAwaitManyState` controls deterministic launch/result order |
| `If` | condition temp + `Branch`, then/else blocks, join block |
| `IfLet` | temp + `TestPattern`; optional pure guard block; commit bindings only on successful path |
| `Match` | scrutinee temp; pattern rows and optional guard functions; `Match` terminator; arm/join blocks |
| `Loop` | loop-header block marked `LoopBackedge`; body; backward `Jump`; insert `BudgetYield` according to lowering budget policy |
| `Loop` with a result pattern | value-producing loop with dedicated result slot and break join |
| `While` | header condition + `Branch`; body backedge; exit block |
| `WhileLet` | expression + pattern/guard blocks at header; binding scope per iteration |
| `For` | own the built-in or witness-backed iterator; header calls `next` and retains its returned iterator; borrow-test `Option::Some`, move its item into the pattern, then backedge; `None` exits |
| `Thread` | synthetic flow function + `SpawnFiber`; optional name becomes public/debug ID, not semantics |
| `Scope` | `EnterScope`; body; all normal/control exits route through cleanup block and `ExitScope` |
| `Break(value?)` | optional result write, cleanup chain, jump to current loop exit |
| `Continue` | cleanup chain, jump to current loop header |
| `Goto` | `GotoStatic` tail transfer |
| `GotoExpr` | target expression + `GotoDynamic`; function flag `HAS_DYNAMIC_TARGET` |
| `Return(String)` | intern/load string constant then `Return` |
| `ReturnExpr` | expression temp then `Return` |
| `Effect` | typed `EffectPlan`; `EmitEffect`, `HostCall`, `Goto*`, `Return`, or `Trap` according to the existing effect enum’s semantic category |
| `EnterScope` / `ExitScope` | direct scope instructions |
| `ExitScopeBind` | evaluate value, exit/cleanup, bind in parent scope |
| `Noop` | `Nop`, removed when no map anchor requires it |

`FlowOp` contains authored executable operations. Native bindings, loop progress,
formatter completion, scheduled scope tokens and Await-observer completion use
`NativeRuntimeContinuation`; they cannot inhabit this grammar or reach AWBC
lowering. The lowerer consumes the original structured loop. It does not accept
or reconstruct a native continuation as another source body.

### 7.2 `RuntimeExpr` mapping

- `Value`, `Local`, `EntityRef`: `LoadConst` or existing slot.
- expression `Let`: child scope, expression temp, binding slot, body, exit.
- tuple/bracket/repeat/record/variant: corresponding construction opcodes.
- field/tuple/record projection: corresponding projection opcode.
- `Call`: statically resolved pure/runtime function -> `CallFunction`; host
  catalog target -> `HostCall`; unresolved dynamic call is rejected before AWBC.
- `PureCall`: `CallPureHelper`.
- spread arguments: flattened at lowering when tuple arity is static; otherwise
  a typed sequence materialization plus a host/intrinsic ABI that explicitly
  accepts a sequence. No spread marker survives in register argument lists.
- method calls: resolve to intrinsic, pure helper, function, or host call before
  encoding.
- map/sum: synthetic loop CFG or a revisioned typed intrinsic when the registry
  guarantees identical semantics.
- unary/binary: corresponding typed instruction; `&&` and `||` lower to CFG for
  short-circuiting rather than eager `Binary`.
- expression `If`: branch with one result slot and join.
- `IfLet`: test/guard, binding scope, result slot and join.
- expression `Match`: match table, arm result writes, join.

Patterns lower structurally into the pattern table. Bind targets are frame slot
IDs, typed patterns reference `AwbcTypeId`, and record fields become verified
layout ordinals. Duplicate binding names are rejected before or during AWBC
verification.

### 7.3 Line tasks, streams, and pure helpers

Current string-valued line binding/out/assertion fragments must not be copied
into product AWBC. The compiler lowers executable fragments into `LineTask`
functions and typed effect plans. External capability calls use the ordinary
host-call catalog, while stream operations become `StreamTransform` functions.
Pure helpers become `PureHelper` functions and a metadata row; the existing
scalar evaluator/JIT may use the metadata but must produce the same runtime
value and trap behavior as the compact VM.

## 8. Executor-neutral `FiberState`

```rust
struct FiberState {
    generation: u64,
    entry: AwbcEntryId,
    cursor: { function, block, instruction_offset },
    frames: Vec<FiberFrame>,
    status: Running | Suspended | Returned | Trapped,
    suspension: Option<FiberSuspension>,
    terminal: Option<Returned(value?) | Trapped(FiberTrap)>,
    budget: { remaining, quantum },
    line_cursor: u64,
    streams: Vec<FiberStreamState>,
}
struct FiberFrame {
    function: AwbcFunctionId,
    layout: AwbcFrameLayoutId,
    return_to: Option<{
        resume: AwbcResumePointId,
        destination: Option<AwbcRegisterId>,
    }>,
    registers: Vec<RuntimePlaceStorage<RuntimeValue>>,
    scopes: Vec<{ id, depth }>,
}
```

Each register's storage distinguishes vacant, complete initialized value, and
partial record with an immutable nominal/structural header and defining-order
child cells. Complete runtime values never contain vacant fields. `ReadPlace`
projects only separable record schemas; its mode is a typed Copy/Move tag and
its path uses `RuntimeRecordFieldId` coordinates. The verifier tracks child
availability at joins and blocks whole reads of partial records. Field assignment
restores that child; whole assignment cleans up the remaining child inventory.
Ownership walks visit all surviving child values. Version-1 snapshots map the
same storage tree to inert value snapshots, and restore checks each partial
header, layout, field count and initialized child against its immutable frame
type. Native rollback uses the same tree; this does not establish public native
session persistence.

Child completion and cancellation transfer one `RuntimeLocalSlot` per retained
declaration, including vacant and partial storage. Completed line-scope custody
and its inert snapshot preserve that slot tree; remaining fields are not exported
as repeated bindings of the same declaration. Incoming capture packets still
contain complete values. Parameter-storage extraction validates the full typed
inventory before moving any register, without cloning the frame.

Suspension reasons are dialogue, choice, await, await-many, original Program
fanout, host call, and budget yield. `FiberSuspension<V, O, N>` owns one exhaustive grammar for live
values, opaque targets, and Need handles and their inert save representations.
Only the private inert capabilities implement its codec and cloning. VM and
compiled exits return a `FiberSuspensionNotice` containing the resume target and
reason kind; the fiber retains the single live suspension. Dispatch validates
that notice against the actual fiber instead of replacing it with a second copy.
Retained records,
including dialogue value bindings, reject unknown fields. Before projecting or
constructing a frame, admission checks the reached original terminator, resume
point, function, immutable layout and type binding. It then checks retained
arguments, dialogue slots, effect captures and line-task captures against their
original source and consumer type obligations using the shared resource budget.
Await requires its consumed handle register to remain vacant and validates the
retained Need identity and selected item type. Exact budget stops retain the
current cursor; declared stops must agree with the original terminator.

Await-many state retains its original plan, optional bind pattern, input items,
captures, base Need, next launch index, in-flight indexed child Needs and
index-aligned optional results. The same grammar validates the complete progress
partition and each original template before construction. This is enough to
resume deterministically after host events, snapshot/replay, or hand-off between
VM and compiled code.

An original Program fanout retains its source items in optional owned slots,
the positive dynamic limit, indexed worker Needs, and ordered result slots.
Started item slots are vacant. Free captures remain in the original controller
frame: earlier workers receive admitted unrestricted copies, and the final
worker moves the original captures. Empty input launches no worker. The
controller's accepted Program task owns aggregate publication; it does not mint
an additional Host base task. Admission checks the original controller and
worker Source, capture ABI, consumed source slot, frame custody, and progress
partition before reconstructing live state from an inert public save.

Invariants:

- active frame function equals cursor function;
- frame register count equals its immutable layout slot count;
- safe-point cursors have instruction offset zero;
- running fibers have no suspension; suspended fibers have exactly one;
- returned/trapped fibers have exactly one terminal value;
- scope stack IDs/depths agree with verifier-proven block-entry state;
- stream vectors are indexed by their AWBC table IDs;
- generation is checked before dispatch into a compiled artifact;
- budget is charged only by the dispatcher/VM, never by host or generated code;
- a nested return validates value/destination shape before popping the callee,
  resumes the caller at `return_to.resume`, and writes the value to
  `return_to.destination`; a root return alone makes the fiber terminal.

`FiberCheckpoint` owns an inert projection of the complete state and its original
program owner for a compiled-region transaction. Restoring it admits the original
source and resource obligations; the checkpoint itself is not a persistence
format.

## 9. Shared frames, resume points, safe points, and suspension

A `FiberSafePoint` is `{ generation, cursor, frame_layout, resume? }`. Compiled
metadata lists accepted `(function, block, resume?)` entries. Dispatch requires:

1. matching compiled ABI and program/runtime/host digests;
2. matching fiber generation;
3. running status;
4. cursor at instruction offset zero;
5. active frame function/layout matching metadata;
6. when a resume ID is present, its function/block/layout matching the cursor.

The compact VM checks budget at block entry and before a backward transfer. It
may produce `BudgetYield` only through a verified resume point. Dialogue,
choice, await, await-many, and host call commit their arguments/effect staging,
store a `FiberSuspension`, and return to the driver. On host input, the driver
writes the result to the declared destination/pattern and calls `resume_at`;
`resume_at` validates function/layout and moves to the resume block.

A compiled region follows the same transition. It may update frame registers
and deterministic fiber-local state, but external effects are only staged as
`CompiledStepExit` data. The dispatcher owns status, suspension, terminal, and
budget transitions.

## 10. Semantic verifier

Verification occurs after budgeted decode and before execution or codegen.
Required phases are:

1. **Header/canonical form:** executable ABI, minimum runtime ABI, feature bits,
   host digest, strictly sorted strings/effects, reserved flags.
2. **Table shape:** every index/range, checked range overflow, one owner for each
   block/instruction, contiguous function/block ranges, entry block ownership,
   unique public/map identities where required.
3. **Type graph/constants:** all child type IDs, record/variant name uniqueness,
   acyclic/bounded aggregate constants, exact integer/float/char/tensor shape
   validity, aggregate constant/layout compatibility.
4. **Signatures/frames:** parameter and frame budgets, leading parameter slots,
   exact parameter types, legal slot scope depth, result slot policy, function
   kind/flag consistency.
5. **Patterns:** acyclic bounded graph, field/case bounds, duplicate binding
   targets, typed compatibility, rest-slot compatibility.
6. **CFG:** all targets stay in owner function, every declared block reachable,
   backward edges target `LoopBackedge`, terminator/result shape validity,
   resume ownership and kind.
7. **Definite initialization:** forward dataflow; predecessor merge is
   intersection; every read is initialized; `Clear`, `Drop`, and scope exit
   uninitialize slots; predecessor scope stacks must be identical.
8. **Opcode typing:** construction/projection/operator types, sequence element
   compatibility, helper/intrinsic/function/host/task arity and results,
   return signature, dynamic-target type and function flag.
9. **Effects/capabilities:** returning calls require the callee's effect set to
   be covered by the caller's declared set, using the canonical `EffectId`
   coverage rule (including scoped effects). Effect table members must be
   canonical effect identities. Flow roots and structured function bodies retain
   their closed effects through runtime-plan and AWBC signature publication.
   An authored bound retains its scopes and unused members; an omitted bound
   exposes inferred body effects, including implicit suspension when used.
   Static and dynamic `goto` change the active Flow scope instead of imposing a
   returning-call effect subset check. Static transfers still verify the exact
   Flow target and argument ABI. Every target body and host/task/effect capability
   is checked; host-call signature and mode match catalog/digest; pure helpers
   and guards have no undeclared effects.
10. **Entrypoints:** entry signature equals function/route target signature;
    route bindings reference parameter slots and compatible adapter value types.
11. **Line/choice/stream:** table kind/function kind compatibility, valid
    task/cleanup links, bounded await-many limit, choice targets/conditions/
    effects.
12. **Maps/resources:** source span ordering/budget, location ownership,
    display/content cross-reference agreement, unique resource identity and
    resource access bounds.

Default semantic budgets are 65,536 frame slots/function, 4,096 parameters,
4,096 call arguments, 16,000,000 CFG edges, pattern depth 64, 32,000,000
dataflow steps, and 64 MiB per source span.

Diagnostics carry typed table/index/function/block/register data. They do not
fall back to “invalid bytecode” strings.

## 11. Compact VM execution

The compact VM belongs in `arcweft-core::awbc::vm` and implements a small
executor interface used by the runtime driver:

```rust
trait AwbcExecutor {
    fn step(
        &mut self,
        program: &VerifiedAwbcProgram,
        fiber: &mut FiberState,
        input: &RuntimeStepInput,
        budget: u64,
    ) -> AwbcStepOutput;
}
```

`VerifiedAwbcProgram` is created only by successful verification and holds
precomputed immutable lookup facts (function block ranges, block instruction
ranges, optional decoded constant cache). It does not duplicate executable
semantics.

Dispatch loop:

1. validate running fiber/cursor/frame;
2. check block-entry budget/safe-point policy;
3. execute the block’s instruction range in order, charging one baseline unit
   per instruction (revisioned cost tables are future ABI work);
4. execute exactly one terminator;
5. continue to an internal successor while budget remains, or return a
   structured step output at suspension/host/effect/return/trap/yield;
6. never call filesystem/network/audio/render APIs directly.

Parity with the structured VM is defined over normalized observations, not
internal instruction counts: flow events in order, task requests, effect
requests, dialogue/choice payloads, source/stream queue state, return/trap,
logical timing, and replay-visible IDs. Host events are fed identically to both
executors. Differential tests compare observations after every externally
visible step and final fiber state after canonical normalization.

The dev/test selector is explicit (`StructuredParity`, `CompactVm`, or
`Differential`) and never silently chooses one model after an error. Product
selection consumes canonical AWBC through the product executor boundary.

## 12. Baseline full-script compiled-region ABI

The implemented safe Rust boundary is:

```rust
trait CompiledRegion: Send + Sync {
    fn metadata(&self) -> &CompiledRegionMetadata;
    fn step(&self, input: CompiledRegionInput<'_>) -> CompiledRegionResult;
}
struct CompiledRegionInput<'a> {
    program: &'a AwbcProductProgram,
    format_context: &'a RuntimeFormatContext,
    fiber: &'a mut FiberState,
    instruction_budget: u64,
}
struct CompiledRegionResult {
    consumed: u64,
    exit: CompiledStepExit,
}
```

Baseline codegen is permitted to be an unoptimized direct translation of AWBC
blocks. It must preserve register layout, operation order, exact numeric
semantics, source IDs, and safe-point exits. It receives no host trait or raw
function pointer. Native loaders and executable memory remain outside this
crate.

The execution input retains the admitted executable, original Source and
catalog facts, together with the caller's selected formatter context. Region
execution constructs its VM context from that same admitted owner. A raw code
or type lease cannot replace it or authorize Source readmission.

The safe Rust baseline executes within its selected function. A static call,
project call, helper or callback activation, tail transfer, or return into a
different function ends the slice before that function executes an operation.
The original frame, inputs, return continuation, and cursor pass back to the
dispatcher for selection of the destination's executor. The VM applies this
boundary before charging the next operation; it retains the ordinary slice
budget and batching. Selecting a caller therefore grants no execution capability
to an unselected callee, including a callee that requires a presentation bank.

`CompiledStepExit` mapping is:

| Exit | Dispatcher action |
|---|---|
| `Continue { next }` | validate safe point; set cursor; retain deterministic mutations; charge consumed budget |
| `HostRequest(request)` | validate HostCall resume; store host suspension; return request |
| `Suspended(notice)` | validate notice against the fiber's owned suspension and expected resume kind; retain that suspension |
| `Returned(value)` | mark root/call result according to frame policy |
| `BudgetExhausted { resume }` | validate BudgetYield resume; store budget suspension |
| `Failed(failure)` | restore entry checkpoint, charge consumed work, materialize typed trap/source map |
| `FallbackToVm(fallback)` | restore entry checkpoint; require `consumed == 0`; validate original safe point; dispatch VM |

The dispatcher resets `fiber.budget` to its entry value before charging the
reported count, so generated code cannot self-account or mint budget. A result
that reports more than `min(requested_budget, entry_remaining)` is rejected and
rolled back.

## 13. VM fallback rules

Fallback is allowed only when policy permits it and the fiber is at a verified
region entry. Reasons include unsupported opcode/type/intrinsic, dynamic target,
missing region, stale generation, rejected artifact, host/runtime ABI mismatch,
backend unavailable, budget preemption, and explicit dev selection.

Before a region starts, capability inventory determines whether every opcode in
the region is supported. Predictable unsupported operations should therefore
avoid compiled dispatch entirely. Runtime fallback is reserved for facts that
can change or are data-dependent. No host request/effect may be emitted before a
fallback. Transactional restoration and zero consumed budget make retrying in
the VM observationally identical to never entering compiled code.

ABI/digest mismatch is normally artifact rejection before execution. If policy
allows VM fallback, the selector records the rejection and starts the VM at the
same safe point; it does not invoke an incompatible region and then attempt to
repair state.

## 14. Code artifact and cache identity

A code region records function, entry block, entry resume points, supported
opcode bitset, semantic digest, and contract flags (may suspend/request host,
dynamic target, stages effects). Artifact kinds are JIT, native object, native
shared library, and Wasm module.

Persistent `RuntimeCodeCacheKey` includes:

- cache-key schema version;
- artifact kind;
- canonical program digest;
- canonical region semantic digest;
- AWBC executable ABI and codec version;
- runtime-layout digest;
- host-ABI digest;
- target triple;
- canonical CPU feature digest;
- optional Wasm feature digest;
- backend ID and backend revision;
- optimization level.

The key is hashed with a domain-separated BLAKE3 transcript and
length-prefixed strings. Native JIT and AOT use CPU features; Wasm AOT must set
Wasm features and use a canonical Wasm target triple. Generation is excluded so
an unchanged region can be reused across hot swaps; `RuntimeDispatchKey` adds
`{ generation, region, artifact_digest }` for the live dispatch table.

## 15. Product AWBC payload and regression coverage

Product `.awfb` files contain canonical AWBC v1 only. They neither encode nor
execute a structured `RuntimePlan` fallback. The current
payload contract is defined in [Product AWFB bytecode](../05-build-and-security/product-awfb-bytecode.md);
runtime behavior is defined in [Product AWBC RuntimeStepResult parity](product-awbc-runtime-step-parity.md).
The continuing product codec, verifier, parity, dependency, and payload regression
conditions are listed in [Product payload regression](#product-payload-regression)
below. `RuntimePlan` owns the typed source/development executable and supplies
compiler-side AWBC lowering; its executor contract is defined by the
[shared facade](runtime-step-and-executors.md).

## 16. Native original-source execution

Native execution retains the admitted original program owner. Source work owns
only a coordinate and its role: function root, task root or nested body. The
coordinate carries no independent executable authority. Its program identity,
owner, body, range and metadata limits are admitted before values are moved or
runtime queues are allocated. Branches, loops, formatter bodies and observers
refer to the same original executable; they do not clone an AST into a queue.

A function root is one source work item, including an expression or genuine
end-of-body transition. It contributes zero to the logical pending-operation
count. Empty task and nested-body ranges are structural transitions; function
completion remains a budgeted dispatch. A runtime continuation interrupts the
contiguous authored source prefix exposed to numeric or AOT execution.

Runtime continuations own dynamic bindings, iterator progress and task/scope
completion. A function call or active formatter owns its actual caller queue.
There is no separate retained root or resume cursor. Returning from a function
retires its environment and restores the caller queue before validating the
result or fallthrough, including the failure path. Rollback authenticates the
program and aligns current and saved caller roots with their function contexts;
missing required roots, duplicate roots and foreign owners are rejected.

A joined task retains its unconsumed return position while descendants run.
Skipping that joined parent neither advances its source nor charges a source
operation. Public queue inspection exposes original operations, expressions,
end-of-body positions and continuation kinds as distinct typed observations.
It does not synthesize `FlowOp` values from runtime state. AWBC retains its own
verified bytecode cursor and resume points under the product `FiberState`.

## 17. Test matrix

### Codec

- same program encodes identically across runs and after decode/re-encode;
- all opcode/tag values round-trip; reserved/unknown tag fails at stable offset;
- nonminimal ULEB128, bad magic/version/reserved bits, bad length, trailing data,
  invalid UTF-8, and nesting overflow fail;
- every table/count/string/tensor/aggregate budget fails before allocation.

### Verifier

- bad table/range/owner, register, branch, backedge, resume, frame, entry,
  host-call signature, capability, effect set, type, pattern cycle/depth,
  source/display map and resource diagnostic;
- diamond CFG proves definite-initialization intersection;
- scope-stack mismatch at a join fails;
- all entry kinds/routes and result signatures pass/fail appropriately;
- ConstEval rejects every non-admitted operation and non-const capture;
- NeedTimeout rejects wrong payload, Duration, Timeout identity, or producer
  site ownership.

### VM parity

Fixtures cover bind/let/let-else; dialogue and line cancellation/cleanup; choice
conditions/effects/targets; await ready/error/progress/cancel; await-many limits
and result ordering; if/if-let/match; all loop variants and break values;
threads/scopes; static/dynamic goto; returns/traps; stream transforms and
external capability calls; pure helpers and numeric edge cases.
Parity also covers const-evaluated values against runtime VM semantics and
same-step Need timeout races, save/restore, and late source completion.

### Safe points and codegen

- suspend/resume for dialogue, choice, await, await-many, host, and budget;
- call-frame return through resume point;
- compiled continue, host request, suspension, return, failure, and budget exit;
- fallback restores every mutated fiber field and consumes zero;
- stale generation/digest/layout/host ABI and invalid safe point reject;
- JIT/native/Wasm cache-key sensitivity and generation-independent reuse.

### Product payload regression

- AWFB decodes and runs with no structured bytecode payload;
- malformed AWBC is rejected under product budgets;
- source/display/resource maps survive bundle round trip;
- source/display maps and diagnostics remain semantically equivalent across
  executors;
- product decoders reject structured bytecode and compact sidecars without an
  executable fallback;
- the dependency graph keeps product players independent of syntax, HIR, sema,
  compiler, verifier front ends, CLI, and LSP.

## 18. Affected crates and modules

| Crate/module | Change |
|---|---|
| `arcweft-core::awbc` | canonical schema, codec, verifier, fiber and compact VM |
| `arcweft-runtime-plan` | compiler-side deterministic AWBC lowering |
| `arcweft-runtime-codegen` | AWBC region inventory, cache key, safe compiled-step ABI |
| `arcweft-runtime-driver` | verified program/fiber ownership and executor dispatch |
| `arcweft-runtime-host` | materialize typed requests/exits; no executable semantics duplication |
| `arcweft-bundle::product` | canonical AWBC-only ProgramBytecode section |
| players | consume verified AWBC through runtime boundary only |
| `arcweft-lang-jit-cranelift` | pure-helper backend and the shared region ABI where supported |
| tests/fixtures | differential, negative codec/verifier, product migration corpus |

## 19. Explicit non-goals

- optimizing code generation, register allocation, inlining, deoptimization, or
  tiering heuristics;
- save-game/persistent cache file lifecycle, generation hot-swap protocol, or
  Agent REPL runtime tiers, which are later sequence requests;
- embedding syntax/HIR/type-checker data in product AWBC;
- arbitrary native plugin ABI, executable-memory allocation, dynamic-library
  loading, or host I/O in core/codegen contracts;
- preserving the old compact sidecar or structured product VM as a silent
  compatibility layer;
- making unknown v1 opcodes skippable;
- using `unsafe`, unstable Rust, platform pointers, or native struct layout in
  the executable ABI.
