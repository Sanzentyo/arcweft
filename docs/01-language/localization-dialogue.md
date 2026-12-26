# Localization for Dialogue, Voice, and Text Keys

Write Japanese directly in `.arcw` source. Use explicit line IDs before translation, recording or durable read tracking.

Related:

- [Flow-Integrated Scenario Syntax](scenario-surface-syntax.md)
- [Dialogue Content Actions, Ruby, Interpolation, and Line Marks](dialogue-content-actions-ruby-and-interpolation.md)
- [Dialogue Line Manifest](../schemas/dialogue-line-manifest.md)
- [Localization Catalog](../schemas/localization-catalog.md)

---

## Source locale policy

```toml
# arcw.toml
[locale]
source = "ja-JP"
default = "ja-JP"
fallback = ["ja-JP"]
```

Meaning:

```text
source = "ja-JP"
  Text written directly in .arcw is Japanese source text.

default = "ja-JP"
  The project default runtime locale is Japanese.

fallback = ["ja-JP"]
  Resource lookup tries these locales in order. Entries must be unique; the
  default locale is allowed in this list. At most 16 fallback locales are
  accepted.
```

If the `[locale]` table is absent, source and default locales are both `ja-JP`
and the fallback list is empty. An omitted `source` or `default` uses the same
canonical `ja-JP` value. Locale tags must already use Arcweft's canonical
spelling.

The root table accepts only `source`, `default`, and `fallback`. Locale
extraction settings such as `[locale.extraction]` are not part of the accepted
manifest shape yet; they are rejected as unknown nested tables rather than
silently retained as inert configuration.

---

## Stable line identities

A draft may omit the line ID. This is useful during composition.

```arcw module
pub character alice { display = "アリス" }
entry cli @entry.main { goto @flow.opening }
flow opening() {
    let 名前 = "光"
    alice: #[名前]さん、おはよう。[p]
    alice(id=@.dawn): 今日も晴れだね。[p]
}
```

| Row | Line ID | Derived text key | Durable |
| --- | --- | --- | --- |
| First | `say.flow.opening.001` | `text.flow.opening.001` | No |
| Second | `say.flow.opening.dawn` | `text.flow.opening.dawn` | Yes |

The compiler numbers **only omitted IDs**, starting at 001 per owner and
named-scope path. Inserting another draft before the first line can change its
number. No registry assigns slots behind the scenes. A generated ID identifies
a line in the current build only.

The owner of a relative ID is the complete Flow identity, including its
`flow` family. Inside a named `scope rain`, `@.dawn` resolves to
`say.flow.opening.rain.dawn`. A callable uses its package, module, declaration
owner and name, prefixed with `say.fn`. The speaker never participates in
either prefix. Two speakers using the same relative ID in the same scope
collide. Use distinct suffixes even if they say exactly the same thing.

Use an absolute ID, such as `id=@say.story.dawn`, to preserve the identity
across owner or scope moves. Its derived key is `text.story.dawn`. An explicit
`text_key=@text.chapter.sunrise` names the translation unit independently.
See [ID resolution](ids-and-references.md#相対-id-と名前付き-scope).

## Stabilizing drafts

```sh
arcw locale stabilize story.arcw --json
arcw locale stabilize story.arcw --write
arcw locale stabilize --manifest-path arcw.toml --profile main --write
```

The preview lists every proposed replacement. The editor offers the same
project-wide action from a draft line. The operation assigns absolute IDs,
reserves existing IDs and text keys before allocating new ones, and updates
resolved references. For example, in the source above the first line becomes
`alice(id = @say.flow.opening.line_001): #[名前]さん、おはよう。[p]`.
The second line retains its explicit relative ID. If a prefix cannot fit the
portable ID limit, allocation uses the top-level `say` namespace.

The CLI rechecks the entire proposed source set in memory. It checks each file
against the original revision before replacing it and attempts to restore
already written files if a subsequent write fails. Repeating the command
without new drafts produces no edits. The formatter never allocates IDs.

## Translation export

```sh
arcw locale export story.arcw --json --out before.json
arcw locale export story.arcw --baseline before.json --json
arcw locale export --manifest-path arcw.toml --profile main --format csv --out source.csv
```

The default JSON format is a schema 1 source inventory. CSV has one record
per accepted line. Use a new output path for each export. Omitting `--out`
writes to stdout. The exporter includes unused Flow and callable bodies as well
as executable ones. It extracts dialogue, with its authored markup intact.
Choice labels and View labels have separate owners.

| Field | Meaning |
| --- | --- |
| `line_id`, `id_origin` | Accepted narrative identity and how it was selected |
| `text_key`, `text_key_origin` | Explicit or derived translation unit |
| `speaker` | Exact public Character ID, or null for a dynamic speaker |
| `voice_location` | Source owner and recording slot, independent of the text key |
| `automatic_voice` | Logical automatic recording ID when statically known |
| `source`, `start`, `end` | Source document ID and half-open UTF-8 byte range of the body |
| `text`, `text_hash` | Source atoms and their BLAKE3 digest, preserving markup and excluding formatting margins |
| `text_changed`, `voice_review` | Differences from a successful JSON baseline for the same line |

A duplicate line identity fails project analysis. Export also rejects every
draft (`locale.provisional_id`), repeated translation key
(`locale.duplicate_key`), and key assigned to another line in the supplied
baseline (`locale.reassigned_key`). With `--json` the rejected inventory names
the affected rows and previous owners. No output file is published on
rejection. Without a baseline the exporter can check the current project
only. Equal text hashes on different lines are valid.

## Voice per locale

For `alice(id=@.dawn)` in the root Flow `opening` the automatic voice location
is `opening.dawn`. The logical recording is `voice.alice.opening.dawn`.
The catalog chooses the locale-specific asset. See
[audio resource selection](../03-presentation/audio.md#voice-resource-loading).
A relative suffix, absolute terminal segment or draft ordinal supplies the
slot. Moving a line can change the recording location even when the line has
an absolute ID. Changing speaker, source body or recording location sets
`voice_review` in a comparison export. The automatic ID describes the default
lookup, without guaranteeing that a recording exists.

## Read state

The bundle retains the source ID origin. An accepted advance of the final
page marks a stable line as read. Completing reveal, advancing an intermediate
page, abandoning the line or submitting an obsolete action leaves that marker
unchanged. Draft ordinals never enter the read history. A session save retains
the markers, and restore verifies them against the executable catalog.
The dialogue View receives `dialogue.read` as a boolean.

## Translation workflow design examples

The following examples describe future translator input and review formats.
The current CLI exports the source inventory above. It does not import these
formats or execute translator-provided code.

### CSV localization

These proposed target sheets add translation columns to the source data.

#### Long CSV, recommended

```csv
key,locale,speaker,source_text,target_text,status,source_hash,voice,context,notes
text.flow.opening.line_001,en-US,character.alice,おはよう。,Good morning.,translated,b3:91a2...,voice.alice.opening.line_001,flow.opening,
text.flow.opening.line_002,en-US,character.alice,"今日は少しだけ、|[変な夢](へんなゆめ)を見たんだ。",I had a strange dream today.,draft,b3:f8c0...,voice.alice.opening.line_002,flow.opening,
text.choice.opening.listen,en-US,,聞いてみる,Ask her about it,translated,b3:12cd...,,choice.opening.first,
```

#### Wide CSV, optional

```csv
key,speaker,ja-JP,en-US,zh-CN,status,source_hash,context,notes
text.flow.opening.line_001,character.alice,おはよう。,Good morning.,早上好。,translated,b3:91a2...,flow.opening,
text.flow.opening.line_002,character.alice,"今日は少しだけ、|[変な夢](へんなゆめ)を見たんだ。",I had a strange dream today.,今天我做了一个奇怪的梦。,draft,b3:f8c0...,flow.opening,
```

Recommended policy:

```text
standard import/export: long CSV
small manual review: wide CSV
structured rich text / voice / notes: .arcwloc
```

---

### `.arcwloc` localization file

CSV is intentionally simple. `.arcwloc` is used for structured localization metadata.

```arcw design
locale en-US from ja-JP {
    line text.flow.opening.line_001 {
        speaker = @character.alice
        source = "おはよう。"
        text = "Good morning."
        status = translated
        source_hash = "b3:91a2..."
        voice = @voice.alice.opening.line_001
        context = @flow.opening
    }

    line text.flow.opening.line_002 {
        speaker = @character.alice
        source = rich "今日は少しだけ、|[変な夢](へんなゆめ)を見たんだ。"
        text = "I had a strange dream today."
        status = draft
        source_hash = "b3:f8c0..."
        voice = @voice.alice.opening.line_002

        notes {
            translator = "Keep this line slightly ominous."
            max_chars = 80
        }
    }

    line text.choice.opening.listen {
        source = "聞いてみる"
        text = "Ask her about it"
        status = translated
        context = @choice.opening.first
    }
}
```

---

### Rich text actions and translations

Japanese source may contain ruby and point actions:

```arcw fragment dialogue
alice: 今日は少しだけ、|[変な夢](へんなゆめ)を見たんだ。[p]
```

A translator sheet could carry both plain text and rich text.

```text
source_text      今日は少しだけ、変な夢を見たんだ。
source_rich_text 今日は少しだけ、|[変な夢](へんなゆめ)を見たんだ。[p]
```

Import validation checks:

```text
- placeholders are preserved.
- rich text markup is well-formed.
- ruby syntax is valid if present.
- untrusted locale files cannot add effectful point actions such as [call] or
  [signal].
- p/l/r/w actions appear only if locale policy allows translated control marks.
```

---

### Placeholders and runtime interpolation

Arcweft separates localization placeholders from runtime interpolation.

Runtime interpolation with `#[expr]` is preserved verbatim in the source inventory.

```arcw design
narrator: #[state.player_name]は鍵を手に入れた。[p]
```

A localizable placeholder uses `{name}` and must be supplied by line args or context:

```arcw design
narrator(args={ player_name = state.player_name })[
    {player_name}は鍵を手に入れた。[p]
]
```

Registry metadata:

```toml
text_key = "text.item.key_obtained"
placeholders = [
  { name = "player_name", type = "PlayerName" }
]
```

CSV:

```csv
key,locale,source_text,target_text,placeholders,status,source_hash
text.item.key_obtained,en-US,{player_name}は鍵を手に入れた。,{player_name} got the key.,player_name:PlayerName,translated,b3:...
```

Missing placeholders are errors:

```text
error[LOCALE_PLACEHOLDER_MISSING]:
  translation for text.item.key_obtained is missing placeholder {player_name}
```

Runtime interpolation still requires `DisplayText` or explicit `fmt(...)`:

```arcw fragment dialogue
narrator: スコアは#[fmt(score, style="number", on_error=InlineFailure.fallback("?"))]点です。[p]
```

---

### Stale translation detection

If the Japanese source changes, `source_hash` changes.

```text
registry source_hash: b3:a921...
locale row source_hash: b3:f8c0...
=> translation is stale
```

Diagnostic:

```text
warning[LOCALE_STALE]:
  en-US translation for text.flow.opening.line_002 was translated from an older source.
```

CSV export marks stale rows:

```csv
key,locale,source_text,target_text,status,source_hash
text.flow.opening.line_002,en-US,今日は少しだけ、変な夢を見たんだ。,I had a strange dream today.,stale,b3:a921...
```

---

### Proposed review features

Inlay hints:

```text
alice: おはよう。[l]
       @say.flow.opening.line_001 / text.flow.opening.line_001 / en-US: translated / zh-CN: missing
```

Hover:

```text
text.flow.opening.line_002
source locale: ja-JP
source hash: b3:f8c0...
en-US: draft
zh-CN: missing
voice ja-JP: present
voice en-US: missing
```

Code actions:

```text
- Materialize text ID
- Open locale entry
- Export this flow to CSV
- Generate missing locale rows
- Mark translation stale
- Attach voice file
- Generate TTS placeholder
```

Diagnostics:

```text
- missing translation
- stale translation
- missing placeholder
- invalid rich text markup
- forbidden translated point action
- missing voice for locale
- text too long for its View container
- choice label exceeds layout constraints
```


