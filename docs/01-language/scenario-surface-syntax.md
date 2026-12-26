# Flow-Integrated Scenario Syntax / Dialogue Sugar

> **Canonical surface:** Dialogue uses the direct
> [CharacterDialogue authoring](character-dialogue.md) model. Canonical output
> uses `character(options)[content]`, and colon sugar lowers directly to that
> content application without a removed method suffix.

Arcweft does not define a separate `script` item. Ordinary visual-novel writing is part of the `flow` grammar itself.

A `flow` body may mix:

- ordinary effectful function calls such as `bg(...)` and `show(...)`;
  - compact dialogue statements such as `alice:`, choices, and content actions;
  - canonical character content calls such as `alice()[ ... ]` and stage calls such as `alice.move(...)`;
- typed Arcweft statements such as `let`, `match`, `await ... with`, `Result`, contracts, and function calls.

The concise dialogue surface is parsed as normal `FlowItem` syntax. There is no `script` language and no script-lowering phase.

Related:

- [Dialogue Character Configuration, Views, Interpolation, and Preload](dialogue-character-methods-and-views.md)
- [Dialogue Content Actions, Ruby, Interpolation, and Line Marks](dialogue-content-actions-ruby-and-interpolation.md)
- [Dialogue Calls, Line Plans, Cancellation, and Scoped Content Blocks](dialogue-calls-scopes-cancellation.md)
- [Dialogue Content Calls, `with` Blocks, Line Output Values, and Scoped Handles](dialogue-line-handles-and-returns.md)
- [Localization for Dialogue](localization-dialogue.md)
- [Character Stage / Sprite / Voice Timeline](../03-presentation/character-stage.md)
- [ID と参照](ids-and-references.md)
- [Hooks and Memoization](hooks-and-memoization.md)

---

## Design goals

Arcweft should be close in writing cost to compact visual-novel formats while keeping type checking, stable IDs, voice synchronization, localization, contracts, hooks, and Agent observability.

```text
Simple conversation stays simple.
Complex staging expands only where needed.
There is one `flow` entry-point model.
```

---

## Canonical dialogue content call

The canonical dialogue form is a direct character call with a content block:

```arcw fragment dialogue
alice()[
    おはよう。[p]
]
```

With common options:

```arcw design
alice(
    id = @say.opening.greeting,
    voice = auto,
    look = .smile,
    view = @view.SideDialogue,
)[
    おはよう。[p]
]
```

`alice` is a character alias in scope. If a character is referenced directly by
entity ID, use a delimited reference or parentheses before applying options:

```arcw fragment dialogue
@<character.alice>(voice=auto)[
    おはよう。[p]
]

(@character.alice)(voice=auto)[
    おはよう。[p]
]
```

---

## `:` speaker syntax is sugar

The compact form:

```arcw fragment dialogue
alice: おはよう。[p]
```

is sugar for:

```arcw fragment dialogue
alice()[
    おはよう。[p]
]
```

Options are written in parentheses as ordinary character-call options:

```arcw design
alice(id=@say.opening.greeting, look=.smile, voice=auto):
    おはよう。[p]
```

is sugar for:

```arcw design
alice(
    id = @say.opening.greeting,
    look = .smile,
    voice = auto,
)[
    おはよう。[p]
]
```

`@` is the entity-reference marker. `#` is reserved for Rust-like attributes
such as `#[derive(...)]`.

The `id` option accepts relative line IDs. In the following example the
enclosing Flow is `@flow.opening`. The Flow and named scopes determine the
line ID. The speaker determines the automatic recording for that location,
and the locale selects the audio file.

```arcw fragment dialogue
scope rain {
    alice(id=@.comment, voice=auto):
        雨、強くなってきたね。[p]
}
```

```text
alice(id=@.comment)
  -> @say.flow.opening.rain.comment
  -> @text.flow.opening.rain.comment
  -> @voice.alice.opening.rain.comment
```

The long direct-call form is preferred when the line has a custom dialogue View,
timed cues, cancellation, local variables, or custom hooks.

---

## Minimal dialogue flow

This complete module shows two lines, a choice, and both destinations.
Each relative line ID follows its enclosing Flow and named scope.

```arcw module
pub character alice { display = "アリス" }
pub character @character.narration 地の文 { display = "地の文" }
entry cli @entry.main { goto @flow.opening }

flow opening() {
    scope rain {
        地の文(id=@.sound):
            扉の向こうから、雨の音がした。[p]

        alice(id=@.comment, voice=auto):
            雨、強くなってきたね。[p]
    }

    scope dream {
        choice @.first {
            @.listen "聞いてみる" -> @flow.alice_intro
            @.silent "黙っている" -> @flow.quiet_intro
        }
    }
}

flow alice_intro() {
    alice(id=@.story): 昨日もこんな雨だったよ。[p]
}

flow quiet_intro() {
    地の文(id=@.silence): しばらく二人で雨の音を聞いた。[p]
}
```

The `rain` and `dream` scopes also delimit local variables. A speaker can
change between revisions without changing the IDs that translation and
read history use. A different speaker can require another voice recording.

Named scopes make compact source IDs practical while keeping registry IDs
stable and fully qualified.

```arcw design
scope dream {
    let can_enter = {
        let affection_ok = state.affection[@character.alice] >= 3
        affection_ok
    }

    choice @.first {
        @.listen "聞いてみる" if can_enter -> @flow.alice_intro
        @.silent "黙っている" -> @flow.quiet_intro
    }
}
```

For the example above, the relative IDs expand to the following paths.

```text
@say.flow.opening.rain.sound
@text.flow.opening.rain.sound
@say.flow.opening.rain.comment
@text.flow.opening.rain.comment
@choice.opening.dream.first
@choice.opening.dream.first.listen
@text.choice.opening.dream.first.listen
```

If a relative line or choice ID appears outside a named scope, the scope segment
is omitted:

```text
alice(id=@.greeting) -> @say.flow.opening.greeting
choice @.first       -> @choice.opening.first
```


---

## Choice option state and value form

A finite menu can contain compact arms, static `option` blocks with a
string label and a `select { goto ... }` action, and nested conditional
groups. The option IDs must be unique after relative IDs are expanded,
including IDs in different branches. Display labels may repeat.

```arcw module
entry cli @entry.main { goto @flow.opening }

flow opening() -> String {
    let arrived = true
    let opened = false
    choice @.letter {
        if arrived {
            option @.read {
                label = "手紙を読む"
                visible = arrived
                enabled = true
                select { goto @flow.read }
            }
        }
        @.reply "返事を書く" if opened -> @flow.reply
        else -> @flow.no_letter
    }
}

flow read() -> String { return "読んだ" }
flow reply() -> String { return "書いた" }
flow no_letter() -> String { return "まだ届いていない" }
```

Here the player can read the letter and can see the disabled reply.
Set `arrived` to false to take the fallback immediately. The fallback
also covers an empty result from a visibility filter. With no fallback,
a known empty set produces `sema.choice.empty`. A runtime-only empty
set fails before suspension. A saved menu retains its evaluated conditions
and [presentation identity](../02-runtime/product-awbc-runtime-step-parity.md#choice).

The compact arm form `->` advances the Flow with `goto`. The value form
`=>` supplies the value of the choice expression.

```arcw fragment routes
let next_flow = choice @choice.opening.first {
    @choice.opening.listen "聞いてみる" => @flow.alice_intro
    @choice.opening.silent "黙っている" => @flow.quiet_intro
}

goto next_flow
```

The extended option design also includes disabled reasons, badges, hotkeys, custom views and multi-statement actions. The following design examples go beyond the finite menu above.

```arcw design
let can_enter_alice = state.affection[@character.alice] >= 3

choice @choice.opening.first {
    option @choice.opening.listen {
        label = "聞いてみる"
        enabled = can_enter_alice
        visible = true
        order = 10

        view {
            disabled_reason = if can_enter_alice { None } else { Some("アリスの好感度が足りません") }
            badge = if can_enter_alice { None } else { Some("LOCKED") }
            style = if can_enter_alice { @style.choice.normal } else { @style.choice.locked }
        }

        select {
            event.emit(GameEvent.ChoiceSelected, id = @choice.opening.listen)
            goto @flow.alice_intro
        }
    }

    @choice.opening.silent "黙っている" -> @flow.quiet_intro
}
```

Inline arm `if` is enabled-state sugar. A block `if` controls whether an option exists at all.

```arcw design
choice @choice.opening.first {
    if state.flags.contains(.alice_route_discovered) {
        @choice.opening.listen "聞いてみる" -> @flow.alice_intro
    }

    @choice.opening.silent "黙っている" -> @flow.quiet_intro
}
```

Dynamic options use ordinary `for` over lists, sequences, or sorted map entries.

```arcw design
choice @choice.opening.routes {
    for route in opening_routes(state) {
        option route.choice_id {
            label = route.label
            enabled = route.enabled

            view {
                disabled_reason = route.disabled_reason
                badge = route.badge
            }

            select {
                goto route.target
            }
        }
    }
}
```

`choice ... with { ... }` attaches a choice lifecycle plan. `with:` is indentation sugar, as with dialogue line plans.

```arcw design
choice @choice.opening.first {
    @choice.opening.listen "聞いてみる" -> @flow.alice_intro
    @choice.opening.silent "黙っている" -> @flow.quiet_intro
}
with {
    window = @choice_window.main
    layout = vertical
    default_focus = @choice.opening.listen

    timeout 10s {
        select @choice.opening.silent
    }

    cancel on input(.BackToTitle) {
        return Ok(FlowExit.Goto(@flow.title))
    }

    on select selected {
        log.info("selected choice {id:?}", id = selected.id)
    }
}
```

Choice execution is defined in terms of a candidate-option plan, not as a
one-shot list of strings:

1. Enter the choice body's lexical scope.
2. Evaluate local `let`, block `if`, `match`, and `for` items to build option candidates.
3. Evaluate each candidate's `visible`, `enabled`, `order`, `hotkey`, and `view { ... }` state.
4. Send visible options to the choice view, accessibility layer, tests, and Agent observation.
5. Suspend the flow while waiting for player, Agent, test, timeout, or cancel input.
6. Re-evaluate dependent option state when tracked state/signals change.
7. Run choice-level `on select selected` handlers.
8. Run the selected option's `select { ... }` block.
9. Continue according to `goto`, `return`, `out`, or normal completion.

Dynamic labels are not automatically localization extraction targets. If a
dynamic option should be localizable, its `label` expression should evaluate to
localized text, a text key, or rich text carrying localization identity. A plain
runtime `String` is displayable, but tools should warn when it is used where a
localizable choice label is expected.

```arcw design
choice @choice.opening.routes {
    option route in opening_routes(state) {
        id = route.choice_id
        label(id=@text.choice.opening.route) = route.label
        value = route.target
        enabled = route.enabled

        view {
            disabled_reason = route.disabled_reason
            badge = route.badge
        }

        select {
            out route.target
        }
    }
}
```

Relative choice IDs are resolved from the current flow and named scope path.
Relative option IDs are resolved under the current choice ID.

```arcw fragment routes
scope dream {
    choice @.first {
        @.listen "聞いてみる" -> @flow.alice_intro
        @.silent "黙っている" -> @flow.quiet_intro
    }
}
```

```text
choice @.first -> @choice.opening.dream.first
@.listen       -> @choice.opening.dream.first.listen
@.silent       -> @choice.opening.dream.first.silent
```

---

## Dialogue call sugar

The canonical detailed dialogue shape is an explicit character content call:

```arcw fragment dialogue
alice()[
    おはよう。[p]
]
```

The call accepts a content body directly. A line plan can be attached with
canonical `with { ... }` or indentation sugar `with:`.

```arcw design
alice()[
    おはよう。[p]
]
with:
    at(0.42s):
        alice.stage.look(smile)
```

The same line-plan attachment works with colon syntax:

```arcw design
alice:
    おはよう。[p]
with:
    at(0.42s):
        alice.stage.look(smile)
```

Here `alice:` lowers to the same dialogue call as `alice()[...]`, and `with:` lowers to `with { ... }`.

Colon lowering keeps configured dialogue values callable:

```text
alice: text
  -> alice()[text]

alice(voice=auto): text
  -> alice(voice=auto)[text]

alice2(voice=auto): text
  -> alice2(voice=auto)[text]
```

Use the canonical direct-call form when the line exports handles or values:

```arcw design
let (actor, voice) = alice(voice=auto)[
    聞いて。[p]
]
with:
    let actor = alice.stage.acquire(scope=line)
    let voice = line.voice_handle()
    out (actor, voice)
```

---

## Scenario declarations

Scenario code is declared with ordinary `flow` items.

```arcw design
pub flow opening(state: GameState) -> Result<FlowExit, FlowError> {
    alice: おはよう。[p]
}
```

Reusable scenario snippets are ordinary `flow` declarations:

```arcw design
pub flow alice_enters {
    show(@character.alice, .normal, at = .right, fade = 220ms)
    move(@character.alice, to = .center, time = 300ms, ease = cubic.out)
}

pub flow opening(state: GameState) -> Result<FlowExit, FlowError> {
    include @flow.alice_enters
    alice: おはよう。[p]
}
```

`include` targets a flow reference, so reusable scenario snippets remain
ordinary `flow` declarations.

---

## Character line forms

```arcw design
alice: おはよう。

alice(look=.smile): おはよう。

alice(voice=@voice.alice.001): おはよう。

alice(look=.smile, voice=auto): おはよう。

alice(id=@say.opening.001, look=.smile, voice=@voice.alice.001):
    おはよう。
```

Meaning:

| Form | Meaning |
|---|---|
| `alice:` | speaker is `@character.alice`; line ID, text key, voice, and dialogue View are inferred |
| `look=.smile` | expression cue before text display |
| `voice=@voice...` | explicit voice binding |
| `voice=auto` | resolve the line location and speaker to a recording, then select the localized audio |
| `id=@say...` | explicit line entity ID |

The implicit target is the standard authored dialogue View unless the character,
line, or project defaults override it.

Configured dialogue values are allowed in the same position:

```arcw design
let alice2 = alice(look=.smile, voice=auto, view=@view.SideDialogue)

alice2: おはよう。[p]

alice2(id=@say.opening.side_001):
    こっちのウィンドウで話すね。[p]
```

Here `alice2` is a lexical configured dialogue value. It is not a new character
and it does not mutate `@character.alice`.

---

## Dialogue-text mode

Point actions and typed content calls are special only in dialogue text mode.

The [speaker declarations](../examples/contexts/narration.arcw) for this
fragment bind `alice`, `地の文` and `narrator`. The lines show the inline,
indented and bracketed forms that enter dialogue text mode.

```arcw fragment narration
alice: inline dialogue text here

alice:
    indented dialogue text here

地の文: narration text here

narrator:
    narration text here

alice()[
    dialogue text here
]
```

Inside dialogue text mode, Arcweft recognizes:

```text
[p]      page wait
[l]      line wait
[r]      hard line break
#ruby("reading")[base]   typed ruby content call
#[...]   embedded Arcweft expression/content, requiring DisplayText or fmt(...)
[call]   dialogue-safe function call
[mark @.name]
         line-local marker consumed by `with: on mark(@.name):`
```

Outside dialogue text mode, `[...]` is not treated as a dialogue action or
content call. It remains normal Arcweft syntax such as indexing, lists,
attributes, or parser-specific syntax.

---

## Built-in narrator character

Arcweft prelude defines a built-in narrator-like character:

```arcw module
pub character narrator {
    display = "Narrator"
}
```

Default aliases:

```text
narrator
地の文
地
```

All of these are equivalent by default:

```arcw design
narrator: 扉の向こうから、雨の音がした。[p]
地の文: 扉の向こうから、雨の音がした。[p]
地: 扉の向こうから、雨の音がした。[p]
```

The theme decides whether narration uses no nameplate, a separate narration box, or a special typographic style.

Project configuration can disable Japanese aliases or rename them:

```toml
[dialogue.narrator]
entity = "character.narrator"
aliases = ["narrator", "地の文", "地"]
nameplate = "hidden"
view = "view.NarrationDialogue"
```

---

## Staging calls in flow bodies

Scenario staging is expressed as ordinary effectful calls inside `flow` bodies.
Presentation targets are passed as entity-reference arguments.

```arcw design
bg(@asset:.bg.school_evening, fade = 600ms)
show(@character.alice, .normal, at = .center, layer = @layer.characters, fade = 200ms)
face(@character.alice, .smile, crossfade = 120ms)
move(@character.alice, to = .left, time = 350ms, ease = cubic.out)
anim(@character.alice, @anim.breath, mode = .loop)
hide(@character.alice, fade = 180ms)
```

`bg(...)` and `show(...)` return scope-bound handles. The lifetime of the
visible presentation value is the lifetime of the returned handle unless the
handle is explicitly detached, moved into another scope, or cleared through the
matching clear API.

```arcw design
scope opening_view {
    let room = bg(@asset:.bg.school_evening, fade = 600ms)
    let alice_on_stage = show(@character.alice, .normal, at = .center)

    alice: おはよう。[p]
}
// room and alice_on_stage leave scope here; their registered values are cleared.
```

Background and character staging use typed target/slot pairs. `bg(...)` returns
`Handle<BackgroundSurface>` and `show(...)` returns `Handle<CharacterSurface>`.
Staging replaces that slot's occupant and returns the new scope-owned handle.
A handle for a previous occupant cannot clear its replacement.

`ref.bg(...)` and `ref.show(...)` return typed `SlotRef<T>` addresses without
changing slot ownership. `clear.bg(...)` and `hide(...)` return the removed
surface as `Option<T>`; the removed surface and its scope-owned handle are
distinct values.

A `SlotRef<T>` owns only its inert address. It is unrestricted even when `T` is
generic or its surface is owned by an affine handle: copying the reference
neither copies that surface nor transfers its lease. Its exact resource family
and address are checked by the runtime type owner when values are admitted.

Target identities such as `@target.scene` are ordinary `Ref<Target>` values.
Slot identities such as `@slot.background.main` are ordinary `Ref<Slot>` values;
the slot's resource family remains part of its validated address. Both can pass
through locals and generic functions and appear in entity-reference patterns.
These identities require no declaration lookup and issue no occupant, handle,
or lexical resource lease. A slot-reference constructor checks the selected
argument roles and the slot's resource family against its exact result owner.

```arcw fragment flow
let room = bg(@asset:.bg.room, target = @target.scene, slot = @slot.background.main)
let background_slot = ref.bg(target = @target.scene, slot = @slot.background.main)
let removed_background = clear.bg(target = @target.scene, slot = @slot.background.main)
```

Defaults:

```text
bg(asset)
  target = @target.scene
  slot   = @slot.background.default

show(character, expression)
  target = @target.scene
  slot   = @slot.character.{character}.default
```

If more than one background or one instance of the same character must coexist,
the author must specify a different `target` or `slot`:

```arcw design
let far = bg(@asset:.bg.city_far, slot = @slot.background.far)
let near = bg(@asset:.bg.city_near, slot = @slot.background.near)

let alice_main = show(@character.alice, .smile, slot = @slot.character.alice.main)
let alice_reflection = show(@character.alice, .sad, slot = @slot.character.alice.reflection)
```

The `ref` forms are read-only. They do not create a new visible object and they
do not extend the current handle lifetime.
They accept only `target` and `slot`, plus the required character argument of
`ref.show`. They do not accept `scope` or occupant configuration such as `fade`
or `look`: an address does not select the lifetime owner of an occupant.

The syntax checker treats these as presentation-aware calls, not legacy
scenario commands. It validates target and slot families and warns when multiple
live handles use the same default slot in one lexical scope; use explicit slots
for simultaneous values.

---

## Complex direct-call line

```arcw design
alice(id=@say.opening.dream_hint, voice=auto, look=.smile)[
    今日は少しだけ、#[fmt("変な夢", color=rgb("#a8b5ff"), on_error=InlineFailure.fallback("変な夢"))]を見たんだ。[p]
]
with {
    reveal = voice
    cancel on input(.SkipLine) { continue }
    cancel on input(.BackToTitle) { goto @flow.title }

    at(0.42s) { alice.stage.look(worried, crossfade=120ms) }
    at(end-250ms) { alice.stage.animate(@anim.breath.once) }
}
```

Colon sugar can attach the same line plan with `with { ... }`:

```arcw design
alice(id=@say.opening.dream_hint, voice=auto, look=.smile):
    今日は少しだけ、#[fmt("変な夢", color=rgb("#a8b5ff"), on_error=InlineFailure.fallback("変な夢"))]を見たんだ。[p]
with {
    at(0.42s) { alice.stage.look(worried, crossfade=120ms) }
}
```

The line plan and `at(...) { ... }` blocks create scoped variables. See [Dialogue Calls, Line Plans, Cancellation, and Scoped Content Blocks](dialogue-calls-scopes-cancellation.md).

