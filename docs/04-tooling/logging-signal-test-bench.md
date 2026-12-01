# logging / signal / assert / test / bench

## Signal

```arcw
pub signal current_flow: Watch<Ref<Flow>>
pub signal loading_progress: Watch<f32>
pub signal choice_visible: Watch<Vec<Ref<ChoiceOption>>>
pub metric gauge frame_time_ms: f32
```

更新:

```arcw
signal.set(@signal.current_flow, @flow.opening)
signal.set(@signal.loading_progress, p.ratio)
metric.set(@metric.frame_time_ms, frame_time.ms())
```

Signal kind:

```arcw
Watch     最新値
Stream    全イベント
Counter   カウンタ
Gauge     現在値
Sample    サンプル列
```

## assert

```arcw
assert.check(state.affection[@character.alice] >= 0)
assert.check(route_title(@flow.opening) == "Opening")
assert.debug(choices.len() > 0)
```

`assert.check(...)` は常に有効な runtime assertion として扱う。
`assert.debug(...)` は debug/test profile でのみ強制される assertion として
runtime plan に残す。失敗時は `AssertionEvent` として
log/signal/trace/crash bundle に流す。

## Test

`test` is a top-level declaration. The canonical form is:

```text
test ID KIND { ... }
```

`KIND` is a test adapter category such as `scenario`, `visual`, `audio`, or
`fixture`. Parser/HIR support treats the body as canonical call-based test plan
statements and exposes it through the Sans I/O test manifest; actual execution
is delegated to headless/player adapters.

```arcw
test @test.opening_listen_route scenario {
    goto @flow.opening

    expect.log(.info, contains="enter flow")
    expect.signal(@signal.current_flow, @flow.opening)

    wait.object(@choice.opening.listen, state=.visible)
    choose(@choice.opening.listen)

    expect.signal(@signal.current_flow, @flow.alice_intro)
    expect.no_assertion_failures()
}
```

Visual test:

```arcw
test @test.opening_choices_visual visual {
    goto @flow.opening
    wait.object(@choice.opening.listen, state=.visible)
    capture.image(.overlay, path="opening_choices.png")
    assert.bbox(@choice.opening.listen, within=rect(400, 500, 400, 80))
}
```

## Bench

`bench` is a top-level declaration. The canonical form is:

```text
bench ID { ... }
bench ID ADAPTER_NAME { ... }
```

The optional adapter registry name selects the execution owner explicitly;
omitting it selects headless execution. Tooling retains that target through HIR,
the manifest, and the JSON report. The headless runner skips named-adapter work
before execution or measurement; command names do not select a backend.

Bench bodies use structured sections such as `setup`, `measure`, `assert`,
and `report`. The language layer preserves these sections for tooling; timing,
offline rendering/audio, allocation counters, and perf collection are backend
adapter responsibilities.

Headless measurements use their authored `measure iterations = N` count by
default. `arcw bench --iterations N` overrides it. A section with neither
count runs one measured iteration.

```arcw
bench @bench.opening_pipeline {
    setup { let state = fixture<GameState>("states/opening.json") }

    measure iterations = 10_000 {
        black_box(opening_choices())
            .filter(choice_available(state))
            .map(choice_to_view(state))
            .collect<Vec<ChoiceView>>()
    }

    assert(metric.allocations <= 2)
}
```

Audio bench:

```arcw
bench @bench.bgm_mix_120s audio {
    setup { audio.play(@bgm.alice_theme, section=@music.main) }
    measure duration = 120s { audio.render_offline() }
    report { cpu_time, peak_buffer_bytes, loudness }
}
```
