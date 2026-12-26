# Proofs and Unsafe Lifetime Audits

Arcweft prefers statically checked lifetime, thread, and drop rules. When the
compiler cannot prove an operation automatically, the author must choose one of
two explicit mechanisms:

```text
formal proof:
  verifier discharges generated obligations

audited unsafe:
  human-audited escape hatch with mandatory metadata and SAFETY docs
```

Both mechanisms are visible to tooling, diagnostics, manifests, review, and
release policy. They must not bypass Sans I/O crate boundaries.

## Formal proof items

Formal proofs are top-level items identified by an ordinary local name. Proof
calls inside their bodies use ordinary callable names, such as `lemma(value)`.
The canonical declaration header is `proof name(...)`; a generated or fully
elaborated header such as `proof @proof:.name name(...)` (or
`proof @proof.name name(...)`) is accepted and emits the
`style::redundant_decl_identity` warning for hand-written source. The short
relative form `proof @.name name(...)` is accepted and normalized to the same
typed `proof.name` identity. `#[generated]` emits the generated-surface
information instead, and `#[allow(style::redundant_decl_identity)]` suppresses
only the redundant-identity warning.

Exactly one fixed parameter group is required, including `()` for no parameters.
Generic parameters, an explicit return type, and a `where` clause use the callable
header grammar. `requires` and `ensures` are typed header contracts before the
body. A body is an expression introduced by `=` or a typed proof block. An
omitted return type is Unit; a non-Unit result requires a corresponding body
value. See [contracts](contracts.md).

```arcw module
proof nonnegative(value: i64)
requires value >= 0i64
ensures value >= 0i64
= ()
```

Type checking a proof body does not establish formal proof discharge. A
precondition alone also does not prove the body:

```arcw module
proof requires_only() requires true = ()
```

The current verifier reports this accepted declaration as a `proof_body`
obligation with missing discharge. Test and release policy reject that missing
evidence. The source span and registered proof identity remain in the report.

The body verifies its `assert.prove` claims and `ensures` against `requires`.
Inside `ensures`, `result` is the checked value returned by the body. The
verifier projects pure Boolean, Unit, and fixed-width integer values from the
accepted body and from statically selected proof and pure function calls. It
checks integer negation, addition, subtraction, and multiplication against the
declared width on the paths that evaluate them. Requirements of a selected call
become obligations at the call site. The verifier can discharge the resulting
bounded formulas directly or accept an unsatisfiable counterexample query from
a solver. During compilation, an unresolved `assert.prove` inside a proof body
blocks publication. The diagnostic points to the original statement for a single
claim and to the proof declaration for a combined obligation with several claims.

### Structural induction

A Unit `proof` over a closed project enum can state the property in `ensures`
and use `= ()` as its body. Each `requires` is a premise. The verifier first
tries reduction and then checks every constructor of an eligible parameter. In
each constructor case, it introduces induction hypotheses only for fields of
that parameter's type, including fields reached through tuples. The other
parameters stay universally quantified in each induction hypothesis.

Proofs can use closed project enums with positional payloads, tuples, booleans,
and fixed-width integers. The verifier obtains each constructor and function
identity from semantic analysis. It unfolds pure, first-order source functions
whose bodies use the supported literals, constructors, calls, operators,
conditionals, and exhaustive unguarded `match` expressions. Before unfolding
a recursive definition, it checks that the same fixed parameter decreases to a
strict constructor subterm at every recursive call. A cycle through several
functions falls outside the current termination proof. A nominal field must
belong to the admitted value domain before the verifier can use its type for
induction or equality.

Boolean reasoning splits on conditionals and uses fixed-width integer order.
Arithmetic in an unfolded runtime definition denotes that definition's
fixed-width operation. The verifier can establish equality of two applications
of that operation to equal operands. Arithmetic written directly in a scalar
proof continues to produce the checked-width obligations described above.

After every case succeeds, the existing `proof_body` obligation is discharged
as `formal_proof`. Verified equalities and Boolean conclusions from the same
module can simplify later proof goals. A conditional lemma requires its
premises at each use. The verifier processes dependencies to a fixed point
within deterministic depth and work limits. It excludes trusted and pending
proofs from this reasoning. An unsupported expression, unproved case, or
exhausted budget leaves the obligation pending.

The release verification fixtures exercise
[list reversal](../../tests/fixtures/arcw/structural_proof/list.arcw),
[tree mirroring](../../tests/fixtures/arcw/structural_proof/tree.arcw),
[insertion sort and exact occurrence counts](../../tests/fixtures/arcw/structural_proof/sort.arcw),
and [the mini arithmetic compiler](../../tests/fixtures/arcw/structural_proof/mini_compiler.arcw).

## Proof references

Proof blocks call registered proof declarations through the same typed call
authority used by semantic analysis:

```arcw module
proof lemma() = ()

proof dependent() {
    lemma();
}
```

An unknown callable is a semantic rejection, with the original call-target
diagnostic and source span. It does not publish an accepted verifier generation.
Well-typed calls retain their selected declaration and result facts; those facts
do not by themselves discharge either proof body. Public `proof.name` identities
remain available for tooling and reports. Proof dependencies are not authored
as body-local `use`, `check`, or `assume` clauses.

## Trusted proof metadata

A fact outside Arcweft's verifier is represented by a normal proof with explicit
typed trust metadata. There is no separate trusted-axiom declaration family.

```arcw module
#[verify.trusted(reason = "resource manifest hashes are generated by signed build tooling")]
proof resource_manifest_hashes() = ()
```

The `reason` argument is mandatory and must be one non-interpolated string
literal whose decoded value contains non-whitespace text. Escape sequences are
decoded once, then the exact decoded value—including leading and trailing
whitespace—is retained in declaration metadata.
`verify.trusted` is rejected on every non-proof declaration. Proofs depend on
proofs:

```arcw design
proof voice_manifest_safe() {
    resource_manifest_hashes();
}
```

The verifier reports the trust declaration, its decoded reason, and the
attribute's exact source range. A policy that forbids trusted proofs reports an
error at that attribute. The report lists the trusted declarations reached
through statically selected source calls, including indirect calls through
ordinary functions. Each proof carries its own pending proof-body obligation
until formal discharge.

## Unsafe lifetime blocks

`unsafe lifetime` is the manual audit escape hatch for lifetime promotion or
borrow proof cases that the compiler cannot verify.

```arcw design
unsafe lifetime @unsafe.cache_last_line
reason = "temporary debug cache until formal proof is added"
{
    /// SAFETY:
    /// The cached summary is cloned from owned line data before the line scope
    /// exits. No borrowed text cluster or presentation handle escapes.
    cache.last_line = line.summary().promote_unchecked('session)
}
```

Rules:

```text
- an unsafe lifetime block requires an @unsafe.* id
- a human-readable reason is required
- a doc comment containing SAFETY is required
- the block creates audit obligations
- it does not grant filesystem, network, device, GPU, or OS capabilities
```

Write the reason as a nonempty string literal. The checked audit retains the
source operand, and the report retains the decoded text.

The block uses its enclosing body's statement grammar and executes in source
order in its own lexical scope. Its locals and deferred cleanup belong to that
scope. Cleanup completes before execution continues after the block. A return
or loop transfer keeps its enclosing target and leaves the block through normal
scope cleanup. An independently executed Thread or closure needs its own audit
for operations in its body.

Diagnostics should point at the operation and the required proof/audit path:

```text
error: lifetime promotion from 'line to 'flow is not proven
help: use value.promote('flow, proof = @proof.id)
help: or use value.promote_unchecked('flow) inside unsafe lifetime @unsafe.id
```

Both forms take a receiver and one positional bare lifetime selector, such as
`'flow`. `promote` also accepts a named `proof = @proof.id` operand. The
selector and proof reference are static operands. Resolve the proof in the
caller's declaration scope and retain the source of each operand for diagnostics.
Select the destination from the activations reached by the operation. In
particular, a Flow body reaches its Flow activation and an attached dialogue
body reaches its Line activation. The checked receiver of a safe promotion
must be owned. A borrow or borrowed slice carried in a field, enum payload, or
collection element also makes the receiver borrowed. A generic argument
contributes to this check when it is used in the value's storage. The same
borrow rejection applies inside an audit. An audited callable can be transferred
to a reached Flow or Line when the checked receiver identifies its owned
captures. A runtime Flow or function body can select `'session`, `'global`,
or `'persistent` for independently owned data. These destinations also
require bounded replay-safe canonical encoding. A write to the registry
or persistent storage has its own operation and capability.
Runtime admission checks the complete retained value graph before moving it. Callable
signatures and deferred result types describe operations. The ownership
check follows resolved capture bindings and the function values returned by
the receiver expression. A borrow retained in a closure's captures makes that
closure a borrowed receiver. The check follows callable values stored in
tuple and sequence elements, initialized record fields, and selected
variant, `Option`, and `Result` constructor payloads. Record shorthand uses
the checked local binding as its field source. A zero-length array or a
discarded argument contributes no stored capture.
Field access follows only the selected declaration fields through aliases and
returned values. A carrier block follows its reachable normal result and
the payload of each `Result` residual delivered to that block. A `try`
expression used as a value follows the operand's success payload.
For a direct call to a source function, the ownership check follows its
reachable return values and normal result under
the selected call's type arguments. When the result uses a function value
from a whole parameter binding, the check follows the expression supplied to
that parameter in the selected argument group. A binding inside a tuple,
record, or sequence parameter pattern follows its selected component through
that group. Discarded siblings contribute no capture. A sequence rest binding
retains the suffix, and a record rest binding retains the complete record.
A variant pattern follows the matching case and the selected payload fields.
An immutable pattern binding follows its initializer or scrutinee through the
same projections, including bindings in `let else`, `if let`, and `match`.
A positional rest parameter follows the supplied elements and spreads in
argument order. For recursive calls, the check propagates capture dependencies
until they stop growing, using the storage properties of the selected type
arguments and the supplied value parameters.
A call through a known function value follows the returned callable's
storage. The closure's creation scope supplies captured values, and the
selected invocation supplies its parameters, including an implicit callable's
`_`. When `try` forms the callable body, the receiver check follows the
success and residual payloads delivered to its caller. For a generic source function
used as a value, the checked specialization maps the function scheme's type
arguments back to the declaration's parameters. Resolve those arguments in
the scope where the function value was specialized. If the selected invocation
specializes the scheme, use its type arguments in the call's scope.
A function value produced by a loop can carry captures from a reachable break
that targets that loop. A partial application retains the runtime inputs of its
completed parameter groups. When a returned partial application is called,
each completed group supplies values from the scope where that group was
applied. Later groups specialize the remaining type parameters of that call.
The receiver check follows the completed body's result, including any earlier
or later inputs that it keeps in the returned value.
An explicit proof supplies evidence about lifetimes and leaves the receiver's
ownership unchanged. A proof can state that a whole owned parameter outlives
a destination using a typed postcondition.

```arcw module
proof keep_summary(value: String)
ensures value.outlives('flow)
= ()

flow summary() -> String {
    return "saved".promote('flow, proof = @proof.keep_summary)
}
```

The verifier discharges this rule for an unconditional proof with one fixed
parameter, a single `outlives` postcondition, a Unit body, and no trust attribute. It
checks that the complete parameter type is independently owned under the
registered storage schema and bounded ownership traversal. The use site must
have the same checked receiver type and select the same destination. The
destination must separately be reached at the use site. The rule covers value
graphs without a scoped resource lease. A proof reference whose theorem does
not match leaves the promotion pending.

## Release policy

Projects choose a proof mode.

```text
dev:
  parse and record proof/audit metadata, but allow incomplete proofs

test:
  verify required proofs; audited unsafe allowed by policy

release:
  reject undisclosed audited unsafe and trusted proof evidence unless policy
  explicitly allows it; require formal evidence for non-trivial lifetime
  promotion, thread capture, global mutation, and MustDrop overrides
```

The CLI owns policy enforcement:

```bash
arcw verify game/main.arcw --mode test
arcw verify game/main.arcw --mode release
arcw verify game/main.arcw --emit-obligations out/proofs
```

## Verifier ownership

```text
arcweft-lang-hir
  public HIR facade consumed by verifier/tooling

arcweft-verify
  Sans I/O proof obligations, audit summaries, policy diagnostics, SMT problems

arcweft-verify-z3
  external Z3 process adapter

arcweft-verify-oxiz
  pure Rust OxiZ adapter boundary
```

The verifier contract defines obligations for lifetime promotion, unsafe
lifetime audits, upper-lifetime registry writes, effect capability writes,
thread capture, thread join typing, trusted assumptions, raw syntax that reaches
semantic analysis, and sibling thread or line child task write conflicts.
The verification guide describes accepted reports and semantic rejection reports.
[Verification reports](../04-tooling/verification.md).

A flow or function contract such as
`effects { signal.write, state.write('flow) }` grants those capabilities inside
the body. The semantic checker uses them to admit writes such as
`signal.set(...)` and `'flow.flags.seen <- true`. A missing required capability
rejects semantic analysis.

The semantic checker tracks blocks, branches, line plans, cancellation rules,
bounded loop fixed points, and scoped `defer` outcomes. For a resource that
requires discharge, cancellation cleanup must use `defer on cancelled` or an
unqualified `defer`.

Proof declarations, header contracts, bodies, and calls must have accepted HIR
and checker-owned facts
before the verifier collects their `proof_body` obligations. An unknown
proof call is rejected at that admission boundary. An `unsafe lifetime` block
must contain the unchecked promotion it
justifies. Region checking rejects borrowed values that escape through block
final values, `return`, line-plan `out`, or upper-lifetime registry writes, and
tracks direct local borrow drops through path-sensitive branch merges. The
verifier records a formal proof when its checked relation meets the rule above.
CLI/LSP consume the verifier report schema through `arcweft-verify`.

`arcw verify` checks the accepted semantic generation before runtime plan
generation. For `assert.prove`, the verifier emits counterexample queries for
Boolean literals, checked local bindings, and the Boolean
operators `!`, `&&`, `||`, `=>`, `==`, and `!=`. Each assertion condition
has its own obligation. An unsatisfiable counterexample query discharges the
condition in the report. A satisfiable query retains its counterexample, and
conditions outside the supported fragment remain pending.

The compiler checks the same Boolean queries with a bounded finite proof.
It reduces the query to clauses and propagates forced values before trying
unresolved assignments. Clause construction and search share the work limit.
It admits a statement only when every condition is proved for the original
checked generation. Runtime plan assembly omits that statement in both the
ordinary body and each closed instance. A counterexample, unsupported
condition, or exhausted proof budget blocks publication. Solver reports
from tooling remain diagnostics and are not executable inputs.

