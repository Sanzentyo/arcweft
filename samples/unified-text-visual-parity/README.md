# Unified Text Visual Parity

This sample is the deterministic project-font fixture for unified Text,
authored dialogue View, Fx, and capture. Five sequential dialogue pages cover:

- vertical-rl UAX #50 punctuation, text-combine-upright, and sideways Latin;
- vertical-lr ruby-under, inter-character ruby, text-combine-upright, and
  sideways Latin;
- loose and strict JLREQ composition of the same closing/opening pair at 34px
  in the same 125.6px vertical measure; and
- a source-defined glyph transform plus a delayed typewriter reveal at fixed
  logical times.

The four vertical pages use 34 px glyphs in a 125.6 px measure. This leaves
the sideways letters and their following punctuation visible. The
`vertical-lr` page uses `column_gap=28px` to fit two 17 px ruby tracks
between columns, one for each of the adjacent bases.

`pub style unified_text_panel` declares the text-style contribution.
`pub view UnifiedTextPanel(dialogue: DialogueView)` explicitly places the
speaker and rich dialogue content, and `arcw.toml` selects it for the main
launch profile. The selected presentation Style owns the shared ruby defaults.
Dialogue has no separate presentation entity or renderer path: every active
target is a persistent authored View mount using the ordinary prepared-text
batch and `ViewPrimitive::Text` path.

Run `just unified-text-visual-parity` to build the bundle and collect the
Native/headless offscreen and WebGPU parity packet under
`target/unified-text-visual-parity/`. The command never overwrites a checked-in
native-system-font golden. The recipe builds the Web player with Cargo's
release profile for the timed captures.

The harness stops the runtime clock at each target page's activation tick and
then advances the same 16 ms logical quanta on Native and Web. The final
verifier requires pixel-exact cross-backend frames, distinct loose/strict JLREQ
images, moving source-defined Fx, and ink from the newly revealed glyph on both
backends. It also checks the color, mask, and object-ID attachments for
representative dialogue-View content.
