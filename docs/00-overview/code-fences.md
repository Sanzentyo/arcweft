# Code Fence Policy

Arcweft の Markdown 仕様書では、Arcweft script の例示に Rust の code fence を使わない。

## 基本ルール

```text
Arcweft source / DSL:      ```arcw
Arcweft agent script:      ```awfagent
WGSL shader body only:     ```wgsl
Rust implementation code:  ```rust
TOML config:               ```toml
JSON schema/example:       ```json
Shell command:             ```bash
Plain pipeline/diagram:    ```text
```

Arcweft の source extension は `.arcw` なので、DSL 例は原則 `arcw` fence を使う。
`arcw` / `awfagent` fence と `.arcw` / `.awfagent` source では、通常コメントは
`//`、doc comment は `///` / `//!` を使う。`#` は `#[...]` / `#![...]`
attribute と dialogue interpolation の一部であり、comment introducer として
使わない。

```arcw
pub flow opening(state: GameState) -> Result<FlowExit, FlowError> {
    // Arcweft comments use `//`, not `#`.
    alice(id=@say.opening.001): おはよう。[p]
    return Ok(FlowExit::Done)
}
```

Rust host / crate 実装例は `rust` のままにする。

```rust
pub struct RuntimeStepInput {
    pub tick: TickId,
    pub dt: LogicalDuration,
}
```

WGSL 単体の shader body は `wgsl` を使う。ただし、`shader @shader... { wgsl { ... } }` のような Arcweft DSL 全体の例は `arcw` を使う。

## 言語仕様の例を検査する

言語仕様の `arcw` フェンスでは、言語名の後ろに用途を記す。
`just check-language-examples` は現在の CLI で各入力を独立にコンパイルする。
実行中の操作やホスト機能の動作は、各機能の実行テストで別に確認する。

| フェンスの情報文字列 | 読み方 |
|---|---|
| `arcw module` | このままファイルに保存してコンパイルできる。宣言だけの例には実行用の entry がない。 |
| `arcw fragment dialogue` | [共通の宣言](../examples/contexts/dialogue.arcw) の `// @example` に置く。最後の語は [文脈ファイル](../examples/contexts) の名前を表す。 |
| `arcw fragment portrait` | [台詞の宣言](../examples/contexts/portrait.arcw) と [プロジェクト設定](../examples/contexts/portrait.toml) を使う。公開サンプルの [キャラクター素材](../../samples/visual-novel-mini/assets/alice.awchar) も一時プロジェクトにコピーして表情名を解決する。 |
| `arcw error control sema.break.value_target` | 指定の文脈で、意図した診断が最初に出ることを検査する。`module` は単独の入力を表す。 |
| `arcw design` | 構文の模式図、APIの署名、作品固有の素材を要する設計例、実行形式を未提供の提案を含む。単独コンパイルの対象外。 |

## 理由

- `.arcw` source と Rust 実装を明確に分ける。
- LLM / RAG が Arcweft DSL と Rust API を誤認しにくくする。

## Validation

コメント構文の受理・拒否は parser の挙動テストで検証する。文書や sample の
表記はレビューと formatter で整えるものとし、リポジトリ内の文字列を走査する
source gate は正しさの根拠にしない。
