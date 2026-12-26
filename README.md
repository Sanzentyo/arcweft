# Arcweft Engine

Arcweft は、台詞、選択肢、画面とゲームの状態を `.arcw` で記述する Rust 製の物語エンジンです。

## 最初の一場面

Rust の最新安定版を使い、リポジトリのルートから次を実行します。

```bash
cargo run --locked -p arcweft-cli -- new my-game
cargo run --locked -p arcweft-cli -- check --manifest-path my-game/arcw.toml --profile main
cargo run --locked -p arcweft-cli -- run --manifest-path my-game/arcw.toml --profile main --runner native
```

`my-game/src/main.arcw` の `flow opening` を開き、名前、台詞、選択肢を変えてみてください。
ひな形の [手紙の場面](samples/first-letter/README.md) は、外部の画像や音声を必要としません。
日本語のフォルダー名を使う場合は `new 手紙 --package-id org.example.letter` のように、作品の公開 ID を指定します。

## 次に読むもの

- [サンプル集](samples/README.md)で入力画面、アニメーション、複数の起動プロファイルを試せます。
- [言語仕様](docs/01-language/README.md)では、[演算子の優先順位](docs/01-language/grammar.md#expression-operators-and-postfixes)、[関数とパイプ](docs/01-language/functions-and-pipeline.md)、[待機とエラー処理](docs/01-language/await-need-result.md)を説明しています。
- [浮動小数点の例](samples/float-formats.arcw)では、同じ値を `f16` と `bf16` に丸めた差と、`f128` の最下位ビットを確かめられます。[型と変換](docs/01-language/literals-and-primitives.md)も参照してください。
- [CLI](docs/04-tooling/cli.md) と [設計文書の目次](docs/README.md) から、検証、配布、プレイヤー、エディタ連携をたどれます。
- エンジンを変更するときは [クレート構成](docs/00-overview/crate-map.md) と [テストの選び方](docs/implementation/test-execution-policy.md) を参照してください。
