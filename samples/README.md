# Arcweft samples

This directory contains structured sample Arcweft projects. Each sample is
kept separate from `docs/examples/`: design examples live in `docs/`, while
these directories are project-shaped fixtures that can be copied, checked, and
run with `arcw`.

## Samples

- [first-letter](first-letter/README.md) is the playable Japanese starter used by
  `arcw new`. It needs no generated assets.
- [float-formats.arcw](float-formats.arcw) compares the rounding of one
  decimal in `f16` and `bf16`. It then sums a `Vec<f128>` and checks the
  least significant bit of the result.
  Run `arcw run samples/float-formats.arcw --entry entry.main --runner headless --mode drain --steps 256`
  and expect the flow to return `true`.
- [modern-feedback-view](modern-feedback-view/README.md) provides an interactive
  menu with keyboard navigation and a feedback confirmation dialogue.
- [reactive-view-style](reactive-view-style/README.md) combines retained scene
  choices with typed Style sheets.
- [unified-text-visual-parity](unified-text-visual-parity/README.md) uses a
  project font to check dialogue, text layout and presentation effects.
- [focus-navigation-controller-dsl](focus-navigation-controller-dsl/README.md)
  demonstrates editable text, disabled controls and action delivery.
- [zundamon-awchar](zundamon-awchar/src/main.arcw) uses the included Character
  package for two looks. [zundamon-stand-switch](zundamon-stand-switch/README.md)
  requires a local PSD preparation step and has a separate integration test.
- [visual-novel-mini](visual-novel-mini/README.md) - a small narrative project
  with game, CLI, server, test, and bench entry examples.
- [image-animation.arcw](image-animation.arcw) has separate entry points for
  static images, animated GIF and WebP, sprite overlays, clipping and alignment.
- [rich-text-effects-animation](rich-text-effects-animation/src/main.arcw)
  uses a custom dialogue panel for animated rich text.
- [rich-text-showcase](rich-text-showcase/README.md) - rich-text rendering
  showcase with Windows fonts, vertical snippets, canonical nested typography
  defaults, authored dialogue-View styles, configured dialogue overrides, and line ruby
  overrides for Agent observe provenance checks.
- [rich-text-full-grammar.arcw](rich-text-full-grammar.arcw) - broad
  rich-text grammar sample covering ruby forms, interpolation, control actions,
  recognized dot selectors, explicit content-call families, family-relative dialogue
  defaults, and line option overrides.
- [rich-text-fx.arcw](rich-text-fx.arcw) - typed reusable presentation Fx with
  required/default named parameters, ordered composition, View `.fx(...)`, and
  dialogue `#fx(...)[...]` application.
- [native-style-parity](native-style-parity/README.md) - image-free Web/native
  renderer parity sample for typed native Style and choice rendering.
- [native-style-layout-coverage](native-style-layout-coverage/README.md) -
  retained View layout and native Style application coverage sample.
- [vertical-writing-style](vertical-writing-style/README.md) - an authored
  dialogue View and `pub style` sample with visible vertical-rl/vertical-lr,
  ruby, text-combine-upright, and loose/strict JLREQ output.
- [native-text-input](native-text-input/README.md) - native player IME sample
  with text controls declared in Arcweft DSL and styled by retained View style
  resources.
- [text-submit-flow](text-submit-flow/README.md) - DSL-authored text input
  submit sample that waits for Enter/IME send and branches on submitted text
  length.
- [function-curried-call-groups](function-curried-call-groups/README.md) -
  pure function sample showing `f(a, b)(c)` and `f(a)(b)(c, d)` call groups
  without flattening.
- [rich-text-windows-fonts.arcw](rich-text-windows-fonts.arcw) - Windows
  default font comparison sample using an authored presentation Style
  typography for horizontal, mixed, and vertical text.

## Desktop adapter examples

Run these as direct sources with the native CLI. Direct sources load the standard
desktop adapters. A restricted launch profile must explicitly provide the required
capabilities. The two window examples require a native player that owns the window.

```bash
arcw check samples/desktop-capabilities.arcw
arcw run samples/desktop-capabilities.arcw --runner headless --entry entry.main
arcw run samples/desktop-owned-window-demo.arcw --runner native --entry entry.main
arcw run samples/desktop-owned-window-close.arcw --runner native --entry entry.main
```

The last two commands change or close the sample's window. `await` obtains a
`Result<String, DesktopPlatformError>` for platform queries and a
`Result<String, DesktopError>` for owned-window operations. The examples handle `.Ok` and
`.Err` locally with `match`. Use `try await` to propagate a compatible error
when the surrounding callable has a Result boundary.
