# 対戦（アリーナ）

`bmz-arena-proto` と `bmz-arena` は、2〜8席の対戦で端末同士が交わすメッセージと、その進行を決める状態機械です。
ソケット、ファイル、時計、乱数、画面には触れません。
中継との接続、`bmz-player` への組み込み、表示は含みません。
設計は [PR #321](https://github.com/hyrorre/bmz-player/pull/321) の設計書にあります。

## crate の役割

| crate | 内容 |
| --- | --- |
| `bmz-arena-proto` | `PeerMessage`（`Attempt { attempt_id, body }` の封筒を含む）、識別子（`Seat`、`AttemptId`、`Conn` ほか）、部屋の状態（`RoomState`）、部屋の条件（`RoomRules`）、譜面と判定列の型（`ChartInfo`、`PlayTrack` ほか）、分岐のハッシュ（`branch_hash`）、中継との通信型（`ToRelay`、`FromRelay`、`Welcome`、`SeatInfo`、`CloseReason`、`Recipient`） |
| `bmz-arena` | `Session`。`handle(now, Input)`、`poll(now)`、`next_deadline()`、`snapshot()` だけを公開します |

未知の `type` と未知のフィールドは読み捨てます。新しい値を足しても古い端末は止まりません。

## 進行の決め方

`Session` の中身は、役割ごとに次の3つに分かれます。

| 部品 | 持つ端末 | 役割 |
| --- | --- | --- |
| `Match` | ホストだけ | 提案から確定までの進行（`Idle`、`Proposed`、`Confirming`、`Preparing`、`Loading`、`Released`、`Playing`、`Aborting`、`Finished`）。期限、勝敗の事実（`Facts`）、確定通知の元になる記録を持つ |
| `LocalPlay` | 全端末 | 自分の端末の開始手順と演奏（`Idle`、`Reserving`〜`Releasing`、`Playing`、`Dropping`）。BMZ との受け渡しはここだけが行う |
| 席の表 | 全端末 | 各席の `Link`（`Up { conn }` か `Down`）と `Presence`。中継の通知（`Joined`、`Left`、`Down`、`Up`、`Welcome`）だけで更新する |

`RoomState`（`State` で全員へ配る表示用の値）は、ホストの `Match`、席の表、集計から**生成**します。
ホストは生成した値が前回送ったものと違うときだけ `host_seq` を1つ進めて `State` を送ります。
メンバーは `State` を写すだけで、自分の判断で部屋の状態を変えません。
`revision` は端末ごとの表示用の版で、`snapshot()` の内容が変わったときだけ進みます。`StateChanged` は1回の入力につき最大1回です。

メンバーは操作をホストに要求して `ActionResult` を待ちます。
勝敗は `decide(attempt, facts)` という純粋な関数だけが決めます。時刻にも到着順にも依らず、全員の終了がそろうか結果の期限が来るまで確定しません。

`Session` に現在時刻と乱数の源を外から渡します。同じ入力列からは同じ出力列が得られます。
テストでは `tests/common` の `Net`（中継の模型）が時刻と配送を握り、実時間を待ちません。

## フェーズ

| フェーズ | 内容 | 次 |
| --- | --- | --- |
| `Idle` | 選曲待ち | `Proposed` |
| `Proposed` | 提案済み。全員の所持確認を待つ | `Confirm`、`Idle` |
| `Confirm` | 全員の準備OKを待つ | `Starting`、`Idle` |
| `Starting` | 開始手順（下表） | `Playing`、`Aborting`、`Finished`（無効） |
| `Aborting` | 全員へ `Abort` を送り、`Aborted` を待つ | `Idle` |
| `Playing` | 全員の演奏中 | `Finished` |
| `Finished` | 勝敗か無効が確定 | `Idle`（次のラウンド） |

メッセージは `PeerMessage::Attempt { attempt_id, body }` の封筒で送ります。
受け取った端末は、内容を見る前に `admit` という1つの関数で照合します（送り手の席と `conn`、メッセージの種類と宛先、試行の番号と `floor`）。個々の処理は照合をしません。

## 開始手順

| 段階 | ホストが送る | 各端末の応答 | 失敗したとき |
| --- | --- | --- | --- |
| `Preparing` | `Prepare` | `PrepareStart` を BMZ へ。`Prepared` | 全員中止 |
| `Loading` | `Load` | `StartChart`（保持つき）、`PlayStart`、`StartReady` | 全員中止 |
| `Released` | `Release`（解除時刻は席ごとにずらす） | `ReleaseStart`、`PlayStarted`、`Started` | 無効試合。開始済みの席は演奏を続ける |

`Loading` の検査は、全員の `PlayStart` がそろったときにホストが行います。次のどれかなら、解除の前に全員中止します。

- 部屋の条件に反する選択（`rules_violation`。S-RANDOM の方式IDが無い場合を含む）
- 提案のときの予定値と、適用された値が違う（`options_mismatch`）
- 同一配置を求める部屋で、配置のハッシュが違う（`layout_mismatch`）
- 分岐のハッシュ（`branch_hash`）が違う、または小文字16進64桁でない（`branch_mismatch`。古い端末が送らなかった場合を含む）

`branch_hash` は、`#RANDOM` と `#SWITCH` で実際に選ばれた値の列を、同一配置の指定とは無関係に常に照合するための値です。
SHA-256 に、`random` の個数（`u64` リトルエンディアン）、各値（`i32` リトルエンディアン）、`switches` の個数（`u64`）、各値（`u64`）を、記録された順のまま与えて小文字16進64桁にします。
分岐の無い譜面と BMSON はどちらも空で、値は `374708fff7719dd5979ec875d56cd2286f6d3cf7ec317a3b25632aab28ec37bb` です。

解除の前に失敗した場合は全員が予約を捨てます。解除の後は巻き戻しません。
1つの試行で1席が登録できる演奏は1回です。別の `play_id` は無視します。

## 勝敗

`decide` は次の順で判定します。席は、手動中断・退室・15秒超過の切断を「棄権相当」、結果の届いた席を「結果あり」、終了の知らせが無い席を「未終了」と分けます。

- 開始していない席に失敗か終了がある、または開始の期限切れなら無効です。
- 全員の終了がそろうまで確定しません。片方が先に棄権しても、相手の終了（結果、中断、期限）を待ってから1回だけ確定します。
- 全員が棄権相当なら**無効**で、ラウンドを消費しません（両者が同時に中断しても、時間差でも、中断と切断の混在でも同じです）。
- 棄権相当でない席のうち EX スコアが最大の席が1席なら勝ち、複数なら引き分けです。棄権相当の席は `forfeits` に入り、相手の勝ちです。
- 途中の FAILED と最後のノーツ後の終了は通常の結果です。
- 満点（`max_ex`）を超える EX の結果は受け取りません。
- 結果の期限は、解除決定、`lead_ms`、譜面の終了時刻、猶予の合計です。期限までに結果が無ければ、判定列がそろっている席は判定列の EX で確定し、欠けていれば無効試合です。
- 確定した試行で `Decided` のときだけ、`scores`、`draws`、`history` を更新します。`Void` は理由を `notice` に入れ、ラウンドを消費しません。

### 結果の確定通知

ホストは、解除の後に終わった試行（`Decided` と `Void` の両方）を `Settled { attempt_id, record }` で全席へ知らせます。
全端末の `RoundFinished` は、この通知か、ホスト自身の確定か、閉室（`HostLeft`、`HostLost`）からだけ出ます。`State` の `outcome` からは出しません。
このため、**`RoundFinished` が次の選曲の後に出ることがあります**。通知を受け取った端末は、次の選曲に進んでいても処理します。
受け取った端末は、1つの試行につき `RoundFinished` を1回だけ出し、すでに出していても、毎回 `SettledAck` を返します（受領確認だけが欠けて再送されたとき、二重に表示しないため）。
ホストは、受領確認の無い席へ `Sync` の応答と `Beat` のたびに送り直します（新しい16件まで）。

## 期限の現在値

`Timeouts::default()` の値です。設計書の例示値で、実測前です。

| 項目 | 値 |
| --- | --- |
| 要求への応答、再同期 | 5秒、5秒 |
| 所持確認 | 10秒 |
| 予約 | 5秒 |
| 読み込み | 60秒 |
| 解除後の開始確認 | 10秒 |
| 中止の確認 | 5秒 |
| 演奏中の再接続（席） | 15秒（ちょうど15秒は期限切れ。ホストもメンバーも同じ） |
| ホストの切断 | 15秒未満は通常、15秒以上30秒未満で棄権、30秒で中継が閉室（`HostLost`） |
| 結果の猶予 | 15秒 |
| ホストの `Beat` | 5秒ごと |

席の保持（30秒）と閉室は中継が決めます。`Session` は自分の回線の時間を数えません。

## 組み込み側との約束

`Session` は入出力を持たないので、次の点は組み込み側が守ります。

### 中継との保証

| 中継が保証すること | `bmz-arena` が保証すること |
| --- | --- |
| 接続ごとに世代 `conn` を発行する（部屋の中で増える一方） | `admit` の照合 |
| 同じ席の新しい接続を受け入れたら、古い接続を切る。古い接続のメッセージは以後配らない | 配られた場合も `conn` の不一致で捨てる |
| 接続中は、送り手ごとの順序を保ち、欠落させない | 取消・中止の確認、結果確定通知の保持 |
| **送信キューの上限超過などで配送を保証できなくなったら、黙って捨てずに、その席の接続を切る**（ほかの席へ `Down`）。席は保持し、その端末は `Resume` で戻れる | 切断・復帰の通知と `Sync` の応答で再同期する |
| 入室・退室・切断・復帰を全員へ通知する。復帰した端末には、各席の `conn` と切断からの経過時間を渡す | 席の表を通知だけで更新する |
| 切断した席を30秒保持する。ホストが30秒戻らない、またはホストが退室したら、閉室して全員へ通知する | 閉室の通知で、未確定の試行を無効にして終える |
| 再開は、入室時に渡した再開用のトークンを持つ接続に限る | トークンはメモリ上だけに置く。アプリを再起動したら再開せず、新しく入室する |

組み込み側の送信キューも同じ方針にします。上限を超えたら捨てずに接続を切り、`Input::LinkDown` を渡して `Resume` します。`Session` は自分の接続が `Down` の間は `ToRelay::Send` を出しません。復帰のときに送るものは、状態から作り直します。

### 入力と出力

```rust
pub enum Input {
    Command(ArenaCommand),
    Relay(FromRelay), // 中継から受けたものをそのまま渡す
    LinkDown,         // 自分の接続が切れた
}

pub enum Output {
    Event(ArenaEvent),
    Relay(Box<ToRelay>), // Send と Leave だけ
    Disconnect { reason: ErrorCode },
}
```

- 入室（`Join`）は組み込み側が行い、`Welcome` を受けてから `Session` を作ります（`SessionConfig.welcome`）。入室を断られたとき（`Closed`）は作りません。
- 再接続は、組み込み側がソケットをつなぎ直し、`Session::resume_request()` を送り、中継の応答（`Welcome` か `Closed`）を `Input::Relay` で渡します。
- `Output::Disconnect` が出たら、接続を切り、`Input::LinkDown` を渡し、上の再接続を行います。
- 再接続を諦めるときは `Input::Relay(FromRelay::Closed { reason: RelayError })` を渡します。

| 入力 | 動作 |
| --- | --- |
| `Welcome`（`resumed: true`） | 席の表を置き換える。メンバーは `Status`、応答待ちの要求、`LocalPlay` の現在の報告、`Sync` の順に送る |
| `Joined` | 席を追加。ホストはその席へ `State` を送る |
| `Left` | 席を削除。演奏中なら `End::Left`（棄権）。開始手順の途中なら全員中止 |
| `Down` | 席を `Down` にする。解除の前の player なら全員中止 |
| `Up` | 席を `Up { conn }` にする。ホスト席ならメンバーは送り直す |
| `Msg` | `admit` を通す |
| `Closed` | 未確定の試行を無効にして（`HostLeft`、`HostLost` のとき）`ArenaEvent::Closed` を出し、以後の入力を無視する |
| `LinkDown` | 自分の席を `Down` にする。メンバーは応答待ちの要求と `Sync` の期限を止める |

### 再接続・再起動

| ケース | 中継の通知 | 動作 |
| --- | --- | --- |
| メンバーの切断、15秒未満で復帰 | `Down`、`Up` | 演奏は続く |
| メンバーの切断、15秒以上 | `Down`、（30秒で）`Left` | 演奏中なら15秒で棄権。その端末は `Resume` を断られて `Closed { ResumeRefused }` |
| ホストの切断、15秒未満で復帰 | `Down`、`Up` | 通常どおり |
| ホストの切断、15秒以上30秒未満で復帰 | `Down`、`Up` | ホスト席が棄権。ほかの player が誰も接続していなければ無効 |
| ホストの切断、30秒 | `Down`、`Closed { HostLost }` | 未確定の試行は無効にして閉じる |
| 中継が配送を保証できなくなった席 | その席を切断。`Down`、`Up` | 上の切断と同じ。復帰後の `Sync` の応答で再同期する |
| メンバーのアプリ再起動 | `Left`、`Joined`（新しい `conn`） | 演奏中なら棄権。新しいアプリは入り直す |
| ホストのアプリ再起動 | `Down`、30秒で `Closed { HostLost }` | ホストはトークンを失うので戻れない。未確定の試行は無効。新しいアプリは別の部屋を作る |
| ホストの明示的な退室 | `Closed { HostLeft }` | すぐ閉室。未確定の試行は無効 |
| 古い接続のメッセージが配られた | `Msg`（古い `conn`） | 捨てる |

### そのほか

- **時刻と `poll`**: `next_deadline()` の時刻になったら `poll(now)` を呼びます。`next_deadline()` は、ホストの `Beat`（既定で5秒ごと）の時刻も含みます。待っているものが残っていないことの確認には `pending_deadline()` を使います。
- **`Sync` と `Beat`**: 通常は呼ぶ必要がありません。ホストは `Beat` で `host_seq` を知らせ、メンバーは自分より新しければ `Sync` を送ります。`Beat` のときにホストは、接続中の各席へ、未受領の `Settled`、未確認の `Abort`、未送の `Prepare`・`Load` を送り直します（保険で、中継が保証を守る限り起きません）。`ArenaCommand::Sync` は、画面を開き直したときなどに使えます。`Release` は送り直しません（解除時刻がずれるため）。
- **`stale_state`**: `expected_revision` が古い操作は `stale_state` で拒否されます。最新の `snapshot()` を取り直してから、同じ操作をもう一度試します。
- **ラウンド数の無制限**: `rounds = 0` の部屋の `history` は、新しい100ラウンドだけを残します。
- **値の範囲**: 受け取った `end_time_us`（6時間まで）、`total_notes`、往復時間（2秒まで）、判定列の番号などは範囲に収めて使います。送る前の NaN と無限大は0にします。
- **版の違うメンバー**: 版が違って `Hello` の `caps` が足りないメンバーは、ホストが提案を拒否します。中継が版を確認して入室を断る方が通信も少なくなります。
- **`Timeouts` の下限**: `Session::new` は `Timeouts::clamped()` を通します。期間は100ミリ秒、`heartbeat` は1秒を下回らず、`ping_count` は10までです。
- **未知の値**: `Phase`、`SeatLink`、`SeatStart`、`PickMode`、`Scene` の未知の値は `Unknown`（`Scene` は `Other`）として読めます。`Phase::Unknown` では、メンバーは部屋を表示するだけで、`Leave` 以外の操作はできません。`SeatLink::Unknown` は切断と同じに扱います。

## テスト

```sh
cargo test -p bmz-arena-proto -p bmz-arena --locked
cargo test -p bmz-arena --locked --test fuzz -- --ignored   # 長時間（各条件1万通り。FUZZ_SEEDS で件数）
```

- `tests/regressions.rs`: 作り直しの前に壊れていた事例の再現（①〜⑥、その他、補足）。
- `tests/trial_stall.rs`: 開始の拒否が相手に伝わらず両端末が演奏中に残った事例の再現。拒否から34秒後に予約、開始待機、結果待ちが残らないことを確認します。
- `tests/settled.rs`: 結果の確定通知の保持、受領確認、二重表示の防止。
- `tests/fuzz.rs`: 中継の模型に、ランダムな操作と配送の異常をかけます。条件は、保証どおりの配送、保証どおり＋`Sync`、配送の打ち切り、メンバーの再起動、ホストの終了、保証の外（欠落・重複）、保証の外（順序の入れ替え）です。60秒の操作のあと、回線を戻して、待ち残りが無いこと、部屋の一致、閉室・退室していない全席で試行ごとに `RoundFinished` がちょうど1回で内容が一致すること、次のラウンドが終わること、中継が閉室したときだけ閉じることを確かめます。保証どおりの4条件では `Output::Disconnect` が0件であることも確かめます。
- `src/session/` の単体テスト: `decide`（判定表の各行と順序に依らないこと）、`RoomState` の生成、期限の解放、`admit`。
