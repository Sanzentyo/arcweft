# WGPU renderer

## Frame ownership

`PreparedFrame` is the shared renderer input. It carries the frame’s rectangle and image paint data, controls, text, and attached `PreparedViewScene`s. Each prepared View pairs a renderer-facing `ViewScene` with `PreparedViewSceneResources`; the player/runtime resolves image and mask assets before submission, so the resource payload itself performs no I/O. Prepared text IDs refer to the frame’s canonical prepared text batch.

`SharedRenderer` draws into its scene target in this order: background and frame images, attached View scenes in attachment order, then the ordered frame content including runtime controls. It composites the completed target to the caller’s texture last. Each attached View scene is rendered by `ViewCompositor`.

## Retained surface and damage

Native and Web publish the input routes and the candidate's presentation state at the usual frame boundary. When the candidate has the same paint as the last submitted frame, the host skips surface acquisition, GPU drawing, and presentation. Session time, input, and replacement can keep progressing at that boundary. A newly configured surface starts with whole-frame paint.

The shared renderer owns the last submitted scene texture and paint snapshot. Damage covers the previous and current pixels of changed images, shapes, text, and effects, including pixels left behind by removal. Inline glass also depends on earlier paint. Its sampled input region includes blur and refraction reach, and supplies overlapping glass in paint order. The renderer stages those pixels at the original viewport coordinates, copies the output damage into the retained texture, and composites the retained scene to the acquired surface. It uses whole-frame paint when the damage covers the surface or an effect has no known local bound. The host surface composite can span the full viewport even when only a region of the scene is repainted.

The control's corner radii define both the tinted surface and the glass boundary. Refraction follows the same rectangular, circular, or elliptical corners. A viewport clip limits where that glass is visible and leaves the location of its physical edge unchanged.

Decoded RGBA bytes are immutable and shared by the player and renderer. Ordinary image quads, View images, and masks reuse device-local textures keyed by the pixel allocation, extent, and upload opacity. The cache retains up to 256 textures and 128 MiB of RGBA payload, evicting the least recently used entries first. An oversized image can render without occupying the cache.

For profiling, `arcw play-native <bundle.awfb> --render-stats` reports cumulative JSON when the window closes. The Web player's `renderStats: true` option sends the same paint and CPU counters in `arcweft-render-observation` events. The CPU measurements are host wall times for the runtime step, frame preparation, surface acquisition and command encoding, and publication. Each phase reports sample count, total time, and maximum time. Idle updates have no surface-acquisition or encoding sample. The paint counters track full and partial submissions, damaged output pixels, and image upload count and bytes. For an independent full-paint comparison, use `--full-frame-reference` on Native or `fullFrameReference: true` on Web.

`arcw play-native <bundle.awfb> --replay <input.json> --frames <directory>` replays deterministic input on the Native renderer without a window. The [replay example](../../web/tests/fixtures/retained-surface/native-replay.json) shows pointer movement, press and release, keyboard shortcuts, logical ticks, resizing, and PNG capture. The output is the same profiling report and one numbered PNG per capture command. Use a separate output directory for the full-frame reference.

A replay command `{"kind":"mark","name":"ready"}` reports a logical tick and
host elapsed time at that point. The `first_frame_submitted_ms` timestamp starts
at replay initialization and ends after the first frame update is submitted.
These timings cover CPU-side replay and submission. GPU completion and display
presentation require separate observations. `--replay-no-profile` preserves the
replay, paint counters, captures, and marks while omitting detailed `cpu`
recording. For a timing run, omit `capture` commands to keep readback and PNG
encoding outside the measured workload.

## Direct primitives and compositing

`ViewScene` preserves paint order as direct context ranges and compositing groups. The direct renderer draws solid and rounded rectangles, borders, linear gradients, images, and prepared text into the active target. The compositor allocates a group target for explicit isolation or local effects. The group pass order is specified in [Layered rendering](layered-rendering.md).

The current compositor supports color-matrix filters (brightness, contrast, grayscale, saturation, hue rotation, invert, sepia, and opacity), blur, and drop-shadow filters; outer and inset box shadows; all declared `ViewBlendMode` values; and inset, circle, ellipse, polygon, and vector-path clips. Vector paths accept move, line, horizontal/vertical line, quadratic/cubic curve, and close commands under non-zero or even-odd fill, with curves flattened into bounded edge plans. URL clip resources and unsupported path commands return typed planning errors.

Masks accept prepared textures and linear, radial, or conic gradients. Texture
coverage uses alpha or luminance. A mask's sizing area is the group's logical
rectangle. Generated gradients use that area as their natural size. A texture
uses its intrinsic dimensions. The sampling plan resolves size, position and
repeat along each axis before mapping the tile to a cropped or scaled target.
A percentage position uses the space left after sizing the tile, which can
be negative for oversized tiles. A single tile with `space` keeps its position.

Gradient angles start at the top and increase clockwise. Linear fills and masks
share the same direction. The projection of the rectangle onto that direction
defines the span from the first to the last stop. A 90° mask runs left to right
across its tile at any pixel ratio.

Element masks require a prepared capture resource, which the current compositor
does not receive. They return a typed error. Missing mask and image resources,
unsupported filters, clips, blend modes and shadow plans also propagate through
`ViewCompositorError`.

The frame and scene owners are [`geometry.rs`](../../crates/arcweft-render-wgpu/src/geometry.rs), [`view_scene.rs`](../../crates/arcweft-render-wgpu/src/view_scene.rs), [`view_compositor.rs`](../../crates/arcweft-render-wgpu/src/view_compositor.rs), and [`renderer.rs`](../../crates/arcweft-render-wgpu/src/renderer.rs). Effect, clip, mask, blend, and shadow plans are owned by their corresponding `view_*` modules in the same crate.
