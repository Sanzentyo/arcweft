# 手紙が届いたら

[作品ファイル](src/main.arcw)の `flow opening` から読み始めてください。澪が名前を呼び、手紙を読むか後回しにするかを尋ねます。二つの選択肢はそれぞれ `read` と `later` を返す別の Flow に進みます。

## 動かす

リポジトリのルートで実行します。

```bash
cargo run --locked -p arcweft-cli -- check --manifest-path samples/first-letter/arcw.toml --profile main
cargo run --locked -p arcweft-cli -- run --manifest-path samples/first-letter/arcw.toml --profile main --runner native
```

手元で書き換えるには `arcw new my-game` で同じ内容を複製します。以前の作品に上書きすることはできません。

## 台詞を書く

- `let 名前 = "春"` の文字列を変えると、`#[名前]さん` の呼びかけに反映されます。`#名前さん` は「名前さん」という一つの識別子です。
- `｜手紙《てがみ》` では縦線の後が親文字、二重山括弧の中がルビです。`[p]` まで進むと入力を待ちます。
- `id=@.letter` はこの場面の台詞の名前です。翻訳や音声を紐付けた後は、本文を書き直しても ID は保ちます。
- `@.read` と `@.later` は項目の ID です。引用符の中の表示文は自由に書き換えられます。`->` の右に次の Flow を置きます。

## 起動時の設定

`entry game` はゲームの初期化、状態の型、次の状態を決める関数と、最初の Flow を選びます。
この例では `init` が状態を作り、`reduce` は状態をそのまま返します。台詞の練習中はこの部分を変える必要はありません。
ファイルを分けた例や別の起動方法は [Visual Novel Mini](../visual-novel-mini/README.md) を参照してください。
