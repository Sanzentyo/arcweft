# Audio / Spatial / TTS / BGM

Authored audio resources use a validated `AudioGraph`; runtime-to-host audio
operations use typed `AudioCommandEnvelope` values. Their Rust owners are
[`arcweft-audio-core`](../../crates/arcweft-audio-core/src/graph.rs) and the
[`interaction-model audio contract`](../../crates/arcweft-interaction-model/src/audio.rs).

## 目的

- SE / voice / BGM の通常再生。
- BGM loop、stem、adaptive music、ducking、snapshot mix。
- 立体音響、listener、spatial source。
- 自動読み上げ API。
- BGM 作成 / precompose / procedural cue。
- Agent / test / bench から観測可能。
- native / web 両対応。

## Audio model

`AudioGraph` owns authored assets, buses, effects, and snapshots. Runtime
commands and their deterministic dispatch identity are defined by the shared
interaction model; this chapter does not duplicate their Rust data types.

The optional AWFB `AudioGraph` section encodes the validated graph with the
[version 1 product catalog codec](../../crates/arcweft-bundle/src/resource_codec/product_catalog.rs).
Each graph asset identifies its encoded format and an asset-space virtual file.
The bundle resolves the recorded virtual path through its asset catalog.

## Audio device I/O

Arcweft uses CPAL as the primary low-level audio I/O backend. CPAL is wrapped by `arcweft-audio-device-cpal`, so the DSL never opens devices directly.

```text
Native:
  CPAL -> input/output streams -> Arcweft mixer/capture graph

Web recorded dialogue:
  validated AWFB recording -> bounded PCM decoder -> Web Audio output graph
  actual browser input activates audio when the browser suspends it on startup
```

Microphone input is treated as a capture source and is specified in [Microphone / Camera Capture Devices](capture-devices.md).

## Cue

```arcw
pub cue @cue.se.click from "audio/se/click.ogg" {
    bus = @bus.se
    loudness = -18 LUFS
}

pub cue @cue.voice.alice.001 from "audio/voice/alice/001.ogg" {
    bus = @bus.voice
    character = @character.alice
    transcript = "おはよう。"
    subtitle = @say.opening.greeting
}
```

## Voice resource loading

Place recorded voice files under `audio/voice/` inside the authored asset root.
For example, `audio/voice/alice/001.wav` defines `@voice.alice.001` and is
packaged in the audio graph as `asset.voice.alice.001`. The catalog drops the
file extension, joins path components with dots, lowercases ASCII letters,
and replaces hyphens with underscores. Packaging rejects two recordings that
normalize to the same voice ID. Packaging recognizes the filename extensions
defined by [`AudioFormat`](../../crates/arcweft-audio-core/src/graph.rs).

Dialogue uses one closed `DialogueVoice` policy. `voice=auto` selects the
recording for the checked source owner and slot of the dialogue, using the
resolved character as speaker. `voice=@voice.alice.001` selects an explicit
`Ref<Voice>` through the same policy. The logical ID has no locale. A recording
under `audio/voice/ja-JP/` is a physical `ja-JP` variant. Selection tries the
active locale, the dialogue source locale if supplied, the project source
locale and its declared fallbacks, then the unqualified recording. A missing
automatic recording leaves the line unvoiced. A missing explicit recording
fails selection with the requested voice identity.

If the activation does not acquire a voice lease, the line starts its selected
recording before presentation. It retains playback until the line closes or
playback finishes. If `line.voice_handle()` acquires the lease during activation,
it uses the same recording and owns the playback according to its drop policy.
The player acknowledges start and stop against the issuing line occurrence.
After a cold restore, a fresh output host reissues an unacknowledged command
with the original identity. A start already acknowledged before the save is
not played again. The operating system's playback position is host state.

`voice.load` takes `Ref<Voice>` and returns `Need<Result<AudioHandle, VoiceError>>`.
Awaiting the request requires `asset.read`. The host checks the encoded audio
before returning an `AudioHandle` bound to the bundled asset identity. A missing
recording or one the host cannot decode produces a `VoiceError`.
`line.voice_handle()` returns the line-scoped `VoiceHandle` playback lease. See
[line handles and returns](../01-language/dialogue-line-handles-and-returns.md).

```arcw
let voice_audio = try await voice.load(@voice.alice.001) with:
    pending p:
        scene.show(@scene.loading_voice)
        progress.set(p.ratio)
```

## Mixer / Bus

```arcw
pub audio bus @bus.master { volume = 1.0 }
pub audio bus @bus.bgm parent @bus.master { volume = 0.8 }
pub audio bus @bus.voice parent @bus.master { volume = 1.0 }
pub audio bus @bus.se parent @bus.master { volume = 0.9 }
```

Mixer snapshot:

```arcw
pub mixer snapshot dialogue {
    @bus.bgm.volume = -8db over 300ms
    @bus.voice.volume = 0db
}

pub mixer snapshot normal {
    @bus.bgm.volume = 0db over 600ms
}
```

Ducking:

```arcw
pub ducking voice_over_bgm {
    trigger = @bus.voice
    target = @bus.bgm
    amount = -6db
    attack = 120ms
    release = 500ms
}
```

## BGM 再生

```arcw
pub bgm alice_theme {
    bus = @bus.bgm
    stem @stem.piano from "audio/bgm/alice/piano.ogg"
    stem @stem.strings from "audio/bgm/alice/strings.ogg"

    section @music.intro {
        stems = [@stem.piano]
        loop = 0s..16s
    }

    section @music.main {
        stems = [@stem.piano, @stem.strings]
        loop = 16s..64s
    }

    transition @music.intro -> @music.main {
        quantize = bar
        crossfade = 2bars
    }
}
```

使用:

```arcw
let theme = bgm(@bgm.alice_theme, section = @music.intro, fade_in = 1s)
theme.section(@music.main)
```

## Adaptive music

```arcw
pub music state alice_theme {
    intensity: f32 = 0.0
    danger: bool = false
}

pub adaptive bgm truck_chase {
    stem @stem.base from "audio/bgm/truck/base.ogg"
    stem @stem.drums from "audio/bgm/truck/drums.ogg"
    stem @stem.danger from "audio/bgm/truck/danger.ogg"

    rule {
        if state.intensity > 0.5 { stem.enable(@stem.drums, fade=2bars) }
        if state.danger { stem.enable(@stem.danger, fade=1bar) }
    }
}
```

Activity からは `MusicStateUpdate` を出す。

```arcw
EffectRequest::Audio(AudioCommand::SetMusicState {
    bgm: @bgm.truck_chase,
    key: "intensity",
    value: result.speed_ratio,
})
```

## BGM 作成 / authoring

BGM を完全にAI生成する前提ではなく、まずはゲーム内で使える「作曲データ・編曲データ・ループ/ステム定義」を扱う。

```arcw
pub music pattern soft_piano {
    tempo = 92bpm
    key = A_minor
    meter = 4/4

    track piano instrument @instrument.piano {
        bar 1: chord Am arp up velocity 64
        bar 2: chord F  arp up velocity 60
        bar 3: chord C  arp up velocity 60
        bar 4: chord G  arp up velocity 62
    }
}

pub bgm generated.alice_theme compose {
    use pattern @music.pattern.soft_piano
    arrange {
        intro bars 1..4
        loop main bars 1..16
        outro bars 17..20
    }
    render target = "audio/bgm/generated/alice_theme.ogg"
}
```

生成系は `Result<Need<Result<AudioHandle, AudioError>>, AdmissionError>`。

```arcw
let bgm = try await compose_bgm(@bgm.generated.alice_theme) with {
    pending p => { scene.show(@scene.loading_audio); text.show("BGMを生成中"); progress.set(p.ratio) }
}
```

## TTS / 自動読み上げ

TTS は `SpeechRequest` として扱い、同期イベントを返す。

```arcw
pub voice profile @voice.alice.tts {
    character = @character.alice
    provider = "local"      // local / web / external / product-config
    language = "ja-JP"
    style = "soft"
    pitch = 1.05
    rate = 0.95
}
```

読み上げ:

```arcw
let speech = try await tts.speak(@voice.alice.tts, "おはよう。") with {
    pending p => scene.show(@scene.loading_voice); progress.set(p.ratio)
}

voice(speech.audio, speaker = alice)
```

`TtsResult`:

```rust
pub struct TtsResult {
    pub audio: AudioHandle,
    pub transcript: String,
    pub phonemes: Vec<PhonemeSpan>,
    pub visemes: Vec<VisemeSpan>,
    pub duration: Duration,
}
```

字幕・口パク・表情同期に使う。

```arcw
alice(voice=@voice.alice.tts)[おはよう。[p]]
with {
    fallback = subtitle_only
    cache = true
}
```

## Spatial audio

```arcw
pub audio listener @listener.main {
    position = camera.position
    forward = camera.forward
    up = vec3(0, 1, 0)
}

pub spatial source @audio_source.truck_engine {
    cue = @se.truck_engine_loop
    position = truck.position
    radius = 2.0
    attenuation = inverse_square
    doppler = true
    bus = @bus.se
}
```

2Dノベルゲームでも、左右の立ち位置に応じた panning を使える。

```arcw
voice(@voice.alice.opening.001, speaker = alice, spatial = true) {
    position = character_position(@character.alice).to_audio_pos()
    mode = screen_space
}
```

## Web / Native 差分

Native:

- mixer backend: Kira/CPAL adapter 等。
- spatial: engine side panner / optional HRTF。
- TTS: local/provider/plugin。

Web:

- WebAudio backend。
- audio unlock が必要。
- TTS は browser SpeechSynthesis または external/provider だが、製品では権限とキャッシュを考慮。

## Contract

```arcw
pub cue @cue.voice.alice.001 from "audio/voice/alice/001.ogg"
requires duration <= 10s
ensures loudness in -24LUFS..-14LUFS
```

BGM:

```arcw
pub bgm alice_theme
ensures all sections have loop_points
ensures no stem clips
```

## Logging / Signal

```arcw
pub signal current_bgm: Watch<Ref<Bgm>>
pub signal audio_bus_levels: Watch<OrderedMap<Ref<AudioBus>, f32>>
pub signal tts_progress: Watch<f32>

log.info(
    "bgm section changed {bgm:?} -> {section:?}",
    bgm = @bgm.alice_theme,
    section = @music.main,
)
```

## Test

```arcw
test @test.bgm_loop_points audio {
    audio.render(@bgm.alice_theme, section=@music.main, duration=64bars)
    assert(no_clicks_at_loop())
    assert((-24LUFS..-14LUFS).contains(loudness))
}

test @test.tts_alice_subtitle_sync audio {
    let tts = try tts.synthesize_now(@voice.alice.tts, "おはよう。")
    assert(tts.duration > 0s)
    assert(tts.transcript == "おはよう。")
    assert(tts.visemes.len() > 0)
}
```

## Agent / MCP

```bash
arcw agent audio state --json
arcw agent audio set-bus bus.bgm -6db
arcw agent audio mute bus.voice
arcw agent audio render-bgm bgm.alice_theme --out alice_theme.wav
arcw agent tts preview voice.alice.tts "おはよう" --out voice.wav
```

MCP tools:

```text
arcweft.audio_state
arcweft.audio_set_bus
arcweft.audio_render_bgm
arcweft.tts_preview
arcweft.audio_wait_until_finished
```
