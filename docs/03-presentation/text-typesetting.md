# Text / RichText / Typst

Text は二階層に分ける。

```text
RichText:
  会話、View、HUD、毎frame利用。

TypesetBlock:
  Typst級の文書、数式、図鑑、クレジット。
  lazy precompile + cache 前提。
```

## RichText

Rich-text layout, transform, effect, shader, and capture semantics are split
across this document,
[Rich Text Effects and Transforms](rich-text-effects-transforms.md), and
[Agent Observe and Capture Contract](../04-tooling/agent-observe-capture-contract.md).

```arcw
alice()[
今日は少しだけ、|[変な夢](へんなゆめ)を見たんだ。
]
```

サポート:

- font fallback
- shaping
- bidi
- line breaking
- ruby
- emphasis marks
- inline image/icon
- inline animation marker
- color / gradient
- outline / shadow
- typewriter reveal
- hit testing
- selection
- vertical writing (`vertical_rl` / `vertical_lr`)

### Layout ownership and vertical orientation

`arcweft-text-layout` owns renderer-independent shaping/layout data, logical
axes, ruby, text-combine, cluster geometry and hit/capture bounds. The
`arcweft-glyphon` adapter converts that layout to glyphon `GlyphArea` input;
glyphon/WGPU, atlas lifetime and renderer-coordinate adjustments stay above
the Sans-I/O layout owner. Native, Web and headless consumers use the common
layout rather than selecting different break plans.

The shared resolver derives a `TextDocumentRevision` from the displayed UTF-8
text, its source origin, the ordered run boundaries and source roles, and the
ownership, base runs and text of each ruby annotation. A dialogue run includes
its node index. The revision uses the first eight BLAKE3 bytes in the
`arcweft.text-document-revision.v1` domain, interpreted as a little-endian
integer. A subrange retains its owner's revision. A caller with an explicit
source revision can supply it when constructing a resolved document.

`TextLayoutHash` also covers the shaping styles, font inventory, layout
constraints and resulting geometry. With the same source mapping, changing
paint color or reissuing the containing program leaves the layout identity
unchanged. The observed dialogue still retains its actual artifact and
presentation generation.

UAX #29 grapheme boundaries keep combining sequences and emoji ZWJ sequences
intact through layout, hit testing and capture source ranges. UAX #50 vertical
orientation distinguishes upright, sideways and alternate-form requests.
`Tu` and `Tr` retain `UprightAlternate` and `RotatedAlternate` metadata through
observation and renderer submission. The adapter shapes these with `vert` and
`vrtr`, respectively, using the selected font metrics. Sideways runs use
engine-side clockwise rotation; already rotated alternate paths are not
rotated a second time.

### RichText style defaults

RichText typography is configured as structured style data, not as a flat list
of dialogue-only knobs. Dialogue, choices, View labels, logs, and HUD text can all
consume the same model.

Text and ruby font sizes accept logical pixels (`px`) and typographic points
(`pt`). Authored quantities retain both their value and unit through function
calls, reusable style composition, TextModel projection and saved execution.
The shared text resolution and layout owners convert them to logical pixels
when constructing geometry: `1pt = 4/3px`, using the
[CSS absolute-length ratio](https://www.w3.org/TR/css-values-4/#absolute-lengths).
Conversion rounds once to the nearest milli-pixel. Output/device scaling applies
after this resolution and does not change the point-to-pixel ratio. A relative
unit requires its own admitted layout context; it is never treated as `px`.

For retained View text, the design-to-output fit and the host text-scale
preference compose into one uniform typography scale. A stretch fit uses the
mean of its two axis scales for typography. Layout applies the resulting scale
to resolved font sizes, line heights, spacing, ruby metrics and column gaps
before shaping and placement in the mapped View bounds. The device-pixel ratio
applies to rasterization in those output coordinates.

```arcw
rich_text {
    text {
        font = "Yu Gothic"
        size = 30px
        color = rgb("#f5f5f5")
    }

    layout {
        writing_mode = horizontal_tb
        jlreq = normal
        vertical_latin = mixed
        wrap = container
        overflow = page
    }

    ruby {
        position = over
        size = 14px
        gap = 2px
        overhang = 7px
        collision_gap = 2px
    }
}
```

The selected profile dialogue Style, authored View styles, selected character
presentation defaults, configured dialogue values, line options, and inline spans all contribute
to the same effective RichText style. Records deep-merge by field. The nearest
explicit field wins, while unspecified sibling fields continue to inherit from
lower-priority layers.

Ruby-specific fields mean:

| Field | Meaning |
|---|---|
| `position` | Default ruby track: `over`, `under`, `inter_character`, or `auto`. As in CSS Ruby, `inter_character` is a right-side `vertical-rl` inline annotation in horizontal text and has the same layout effect as `over` in vertical text. |
| `size` | Annotation font size |
| `gap` | Extra block-axis separation between the base and annotation containers. The default is `0px`, matching CSS Ruby's no-intervening-space stacking. |
| `overhang` | Maximum inline-axis annotation overhang allowed beyond the base allocation. `0px` disables overhang; the default deterministic `auto` policy is half an annotation cell. |
| `collision_gap` | Extra separation between adjacent ruby annotations or continuation tracks. The default is `0px`. |

Arcweft follows the CSS Ruby box model rather than copying a browser's CSSOM
element rectangles as layout offsets. Interlinear annotation containers stack
outward from the base container without intervening space; an authored `gap`
adds space to that boundary. Browser `ruby` and `rt` rectangles can overlap
because they expose font metrics inside those abstract containers, even when
the rendered glyph ink does not collide. Applying that measured rectangle
overlap directly to Arcweft's glyph cells caused the annotation ink to enter
the base glyph, especially in vertical text, so it is intentionally not part of
the canonical layout formula. `ruby-overhang` remains an inline-axis edge
effect: it can share space with adjacent content but never authorizes annotation
ink to collide with the contents of its own base.

### Measured vertical Ruby geometry

Vertical layout shapes each annotation once with its resolved font before
choosing body column breaks. The resolved annotation cell advances determine the needed
inline footprint and the continuation tracks that fit the actual View text
container height. Track reservation includes the measured ink width, `gap`, and
`collision_gap`; continuation tracks grow outward on the selected `over` or
`under` side. An over-height annotation is continued across tracks instead of
being emitted as one track beyond the container.

Body glyph cells keep their resolved font size, orientation, source range, and
physical glyph identity. The Ruby base owns separate allocated whitespace.
`TextLayoutRuby.base_allocations` binds each allocated rectangle to its complete
actual body-glyph interval; `base_bounds` includes those allocations and the
actual body ink. The inline footprint participates in column planning before
body positions become immutable. The base allocation can use the configured
maximum inline overhang while the surrounding flow retains space for the
annotation.

Preparation projects each allocation through the same admitted glyph paint
and every actual View affine used for rendering. Runs, lines, Ruby hit regions,
and capture bounds consume that projection. Capturing a base uses the issued
body-glyph intervals; whitespace does not manufacture raster glyphs or alpha
pixels. Transported allocation metadata is structurally checked against the
same run, cluster, and source identities and does not admit prepared Core data.

With the default `collision_gap = 0px`, neighboring logical annotation bounds
may share an edge. Their outward integer pixel envelopes can then overlap by
one pixel. A fixture or author that requires separate integer envelopes supplies
a positive collision gap at its output scale; the layout does not silently add
a renderer-specific pixel margin.

### Horizontal wrapping

`horizontal_tb` RichText wraps inside its View container width by default.
The current deterministic layout model places one visual cluster at a time and
starts a new line before a cluster that would exceed `origin.x + size.width`.
Explicit hard line breaks reset `x` to the content origin and advance `y` by the
line advance. A single cluster wider than the container is placed at the line
start and may overhang; this keeps geometry deterministic until word-aware
UAX14 wrapping and overflow diagnostics are implemented.

### Vertical column break quality policy

Vertical writing uses the closed `balanced_v1` `VerticalBreakPolicy` in the
renderer-independent `arcweft-text-layout` planner. `vertical_rl` and
`vertical_lr` therefore share the same inline break plan.

Priority is normative and lexicographic:

1. remove UAX #14/JLREQ-prohibited boundaries and generated keep-together pairs;
2. minimize non-hanging forced overflow;
3. score allowed hanging, intermediate raggedness, final-column shortness,
   generated pair preference, and intermediate-column creation;
4. minimize column count;
5. prefer lexicographically later break offsets for deterministic fill-forward
   ties.

Physical metrics are normalized to 1/4096 of the lower median positive shaped
cluster advance. Objective comparison is integer-only after normalization.
Uniform scaling preserves decisions except when an input crosses the documented
half-quantum normalization boundary. The final column has no ordinary
raggedness or break cost; only a bounded short-final penalty below
`min(capacity / 3, 2em)` applies after at least one preceding column.

Closing punctuation and middle dots may use at most half of their already
resolved cluster advance as hanging. Hanging is a bounded soft cost; overflow
beyond that allowance is a forced-overflow escape and is considered only for
the shortest legal fragment from a column start. The generated JLREQ tables
own static punctuation classes, pair keep-together rules, and pair penalties.
The same JLREQ classification owner derives contextual numeric-unit boundaries;
the shared planner consumes both through that owner.

Within a Western word, U+002D HYPHEN-MINUS keeps an allowed break after
the hyphen, as specified by [UAX #14](https://www.unicode.org/reports/tr14/tr14-49.html#HY).
The hyphen stays with the preceding fragment, and the uninterrupted letter
runs on each side remain atomic. `balanced_v1` selects the actual column break
from these admitted opportunities using the same objective as other text.

European numeral sequences keep their decimal or place separator (`.`, `,`,
or U+0020 space) with the digit clusters on both sides, as required by
[JLREQ 3.1.10](https://www.w3.org/TR/jlreq/#unbreakable_character_sequences).
The shared planner consumes those roles from the shaped cluster sequence and
records the boundary as `JlreqKeepTogether`. Ordinary word spaces and
separators without digits on both sides retain their UAX/JLREQ opportunities.
An overheight numeric unit uses the existing shortest-fragment forced-overflow
escape; its contents are never split to reduce the overflow score.

The request carries only the closed `balanced_v1` identity. Unknown serialized
policy names are rejected, arbitrary weights are not authored, and the policy
identity participates in `TextLayoutHash`. Policy changes require curated
corpus delta review; regenerating expectations is not approval.

The exact minimized tuple is `(forced_overflow_units,
forced_overflow_columns, soft_cost, column_count,
reverse_lexicographic_break_offsets)`. The final component prefers later
offsets only when the four integer fields are equal.

| Soft term | `balanced_v1` equation |
|---|---|
| Intermediate raggedness | `round(4096 * (remaining / capacity)^3)` |
| Final shortness | `round(1536 * (deficit / threshold)^2)`, `threshold = min(capacity / 3, 2em)` |
| Permitted hanging | `round(192 * (used_hanging / allowed_hanging)^2)` |
| Intermediate break | `64` |
| Generated pair preference | `16 * generated_break_penalty` |

Ratio terms use checked integer powers and round half-up. A single final
column pays no short-final penalty; a later final column pays no ordinary
raggedness, pair-preference or intermediate-break term. The representative
advance is the lower median positive shaped advance for the hard-line segment,
and `normalized(x) = floor(x / representative_advance * 4096 + 0.5)`.
One request admits at most 4,096 clusters and normalized metrics up to 4,096em
(16,777,216 units). Powers and coefficient products use checked `u128`, with
checked `u64`/`u32` accumulated fields. Invalid, negative, non-finite,
out-of-domain, overflowing or resource-limit inputs return `VerticalBreakError`.

The same selection evaluation produces `VerticalBreakExplain`: policy identity,
representative advance, normalized capacities/unit scale, partial-column
restart, objective/status, rejected hard-constraint counts and tie-break use.
It retains at most 64 selected-column term records plus an omitted count, with
no rejected source text or unbounded candidate graph. The layout hash uses the
version-one `arcweft.text-layout.v1` domain.

## Content functions

```arcw
fn ruby(base: Content, ruby: Content) -> Content
fn emph(content: Content) -> Content
fn strong(content: Content) -> Content
fn color(color: Color)(content: Content) -> Content
fn font(spec: FontSpec)(content: Content) -> Content
fn inline_icon(icon: Ref<Vector>) -> Content
fn math(src: String) -> Content
```

## TypesetBlock

```arcw
pub typeset @typeset.credits typst {
    engine = typst
    source = """
    @set text(font: "Noto Serif CJK JP", size: 18pt)
    #align(center)[
      = Staff

      Scenario: Alice \\
      Engine: Arcweft
    ]
    """
    page.width = 720pt
    page.height = auto
}
```

使用:

```arcw
let doc = try await typeset(@typeset.credits) with {
    pending p => { scene.show(@scene.loading_typeset); text.show("組版中"); progress.set(p.ratio) }
}

TypesetView(doc).scroll()
```

## Typeset cache

```rust
pub struct TypesetCacheKey {
    pub source_hash: Hash,
    pub font_set_hash: Hash,
    pub page_size: SizeSpec,
    pub locale: Locale,
    pub theme_hash: Hash,
}
```

## Agent observation

Text run ごとに bbox/source/ruby/style/presentation を返せる。画像取得、
layer/object/rich-text child capture、raw RGBA/PNG、座標変換の契約は
[Agent Observe and Capture Contract](../04-tooling/agent-observe-capture-contract.md)
に従う。

```rust
pub struct TextRunObservation {
    pub text: String,
    pub bbox: BBox,
    pub baseline: f32,
    pub ruby: Option<String>,
    pub style: TextStyleSummary,
    pub presentation: RichTextPresentationSummary,
    pub source: Option<SourceAnchor>,
}
```


