# 契約プログラミング

通常関数と Flow は、呼び出し前の条件を `requires`、正常終了時の条件を
`ensures` に書ける。どちらも引数の宣言の後、本体の前に置く。

## 最初の例

[独立実行例のソース](../../tests/fixtures/arcw/spec_should_pass/run/012_contracts.arcw)
を `arcw run tests/fixtures/arcw/spec_should_pass/run/012_contracts.arcw --entry entry.main`
で実行すると、戻り値は `42` になる。

```arcw module
fn increment(x: i32) -> i32
requires x < 100i32
ensures check result == old(x) + 1i32
ensures prove result <= 100i32
{
    x + 1i32
}

entry cli @entry.main { goto @flow.main }

flow main() -> i32
ensures result == 42i32
{
    return increment(41i32)
}
```

1. 呼び出し元で引数を評価し、宣言した引数へ束縛する。カリー化した関数では、
   最後のグループが揃って本体を呼ぶときに事前条件を検査する。
2. 入口の条件が成立した後で、実行する事後条件の各 `old(expr)` の値を
   一度だけ保存する。例では `old(x)` は `41`。
3. 本体を実行し、正常終了する値を一度だけ `result` に束縛する。末尾式、
   明示した `return`、呼び出し元へ戻るエラー値、Unit の Flow の末尾が対象。
   子スレッドの終了は親の終了に含めない。
4. 宣言順に事後条件を検査し、成立した場合に呼び出し元へ値を返す。
   事前条件で失敗したら本体へ進まない。事後条件で失敗したら値を返さない。
   失敗するまでに行った副作用が巻き戻る保証はない。

条件は中断も副作用もない `bool` 式で、所有値を消費できない。
`result` と `old` は事後条件に限る。入口に存在しない `result` を
`old` の中に書いたり、`old` を入れ子にしたりすることはできない。

## 契約モード

| 書き方 | 実行と検証 |
|---|---|
| `requires expr`、`ensures expr` | 無指定は `check`。条件を実行し、違反時に実行を失敗として終了する |
| `requires check expr`、`ensures check expr` | すべてのビルドで検査する |
| `requires debug expr`、`ensures debug expr` | Debug のアサーションを残すビルドで検査する。省略しても型は検査する |
| `requires prove expr`、`ensures prove expr` | 生成前に証明を要求する。未解決または検証範囲外のまま配布できない |
| `requires document expr`、`ensures document expr` | 型と位置を保持し、実行も証明の仮定への追加も行わない |

`arcw verify <file> --mode release --backend oxiz --json` の
`obligations` には、呼び出されない宣言も含めて各節の `subject`、`source`、
`contract`（種別・順番・モード）、`discharge` が入る。
`runtime_check` は実行時の検査を表す。静的証明の成否とは区別する。
アサーションのビルドプロファイルと検証コマンドの厳格さは個別に指定する。

### 保証できる範囲

`prove` の基本範囲は真偽値、整数、再代入のない局所束縛、条件分岐、
戻り値、展開可能な呼び出し。整数演算では型の範囲内に収まることも示す。
事前条件は任意の入力について示すか、閉じた直接呼び出しすべての
検査済み引数から示す。後者では値として外に渡された関数や、
外部から起動できる Flow の検査を省略できない。

事後条件では、確実に成立する事前条件を仮定できる。満たせる入力が
一つもないと確認できた場合には、証明結果と併せて
`verify.contract.contradictory_requirements` を警告する。
展開の上限を超えた条件や、対応しない操作を使う必須の証明は
`unsupported` となる。実行だけを要求する場合は `check` を選ぶ。

## 状態更新の例

次の断片では、`GameState` と `Character` を作品側で定義している。

```arcw design
pub fn add_affection(character: Ref<Character>, delta: i32)(state: GameState) -> GameState
requires delta >= -100 && delta <= 100
ensures result.affection[character] >= 0
ensures result.affection[character] <= 100
ensures result.affection[character] ==
    (old(state.affection[character]) + delta).clamp(0, 100)
{
    state.update(.affection[character], |v| (v + delta).clamp(0, 100))
}
```

- `result`: 戻り値。
- `old(expr)`: 呼び出し前の値。

## 構造体の不変条件

`struct` のヘッダーに `invariant` を置くと、すべてのインスタンスが満たす条件を
宣言できる。外側の括弧は省略できる。`where` がある場合はその後に書く。

```arcw module
struct Triples
    invariant self.values.len() % 3 == 0
{
    values: Vec<i32>,
}

fn try_triples(values: Vec<i32>) -> Option<Triples> {
    if values.len() % 3 == 0 {
        .Some(Triples { values })
    } else {
        .None
    }
}
```

条件には `self` の直接フィールドを使う。`Vec`、`Seq`、`Array` の `len()`、
正の整数定数で割った剰余、非負整数定数との比較、`&&` を扱う。
リテラルから生成する場合は要素数で検証する。長さが実行時に決まる場合は、
組み込みの `len()` を使った `if` の成立側で、その値を直接使って生成できる。

長さを制約したフィールドは読み取りに使える。変更には通常の `Vec` を作業値として
使い、完成した値から構造体を組み立てる。型検査は構造体から取り出した列について、
長さを保つ組み込みの `map` と、ローカルへの連続した `push` を追跡する。
通常の関数と `impl` のメソッドには同じ生成規則が適用される。
末尾式でも明示的な `return` でも、生成する値が条件を満たす必要がある。

```arcw design
impl Triples {
    fn count(self) -> usize { self.values.len() }

    fn append_three(self, a: i32, b: i32, c: i32) -> Triples {
        let values = self.values
        values.push(a)
        values.push(b)
        values.push(c)
        Triples { values }
    }
}
```

型と保存復元は同じ長さ制約を使う。復元されたレコードを実行状態へ入れる前に、
フィールドの型と不変条件を検査する。

## invariant

```arcw design
pub invariant @inv.affection_bounds(state: GameState) {
    forall c in CharacterId {
        0 <= state.affection[c] && state.affection[c] <= 100
    }
}
```

## entry-bound reducer contract

```arcw design
pub fn update(state: &GameState, event: GameEvent)
    -> Result<Reduction<GameState>, ReducerError>
effects {}
requires invariant @inv.affection_bounds(state)
ensures result.is_ok() => invariant @inv.affection_bounds(result.unwrap().state)
{
    ...
}
```

この関数を root reducer として使う entry は `reducer = update` を明示する。

## modifies / effects

```arcw design
pub fn add_affection(character: Ref<Character>, delta: i32)(state: GameState) -> GameState
reads state.affection[character]
modifies state.affection[character]
{
    ...
}
```

Effect contract:

```arcw design
pub flow opening(state: GameState) -> Result<FlowExit, FlowError>
effects { asset.read, audio.play, view.show }
ensures no_effect network.request
{
    ...
}
```

## decreases

```arcw design
fn count_reachable(flow: Ref<Flow>, visited: OrderedSet<Ref<Flow>>) -> usize
decreases graph.remaining_nodes(flow, visited)
{
    ...
}
```

## 拡張の設計範囲

Activity、shader、View、Rust extern への同じ構文の適用、外部プラグインに関する仮定、
テスト自動生成、外部の証明器との連携は設計例である。上の実行例が使うのは
通常関数と Flow に対する条件節である。

想定する連携先には次がある。

- Kani harness for Rust functions
- Creusot / Verus bridge for Rust proof-oriented code
- Property test generation
- LLM counterexample explanation
