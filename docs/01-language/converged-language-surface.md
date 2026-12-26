# Converged Language, Content, and Presentation Surface

This chapter is the maintained authority for the shared Arcweft authoring
surface across expressions, Dialogue/RichText, View construction, and
presentation lifecycle. Specialized chapters remain the detailed authorities
for their language, runtime, and layout contracts. Keep their source examples
consistent with the shared surface defined here.

## One syntax owner per operation

Arcweft separates operations by semantic role:

```text
construct a value, content value, or message
    ordinary expression / ordinary call

perform an effect without changing continuation structure
    ordinary call

suspend, propagate, branch, transfer, or transition
    keyword expression or statement

obtain persistent identity as a value
    typed @ reference

operate on an existing resource, state owner, or handle
    real inherent or trait method
```

The language must not add a second parser, callable catalog, argument mapper,
or string-based resolver for Dialogue, View, or presentation spelling. Shared
syntax is projected into the legitimate checked owner for its context.

## Lexical symbols and persistent identity

Declaration names are ordinary lexical symbols:

```arcw design
SettingsPanel()
feedback.submit(value = message)
opening()
```

Persistent references are distinct typed values. Family-relative references
remain the canonical hand-authored form when a family default prefix exists:

```arcw design
@view:.settings_panel
@action:.feedback.submit
@flow:.next
@asset:.bg.room
```

Fully qualified references such as `@asset.bg.room` are for generated source,
stored round trips, manifests, tooling, and external interfaces. `@.name` is
accepted only where the enclosing typed construct already owns the family,
such as a line, option, control, or mark identity. Parent-relative authored IDs
use `@super.name` and `@super.super.name` as the canonical spelling.

Persistent identity must not be derived from a lexical binding name,
`SyntaxNodeId`, HIR ID, source order, display label, or formatter output.

## Unary Need, Await, and prefix Try

`Need<T>` is the one-shot temporal carrier. It owns pending/ready/cancelled
state but no domain-error type. Await removes exactly that temporal layer:

```text
await : Need<T> -> T effects { control.suspend }
```

Fallible asynchronous work returns `Need<Result<T, E>>`; optional work returns
`Need<Option<T>>`. `try` is an ordinary prefix expression over the Result or
Option payload:

```arcw design
let config = try load_config()
let image = try await load_avatar(user) with:
    pending progress:
        progress_bar.set(progress.ratio)
```

`with` belongs to the Await expression. `try await` is therefore ordinary
composition, not a special Await or Let form. Arcweft has no postfix `?`, no
`await?`, and no `HirTryForm::PostfixQuestion` compatibility carrier.

Local carrier boundaries use `result {}` and `option {}`. Normal tails are
wrapped in Ok/Some without flattening. `try { ... }` remains ordinary
`Try(Block)` and creates no boundary; `need {}` is not introduced.

`await _` constructs the ordinary `Need<T> -> T` implicit callable. Bare
`try await _` normally fails because that callable has no matching carrier
boundary. Canonical carrier-returning partials use
`result { try await _ }` or `option { try await _ }`. Inside a pipeline,
`await ^` reads the once-evaluated pipe-left value and `try await ^` uses the
nearest existing carrier boundary; `^` creates no callable boundary.

Cancellation is a non-returning cancellation-scope transfer, not Result Err.
Await-specific `error` and `denied` handlers are removed; domain outcomes are
handled through the awaited payload. Pending remains a temporal observer.

Generic timeout is the ordinary resolved combinator
`timeout(Need<T>, Duration) -> Need<Result<T, Timeout>>`. It uses logical
runtime time, races deterministically, and does not grant producer-cancellation
authority. It is not Await syntax or an Await handler.

`const { ... }` is a separate compile-time phase fence. It returns the tail
type directly, captures only admitted const values, and is replaced by one
typed constant before final RuntimePlan publication. It is not a Result/Option
carrier boundary and Try residuals cannot cross it into runtime phase.

## Calls, methods, and pipelines

The candidates for `receiver.method(args)` are inherent methods, visible trait
methods, and visible functions with an [explicit receiver](functions-and-pipeline.md#explicit-extension-receiver).
An ordinary parameter with a matching type cannot opt a free function into this
lookup. Distinct viable candidates are ambiguous.

A pipeline evaluates its left operand once before the right. Without `^`, the
right side must produce a function value that accepts the left value in a new
one-argument group. With `^`, each placeholder reads that binding under the
ordinary move and copy rules. Closures start their own scope. A nested pipe
takes ownership of placeholders on its right. `_` creates an implicit callable.

```arcw fragment number
value |> transform(options)
raw_score |> clamp(0, ^, 100)
```

## Dialogue content code boundaries

Dialogue/RichText mode uses these code escapes:

```arcw design
#name
#profile.display_name
#[arbitrary_expression]
#format_score(score)
#strong()[important]
#fuga()[#qux()[text]]
```

The shorthand reads each identifier in full, without consulting the visible
bindings. A personal name followed by a suffix is written `#[名前]さん`.
Both `#名前。[p]` and `#名前 [p]` keep the text after the identifier.
See [pure interpolation](dialogue-content-actions-ruby-and-interpolation.md#pure-interpolation-with-displaytext).

`#call(args)` evaluates during content construction or reactive evaluation and
inserts its accepted content result. It is not required to be pure merely
because it uses `#`; the ordinary effect row of the enclosing Flow, View, or
static-certification context decides whether its effects are allowed. Its
result must satisfy the checked content-root contract. `Unit` or an arbitrary
runtime value is not silently converted into content.

The former dollar-delimited interpolation spelling is removed. It is not
retained as an alias or migration reader; use `#[expr]`.

## Attached content roles

Every attached block is parsed losslessly with the complete content grammar.
The selected callee schema and surrounding expected role decide admission:

```text
InlineContent
    text, interpolation, Ruby, nested content calls

RichContent
    InlineContent plus hard line breaks

DialogueContent
    RichContent plus page/wait/state controls, marks, and timeline calls
```

These are checked admission roles, not three parallel runtime wire models.
They lower to one renderer-neutral checked content sequence.

The closed attached-body policies are:

```text
PreserveBodyRole
    strong, em, color, font, size, layout, transform, effect, fx

InlineOnly
    ruby

RichOnly
    object and text-proxy/hit-region owners

LiteralOnly
    raw

DeclaredRole
    project/user content callables
```

Project/user callables declare `DeclaredRole` with one dedicated trailing
attached-content parameter after all ordinary `()` parameter groups and before
the result:

```arcw design
fn surround(color: Color)[body: RichContent] -> DialogueContent {
    compose(color, body)
}

fn maybe()[body?: InlineContent] -> DialogueContent {
    match body {
        Some(content) => content
        None => empty_content()
    }
}

fn fallback()[body: DialogueContent = default_content()] -> DialogueContent {
    body
}
```

The role tokens in this bracket are the closed admission roles above, not
ordinary type references. `body` is a simple callable-local binding. No marker
means required, `?` means optional, and `= expression` means defaulted; `?` and
`=` cannot be combined. Optional bodies bind as `Option<DialogueContent>`.
Required and defaulted bodies bind as `DialogueContent`; a default expression
is checked as exact standard `DialogueContent` and runs in the callee only when
the caller omits the body. A project attached-content declaration requires the
exact standard `DialogueContent` result.

A default may call the declaring function, a mutually recursive function, a
generic instantiation, or a callable in another module. Its checked identity
uses an acyclic default-expression transcript whose callable references end at
exact checked declaration/schema/effect facts. The callable interface is
sealed once after those defaults; there is no preliminary interface identity
and no call/recursion restriction introduced solely for hashing.

Default expressions retain their checked effects and suspension behavior.
The attached default contributes to the inferred effect row of the terminal
group. Earlier groups create continuations with their ordinary arguments and
the latent terminal effect row.
Omission enters the declaring callable's ordinary function frame, evaluates
the default exactly once in its `None` prologue branch, binds the declared
content local, and then continues into the authored body. Presence bypasses
that branch. Project calls, including curried groups, use the same structured
function-site and native/AWBC call-return authority as other ordinary
functions; an effectful default is neither rejected for being a default nor
run through a pure-helper or content-specific interpreter.

The attached body is a distinct terminal runtime operand, not an ordinary
parenthesized argument. `DialogueLine` content is different: it is a
line-owned semantic content operand under the dialogue application authority
and never occupies this attached-body channel.

Content construction evaluates display-value bindings and snapshots the
captures of reveal-time effect callbacks; it does not execute those effects.
At reveal, the exact materialized effect site invokes its stored ordinary
runtime function once through the normal structured or AWBC scheduler. Root
and nested content use this same callback channel. A line-task action or delay
does not execute the same rich-text effect in parallel.

Consequently this is valid in Dialogue content:

```arcw fragment content
#strong()[text[p]]
```

Lexical modifiers apply only to displayed fragments. Timeline controls retain
their order and identity, are not styled, and do not end the lexical modifier
scope. Thus both `A` and `B` are strong below, while Page remains an unstyled
control between them:

```arcw fragment content
#strong()[A[p]B]
```

Ruby's base is `InlineContent`, so the corresponding page control is rejected
by the ordinary role check:

```arcw design
#ruby("きょう")[#strong()[今日[p]]]
```

`[clear]` clears displayed state and `[reset]` resets sequential line state;
neither closes an enclosing lexical content modifier.

## Content calls, timeline calls, and marks

Content construction and reveal-time execution are different operations:

```arcw design
#fuga(args)
    evaluate now and insert the checked content result

[call fuga(args)]
    execute a zero-width timeline operation when reveal reaches this point

[mark @.point]
    publish a typed zero-width line-local identity
```

`[call]` accepts only the existing typed timeline-call result/failure contract;
it does not discard arbitrary values. The former bang-prefixed call spelling is
removed.

An unknown dot selector never falls back to a custom call, mark, layout, or
effect. Custom content, timeline work, and marks use `#hoge()`,
`[call hoge()]`, and `[mark @.hoge]` respectively. Closed shorthand is reserved
for point controls whose owning enum explicitly declares it.

## Ruby

All Ruby surfaces lower to the existing single checked Ruby owner. Surface
choice is syntax/formatter information and does not enter HIR, runtime plans,
bundles, saves, renderers, or Agent values.

The retained forms are:

```arcw fragment content
#ruby("へんなゆめ")[変な夢]
｜変な夢《へんなゆめ》
|[変な夢](へんなゆめ)
```

The reading is the required positional operand of `ruby`; the attached body is
the required `InlineContent` base. Only typography settings already owned by
the checked Ruby schema may be named options.

The typed call and the two authoring delimiters above are the complete Ruby
surface.

The former compact and bracket Ruby alternatives are absent rather than
deprecated: no removed-spelling recognizer, migration diagnostic, or formatter
rewrite is retained for them.

No external text-service codec, interchange profile, or parallel segmented
Ruby model is added. Per-character Ruby is represented by adjacent Ruby nodes.

## View uses shared expressions and retained projection

View bodies use ordinary call, block, `if`, `match`, and `for` syntax. View
sema still projects them into retained View-owned branch, repeat, fragment, and
subscription owners; using shared syntax does not turn them into one-shot Flow
execution.

`AwaitView` is removed. Reactive `Need` observation uses ordinary `match` in a
View context. Domain Result is nested inside Ready rather than duplicated as a
Need error state:

```arcw design
match load_avatar(user) {
    .pending(progress) => SkeletonCircle(progress = progress)
    .ready(.Ok(image)) => Image(image)
    .ready(.Err(error)) => ErrorMessage(error)
}
```

The checked View projection owns state coverage, subscription identity,
branch switching, cancellation, mount occurrence, save/replay, and hot reload.
Outside View, `await` remains continuation suspension; its meaning is not
changed by expected type.

## Presentation lifecycle and actions

Construction and mounting are separate:

```arcw design
let value = SettingsPanel()
let panel = mount(value)
panel.release()
```

`mount` is an ordinary resolved intrinsic with a presentation effect. The
enclosing presentation scope owns mount lifetime; dropping or ignoring a
returned handle does not immediately unmount the value.

Action declarations own typed channel identity and payload schema:

```arcw design
pub action feedback.submit(value: String)

emit(feedback.submit(value = message))
let submitted = await receive(feedback.submit)
```

`action.invoke` string dispatch and a parallel action schema are not retained.
The exact `emit`/`receive` continuation shape is owned by the common callable
and suspension contracts.

Calling a typed Action channel constructs its nominal payload value. Fixed
required parameters follow the ordinary positional/named argument rules, and
the channel remains callable through a local binding or closure capture.
The callee is evaluated before arguments, arguments are evaluated in source
order, and fields are stored in declaration order. Payloads from different
Action declarations remain distinct even when their field shapes coincide.
The payload's nominal declaration identity retains the original Action public
ID independently of its lexical binding. Alias and capture do not mint a new
channel identity or replace the original payload declaration.

## Smaller retained decisions

- Choice compact arms keep `->` for `goto` and `=>` for `out`; complex behavior
  uses the full option block.
- Navigation named arguments use ordinary `=` spelling.
- Closed enum shorthand uses `.Variant` under an expected enum type; bare names
  remain lexical symbols or owner-specific property keywords.
- Typed Style property names may remain hyphenated. Type safety comes from the
  owning property enum and value schema, not from converting names to
  `snake_case`.
- The old flat-fence dialogue syntax has no stable parser success path.

## Required implementation shape

Every migration is deletion-driven and vertical:

```text
syntax -> HIR -> sema -> compiler/runtime plan -> runtime/AWBC
       -> formatter/LSP/preview -> fixtures/docs
```

Do not publish a syntax-only alias, source-string reparse, copied content
schema, fallback resolver, or renderer-side reinterpretation. Limits for
nesting, nodes, calls, arguments, and authored bytes belong to the existing
content construction authority and fail atomically.
