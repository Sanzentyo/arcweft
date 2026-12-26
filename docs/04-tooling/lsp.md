# LSP

## 基本機能

- diagnostics
- hover
- completion
- signature help
- go to definition
- find references
- semantic tokens
- inlay hints
  - semantic type hints are projected only from the exact accepted project
    source and its accepted type-check report; a missing accepted project, a
    foreign URI, or editor bytes that differ from the accepted source yields no
    semantic hint instead of triggering a detached local HIR/type-check pass
  - inferred `let` expressions containing numeric fallback show their stable
    resolved type (`: i32`, `: f64`, `: Vec<i32>`, and so on), including unary,
    binary, and compact-sequence expressions; explicit ascriptions do not get a
    duplicate hint
- code actions
- formatter
- rename
- prepare rename

## DSL固有

- Ref resolution
- Identity navigation and rename consume accepted typed project and source-site
  identities. They do not reconstruct declaration or dialogue identity from raw
  source. Formatting preserves authored `@.suffix` / `@..suffix` / `@...suffix`
  and `@super...` relative IDs.
- 本文に `#` を入力すると `#[名前]` の補完を表示する。敬称を続ける例は
  `#[名前]さん`。通常の文字列と `#raw()` 本文は対象外。
- 下書きの台詞上では、確定したプロジェクト内の仮 ID を一括で明示 ID にする
  リファクタリングを選べる。衝突回避と参照更新の規則は
  [`arcw locale stabilize`](../01-language/localization-dialogue.md#stabilizing-drafts)
  と共通。編集中のソースと解析対象がずれた場合は、その編集案を公開しない。
- `Need` unhandled diagnostics
- naked await in flow diagnostics
- borrow crosses await diagnostics
- Option/Result unhandled diagnostics
- contract hover / counterexample display
- parser preview
- shader diagnostics
- audio cue / signal / BGM completion
- View preview

## Effective presentation context

Style/defaults navigation is based on the effective presentation context at the
cursor position, not only lexical scope. A context may include the selected
project/build profile, module, flow, named scope path, current dialogue line or
content call, configured dialogue options, character, authored dialogue View
style, selected profile dialogue Style, and content-application stack.

The dialogue RichText cascade is:

```text
content application
  -> line options
  -> configured dialogue options
  -> selected character presentation defaults
  -> authored dialogue View style
  -> selected profile dialogue Style
  -> engine defaults
```

Lowering must preserve provenance for each effective setting:

```text
ResolvedSetting {
  path,
  value,
  winner,
  contributions,
}
```

Each contribution records the cascade layer, source kind, assignment operator,
path range, value range, displayed value, whether it is active, and the winning
contribution that shadows it when applicable. Source kinds include Arcweft
source files, project manifests, build profiles, and engine defaults.

LSP features use that shared index:

- hover shows the winning value and cascade contributors for fields such as
  `rich_text.ruby.size`
- go to definition on an effective style field jumps to the winning assignment
  value range; when the winner comes from the profile dialogue Style, the result
  also includes the manifest field that selected that Style
- peek cascade shows shadowed and unset layers
- find all contributors lists declarations and inline spans that can affect the
  field in the current entry profile, including the manifest field that selected
  the contributing dialogue Style
- go to active profile selection jumps to the manifest or build profile that
  selected the dialogue View and Style

Generated or fully elaborated source is also surfaced through diagnostics.
Domain lint names are used in user-authored attributes, while stable numeric
codes are displayed in LSP diagnostics:

```text
AWF0101 style::redundant_decl_identity
AWF0102 identity::decl_binding_mismatch
AWF0103 style::explicit_decl_id
AWF0104 style::generated_surface_form
```

The CLI and LSP share the same severity and source spans for each lint.
Redundant declaration identity is a warning, declaration binding mismatch is
an error, explicit declaration IDs are hints, and generated surface forms are
informational diagnostics.

The server publishes each diagnostic with the URI and version of the analyzed
document. Its labels and notes link to that same URI. The server checks the
source identity and revision of every label and edit before converting byte
ranges to editor positions. Equal byte lengths alone do not identify a revision.

A diagnostic keeps its suggestions in `data.suggestions`. A suggestion with
nonoverlapping edits also produces one `quickfix` action covering the complete
set of edits. Only machine-applicable suggestions are marked as preferred.
A hint without edits stays informational. For example, an unterminated block
comment points back to its opening delimiter and offers to insert `*/` at EOF.

When a client requests `textDocument/codeAction`, the server selects diagnostics
at the caret or in the selected range, including zero-width insertions. It uses
the current analysis even if the request echoes diagnostic data from an older
version. A filter in `context.only` includes the requested kinds and their
descendants. For example, `refactor` includes `refactor.rewrite`.

Item-level `#[generated]` / `#[allow(...)]` and source-level
`#![generated(...)]` / `#![allow(...)]` use the same lint policy as CLI checks
and formatter expansion. A lint selector is resolved in the lint registry.
It does not create an unknown-symbol diagnostic. The same policy applies to
proof declarations. Their explicit
identity and outer attributes are retained by the typed syntax projection, so
`proof @proof.name name(...)` is warned as redundant while
`#[generated] proof @proof.name name(...)` is reported only as a generated
surface.

## Custom requests

The current stdio session dispatches `arcweft/replCommand` through an optional
`LspReplCommandExecutor`. It uses the same REPL command parameters as
[`arcweft.repl.command`](cli.md#agent-observation). The outer LSP request
ID correlates the transport response. The nested `command_id` identifies
the dispatched command. The result mirrors the visible command diagnostics
at the top level. Setting `include_diagnostics` to `false` leaves both lists
empty and preserves `is_error` and the command status. Without an executor,
the command reports `host_unavailable` when diagnostics are enabled.

## Agent-oriented JSON

CLI と LSP は `arcweft-verify` の診断を共有する。`pending.arcw` に
`proof pending() requires true = ()` と末尾の LF を保存したとき、
`arcw verify pending.arcw --json` が返す診断のうち、次の項目が
検証対象とソース上の位置を表す。

```json
{
  "id": "verify.pending.proof.pending.body",
  "source": {
    "source": {
      "id": "arcweft-project://pending/pending.arcw",
      "revision": "9c67bf646eae6c682bd1a13235fb19d69ab00164920bf19faac9878227c8e151",
      "source_len": 35
    },
    "start": 0,
    "end": 34
  },
  "obligation": "proof.pending.body"
}
```

`start` と `end` は UTF-8 の半開バイト範囲を表す。上の宣言は
`0..34` で、末尾の改行を含まない。証明のひな型を追加する操作の
`source_edit.span` は同じ文書の `35..35` を指す。
`arcweft-source` の `SourceCoordinate` は読み込み時に範囲の順序と
文書長を検査する。文書 ID、改訂、バイト長と両端の文字境界を照合して
初めて、その文書の `SourceSpan` を取得できる。

`arcweft-verify-lsp` converts resolved verifier diagnostics and actions into
`lsp-types` values. Both entry points require a position mapper. A stale or
invalid diagnostic is omitted together with its actions. If only an edit is
invalid, the helper skips that action, including any command attached to it.
Independent commands on the same diagnostic remain available.

`arcweft-lsp` is the transport crate. It uses `lsp-server` with synchronous stdio
transport and keeps the language-server session, FULL text-document cache,
client capability negotiation, publish-diagnostics notifications, and request
dispatch outside the verifier helper. Document sync is
`TextDocumentSyncKind::FULL`.

The transport supplies a source-aware `LineIndex` through
`LspPositionMapper` for both diagnostics and edits. The server selects UTF-8
when advertised, then UTF-32, with UTF-16 as the default. CR, LF and CRLF
each count as one line break. The client applies a `WorkspaceEdit` to the
matching document snapshot. The server does not offer RichText rewrites
or generic workspace commands. Verifier host commands are typed action
payloads for an owning client integration.

Adapter completions, hover, and signature help are also Sans I/O. The LSP helper
consumes an already-resolved adapter manifest containing standard adapter facts,
project-local adapter manifests, and any profile-selected `arcweft-rust-abi`
metadata. It exposes manifest symbols, receiver methods, free functions, effect
capabilities, host calls, tooling docs, Rust exports, and Rust ADT names from the
same data source. Rust ADT display uses `arcweft-rust-abi` metadata formatting,
so struct fields, enum variants, newtype inners, and nested `Vec` / `Option` /
`Result` / tuple references are visible in completion detail and hover without
the LSP parsing Rust source, querying rust-analyzer, or running Cargo by itself.
An exported type uses its accepted, dot-separated Arcweft path for
completion and hover lookup. For example, a package mounted as `quest`
can expose `quest.PlayerStats`. The Rust path and package ID remain
available as provenance. The adapter and Rust ABI render primitive type
names with the language spellings, including `Unit`, `bool`, `char`,
`f16`, `bf16` and `f128`.

Borrowed Rust references are not exported through this metadata surface: the
Rust ABI macros reject borrowed function parameters, borrowed return values, and
borrowed ADT fields before metadata is generated.
Transport code refreshes metadata when the selected profile, metadata JSON,
adapter manifest, or Cargo build output changes, and can continue showing the
last valid metadata while reporting stale or missing metadata.

Character metadata follows character resources reached by the selected profile's
content roots. Project topology loads each corresponding `.awchar` manifest and
its layer payloads, validates the package, and projects the typed manifest into
the profile's `CharacterCatalog`. Completion and hover use that catalog for
character, look, part, and variant metadata; hover includes source-layer names
when present.
Missing or invalid package data is reported through typed
`profile.character_manifest.*` and `profile.character_layer_payload.*`
diagnostics; it does not create a fallback character catalog.

The stdio transport resolves project metadata from `arcw.toml` near each opened
document and caches the resolved profile per document URI. On `didOpen` and
`didSave` it refreshes that document's selected launch profile, admits its
selected generated external-module metadata, projects accepted exports into
the selected adapter, and publishes profile diagnostics together with source
diagnostics. `workspace/didChangeWatchedFiles` and
`workspace/didChangeConfiguration` refresh metadata for all open documents, so
adapter manifest and Rust ABI changes become visible to completion, hover, and
signature help without restarting the server. File reads and URI-to-path
conversion stay in `arcweft-lsp`; `arcweft-verify-lsp` continues to receive only
typed adapter/runtime facts. Profile diagnostics carry the profile id and a
profile-relative resource label, never host absolute paths. Missing and invalid
external-module metadata are reported as
`profile.external_module_metadata.read` and
`profile.external_module_metadata.parse`, and watched-file/configuration
notifications refresh selected metadata for every open document. An accepted
generated module is a declared profile surface, not proof that the selected
runner implements its host calls; conformance diagnostics compare the projected
adapter view against the runner capability preset.

Source diagnostics use the same profile-aware semantic pipeline as CLI checks:
syntax parse, HIR lowering, HIR reference resolution, typecheck readiness,
profile-selected adapter/Rust ABI type analysis, and then verifier diagnostics
with the same `TypeCheckEnv`. Later phases are skipped when an earlier phase
fails, so LSP diagnostics do not report verifier obligations for source that
has not passed profile-aware type checking.

The open revision contributes its grammar diagnostics once. Project analysis
supplies the other source diagnostics. Each edit in `data.suggestions` uses
the same document revision and negotiated position encoding as its primary
range. A stale label or edit invalidates the projection.
Undo may restore identical text after the grammar snapshot has changed.
The session rebuilds from current overlays when the previous parse is stale.
Publication still checks the document version and exact syntax snapshot.
A syntax rejection during project discovery retains the bounded prefix of
original diagnostics and a separate count of omitted diagnostics.

Final call facts own callable diagnostics. A rejected, ambiguous or
non-callable outcome retains an error at its exact HIR call source and
grants no result type or execution plan. The compiler projects that same
diagnostic before verification and runtime lowering; CLI and LSP consume the
shared source diagnostic. Signature queries project diagnostics from the same
available semantic facts. Discarded candidate probes do not publish their own
diagnostic rows. Source, cancellation, resource and invariant failures retain
their owning failure disposition instead of becoming a viable call.

When a type fails to resolve, the compiler retains the nominal resolver's
diagnostics, including the type arguments and related declaration locations.
This applies to a type used as the receiver of an associated call. An
invalid type stops analysis before candidate selection. A missing callable
declaration also keeps its own source diagnostic.

A callee that has already produced a checked value keeps its own source
coordinates when a later invocation fails. For example, if `sum(1i64)` returns
a function, `sum(1i64)(true)` can report a type error on the second application
while retaining the first application's result. This also applies to a
receiver obtained from a call. Rejected contextual arguments, including
unselected callback bodies, gain no independent execution plan.

The accepted project owns one compiler phase lease. A completed
`ProjectAnalysisLease` retains the exact HIR/source/symbol ancestor, registered
world, assertion profile, final semantic report and semantic index. A compiled
project owns that same lease together with verification and runtime products.
The compiler retains the latest fully constructed phase on an error: analysis
construction failure provides only HIR, while a rejected call or a later
verification/lowering failure can retain completed analysis. Partial reports
are not published. Failed compilations do not flush persistent compile stores.

Signature help and semantic-only hover, inlay, navigation and reference
features consume the retained analysis without requiring an executable. They
still require exact accepted source, URI, module and profile identities.
Signature caches and in-flight responses remain bound to that accepted
generation; an edit invalidates old responses even when both generations have
completed analysis. Verifier diagnostics require the compiled phase.

The active parameter is a coordinate in the displayed signature. For a
selected call it comes from the checked argument mapping. For an ambiguous
or rejected call, signature help applies the same binding rules to the
argument prefix through the cursor, within the query budget. Named arguments,
implicit receivers, partial application and later parameter groups therefore
use their declared positions. An extra argument or a spread covering several
parameters has no unique active parameter. Help can still show the signature
and the original diagnostics. Parameter label offsets use UTF-16 code units
even when document positions use UTF-8.

File URIs encode path data, including spaces, literal percent signs, query
delimiters and fragment delimiters. Decoding requires valid UTF-8. Drive
and UNC paths use their client URI form, including paths received from the
Windows filesystem with an extended-length prefix.

Type-argument hover and Rust nominal navigation use accepted type-resolution
nodes, including nested and explicit type arguments. Their type and alias
information remains available when the node has no runtime value projection.

The transport returns code actions and renames as `documentChanges` when the
client advertises `workspace.workspaceEdit.documentChanges`. Each open document
carries its version so the client can reject a stale edit. Other clients
receive a `changes` map without version numbers. Insertions at the same
position retain their supplied order. The client writes the files.

The helper also exposes adapter requirement diagnostics. The transport or
profile-aware compiler path supplies typed requirements collected from route
planning, runtime host tasks, or effect analysis, such as `http.respond` or
`fs.read_text`. `arcweft-verify-lsp` compares those requirements against the
resolved manifest and reports missing host calls or effect capabilities as
`arcweft-adapter` diagnostics. It does not add parser branches or implicit
fallback bindings for missing adapter features.

When the transport knows the selected runner, it should build an
`ArcweftLspContext` with both the resolved adapter manifest and a
`RuntimeHostCapabilities`:

```rust
let context = ArcweftLspProfileContextBuilder::new(&adapter)
    .with_runner_kind(RuntimeHostRunnerKind::Native)
    .build();
```

The combined helpers `profile_requirement_diagnostics`,
`profile_completions`, and `profile_hover` then expose both surfaces. Adapter
manifest diagnostics still report declarations missing from the selected
profile, while runtime-host diagnostics report declarations that type-check but
cannot be completed by the selected runner. The runtime-host set is a tooling
fact; it does not grant effects, add fallback bindings, or make unsupported
host calls executable.

For profile-level checks, transports can compare adapter manifests against the
selected runner through `RuntimeHostCapabilities::check_adapter_manifest` or the
LSP wrapper `profile_manifest_conformance_diagnostics`. The underlying report is
typed in `arcweft_adapter_context::capabilities`, so LSP, CLI, and CI checks can share the same
host-call conformance rule.

Native and browser runners should use different presets. Native CLI/player
embeddings use `RuntimeHostCapabilities::standard_native()`, which includes
native virtual-file calls, host system information, and internal scheduler
markers. Browser embeddings use `RuntimeHostCapabilities::browser_web()`, which
keeps host system information and internal scheduler markers but excludes native
filesystem calls. If an embedding registers additional concrete host adapters,
it should extend the preset with the implemented adapter manifest:

```rust
let context = ArcweftLspProfileContextBuilder::new(&adapter)
    .with_runner_kind(RuntimeHostRunnerKind::BrowserWeb)
    .with_implemented_adapter_manifest(&custom_web_adapter)
    .build();
```

WebGPU and math acceleration are not treated as host-task capabilities by this
preset. Accelerator backends should add only the adapter manifests they actually
complete through the selected runner.
