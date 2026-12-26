# Patterns and Structured Bindings

Arcweft has one pattern language used by `match`, `if let`, `while let`, `let ... else`, destructuring `let`, and some function parameters.

A pattern consumes the complete region assigned to it by its enclosing grammar.
Significant input after a completed pattern is an error, including after a
closing tuple, record, variant-payload, or sequence delimiter. Recovery retains
the recognized pattern family and children, together with the exact trailing
input span; it does not discard that input or move it into the enclosing node.
The typed source and HIR projections preserve this recovery state.

## Basic patterns

```arcw design
_                    // wildcard
x                    // binding
mut x                // mutable local binding, advanced use
42                   // literal
"hello"              // literal string
@choice.opening.listen // entity reference literal
.Some(x)             // enum variant, type inferred
.Ok(value)            // Result success
.Err(err)             // Result error
```

A typed binding may also be mutable: `let mut value: Type = initializer`.
The `mut` keyword, binding name, and annotation keep separate source evidence;
the annotation preserves the same declaration's mutability. Or-pattern
alternatives must agree on binding mutability as well as binding names.

## Tuple patterns

```arcw design
let (actor, voice) = pair

match result {
    .Ok((actor, voice)) => actor
    .Err(e) => return Err(e)
}
```

Nested tuple destructuring is supported:

```arcw design
let (actor, (face0, _, voice)) = line_result
```

`_` discards the value. If the discarded value implements `CancelOnDrop`, it is dropped/cancelled immediately.

## Record / struct patterns

```arcw design
match event {
    .ChoiceSelected { id } => handle_choice(id)
    .View { event: view_event } => handle_view(view_event)
    .TruckFinished { result: TruckResult { score, rank, .. } } => handle_rank(rank)
    _ => ()
}
```

Rules:

```text
field        binds field with the same name
field: name  binds field to a different local name
..           ignores remaining fields
..record     accepts remaining fields and binds the original complete record
```

Without a rest, a record pattern is exact and rejects additional fields.
`..record` does not construct a residual record: after all field patterns
match, it binds the same complete record value that was matched.

## Enum patterns

Construct a record variant with named arguments, for example
`.ChoiceSelected(id = selected)`. The arguments evaluate in source order.
The payload stores them in the case's declared field order.

```arcw design
match maybe_route {
    .Some(route) => goto route
    .None => goto @flow.title
}
```

When the expected enum type is known, short `.Variant` syntax is preferred:

```arcw design
.Some(x)
.Err(e)
.ChoiceSelected { id }
```

Fully qualified variant names are allowed when needed:

```arcw design
Option.Some(x)
Result.Err(e)
GameEvent.ChoiceSelected { id }
```

## Bracket sequence patterns

Sequence patterns use fixed-length brackets and rest patterns.

```arcw design
match items {
    [] => .Empty
    [one] => .One(one)
    [first, ..] => .NonEmpty(first)
    [first, ..rest] => .Many(first, rest)
}
```

A sequence pattern without a rest is exact. `..` accepts and ignores an
unmatched tail, while `..rest` binds that tail as a sequence after every fixed
element pattern matches.

`Vec`, `Array`, and borrowed `Slice` destructuring use the same `[ ... ]`
surface syntax. Type checking decides which sequence-like scrutinee forms are
accepted and applies the corresponding lifetime rules.

## Binding entire pattern

Whole-pattern binding is supported without `@`. `@` remains reserved for
attributes and scenario commands, so pattern binding uses a leading name followed
by a non-binding pattern in contexts where this is unambiguous.

```arcw design
match event {
    ev .ChoiceSelected { id } => {
        log.info("choice event {ev:?}", ev = ev)
        handle_choice(id)
    }
    _ => ()
}
```

The binding name captures the entire matched value, while nested fields such as
`id` are still bound by the inner pattern.

## Pattern guards

Arcweft uses `when` for pattern guards to align with hooks and contracts.

```arcw design
match selected.id {
    @choice.opening.listen when state.affection[@character.alice] >= 3 => @flow.alice_intro
    @choice.opening.listen => @flow.alice_locked
    _ => @flow.quiet_intro
}
```

`when` bindings can use names bound by the pattern.

```arcw design
match event {
    .ChoiceSelected { id } when choice_enabled(id, state) => handle_choice(id)
    _ => ()
}
```

A guard may read a pattern-bound value only when that exact value is Copy.
Reading an affine binding or mutating a pattern-bound place in the guard is
rejected. The matched value remains owned by the scrutinee until the guard
succeeds; a failed guard can therefore continue to a later arm without losing
an affine sibling that the guard did not read. For a dynamically represented
function value, the runtime checks the selected binding's Copy obligation.

## Pattern scope

Bindings introduced by a pattern are scoped to the arm/body where the pattern succeeded.

```arcw design
if let .Some(route) = state.route_override {
    goto route
}

// route is not visible here
```

For `let ... else`, bindings are visible after the statement only when the
else block is statically typed as `Never` (`!`). A failure branch with a
normal continuation is rejected; all-branch divergence and a `Never`-returning
expression are checked through the same control-flow and type rules.

```arcw design
let .Some(route) = state.route_override else {
    goto @flow.title
}

goto route
```

