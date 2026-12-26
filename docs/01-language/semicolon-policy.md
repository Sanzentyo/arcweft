# Semicolon Policy

A newline usually ends a statement. Write `;` to put two statements on
one line or to discard the last value of a block. Dialogue reads naturally
with one line per speaker turn.

```arcw module
pub character alice { display = "Alice" }

flow opening() {
    alice[おはよう。]
    alice[今日はいい天気だね。] {
        log.info("greeting complete")
    }
}
```

The example has three Flow items. Two are dialogue lines. The braces after
the second line introduce a separate lexical scope. To attach work to the
second line, use a [line plan](grammar.md#dialogue-and-line-plans) with `with`.
A plan belongs to the dialogue immediately before it.

## Why keep `;`?

A block can produce a value. A trailing semicolon makes the block discard it.

```arcw module
fn answer() -> i32 {
    42
}

fn log_answer() -> Unit {
    answer();
}
```

Without `;`, the final expression `answer()` would try to return `i32`.

## Final rule

A newline at the outer level separates complete statements. A leading
`.` or `|>` continues the preceding expression. A grammar production can
also consume more than one line, as in an indented dialogue plan.
An explicit `;` closes the statement even when another follows on the same
line. Delimiters inside a nested expression belong to that expression.

## Statement-oriented vs value-producing blocks

In a value-producing block the final expression supplies the result.

```arcw fragment flow
let x = {
    let a = 1
    a + 1
}
```

Flow bodies, line plans, and `while` and `for` bodies use statements.
Use the [control transfer](control-transfer-return-out-yield.md) for the
enclosing construct to pass a value out explicitly.

```arcw design
return expr
out expr
break expr
```

## Same-line statements

A single line can hold two declarations.

```arcw fragment flow
let a = 1; let b = 2
```

A formatter can split them across lines without changing the bindings.

```arcw fragment flow
let a = 1
let b = 2
```

## Value discard

Both spellings below discard the result.

```arcw design
expr;
let _ = expr
```

Use `let _ = expr` to draw attention to a discarded handle.

```arcw design
let _ = se.play(@se.page_start)
```

If the discarded value implements `CancelOnDrop`, discarding triggers drop/cancel behavior.

A trailing semicolon is enough when a function should return `Unit`.

```arcw module
fn debug_log() -> Unit {
    log.info("ready");
}
```

## Recommendation

Prefer one statement per line in scenarios. In expression blocks, keep a
semicolon when removing it would change the returned value. Use an explicit
wildcard binding when the lifetime of a discarded handle matters.
