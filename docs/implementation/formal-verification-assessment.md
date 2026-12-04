# Arcweft と Lean 4 の形式検証比較

2026-12-04。検証基点は公開 `main` の `582e552db73f061ec618076fe70f02615bb31017`。既存の checkout で実施し、未追跡の `%SystemDrive%/` を保持した。Lean 4.36.0 と Z3 5.4.2 は、公式リリースの Windows x64 配布物をダウンロードして SHA-256 を照合した。[Lean 4.36.0](https://github.com/leanprover/lean4/releases/tag/v4.36.0)・[Z3 5.4.2](https://github.com/Z3Prover/z3/releases/tag/z3-5.4.2)

## 表現力

| 課題 | Lean 4.36.0 | Arcweft |
|---|---|---|
| 自然数の加法 | `Nat` を帰納し、任意の `a b` について加法の可換性を証明 | `u64` の演算が範囲内に収まる条件付きの可換性を照会。無限精度 `Nat` の定理とは範囲が異なる |
| 自作リスト・二分木 | `reverse (reverse xs) = xs` と `mirror (mirror t) = t` を構造帰納法で証明 | 実装と同じ等式を要求する `proof` が型検査を通る。再帰的な型と関数を含む `proof_body` は未放電で SMT 照会の生成なし |
| 挿入ソート | 出力の `Pairwise (· ≤ ·)` と入力に対する `Perm` を別々に証明 | `sorted` と、任意のキーの出現回数保存を別々に記述。両方の `proof_body` が未放電 |
| 配列の添字 | `index < array.size` を受け取るアクセサを型検査し、通常の境界検査付きアクセサとの一致を証明。生成 C で証明付きアクセスが `lean_array_fget_borrowed`、通常のアクセスが `lean_array_get_size` で分岐するところまで確認 | `requires index < 3usize` とリテラル長 `Array<i64, 3>` を型検査。配列値を含む証明は未放電。実行時に範囲検査を行う |
| 公開契約による補題再利用 | `opaque increment` の型が公開する事後条件だけで `increment_twice` を証明 | 2モジュールの公開 `inc` を呼ぶ証明に成功。公開契約を同一に保ったまま private 実装に `match` を使うと未放電になり、現行の証明が本体の投影に依存することを確認 |

## 健全性

- **非停止と偽の等式**。Lean は自己再帰の未証明項と偽の等式を拒否した。Arcweft は再帰 `proof` を `sema.callable.recursive_contract` で拒否した。普通の再帰関数を呼ぶ証明は未放電だった。`assert.prove(1i64 == 2i64)` の Z3 照会は `sat` であり、同じソースの Plan 公開も拒否された。
- **正値性**。Lean のカーネルは関数の引数に自己型が現れる帰納型を拒否した。Arcweft では同形の宣言を普通の実行時 `enum` として受理した。その値から `1 = 2` を主張する試験は未放電であり、Plan を公開できなかった。現行の証明投影は実行時 `enum` に論理的な帰納規則を与えない。
- **整数の幅**。Lean では `UInt8` の `255 + 1 = 0` と `Int` の `255 + 1 = 256` を別々に確認した。Arcweft の VM、AOT、AWBC は固定幅 `u8` の `255 + 1` から `0` を返した。現行の `proof_body` は算術結果が宣言幅に収まることも義務にする。このため、境界でラップする入力を含む検証は失敗した。
- **前提と信頼**。Lean は明記した公理と `sorryAx` を `#print axioms` に出し、警告をエラーにする試験で `sorry` を拒否した。Arcweft は `verify.trusted` の元の理由と依存元を報告し、`release` モードでは `verify.proof.trust_disallowed` で拒否した。矛盾した `requires` の下での条件付き主張は放電し、その呼出し側で前提を立証できない照会は `sat` だった。
- **ソルバの信頼境界**。OxiZ 0.2.1 は Arcweft の `u64` 範囲を表す符号付き 64 ビット外の定数を整数理論への変換で脱落させ、再現入力に偽の反例 `a = b = 0` を返していた。Arcweft の既存 Z3 プロセス経路では同じソースの照会が `unsat` だった。Z3 の `unsat` は現在、設定された実行ファイルの結果を信頼する。Z3 の Rust バインディングでも、入力の意味の保存とソルバの結果への信頼は別途必要になる。

## 証明体験

Lean では `induction` と `rw`、`simp`、`omega` を使った。実 LSP の `$/lean/plainGoal` で仮定 `x : Nat`、`hx : x ≤ 7` とゴール `⊢ x = 7` を取得し、`omega` の診断には反例の候補範囲 `0 ≤ x ≤ 6` が含まれた。Arcweft の CLI は `value <= 7u8` から `value == 7u8` を求めた誤った証明に対し、元の義務、SMT 式と `value = 0` の反例を出した。LSP は未放電義務の位置とコードアクションを出す。対話的なゴール表示やソルバの反例の LSP 表示は確認できなかった。

Lean のミニコンパイラは、`Expr` の宣言から `compile` の最後まで空行を除いて17行。二つの定理は合計10行で、そのうち実際のタクティクスは7行だった。Arcweft の同じ二つの定理は `proof`、`ensures`、`= ()` の合計6行で、未放電のため完了した証明の工数比較には含めない。

## ミニ算術式コンパイラ

Lean で `Expr`、`Instr`、`eval`、`exec`、`compile` を定義した。任意の後続命令列と初期スタックに一般化した `compile_correct_suffix` から、`exec (compile e) [] = [eval e]` を証明した。算術は `Int`。`#print axioms` を8件の本課題の定理に対して実行し、追加のユーザー公理や `sorryAx` への依存はなかった。

Arcweft でも同じ命令と実行器を記述し、初期スタックと後続命令列を一般化した補題と空スタックの定理を書いた。固定幅 i64 と公称型を含む両方の `proof_body` は型検査を通り、未放電だった。単一タプル値を持つ enum のパターンは `.Add((left, right))` とした。

`17 + 25` の実行入力は VM、AOT、AWBC のすべてで `42` を返した。修復前の3経路は、共通の AWBC 検証で再帰データの `CopyValue` を拒否した。修復後の初回入力では VM と AOT が `Done` を返し、AWBC は既定の1ステップで64操作を消化して継続中だった。実行例の末尾を `return match` に修正し、同じ1ステップあたりの処理上限で終端まで観測した。

## 修復した実装境界

- `arcweft-verify-oxiz` は、整数の一次式から厳密に矛盾を導ける場合に照会を閉じる。符号付き64ビット理論で扱えない未解決の式は `unknown` になり、得られた反例は公開前に元の式で再評価する。OxiZ 0.2.1 の `extract_linear_terms` は整数定数に `to_i64()` を使い、変換に失敗すると当該比較を算術制約へ登録できなかった。
- AWBC のコピー判定は、再帰辺で型が再登場しても、すべてのフィールドと分岐の検査を完了する。アフィンな枝が一つでもあればコピーを拒否する。実行時の所有権と深さ・資源の検査も適用される。
- 関数の末尾が添字式を選択する構文では、選ばれた子の型付き投影を使う。インデックスが範囲外なら実行時の既存の境界検査がエラーを返す。
- Windows の言語サーバーは、実プロジェクト解析に CLI と同じ 2 MiB のメインスレッドスタックを確保する。編集ソースと一致する Verifier レポートの診断を `publishDiagnostics` に接続した。

## 実行原本

[Source、実行スクリプト、JSON-RPC の往復、Nextest と CLI の出力](acceptance-evidence/formal-verification-assessment.raw.zip)。アーカイブを展開した場所から公式の Lean で `lean-cases/Benchmark.lean` と `lean-cases/NaturalAdd.lean` を確認できる。Arcweft の検証と実行例は `recheck-product.ps1 -Arcw <arcw.exe>` にまとめた。スクリプトはアーカイブの隣接ディレクトリ構成に合わせ、同じツールチェーンの実行ファイルを参照する。リリースの名前と SHA-256 は `lean-toolchain.json` と `z3-toolchain.json` に記録した。

## 2026-12-05 の構造帰納法による再検証

基点は公開 `main` の `5ab5cec214c940802b8f45b5f9a4783eae5628bc`。この再検証は 2026-12-04 に未放電だったリスト・木・ソート・ミニコンパイラの結果を更新する。実 CLI は `arcw verify <source> --mode release --backend emit --json` で四つの Source を検証し、すべての定理と補題を `formal_proof` として放電した。ソルバ照会・信頼宣言・未放電は0件だった。

| Source | 放電した定理と補題 |
|---|---|
| [リスト](../../tests/fixtures/arcw/structural_proof/list.arcw) | `append_nil`、`append_assoc`、`reverse_append`、`reverse_reverse` |
| [木](../../tests/fixtures/arcw/structural_proof/tree.arcw) | `mirror_mirror` |
| [ソート](../../tests/fixtures/arcw/structural_proof/sort.arcw) | `follows_insert`、`insert_sorted`、`sort_sorted`、`insert_count`、`sort_permutation` |
| [ミニコンパイラ](../../tests/fixtures/arcw/structural_proof/mini_compiler.arcw) | `append_code_assoc`、任意長の後続命令列と任意の初期スタックに対する `compile_correct_suffix`、空スタックの `compile_correct` |

ソートの順列保存は、任意の `i64` キーの出現回数が等しいこととして定式化した。回数を表す `Count` は `Zero` と `Succ` からなる有限自然数で、重複要素も数える。ミニコンパイラの加算は Arcweft の `i64` 実行意味論を使う。同じ Source は VM・AOT・AWBC で `17 + 25` を実行して `42` を返した。

別入力の `Nat` は `Zero` と `Succ` で定義し、加法の右単位元・右辺の後者・可換性を同じ release 検証で放電した。

証明の対象を受理済みの型・構築子・呼出しの事実に結び付け、再帰定義を展開する前に固定された引数の構造的減少を確認する。構築子ごとの証明で小さい引数の帰納法仮説を使い、他の引数は一般化する。条件付き補題は使用箇所で前提を確認する。証明用の ADT の定義域は Sema の公称型カタログから取得する。加算を行うべき命令を減算に変えた Source では、結合律の補題が放電され、コンパイラの二つの定理は未放電だった。[現行契約](../01-language/proofs-and-unsafe-audits.md#structural-induction)

再現は実行原本に入っている `accept.ps1 -Workspace <Arcweft の checkout>` で行える。[ソースと実行原本](acceptance-evidence/task-structural-induction.raw.zip)・[検証と公開の履歴](convergence-evidence-history.md#structural-induction-proof-publication)
