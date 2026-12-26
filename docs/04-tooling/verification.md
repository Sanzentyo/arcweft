# 形式検証

## 入力

- Contract HIR
- Typed Graph
- Reducer/Flow/Activity contract
- Parser contract
- Shader parameter/resource contract
- Rust export manifest

## Proof IR and backend

`arcweft-verify` owns the solver-neutral proof-expression grammar, typed SMT
problem construction, deterministic SMT-LIB emission, and `SmtBackend` boundary.
A backend receives an `SmtProblem` and returns a typed check result. The exact
expression constructors and result types are owned by
[`arcweft-verify::smt`](../../crates/arcweft-verify/src/smt.rs).

The verifier core remains Sans I/O. Current solver integrations live in adapter
crates:

- `arcweft-verify-oxiz` provides the pure Rust OxiZ adapter.
- `arcweft-verify-z3` provides the external Z3 process adapter.
- `emit` writes the report and SMT-LIB without solving.

CLI and build tooling select an adapter. `arcweft-core`, parser, HIR, and the
verifier core do not spawn solver processes or depend on native solver libraries.

## CLI

```bash
arcw verify game/main.arcw --backend emit --json
arcw verify game/main.arcw --backend oxiz --json
arcw verify game/main.arcw --backend z3 --z3-command z3 --json
arcw verify game/main.arcw --backend emit --emit-obligations obligations.json
arcw verify game/main.arcw --backend emit --emit-smt out/proofs
arcw unsafe game/main.arcw --json
```

## Source proof items and unsafe audits

Arcweft source can contain formal proof items and audited unsafe lifetime
regions. See
[Proofs and Unsafe Lifetime Audits](../01-language/proofs-and-unsafe-audits.md)
for the surface syntax.

Verification must collect:

```text
- generated proof obligations
- proof item bodies
- proof references such as proof = @proof.id
- `#[verify.trusted(reason = "...")]` proof metadata
- transitive trusted proof dependencies
- unsafe lifetime audit blocks
- assume clauses and their proof dependencies
```

Release verification should reject undisclosed audited unsafe, policy-forbidden
trusted proof evidence, and unproven non-trivial lifetime promotion, thread
capture, global mutation, and MustDrop override obligations.

The final project semantic pass owns checked facts and admits one exact HIR
generation. `arcweft-verify` consumes that generation, its symbol authority and
sealed `FinalSemanticAnalysis`. CLI, LSP and Agent tooling borrow those facts;
they do not rerun analysis or manufacture an executable plan after rejection.
The accepted verifier report can carry `proof_body`, `assertion_proof`,
`lifetime_promotion`, and `unsafe_lifetime_audit` obligations for an admitted
project. A checked promotion retains the receiver's type and the reached
activation. An authored proof reference links its registered declaration. A
complete enclosing audit supplies `audited_unsafe` discharge. An accepted
`outlives` theorem supplies `formal_proof` for its proof body and for promotions
with the exact checked receiver type and reached destination. The verifier
checks this structural rule directly. If a requested solver backend has
no SMT query for that relation, the report records `unknown` with the encoding
error and no backend output, without calling the solver. The obligation remains
pending and test and release verification fail. This is distinct from a solver
returning `unknown` (no encoding error) and from an adapter failing to answer
(`outcome: null`).

For a live report, the verifier dispatches encoded queries in obligation order
and attaches each result to its originating row. A successful discharge clears
only that row's pending diagnostic, even if diagnostics have been sorted or
reworded. Proof summaries are updated by registered proof identity. Report
labels, diagnostic text and spans are for presentation, not lookup keys.

Effects are checked as semantic facts, not as ordinary value expressions.
Flow/function effects clauses bound the inferred effects of their bodies:

```arcw
flow effects
effects { signal.write, metric.write, state.write('flow) }
{
    signal.set(@signal.current_flow, @flow.effects)
    metric.set(@metric.choice_count, 1)
    'flow.flags.seen <- true
}
```

`signal.set(...)` requires `signal.write` and `metric.set(...)` requires
`metric.write`; upper-lifetime registry writes such as `'flow.flags.seen <- true`
require `state.write(flow)`, written in source as `state.write('flow)`. Omitted
`effects` infer the body row. Explicit `effects {}` imposes an empty upper
bound; explicit members impose the corresponding checked upper bound. Target
capability availability is checked separately and cannot widen that bound.

When semantic analysis fails, `arcw verify --json` publishes the compiler-owned
rejection and returns a non-success exit code. This version 1
report has `status: "denied"`, its original compilation `stage`, and canonical
diagnostic rows. Typed effect rejections carry
`rejected_obligation_kind: "effect_capability"`. Codes, severity, messages,
source revision-bound spans, primary/secondary labels, notes, suggestions and
commands come from the original diagnostic authority. Each command carries
a `kind` of `fix` for a proposed change or `inspect` for navigation and inspection.
Both the rejected project and a successful verification report use the same
action classification in the [language server](lsp.md). A failed type annotation
retains every diagnostic reported by the nominal resolver, including separate
labels for independent bad arguments and the declaration of a generic type.
The CLI, Agent script operations and REPL share the compiler rejection format.
Solver execution and
`--emit-obligations` and `--emit-smt` require an accepted semantic generation.
The runtime compiler separately checks executable admission. A checked promotion
without an executable transfer fails at `runtime-plan-lower` and labels the
receiver, reached scope selector, and any referenced proof or enclosing audit.

The report draws proof references and unsafe audit metadata from checked inputs.
The language contract defines proof admission and the checker's ownership and
region rules. [Proofs and Unsafe Lifetime Audits](../01-language/proofs-and-unsafe-audits.md).

Each condition of an ordinary `assert.prove` carries its own expression span.
An unresolved condition uses `verify.proof.unresolved` and points to the
expression that still needs a proof. A combined proof obligation covering
multiple claims retains the enclosing proof location.

Project instantiation limits use `compiler.project_instantiation.limit.`
followed by `instances`, `edges`, `structural_nodes`, `type_depth` or `work`.
The compiler rejects the candidate before publishing a cache entry or a
partial plan.

Verifier JSON serializes proof expressions with adjacent tags so string-carrying
variants remain stable across serde implementations:

```json
{ "kind": "var", "value": "signal.write" }
```

## Counterexample

```json
{
  "property": "inv.affection_bounds",
  "failed_in": "reducer.update",
  "trace": [
    { "event": "ChoiceSelected", "id": "choice.opening.listen" }
  ],
  "state_before": { "affection.character.alice": 100 },
  "result_state": { "affection.character.alice": 101 },
  "suggestion": "Clamp affection after addition"
}
```
