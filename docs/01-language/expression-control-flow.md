# Expression Control Flow

## `if` as expression

```arcw design
let face = if state.affection[@character.alice] >= 3 {
    smile
} else {
    worried
}
```

Rules:

```text
- if used as a value, else is required.
- then and else branch types must unify.
- if used as a statement, else may be omitted and the type is Unit.
```

Statement form:

```arcw design
if state.flags.contains(.debug) {
    log.info("debug mode")
}
```

Value form:

```arcw design
let route = if ready {
    @flow.alice_intro
} else {
    @flow.alice_locked
}
```

## Evaluated-effect calls as block tails

An evaluated-effect call executes at its expression site whether it is an
expression statement or the final expression of a block. A call that returns
`Unit` supplies the block's `Unit` value after its effect; a call that returns
`Never` does not continue. A pipe into an evaluated-effect call evaluates its
left side once before the effect.

```arcw module
fn trace(message: String) -> Unit {
    log.info(message)
}
```

## `if let`

```arcw fragment route-value
if let .Some(route) = state.route_override {
    goto route
} else {
    goto @flow.title
}
```

Value form:

```arcw design
let route = if let .Some(route) = state.route_override {
    route
} else {
    @flow.title
}
```

Optional guard:

```arcw design
if let .Some(route) = state.route_override when route_available(route, state) {
    goto route
}
```

## `let ... else`

```arcw fragment route-value
let .Some(route) = state.route_override else {
    goto @flow.title
}

goto route
```

The `else` block must diverge or leave the current continuation.

Allowed:

```arcw design
return Err(.MissingRoute)
goto @flow.title
break value
continue
panic("missing route")
```

Not allowed:

```arcw error selected sema.let_else.continues
let .Some(route) = maybe_route else {
    @flow.title
}
```

Use `match` for fallback values.

## `match` as expression

```arcw design
let target = match selected.id {
    @choice.opening.listen when state.affection[@character.alice] >= 3 => @flow.alice_intro
    @choice.opening.listen => @flow.alice_locked
    @choice.opening.silent => @flow.quiet_intro
    _ => @flow.title
}
```

Structured bindings:

```arcw design
match event {
    .ChoiceSelected { id } => handle_choice(id)
    .TruckFinished { result: TruckResult { score, rank, .. } } => handle_rank(rank)
    .View { event: view_event } => handle_view(view_event)
    _ => ()
}
```

Rules:

```text
- match must be exhaustive.
- arms of value-producing match must have a common type.
- statement-style match may have Unit arms.
- guards use `when`.
```

An enclosing expected result type constrains every branch of `if`, `if let`,
and `match`. Without that outer context, independently determined branch types
provide context for branches that need it, including empty collections and
generic calls. Swapping branch order does not change the inferred common type.
Every branch must still type-check; incompatible results are rejected. If no
branch or enclosing context determines the element type of an empty collection,
a type annotation is required.
Joining polymorphic function values preserves the scheme and callable origin
of each branch; a synthesized scheme does not specialize another branch.

## `loop` expression with `break expr`

`loop` can return a value.

```arcw design
let chosen = loop {
    let event = await_input_event()

    match event {
        .ChoiceSelected { id } => break id
        .TextAdvanced => continue
        _ => ()
    }
}
```

Rules:

```text
- `break expr` gives the loop its value.
- all value-carrying break expressions must unify.
- `break` without expression is `Unit`.
- a loop with no reachable break has type Never.
```

A loop may declare a label, as in `'chosen: loop { break 'chosen value }`.
Labeled transfers select that loop even from inside an intervening `while`,
`while let`, or `for` body. Only breaks targeting the selected loop contribute
to its result type. See [control transfer](control-transfer-return-out-yield.md#break-and-continue)
for shadowing and callable boundaries.

Unit loop:

```arcw fragment loop
loop {
    tick()
    if done { break }
}
```

Value loop:

```arcw design
let route = loop {
    let event = wait_event()
    if let .ChoiceSelected { id } = event {
        break route_for_choice(id)
    }
}
```

## `while`

`while` is supported but returns `Unit`.

```arcw design
while state.loading_tasks > 0 {
    poll_tasks()
}
```

Use `loop { break value }` if a loop must produce a value.

`break expr` is not allowed in `while`.

```arcw error control sema.break.value_target
while cond {
    break 1  // error
}
```

Use:

```arcw fragment control
let value = loop {
    if !cond { break 1 }
}
```

## `while let`

```arcw design
while let .Some(event) = queue.pop_front() {
    handle_event(event)
}
```

With guard:

```arcw design
while let .Some(event) = queue.pop_front() when event.is_relevant() {
    handle_event(event)
}
```

The expression is evaluated at the start of each iteration. If the pattern fails, the loop ends. If the guard is false, the loop ends.

## `for` and ranges

Arcweft supports iterator/range loops as statement loops.

```arcw design
for i in 0..10 {
    log.debug("i={i}", i = i)
}

for i in 0..=10 {
    draw_tick(i)
}
```

Range forms:

```text
0..10    half-open range
0..=10   inclusive range
..10     from start, if context supports it
0..      unbounded end, if context supports it
```

`for` returns `Unit`. Use `loop` for value-producing loops.

An optional `key = expression` follows the source and is evaluated after the
item pattern binds, before that item's body. In retained View bodies the key is
required and supplies stable item identity; see
[View iteration](../03-presentation/view-reactive.md). Outside retained View
execution it is evaluated through the ordinary statement execution owner.
The source expression is evaluated once. A `key` identifier in the source or a
nested argument does not introduce this clause; only a top-level `key =` after
the complete source does. A block-valued key must be parenthesized to distinguish
its braces from the loop body.

