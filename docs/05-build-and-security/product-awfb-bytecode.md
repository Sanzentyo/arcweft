# Product AWFB bytecode

Product `.awfb` files use `executable_payload = "awbc_v1"` in the product manifest and store `ProgramBytecode` as canonical AWBC bytes produced by `AwbcProgram::encode_canonical()`. Product execution has no structured `RuntimePlan` fallback. Product bytecode wrappers that embed structured MessagePack or compact sidecars are rejected by product decoders with typed diagnostics.


## Producer contract

Normal source, project, profile, watch, native-run, and web-run product builds
lower canonical AWBC in the compiler-side runtime-plan lowering layer before
bundle encoding. `ArcweftBundle::try_new` links the standard dialogue handler
and its source documents. The bundle codec works on the resulting program
without filesystem or compiler dependencies.

The [product manifest](../schemas/product-awfb-awbc-v1.json) stores the
runtime artifact fingerprint and optional entry Flow. The fingerprint names
the compiler artifact for source diagnostics. The container carries the
content digest of the linked executable. Flow, instruction, line-task group
and stream counts come from the linked AWBC tables whenever a client requests
a summary. The [manifest example](../examples/product-awfb-awbc-v1-manifest.json)
shows the JSON payload separate from the binary section index.

AWBC lowering diagnostics are reported at the product build phase.
Source execution uses the admitted `RuntimePlan` through the
[shared executor facade](../02-runtime/runtime-step-and-executors.md).

Before `Return` or implicit Unit `Complete`, emitted bytecode closes each open
lexical scope with `ExitScope`. Verification and Product admission reject a
terminator that leaves any such scope open. Source-level returns wait for their
registered cleanup under the [block-scope contract](../01-language/block-scopes.md).

## Resume conditions

After control-flow analysis reaches a fixed point, the verifier records changes
in the lexical scope and the value-dependent Copy obligations at block entries
and after each instruction. The position includes the function, block and the
offset of the next instruction. An offset equal to the block length selects its
terminator. The current scope and its verified chain of parents determine the
lexical stack. Register changes include the point where an obligation ceases
to apply.

`AwbcVerifyBudget::resume_proof_nodes` bounds the whole executable. The default
is 4,194,304 nodes. A changed scope or register costs one node, including a
return to the empty state. A new Copy obligation also costs one node for each
descendant of its proof. An unchanged condition costs no additional nodes.
Verification rejects excess nodes before retaining the affected proof.

Only the admitted executable instance can share these conditions. A caller
with bare bytecode derives any required conditions using the same verifier.
No save, bundle, or host request carries this authority. Frame layout, cursor,
typed values, ownership and resource usage remain subject to validation at
each checkpoint and restore.

## Original program Source

Compiler-side AWBC lowering retains the complete original RuntimePlan Source,
including all executable inventories and original Task definitions, even for an
entry-selected artifact. It never reconstructs that Source from emitted bytecode.
`RuntimeTaskSourceArtifact` owns immutable shared bytes and an untrusted original
executable E assertion. Cloning retains the same packet without copying its bytes.

Canonical AWBC v1 writes the Source option immediately after its fixed header.
A present Source writes the 32 E assertion bytes followed by a canonical length
and the strict version-one complete Task Source frame. The binary reader checks
the declared byte bound and preflights the borrowed complete Source grammar and
construction footprint before retaining its bytes or reading later AWBC tables.
Line handle producer storage is bounded by the owning encoded handle domain's
actual producer labels; the general string limit does not multiply that footprint.
The borrowed site kind determines that storage count and checks the producer
limit during preflight. A more permissive limit does not increase the count.
Original type, producer, value class, persistence and site shape are checked
before copying a derived opaque site owner.
The unadmitted schema represents absent Source explicitly; absence grants no
original-program or Task authority. Ordinary compiler lowering attaches Source.

Source transport and wire preflight do not issue a key. Original Source admission
uses one constrained semantic meter and one retained-value allowance across
preflight, genuine namespace construction and the common seal. That seal compares
the recomputed E before completing or publishing Task rows, compares each Task
assertion, and requires the actual upper View authority for View-bound rows.
The completed plan retains that seal's original construction namespace. A Task
assertion resolves an already issued row and its original producer endpoint.
That endpoint belongs to a function or a specific activation, action,
cancellation handler, or cleanup body in a line task group. The Source frame
encodes function owners as nonzero ordinals. A zero discriminator introduces a
line task group ordinal and its body role, with an ordinal for action and
cancellation roles. The seal checks the endpoint in that exact body against the
row's original task coordinate. Executable data equality does not transfer a
program's Source authority.
Execution and restore must bind their original Task rows and exact program lease
through this admitted Source; copying an asserted digest is not admission.
Original Task Source and execution value authority are distinct roles. Source
preparation retains the exact Native or AWBC executable lease alongside the
admitted original program. AWBC arguments, function/capture coordinates and
retained values use the actual AWBC type graph; a Native owner reconstructed from
Source cannot substitute for it. Verifying code and admitting its carried Source
prepares this immutable pair. Each executed task row still needs its original-row
assertion checked before producer publication or restore.

Each pass over a Source frame charges one semantic work unit for every started
32-byte block. A counting writer charges the increase in the number of blocks
as its prefix grows. For example, a 33-byte frame costs two units per pass,
whether the writer supplies one slice or 33 separate bytes. Three passes cost
six units. Empty frames cost zero for the byte traversal. Structural operations,
handle comparisons and transcript fields retain their own costs. Encoded size,
construction storage and transcript limits are still measured in bytes. A failure
on the shared allowance prevents any sibling writer from publishing a digest.

The function-body batch and the line-group batch each authenticate their
complete Flow handle tables once, including unused entries. Every child frame
checks the construction issuer and namespace sizes before resolving references.
Activation, action, cancellation and cleanup bodies can share that authentication
only within the same construction. Each referenced Mark must still belong to
its specified content.

A Source lookup alone grants no executable-row correspondence. Retaining a
producer requires a checked binding to the exact immutable original/code pair
and code-local row. An owning Source preserves that binding and revalidates the
same row under the caller's allowance when borrowed again.

Each selected NeedProducer code row carries an inert `ExpectedTaskPlanKey`.
Lowering obtains it from the target's actual completed original Task row;
canonical AWBC v1 retains its 32 assertion bytes before the selected contract,
site and restart fields. Source admission resolves that assertion only in this
executable's admitted original table, then checks the complete selected ABI.
An absent or foreign key cannot fall back to matching request metadata or site.
The assertion has no conversion into a completed key or producer authority.

An asserted type identity also requires correspondence with the original
executable shape, lexical scope, declaration/layout and field/case bindings,
function contract, and occurrence codec policy. Matching semantic type IDs alone
does not admit a different backend shape. Correlation reads the two owning typed
graphs under the original allowance before retaining a producer or its values.

For AwaitMany this relation includes the original source-container root, even
when its type is separate from the aggregate payload or request arguments.
Payload-only correspondence cannot certify another shape under that source ID.

AWBC executable identity includes the original E assertion, which must pass that
admission, rather than raw Source wire spelling. Source bytes preserve diagnostic
labels in addition to semantic declarations. An identity over assertion data is
not validation evidence for malformed Source or a forged E assertion.

## Function input semantic origins

Each positional AWBC function input retains a mandatory `RuntimeLocalOrigin`
alongside its source role, transfer operation, pattern, and ownership requirement.
Binding coordinates, whole-formal identities, evaluated-result definitions, and
generated local coordinates remain distinct origin domains. Canonical AWBC v1
encodes them with tags `0`, `1`, `2`, and `3`, each followed by exactly 32 identity
bytes. Decoders reject unknown tags, truncated identities, and missing origins;
there is no default identity or legacy reader.

Supplied and captured whole formals require a parameter origin. Generated
formatter, TaskRequest, and Line thunks preserve the captured Core declaration's
origin, including a whole formal or generated coordinate, while recording the
actual capture transfer separately. Table positions, frame registers, closed
types, runtime values, and debug labels do not replace semantic origins.

The input-origin metadata transports identity. It does not by itself prove the
complete function body transcript or whole-image seal.

## Function definition identities

Every AWBC function retains a mandatory `RuntimeFunctionDefinitionIdentity`.
Canonical AWBC v1 writes its fixed 32 identity bytes immediately after the
semantic-role tag. Binary truncation and missing JSON definitions are rejected;
there is no default definition or legacy reader.

Ordinary functions, helpers, methods, and Flow functions preserve the accepted
Core definition. Formatter and TaskRequest recipes have an accepted expression
owner. Generated Line functions have the accepted Line group as their parent.
The owning typed recipe derives a child definition from its parent and its
closed purpose: formatter parameter, TaskRequest, Line activation, source node,
source cancellation rule, or cleanup exit. Source ordinals refer to the parent's
declaration graph before AWBC allocation. Closed types, body bytes, frame and
function table positions, and debug labels do not rename that definition.

Definition identity is distinct from the actual body transcript and complete
function/image seal. Transporting it through a codec is not admission evidence.
