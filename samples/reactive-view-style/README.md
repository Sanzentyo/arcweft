# Reactive View Style Sample

This sample keeps two things together in the compiled `.arcw` source:

- an Arcweft `.arcw` scene with interactive choices that can be hovered and pressed through the current shared renderer path;
- compiler-owned native Style sheets with typed View application references.

Run the local sample fixture from the repository root:

```bash
just reactive-view-style-sample
```

The command writes:

- `web/local/reactive-view-style.awfb`

The AWFB bundle compiles its View program and Style resources from
`src/main.arcw`. It does not load loose View, Style, text, input, or theme
sidecars, so the sample exercises the same compiler-owned product used by
project builds.

The View root carries ordered native sheet references. Rules select the root,
content, action, and interaction states through typed element and `.part(...)`
identities. Tokens and declarations stay owned by the sheet that is applied to
the View scope.

Hover or focus **Continue** to see the interaction styles. The **Unavailable**
control shows the disabled style and leaves the dialogue open. Continue opens
the three narrative choices.
