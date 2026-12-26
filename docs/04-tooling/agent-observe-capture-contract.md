# Agent Observe and Capture Contract

This document defines the stable observation and capture contract used by Agent
debugging tools. The typed JSON shape is owned by `arcweft-agent-protocol`.
CLI and MCP adapters expose that shape without reshaping it.

Related:

- [Agent Debug Bus / MCP / CLI](agent-debug-mcp-cli.md)
- [Text / RichText / Typst](../03-presentation/text-typesetting.md)
- [Text Presentation Objects](../03-presentation/text-presentation-objects.md)
- [Rich Text Effects and Transforms](../03-presentation/rich-text-effects-transforms.md)

---

## Contract boundary

`observe` returns semantic frame state and resource descriptors. `capture`
returns image bytes plus the same descriptor metadata. A debugger must be able
to answer these questions from one observation:

- what frame, viewport, layers, views, objects, and rich-text child ranges exist
- which full-frame, view, layer, object, and rich-text child captures are available
- which URI reads reproduce the exact bytes and metadata for a listed capture
- how image-local pixels map back to viewport coordinates and source ranges

The renderer that produced a capture is explicit metadata, not inferred from
the tool that returned it. The current native renderer value is `native`.

---

## Observation lifecycle

An observation represents a single rendered frame:

Image encoding, output, crop selection and a `capture_step` frontier belong to
the observation/capture request that supplied them. Persistent session progress
retains its bounded execution configuration, viewport and explicit sample time.
`action`, `session.step_frames` and `wait` publish their resulting current frame;
clients can read its advertised observation resource and request captures from
that frame. A transition frame may contain no dialogue layer. An explicit
capture of a missing scope still reports that missing scope. Each `step_frames`
count applies to that call's advance, while the report's tick and step identity
continue to identify the actual session frontier.

```json
{
  "session_id": "cli",
  "tick": 0,
  "frame_id": 0,
  "state_hash": "sha256:...",
  "render_hash": "sha256:...",
  "viewport": { "width": 1280, "height": 720 },
  "images": [],
  "layers": [],
  "views": [],
  "objects": [],
  "diagnostics": []
}
```

`state_hash` identifies the runtime state used to prepare the frame.
`render_hash` identifies the effective render inputs. Tooling may compare
hashes before reading image bytes, but image comparisons must use capture
resources rather than synthetic replacement renderers.

`capture_time` is an observation/capture input in seconds. It is the native
animation sample time for rich-text effects, shaders, registry-backed motion
functions, typewriter visibility, animated proxy bounds, animated image frame
selection, hit-testing, and image capture. It must not change source ranges or
object identity. Visual bboxes, hit regions, glyph alpha, active image frames,
object-id/mask attachments, and object crops use the sampled native
presentation geometry for that time, so animated text and image objects can be
debugged like model objects at a selected frame. When a deterministic
`capture_step` is supplied and `capture_time` is omitted, native image capture
derives the animation sample time from that step number in seconds. Image
resources expose non-zero visual time as `capture_time_millis` so debuggers can
distinguish state step and effect time without parsing command arguments.
Observation reports also include optional root-level `capture_time_millis` when
the frame was observed with an explicit `capture_time` or step-derived visual
time, so subsequent capture or URI readback can reproduce the same animation
state.

MCP sessions retain the observed `PreparedFrame` attachments for follow-up
captures. `arcweft.session.info` reports `shared_capture_session_active`;
subsequent captures derive from the same retained Color/ObjectId/Mask data.
Reads of retained image resources return their original bytes and metadata.

Prepared-text coverage keeps the original painter graph, physical raster scale
and frame coordinates. Local glyph paint renders into its physical crop;
item-wide effects and ancestor filters, shadows, masks or clip paths retain the
full frame for neighboring samples and target-relative coordinates. Blank
glyphs retain their layout advance and selection bounds without an independent
alpha pass. Existing pass, cumulative root-target pixel and padded readback
limits are checked before coverage work; a smaller target does not increase
those limits.

Frame preparation distinguishes live playback from a visual sample. Live
playback uses each dialogue stage's retained logical elapsed time. A sample
evaluates reveal and Fx at the requested stage-local elapsed time while keeping
the runtime snapshot unchanged; image and View animation use that same visual
sample time. Explicit semantic reveal completion remains effective during a
sample. An active entry is not completed merely because another dialogue
presentation has a newer entry. History completion is local to its own
dialogue presentation.

---

## Coordinate spaces

All observed layer and object geometry uses viewport coordinates in CSS-like
logical pixels:

- `bbox` is the layout or visual bounding rectangle in viewport coordinates.
- `polygon` is optional tighter geometry in viewport coordinates.
- `crop_origin` is the top-left viewport coordinate of an image crop.
- `content_bbox` is image-local pixel content inside a capture.
- `content_viewport_bbox` is the same content rectangle translated into
  viewport coordinates.
- `content_pixels` counts non-background or mask-selected pixels according to
  the capture composition.

Captures must include enough metadata to convert image-local pixels back to
viewport coordinates without parsing URI strings.

Current native Agent observation reports also publish viewport scaling metadata
as a `scene_graph` entry with `kind = "layout.viewport_scale"`. The entry
records the output viewport, canonical 1280x720 design viewport, raw
`scale_policy = "raw"`, content rect, scale factors, and renderer path. It
describes the transform metadata while observed geometry remains in output-
viewport coordinates.

---

## Image resources

Every image resource has these semantic axes:

| Field | Values |
|---|---|
| `kind` | `color`, `overlay`, `overlay_svg`, `object_id`, `mask` |
| `renderer` | `native` |
| `scope` | `viewport`, `view { id }`, `layer { id }`, `object { id }` |
| `composition` | `framebuffer`, `overlay_vector`, `framebuffer_crop`, `object_id_attachment`, `mask_attachment`, `masked_framebuffer_crop`, `isolated_regions`, `debug_geometry` |
| `mime_type` | `image/png`, `image/x-arcweft-rgba8`, `image/svg+xml` |

Required capture families:

- full viewport color image
- full viewport object-id and mask images when supported by the renderer
- view color crop or isolated view image
- view object-id and mask image
- layer color crop or isolated layer image
- layer object-id and mask image
- object color crop or isolated object image
- object object-id and mask image
- rich-text child object image, including ruby base, ruby annotation, and glyph
  cluster scopes when those children are listed

`raw-rgba` resources use `rgba8_unorm` with `row_stride_bytes = width * 4`.
PNG resources must be decoded as normal PNG images. Raw and PNG captures of the
same scope must describe the same viewport-space geometry.

Object-scoped image metadata carries an `object` reference in addition to
`scope.object.id`. The reference preserves the observed object's id, optional
entity, layer, role, optional display text, and optional `rich_text_ref`. For a
rich-text child crop, this means `--read-uri`, MCP `resources/read`, and direct
capture responses expose the same source range, presentation summary, proxy
metadata, hit regions, and object-layer/depth metadata that the observation
object exposed. Clients should use this metadata instead of reparsing the URI or
walking the whole object list after reading image bytes.
Image resources also carry capture-local `diagnostics` when native rendering
reported missing or unsupported rich-text effects, shaders, or motion functions.
Those diagnostics are repeated in `image.diagnostics` for resource readback so a
saved crop remains debuggable without the original observation report.
MCP `arcweft.capture` and `arcweft.resource.read` expose that metadata in the
JSON text block that accompanies image/blob content. Binary `resources/read`
contents still carry the MCP blob itself; clients that need image metadata
should use the Agent tool response or the session resource descriptors rather
than expecting metadata to be embedded inside the blob content.

Publication admits both the pixels and the complete bounded, typed image
metadata. When both are allowed unchanged, it preserves the descriptor's
object occurrence, scope, capture links and diagnostics. Approval of the
pixels alone does not approve metadata text or keys. Metadata that requires
rewriting or withholding withholds the complete resource; individual context
or occurrence links are never rewritten independently. A masked image retains
the scrubbed descriptor appropriate to its sanitized output, and a withheld
image publishes a policy placeholder; metadata-only failure responses may
retain a scrubbed descriptor.
The opaque publication URI binds the complete admitted metadata, bytes and
policy decision. Identical pixels with different metadata receive distinct
publication URIs so a retained read cannot substitute another descriptor.

View-scoped image metadata carries a `view` reference in addition to
`scope.id`. The reference preserves the view id, optional parent id, object
count, member object refs, bbox, and view capture refs so clients can inspect
the captured view without deriving membership from URI or object name
conventions.

---

## Scope semantics

`scope = viewport` captures the complete rendered frame at the requested
viewport size. This is the primary regression artifact for CI and human review.

`scope = layer { id }` captures the requested layer. A renderer may use a
framebuffer crop, a mask attachment, or an isolated-region render, but it must
report the actual `composition`. The layer descriptor lists its available
`capture_refs`.

`scope = view { id }` captures the union of visible objects belonging to an
observed view boundary. Current native observation conservatively groups by
`parent_id` when available and otherwise by entity/id until authored view
identity is exposed by frame lowering. The view descriptor lists its available
`capture_refs`.

`scope = object { id }` captures a single observed object. Rich-text child
objects are normal object scopes with additional rich-text metadata, not a
separate URI grammar. The object descriptor lists its available `capture_refs`.

The requested scope, selected-capture metadata and source identity must
identify the same target. Missing scopes produce a diagnostic or a failed
capture. A client can retry with an ID from the current frame's references.

---

## URI families

URI syntax is a transport detail, but stable families are required so MCP,
CLI, and LSP clients can discover resources before reading bytes:

```text
arcweft://session/{session}/observation/latest.json
arcweft://session/{session}/frame/{frame}/presentation-tree.json
arcweft://session/{session}/frame/{frame}/color.png
arcweft://session/{session}/frame/{frame}/color.rgba
arcweft://session/{session}/frame/{frame}/view.{id}.png
arcweft://session/{session}/frame/{frame}/view.{id}.rgba
arcweft://session/{session}/frame/{frame}/view.{id}.object-id.png
arcweft://session/{session}/frame/{frame}/view.{id}.object-id.rgba
arcweft://session/{session}/frame/{frame}/view.{id}.mask.png
arcweft://session/{session}/frame/{frame}/view.{id}.mask.rgba
arcweft://session/{session}/frame/{frame}/layer.{id}.png
arcweft://session/{session}/frame/{frame}/layer.{id}.mask.png
arcweft://session/{session}/frame/{frame}/object.{id}.png
arcweft://session/{session}/frame/{frame}/object.{id}.mask.rgba
```

The forms above use the session ID and the frame tick. Every view, layer
and object supplies color, object-ID and mask references in both PNG and
raw RGBA. The producer percent-encodes UTF-8 ID bytes outside ASCII letters,
digits, dot, underscore and hyphen. A final ID segment equal to `mask` or
`object-id` also escapes its first byte to distinguish it from an attachment.
Use each issued reference verbatim. A reader decodes the ID exactly once.
Repeated page parameters are invalid.

Paged rich-text child captures append `?page=N` when the object is only visible
on a non-zero rendered page. The `page` value is also present in metadata.
An explicit non-zero page is accepted only when it matches the exact current
prepared page for the requested object scope; historical or mismatched pages
are rejected. The default page resolves to the current page when that scope has
one.

Clients should treat URIs as opaque identifiers after discovery. The resource
metadata is authoritative for renderer, scope, composition, dimensions, and
coordinate mapping. For object resources, `image.object` is authoritative for
the object metadata associated with the captured pixels. Rich-text object
captures preserve both the render `layer` and the semantic `object_layer` /
`object_depth` resolved from `rich_text_ref`, so a saved crop remains
self-describing when inspected without the original observation object list.
`image.object.parent_id` preserves the containing presentation object for
object-scoped crops. Dialogue View mounts have no text-object parent; rich-text page, line,
run, glyph, cluster, ruby, and proxy crops preserve the immediate text object
parent when that parent exists. The normal chain is View mount -> dialogue content -> page -> line ->
run -> proxy/glyph/cluster, while ruby objects attach to their containing line.
`image.object.bbox` and `image.object.polygon` preserve the viewport geometry of
the captured object, matching the object descriptor used for hit-testing and
object-id capture.
`image.object.capture_refs` repeats the captured object's color/object-id/mask
resource descriptors, letting clients navigate from one returned crop to its
sibling debug images without re-reading `objects.json`.

---

## Presentation tree

Observation reports include a typed `presentation_tree` alongside the flat
`objects` array. The flat array remains the object descriptor table; the tree is
the renderer/debug hierarchy. The same tree is available as the standalone
`arcweft://session/{session}/frame/{frame}/presentation-tree.json` resource so
MCP and CLI tools can inspect object hierarchy and visual indexes without
reading the full observation payload.

```json
{
  "root": "presentation.root",
  "nodes": [
    {
      "id": "presentation.root",
      "kind": "root",
      "children": ["presentation.layer.dialogue"]
    },
    {
      "id": "presentation.layer.dialogue",
      "kind": "layer",
      "parent_id": "presentation.root",
      "layer_id": "dialogue",
      "children": ["object.dialogue.0.0"]
    },
    {
      "id": "object.dialogue.0.0.run.2",
      "kind": "object",
      "parent_id": "object.dialogue.0.0.line.0",
      "layer_id": "dialogue.rich_text",
      "object_id": "object.dialogue.0.0.run.2",
      "role": "rich_text_run",
      "rich_text_kind": "text_run",
      "shaders": [{ "id": "soft_glow", "phase": "offscreen_pass" }],
      "effects": [{ "id": "motion", "phase": "glyph_transform" }],
      "motion_function_ids": ["breath_orbit"],
      "children": ["object.dialogue.0.0.proxy.2.0"]
    },
    {
      "id": "object.dialogue.0.0.proxy.2.0",
      "kind": "object",
      "parent_id": "object.dialogue.0.0.run.2",
      "layer_id": "dialogue.rich_text",
      "object_id": "object.dialogue.0.0.proxy.2.0",
      "role": "rich_text_proxy",
      "rich_text_kind": "text_object_proxy",
      "object_proxy_ids": ["hotspot"],
      "object_proxies": [
        {
          "id": "hotspot",
          "type_name": "KeywordHit",
          "role": "keyword",
          "layer": "view",
          "depth": 4000,
          "declaration": {
            "struct_name": "KeywordHit",
            "attribute": "text_proxy"
          },
          "params": {
            "channel": { "kind": "selector", "value": "choice" }
          }
        }
      ],
      "object_depth": 4000
    }
  ]
}
```

Layer nodes group top-level objects. Object nodes use the observed object id as
their node id and repeat only the routing metadata needed to traverse the tree:
primary render layer, role, optional rich-text kind, and resolved object
layer/depth. Object nodes also expose lightweight visual indexes:
`effects`, `shaders`, `object_proxy_ids`, `object_proxies`,
`motion_function_ids`, and `has_transform`. These indexes are for discovery and
routing only. The
authoritative geometry, capture refs, source range, effect/shader params, proxy
metadata, and hit regions remain in `objects[]` and object-scoped
`image.object` metadata.

`presentation-tree.json` may be read with query filters when a debugger needs a
small routing tree for a specific visual feature. Filtering keeps matched object
nodes and every ancestor required to preserve a valid path from
`presentation.root`; child lists are pruned to the returned node set. Supported
keys are:

| Key | Meaning |
|---|---|
| `role` | observed object role, such as `rich_text_run` |
| `rich_text_kind` | rich-text element kind, such as `text_run`, `ruby`, or `text_object_proxy` |
| `object_layer` | resolved rich-text object layer |
| `effect` / `effect_id` | presentation effect id |
| `shader` / `shader_id` | presentation shader id |
| `motion` / `motion_function_id` | motion function id extracted from `#fx(motion(motion_function=...))[...]` |
| `proxy` / `object_proxy_id` | custom object proxy id |
| `proxy_type` / `object_proxy_type` | custom object proxy type name, such as `KeywordHit` |
| `proxy_role` / `object_proxy_role` | resolved custom object proxy role, such as `keyword` |
| `proxy_struct` / `object_proxy_struct` | source Arcweft struct that supplied typed `#[text_proxy]` / `#[rich_text_proxy]` defaults |
| `proxy_param` / `object_proxy_param` | object proxy parameter key; may also be written as `proxy_param=key=value` |
| `proxy_param.{key}` / `object_proxy_param.{key}` | object proxy parameter key/value match, such as `proxy_param.channel=choice` |
| `has_transform` | `true` / `false` transform presence |

Examples:

```text
arcweft://session/cli/frame/0/presentation-tree.json?shader=soft_glow
arcweft://session/cli/frame/0/presentation-tree.json?effect=motion&motion=breath_orbit
arcweft://session/cli/frame/0/presentation-tree.json?proxy=hotspot
arcweft://session/cli/frame/0/presentation-tree.json?proxy_type=KeywordHit
arcweft://session/cli/frame/0/presentation-tree.json?proxy_struct=KeywordHit
arcweft://session/cli/frame/0/presentation-tree.json?proxy_param.channel=choice
arcweft://session/cli/frame/0/presentation-tree.json?rich_text_kind=ruby
```

---

## Rich-text observation

Rich-text objects expose display-map references so a debugger can connect a
pixel to the source span that produced it:

```json
{
  "id": "object.dialogue.0.0.ruby.0",
  "parent_id": "object.dialogue.0.0.line.0",
  "role": "rich_text_ruby",
  "bbox": { "x": 32, "y": 520, "width": 640, "height": 120 },
  "rich_text_ref": {
    "kind": "ruby",
    "range": { "start": 12, "end": 13 },
    "ruby": "まつりごと",
    "orientation": "upright",
    "ruby_base_bbox": { "x": 48, "y": 552, "width": 38, "height": 48 },
    "ruby_annotation_bbox": { "x": 44, "y": 532, "width": 46, "height": 14 }
  },
  "content": {
    "kind": "rich_text",
    "frame": {
      "line": "say.opening.001",
      "display_map": { "text_runs": [] }
    }
  },
  "capture_refs": []
}
```

Required rich-text child kinds are `text_page`, `text_line`, `text_run`,
`text_glyph`, `glyph_cluster`, `ruby`, and `text_object_proxy`. Hit regions
distinguish `text_page`, `text_line`, `text_run`, `text_glyph`,
`glyph_cluster`, `text_object_proxy`, `ruby_object`, `ruby_base`, and
`ruby_annotation`. Vertical writing observations also report glyph orientation
and vertical form when known.

The observation should include the effective presentation summary needed to
debug rich text: layout fields, ruby defaults/overrides, transforms, effects,
shader refs, object proxy metadata, hit-test regions, source anchors, and the
resolved `object_layer` / `object_depth` used by text objects.
The version-1 `text_contexts` catalog stores each admitted text owner's display
stage or prepared document and shaped layout once. Text objects carry scoped
`text_context` references; object, hit-test, and image-resource responses carry
the catalog or its selected owner rows. The reference scope binds session,
frame, tick, and capture sample, so a crop cannot resolve through another
observation's layout. Its typed owner is
[`AgentTextContextCatalog`](../../crates/arcweft-agent-protocol/src/text_context.rs).
Prepared-glyph `opacity_milli` is the effective local opacity after the paint
opacity, resolved transform opacity, and complete closed mask chain. A glyph
with effective zero opacity is reported as not visible and is excluded from
the derived visible source ranges; observation must not expose the pre-mask
paint alpha as if it were rendered coverage.
For `text_object_proxy` hit regions, the region itself carries the proxy id,
type, declaration provenance, role, layer, depth, `proxy_schema`, and
declaration-ordered `proxy_fields`.
`proxy_declaration` records the Arcweft struct name and attribute family that
supplied the defaults when the proxy came from a visible `#[text_proxy]` /
`#[rich_text_proxy]` struct. Each field retains its schema identity, name, and
typed scalar after struct-attribute defaults and inline overrides have been
resolved. Font-family fields use `kind: "font_family"` and a tagged family
value: `{"kind":"serif"}` differs from
`{"kind":"named","name":"serif"}`. Object-proxy parameter queries use
these tagged JSON values for font fields; an untagged `serif` query does not
select either family. The separate `proxy_params` map belongs to image-object
resource parameters.
The same region shape is returned by `arcw agent hit-test` and MCP
`arcweft.hit_test`. Hit-test hits also carry the observed object's
`capture_refs`, including object-id color and color/object-id/mask resource
URIs, so hit consumers can treat text objects as directly capturable debug
objects without separately resolving the object list. Hit entries preserve the
observed object's viewport `bbox` and `polygon`, so hit-test results and
object-scoped image metadata describe the same target geometry. Each hit also
includes `object`, an `AgentImageObjectRef` matching object-scoped image
metadata, so clients can use the same descriptor shape for hit results and
capture resources.

---

## Scroll-region observation

`scroll_regions[]` contains one record per live `Scroll` occurrence. The record is the
only user-facing target and produces at most one semantic `scroll` action in
`actions[]`. `parts.viewport` and `parts.content` are marked `internal = true`;
they expose viewport bounds, retained content size, clamped offset, and maximum
offset without creating duplicate clickable, semantic, or capture targets.

Effective `axis`, `overflow`, `indicators`, `overscroll`, and
`auto_scroll_focus` policies are typed fields on that same record. Visible
children continue to appear normally in `objects[]` after scroll offset and
viewport clipping have been applied.

An Agent scroll action is region-addressed and uses signed i32 milli-logical-
pixel deltas. Adapters reject missing/disabled region actions, non-integer or
out-of-i32-range values, and a zero delta on both axes before calling the live
player input route.

`virtual_lists[]` is emitted only for retained virtual-list mounts that exist
in the runtime session. Each list record carries its runtime-unique mount
target, the authored `scroll_target` that an Agent can act on, primary axis,
viewport/offset/total extents, and a half-open materialized index range. Its
`items[]` is the complete finite stable-key range table: off-window entries
remain present with `materialized = false` and keep the same
`view.mount.<mount>.item.<key>` target across scrolling and save/load.

The complete table is expanded at observation/capture time, not on ordinary
runtime steps. It is range metadata rather than a claim that an off-window
child has render geometry or pixels. Selecting, focusing, or image-capturing an
off-window child requires the typed View evaluator and materialization policy;
until that contract is implemented, the Agent uses `scroll_target` to request
a new window.

---

## Diagnostics

Observation diagnostics carry a step, severity and human-readable message.
Use the following optional fields to route diagnostics.

- `source` identifies the subsystem, including `runtime`, `fx` and `agent.observe`.
- `code` identifies the reason within that subsystem, for example
  `missing_provider` or `unsupported_capability`.
- `effect_id` identifies the effect definition when one applies.
- `capture_scope` identifies the missing view, layer or object on
  `AGENT_CAPTURE_MISSING_SCOPE`. Its `kind` and `id` preserve the original
  request even when several scopes have the same ID.

Native rich-text capture diagnostics must use these structured fields when a
registered custom effect, shader, or motion function is missing or uses an
unsupported phase. This lets Agent clients distinguish unsupported visual
behavior from ordinary runtime errors without parsing `message`. Diagnostics
that were produced while rendering an image must be present both in the
observation's top-level `diagnostics` array and in that image resource's
`diagnostics` metadata, including `--read-uri` and MCP resource readback.

---

## CLI and MCP mapping

CLI examples:

```bash
arcw agent observe game/routes/opening.arcw --entry entry.main --json
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --out viewport.png --json
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --view view.login_form --out view.png --json
arcw agent observe game/routes/opening.arcw --entry entry.main --image png --layer dialogue --out dialogue.png --json
arcw agent observe game/routes/opening.arcw --entry entry.main --image raw-rgba --object object.dialogue.0.0 --out object.rgba --json
arcw agent observe game/routes/opening.arcw --entry entry.main --read-uri arcweft://session/cli/frame/0/object.object.dialogue.0.0.png
arcw agent hit-test game/routes/opening.arcw --entry entry.main --x 520 --y 540 --json
```

MCP exposes the same contract through:

- `arcweft.observe`
- `arcweft.capture`
- `arcweft.hit_test`
- `arcweft.resource.read`
- `arcweft.session.info`
- `resources/list`
- `resources/templates/list`
- `resources/read`

Tool-result image blocks are convenience wrappers around the same resource
body and metadata. They are not a separate capture model.

---

## Conformance

A conforming adapter must:

- preserve `arcweft-agent-protocol` field names and enum values
- return full-frame captures and discoverable view, layer and object capture refs
- report raw RGBA stride and pixel format for raw captures
- report renderer, scope, composition, dimensions, crop origin, content bbox,
  and content viewport bbox for image captures
- keep capture resources readable for the current session
- fail or diagnose unsupported native captures instead of substituting a
  synthetic compatibility renderer

CI visual regression should compare native capture artifacts. Synthetic or
alternate renderers may be separate diagnostic tools, but they must not share
native capture URIs or conformance labels.
