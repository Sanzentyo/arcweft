# Zundamon Stand Switch Sample

This sample switches a standing Zundamon image between normal and smile
surfaces. The source binds a typed Character Look and a separate text Style to
each dialogue line. The image assets and Character package are generated
locally from the same PSD fixture.

Source material:

- https://seiga.nicovideo.jp/seiga/im11206626
- Expected local PSD default:
  `.arcweft-local/character-psd/zundamon-v3.2/ずんだもん立ち絵素材V3.2_全部詰め版.psd`

Prepare the local sample assets:

```bash
cargo +nightly -Zscript tools/prepare-zundamon-sample.rs --apply
```

Override the source path when needed:

```bash
cargo +nightly -Zscript tools/prepare-zundamon-sample.rs --apply --source "<local-psd-path>"
```

The script generates this asset layout.

```text
samples/zundamon-stand-switch/assets/
  zundamon/         # normal and smile image assets
  zundamon.awchar/  # typed Character Look manifest and layers
```

Run the CLI after generating the assets.

```bash
cargo run -p arcweft-cli --bin arcw -- check --manifest-path samples/zundamon-stand-switch/arcw.toml --profile game.main
cargo run -p arcweft-cli --bin arcw -- run --manifest-path samples/zundamon-stand-switch/arcw.toml --profile game.main --runner native
```

Inside this sample directory, the same profile run is just:

```bash
cargo run -p arcweft-cli --bin arcw -- run
```

The capture tool records the shared Native and WebGPU scene with its presentation images.

```bash
cargo run -p arcweft-cli --bin arcw -- bundle --manifest-path samples/zundamon-stand-switch/arcw.toml --profile game.main --output target/zundamon-stand-switch.awfb
cargo +nightly -Zscript tools/capture-bundle-scene-frame.rs target/zundamon-stand-switch.awfb --output target/zundamon-native-scene.png
cargo +nightly -Zscript tools/capture-bundle-scene-frame.rs target/zundamon-stand-switch.awfb --output target/zundamon-native-smile.png --select-choice choice.zundamon.to_smile
```

Generate the browser player's bundle under `web/local/`.

```bash
cargo run -p arcweft-cli --bin arcw -- bundle --manifest-path samples/zundamon-stand-switch/arcw.toml --profile game.main --output web/local/zundamon-stand-switch.awfb
```

Then open `web/index.html?bundle=./local/zundamon-stand-switch.awfb` after the
normal wasm build step.
