# Modern Feedback View

The sample opens on a glass menu with **Start feedback** and **How it works**.
Tab moves between controls and Enter activates the focused button. Use **Back
to menu** from help. After submitting feedback, advance the confirmation
dialogue to reveal the return button. Check, bundle, execution, and capture
acceptance are tracked in the [current status](../../docs/implementation/current-status.md).

Select **Backlog** or press **F2** from the menu or during the story to read
dialogue already shown. Scroll through the current page and use **Earlier** or
**Later** for other pages. **Close**, **Escape**, and **F2** return to the story
at the same dialogue position.

It demonstrates:

- an ordinary `glass_bg()` factory returning an owned `Handle<ImageSurface>`
  for the project-authored background image;
- `pub style modern_feedback_panel` with tokens, element selectors, hover,
  active, disabled, focus_visible states, translucent fills, `box_shadow`, and
  style-authored control depth. The fields and buttons use the shared GPU
  `backdrop_filter` with `blur` and `refraction`; the rim reflects the pointer
  as it moves within the control;
- one named-sheet application on each panel, with heading and caption sheets
  applied to the original Text nodes;
- `ModernFeedbackNamePanel()` and `ModernFeedbackBriefPanel()` with `Panel`,
  `Column`, `Row`, `Text`, `TextField`, `TextArea`, and player-rendered `Button` actions;
- retained local `String` state for `TextField` and `TextArea`, with original
  targets, labels, placeholders, IME hints, and `feedback.*` Action payloads;
- explicit `mount(ModernFeedbackNamePanel())` and `mount(ModernFeedbackBriefPanel())`
  scope-owned mounting from the flow, so the view declaration is reusable and does not
  display by declaration alone;
- scoped menus that wait for `feedback.select_menu` and `feedback.return_to_menu`
  and retire their controls on navigation;
- a flow that waits for `feedback.submit_name` and `feedback.submit_brief`,
  preserves both empty and nonempty branches, and returns to the main menu on
  the user's action. Advancing the confirmation clears its dialogue text and
  retires its scoped glass surface before the menu opens.

## Check

```bash
cargo run -p arcweft-cli -- check --manifest-path samples/modern-feedback-view/arcw.toml
```

## Bundle

```bash
cargo run -p arcweft-cli -- bundle \
  --manifest-path samples/modern-feedback-view/arcw.toml --profile main \
  --output target/arcweft/modern-feedback-view.awfb
```

## Native

```bash
cargo run -p arcweft-cli --all-features -- run --runner native --manifest-path samples/modern-feedback-view/arcw.toml \
  --text-input-trace-out target/modern-feedback-view/text-input-trace.json
```

The visible buttons are Arcweft player-rendered action buttons. They should not
be replaced by DOM or native platform widgets.

The profile manifest owns the 1280 x 720 viewport. The flow does not repeat
that profile setting as an untyped runtime effect.

## Record a video from the CLI

Build the [Web player](../../web/README.md) into `web/pkg`, install its Playwright
dependencies with `npm ci --prefix web`, and make Chrome and FFmpeg available.
From the repository root, run:

```bash
node web/tools/record-player.mjs \
  --bundle web/modern-feedback-view.awfb \
  --plan samples/modern-feedback-view/recording.json \
  --out target/modern-feedback-recording --fps 24
```

The output directory must be new. Use `--ffmpeg /path/to/ffmpeg` if FFmpeg is
outside `PATH`. Use the AWFB built above as `--bundle` to record local Source edits.
The recorder sends the recipe's pointer and keyboard actions to one session
of the Arcweft WebGPU player. It writes `frame-00000.png` onward, `preview.mp4`,
and frame checkpoints with logical ticks and rendered text in `capture.json`.
The MP4 is a screen recording without an audio track.

In `recording.json`, each clip specifies its frame count and actions. `move`
interpolates from `from` to `to` across the clip. `click` uses `at` or the
control's center. Both use fractional `[x, y]` positions relative to the
rendered target. `down`, `up`, `key`, and `type` run on the first frame.
`seek` advances up to `max_presses` times to reach a control. `expect_text`
checks the rendered text at the start of the clip. `expect_no_text` verifies the
absence of text from a previous screen at the same point.
`expect_image` checks the image identity and opacity in the prepared frame.

## Assets

`assets/bg/glass_lights.png` was made for this sample with ImageGen. The prompt
called for a wide studio photograph of folded optical glass in charcoal,
cobalt and lavender, with dimmer space behind the controls and dialogue.
It is distributed with the sample.
