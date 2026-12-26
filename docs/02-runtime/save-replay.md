# save / replay / hot reload

## SaveSnapshot

```rust
pub struct SaveSnapshot {
    pub bundle_hash: BundleHash,
    pub program_version: Version,
    pub state: Value,
    pub logical_time: LogicalTime,
    pub active_scene: SceneId,
    pub flow_fibers: Vec<FlowFiberSnapshot>,
    pub active_activities: Vec<ActivitySnapshot>,
    pub audio_state: AudioSnapshot,
    pub awaited_tasks: Vec<AwaitedTaskSnapshot>,
}
```

## 未完了 task

生 Future は保存しない。保存するのは task key と continuation。

```rust
pub struct AwaitedTaskSnapshot {
    pub task_id: TaskId,
    pub key: TaskKey,
    pub class: TaskClass,
    pub request: TaskRequest<AwbcRuntimeValueSnapshot, RuntimeTaskSourceAssertion>,
}
```

load 時は保存した発行を再登録する。Host Need は保存された restart policy に従い、
Program は保存された実行状態から再開する。

Program request の保存データは元 executable を選ぶ inert な Source assertion だけを持つ。
復元は enclosing executable の実際の Source と共通の retained-value allowance を使い、
owner・expected key・descriptor を検証してから実行 lease を再取得する。assertion の
Deserialize は実行権限を発行しない。プロセス内の private rollback は元の immutable
Source lease を保持し、公開保存データの assertion と役割を分ける。

Restartable dispatch の復元では、保存された完全な task correlation、logical epoch、
dispatch sequence と publication frontier を保持する。復元先には新しい native host
dispatch owner を用意し、再登録時に新しい `HostTaskAttempt` を発行する。
adapter と worker はその寿命証拠を返す。
保存前の worker packet は、公開座標と次の publication revision が一致していても
復元後の attempt と一致しないため、scheduler・frontier・統計を更新する前に拒否する。
稼働中の同一 dispatch の Join は既存 attempt を共有する。この host 内の証拠は保存・
digest・公開イベント順序には含めず、成功した publication は従来の決定的な座標を使う。

同一 Native セッションへの復元は、候補の受理まで現在の scheduler、worker と
未配送入力を保持する。受理後に元の timeline の worker を退役させ、保持された
dispatch の再提示から新しい試行を開始する。Native host が発行した試行にだけ
退役記録を結び付ける。退役した試行の遅延結果は同じ座標の新しい試行に届かない。
再登録が必要かどうかはプロセス内の状態であり、即時再保存した公開ジャーナルも
元の発行を表す。実行中の `HostMetadata` Program と退役確認前の Program はともに
`recoverable_tasks` に元の dispatch を保存する。前景や子の実行が終了しても、退役を
確認するまで Program の task pin を保持する。復元時は元の dispatch を再登録してから
保持済みの退役を revision 1 で配送する。Program の実行位置と結果は Core が保持する。

## ReplayTrace

```rust
pub struct ReplayTrace {
    pub engine_version: String,
    pub bundle_hash: BundleHash,
    pub initial_state: StateSnapshot,
    pub frames: Vec<RecordedFrameInput>,
    pub task_responses: Vec<RecordedTaskResponse>,
    pub audio_events: Vec<RecordedAudioEvent>,
    pub agent_actions: Vec<RecordedAgentAction>,
}
```

durable Root の transition event と成功した external outcome は、Core の
`AwbcRuntimeValueSnapshot` で保持する。live nominal value の serde reader は
使わず、記録時は元 program と選択された Root policy で保持済みの値と新規入力を
一括検証してから snapshot を複製する。replay は全 snapshot を inert のまま検証し、
実行時の入力を同じ executable owner に束縛して構築する。trace の contract version
は `1` とする。

外部の Root trace bytes は既存の strict typed JSON save codec を使い、schema ID
`arcweft.runtime.root-replay`、version `1` の envelope として読む。logical bundle と
AWFB の両入口で caller の `SaveDecodeOptions` を適用し、JSON 全体の resource・
重複 key・末尾 data の検証後に inert DTO を decode する。未知 field も拒否し、
`DataError` の kind・path を保持したまま replay の codec error として返す。
trace の decode が成功するまで artifact/session の構築を開始しない。
完全な JSON value の後の非空白 suffix は、通常の strict decode と typed preflight
の両方で `TrailingData` として報告する。最初の value 自体の構文不正は
`InvalidEncoding` と区別し、strict typed reader は末尾 data を許可しない。

recorder は実行前の保持値検証から実行後の結果検証まで同じ資源枠を保持する。
identity、sequence、digest、external result の metadata と値を別の allowance に
逃がさず、全 transition の借用結果を検証してから command digest 一覧をコピーする。
借用結果と保持結果は同じ `RecordedRootOutcomeV1` grammar を使う。replay もこの
保持値検証を session の構築前に行い、過大な metadata を値や session の構築後へ
延期しない。
replay は通常の Root frame と同じ step budget で進め、outcome がまだ無い間も
受理済み event の frontier を保持する。継続 step に event や external outcome を
再投入せず、各 step 後の pending／active reducer 数を残りの記録範囲と照合する。
命令・phase・host request の進行が止まった場合は欠落 outcome として拒否し、
完了時は従来どおり sequence・state／command digest・trap の終端性を照合する。

Root の記録 step が失敗した場合、`RootReplayStepError::BeforeStep` は未実行の
入力と clock を返し、`AfterStep` は実行済みの `BundleSessionStep` を返す。
どちらも recorder を呼出し前の状態に保つ。実行済みの出力には host work が含まれ
得るため、記録の失敗を未実行と解釈して同じ入力を再送しない。

## Hot reload

```text
incoming patch
  → parse
  → typecheck
  → contract check
  → shader validate
  → wasm/rust ABI check
  → state compatibility check
  → dry-run current continuation
  → commit at frame boundary
```

## 保存形式の契約

Arcweft が所有する save・snapshot・codec の contract version は `1`。
未公開の内部形式は同じ version のまま更新し、旧形式の reader や migration 経路を
並置しない。host 内の worker 寿命証拠は保存形式に含めない。

Native のタスクと Need の対応表、移動したハンドルの解放規則、表示用の
`ledgers`、`grants`、`scopes`、`leases` は、各キーの型が定める昇順で
`[キー, 値]` を並べる。行ごとに要素数の上限とキーの順序を先に検査し、
重複または逆順のキーに続く値は復号しない。JSON のオブジェクトとして
デコードした時点で同名のキーが上書きされる問題も避けられる。

retained View の root binding・mount parameter・local state は、選択された
runtime program の既存 Core value snapshot に投影して保存する。JSON decode
では live value を構築せず、artifact/generation の照合後に同じ program authority
で復元する。callable state と capture は復元先の immutable executable に束縛し、
nominal header はその型グラフで検証する。View の in-memory snapshot に独立の
serde reader を残さず、mount identity・型付き slot・axis seed の検証を既存 View
restore で実行してから session を公開する。

presentation occurrence の identity は `arcweft-id::presentation::PresentationHandleId`
を共有する。snapshot の文字列からも通常の生成と同じ検証を通し、空文字、非 ASCII
文字、許可されない byte を拒否する。canonical text は ASCII 英数字と `. _ - / :`
で構成し、reference marker の除去や表記の正規化は行わない。borrowed text は検証後に
保持用の copy を行い、owned text は元の storage を再利用する。これは resource の
public ID とは別の occurrence identity であり、`dialogue.41` や `view.scope.3` のような
既存の有効な文字列と version `1` の wire shape を保持する。enclosing codec の byte・
string・collection 上限と、元の View/program に対する復元時の照合は別途維持する。

Presentation lifecycle state is part of the version-1 presentation snapshot.
`presentation_handle_epoch` and `presentation_handles` preserve each typed
`PresentationHandleRecord`: occurrence id, resource kind and id, optional owner,
state, layer/depth metadata, and creation/update epochs. The runtime driver
interprets the known `presentation.handle.create`, `show`, `hide`, `unmount`,
`release`, `dispose`, and `destroy` calls from line effects and advances the
operation epoch for each recognized operation. A handle id remains tied to its
resource kind and identity; terminal ids cannot be reused. `Mounted` is the only
render-visible state. Hidden, unmounted, released, and destroyed handles are
excluded from the corresponding image, View/control, surface, focus, and
navigation projections. Unknown handles, incompatible reuse, operations on
terminal handles, and hidden-but-focusable inputs produce typed diagnostics.

Display updates build candidate handle tables and filtered presentation data
before publishing a changed snapshot revision. Save/restore retains the table
and epoch; restore validation rejects duplicate ids, creation epochs after
update epochs, and records updated beyond the table epoch. These records define
runtime snapshot lifecycle only; they do not add lexical handle syntax or
language-scope cleanup rules.

Core の inert value graph は、live/inert 共通の borrowed logical view と
canonical visitor の counting sink を使い、live value を構築する前に
depth・node・collection・string・validation-work・encoded-byte を検証する。
予算は live admission の既存 authority を共有し、dense の各要素と columnar の
論理行、predicate と callable の retained 値を計上する。dense numeric の
scalar atom の深さは選択された resource policy に従い、値 carrier の nesting
上限はそのまま維持する。durable root は選択された role、root rollback は
元の root policy の上限を構築前に適用する。型付き保存場所では、その owner が
保持する expected type を original program の型行に照合し、同じ
borrowed view の descendant を inert のまま検証する。resource preflight の
残りの validation-work allowance を型検証へ渡し、phase ごとに上限を再発行しない。
関数の型関係と effect predicate、nominal の元 instantiation の照合、および
そこから呼ぶ value relation も、この同じ allowance を使用する。Choice の
不成立 branch は effect obligation を巻き戻すが、消費 work と hard resource
failure は巻き戻さない。validation-work・validation-depth の上限超過は
値の位置を保持した資源エラーとして返す。

retained presentation の display frame と stage は、表示・source metadata の
既存 serde grammar を借用して同じ group の depth・collection・string・work
上限を検証する。metadata を仮の RuntimeValue に変換せず、実際の wire-byte
上限は enclosing codec が所有する。CharacterDialogue の original executable
と generation、元の Style role、Content の入れ子と callback capture は、
frame の複製や inert value の live 復元より前に検証する。Content は所有型の
codec fields を直接 borrowed logical view へ投影し、検証用の live envelope を
複製しない。保存の value projection もこの view を利用し、既存の型付き
nominal・callable・Need の保存境界を維持する。
durable root は選択された state role の型をこの構築前検証に渡す。
inert callable と Iterator Witness の照合は選択中の original program を使い、
その検証は live lease や Copy capability を発行しない。live 値の admission は
既存 lease がその executable と一致することを引き続き要求する。
expected type を持たない program-bound value capture／restore も、資源走査を
完了してから nominal の元の型行と construction binding、callable の元 state
と retained 型、Iterator Witness の next-method と state 型、DataShape と
Need outcome の元の型座標を検証する。この照合を全 descendant に終えてから
最初の DTO projection／live constructor に進む。program 参照のない graph は
資源走査で判定し、不要な型照合走査で validation-work を再消費しない。
unrestricted の保存場所では、同じ traversal が Need と
affine opaque の全 descendant を拒否する。line-handle token inventory もこの
traversal を使い、空の columnar storage の再帰 metadata を検証から除外しない。
columnar の保存された column length・field identity・field name の不整合を論理行の
読み取り前に拒否する。借用ビューからの Copy・custody 操作には live value
または live sequence row が発行する capability を要求し、inert view を
live capability に昇格させない。line-token の読み取りでは live payload を
作り直さず、同じ借用ビューで固定幅の token field を検証する。
Core value／sequence／predicate の内部 child は、構築前検証後の private な
構築経路を使う。task request など別の owning codec の検証境界は保持する。

inert nominal／variant に保持された宣言 effect 解の row と label も、元の
immutable instantiation 上で同じ collection・string・depth・validation-work
予算を検証する。metadata は logical payload node を増やさず、元の型を照合し
effect row を複製する前に共有 work allowance を消費する。
宣言 effect 解の matcher は、destination と元 provenance のどちらでも、
元の immutable row・label をこの予算で検証してから formula の作業領域へ
複製する。資源エラーを内部の admissibility 判定へ落とす際も、最初の
hard failure を共有 allowance に保持し、型の不一致へ置き換えない。

AWBC fiber の capture／restore は、全 frame の function・frame layout・
register 数・宣言 effect 解の context を original AWBC program に照合してから
metadata を複製し、live value を構築する。live frame の検証も同じ owning
frame-layout 検証を使う。`FiberState`・`FiberFrame`・return point／continuation は
一つの storage-parameterized owning grammar を使い、保存形式はその inert
specialization とする。live frame と default の pending input owner は Clone
も serde も持たない。root・cursor・frame instance・return destination・scope stack
と format の復帰先は、全 frame header を検証した後、値の構築より前に照合する。
実行コードの検証で得た[再開位置ごとの条件](../05-build-and-security/product-awfb-bytecode.md#resume-conditions)は、
そのコードと同じインスタンスに限って共有する。条件は保存データに含めない。
再開時には、コピーが許されると仮定したレジスタの値とその内部の該当部分を検査する。
命令単位の巻き戻しでは、フレームを検証した後で、レジスタ総数と、
空いていない位置ごとの値を記録する。部分的に移動済みのレコードは、
子の移動後もヘッダーを保持する。この一時記録をファイルから復元することは
できない。セーブデータには、空きを含む全位置が従来の順序で入る。
全 frame の register place を、その layout の
元の型行と frame の immutable destination binding に照合してから、最初の
値を複製・構築する。Native lexical environment も全 function scope と
元の local declaration を同じ順序で検証し、live／inert の scope carrier と
place relation を共有する。layout と local declaration の既知の型IDは元の
inventory と一緒に直接渡し、semantic IDを経由して選び直さない。semantic role
からの照合は同じ original inventory の一意な型行を選び、曖昧な行を拒否する。
どちらも保存対象のスロット inventory 内で
logical-node・完全値の encoded-byte・relation work を累積する。
空き place は値を構築せず、部分レコードは元の nominal identity・layout・
field inventory と independent provenance を検証する。destination の型行と
元 provenance の型行が異なる場合も、既存の nominal argument／effect 関係を
満たすことを要求し、残る子は destination の field 型で検証する。
部分ヘッダの名前・instantiation・深さ・子数も複製前に制限する。完全値の
canonical byte 計上は、部分 place や frame wire 全体の byte 計上を代替しない。
一つの admission owner が完全値・descriptor の `max_encoded_bytes` と、保持する
metadata の `max_metadata_bytes` をそれぞれ累積する。metadata は logical value では
なく、空き slot や未到達 formatter の完全値 byte 消費は0のままとする。handle の
複製や owned state への一時移行は、両方の消費量と共有 work、最初の失敗を保持し、
どちらの枠も更新しない。実際の descriptor 内の instantiation は descriptor byte に、
宣言 context や保持値に付随する instantiation は metadata byte に計上する。

effect instantiation の context、row/label count、UTF-8 label と frame/session の
metadata は、共通 canonical primitive で複製前に検査する。metadata visitor は
固定幅 scalar、長さ付き文字列／blob、variant tag、実際に走査した collection count
を計上し、個別の名前の検査も累積上限を省略しない。resource transcript は value
digest や外側の codec の wire 上限を代替しない。effect writer は元の行と label を
借用し、検査前に owned wire DTO や文字列のコピーを構築しない。
継続状態と session の総予算は、それぞれの owner の継続契約を要求する。

Product が保存 Fiber を検証する場合も inert storage を借用し、検証だけを目的とした
live Fiber の構築・複製を行わない。terminal の return summary は、数値 shape・
sequence の物理 storage kind・元 program の callable arity を含む共通 borrowed
label projection と照合してから復元する。文字列 label は元の値を借用する。

Product image は Root transaction と root／child／dialogue の fiber、対話 ledger と
frame、Need registry、queued publication、観測値を同じ original program の累積
admission で検証する。Root の phase・entry・role と実際の継続 frame の対応も、この
完全な image の検証に含める。public restore と rollback は同じ所有単位を置き換え、
Root だけを後置で復元する入口は持たない。
save 変換の公開入口も同じ image owner の検証を通してから inert 値を複製する。

Native の private rollback に含まれる Presentation ledger は、元 program／artifact、
発行cursor、動的scope grantとlease headerを先に検証する。その同じ admission contour で、
body、回収待ちbody、環境の完全／部分place、継続と保持値の `PresentationHandle` を検査する。
tokenは元のleaseまたは回収待ちの所有headerに完全一致し、同じHandleを複数のowning valueへ
保持できない。scopeが暗黙のcleanupを所有するleaseは明示Handle値なしでも保持できるが、
scopeからdetachしたleaseは、保持値のグラフに一意なHandleを必要とする。
contourと既に観測したHandleはbankの一時停止・再開で移動し、再発行しない。
入れ子の対話を処理する間、Native の private rollback は停止中の親フレームを
元の fiber に、各対話の実行フレームをそれぞれの activation に一度ずつ記録する。
復元では元の program と fiber を照合し、保存した対話の順に実行スロットを組み直す。
各フレームの保持値とレジストリは、同じ累積資源枠で検査する。

Presentation の資源bankは `Root` または完全な `DialogueActivationId` で識別する。
bank identityはtokenと動的scope ownerに含まれ、同じprogram・fiber・局所発行番号でも
異なるbankのlease／slotを操作できない。tokenのversion 1 payloadはartifact・resource・
execution・fiber・issuance・bank identityの厳密な6項目であり、bankを
省略したpayloadは受理しない。Dialogueが親fiberを借りる間も、実行frameがactivationの
bankを保持する。全bankのheaderを検査して一つのcustody contourへ統合した後にbodyを
読む。bankと回収待ちbodyは同じ所有者のrollbackへ含め、空になったbankの発行cursorを
再初期化しない。

Source の `Handle<Resource>` は、resource family ごとの Core producer と正確な
semantic type identity を保持する。型 owner の admission は exact、value class は
`PresentationHandle`、persistence は snapshot-only とする。wrapping と live／inert
admission は token の resource family も照合し、形状が正しい別 family の token を
拒否する。型を満たす token も、元の実 ledger による custody の検証を必要とする。

`SlotRef<Resource>` は同じ資源を所有せず、共有 `PresentationSlotAddress` の不変な
住所だけを運ぶ。Core の resource 別 producer と exact semantic type identity を
保持し、value class は plain、persistence は constant-and-snapshot とする。
payload は version 1、resource tag、target public ID、slot public ID の4 fieldで、
tag の幅・未知値・余分なfield・別familyの住所を拒否する。通常のCopy／captureと
保存復元は、保持される型引数の資源を移動・複製しない。

値の構築は元の型admission contextで行う。opaque headerとpayloadの借用viewを使って
完全なgraphのnode／string／byte上限と型を先に検査し、成功した後にだけtupleと
住所文字列を確保する。読取りもlive／inertの由来と正確な型ownerを同じ累積allowanceで
検査してから住所を複製する。拒否後は最初の失敗を保持し、allowanceを再初期化しない。

一つの実行scopeは、資源の発行元bankごとのgrantを保持する。別bankから移された資源も
同じ実scopeが所有でき、tokenの発行元bank・execution・fiber・issuanceは変更しない。
実行frameの登録先bankはscopeが保持するgrantとは別に、実際のRoot／Dialogue／親子の
実行関係から認証する。他bankのgrantを保持しても、そのbankでの発行権限は得ない。
scopeのversion 1 snapshotはbank順のgrant行を持ち、重複bankは後続grantのdecode前に
拒否する。空のgrant集合、bank keyとowner bankの不一致、実frame・lexical anchorとの
不一致は受理しない。scope終了では全bankのgrantと回収待ち容量を先に検査し、拒否時は
全grant・bodyを保持する。許可後はscopeのunwind順、同一scope内ではbank順で一度だけ
回収し、空になったscopeのbindingを除く。

scopeの外へ渡す値は、元のbankとtokenを保持したまま受け取り先の実grantへ移す。
同じ受け取り先grantがすでに所有するleaseは維持するが、独立に終了できる別scopeの
grantを受け取り先の代わりにはしない。terminal結果は元leaseをdetachし、保持値の
グラフに一意なHandleを残す。移管前に全token、実際の終了contour、受け取り先anchorと
発行cursorを検査し、回収待ち容量には外へ渡すbodyを含めない。終了grantの解放分は
受け取り先grantの容量に充当できる。拒否時は値・grant・cursorを移動せず、許可後は
終了したframeの残りの値を破棄してから、その結果を保持・保存する。

Presentation bodyへの所有権移動も既存のlive保持状態と同じbankで検査し、元の型・
function binding・候補body・Handle custodyがすべて成立してからscope束縛と発行へ進む。
失敗時は候補bodyを呼出側へ返し、既存のbody・slot・発行cursorを変更しない。
inert tokenのcodec読取りは、このledgerへの取付けやlive Handleの発行権限にはならない。

Presentation ledger とbank集合のlive／inertは同じ所有grammarを使い、state codec は
program leaseと信頼済みの資源上限を含めない。復元する実行contextの上限を適用し、
wireから上限を指定させない。bodyのreader／writerはinert storageだけに限定する。
bank identityのmapは順序付きrowで保存する。bank／scope／leaseの重複IDは二つ目の
bodyを読む前に拒否する。slot addressはbodyがない
leaseでも同じ構築条件とmetadata allowanceで検査し、headerの失敗は同じbankに保持する。
bodyのlive materializationへは、選択済みprogramとadmit済みSourceを含む元のrestore
contextをそのまま渡し、別programのleaseを拒否する。

AWBC の Presentation scope header は、実際の動的 fiber・frame と、その frame の
root または検証済み lexical scope 宣言と実行bankに束縛する。同じ宣言へ再入しても動的 grant を
再利用しない。live binding は元 program lease を保持し、serde reader／writer を持たない。
wire snapshot は inert な座標だけを保持し、元 ledger の grant と全 header を一つの
累積 admission で照合してから live binding へ変換する。header の入替・重複・偽造や
回収済み grant は復元権限にならない。ledger を伴わない scope exit／取消は、未回収の
grant を捨てずに型付きエラーを返す。

scope の一括回収は、実際の storage anchor と元 program／execution／fiber の grant、
重複のない owner 群、全 bank に共通の回収待ち容量を、最初の body 移動より前に検査する。
全対象が成立した後、callee／内側 scope からの指定された順序と、scope 内の発行順で
body を同じ bank 集合の回収待ちへ移し、grant を解除する。AWBC Product の lexical
`ExitScope` は、実行 owner から借用した bank を使い、scope を pop する前にこの回収を行う。
回収待ちへの移動も、元の実行 checkpoint と公開 save の保持 graph に含める。

line-task の `CancelAndJoin` は、command batch の準備で全対象子の実際の frame／scope と
累積回収容量を検査する。commit では同じ contour を排他的に借用し、command の記録や
最初の子の取り出しより前に、一括して回収する。子の格納順が異なっても取消 command の
順序を保ち、各子の中では callee／内側 scope から回収する。先行 batch から保持した
既存 action は、その commit queue の順序を保つ。body は元の bank 集合に残り、回収待ちの
保持値と token を公開 save／restore へ含める。

単独 Need と AwaitMany の取消は、元の program と実 fiber の scope contour を検査してから、
Need publication cursor の更新や対象 task event の queue からの取り出しへ進む。検査に
失敗した場合は、抽出中の AwaitMany state を同じ suspension へ戻し、publication と event を
次の試行へ保持する。準備する event と消費する event は同じ選択規則を使う。
Program Fanout は全 in-flight launch を保持中の state から借用して取消を検査し、後続の
取消を回収できない場合に、先行する Ready 値を転送しない。検査後は元の処理順を保ち、
scope の body を同じ bank 集合へ回収してから fiber を取消へ遷移させる。

AWBC fiberのversion 1保存grammarは実行bankを必須fieldとして持つ。Root入口はRoot、
Dialogue入口・line・callbackは完全なactivationのbankを選び、Program子fiberと継続は
生成元のbankを継承する。Productのmetadata admissionは、Root・子fiber・Dialogue内の
物理fiberをまとめて検査し、未割当／重複fiber、親bank不一致、重複namespace frontier、
未発行activationをbodyの検査・変換前に拒否する。fiberを持たないDialogue phaseも
namespaceを照合する。detached childや空bankが残る間は元activationのnamespaceを
保持し、compatible code replacementによって新artifactのbankへ再命名しない。

AWBC Productのprivate実行checkpointは、実際のRoot・子fiber・Dialogueを含む
完全なretained contourを検査してから、選択したinert fiberとbank集合を保持する。
registryから借用中のDialogueも、元のwithdrawalに固有のlive予約とtransactionを
照合して含める。予約は保存形やdigestへ入れない。checkpointは元program／Sourceと
同じadmissionを一度だけ復元へ移動し、新しいallowanceを発行しない。
元program・fiber・bankを照合し、body・grant・発行cursor・回収待ちbodyの候補を
復元してから置換する。公開saveの検査も同じ完全なretained contourを使う。

対話 frame と phase／closing／pending operation は live／inert 共通の owning grammar
を使い、inert specialization だけが Clone と serde reader を持つ。registry の元の
activation key、phase と結果、元 activation signature の capture、reveal 後の input、
content template の value slot と callback capture ABI を、live 値の構築前に照合する。
検証用に DialogueStore や中間の live frame snapshot を構築しない。全体の検証後は
既存の admitted projection を使い、各値の変換時に資源枠を更新しない。
一時的な `Transitioning` phase は codec と復元の両方で拒否する。
activation 中の fiber root は、元 content group の activation function と一致させる。
別の root として単体検証を通る fiber でも、この対応を置き換えられない。

AWBC Dialogueの親suspensionは、引き渡し前の入力packetと、引き渡し済みの
activation IDを別の状態として保持する。pending packetはtarget・補間値・effect・
captureを所有し、引き渡し後は実registry frameがそれらを所有する。親側に空の
packetを残さず、実frameのactivation key・content・結果・target型を、元の親fiberと
Dialogue命令へ照合する。対応する実frameのないID、受領状態でない親、別の受領IDを
live/private/public saveで拒否する。開始時の失敗は元の完全session checkpointへ戻し、
入力packet、bank、発行cursorを保持する。このgrammarもversion 1で更新する。

Native の fiber／frame、control kind と function return、formatter、Await／AwaitMany、
対話 frame／scope／pending operation は、それぞれ同じ owning grammar の live／inert
特殊化を使う。`RuntimeEnv` と `RootRuntime` も同じ構造を共有し、live owner に
無条件 Clone を与えない。AwaitMany の in-flight handle も inert descriptor に変換する。
Need publication の observer は、選択対象の通知群を元 program と Await handle の
outcome 型で、同じ資源枠を使ってすべて検証してから Copy／move する。
後続通知の拒否時にも先行する affine Ready、queue、観測済み cursor を保持する。
保存用 publication は affine 値も inert のまま保持できる。

Root の capture／restore は、状態値だけでなく queued event と committed command を
最初の値の変換前に検証する。元 executable の entry から binding／roles／policy を
借用し、保存側の metadata、nominal/layout、event sequence、command transition/index、
constructor／target／payload schema を照合する。親の累積資源枠に加え、entry 固有の
資源枠も Root 全体で累積する。資源検査後の schema relation と replay-safe 条件は
既存の borrowed value visitor を使い、Agent／predicate も live に戻して検証しない。
Root の値 inventory には、確定済み command の payload も含める。
durable Root snapshot と session snapshot も、それぞれ一つの owning grammar の
live／inert 特殊化を使う。live snapshot の無条件 Clone と直接の JSON reader／writer
は与えず、Root の entry／layout／type／資源検証は保存形態間で同じ実装を使う。
session の Root は executor snapshot に含め、外側に別の Root を保持しない。
wire の Root は `executor.state.root` に置き、save の version は `1` のまま更新する。
wire payload を元 program と Source lease に結び付けた inert image に変換してから、
Root・product・View・presentation を session の同じ資源枠で検証する。
Root と product の実行値は、旧 executor を破棄した後にだけ構築する。復元途中の
失敗では候補を破棄し、元の完全な inert image から旧 executor を戻す。
Product の復元 API は実行 owner を消費し、成功時は復元済み owner、失敗時は
元の owner とエラーを返す。保存された実フレームから構築し、起動用の空フレームや
仮の引数で代用しない。main fiber の identity は最初の割当 identity と照合する。
session は旧 executor 自身から選択した entry snapshot へ移り、後続の View／task
検証が失敗した場合も、その候補から元の完全な image へ戻す。復元専用に entry を
起動せず、元 program／Source と formatter を一貫して保持する。
session の storage generation と、完了済み frame が保持する過去の実行世代は
区別する。実行 pin は現在の実行世代と一致させ、pin を持たない完了済み executor
の復元で frame の世代を書き換えない。後続 event を受け取る Root や未完了 fiber
には pin を要求し、その実行が依存する generation を解放しない。
version 1 の session は現行 artifact、実行状態の型と layout を所有する generation、
表示を所有する generation を参照する。現行とは異なる必要な generation のみを、
generation ID の昇順で完全な artifact identity とともに保持する。再開する task の
相関と保持アセット値の発行元も同じ一覧を参照する。互換置換で元の実行 image が
解放されても、保持されたアセット値は元の identity を使う。冷間復元はその
artifact のアセットを照合する。実行 image の構築対象は実行・表示・dispatch の参照で決める。
実行が終了しても保持状態を復元するために必要な元の
executable は image を保持する。View の保存値は現在表示を所有する executable
で検証し、executor や task の値と同じ資源枠を共有する。
冷間復元では host が既に受理した artifact 群から各参照を完全な identity で選ぶ。
欠落、余分な世代参照、役割や identity の不一致を保持値の構築や外部 validator の
呼び出しより先に拒否する。元の実行 image をそのまま復元してから、照合済みの
View と dispatch 状態をまとめて公開する。
Native Player の `arcw run --runner native --session-load` では、参照される旧 AWFB を
それぞれ `--session-archive` で渡す。ホストはその保存が要求する世代のアセット
カタログを準備してから、保持されたハンドルを検証する。Native の外側の保存は
入力状態と次の論理 tick を保持し、復元後も同じ tick 番号から進める。
Native Player と headless の保存ファイルは、同じディレクトリに完全な内容を書き、
同期してから出力先を原子的に置き換える。読み込みはそれぞれの codec が定めた
バイト上限の内側で行う。
Root の復元拒否、fiber の executable／value 拒否、generation の不一致は、元の
所有境界を示す型付き error のまま session へ伝える。wire の構文／形状の decode
error と、program に束縛した後の復元 error をそれぞれ保持する。
durable Root の live／inert 共通 grammar は failure も保持する。failure は Ready
phase の現在の transition cursor に対応し、message と digest が一致しなければ
受け入れない。wire は failure が無い場合も明示的な `null` を要求する。
failure metadata は hash・state／message の複製前に資源検証し、検証に失敗した
状態取得はエラーとして返す。replay はそのエラーを Root の不在に変換せず、
failure を持つ Root や進行済み Root を初期状態として記録・再生しない。

Native Engine も live／inert で一つの owning grammar を使い、inert 特殊化だけに
Clone を与える。復元は外側が保持する元 Plan の lease を要求し、候補が同じ内容の
別 Plan を保持する場合も、metadata や値の構築より先に拒否する。
deferred child の対応は、子 fiber と対話 ledger から借用で検査し、保存側の別表を
正当性の根拠にしない。Engine の metadata、呼び出し結果、Need registry／通知、Root、
main／child frame の環境・観測値・stream・選択済み結果は、同じ親の資源枠で検査して
から、それらの値を変換する。function frame の callee context は環境の順序と照合し、
formatter の保持値はその位置の caller context と元 operand ABI で検査する。
Native の inert 環境はスコープ順、ローカルの完全・部分 storage、元の入力順、効果の
型情報、レジストリと破棄記録を保持する。保存した表示スコープの grant は発行元の台帳と、
それを保持するフレームの bank・スコープ位置を照合した後で元の Plan に結び直す。
Native の関数フレームは退避キューと、戻り方に対応する元の呼び出し命令の位置を
保持する。Flow のキューと台詞の activation cursor からの呼び出しは同じ方式で
元の命令から結果パターンを借りる。attached default から次の関数へ進む間も同じ
呼び出し元を保持する。
進行中の formatter は現在の operand の元コード位置と退避した caller queue を持つ。
完了マーカーはその frame を再開し、frame の operand を評価する。保存復元では
元 Plan の attempt と operand の順序を照合し、退避境界ごとにマーカーを検査する。
Native の pending work を保存するときは、元コードの body path と操作範囲、または
実行中の継続とその保持値を記録する。body path の親の件数をデコード中に制限し、
復元時は元 Plan の実コードと範囲、スコープ、継続の対応を照合する。
Native の inert control stack は scope の開始元、match guard、ループと呼び出しの
位置を保持する。対応する close は継続キューに残る。進行中の lexical exit は戻り値や
遷移先を保持し、scope は実行中の defer を保持する。復元は scope と close、defer の
frontier と子 fiber の対応を照合する。scope cleanup は元の登録命令の位置を保持し、
取消キーと実行する効果は Native と Structured AOT の両方で同じ Plan の命令から得る。
借り出した対話 activation も、元の transaction から親と同じ累積資源枠に入れる。
実行状態、入力、表示値、callback、待機中の操作、defer の捕捉値を live／inert
共通の借用検査に通し、セッション全体の検査後に保存または復元する。

Native の通常 Flow の defer packet は捕捉値を所有し、元 execution／fiber と
registration／capture ordinal が物理スロットを特定する。cleanup の子 fiber は
独立した local namespace を持つ。発行元の公開 lease は、受取りを認可する root
execution と実際の物理スロットを区別して保持する。packet から子の local へ
移す際も発行元 token を変えず、live／inert の両方で同じ所有対応を検査する。
捕捉値の保存は所有値の検査であり、unrestricted な複製の許可にはしない。

default の戻り先と保持 packet も、元 program と共有資源枠で照合する。
Native Await は、通常の待機と Pending observer 実行中に退避した待機を同じ形式で
保持する。Need と通知値は共有資源枠を使い、通知を元 Need の outcome・相関・cursor
順序と照合する。復元時は発行済みハンドルをセッションのタスク台帳と、観測位置を
通知履歴の frontier と照合する。Native AwaitMany の待機状態は元の命令の
位置を保持し、その宣言から子タスクの設定と結果の束縛を得る。保持 item／capture は
元 Plan の local declaration と実行中の呼び出し binding で型検査する。復元は
frontier・in-flight・result の対応を確認し、元の設定と保持引数から基底タスクと
実行中の子タスクの producer key を再計算して、発行済みの Need ハンドルと照合する。
Program fanout の待機状態は未移動の項目、実行中の worker と完了結果を保持する。
復元は基底タスクを担当 fiber の発行記録と、実行中の worker を元のタスク台帳と照合する。
この計上は pending operation／control／Await 全体や session の総予算を代替しない。

Native Choice の継続は元の命令位置と、選択済みなら option の番号を保持する。
復元時に番号を元の選択肢と照合し、再開時もその命令から表示項目、効果、遷移先を得る。
直接 HostCall の継続は元の命令位置、発行時の連番とタスク相関を保持する。
復元時に連番の範囲と重複を確認し、発行台帳のタスクを元の producer、結果型、要求内容に照合する。
返答 ID は元の公開 ID と連番から導く。元命令の結果型で返答を検査してから元のパターンに束縛する。

AWBC Product の直接 HostCall も、メイン、defer 子、台詞起動の各ファイバーで
停止中の命令、連番、発行相関を保持する。復元はファイバーの保持引数を元命令の
位置指定・名前付き・展開の順序で要求に投影し、結果型とともに同じ発行記録に照合する。
一つの発行連番または発行相関を複数ファイバーが所有する保存は拒否する。
台詞起動が返答を待つ間に要求を再提示するときは、同じ発行記録を使う。

Native ウィンドウは adapter から受け取った直接応答を Product の発行記録に結び付ける。
結果の型・所有権・共有資源枠を一括で検査してから応答を移管する。操作予算の境界で
応答を消費できないときは、元の発行記録が生きている間、その応答を保持する。
保存と復元は同じ発行座標・連番・タスク相関と元命令の結果型を照合する。復元後は
保持した応答を消費して進むため、adapter を再実行する必要がない。Native ウィンドウは
応答が未確定の adapter 呼び出しを含む保存・復元を拒否する。外部ホストが応答を管理する
セッションでは、元の停止状態を復元した後にそのホストが応答を渡せる。

Native の保存用ファイバーは、親子関係、実行 ID と実行フレームを保持する。フレームの
コード位置、継続、ローカル値、保留中の結果は、セッションが選んだ元の Plan に結び付けて
検査する。ストリームは各行の識別子で扱い、同じ識別子が複数ある保存データは拒否する。

Native の台詞フレームは結果を束縛する元の `Dialogue` 命令の位置を保持する。
復元時は位置を元の Plan に結び直し、命令が保持する台詞コンテンツ、行タスクと
結果型を照合する。結果の確定・取消時の結果選択・親への引き渡しでは、その命令の
結果パターンを借りる。

Native の台詞台帳は、フレームと行タスクの進行、入力キュー、待機中の命令を保存する。
台詞フレーム内の実行状態は、復元を受け持つ Engine の元 Plan で検査する。行タスクの
待機作業、保持済みの結果型と値、ホスト呼び出しと表示コマンドの発行を、元の行タスクと
台帳に照合した後に実行状態を組み直す。

Program の子ファイバーは元の命令位置と発行相関を保持する。元の命令から得たタスク計画を、
タスク台帳の実行中の受領票に照合する。各受領票の所有ファイバーは一つとし、完了前に
フレームが保持する結果は同じ受領票の結果型と型引数で検査する。

台詞の起動中も、直接 HostCall は停止中の命令位置と発行相関を保持する。台詞の状態を
確定できることを確認してから要求を台帳に登録する。復元では通常の HostCall と同じ
連番とタスク台帳を照合し、返答を元の命令の結果型とパターンで処理する。
俳優の取得、外見変更、音声開始を待つ場合は、発行済みの表示コマンドと保持ハンドルが
停止中の命令に対応するかを確認する。結果の束縛先と音声のハンドルサイトは元の台詞命令から得る。

所有する保存欄は affine 値を inert のまま保持できる。資源・型・元 storage の検査は
Copy 用の入口と共有し、Copy を要求する入口には unrestricted 条件を残す。
Need descriptor の検証済み入力は、TaskSpec が所有する outcome／payload の規則を
再利用して射影し、値ごとの既定資源枠を作り直さない。単体入口は自分の資源枠で
検証してから同じ射影へ進み、親が明示した資源方針を途中で置き換えない。

対話の line-task reducer と execution lane も、それぞれ一つの owning grammar の
live／inert 特殊化を使い、Product wire は Core の inert 型をそのまま使う。
reducer の collection／work 予算を親の資源枠で検査してから、元 content group の
node／phase／scheduled scope と、activation の結果・取消・journal custody を
借用参照で照合する。検証用 snapshot の構築や、保存値を live に戻す処理は行わない。
Native は全 active frame の inbox と reducer を検査してから、最初の frame 値を変換する。
activation／content／task group は元 program と対応させる。Product の reducer wire の
node は Core の型付き identity を保持し、version 1 の形を直接更新する。
旧 reducer DTO とその変換・reader は保持しない。

行タスクの取消元は、元の入力 action または台詞の継続を所有する Program 子である。
action による取消は元 plan の action と work を照合する。Program 取消で閉じる台詞は、
元 activation を受け取る子の取消状態を照合する。子は台詞を閉じて台詞側の cleanup を
終えた後に自身の cleanup を実行する。台詞の撤収通知は元 activation に結び付き、その表示と入力経路を解放する。

attached default の実行中に停止した callable の pending packet は、Native
rollback と AWBC fiber で一つの inert carrier を使う。元の callable state の
default capture と後続 transition が、各 retained／argument slot の値の有無を
決める。全 slot の presence mask を確認してから、残る値を state が保持する
original 型IDで検証し、最初の値を複製・構築する。移動済み slot は空のまま
保持する。default の復帰先はその state の original body と照合する。
AWBC は全 frame の register と pending packet に同じ累積 value resource
allowance を渡す。Native の packet も同じ入力 grammar と value relation を使う。
packet の decode は executable lease を発行せず、復元は外側の保存 owner が
選択した元の immutable program を要求する。pending packet の value byte count は
frame／session wire 全体の byte grammar の検証を代替しない。

lazy context の Result cause／Option absence も、一つの generic carrier で
live と inert を表す。serde は Core の inert value projection だけを読み書きし、
live packet の context-free reader／writer と別の AWBC context DTO を残さない。
capture／restore は元の caller・return cursor・intrinsic signature・callback
state／body を照合してから、signature の source 型行が保持する builtin case の
payload tuple と元の field 型IDを選ぶ。source／tuple の scope と cause の型は、
candidate provenance から独立した caller の immutable binding で検証する。
この照合は通常の live return 検証と同じ owner を使い、全 frame の register と
pending 値の累積 resource admission に接続する。保存された実際の cause だけが
value node と encoded-byte を消費し、absence は値を構築しない。source の metadata
work は同じ allowance を消費する。型検査のために receiver／Tuple／Unit を
合成せず、source／cause の資源・型エラーを構造付きで保持する。

formatter の instruction state と nested Flow attempt は、共通の source-order
staging grammar を live／inert に使う。inert projection だけが private codec を
持ち、live state の直接 serde reader／writer と別 snapshot DTO を残さない。
Flow attempt の進行は `Idle`／`Evaluating(parameter, scope-depth, failure)` で
表し、parameter の無い active failure／scope-depth は構築できない。owned 契約は
version `1` のままこの shape に揃え、旧 reader を並行して残さない。
capture／restore は元 instruction の operand manifest／function signature が保持
する元の型IDと frame の immutable binding を使い、全 frame の register／pending
値と同じ allowance で staged 値を検証してから projection／構築を始める。
未到達 slot と metadata の work、locale／failure の string 上限、active attempt の
completion instruction 検索もこの検証に含める。metadata は value node／byte として
合成せず、frame wire 全体の byte grammar の検証とは区別する。

frame register の value-dependent Copy 保証は、元 program の verifier dataflow を
停止位置の function／block／instruction offset で照合する。最内 frame は現在の
cursor、呼出元 frame は直下 callee の元 return point を使い、異なる function の
cursor を受け入れない。Unrestricted を証明された register は実際の全 descendant
が Copy であることを live／inert 共通の資源 traversal 内で再検証してから、保存用の
複製または復元用の構築を始める。保存側の独立した Copy-proof catalog は保持しない。
同じ元の proof にある tuple／record の子、callable capture、variant payload、
sequence element の保証と producer が確定した shape も照合する。全体が affine
でも Copy の子の保証を省かず、部分 move 後は残存する子を検証する。後の削除で
Copy 保証の根拠になる sequence の個数も含み、未知の個数に仮の prefix を足さない。
この借用 relation は既存の値 grammar と残りの validation-work を使い、
node／encoded-byte の枠を再発行・二重消費しない。affine な兄弟要素は保持できる。

lexical scope・cleanup・scoped defer は一つの generic grammar を live／inert に使う。
private codec capability は Core の inert value carrier だけに実装し、live serde
reader／writer と別の AWBC scope DTO は持たない。scoped defer は登録した元の
instruction cursor を保持し、RegisterDefer の site・outcome・CurrentScope・capture
register inventory と original verifier の lexical scope stack に照合する。
復元時は、捕捉値の有無にかかわらず、各 scoped defer の登録 ID が元の対話で
発行済みであり、その対話が保持する他の root／scoped defer と重複しないことを検証する。
実行中の scoped defer は、登録したファイバー、フレーム、lexical scope と登録 ID、
defer site を保持する。復元では、その対話で保持している元の scope が同じ登録を
実行中であることを照合する。実行条件に合わず解放応答を待つ捕捉値は、解放が確定するまで
元の登録 ID に結び付ける。
実際の capture graph は一度だけ資源計上し、元の frame slot 型IDと defer signature
型IDの両方を immutable frame binding で検証する。Copy 値の重複 capture は許可し、
affine 値の重複は拒否する。cleanup は元の RegisterCleanup instruction cursor と
引数だけを保持し、key／effect plan／argument register inventory は元 instruction
から借用する。保存済みの複製 key／effect は持たない。元 frame slot と effect
signature の型IDを immutable binding で照合し、登録地点の lexical scope を検証する。
key による取消と terminal unwind は全対象 inventory の admission を先に完了し、
後続 packet の不正で先行 packet を除去・dispatch しない。key／failure の文字列、
collection count、registration identity、in-flight／release の site・token inventory
も全 frame の register／pending／formatter と同じ allowance で、最初の projection／
構築より前に検証する。VM の cleanup と scoped defer の producer も同じ owning
input rule を使って metadata コピーと registration commit より前に検証する。
LineRoot defer は line owner が管理し、producer の無い frame root_defers は残さない。
VM の instruction input transfer は frame owner に置き、全入力の元 layout 型行・
immutable binding・資源上限・Copy custody を検証してから、重複 Copy register の
必要なコピーをすべて準備する。各 source register は最後の occurrence で一度だけ
移動する。後続入力や Copy の検証失敗は、先行 register の移動より前に返す。
これらの value byte count は frame／session wire 全体の byte admission を代替しない。

terminal result は `FiberTerminalValue<V>` の単一 grammar を使い、inert carrier
だけに codec を与える。保持中の payload、payload の無い completion、caller／line
owner へ転送済みの状態を別の variant で表す。転送を `Returned(None)` で表さない。
snapshot projection／restore は status・suspension・terminal・return label の形を
構築前に検証し、terminal graph と label／trap message は全 frame と同じ allowance
に入れる。通常の result は元の root frame signature と immutable binding、frame を
切り離した Program result は元の pure-program binding の signature が型 authority
となる。dialogue result は verifier と共通の元 program の line-group ownership に
照合する。payload の無い状態を検証するための synthetic value は構築しない。

stream queue は `FiberStreamState<V>` の単一 grammar を使い、inert carrier だけに
codec を与える。非 Empty fiber の stream inventory は元 program の stream table と
同じ長さで、各 ordinal の plan ID がその ordinal に一致する。欠落・重複・並び替え・
未知 ID と、emitted count より長い queue を、queue descendant の検証前に拒否する。
queue item の実 graph は全 frame と共通の allowance に一度だけ計上し、再帰的 Copy
custody と元 stream plan の item 型IDを、projection／live 構築前に検証する。
VM の yield は同じ indexed inventory、closed 状態、checked emission counter、queue
資源上限、item 型と元 register layout を検証してから Copy と transfer を行う。
queue の欠落時に item を捨てたり、counter を飽和させたりしない。close は同じ indexed
owner を使う。これらの value byte count は fiber／session wire 全体の検証と区別する。

対話の activation・result・scheduled custody・defer registration は、live と inert が
同じ所有型の grammar を使う。inert specialization にだけ serde reader と Clone を
与え、live の capture packet や activation owner を複製しない。registry は全 entry の
identity・command journal・custody と retained 値を借用して検証してから、最初の
frame copy／live line 構築へ進む。戻り値は元 Native／AWBC の型ID、defer capture は
元 site が指す function の入力順・arity・型と Unit 戻り値に照合する。値・部分場所の
header・型関係は同じ resource bank を使い、途中の failure を後続 phase で消さない。
部分場所の header traversal は schema の metadata depth／work を使い、完全値の
nesting／sequence 上限を代用しない。残る initialized 値は部分場所の元の深さで計上する。
affine handle の kind・token・物理 storage path は共通の borrowed value view から
検査し、inert の token 検査のために live handle を構築しない。

AwaitMany の進捗は `FiberAwaitManyState<V, N>` と `FiberAwaitManyInFlight<N>` の
単一 grammar に保持し、Core の inert value／Need carrier だけに codec を与える。
元の到達済み AwaitMany terminator・resume point・plan・binding を構築前に照合し、
launch index、in-flight index の一意性と上限、index に対応した pending／result の
partition を検証する。capture は元 frame slot、base request signature、child request
signature の型行を immutable frame binding で照合する。item／result の元の型行を
検証し、capture／item の再帰的 Copy 条件、collection count、空 result slot の work
も共通 allowance に入る。result はその所有権を保持する。
producer key は元 AWBC task-plan の借用 argument view から導出し、保存 request の
clone や検証用の TaskSpec／RuntimeValue を構築しない。Need の origin・policy・outcome・
correlation の規則は共通 owner に置き、inert request の live 構築より前に適用する。
generation rebind は future launch に適用するため、collector と既存 child の個々の
receipt は保持し、両者の generation が同じであることは要求しない。VM は source と
capture の batch 全体を検証してから capture をコピーし、source register を一度移動する。
TaskSpec<P> と HostTaskRequest<P> は live payload と inert payload の共通 grammar を
所有し、HTTP／Wasm の payload-bearing request も同じ型を使う。別の saved spec／
request enum と reader は持たない。Custom の optional named arguments と manifest
contract は、この共通 request grammar の default／omission 規則に揃える。

TaskSubmission<P>、TaskEvent<P>、RuntimeNeedProducerState<P> と producer registry の
argument／launch は同じ storage-parameterized owner を使う。live event と Ready
state に Clone や serde reader は与えず、保存用 specialization だけが inert 値を
保持する。Native rollback と AWBC Product の in-memory Need registry は同じ inert
grammar を使う。永続 journal も Need registry が所有する。保存側の Source assertion は
enclosing executable の元の plan 行を選ぶ。wire の全 journal table と launch argument
の件数を Source 照合より前に検査する。argument の型・Copy 条件、元 TaskSpec、Ready の
outcome、正確な correlation、join／ordinal／invocation frontier を live 投影より前に
検証する。
JoinSameKey の Ready は再帰的に Copy を満たし、AlwaysStart の affine Ready は
その値を借用して検証し、復元後も一度だけ waiter に移動する。

queued event と Need state の outcome 照合は enclosing retained admission の
node／byte／relation-work bank を共有する。有限 standalone 型は同じ descriptor
visitor と RuntimeCheckedType の既存 matcher で検証し、Choice の次の候補に進んでも
最初の work failure を保持する。program outcome は元の executable lease と型行を
借用し、同じ scalar 型を宣言する別 program を authority として受け入れない。

Need の resource traversal は要求値だけでなく correlation／origin、producer の
retained fields、generation、class、priority、cancel scope、outcome、debug label と
全14 Host request family の metadata を計上する。path／text／id／operation／header／
env／argument name と raw byte buffer の長さを、live・inert で同じ owner が検証する。
standalone outcome の有限型も、collection／depth／node／string と共有 work の制限を
検証してから semantic identity を計算・複製する。program-owned 型を standalone
predicate に置き換えない。Need semantic identity の canonical transcript は変えない。

保存 spec の projection／restore は descriptor と全 request value を一つの allowance
で preflight し、program outcome の元の型行と全 request value の program storage
を照合してから値の変換を開始する。最初の payload の変換で上限を再発行しない。
Need carrier 構築と launch journal の admission
にも同じ規則を接続し、submission の元の handle correlation を live request 構築前に
照合する。descriptor failure は後続 value admission にも同じ first error として残る。
この計上は retained storage の logical snapshot grammar であり、frame／session の
wire 全体の byte count と各 program の request type／expected-key／View capability の
admission は、それぞれの owning boundary で別に成立させる。

Core の live value capture は、DTO を組み立てる前に借用値の snapshot grammar
を traversal し、depth・node・collection・string・validation-work と、その
grammar の encoded-byte 上限を検証する。program-bound capture は選択された
`RuntimeSchemaLimits` を受け取り、既定入口は engine の既存 policy を使う。
iterator／opaque を直接保存する入口も同じ grammar を使う。空の columnar
storage の metadata と宣言 effect 解も共有 work allowance を消費する。
owned snapshot は affine opaque の custody を保持し、unrestricted capture は
複製前にその所有権を拒否する。Need descriptor 全体や frame／session の総予算は
各 owner が接続する検証境界であり、値の grammar の byte 計上とは区別する。

Iterator witness の live receiver は original executable lease を保持する。
`next` の method identity、唯一の mutable receiver parameter、builtin Option の
item 型をその program の型・signature・frame layout から読み、receiver state と
保存場所の Iterator item 型を照合する。context-free decode はこの lease を発行
しない。Range iterator は元の整数幅と end、current、inclusive、done を保持し、
inclusive な最大値を返した後の `end + 1` を正当な終端カーソルとして扱う。
live／snapshot admission は同じ grammar で Witness の state と Range の全 header
を encoded-byte budget に含め、偽造 bound・cursor・早すぎる done を拒否する。
Native の `for` が保持する継続は、元の操作から iterator の根拠を読む。builtin
では元の iterator 型と Range／列挙値の表現を照合する。witness では元の操作が
選んだ正確な `next` と、そのメソッドの receiver を照合する。保持値を
構築する前に、復元が使用する共通の allowance で検査する。
内部保存からの復元では、内側から順にループフレームと継続キューの元操作を
照合する。関数呼び出しや formatter が退避したキューも、それぞれのフレームに
照合する。実行時は継続を取り出した時点で現在のループを照合する。
スコープを巻き戻すときは、終了するループの継続をそのフレームと一緒に退役させる。

durable root の保存値も Core DTO を使う。active entry の identity・kind・binding
から original program の stateful roles を選び、state/event identity と layout を
照合してから復元する。state payload はその role の original 型グラフと root
limits で検証する。live root state と in-memory root snapshot の serde reader を
残さず、保存 wire の version は `1` を維持する。

observation は `RuntimeObservationState<P>` の単一 grammar を使い、保存値は
Core の inert value specialization とする。live observation の serde reader は
持たない。signal／metric の名前と値、log／event／call の文字列と行 inventory を
同じ retained admission で検証してから最初の payload を複製・構築する。
Copy と元 program の lease は inert のまま照合し、構築後の所有権検査へ延期しない。
Product の main／child Fiber と observation も、その owner の同じ資源枠へ接続する。
復帰 metadata の declaration／capture／operand 照合は同じ validation-work を使い、
payload を metadata 検査で重複して計上しない。value が空の継続も work 上限を消費する。
資源枠への接続は Copy／実行 capability を発行せず、外側の wire byte grammar を
検証する責務は enclosing codec に残る。

Product の queued `Ready` は、保持された task admission の完全な correlation から
outcome を選び、既存の `BoundTaskOutcome` で検証してから保存・復元結果を公開する。
program outcome は選択中の immutable executable に束縛し、standalone outcome は
既存の有限 predicate を使う。欠落・不一致・重複 admission は復元を拒否する。
この検証は inert save と直接の live snapshot restore の両方に適用する。

固定 byte-array atom の `TaskId` を JSON object key にしない。
`task_publications` の version `1` JSON は、task identity の昇順の
`[TaskId, TaskPublicationCursor]` row 配列として保存する。
decode は重複・順序逆転・旧 object grammar を拒否し、別の reader を残さない。

表示フレームの effective configuration は、元の generation-admitted
`CharacterDialogue` と executable lease を保持する。Style／RichText／custom／
capture を失う表示用の field projection から保存値を再構成しない。
`LineDisplayFrameSnapshot` と stage observation は、同じ display/source metadata
に Core の inert value carrier を接続する。セッションの dialogue store と View
text output、bundle の retained display-frame resource もこの carrier を使う。
live frame／stage の Serialize はこの wire を生成し、live configuration の
context-free Deserialize は提供しない。

復元は original executable と generation schema で CharacterDialogue の全 role
と custom field を再検証し、config digest・Character identity・元の Style と
stylesheet の一致を確認する。generation schema を持つセッションを standalone
configuration に downgrade する保存値は拒否する。正当な standalone 描画入力は
program-owned descendant を構築できない Core の共通 decoder を使う。
保存・復元・observation の contract version は引き続き `1`。

表示フレーム内の role/custom／Content callback／fallback Style も、既存の
session catalog validator に借用値のまま渡してから live executor／View の復元を
開始する。wire は inert root／Product／View／presentation、in-memory snapshot は
同じ各 owner の保持値を走査する。Copy・型・資源の借用 admission が catalog
callback に先行し、catalog の拒否は既存 session の owner を移動・破棄しない。
この型検証には、保持値の expected type を供給する元 frame の function・layout・
invocation binding の照合も含む。不正な frame は外部 callback より前に拒否する。
catalog はこの借用検証後、live payload／frame の構築と既存 owner の移動より前に
検証する。
save DTO を元の program／Source に結び付ける操作は、未信頼の inert image を
返す。この binding は frame の admission や実行能力を発行しない。完全な
retained group の検証は復元側が所有し、binding 側で独立した全量検証の予算を
発行して session の共有予算を置き換えない。
各復元入口は catalog を一度検証し、復元後に同じ callback を再実行しない。表示文字列から
Content を再構成せず、元の Content envelope と捕捉値を保持する。
カタログ検証の callback は Core の read-only `RuntimeBorrowedValue` を受け取る。
この参照は既存の logical codec の tuple・sequence・scalar・opaque header と
payload を公開し、子の live／inert provenance を保持する。表示フレームの
typed Content を検証用 carrier に複製せず、同じ asset-handle codec が live と
inert の両方を検査する。参照の取得は executable lease や復元の許可を発行しない。

画像・音声の保持値は元の generation と完全な artifact identity のカタログから
エンコード済みのバイト列を借りる。デコードの前に保存済みダイジェストを照合し、
欠落を記録した結果にはカタログ上の欠落を要求する。一致した素材は元のデコードと
メタデータ検査を通す。復元の検証は借用のまま行い、利用側が素材バイト列を要求した
ときに所有バッファを作る。

Style の reusable property codec もこの参照を使い、元の generation role が
要求する outer／payload 型と、presentation catalog の property domain を確認する。
保存データの property も同じ grammar で列挙値・単位・数値範囲・PublicId を検証する。
property の所有値を作る decoder は全 field の借用検証後にのみ文字列・ID・row を構築する。

直接の live session snapshot も、wire の frame producer と同じ original
program／generation admission を通してから presentation をコピー・公開する。
dialogue 履歴と View の Character display name／Content frame は同じ owning
traversal で検証する。fallback Style は保存側も元の generation role で検証する。
Content の owning constructor と borrowed decoder／evaluated-binding producer は、
failure policy と callback の affine descendant をコピー前に拒否する。
既存の Content node budget は callback の元の retained value graph も計上する。

Snapshot の値 admission は既存の logical-value visitor と byte count を使い、
encoded-byte 上限を graph 全体で検証する。検証だけの caller は transcript を
割り当てない。Need の要求値は元の借用値を走査し、outcome 型とは分けて同じ
node・depth・collection・string・byte 予算に計上する。Need の outcome identity は
Native と AWBC の両方で original program の型行に照合する。

Range の幅は元の bound に基づく owning value の検証を Native と AWBC が共有する。
Values iterator の snapshot は残りの各要素を original item 型で検証する。
snapshot の byte 計上は Range の bound と inclusive flag、Values iterator の長さ、
callable の state/header と retained 値を含む。Engine の専用 iterator rollback
復元も private constructor の前に Core の同じ graph policy を適用する。

strict typed JSON save は、型付き DTO を構築する前に JSON codec の共通 parser
と既存 DecodeBudget で input・depth・node・collection・string を検証する。
同じ parser の検証出力は value graph を保持せず、duplicate key の照合に必要な
key だけを保持する。未知 field・重複 key・末尾 data の拒否を維持し、検証後の
型付き decoder は元の bytes を読む。wide integer と float bit を検証のために
再エンコードしない。早期拒否の構造化 kind・path は decode context が保持する。

envelope の schema・codec・payload は `SaveEnvelope` の同じ grammar を借用値で
読み、UTF-8・長さ・checksum・末尾 data を所有値への投影前に検証する。typed JSON
reader は JSON の input-length 上限も envelope の payload 長に適用し、元の payload
slice を直接検証・decode する。通常の owned envelope decoder は同じ借用検証の
成功後にだけ header と payload をコピーする。

読み書きの envelope 上限は `SaveEnvelopeLimits` が所有し、decode context は
`SaveDecodeOptions.envelope` に保持する。既定値は envelope 512 MiB、payload
256 MiB、schema ID 1024 bytes、codec ID 256 bytes とする。wire の長さは
引き続き u32、契約 version は `1` とする。

typed JSON の出力は一つの envelope buffer に直接書く。header の上限は
Serialize 呼び出し前に検証し、payload と全体の byte 上限は escape 後の実際の
書き込みに適用する。buffer の増量・コピーはその書き込みが両方の上限内である
ことを確認してから行い、checksum は同じ buffer の完成した payload から計算する。
最初の出力失敗は encoder が保持し、serializer が途中のエラーを無視しても部分的な
保存データを返さない。payload bytes が既に存在する envelope の出力は、既知の
全長を出力 buffer の確保前に検証する。

汎用 codec が返した動的 `Value` は、migration や shape 変換より先に借用のまま
`DecodeLimits` で検証する。migration が返す新しい値も、型変換と公開の前に
同じ上限で検証する。値全体で node 数と collection item 数を累積し、子や sibling
ごとに上限を再発行しない。各 `Value` が一つの logical node、sequence／tuple の
要素と map／record の entry が collection item となる。record 名と enum tag は
追加の値 node にせず、複製して error path に入れる前に UTF-8 byte 上限を調べる。
wire の parse-time node と typed value の logical node はそれぞれの grammar で数え、
型の検証のために synthetic な wire 表現を作らない。
## Agent replay

Agent actions are replayed as semantic actions when possible.

```bash
arcw agent script replay traces/bug.arcwx --json
```

汎用 codec の書き込みは `EncodeOptions::encode_value` が所有する。`Codec::encode_to`
は、呼び出し元から借りた append-only の `EncodeBuffer` へ書き込み、完成済みの
無制限な `Vec<u8>` を返さない。既定の encoded-output 上限は 256 MiB とする。
各 append は累積長と overflow を検査してから reserve/copy し、capacity の成長要求も
上限内に留める。最初の書き込み失敗は終端状態であり、codec がエラーを捕捉して
成功を返しても部分的な出力を公開しない。binary writer と text formatter は同じ
メモリ所有型を使い、具体的なファイルやネットワークへの I/O は行わない。

`SaveEnvelopeLimits::encode_value` は schema/codec ID と header を先に検証し、
payload 上限、envelope の残容量、u32 wire 長、address 空間の最小値を codec の
output allowance とする。checksum と最終 header は完全な payload が成立してから
確定する。TOML は bounded formatter へ table/array/scalar を直接出力し、encoded
文書全体の String を先に生成しない。nested table は inline table として表現する。
