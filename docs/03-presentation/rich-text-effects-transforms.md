# Rich Text Effects and Transforms

This document defines the presentation-side execution contract for rich-text
transforms, effects, and shader references. It complements the dialogue
authoring syntax in
[Dialogue Content Actions, Ruby, Interpolation, and Line Marks](../01-language/dialogue-content-actions-ruby-and-interpolation.md)
and the object/proxy model in
[Text Presentation Objects](text-presentation-objects.md).

The renderer-agnostic data model is `RichTextPresentation`. Renderer adapters
resolve effect ids, shader ids, stateful classes, and host callbacks through
registries.

---

## Authoring and canonical form

Body-bearing presentation uses typed content calls. Dot selectors are operands,
not inferred span names; vectors use `vec2(...)`, enums and phases use dot
prefixes, and public IDs use `@`-form:

```arcw
alice: #fx(shake(amplitude=2px, direction=vec2(0.0, 1.0), phase=.glyph_transform))[揺れる文字][p]
alice: #transform(.offset, x=4px, y=-2px)[少しずらす][p]
alice: #layout(.vertical_rl, jlreq=.strict)[縦書き][p]
alice: #color(rgb("#a8b5ff"))[夜]、#size(36pt)[大きな語][p]
```

Zero-width markers use `[mark @.name]`. Host and timeline actions remain point
actions in brackets and are never represented as visual effect spans.

Reusable presentation is authored as a typed `#[fx] fn ... -> Fx`. The same Fx
value applies to a View with `.fx(value)` or to rich text with a typed
`#fx(call)[content]` call:

```arcw
#[fx]
pub fn notice(
    accent: Color = rgb("#ff4050"),
    amplitude: Length = 2px,
) -> Fx {
    Fx.stack([
        Fx.text(weight = 700, color = accent),
        wave(amplitude = amplitude),
    ])
}

Text("WARNING").fx(notice(accent = state.warning_color))
 alice: #fx(notice(accent=rgb("#ff6b8a")))[WARNING][p]
```

The outer `#fx` is the one Content adapter; `wave(...)`, `shader(...)`, and a
project `#[fx]` function call are ordinary typed Fx producers. There is no
`#wave(...)` shorthand and no `#effect(...)` alias. Keeping producer selection
inside the normal call expression gives builtin and project Fx the same
overload, default, ABI, tooling, and View semantics.

This is the only reusable presentation declaration. There is no separate
`decoration`, presentation-effect implementation, or View-modifier language.
Static style and time-varying effects are ordered nodes in the same graph.

### Fx graph boundary

`Fx` is an immutable presentation-treatment graph. Its typed nodes include
style/text style, transform, color, mask, filter, shader, transition,
conditional selection, and ordered stack composition. These nodes reference
the existing typed style, transform, filter, and shader contracts rather than
reimplementing their semantics.

`#[fx]` is an argument-free marker on an ordinary function. It registers the
function as an Fx entry and implies pure, deterministic graph construction;
authors do not also write `#[pure]`. The body may call ordinary pure helpers
and other Fx functions, but may not mutate state, send signals, perform I/O or
capability calls, await tasks, use nondeterministic random or wall-clock time,
construct View children, or emit actions/events.

Parameters are typed and Fx entry calls are named-only. Defaults live in the
function signature, are const-evaluable, and cannot refer to other parameters
or runtime state. Rest parameters are not supported. View applications may
bind reactive values while preserving a compile-time graph shape; rich-text
content applications accept only closed values so localization, replay, and line
caching remain deterministic.

An Fx definition is identified by a typed `FxId` derived from its package and
original qualified function name. Re-exports are aliases for resolution, not
new identities. Bundles additionally retain an ABI hash for parameter/default
and renderer-interface compatibility and a semantic hash for the body and
resource bindings. Each View application or rich-text content application derives a separate
deterministic `FxInstanceId` from its retained location, authored ordinal, and
optional local key; state and default seeds therefore do not collide between
uses of the same definition. For a glyph-targeted application, `ctx.ordinal`
is the logical glyph index relative to the first glyph reached by that
application. It starts at zero independently for each application and is never
a UTF-8 byte offset or the containing document's global glyph index.

Rust or WASM Fx entries are exported through generated adapter metadata and
mounted by the schema-1 manifest. Arcweft source does not repeat their
signatures; the verified metadata record is the typed callable authority for
sema, LSP, bundling, and runtime planning.

Presentation extensions use the ordinary typed `#[fx] fn ... -> Fx` boundary.

---

## Effective presentation

Each rich-text run and ruby annotation receives an effective
`RichTextPresentation` after defaults, authored View style, character style, line
options, and inline spans are merged.

Scalar fields such as `italic`, `oblique`, `opacity`, `layer`, and `z_index` use nearest
explicit value wins. Structured layout fields deep-merge by field. Transform is
one effective transform per run; the nearest transform span replaces earlier
transform fields for that run. Effects and shader refs append in source order.
`opacity` / `alpha`, `layer` / `object_layer`, and `z_index` / `z` are authored
as typed style calls, for example
`#style(.opacity, opacity=0.8)[...]`, `#style(.layer, layer=@.hud)[...]`, and
`#style(.z_index, z_index=3)[...]`. The former metadata selector is not part of
the canonical body-bearing surface. Native/Agent observation
exposes presentation `layer` as `rich_text_ref.object_layer`, metadata as
`rich_text_ref.presentation.params`, and `z_index` as
`rich_text_ref.object_depth = z_index * 1000` for ordinary run/glyph/line/page
text objects, while object proxy `layer` / `depth` / `params` continues to
override the local proxy object when present.

Ruby base text and ruby annotation text may have different effective
presentations. Ruby layout fields first come from the run/default cascade, then
from ruby-specific overrides such as `ruby_size`, `ruby_gap`,
`ruby_overhang`, and `ruby_collision_gap`.

---

## Transform semantics

`RichTextTransform` contains:

| Field | Meaning |
|---|---|
| `translate` | post-layout offset in logical pixels |
| `rotate` | post-layout rotation angle |
| `scale` | post-layout scale |
| `skew` | post-layout skew |
| `origin` | pivot selection: baseline start, baseline center, center, or glyph center |
| `target` | node, content, background, line, glyph, or viewport |

Transforms are visual operations unless their effect phase is explicitly
`before_layout` or `layout_transform`. Visual transforms must not alter source
ranges, dialogue control flow, or typewriter page boundaries.

Renderer conformance is explicit:

- all adapters must preserve and expose every transform descriptor
- adapters that claim transform visual conformance must render translate,
  rotate, scale, skew, origin, and target semantics for the advertised target
  set
- adapters with partial support must still preserve unsupported fields and
  report that limitation through observation diagnostics

Unsupported transform fields must be visible in Agent observation metadata and
should produce diagnostics when a capture claims exact visual conformance.
The native rich-text placement renderer claims visual conformance for
post-layout translate, rotate, scale, skew, origin, and target semantics on body
glyphs and ruby annotation glyphs.

---

## Typed Fx application

RichText retains a typed `FxApplication`: definition ID, stable instance ID,
validated parameter slots, target, phase, and source range. The referenced
`FxDefinition` owns the complete typed graph, sampler programs, renderer
interfaces, ABI hash, and semantic hash. Runtime does not interpret a second
renderer-local effect descriptor or retain raw parameter tokens.

Targets are `node`, `content`, `background`, `line`, `glyph`, and `viewport`.
The default target is `content`. Per-instance state and deterministic sampling
belong to `FxInstanceId`; no authored state-scope field selects an unrelated
renderer cache.

Dialogue Fx samples `ctx.time` from the retained display stage's logical elapsed
duration. The shared frame planner converts that duration to seconds once, so
Native and Web sample the same value regardless of the session's activation time.

Phases run in this order:

1. `before_layout`
2. `layout_transform`
3. normal shaping, line breaking, ruby planning, and glyph placement
4. `glyph_transform`
5. `glyph_color`
6. `glyph_mask`
7. `offscreen_pass`
8. `post_process`

Default phases are:

| Effect | Default phase |
|---|---|
| `typewriter(...)` | `glyph_mask` |
| `shader(...)` | `offscreen_pass` |
| other effects | `glyph_transform` |

Post-layout effects keep logical hit regions stable. If an effect needs layout
to change, it must use `before_layout` or `layout_transform` and accept that
line breaking, ruby placement, and capture hashes may change.

---

## Built-in effects

`wave(...)` displaces glyphs or runs along a deterministic periodic axis. Common
parameters are `amplitude`, `direction`, `period`, `speed`, and `phase`.
`direction=vec2(0.0, 1.0)` is the typed vector form.

`shake(...)` and `jitter(...)` apply deterministic pseudo-random offsets. Common
parameters are `amplitude`, `direction`, `seed`, and `speed`. The same source,
frame, capture time, and seed must produce the same capture.

`spin(...)` applies deterministic time-varying rotation. Common parameters are
`rotation_amplitude`, `speed`, `phase`, and `target`.

`pulse(...)` applies deterministic time-varying scale. Common parameters are
`scale_amplitude`, `speed`, `phase`, and `target`.

`sparkle(...)` applies deterministic shimmer as a glyph transform, glyph color, or
post-process. It is an Arcweft-owned builtin even when authored without
attributes; `amplitude`, `amount`, `speed`, `seed`, `phase`, and `target` customize
its typed program.

`motion(...)` applies one closed deterministic builtin motion function to
translation, rotation, and scale together. Its typed parameters include
`motion_function`, `amplitude`, `rotation_amplitude`, `scale_amplitude`, `speed`,
`phase`, and `seed`. `motion_function` admits the `MotionFunction` values
`.breath_orbit` and `.elastic_bloom`. Semantic analysis rejects values outside
that domain before publishing an Fx application. The checked graph retains
the selected function; renderers execute that graph without resolving an
unchecked source name or selecting a fallback animation.

Reusable motion is an Fx function whose body returns `Fx.transform` with a
typed sampling closure. `ctx.time`, target-local ordinal/phase helpers, and the
function's named parameters are explicit inputs to deterministic sampling:

```arcw
#[fx]
pub fn wave(amplitude: Length = 2px, speed: f32 = 1.0) -> Fx {
    Fx.transform(
        target = .glyph,
        sample = |ctx| Transform2D {
            translate_y:
                sin(ctx.time * speed + ctx.ordinal_phase()) * amplitude,
        },
    )
}
```

Renderer adapters validate the Fx renderer interface and ABI hash instead of
registering a separate source-language motion-function attribute.

`typewriter(...)` controls glyph visibility. It changes alpha or mask coverage at
`glyph_mask` phase and must not change layout geometry. Common parameters are
`characters_per_second`, `delay`, and `cursor`; capture time is supplied by the observe/capture
request. Time literals such as `0.5s` or `500ms` are converted once during
typed compilation; renderer adapters do not parse raw duration tokens or keep
a native-only effect registry. `cursor=true` asks the typed built-in graph to
expose the next unrevealed glyph as a low-alpha ghost preview without changing
layout, with `cursor_alpha` as an optional typed override.

`shader(...)` references a resource in the bundle's typed renderer-resource table;
it does not embed shader source in dialogue text. Common parameters are
`resource`, `amount`, `direction`, `color`, `target`, and `phase`. Shared evaluation resolves glyph,
offscreen, and post-process operations before a backend adapter receives them.
The glow resource consumes the same `direction: vec2` uniform. It normalizes
the nonzero vector before deriving offscreen glyph-pass offsets; invalid types,
zero vectors, and duplicate direction uniforms are rejected at this shared boundary.
Unknown resources and invalid shader arguments are typed diagnostics rather
than backend-local no-ops.

Unknown Fx callables are typed diagnostics; they are not inferred from a dot
selector. Host dispatch uses the bracket host-action family, keeping
the host event and its point in the line plan instead of constructing a visual
effect.

---

## Parameter model

Parser and lowering produce `RichTextParam` values. The global parser recognizes
only syntax that is unambiguous across all custom effects:

- booleans
- integers
- milli numeric values with explicit units such as `px`, `pt`, and `deg`
- closed enum selectors such as `.glyph_transform`
- quoted strings as `Text`, preserving the distinction between `"2"` /
  `"true"` and their unquoted integer / boolean forms
- raw tokens for other unquoted values

The owning effect schema performs higher-level interpretation by parameter
name. Reusable author-facing Fx parameters use a closed typed function schema;
they do not fall back to raw-token reconstruction.

Expression-looking values are not inferred as expressions globally. Explicit
expression parameters must use the documented expression form when the language
surface adds one.

---

## Shaders

`RichTextShaderRef` is an effect-like reference with an id, params, and phase.
The default phase is `offscreen_pass`.

Shader execution receives the rendered run/layer image as input according to
the renderer registry. Shader refs should be reported in Agent observation so
visual debuggers can distinguish shader output from text layout output.

---

## Observation and capture

Agent observation must expose the effective presentation needed to debug text:

- layout mode, direction, vertical latin mode, JLREQ strictness, and ruby
  typography fields
- full transform descriptor
- effect descriptors with id, typed params, target, and phase; deterministic
  per-instance state is keyed by the retained `FxInstanceId`
- shader refs with id, params, and phase
- text object proxies with id, type, role, layer, depth, hit-test policy, and
  params
- source ranges and ruby base/annotation bboxes

Image capture follows
[Agent Observe and Capture Contract](../04-tooling/agent-observe-capture-contract.md).
Visual review should compare native full-frame, layer, object, and rich-text
child captures instead of a synthetic compatibility raster.

---

## Conformance expectations

An adapter may advertise a narrower renderer profile during development, but
the data contract does not change by profile. Typed transforms, targets,
phases, shader resource IDs, sampler programs, and ruby presentations must
round-trip through parsing, lowering, bundle codecs, evaluation, observation,
and capture.

Unknown parameters fail closed-schema compilation. Missing resources, ABI
mismatch, unsupported target/interface pairs, non-finite arithmetic, and
budget exhaustion produce typed diagnostics carrying the definition and
instance identities. They do not introduce alternate syntax, hidden fallback
semantics, or silent no-op rendering. Native, Web, WASM, and headless hosts use
the same reference evaluator and submit only its resolved plan.
