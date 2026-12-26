# Layered rendering

## View scene paint order

The shared View renderer submits an ordered `ViewScene` paint graph through
`ViewCompositor`. A `ViewPaintNode::Direct` draws a primitive range into the active
target. A `ViewPaintNode::Group` owns its bounds, isolation, effects and child
nodes. An automatic group with no local effects draws its children directly
into the parent in scene order. A child can need an intermediate surface
without isolating the group. Explicit isolation starts with a transparent surface.

For a group with effects or isolation, the compositor performs these steps.

1. Draw outer box shadows, then children in order, then inset shadows.
2. Apply the foreground filters.
3. For a non-normal blend, read the already painted parent while writing the
   new layer to a separate target. If the parent has no coverage, preserve the
   source color. A backdrop filter first takes a copy of the parent and filters
   it. The filtered backdrop is visible only within the group's bounds.
4. Clip and mask the resulting layer, then apply group opacity once when
   compositing it over the parent.

The plan counts each intermediate target acquisition, including reuse of a
pooled texture. Only a filtered backdrop needs a copy. Direct sampling of the
parent adds a shader pass and leaves the parent available for the final draw.

The clip, mask, filter, blend, and shadow vocabularies and their typed failure cases are listed in the [WGPU renderer contract](wgpu-renderer.md). Unsupported geometry or effects remain explicit planning or compositor errors.

## Runtime control overlays

`PreparedControlPaint` associates a control’s rectangle and text ranges with its backdrop, shadow, and foreground-filter ranges. `SharedRenderer` processes those paint records in frame order between surrounding rectangle spans, after attached View scenes. For a control it draws outer shadows, applies backdrop filters, paints the control foreground, and draws inset shadows. A foreground filter renders the prepared control into an offscreen target before applying its filter passes.

Runtime-control foreground and backdrop plans use the shared `ViewFilterList` executor. Their typed filter vocabulary is brightness, contrast, grayscale, saturation, hue rotation, invert, sepia, opacity, and blur. Backdrop sampling is selected by `RuntimeControlBackdropSamplePolicy`: `PriorFrameContent` samples a snapshot of frame content captured before runtime controls, while `PriorFrameContentAndEarlierRuntimeControls` samples the active target after earlier controls. The current control-style projection assigns `PriorFrameContent` to prepared backdrop plans.

The scene graph and group passes are implemented by [`view_scene.rs`](../../crates/arcweft-render-wgpu/src/view_scene.rs) and [`view_compositor.rs`](../../crates/arcweft-render-wgpu/src/view_compositor.rs). Frame ordering and runtime-control projection are implemented by [`renderer.rs`](../../crates/arcweft-render-wgpu/src/renderer.rs) and [`geometry/control_style.rs`](../../crates/arcweft-render-wgpu/src/geometry/control_style.rs).
