# Dialogue Views, Character Styles, and Read-State Hooks

Arcweft presents dialogue through ordinary authored Views. Dialogue contributes
typed reactive data and lifecycle operations; it does not define a separate
presentation entity or renderer element.

Related:

- [Flow-Integrated Scenario Syntax](scenario-surface-syntax.md)
- [Dialogue Character Configuration, Views, Interpolation, and Preload](dialogue-character-methods-and-views.md)
- [Dialogue Content Actions, Ruby, Interpolation, and Line Marks](dialogue-content-actions-ruby-and-interpolation.md)
- [Dialogue Calls, Line Plans, Cancellation, and Scoped Content Blocks](dialogue-calls-scopes-cancellation.md)
- [Character Stage / Sprite / Voice Timeline](../03-presentation/character-stage.md)
- [Hooks and Memoization](hooks-and-memoization.md)

## Standard dialogue View

`DialogueView` is a public nominal record from the standard prelude. Ordinary
type checking and LSP completion, hover, definition, and signature help expose
its fields. The standard contract includes the nested Character projection, rich
content, occurrence and stage identity, reveal state, and typed primary action.

| Field | Type |
| --- | --- |
| `character` | `DialogueCharacter` |
| `character.id` | `CharacterId` |
| `character.display_name` | `String` |
| `content` | `DialogueContent` |
| `occurrence` | `DialogueOccurrenceId` |
| `stage` | `DialogueOccurrenceStage` |
| `reveal` | `DialogueReveal` |
| `primary_action` | `DialogueAction` |
| `read` | `bool` |

The standard library provides the reserved authored View resource
`std.view.dialogue`. Projects cannot redeclare that identity. Its View program
is an ordinary authored resource with the same surface, text, and action nodes
available to project Views. In abbreviated form:

`on_click` is resolved as the standard `ViewValue` modifier with an exact pure
`() -> DialogueAction` callback. The checked modifier identity lowers to the
typed activation event; compiler and runtime consumers do not recover its role
from the member spelling.

```arcw design
pub view StandardDialogueShape(dialogue: DialogueView) {
    Panel(x = 57.6px, y = 460.8px, width = 1164.8px, height = 201.6px) {
        Text(dialogue.character.display_name)
            .x(28px).y(20px)
            .width(1108.8px).height(28px)
        RichText(dialogue.content)
            .x(28px).y(58px)
            .width(1108.8px).height(125.6px)
        Button("", x = 0px, y = 0px,
                   width = 1164.8px, height = 201.6px)
            .on_click { dialogue.primary_action }
    }
}
```

When a project does not select a View, normal linking selects
`std.view.dialogue`.
There is no runtime-created fallback panel.
In the authored examples, the positioned Panel supplies the containing block
for its positioned children. Their offsets are measured from the Panel.

Logical page behavior remains dialogue behavior. `[p]` waits and closes the
current logical page; `[l]` waits while retaining it. A View may animate a page
transition, but cannot change those semantics or the line-release rule.

## Dialogue backlog

The Native and Web players provide a **Backlog** control and the **F2**
shortcut. The shared player presents history in occurrence order with the
speaker, revealed text, and ruby whose entire base has been revealed. Text
already shown stays in the history after a page clear. An advanced page can
leave a gap where its unrevealed text was skipped.

Opening the backlog suspends the session clock and routes input to the
backlog controls. Closing it resumes the same dialogue occurrence, stage,
and elapsed reveal time. The player renders the history with the shared View
and text renderer. Backlog rows are inert display data.

The runtime driver derives history for live occurrences from retained dialogue
state. On clear, replacement, or abandonment, it keeps the exposed display
data in the version 1 session snapshot. This archive retains at most 256
retired occurrences and 4 MiB of display data and range metadata, keeping the
newest entries within those bounds. Restoring a session restores its history
and opens the player with the backlog closed.

## Project default

A project normally declares reusable style separately from structure:

```arcw design
pub style main_dialogue {
    .main_dialogue {
        font_family = text("Noto Sans JP")
        color = rgba(247, 232, 255, 255)
        font_size = 30px
    }
}

pub view MainDialogue(dialogue: DialogueView) {
    Panel(x = 57.6px, y = 460.8px, width = 1164.8px, height = 201.6px,
          part = main_dialogue) {
        Text(dialogue.character.display_name)
            .x(28px).y(20px)
            .width(1108.8px).height(28px)
        RichText(dialogue.content)
            .x(28px).y(58px)
            .width(1108.8px).height(125.6px)
            .style(@style.main_dialogue)
        Button("", x = 0px, y = 0px,
                   width = 1164.8px, height = 201.6px)
            .on_click { dialogue.primary_action }
    }
}
```

The matching launch or project manifest owns the base dialogue presentation:

```toml
[profiles.game.dialogue]
view = "view.main_dialogue"
style = "style.main_dialogue"

[profiles.game.dialogue.inline-failure]
kind = "fail_line"
```

The profile's View is validated as a typed View identity; the optional Style is
validated as a typed Style identity. Stream-producing capabilities do not
nominate a project-wide dialogue default.

## Selecting another View

The `view` line option selects another authored resource without changing the
dialogue content model:

```arcw design
pub view SideNote(dialogue: DialogueView) {
    Panel {
        RichText(dialogue.content)
            .style(@style.side_note)
    }
}

narrator(view=@view.SideNote)[
    右側の注釈Viewに出る。[p]
]
```

Configured dialogue values carry the same typed option:

```arcw fragment portrait
let side_alice = alice(view=@view.SideNote, voice=auto)
side_alice: こちらから話すね。[p]
```

The authored resource is a `DialogueViewDefinition`. Each persistent runtime
fiber owns a dialogue target with a `DialoguePresentationId`. The active
occurrence selects the target's View definition and owns a persistent
`ViewMountId`. A later occurrence in that target retires the previous mount and
its routes while retaining the dialogue history. Separate targets retain
independent View locals, focus, reveal, and Fx state even when they use the same
definition.
Dialogue append, replace, clear, wait, and advance are runtime lifecycle
operations on the captured presentation/mount; they are not methods on a
presentation entity.

Element `x`, `y`, `width`, and `height` arguments or modifiers are authored View
layout constraints. Dynamic dialogue content is laid out inside those retained
bounds; it does not fall back to generic one-line text bounds. The same root
surface union defines rendering, content avoidance, hit/accessibility geometry,
Agent observation, and selected capture.

## Custom dialogue input model

Projects may assign the standard role to an ordinary nominal record:

```arcw module
#[dialogue_view]
pub struct PhoneDialogueView {
    character: DialogueCharacter
    content: DialogueContent
    occurrence: DialogueOccurrenceId
    stage: DialogueOccurrenceStage
    reveal: DialogueReveal
    primary_action: DialogueAction
    read: bool
}
```

The compiler requires exactly these seven root fields with the listed types. The
nested Character projection follows the [Character-owned contract](character-dialogue.md#view-projection). Additional
project data belongs in another ordinary View parameter because the dialogue
runtime does not supply arbitrary projections. A role declaration does not
create another View grammar or bypass nominal type checking. The View signature
uses the custom type normally.

## Character styles and cascade

Character declarations own identity/display. Dialogue typography and read-state
style are supplied by the selected presentation Style/profile:

```arcw module
pub character alice {
    display = "Alice"
}

pub style alice_dialogue {
    .dialogue_content {
        color = rgba(247, 232, 255, 255)
    }
}
```

The effective cascade is:

```text
content application
  -> line options
  -> configured dialogue options
   -> selected character presentation defaults
  -> authored View style
  -> selected profile dialogue Style
  -> standard defaults
```

## Read-state presentation

The standard View exposes `dialogue.read: bool`. An accepted advance of the last page records the explicit line ID. See [read state](localization-dialogue.md#read-state) for draft lines, persistence and earlier page advances.

The following design example describes a wider hook context.

```arcw design
pub struct DialogueHookCtx {
    line: DialogueLineInfo
    character: CharacterInfo
    view_mount: DialogueViewMount
    locale: Locale
    read_state: ReadState
    content: RichText
    style: TextStyle
    voice: Option<VoiceCue>
    state_hash: StateHash
}
```

Character-local style policy may refine the same presentation. Per-line
behavior remains in the line plan or in the selected View's own interaction
surface.

## Agent observation

Agent observation exposes the persistent View mount, dialogue occurrence,
speaker, line and text keys, display stage, logical page, visible range, full
rich content, prepared geometry, reveal cursor, actionable wait, read state,
hooks, and pending voice cue. Geometry comes from the same prepared View text
used for rendering, hit testing, accessibility, and capture.
