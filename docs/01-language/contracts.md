# 契約プログラミング

契約は通常の関数、flow、Activity、shader、View、Rust extern に付けられる。
entry から reducer や Agent controller に選択される関数も、専用の宣言
family ではなく通常の関数契約を使う。

## requires / ensures

```arcw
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

```arcw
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

```arcw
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

```arcw
pub invariant @inv.affection_bounds(state: GameState) {
    forall c in CharacterId {
        0 <= state.affection[c] && state.affection[c] <= 100
    }
}
```

## entry-bound reducer contract

```arcw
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

```arcw
pub fn add_affection(character: Ref<Character>, delta: i32)(state: GameState) -> GameState
reads state.affection[character]
modifies state.affection[character]
{
    ...
}
```

Effect contract:

```arcw
pub flow opening(state: GameState) -> Result<FlowExit, FlowError>
effects { asset.read, audio.play, view.show }
ensures no_effect network.request
{
    ...
}
```

## decreases

```arcw
fn count_reachable(flow: Ref<Flow>, visited: OrderedSet<Ref<Flow>>) -> usize
decreases graph.remaining_nodes(flow, visited)
{
    ...
}
```

## 契約モード

```arcw
pub enum ContractMode {
    CheckRuntime,
    DebugCheck,
    Prove,
    Assume,
    GenerateTest,
    DocumentOnly,
}
```

```arcw
requires prove state.seed != 0
ensures check result.score >= 0
ensures debug result.debug_trace.len() < 1024
assume external_plugin_is_deterministic
```

## 検証 backend

- Runtime check
- SMT: Z3 / OxiZ
- Kani harness for Rust functions
- Creusot / Verus bridge for Rust proof-oriented code
- Property test generation
- LLM counterexample explanation


