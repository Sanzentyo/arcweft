# Character Stage, Sprites, Looks, and Voice-Synchronized Direction

Arcweft treats character presentation as a typed stage graph, not as ad-hoc image commands.

## Character definition

```arcw
pub character alice {
    display = "Alice"
}
```

Sprite, voice, and look resources are selected by the typed stage and audio
authorities; they are not nested fields in the character declaration.

## `.awchar` character packages

Character visuals are carried as a Sans I/O `CharacterPackage`: a validated
`CharacterManifest`, its exact manifest bytes, and package-relative PNG layer
payloads. A package contains `character.awchar.json` and the layer files named by
its declared part variants. Validation rejects duplicate or missing payloads,
unreferenced payload entries, incomplete PNGs, and dimensions that disagree with
the manifest.

The player decodes the validated layers into a `BundleCharacterCatalog` and
prepares the selected look as a `CharacterRenderSpec` and retained `CharacterView`
shared by native and web rendering. The composition remains a typed layer stack;
its stable stage bounds come from the manifest canvas and anchor rather than a
flattened image object. Bundle transport and admission are specified in
[Packaging](../05-build-and-security/packaging.md#character-packages).

The standard Native and Web players resolve a line actor's visual package in
the executable generation that issued its lease. A bundle replacement can
install new presentation while an actor finishes against its original package.
The session save retains the actor, its current look, and any timed transition.
Restore checks their original lease, command, and asset generation before it
installs the saved stage.

## Stage object

When a character is shown, the runtime creates a stage object:

```text
StageObject<CharacterSprite>
  entity: @character.alice
  instance: @stage.alice.main
  layer: @layer.characters
  transform: position / scale / rotation / skew
  look: smile
  pose: standing
  active animations
  voice/lip-sync binding
```


## Character object API

Character aliases are typed objects in Arcweft. They expose presentation, voice, memoized asset, and preload methods.

```arcw
alice()[おはよう。[p]]
alice.stage.show(.smile, at=.center, fade=200ms)
alice.stage.look(.worried, crossfade=120ms)
alice.stage.move(to=left, time=300ms, ease=quad.out)
alice.stage.scale(1.08, time=240ms)
alice.stage.animate(@anim.breath.loop)
alice.voice(@voice.alice.001).play()
alice.sprite(.smile).preload()
alice.prefetch(flow=@flow.alice_intro, lines=6)
```

Character staging uses ordinary calls and object methods. There is no
separate `@show`, `@face`, `@move`, `@scale`, `@rotate`, or `@anim` command
family.

```arcw
show(@character.alice, .smile, at = .center, fade = 200ms)
```

means:

```arcw
alice.stage.show(.smile, at = .center, fade = 200ms)
```

Use `look` for the line and stage option and compose its typed look patches
in authored order.

```arcw
alice(look=.smile & .casual & .motion.nod, voice=auto):
    おはよう。[p]
```

Object methods are effect-checked. `stage` methods affect the character stage object, `sprite` and `voice` methods return handles or `Need<...>` values, and `prefetch` schedules preload tasks.

## Show / hide

```arcw
show(@character.alice, .smile, at = .center, fade = 200ms)
show(@character.alice, .worried, at = (0.35, 0.92), scale = 1.05, z = 10)
hide(@character.alice, fade = 180ms)
```

`show(...)` returns a `Handle<CharacterSurface>`. The visible stage object
and the handle have the same scope lifetime by default. When the handle is
dropped at scope exit, the runtime clears the registered slot unless the handle
was detached or moved to a longer scope.

Object equivalent:

```arcw
alice.stage.show(smile, at=center, fade=200ms)
```

The default target and slot are:

```text
target = @target.scene
slot   = @slot.character.{character}.default
```

Multiple instances of a character require explicit slots:

```arcw
let alice_main = show(@character.alice, .smile, slot = @slot.character.alice.main)
let alice_mirror = show(@character.alice, .worried, slot = @slot.character.alice.mirror)

let main_slot = ref.show(@character.alice, slot = @slot.character.alice.main)
let removed_main = hide(@character.alice, slot = @slot.character.alice.main)
```

`ref.show(...)` returns a `SlotRef<CharacterSurface>` without creating a stage
object or changing slot ownership. `hide(...)` is the clear operation paired
with `show(...)`; it returns `Option<CharacterSurface>` containing the removed
surface when the slot was occupied. This surface is distinct from the
scope-owned `Handle<CharacterSurface>` returned by staging. An older handle
cannot clear a replacement occupant.

## Face and pose change

```arcw
face(@character.alice, .worried, crossfade = 120ms)
pose(@character.alice, .hands_front, time = 160ms)
mouth(@character.alice, .closed)
```

look changes are patch operations on sprite parts. They do not recreate the entire character object.

## Movement and transform

```arcw
move(@character.alice, to = .left, time = 350ms, ease = cubic.out)
move(@character.alice, by = (-0.08, 0.0), time = 200ms)
scale(@character.alice, 1.08, time = 240ms)
rotate(@character.alice, -2deg, time = 180ms)
transform(@character.alice) {
    position = (0.30, 0.92)
    scale = (1.04, 1.04)
    skew = (0deg, 0deg)
    time = 300ms
    ease = quad.out
}
```

Transforms are deterministic animation tracks sampled from logical time.

## Animation commands

```arcw
anim(@character.alice, @anim.breath, mode=loop)
anim(@character.alice, @anim.step_forward, mode=once)
stop_anim(@character.alice, @anim.breath)
```

Animations can target transform, opacity, sprite part selection, shader params, or vector/text effects.

## Voice-synchronized staging

Dialogue line timeline:

```arcw
alice(id=@say.opening.003, look=smile, voice=auto)[
    ほら、ここ。覚えてる？[p]
] with {
    at(0.15s) { alice.stage.look(normal, crossfade=80ms) }
    at(0.45s) { alice.stage.move(by=(0.04, 0.0), time=180ms) }
    at(marker("soft_smile")) { alice.stage.look(smile, crossfade=100ms) }
    at(end-120ms) { alice.stage.animate(@anim.breath.once) }
}
```

The scheduler drives the timeline from the voice cue if present. If the voice is missing, the same timeline may fall back to text reveal timing depending on policy.

## Lip sync

```arcw
alice(id=@say.opening.004, voice=@voice.alice.004, lipsync=auto)[
    夢の中では、君もそこにいた。[p]
]
```

Lip-sync modes:

| Mode | Behavior |
|---|---|
| `none` | no mouth animation |
| `auto` | derive mouth motion from amplitude/phoneme estimator |
| `markers` | use phoneme markers from sidecar data |
| `manual` | timeline controls mouth part |

Manual mouth timeline:

```arcw
alice(id=@say.opening.005, voice=auto, lipsync=manual)[
    あのね。[p]
] with {
    at(phoneme("a")) { alice.stage.mouth(a) }
    at(phoneme("o")) { alice.stage.mouth(o) }
    at(end) { alice.stage.mouth(closed) }
}
```

## Agent and test observation

Each stage object exposes:

```text
- entity id
- instance id
- current look
- current pose
- bbox / polygon / mask
- active animation tracks
- current voice cue
- timeline cursor
```

Agent observation example:

```json
{
  "entity": "character.alice",
  "instance": "stage.alice.main",
  "look": "worried",
  "voice": "voice.ja.alice.003",
  "timeline_time_ms": 450,
  "bbox": [330, 80, 420, 640]
}
```

## Contracts

```arcw
view CharacterStageObject(character: Ref<Character>)
ensures result.has_bbox()
ensures result.agent_observable == true
{
    ...
}
```

Dialogue timelines can also be validated:

```arcw
verify @proof.dialogue_timeline_bounds {
    for_all line in DialogueLine {
        line.timeline.events.all(_.time >= 0ms)
    }
}
```

---

## Dialogue `at(...) { ... }` integration

Character stage cues can be scheduled from dialogue line plan blocks, or from colon sugar with `with { ... }`.

```arcw
alice(voice=auto)[
    今日は少しだけ、|[変な夢](へんなゆめ)を見たんだ。[p]
] {
    at(0.42s) { alice.stage.look(worried, crossfade=120ms) }
    at(end-200ms) { alice.stage.move(to=left, time=260ms, ease=quad.out) }
    at(marker("surprise")) { alice.stage.shake(strength=0.35, time=180ms) }
}
```

These cues are compiled to `StageTimelineEvent` records owned by the dialogue line. They are replayable, cancellable, and visible to Agent Debug Bus.

Cancellation policy can stop or complete pending stage cues:

```arcw
alice(voice=auto)[
    まだ話している途中……[p]
] {
    cancel on input(.SkipLine) {
        'line.voice |> drop(stop_now)
        cues.stop(policy = .CompleteCurrent)
        text.flush(mode = .Instant)
        continue
    }
}
```

Cue cancellation policies:

| Policy | Meaning |
|---|---|
| `.CancelPending` | cancel all cues not yet started |
| `.CompleteCurrent` | finish currently active transition, cancel future cues |
| `.SnapToFinal` | apply final transform/look immediately |
| `keep_running` | do not cancel stage cues |


---

## Object-style character API

Character aliases act like object handles in flow code. This is syntax over typed stage commands, not mutable global object state.

```arcw
alice.show(look=smile, at=center, fade=200ms)
alice.look(worried, crossfade=120ms)
alice.pose(hands_front, time=160ms)
alice.mouth(closed)
alice.move(to=left, time=350ms, ease=cubic.out)
alice.scale(1.08, time=240ms)
alice.rotate(-2deg, time=180ms)
alice.animate(@anim.breath, mode=loop)
alice.hide(fade=180ms)
```

When a stage instance must be specified explicitly:

```arcw
alice.stage(@stage.alice.main).move(to=left, time=300ms)
@<character.alice>.stage(@stage.alice.sub).look(smile)
```

Ordinary calls are sugar over this API:

```arcw
show(@character.alice, .smile, at = .center, fade = 200ms)
face(@character.alice, .worried, crossfade = 120ms)
move(@character.alice, to = .left, time = 350ms, ease = cubic.out)
```

The object-style API is allowed because it preserves Arcweft's deterministic state model:

```text
alice.look(worried)
  -> StageCommand::Setlook(character.alice, worried)
  -> applied at frame boundary
  -> observable in replay and Agent Debug Bus
```

---

## Character preload policy

Preload policy is selected by the stage and profile authorities; character
identity declarations do not carry policy fields.

```arcw
pub character alice {
    display = "Alice"
}
```

Explicit character preload:

```arcw
preload character alice {
    looks [normal, smile, worried]
    voices for flow @flow.alice_intro locale current
    sprites scale_buckets [1.0, 1.25]
}
```

Read-ahead for a likely next flow:

```arcw
anticipate @flow.alice_intro {
    alice.preload(looks=[smile, worried], voices=auto, sprites=true)
    asset.preload(@asset:.bg.room_evening)
    shader.preload(@shader.transition.dissolve)
}
```

`anticipate` starts tasks early and may use the scheduler's lower priority queues. It never changes story state. If the anticipated branch is not taken, pending preload tasks may be cancelled according to policy.

---

## Character memoization

Expensive character presentation work is memoized by stable keys owned by the
stage/runtime authority.

Runtime memo entries are typed:

```text
Memo<SpriteComposite>
Memo<LipSyncPlan>
Memo<lookPatch>
```

They are invalidated by:

```text
- asset hash change
- locale change for voice/lip-sync dependent entries
- theme or color policy change
- renderer scale bucket change
- hot reload of sprite definitions
```

Agent observation exposes memo status for stage objects:

```json
{
  "entity": "character.alice",
  "memo": {
    "compose_sprite": "hit",
    "lipsync_plan": "pending"
  }
}
```

---

## Character methods inside dialogue lines

Dialogue line plan and `at(...) { ... }` blocks can call character stage methods.

```arcw
alice(voice=auto)[
    ほら、ここ。覚えてる？[p]
] {
    at(0.15s) { alice.stage.look(normal, crossfade=80ms) }
    at(0.45s) { alice.stage.move(by=(0.04, 0.0), time=180ms) }
    at(marker("soft_smile")) { alice.stage.look(smile, crossfade=100ms) }
    at(end-120ms) { alice.stage.animate(@anim.breath.once) }
}
```

These calls create timeline cues attached to the line. They are cancelled or completed according to the line's cancellation policy.

---

## Sprite and voice resource handles

Character presentation resources are reused internally by character, pose,
look, locale, scale policy, and render target. The resource subsystem owns the
typed key, handle lifetime, and invalidation policy; source code uses the normal
object API:

```arcw
let smile = try await alice.sprite(smile) with {
    pending p => scene.show(@scene.loading_sprite); progress.set(p.ratio)
}

alice.stage.show(smile, at=center)
```

`alice.stage.show(smile, ...)` may request the same retained sprite handle
internally. If the handle is not ready and the line/flow is visible to the
player, unary `Need<T>` pending rules apply; fallible completion uses a Result payload.

---

## Explicit next-flow preloading

A flow can declare what to preload for likely next flows.

```arcw
preload next @flow.alice_intro {
    alice.prefetch(flow=@flow.alice_intro, lines=6)
    alice.sprite(smile).preload()
    alice.voice_for(@say.alice_intro.001).preload()
    asset.image(@asset:.bg.room_evening)
}
```

Preload is a hint. If the player reaches a line before preload completes, the normal `Need` pending/cancel behavior is used.

---

## Stage-owned behavior

Read-state presentation, lip sync, look selection, prefetch, and debug overlays
belong to the character/stage and View subsystems. Author-facing interaction is
configured on the character or local View node; read-only Agent/debug details
come from the stage trace. These behaviors may share internal deterministic
dispatch points, but they are not declared as global source callbacks.

