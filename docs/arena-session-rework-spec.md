# 対戦セッションの作り直し 仕様書

[PR #329](https://github.com/hyrorre/bmz-player/pull/329) で合意した、`bmz-arena` の状態管理と `bmz-arena-proto` の変更に関する実装・テスト計画。
現在の仕様は [arena.md](arena.md)、本体への組み込みと中継の実装順は[全体設計の第12節](../notes/2026/2026-12-20-battle-link-design.md#12-実装順と確認項目)を参照。

- 対象: `crates/bmz-arena-proto`、`crates/bmz-arena`（`src/session/*`、`src/api.rs`、`src/clean.rs`、`tests/*`）、`docs/arena.md`、`notes/2026/2026-12-20-arena-extraction.md`（追記）
- 基準: ブランチ `feat/arena-proto` の 96ab873b
- 範囲外: 中継の実装（`bmz-arena-relay/`）、`bmz-player` への組み込み、3席以上の規則のテスト
- この文書に書いていない挙動は、現行の実装と、第11節で「残す」としたテストの期待値に従う

## 1. 進め方

2段階で進める。コミットも分ける。

| 段階 | 内容 | 終わりの条件 |
| --- | --- | --- |
| 第1段階 | 指摘事項の再現テストを、現行の実装と現行の API に対して追加する（第10節）。実装は変えない | 追加したテストごとに、現行の実装での成否を PR の説明に書く。失敗するはずのテストが通った場合は、手順が指摘を再現できているかを見直す |
| 第2段階 | proto の変更、状態管理の作り直し、テスト基盤（`Net`、`SimPlayer`、fuzz）の変更、既存テストの整理（第11節）、文書の更新（第9節） | 第12節の受け入れ条件 |

第1段階のコミットは、意図して失敗するテストを含む。コミットメッセージにそう書く。PR の先頭（HEAD）では全テストが通ること。

第2段階の作業順の目安: proto → `decide` と `RoomState` の生成（純粋な関数）→ `Match`・`LocalPlay`・席の表・`Session` の差し替え → `Net` の変更と既存テスト → fuzz → 文書。

## 2. 構成

責務を3つに分ける。各段階が必要とするデータと期限は、その段階の値の中だけに置く。段階を抜けると、値ごと消える。

| 状態 | 持つ端末 | 責務 |
| --- | --- | --- |
| `Match` | ホストだけ | 対戦の進行と確定（提案、準備OK、開始手順、中止、勝敗） |
| `LocalPlay` | 全端末 | 自分の BMZ との開始手順と演奏（予約、読み込み、待機、解除、演奏、破棄） |
| `Link`、席の表（`Presence`） | 全端末 | 自分の接続と、各席の在席状況。中継の通知だけで更新する |

これとは別に、`Match` の外に次を持つ。

| 持ち物 | 持つ端末 | 内容 |
| --- | --- | --- |
| 集計 | ホスト | `session_id`、`settings`、`rules`、`round`、`picker`、`attempt_picker`（試行を提案した席）、`scores`、`draws`、`history`、`notice`、次の `attempt_id`、`host_seq` |
| 結果確定通知の保持 | ホスト | 第5.4節 |
| `Mirror` | メンバー | 最後に採用した `RoomState`、応答待ちの要求1件 |
| `floor`、`settled` | 全端末 | 第5.2節、第5.4節 |

`Session` が直接持つ値はこれだけにする。次のものは持たない（第8.4節）: `Phase`・`StartStage`・`SeatStart` の独立した値、`locked`・`cancelling`・`reconnecting` などの導出できるフラグ、再送用の時刻、往復の待ち行列2本、「変化がなくなるまで回す」ループ。

ファイルの目安（名前は変えてよい）: `session/mod.rs`（入口）、`match_.rs`、`decide.rs`、`seats.rs`、`view.rs`、`mirror.rs`、`local.rs`、`watch.rs`（相手の表示）、`actions.rs`、`release.rs`（変更なし）。

### 2.1 入口

- `handle(now, input)` は、最初に `now` までに過ぎた期限を処理し、そのあと入力1件を処理する。期限と入力が同じ呼び出しに重なっても、期限が先になる。
- 遷移関数は状態を消費して次の状態を返す形にする（例: `fn on(self, event, &mut Ctx) -> Match`）。
- ホスト自身の席は、ほかの席と同じ経路を通す。`Match` からホスト席宛ての命令と、ホストの `LocalPlay` から `Match` への報告は、内部の待ち行列1本に1件ずつ積み、1回ずつ処理する。回数の上限つきのループは置かない。
- `poll(now)` は期限だけを処理する。期限を処理した状態は、その期限を必ず手放す（次の状態へ進むか、定期送信なら次回を `now` より後に置き直す）。

## 3. 型

`SeatSet` は席の集合、`SeatMap<T>` は席から値への表（どちらも `BTreeSet<Seat>`・`BTreeMap<Seat, T>` でよい）。

### 3.1 `Match`

```rust
enum Match {
    Idle,
    Proposed   { proposal: Proposal, have: SeatMap<Option<bool>>, deadline: Instant },
    Confirming { proposal: Proposal },
    Preparing  { attempt: Attempt, prepared: SeatSet, deadline: Instant },
    Loading    { attempt: Attempt, plays: SeatMap<CheckedPlay>, held: SeatSet, deadline: Instant },
    Released   { attempt: Attempt, plan: ReleasePlan, facts: Facts, deadline: Instant },
    Playing    { attempt: Attempt, facts: Facts, deadline: Instant },
    Aborting   { attempt_id: AttemptId, reason: AbortReason, waiting: SeatSet, deadline: Instant, participants: Vec<Participant> },
    Finished   { attempt_id: AttemptId, participants: Vec<Participant>, outcome: Outcome, away: SeatSet },  // 実際は `players`（いまの player）と `chart`、`results` も持つ。`participants` は開始時のまま減らない
}

struct Proposal {
    attempt_id: AttemptId,          // 提案ごとに新しく発行する
    chart: ChartInfo,
    picker: Seat,
    rules_revision: u32,
    ready: SeatMap<PlayOptions>,    // 準備OKの席と、その予定値
}

struct Attempt {
    id: AttemptId,
    chart: ChartInfo,
    rules_revision: u32,
    players: Vec<Seat>,
    participants: Vec<Participant>, // 開始手順に入った時点の player と、その席の入室（`membership_id`）。`Confirming` → `Preparing` のときに作り、以後は変えない
    planned: SeatMap<PlayOptions>,  // Proposal.ready から引き継ぐ
    seed: u64,
    bms_random_seed: u64,
    pings: Pings,                   // 往復時間の計測（現行どおり）
}
```

| 段階 | `deadline` の意味 | 値 |
| --- | --- | --- |
| `Proposed` | 所持確認 | 入った時刻 + `have` |
| `Preparing` | 予約 | 入った時刻 + `prepare` |
| `Loading` | 読み込み | 入った時刻 + `load` |
| `Released` | 開始確認 | 解除を決めた時刻 + `started` |
| `Playing` | 結果待ち | 解除を決めた時刻 + `lead_ms` + 全 player の `end_time_us` の最大 + `result_grace` |
| `Aborting` | 中止の確認 | 入った時刻 + `abort_confirm` |

`Match` が `next_deadline()` に出す時刻は、上の `deadline`、`Released` の未送信の解除時刻（`plan`）、`Preparing`・`Loading` の計測（`pings`）、`Released`・`Playing` で終了していない player の `Presence::Down { since } + play_resume` だけ。

- `Finished.away` は、接続中で、そのラウンド中に SELECT を離れ、まだ SELECT に戻っていない席。意味は現行の `left_select` と同じで、空になったら `Idle` へ進む。
- `Aborting` は `Attempt` を持たない。読み込み期限や解除計画は `Loading`・`Released` の値と一緒に消える。ただし `participants` は持つ（`AttemptView.participants` が試行の間は変わらないという約束を `Aborting` でも守る。第6回レビュー）。

### 3.2 `CheckedPlay` と `CheckedResult`

`PlayStart` は、次の検査を上から順に通ったときだけ `CheckedPlay` になる。`Loading.plays` に入るのは `CheckedPlay` だけで、`held` に入れるのは `plays` にある席だけ。通らなければ、解除の前に全員中止する（`Aborting`、`stage` は `Loading`、`seat` はその席）。

| 順 | 検査 | 不合格の理由コード |
| --- | --- | --- |
| 1 | 送り手が player で、その席の登録がまだ無い | 無視する（中止しない） |
| 2 | `chart.sha256` が試行の譜面と同じ（`same_sha`） | `chart_mismatch` |
| 3 | `branch_hash` が小文字16進64桁で、登録済みのほかの席と同じ（第7節） | `branch_mismatch` |
| 4 | `RoomRules::check(applied)` に通る（下記の変更を含む） | `rules_violation` |
| 5 | 実際の値（`applied_options()`）が、その席の予定値 `planned` と同じ（下記） | `options_mismatch` |
| 6 | `require_same_layout` の部屋では、`lane_hash` があり、登録済みのほかの席と同じ | `layout_mismatch` |

- 5 の比較は、前後の空白を除き ASCII 小文字にした文字列で行う。対象は `arrange`、`arrange_2p`、`double_option`、`rule_mode`、`constant`、`srandom_algorithm`。`ln_mode` は予定値が `auto` 以外のときだけ比べる（`auto` は譜面で解決されるため）。
- `Action::Ready { ready: true }` と `Propose { ready: true }` は予定値が必須。`options` が無い準備OKは `not_allowed` で断る。
- 規則違反の検査（4）を予定値との比較（5）より先に行う。部屋の規則に反する値は、予定値と同じでも規則違反として断るため（`o2` が `rules_violation` を求める）。
- `RoomRules::check` の変更: S-RANDOM の方式を指定した部屋（`srandom_algorithm` に制限あり）で、`arrange` か `arrange_2p` が S-RANDOM なのに `srandom_algorithm` が `None` のときは、`RuleItem::SrandomAlgorithm` の違反にする。S-RANDOM かどうかは、`bmz-arena-proto` に置く `PlayOptions::uses_srandom()` で決める（`bmz-player` の設定の綴りと同じ値で判定する。`s-random` と `s-random-ex` の両方を S-RANDOM として扱う。S-RANDOM の補正は EX にも効くため）。準備OKのときと `PlayStart` のときの両方に効く。

`Result` は、次を満たすときだけ `CheckedResult` になり、事実（第4節）になる。通らない `Result` は届かなかったものとして扱う。この検査は `session/decide.rs` の `result_fits(result, play_id, total_notes)` 1つで行い、`CheckedResult::check` と相手の表示（`watch.rs`、第3.7節）が共有する。部屋が捨てる結果を表示だけが採用することは無い。

- `play_id` がその席の `CheckedPlay` と同じ
- `ex <= total_notes * 2`、`max_combo <= total_notes`、`clear <= 10`
- **検査は補正より先**に行う。受け取った値のまま検査し、通ったものだけを `clean_result`（NaN・無限大・範囲外の `gauge`・`score_rate` の正規化）に通して `CheckedResult` にする。`clean_result` は `clear` を切り詰めない（切り詰めると 255 が 10 になって検査を通るため）。送る側も `clear` を切り詰めない。通らない値は届かなかった扱いで、相手の表示（`OpponentResult`）にも出さない。

### 3.3 `Facts`、`Verdict`、`Outcome`

```rust
struct Facts {
    seats: SeatMap<SeatFacts>,   // player だけ
    start_timeout: bool,         // 開始確認の期限が切れた
    result_timeout: bool,        // 結果待ちの期限が切れた
    host_alone: bool,            // ホストが15秒以上離れて戻ったとき、ほかの player が誰も接続していなかった
}

struct SeatFacts {
    play: CheckedPlay,           // Loading.plays から引き継ぐ
    started: bool,
    start_failed: Option<ErrorCode>,
    end: Option<End>,            // 最初に成立した1つで固定する
    track: PlayTrack,            // 判定列。欠けがあれば不完全
}

enum End {
    Result(CheckedResult),
    Quit,     // 手動中断（PlayEnd(Aborted)）
    Left,     // 退室（中継の Left）
    Lapsed,   // 切断が play_resume（15秒）以上続いた
}

enum Verdict {
    Wait,
    Done { outcome: Outcome, results: Vec<(Seat, SeatResult)> },
}
```

`Outcome`、`SeatResult` は現行の型のまま。`RoundRecord` は `attempt_id: AttemptId` を足す（`#[serde(default)]`）。`RoomState` に `last_settled: Option<SettledRecord { attempt_id, outcome, results }>` を足す（`#[serde(default, skip_serializing_if = "Option::is_none")]`）。ホストは試行が確定するたび（`Decided`、`Void` のどちらも。`Cx::finish`）に更新し、次の確定まで残す。その後、確定した時点のラウンド番号と通算の勝ち数を `SettledRecord.standing: Option<Standing { round, scores }>` と `RoundRecord.scores: Option<Vec<Score>>` に足し、`RoundFinished.standing` で渡す（次の試合に移った後で出す通知が、部屋の値を使わないため）。`PROTOCOL` は 2 のまま進めない（2は未配布で、新しい項目は読み捨てられる）。全員が棄権相当の無効は `Outcome::Void { reason: AbortReason { code, seat: None, stage: None } }` で表す。

### 3.4 `LocalPlay`

```rust
enum LocalPlay {
    Idle,
    Reserving { job: Job, deadline: Instant },                               // PrepareStart を出した
    Reserved  { job: Job, deadline: Instant },                               // Prepared を送った。Load 待ち
    Loading   { job: Job, start_id: u64, play: Option<PlayId>, deadline: Instant }, // StartChart を出した
    Held      { job: Job, start_id: u64, play: PlayId, deadline: Instant },  // StartReady を送った。Release 待ち
    Releasing { job: Job, start_id: u64, play: PlayId, deadline: Instant },  // ReleaseStart を出した
    Playing   { job: Job, play: PlayId, ended: Option<LocalEnd> },           // 期限なし
    Dropping  { attempt_id: AttemptId, deadline: Instant },                  // AbortStart を出した
}

struct Job { attempt_id: AttemptId, sha256: Sha256Hex, md5: Option<String>, seed: u64, bms_random_seed: u64 }
enum LocalEnd { Quit, Finished { reason: PlayEndReason, result: Option<PlayResult> } }
```

| 段階 | `deadline` | 値 |
| --- | --- | --- |
| `Reserving` | BMZ の `PrepareResult` | `prepare` |
| `Reserved` | `Load` | `prepare + member_margin` |
| `Loading`、`Held` | `Release`（読み込み開始から数える） | `load + member_margin` |
| `Releasing` | BMZ の `PlayStarted` | `started` |
| `Dropping` | BMZ の `StartCancelled` | `abort_confirm` |

ホスト自身の `LocalPlay` も同じ型と同じ期限を使う（`member_margin` があるので、`Match` の期限が先に切れる）。

### 3.5 `Link`、`Presence`、席の表

```rust
enum Link     { Up { conn: Conn }, Down { since: Instant } }                 // 自分の接続
enum Presence { Up { conn: Conn }, Down { since: Instant, last: Conn } }     // 席ごと

struct SeatEntry {
    name: String,
    presence: Presence,
    membership: MembershipId,   // 中継が入室ごとに発行する。`Resume` では変わらない
    // 以下はホストだけが使う
    caps_ok: bool,
    status: PlayerStatus,
    owes: Option<(AttemptId, AbortReason)>,   // 中止の確認が取れていない試行
    requests: RequestLog,                     // 要求の重複除去（現行の REQUEST_LOG）
}
```

- 席の表は全端末が持ち、中継の通知（`Welcome`、`Joined`、`Left`、`Down`、`Up`）だけで更新する。メッセージや時間の経過からは変えない。
- `Welcome` を受けたら、表を `seats` の内容でまるごと置き換える。`down_ms` がある席は `Down { since: now - down_ms }` にする。置き換える前の表と `membership_id` を比べ、**値が替わった席は `Left` のあとの `Joined` と同じに扱う**（旧席は `End::Left`、新しい席は記録・`owes`・`caps_ok` を引き継がない。ホストは `agg` の `taken_over` に入れ、その席の `State` の表示（結果、開始、所持、準備OK）を出さない）。席が表から消えていたら `Left` と同じ。
- `Left` と `Joined` では、その席の `SeatEntry` を作り直す（要求の記録、`owes`、`caps_ok` を引き継がない）。
- `SeatLink` は導出する: `owes` があれば `Unconfirmed`、`Presence::Down` なら `Disconnected`、それ以外は `Connected`。
- 復帰期限の表は持たない。15秒は `Presence::Down { since }` から計算する。

### 3.6 `Match` の遷移

入力は第5.2節の照合を通ったものだけ。表に無い組み合わせは無視する（要求なら現行と同じ理由コードで断る）。`State` の送信は第8.3節の規則で自動的に行うので、表には書かない。

| 状態 | 入力 | 次の状態 | 出力 |
| --- | --- | --- | --- |
| `Idle` | 選曲者の `Propose`（検査は現行どおり） | `Proposed` | `ActionResult`。`ready` つきなら選曲者を `ready` に入れる |
| `Finished` | 次の選曲者の `Propose` | 検査をすべて通ったときだけ、ラウンドを進めてから `Proposed`。断ったときは `Finished` のまま何も変えない（勝ち数、履歴、`session_id`、`taken_over`、予約中の規則、各席の `left_select`） | 同上。断った理由は現行と同じ順（`NotPicker`、`StaleState`、`NotAllowed`、席の状態、`PeerUnconfirmed`、`NotEnoughPlayers`、`PeerBusy`、`RulesViolation`）。規則の検査は、予約中の規則を当てたあとの規則で行う。受理したら、`advance` のあとに `Agg.attempt_picker` を提案した席にする |
| `Proposed` | `Have(true)` が全席そろう | `Confirming` | |
| `Proposed` | `Have(false)`、期限（未回答は未所持） | `Idle` | `notice` に `chart_not_found` とその席 |
| `Proposed`、`Confirming` | 選曲者の `Cancel`、選曲者が SELECT を離れた、規則の変更、player の `Left` | `Idle` | `notice`。現行どおり |
| `Confirming` | `Ready(true, options)`（検査は現行＋第3.2節） | 全員そろえば `Preparing`、まだなら `Confirming` | `ActionResult`。そろったら `Prepare` を全員へ |
| `Confirming` | `Ready(false)`、その席が SELECT を離れた | `Confirming` | その席を `ready` から外す |
| `Preparing` | `Prepared` | 全員そろえば `Loading`、まだなら `Preparing` | そろったら `Load` を全員へ |
| `Preparing` | `StartFailed`、選曲者の `Cancel`、player の `Down`・`Left`、ホストの `LinkDown`、期限 | `Aborting` | `Abort` を全 player へ |
| `Loading` | `PlayStart` | 検査に通れば `Loading`、通らなければ `Aborting` | 通らなければ `Abort` |
| `Loading` | `StartReady`（`plays` の `play_id` と同じ） | 全員そろえば `Released`、まだなら `Loading` | そろったら解除計画を作る |
| `Loading` | `StartFailed`、`PlayEnd(Aborted)`、player の `Down`・`Left`、ホストの `LinkDown`、期限 | `Aborting` | `Abort` を全 player へ |
| `Loading` 以降 | `Cancel` | 変わらない | `ActionResult`（`already_loading`） |
| `Released` | 席ごとの解除時刻 | `Released` | その席へ `Release` |
| `Released` | `Started` | 全員そろえば `Playing`、まだなら `Released` | `facts` をそのまま渡す |
| `Released`、`Playing` | `PlayEnd`、`Result`、`StartFailed`、`Judges`、`Left`、15秒の経過、期限 | `decide` が `Done` なら `Finished`、`Wait` なら変わらない | 第4.4節 |
| `Aborting` | `Aborted` | `waiting` が空なら `Idle`、まだなら `Aborting` | |
| `Aborting` | `waiting` の席の `Left` | 同上 | |
| `Aborting` | 期限 | `Idle` | 残った席の `owes` に試行と理由を入れる |
| `Finished` | `away` が空になった、ホストの `NextRound` | `Idle` | `Decided` ならラウンドを進め、選曲者を、その試行を提案した席（`Agg.attempt_picker`）の次の席にする（`Turn::plan`。第8回レビュー）。切断中の席は、部屋にある席が3つ以上のときだけ飛ばす（`release.rs` の `rotation`。第9回レビュー）。`Void` は保つ |
| `Finished`（`Void`） | ホストの `SetSettings`（`pick` が `Host`） | `Finished`（同じ） | `Void` の試行はラウンドと選曲者を保つが、`pick` を `Host` へ変えたときは選曲者をホストにする（ラウンドは消費しない）。部屋側の `next_round_plan` と端末側の `proposal_plan` は、どちらも `release.rs` の `Turn::plan` を通るので、`allowed.propose` と `Propose` の検査が一致する。`Alternate`・`Rotate` への変更は選曲者を動かさない（`Host` へ変えたときの元の選曲者は `Agg.retry_picker` に覚え、`Idle` で `Host` へ変えたときの選曲者も同じく覚える。勝敗が決まった時点の方式を `Agg.decided_pick` に覚え、それが `Host` 以外で、`advance` のときに `Host` になっていれば、`Turn::next_in_rotation`（その試行を提案した席の次の席）を覚える（同じ画面のうちに戻せば覚えない）。次の提案・確定の前に `Host` 以外へ戻したら返す。`retry_picker` は `(席, membership_id)` で持ち、戻すときに席の入室が同じであることを確かめる。席の人が去るとき（`forget_seat`。`Left` とホスト復帰時の両方がここを通る）と `restart_match()` で消し、`Down` では残す。第7回レビュー）。終えたラウンド数は `rounds_reached(rounds, round, decided)`（`Decided` は `round`、ほかは `round - 1`）で、部屋側と端末側が共有する（`history.len()` は使わない。第7回レビュー）。`rounds` が済んだラウンド数以下になったら、`next_round_plan`・`proposal_plan` は `Void` にも上限を適用して新しいマッチ（ラウンド1、ホスト）にし、`Idle` では設定の変更で新しいマッチに入る。`Idle` で `Host` に変えたときも選曲者をホストにする（第6回レビュー）。`Idle` でも元の選曲者を覚えて返す（下の行。第7回レビュー）|
| どれでも | `owes` を持つ席の `Aborted`（同じ試行） | 変わらない | `owes` を消す |

- `Aborting` に入るとき、`waiting` は全 player（ホスト席を含む）。`notice` に理由を入れる。`Aborting` を抜けるまで次の提案は受けない。`owes` を持つ席がいる間の提案は `peer_unconfirmed` で断る（現行どおり）。
- 規則の変更（`SetRules`）と設定の変更（`SetSettings`）が受け付けられる段階は現行どおり。
- 規則をすぐ反映したとき（`apply_rules`）は、予約していた規則（`pending_rules`）を捨てる。最後に指定した規則が残る。
- `Finished` で player の席が `Left` になったときは、その席を `players` から外す（出ていった席の勝ち負けの記録を引き継がない）。

### 3.7 `LocalPlay` の遷移

命令は、同じ試行で、表の状態のときだけ受ける。BMZ からのコマンドは、`attempt_id`・`start_id`・`play_id` が状態の値と同じときだけ受ける。

| 状態 | 入力 | 次の状態 | 出力 |
| --- | --- | --- | --- |
| `Idle` | `Prepare`（`attempt_id > floor`、自分が player） | `Reserving` | `PrepareStart` |
| `Reserving` | `PrepareResult(ok)` | `Reserved` | `Prepared` を送る |
| `Reserving` | `PrepareResult(失敗)`、期限 | `Idle`（`floor` を上げる） | `StartFailed { stage: Preparing }` を送る |
| `Reserved` | `Load` | `Loading` | `StartChart`（`hold: true`） |
| `Loading` | `PlayStart`（BMZ） | `Loading`（`play` を入れる） | `PlayStart` を全員へ送る |
| `Loading` | `StartReady`（BMZ。`play` が同じ） | `Held` | `StartReady` を送る |
| `Held` | `Release` | `Releasing` | `ReleaseStart` |
| `Releasing` | `PlayStarted` | `Playing` | `Started` を送る |
| `Reserved`、`Loading`、`Held` | `StartResult(失敗)`、`StartFailed`（BMZ）、`PlayEnd(Aborted)`（BMZ）、期限 | `Dropping`（`floor` を上げる） | `StartFailed { stage }` または `PlayEnd(Aborted)` を送り、`AbortStart` を出す |
| `Releasing` | `StartFailed`（BMZ）、`PlayEnd(Aborted)`（BMZ）、期限 | `Dropping`（`floor` を上げる） | `StartFailed { stage: Released }` または `PlayEnd(Aborted)` を送り、`AbortStart` を出す |
| `Reserving`〜`Releasing` | `Abort`、`floor` がこの試行まで上がった（第5.2節） | `Dropping` | `AbortStart` |
| `Playing` | `Judges`、`Tick`（BMZ） | `Playing` | 全員へ送る |
| `Playing` | `PlayEnd`、`Result`（BMZ） | `Playing`（`ended` を入れる） | 全員へ送る |
| `Playing` | `floor` がこの試行まで上がった | `Idle` | 演奏は止めない |
| `Dropping` | `StartCancelled`、期限 | `Idle` | `Aborted` を送る（期限のときは送らない。あとの `Abort` に `Idle` として `Aborted` を返す） |

- 表示の例外（第5回レビューの対応）: 自分の演奏を開始できなかった端末（`Releasing` の前に切断した、`Releasing` で開始の期限までに `PlayStarted` を返さなかった、開始に失敗した）は、`Dropping` へ進み `floor` を上げた時点で試行を手放し、相手の表示（`watch.rs`）もそこで終わる。そのとき部屋が結果を持っていなければ `OpponentResult` は出ない。ランプはあとで届く `RoundFinished.results[].clear` にある。`Playing` の端末の `floor` は `State`・`Settled`・`Abort` でしか上がらず、どれも部屋の結果を伴うので、`OpponentResult` の保証は変わらない。

- `Link::Down` の間は送らない。復帰のとき、第5.3節の「現在の報告」を送る。
- 送る側も、部屋と同じく最初に成立した終わりを保つ（第7回レビュー）。`Playing` の `ended` が範囲内の結果を持つ間は、次の `Result` と `PlayEnd(Aborted)` を無視し（送らず、置き換えない）、`ended` が `Quit` のあとは、どの `PlayEnd` と `Result` も無視する。範囲外の結果は置き換えられる。
- メンバーは、接続が戻るたび（`resend_after_reconnect`）に `Hello` も送る。ホストの切断中に入室した端末の起動時の `Hello` は中継で失われる。次の `Beat` で `recheck_after_beat` が送り直すので自然に直るが、それまで `caps_ok` が偽で参加できないので、復帰の直後に送る（第7回レビュー）。
- 相手の表示（`OpponentBegin` など）は `LocalPlay` と別に `watch.rs` が持ち、照合を通った `PlayStart`・`Judges`・`Tick`・`PlayEnd`・`Result` から作る。判定列の保留とゲージの間引きは現行の `play.rs` から移す。`watch.rs` は `PlayStart` の `total_notes`（`clean_play_start` のあとの値）を持ち、`Result` を第3.2節と同じ検査（`result_fits`）に通す。通ったものだけを表示し、そのときに `result_shown` を立てる（無効な結果は立てない）。ホストでは、最後の `Result` が勝敗を決めて表示を終わらせる前に表示するため、表示を `Match` より先に処理する（`on_attempt`）。

## 4. 勝敗の確定 `decide()`

```rust
fn decide(attempt: &Attempt, facts: &Facts) -> Verdict
```

確定はこの関数だけが行う。メッセージ、期限、切断は `Facts` に事実を足すだけにする。事実を足すたびに `decide` を呼び、`Done` が返ったら `Finished` へ進む。

### 4.1 事実の足し方

- 席ごとの `end` は、最初に成立した1つで固定する。結果が届いた後の切断や、棄権が成立した後に届いた結果では変わらない。
- `Started`、`PlayEnd`、`Result`、`StartFailed`、`Judges` は、第5節の照合に通ったものだけを事実にする。
- `End::Lapsed` は、`Presence::Down { since }` の席について `now >= since + play_resume` になったときに足す（ちょうど15秒は期限切れ）。`handle` は入力より先に期限を処理するので、15秒を過ぎてから届いた結果は `Lapsed` の後になる。
- `End::Left` は中継の `Left` で足す。
- ホスト自身の席も同じ扱いにする。ホストの `Link` が `Down` の間、ホストの `LocalPlay` の報告は `Match` に渡さない。`LocalPlay` が現在の状態から作り直せるもの（`Started`、`PlayEnd`、`Result`）は `LocalPlay` が持ち続け、作り直せない `StartFailed` と `Aborted` だけを、種類ごとに1枠（`OwnHeld`）で持つ（後の値が前の値を置き換える）。`Tick` は保存せず `Match` にも渡さない（`Judges` は渡す）。
- ホストの復帰で全席へ送り直す自分の `Result` は、今回の不在の長さではなく、`Match` が持つ自席の `end` で決める（第5回レビューの対応）。`end` が `Quit`・`Left`・`Lapsed`（`End::is_forfeit()`）なら、何度復帰しても送らない。`end` が無いときは今回の不在が `play_resume` 以上かどうか（以上なら、このあとの `Match` の手順が `Lapsed` にして結果を捨てるので送らない）。`end` が `Result` なら送り直す。自席が player でない、`facts` が無いときは送る。止めるのは現在の試行の `Result` だけで、`Started` と `PlayEnd` は送る。
- ホストの復帰（`Welcome`）は、事実を次の順 0〜4 で足し、`decide`（`settle`）は**最後に1回だけ**呼ぶ。事実を足す関数は `decide` を呼ばない（途中の判定で、あとから足す事実を取りこぼさないため）。

  | 順 | 内容 |
  | --- | --- |
  | 0 | 期限を過ぎていた `Release`（`Released` の解除計画）を外し、**その解除計画に載っていた開始前のすべての席**（ホスト席に限らない）の `start_failed = Disconnected` にする。席の表を置き換えて `Left` になった席の解除計画も外す |
  | 1 | 自分の離席時間が `play_resume` 以上で、ホスト席の `end` がまだ無ければ `End::Lapsed` を足す。このとき `Welcome` の席の表でほかの player が誰も `Up` でなければ `host_alone` を立てる |
  | 2a | `Welcome` で `Left` になった席（表から消えた席、`membership_id` が替わった旧席）に `End::Left` |
  | 2b | `Down` のまま `play_resume` 以上の席に `End::Lapsed` |
  | 2c | `lapsed_conn` が `Some(c)` で `c >= 知っていた conn` の席に `End::Lapsed`（ホストの不在中に始まって終わった切断）。15秒の判定は中継が `PLAY_RESUME_MS`（15000ミリ秒、ちょうどは「以上」）で行う |
  | 3 | ホスト自身の報告（`Started`、`PlayEnd(Aborted)`、`Result`、`StartFailed`）を、`LocalPlay` と `OwnHeld` から作って足す |
  | 4 | `settle` を1回呼ぶ。続けて、すでに過ぎているか `resync` 以内に切れる期限を `now + resync` に置き直す（5） |

  `end` は最初の1つで固定する。離席中に結果が確定していた席の `end` は変えない。中継は入室ごとに「15秒以上の切断をした最後の接続世代」を1つだけ持つので、過去の切断の件数に左右されない（件数の上限による取りこぼしは無い）。
- ホストの `Link` が `Down` の間は、メッセージの到着を待つ期限（`Match` の各 `deadline`）を評価しない（上の順 4〜5）。

### 4.2 判定の順

席の分類: `end` が `Quit`・`Left`・`Lapsed` の席を「棄権相当」、`Result` の席を「結果あり」、`end` が無い席を「未終了」と呼ぶ。

| 順 | 条件 | 結果 |
| --- | --- | --- |
| 1 | 開始していない席（`started == false`）に `start_failed` か `end` がある、または `start_timeout` | `Void`。開始がそろわない |
| 2 | 開始していない席がある | `Wait` |
| 3 | `host_alone` | `Void { code: disconnected, seat: ホスト席 }` |
| 4 | 未終了の席があり、`result_timeout` でない | `Wait` |
| 5 | 全員が棄権相当 | `Void { seat: None, stage: None }`。`Quit` が1席でもあれば `code` は `interrupted`、無ければ `disconnected` |
| 6 | 未終了の席（`result_timeout` のとき）: 判定列がそろっていれば（欠けが無く、処理済みのノーツ数が `total_notes`）、判定列の EX を持つ「結果あり」として扱う。そろっていなければ「結果なし」 | 次へ |
| 7 | 棄権相当でない席が2席以上あり、その中に「結果なし」がある | `Void { code: result_missing, seat: その席 }` |
| 8 | それ以外 | `Decided { winner, forfeits }`。`forfeits` は棄権相当の席。棄権相当でない席のうち EX が最大の席が1席ならその席が勝ち、複数なら引き分け（`winner: None`） |

- 1 の理由は、該当する席のうち席番号が最も小さい席について、`start_failed`（そのコード）、`Quit`（`interrupted`）、`Left`・`Lapsed`（`disconnected`）の順に選ぶ。`start_timeout` だけのときは、開始していない最小の席で、その席が `Down` なら `disconnected`、そうでなければ `timeout`。`stage` は `Released`。
- 8 で棄権相当でない席が1席だけのとき、その席が「結果なし」でも勝ちにする（相手が棄権しているので、EX の比較が要らない）。`SeatResult.ex` は判定列の EX。ただし、勝ちにするのは**両者の開始を確認できている（1・2 を通っている）こと**と、**結果の期限（`result_timeout`）まで待つこと**が前提。期限までに残った席も棄権相当になれば 5 で無効にする。7 の「結果なしなら無効」は、棄権相当でない席が2席以上のときだけ。
- `SeatResult` は現行の `set_fin` と同じ内容で作る（`forfeited` は棄権相当、`clear` は `Result` があるときだけ）。

### 4.3 順序に依存しないこと

- `decide` は `attempt` と `facts` だけの純粋な関数で、時刻も到着順も見ない。
- 4〜8 は、全員の `end` がそろうか `result_timeout` が立つまで結果を出さない。`end` は席ごとに固定なので、席の間で事実が届く順が入れ替わっても、同じ `Facts` になり、同じ結果になる。
- 1 は一度成り立てば、事実が増えても成り立ち続ける。
- 片方が先に棄権しても、相手の終了（結果、中断、期限）を待ってから1回だけ確定する。時間差のある両者の中断、手動中断と15秒超過の切断の混在、退室との混在は、どれも 5 で無効になる。

### 4.4 確定したとき

| | `Decided` | `Void` |
| --- | --- | --- |
| `scores`・`draws`・`history` | 加算・追加する。勝者の席が `taken_over` にあるか、席の表に無いときは、勝ち数を加算しない（`history` には残す。席が空のままなら `scores` に行も作らない） | 変えない |
| ラウンド番号、選曲者 | 次の選曲へ進むときに進める | 維持する |
| 準備OK | 全席解除 | 全席解除 |
| 次の提案の `attempt_id` | 新しく発行 | 新しく発行 |
| `notice` | 変えない | 理由を入れる |

どちらの場合も、`Match::Finished` へ進み、結果確定通知を出す（第5.4節）。`RoundRecord`（履歴と `Settled`）と `SettledRecord`（`last_settled`）に、`Attempt.participants` を `participants` として入れる。勝ち数の条件（`taken_over`）は変えない。`history` に残る「去った席の勝ち」は、`participants` で誰の勝ちか分かる。`Released` からの `Void` では、開始していない席へ `Abort` を送る（確認の追跡はしない。その席の `LocalPlay` は自分の期限と結果確定通知でも止まる）。開始済みの席の演奏は止めない。

## 5. メッセージ

### 5.1 `PeerMessage` の形

試行に紐づくメッセージを1つの入れ物にまとめる。

```rust
pub enum PeerMessage {
    Hello { protocol: u32, version: String, name: String, caps: Vec<String> },
    Status { scene: Scene, can_start: bool, reason: Option<ErrorCode> },
    State(RoomState),
    Sync { id: u64, request_id: Option<u64> },        // `id` は送るたびに増やす。`request_id` は応答を待っている要求（無ければ `None`）
    SyncDone { id: u64, host_seq: u64 },              // ホスト → メンバー。`Sync` の応答の最後
    Beat { host_seq: u64 },
    Propose { request_id: u64, session_id: SessionId, round: u32, chart: ChartInfo, options: PlayOptions, ready: bool },
    ActionResult { request_id: u64, ok: bool, error: Option<ErrorCode>, host_seq: u64, attempt_id: Option<AttemptId> },   // `attempt_id` は受け付けた `Propose` が作った試行
    Attempt { attempt_id: AttemptId, body: AttemptBody },
    Settled { attempt_id: AttemptId, record: RoundRecord },   // ホスト → 各席
    SettledAck { attempt_id: AttemptId },                     // 各席 → ホスト
    Ping { id: u32 },
    Pong { id: u32 },
    #[serde(other)]
    Unknown,
}

#[serde(tag = "type", rename_all = "snake_case")]
pub enum AttemptBody {
    Cancel { request_id: u64 },
    Ready { request_id: u64, ready: bool, options: Option<PlayOptions> },
    Have { available: bool, reason: Option<ErrorCode> },
    Prepare { sha256: Sha256Hex, rules_revision: u32, players: Vec<Seat>, seed: u64, bms_random_seed: u64 },
    Prepared,
    StartFailed { stage: StartStage, error: ErrorCode },
    Load,
    StartReady { play_id: PlayId },
    Release { lead_ms: u32 },
    Started { play_id: PlayId },
    Abort { reason: AbortReason },
    Aborted,
    PlayStart(PlayStart),
    Judges { play_id: PlayId, batch: u32, events: Vec<JudgeEvent> },
    Tick(Tick),
    PlayEnd { play_id: PlayId, reason: PlayEndReason },
    Result(PlayResult),
    #[serde(other)]
    Unknown,
}
```

- JSON では `{"type":"attempt","attempt_id":3,"body":{"type":"release","lead_ms":2000}}` の形。`body` に `flatten` は使わない。未知の `body` は `AttemptBody::Unknown` として読み、無視する。
- `Hello` から `epoch` を、`Beat` から `session_id` と `epoch` を、`RoomState` から `epoch` を削る。
- `Settled` と `SettledAck` は `Attempt` の外に置く（第5.4節）。
- `PlayStart` に `branch_hash` を足す（第7節）。`ErrorCode` に `branch_mismatch` と `options_mismatch` を足す。
- **中継の切断記録**　第4回レビューで `Welcome` の `SeatInfo.outages` を `lapsed_conn` に置き換えた。`outages` しか送らない古い中継では `lapsed_conn` が `None` になり、ホストの不在中に15秒以上切れた席は棄権に数えられない（読み取りは失敗しない）。
- 第5回レビューの対応で、`Participant { seat, membership_id }`（`#[serde(default)]` で `membership_id` は無ければ 0）と、3か所の `participants`（`AttemptView`＝提案・確認の間は空で書き出さない、`RoundRecord`、`SettledRecord`。どれも `#[serde(default)]`）を足す。`Settled` は `record.participants` で運ぶ。`players` は「いまの player」、`participants` は「開始時」。
- 第8回レビューの対応で、`AttemptView.picker: Option<Seat>`（試行を提案した席。`#[serde(default)]`、`None` は書き出さない）を足す。`Decided` のあとの順番の起点は、退室でホストに替わる `RoomState.picker` からは分からず、端末は `State` だけから次の選曲者を計算するため。無ければ `RoomState.picker` を起点にする。
- 規則の型: `RuleOptions.constant` は `Option<ConstantRule>`、`enum ConstantRule { Off }`（第5回レビューの対応）。JSON は `{"fixed": false}` のまま、`{"fixed": true}` は読めない。ON 固定は値として作れない。
- `PROTOCOL` は 2 に上げる（第4回レビューで `RoundRecord.attempt_id` と `RoomState.last_settled` を、第5回レビューで `participants` と `Welcome.membership_id` を足したが、2は未配布なので進めない）。`SyncDone` を送らない古いホストでは、新しいメンバーの `Sync` が必ず `timeout` と切断で終わるため、`Hello` の不一致で断る（互換は持たない。`ActionResult.attempt_id` が無い場合の補完もしない）。

### 5.2 照合は1か所

受信したメッセージは、内容を見る前に、次の1つの関数を通す。個々の処理は照合をしない。

```rust
fn admit(&self, from: Seat, conn: Conn, message: &PeerMessage) -> Admit
enum Admit { Room, Current, Past, Reject }
```

| 順 | 条件 | 結果 |
| --- | --- | --- |
| 1 | `from` が席の表に無い、または席の表のその席が `Up { conn }` でない（`conn` が違う） | `Reject` |
| 2 | ホストだけが送る種類（`State`、`Beat`、`ActionResult`、`SyncDone`、`Settled`、`Prepare`、`Load`、`Release`、`Abort`）なのに `from` がホスト席でない。または、ホスト宛ての種類（`Status`、`Sync`、`Propose`、`SettledAck`、`Cancel`、`Ready`、`Have`、`Prepared`、`StartFailed`、`StartReady`、`Started`、`Aborted`）を、ホストでない端末が受けた | `Reject` |
| 3 | `Attempt` 以外 | `Room` |
| 4 | `Match` 宛て（ホストが受ける、ホスト宛ての種類と、演奏の報告 `PlayStart`・`Judges`・`PlayEnd`・`Result`）: `attempt_id` が現在の `Match` の試行より小さい | `Past` |
| 5 | `Match` 宛て: `attempt_id` が現在の `Match` の試行と同じで、player だけが送る種類なら `from` がその試行の player | `Current` |
| 6 | `LocalPlay`・相手の表示宛て（ホストからの命令と、ほかの席の演奏のメッセージ）: `attempt_id <= floor` | `Past` |
| 7 | `LocalPlay`・相手の表示宛て: `attempt_id` が自分の `LocalPlay` の試行と同じ、または `LocalPlay` が `Idle` のときの `Prepare` | `Current` |
| 8 | それ以外（知らない先の試行など） | `Reject` |

ホストの端末は、演奏のメッセージを `Match` 宛て（4、5）と相手の表示宛て（6、7）の両方で照合する。`floor` は `LocalPlay` と相手の表示だけに効き、`Match` の照合には使わない。

- `Reject` は無視する。`Current` と `Room` だけが状態を変える。
- `Past` は状態を変えない。ただし `Abort` には、その試行のものを何も持っていなければ `Aborted` を返す（ホストの `owes` を消すため。`Dropping` 中なら破棄の確認が取れたときに返す）。それ以外の `Past` は無視する。
- 自分の席から自分への内部の受け渡し（第2.1節）は 1 と 2 を飛ばし、3 以降だけを通す。
- `floor` は「終わったと分かった最大の `attempt_id`」で、全端末が持ち、増える一方。次のときに上げる。
  - その試行の `Abort` か `Settled` を受けた
  - 採用した `State` が、その試行の終了を示している（`attempt` が無い、もっと新しい試行になっている、同じ試行で `phase` が `Aborting`・`Finished`・`Idle`、または `outcome` がある）。新しい試行 `n` を示す `State` では `n - 1` まで上げる
  - 自分の `LocalPlay` がその試行を手放した（失敗を報告した、破棄した、期限で諦めた）
  - 閉室した
- `floor` 以下の試行の命令（`Prepare`、`Load`、`Release`）には従わない。`floor` が上がったとき、その試行の `LocalPlay` が `Reserving`〜`Releasing` なら `Dropping` へ、`Playing` なら `Idle` へ移る（演奏は止めない。以後その演奏の `Judges`・`Tick`・`PlayEnd`・`Result` は送らない）。
- 各状態は、自分の段階に合う種類だけを受ける（例: `Load` は同じ試行の `Reserved` のときだけ）。合わないものは無視する。順序が入れ替わったメッセージを保留する処理（現行の `early_prepare`・`early_ready`）は持たない。

### 5.3 `Sync` の応答

メンバーの `Sync` に対し、ホストはその席へ次の順で送る。どれも `Match`、席の表、結果確定通知の保持から決まるので、再送用の状態は持たない。

1. `State`（現在のもの）
2. その席が未受領の `Settled`（`attempt_id` の昇順）
3. その席が `Aborting.waiting` にいるか `owes` を持っていれば、その試行の `Abort`
4. `Preparing` でその席が `prepared` に無ければ `Prepare`、`Loading` でその席が `held` に無ければ `Load`
5. `Sync.request_id` が名指しした要求の `ActionResult`（その席の要求の記録から。記録が無い、つまりホストがまだ処理していない要求は、`timeout` の失敗として記録して返す。あとからその要求が届いても処理せず、記録した失敗を返す）
6. `SyncDone { id, host_seq }`（最後）

**メンバーは `State` から要求の成否を決めない。** 要求の成否はホストの `ActionResult` だけで決める。`SyncDone` の `id` が最新の `Sync` と違うものは無視する。`SyncDone.host_seq` が自分の `State` より新しければ、`State` が届いていない（中継の保証の外）ので、同じ期限のうちに `Sync` を最大2回送り直す。名指しした要求が `SyncDone` までに答えられていなければ、`timeout` で失敗にする。キューに積んだ取消（`then`）は、要求の答えが成功のときだけ、その要求が作った試行（`ActionResult.attempt_id`）へ送り、成功と答える。要求の結果が分からないとき（自分の回線が落ちた、`Sync` が `timeout`）は、キューの取消を同じ理由で失敗にする（提案が有効なままかもしれないため）。

`Beat` のときも、ホストは接続中の各席へ 2、3 に加えて 4（`Prepare`・`Load`）を送り直す（実装の保険。受け取った端末は、すでに持っていれば無視する）。

`Release` は送り直さない（解除時刻がずれるため。開始確認の期限で無効になる）。

回復の経路はこの応答だけにする。

| きっかけ | 動作 |
| --- | --- |
| メンバー自身の復帰（`Welcome`）、ホスト席の `Up` | メンバーが、変わっていれば `Status`、応答待ちの要求、`LocalPlay` の現在の報告（下記）、`Sync` の順に送る |
| ホスト自身の復帰 | ホストからは送らない。メンバーの `Sync` に応える |
| `Beat`（ホストが `heartbeat` ごとに全員へ） | ホストは `Beat` と一緒に、接続中の各席へ応答の 2、3、4 を送る。メンバーは、`host_seq` が自分より新しければ `Sync` を送り、自席の表示（`State` の `seats`）が `LocalPlay` の現在の報告や自分の `Status` と食い違っていれば、その報告を1通送り直す |

`LocalPlay` の現在の報告: `Reserved` → `Prepared`、`Held` → `PlayStart` と `StartReady`、`Playing` → `Started`、`ended` があれば `PlayEnd` と `Result`。`Idle` で `floor` の試行の `Abort` を受けていれば `Aborted`。

`Beat` での送り直しは保険で、中継の保証（第6.1節）が守られていれば起きない。1秒ごとの再送（`Abort`、`Result`、`PlayEnd`、`StartFailed`）はなくす。

`Sync` を送って `resync` 以内に `State` が届かなければ、`Output::Disconnect` を出す（現行どおり。ただしホスト席が `Down` の間は数えない）。

### 5.4 結果の確定通知

- ホストは、`Released` 以降に終わった試行（`Decided` と `Void` の両方）について、確定した時点で `Settled { attempt_id, record }` を、その時点で部屋にいる全席へ送る。解除の前に中止した試行には出さない（`Abort` と `notice` で伝わる）。
- ホストは `unacked: BTreeMap<AttemptId, (RoundRecord, SeatSet)>` を `Match` の外に持つ。席は、その席から `SettledAck` を受けたとき（第5.2節の 1 と 2 を通ったもの）、その席が `Left` になったとき、閉室したときに外す。席の集合が空になった項目は消す。`Match` が次の選曲や次の試行へ進んでも消さない。項目は新しい16件までにする。
- 未受領の席へは、第5.3節のとおり `Sync` の応答と `Beat` のときに送り直す。
- `Settled` と `SettledAck` は `Attempt` の外にあるので、第5.2節の 4〜8 を通らない。**前の試行のものでも、次の選曲に進んだ後でも処理する**。終了済みの試行への `Prepare`・`Load`・`Release` は 6 で `Past` になり、無視される。
- 受け取った端末は、`settled`（`RoundFinished` を出した `attempt_id` の集合。新しい64件を残し、それより古い番号は出したものとして扱う）を見て、まだなら `RoundFinished` を1回出して記録する。すでに出していれば出さない。**どちらの場合も `SettledAck` を返す**（受領確認だけが欠落して再送されたときのため）。あわせて `floor` を上げる。
- ホスト自身の `RoundFinished` は、確定した時点で1回出す（同じ `settled` に記録する）。
- `RoundFinished` はこの通知からだけ出す。`State` の `outcome` からは出さない。例外は閉室のとき（`HostLeft`、`HostLost`）だけで、下の手順で `State` の `outcome` から出す。
- 制限: `State` も `Settled` も届かないまま閉室したときは、メンバーはホストの確定を知らないので、`Void { Disconnected }` になる（ホストだけが確定した内容を出す。通信では解けない）。解除の後の `State` と `Release` の両方が、ホストの回線の断とともに失われたまま閉室したときも、メンバーは出さない（メンバーはその試行が解除されたことを知らない）。
- 閉室の理由が `HostLeft`・`HostLost` のとき、`Released` 以降で `settled` に無い試行（ホストは `Match` の `Released`・`Playing`、`LocalPlay` が手放した解除済みの試行も含む。メンバーは、自分が参加し、解除を `State` でしか知らない試行も含む）を持つ端末は、試行ごとに（番号の昇順で）`RoundFinished`（`Void { code: disconnected, seat: None }`）を出してから `Closed` を出す。それ以外の理由（自分の退室、`Kicked`、`ResumeRefused`、`RelayError`）では `RoundFinished` を出さない（ホストが別の結果を確定している可能性があるため）。
- **閉室時の確定（メンバー）**: ホストは `State` を `Settled` より先に送るので、その間にホストが切れると、メンバーは確定を `State` でしか知らない。全員が選曲画面に戻っているときは、ホストが確定と同じ手順で `Idle` に進むため、最初の `State` に `attempt` が無い。そのため確定は `last_settled` と `history` の `attempt_id` でも持つ（`RoomState` の項）。メンバーの `close(HostLeft | HostLost)` は、試行の集合を `unsettled_released()`（`released`: `ReleaseStart` を出した試行と、`adopt_state` が `State` で解除を知った——`stage` が `Released` または `phase` が `Playing`、`outcome` が無い——自分が参加した試行。参加は `participants` に `(自席, 自分の入室)` があること、どちらかが不明なら `players` に自席があること。`took_part`）＋ 最後に採用した `State` の `attempt` が `outcome` を示す試行（`settled` に無く、かつこの端末がその試行を進行中の `State`〔`outcome` が無い〕で見たもの。`Mirror.seen_live` に新しい16件を持つ。席を引き継いだ端末や、確定の後に入った端末は演奏していないので出さない。昇順）にして、各試行を次で `give_round` する。`shown_settlement(id)` は `last_settled`（`attempt_id` が一致）、`history`（`attempt_id` が一致）、`attempt`（`outcome` が `Some`）の順に探し、見つかった試行はその `outcome` と結果で、見つからない試行は `Void { Disconnected, seat: None, stage: None }` と空の結果で出す。`Match::Finished` は解除の後の `settle` からしか作られないので、`State` が `outcome` を示す試行は必ず `Settled` の対象で、`released` に無い試行（`Release` を受け取っていない席、自分が player でない席）も含める。結果は、`last_settled` か `history` の記録の `results`（ホストの `RoundFinished` と一致する。`Void` も同じ）。`attempt` の `outcome` からしか分からないとき（古い形の `State`）だけ、席の表の `result` を席番号の順に並べたもの（`State` に載らない席の分は欠ける）。1試行1回は `give_round` の `settled` で保つ。送信の順（`State` → `Settled`）は変えない。ホスト側は変えない。第6回レビューの対応で、閉室の試行の集合に3つ目を足した: `seen_settled()`（`seen_live` にある試行で、最後の `State` の `last_settled`・`history` の `participants` に自分の席と入室があり、`settled` に無いもの）。入室が不明なとき（自分の入室が 0、`participants` が空、記録した自席の入室が 0）は、席番号や `results` では席を引き継いだ端末と区別できないので、`Session.played`（`local_step` が `LocalPlay` の試行番号を入れる。`Prepare` を受けた試行。復帰では保たれ、引き継いだ端末の新しい `Session` では空）で判定する。`took_part` も同じ。解除を知る前に切れ、復帰したときには `attempt` が無く `released` にも無い試行を拾う。`shown_attempt` も、`saw_live` に加えて `took_part`（`participants` に自分がいること）を求める（席を引き継いだ端末に旧端末のラウンドを出さない）。第5回レビューの対応で、メンバーが最後の `State` の `attempt` を閉室のときに見る記述（旧 `unsettled_released` のメンバーの枝）は削り、`State` を採用するとき（`adopt_state`）に `released` へ記録する。`released` は `BTreeMap<AttemptId, Vec<Participant>>` で、閉室の無効の `RoundFinished.participants` に使う（上限は `SETTLED_KEPT`）。外すのは `give_round` だけなので、部屋が次へ進んで `attempt` が消えても残る。演奏中に席を引き継いだ端末は、`participants` の入室が違うので対象に入らない。制限: `last_settled` は最新の1件だけなので、`State` で解除を知った試行の `Settled` を受け取れないまま次の試行まで確定して閉室すると、`Decided` は `history` から引けるが `Void` は無効（`Disconnected`）になる。`ReleaseStart` を出した試行も同じ。ホストは `Settled` を `Beat` ごとに送り直すので、接続が続く限り起きない。

## 6. 中継

### 6.1 中継の保証（前提）

| 中継が保証すること | `bmz-arena` が保証すること |
| --- | --- |
| 接続ごとに世代 `conn` を発行する（部屋の中で増える一方） | 第5.2節の照合 |
| 同じ席の新しい接続を受け入れたら、古い接続を切る。古い接続からのメッセージは以後配らない | 配られた場合も `conn` の不一致で捨てる |
| 接続中は、送り手ごとの順序を保ち、欠落させない | 取消・中止の確認、結果確定通知の保持 |
| **送信キューの上限超過などで配送を保証できなくなったら、黙って捨てずに、その席の接続を切る**（ほかの席へ `Down`）。席は保持し、その端末は `Resume` で戻れる | 切断・復帰の通知と `Sync` の応答で再同期する。15秒の判定はふつうの切断と同じ |
| 入室・退室・切断・復帰を全員へ通知する。復帰した端末には、各席の `conn` と切断からの経過時間（`down_ms`）を渡す | 席の表を通知だけで更新する |
| 席ごとに `membership_id` を発行する（入室のたびに新しい値、`Resume` では不変）。`Joined` と `Welcome` の各席に載せる。**`Welcome` には、その端末自身の `membership_id` も載せる（`Join` と `Resume` の両方。`Resume` では同じ値）** | `Welcome` で値が替わっていた席は `Left` → `Joined` と同じに扱う（第3.5節）。試行の開始時の席と入室の対応を記録し、履歴・`last_settled`・`RoundFinished` に載せる |
| 入室ごとに、15秒（`PLAY_RESUME_MS`）以上の切断をした最後の接続世代 `lapsed_conn` を持ち、`Welcome` の各席に載せる。`Resume` の成功時に（15秒以上のとき）切れていた `conn` で更新し、入室のたびに空に戻す。復帰した本人の分は載せない。まだ終わっていない切断は `down_ms` | ホストは、`lapsed_conn` が知っていた世代以降の席を棄権に数える（第4.1節の 2c）。過去の切断の件数に左右されない |
| 配送の打ち切りは、ソケットを閉じるだけでよい（Close Code は任意）。`Resume` の応答は `Welcome { resumed: true }` | `Input::LinkDown` で受け、`Resume` する |
| 切断した席を30秒保持する。ホストが30秒戻らない、またはホストが退室したら、閉室して全員へ通知する | 閉室の通知で、未確定の試行を無効にして終える |
| 再開は、入室時に渡した再開用のトークンを持つ接続に限る | トークンはメモリ上だけに置く。アプリを再起動したら再開せず、新しく入室する |

組み込み側（`bmz-player`）の送信キューも同じ方針にする。上限を超えたら捨てずに接続を切り、`Input::LinkDown` を渡して `Resume` する。`Session` は `Link::Down` の間 `ToRelay::Send` を出さない（キューにためない）。復帰のときに送るものは、状態から作り直す（第5.3節）。

### 6.2 通信型

`crates/bmz-arena-proto/src/relay.rs` に置く。中継は `body` を読まない。形はたたき台で、中継の実装に合わせて調整する。

```rust
pub struct Conn(pub u64);   // ids.rs。serde(transparent)

pub enum Recipient { All, Seat(Seat) }   // bmz-arena の api.rs から移す。bmz-arena は再公開する

#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToRelay {
    Join   { room: RoomId, name: String, protocol: u32, ticket: Option<String> },
    Resume { room: RoomId, seat: Seat, token: String },
    Send   { to: Recipient, body: PeerMessage },
    Leave,
    #[serde(other)]
    Unknown,
}

#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromRelay {
    Welcome(Welcome),                                  // Join と Resume の両方への応答
    Joined { seat: Seat, name: String, conn: Conn, membership_id: MembershipId },   // `membership_id` は無ければ 0
    Left   { seat: Seat },
    Down   { seat: Seat },
    Up     { seat: Seat, conn: Conn },
    Msg    { from: Seat, conn: Conn, body: PeerMessage },
    Closed { reason: CloseReason },
    #[serde(other)]
    Unknown,
}

pub struct Welcome {
    pub seat: Seat,
    pub conn: Conn,
    pub token: String,
    pub host: Seat,
    pub capacity: u8,             // 席番号は 1..=capacity。範囲外の席の通知（`Joined`・`Welcome.seats`）は `Session::new`・`Welcome`・`Joined` のどれでも無視する
    pub resumed: bool,
    #[serde(default)]
    pub membership_id: MembershipId,   // この端末自身の入室。`Resume` では変わらない。無ければ 0（中継が送らない）
    pub seats: Vec<SeatInfo>,     // 自分以外の席
}

pub struct SeatInfo {
    pub seat: Seat,
    pub name: String,
    pub conn: Conn,               // その席の最新の世代
    #[serde(default)]
    pub membership_id: MembershipId,   // 入室ごとの識別子。無ければ 0
    pub down_ms: Option<u64>,     // 切断中なら、切断からの経過ミリ秒
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lapsed_conn: Option<Conn>,   // 終わった切断のうち PLAY_RESUME_MS 以上だったものの、最後に切れた接続の世代
}

// lib.rs: 中継と端末が共有する、演奏中の席が戻れる時間
pub const PLAY_RESUME_MS: u64 = 15_000;

#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    Left,            // 自分の退室（Session が作る）
    HostLeft,
    HostLost,        // ホストが30秒戻らなかった
    Kicked,
    ResumeRefused,   // 席の保持期限を過ぎた、トークンが違う
    Full,
    NotFound,
    VersionMismatch,
    RelayError,
    #[serde(other)]
    Unknown,
}
```

- 第5回レビューで、`Join` と `Resume` の両方の `Welcome` に本人の `membership_id` を載せることにした。省略すると `snapshot().my_membership_id` が 0 になり、同じ席の別の入室を判別できない。
- 中継は同じリポジトリの `bmz-arena-relay/` に追加し、BMZ IRとは別のWorkerで運用する。全体設計の第12節の2では `wrangler dev` を使い、`ticket` は `None` とする。第12節の3でBMZ IRが発行した入室券を渡す。
- `CloseReason` は `bmz-arena` の `api.rs` から proto へ移す。`OwnLinkLost` は削る。
- `Msg.body` が読めない JSON のときは、その `Msg` だけを捨てる。

## 7. 分岐のハッシュ

`#RANDOM` と `#SWITCH` で実際に選ばれた値の列を、全員で照合する。同一配置の指定（`require_same_layout`）とは無関係に、常に照合する。

```rust
// crates/bmz-arena-proto/src/chart.rs
pub fn branch_hash(random: &[i32], switches: &[u64]) -> Sha256Hex
```

- 入力: `bmz_chart::ImportResult` の `bms_random_choices`（`Vec<i32>`）と `bms_switch_choices`（`Vec<u64>`）。`bmz-arena-proto` は `bmz-chart` に依存しないので、スライスで受ける。
- 順序: 記録された順（譜面での出現順）のまま。並べ替えない。
- 計算: SHA-256。`bmz-arena-proto` がすでに依存している `sha2` を使う（依存は増えない）。次のバイト列を順に与える。
  1. `random.len()` を `u64` のリトルエンディアン（8バイト）
  2. `random` の各値を `i32` のリトルエンディアン（4バイトずつ）
  3. `switches.len()` を `u64` のリトルエンディアン（8バイト）
  4. `switches` の各値を `u64` のリトルエンディアン（8バイトずつ）
- 出力: 小文字16進64桁（`layout_hash` と同じ `hex_digest`）。
- 分岐の無い譜面と BMSON は両方とも空で、値は `374708fff7719dd5979ec875d56cd2286f6d3cf7ec317a3b25632aab28ec37bb`（0のバイト16個の SHA-256）。doc テストに入れる。

`PlayStart` に `#[serde(default)] pub branch_hash: Sha256Hex` を足す。組み込み側が、読み込みの結果から計算して入れる。

ホストは `Loading` の検査（第3.2節の 3）で比べる。次のどちらかなら、解除の前に全員中止する。

- `branch_hash` が小文字16進64桁でない（古い端末が送らなかった場合を含む）
- 登録済みのほかの席の `branch_hash` と違う

理由は `AbortReason { code: ErrorCode::BranchMismatch, seat: Some(後から登録した席), stage: Some(StartStage::Loading) }`。JSON の値は `branch_mismatch`。`Prepare` で配った `bms_random_seed` が正しく使われたことの確認にもなる。

## 8. 公開 API

### 8.1 `Session`

```rust
impl Session {
    pub fn new(config: SessionConfig, ids: IdSource, now: Instant) -> Session;
    pub fn handle(&mut self, now: Instant, input: Input) -> Vec<Output>;
    pub fn poll(&mut self, now: Instant) -> Vec<Output>;
    pub fn next_deadline(&self) -> Option<Instant>;
    pub fn pending_deadline(&self) -> Option<Instant>;
    pub fn snapshot(&self) -> ArenaSnapshot;
    pub fn revision(&self) -> u64;
    pub fn is_host(&self) -> bool;
    pub fn resume_request(&self) -> ToRelay;   // 追加。ToRelay::Resume { room, seat, token }
}
```

- `new` の直後に `poll` を1回呼ぶ約束は変えない（`Hello` と、ホストなら最初の `State` を送る）。
- `next_deadline()` は、`Match`、`LocalPlay`、応答待ちの要求、`Sync` の待ち、ホストの `Beat` の時刻の最小値。`pending_deadline()` は `Beat` を除いたもの。
- 入力と時刻が同じなら出力も同じ、という性質は変えない。

### 8.2 入力と出力

```rust
pub struct SessionConfig {
    pub room_id: RoomId,
    pub my_name: String,
    pub version: String,
    pub settings: RoomSettings,   // ホストだけが使う
    pub rules: RoomRules,         // ホストだけが使う
    pub timeouts: Timeouts,
    pub welcome: Welcome,         // 入室時に中継から受けたもの（resumed は false）
}

pub enum Input {
    Command(ArenaCommand),
    Relay(FromRelay),   // 中継から受けたものをそのまま渡す
    LinkDown,           // 自分の接続が切れた（組み込み側が検知する）
}

pub enum Output {
    Event(ArenaEvent),
    Relay(Box<ToRelay>),             // Send と Leave だけ
    Disconnect { reason: ErrorCode },
}
```

- 応答待ちの間の予約（第5回レビューの対応）。メンバーに応答待ちの要求があるとき、予約できる操作は表のとおり。`Ready(false)` は試行を名指しする操作、`Cancel(None)` は「応答待ちの提案」を指す操作で、前者の番号の照合は予約の可否より先に行う（`StaleState` はその前）。
  | 応答待ち | 操作 | 結果 |
  | --- | --- | --- |
  | `Propose` | `Cancel { attempt_id: None }` | 予約 |
  | `Propose` | `Ready { ready: false, .. }` | `WrongAttempt`（試行の番号がまだ無い） |
  | `Ready { attempt }` | `Ready { ready: false, attempt_id }` で `attempt_id == attempt` | 予約。応答の後に、その試行宛てに `Ready(false)` を送る（`Then` は宛先を持つ） |
  | `Ready { attempt }` | 同じで `attempt_id != attempt` | `WrongAttempt` |
  | `Ready { attempt }` | `Cancel { attempt_id: None }` | 選曲者なら予約、違えば `NotPicker` |
  | すでに予約がある、`Cancel`・`Unready` の応答待ち、上以外 | | `Busy` |
  `AllowedActions.unready` は、提案の応答待ちの間 `Err(WrongAttempt)` になる。同じ `request_id` で内容が違う操作は `DuplicateRequest` で応答するだけで、元の要求の記録（`req_log`）の答えは書き換えない（記録するのは最初の答えだけ。`record_result` と `answer_event` に分けた）。
- 入室（`Join`）は組み込み側が行い、`Welcome` を受けてから `Session` を作る。入室を断られたとき（`Closed`）は `Session` を作らない。
- 再接続は、組み込み側がソケットをつなぎ直し、`resume_request()` を送り、中継の応答（`Welcome` か `Closed`）を `Input::Relay` で渡す。
- `Output::Disconnect` を受けた組み込み側は、接続を切り、`Input::LinkDown` を渡し、上の再接続を行う。
- 中継に届かないまま組み込み側が再接続を諦めるときは、`Input::Relay(FromRelay::Closed { reason: RelayError })` を渡す。`Session` は自分の回線の時間を数えない。

| 入力 | 動作 |
| --- | --- |
| `Welcome`（`resumed: true`） | `Link::Up`、トークンの更新、`membership_id` の照合（第3.5節）、第4.1節（ホスト）、第5.3節（メンバー） |
| `Joined` | 席を追加。`membership_id` が既存の席と違えば、先に `Left` と同じ処理をする。ホストはその席へ `State` を送る |
| `Left` | 席を削除。演奏中なら `End::Left`。開始手順の途中なら全員中止。現行の `MemberLeft` と同じ扱い |
| `Down` | `Presence::Down { since: now }`。解除の前の player なら全員中止（現行どおり） |
| `Up` | `Presence::Up { conn }`。ホスト席ならメンバーは第5.3節の送り直し |
| `Msg` | 第5.2節 |
| `Closed` | 第5.4節の最後の項のあと `ArenaEvent::Closed` を出し、以後の入力を無視する |
| `LinkDown` | `Link::Down { since: now }`。メンバーは応答待ちの要求と `Sync` の期限を止める |

削るもの: `Input::Peer`・`MemberJoined`・`MemberLeft`・`MemberDisconnected`・`MemberResumed`・`ConnectionLost`・`ConnectionResumed`・`Closed`、`Output::Send`・`Output::Leave`、`Member`、`SessionConfig` の `generation`・`capacity`・`my_seat`・`host_seat`・`members`。

`ArenaCommand` は変えない（`PlayStart` の中身に `branch_hash` が増えるだけ）。

### 8.3 `ArenaSnapshot` とイベント

```rust
pub struct ArenaSnapshot {
    pub room_id: RoomId,
    pub revision: u64,
    pub my_seat: Seat,
    pub my_membership_id: MembershipId,   // この端末の入室（`Welcome.membership_id`）。0 は不明。`Resume` では変わらない（最初の `Welcome` が 0 だったときだけ、あとの `Welcome` の値で1度埋める）
    pub is_host: bool,
    pub room: RoomState,
    pub locked: bool,
    pub cancelling: bool,
    pub reconnecting: bool,
    pub leaving: bool,
    pub allowed: AllowedActions,
}
```

- `generation` を削る。
- `room` は、ホストでは `Match`・席の表・集計から毎回生成する（`view.rs`）。`Phase`・`StartStage`・`SeatStart`・`SeatLink`・`SeatView.ready`・`have`・`result` はすべて導出する。メンバーでは最後に採用した `State`。
- `host_seq` は、生成した `RoomState`（`host_seq` を除く）が前回送ったものと違うときに進め、`State` を全員へ送る。
- `revision` は、`ArenaSnapshot` 全体（`revision` を除く）が前回と違うときに進め、`StateChanged` を出す（1回の `handle`・`poll` につき1回まで）。比べる項目を手で選ばない。ラウンド数の変更や、相手が SELECT に戻ったことも、これで反映される。
- フラグは保持せず導出する。現行のテスト（`cancel_races.rs` ほか）の期待値を変えないこと。
  - `reconnecting`: `Link` が `Down`
  - `cancelling`: 応答待ちの要求が取消（`Cancel`、`Ready(false)`）、または `LocalPlay` が `Dropping`
  - `locked`: 応答待ちの要求が `Propose(ready)`・`Ready(true)`、または `room` で自席が `ready`、または `LocalPlay` が `Idle`・`Dropping` 以外
  - `leaving`: `Leave` を出した

イベントの変更:

| イベント | 変更 |
| --- | --- |
| `RoundFinished` | `results: Vec<(Seat, SeatResult)>` を足す。試行ごとに1回。次の選曲に進んだ後に出ることがある（第5.4節）。`participants: Vec<Participant>`（試行の開始時の席と入室の対応）を足す。部屋全体に出すので、自分が参加したかは `participants` に `(my_seat, my_membership_id)` があるかで判定する |
| `OpponentResult` | 部屋が有効な結果を持つ演奏について、終了の順、切断、ホストの断に関係なく、`OpponentEnd` の前に1回（`OpponentBegin` ごと）。直接届いた `Result` は、部屋が受け取る間（その席の `PlayEnd { aborted }`、退室、15秒切断の前）だけ表示する。表示が受け取れないまま `Watch::end` になるときは、その直前に部屋の結果（`SeatResult.clear`）から出す。棄権して結果の無い席には出さない。ホストは復帰時に、自分の `PlayEnd`・`Result` の再送を `Match` の復帰処理より先に行う。ただし部屋が自席を棄権として持つとき（`end` が `Quit`・`Left`・`Lapsed`、または `end` が無く今回の不在が `play_resume` 以上で `Match` が `Lapsed` にして捨てるとき）は、何度復帰しても `Result` を送らない（第4.1節）。表示側の棄権の判定は `play_id` も照合する。**例外**: 自分の演奏を開始できなかった端末（`PlayStarted` を返さなかった）は、試行を手放した時点で表示が終わり、部屋が結果を持っていなければ `OpponentResult` は出ない（第3.7節。ランプは `RoundFinished.results[].clear`） |
| `ActionResult` | `revision` は、その入力の処理が終わった時点の値（直後の `snapshot().revision`、`Session::revision()` と同じ）。拒否、同じ `request_id` の再送への応答、メンバーがホストの応答を受けて出す応答も同じ。`emit_result` は仮の値を入れ、`finish` が最後の `commit_view` のあとで書き換える。そのまま次の操作の `expected_revision` に使える |
| `OpponentEnd` | `OpponentEnd { seat: Seat }` にする。`OpponentBegin` を出した席ごとに、その試行を手放すとき（`floor` が上がるとき、閉室）に必ず1回出す。相手の表示は試行に紐づく値として `watch.rs` が持つ |
| `Closed` | `reason` は proto の `CloseReason` |

`Timeouts` から `own_link`、`host_resume`、`resend` を削る。ほかは変えない。

### 8.4 削るもの

- `epoch` 一式: `Hello.epoch`、`RoomState.epoch`、`Beat.epoch`・`session_id`、席ごとの過去の `epoch` の記録、`SessionConfig.generation` を混ぜた起動の識別
- `Beat` からの推測: 離れた `epoch` の `Beat` を2回待つ処理、再同期中の `State` を2回待つ処理、`seen_epochs`・`expected`・`revive`・`candidate`・`host_notified`
- ホスト再起動の引き継ぎと、試行番号の数え直し（`attempt_id` は部屋が続く限り増える一方）
- 自分の回線の60秒（`Timeouts::own_link`、`CloseReason::OwnLinkLost`、`own_dropped`・`own_down_since`・`host_away_since`）。メンバーがホストの不在を自分で30秒数える処理も削る（閉室は中継の通知だけ）
- `finish()` の8回、`run_timers()` の16回のループ、`reconcile*`、`ViewKey`、`to_host`・`from_host`
- `Att` の `Option<Instant>` 群、`resume_dl`・`result_dl`・`host_resume_dl`・`lost_at`・`dirty`、`Step`・`Flow`・`Step::Failed`、`ResultResend`・`EndResend`、`early_prepare`・`early_ready`・`EarlyResult`
- `notify_outcome` と `notified`（第5.4節に置き換え）

## 9. 再接続・再起動

| ケース | 中継の通知 | 動作 |
| --- | --- | --- |
| メンバーの切断、15秒未満で復帰 | `Down`、`Up`（新しい `conn`） | 演奏は続く。メンバーは第5.3節の送り直しをする |
| メンバーの切断、15秒以上30秒未満で復帰 | `Down`、`Up` | 未確定の演奏は15秒で `End::Lapsed`。同じ入室のまま部屋に戻れる。受理済みの結果は維持 |
| メンバーの切断、30秒 | `Left` | 席が空く。以後の `Resume` は `Closed { ResumeRefused }` |
| ホストの切断、15秒未満で復帰 | `Down`、`Up` | 通常どおり。ホストの結果は復帰してから事実になる |
| ホストの切断、15秒以上30秒未満で復帰 | `Down`、`Up` | ホスト席が `End::Lapsed`（棄権）。離席中に演奏が終わっていても棄権。ほかの player が誰も接続していなければ無効（`host_alone`） |
| ホストの切断、30秒 | `Down`、`Closed { HostLost }` | メンバーは未確定の試行を無効にして閉じる。ホストは `Resume` を断られ、同じく無効にして閉じる |
| 両者が切断し、どちらも15秒未満で復帰 | それぞれ `Down`、`Up` | 通常どおり。先に切れた順、先に戻った順に関係しない（席の表を `Welcome` で置き換えるので、接続中の席に期限が残らない） |
| 中継が配送を保証できなくなった席 | その席を切断。`Down`、`Up` | 上の切断と同じ。復帰後の `Sync` の応答で再同期する |
| ホストの切断中にメンバーが15秒以上切断して、先に復帰 | `Down`、`Up`（ホストは見ていない） | ホストの復帰の `Welcome` の `lapsed_conn` で、メンバーを `End::Lapsed`（棄権）にする（第4.1節の 2c）。両者なら無効（ホストの `Lapsed` とメンバーの `Lapsed`） |
| ホストの切断中に席の入室者が替わった（メンバーのアプリ再起動） | ホストは `Left`・`Joined` を見ない。`Welcome` の `membership_id` が替わる | 旧席は `Left`（演奏中なら棄権）、新しい席は何も引き継がない（要求の記録、`owes`、勝ち数、選曲権、未受領の `Settled`）。旧席が選曲権の持ち主（`Agg.picker`）ならホストに移る。試行を提案した席（`Agg.attempt_picker`）は変えないので、その試行が `Decided` になったあとの順番は旧席の番号から進める |
| メンバーのアプリ再起動 | `Left`、`Joined`（新しい `conn`） | 演奏中なら `End::Left`（棄権）。席の記録を作り直す。新しいアプリは `Join` で入り直す。古い席が空くまで（最大30秒）は入り直せない（第12節の2で受け入れる） |
| ホストのアプリ再起動 | `Down`、30秒で `Closed { HostLost }` | ホストはトークンを失うので戻れない。未確定の試行は無効。新しいアプリは別の部屋を作る |
| ホストの明示的な退室 | `Closed { HostLeft }` | すぐ閉室。未確定の試行は無効 |
| 古い接続のメッセージが配られた | `Msg`（古い `conn`） | 第5.2節の 1 で捨てる |

## 10. 第1段階: 再現テスト

`crates/bmz-arena/tests/regressions.rs` を新しく作り、現行の API（`Net`、`SimPlayer`、`Input::Peer` など）で書く。各テストの doc コメントに、指摘の番号と期待値を書く。勝敗は、各席の `RoundFinished` の列（`stalls.rs` の `round_outcomes` と同じ集め方）で比べる。

「現状」は、オーナーの検証と現行のコードから見込んだ結果。第1段階で実際の成否を記録する。

### 10.1 ①〜⑥

| テスト名 | 手順 | 期待値 | 現状 |
| --- | --- | --- | --- |
| `r1_release_from_before_a_host_restart_does_not_start_the_guest` | `hold_between(HOST, GUEST, "release")` で試行1の `Release` を保留して開始。ホストを切断し、`restart.rs` の `replace_host` と同じ方法で新しいホストに替えて復帰。新しいホストの `load` を `Load::Never` にして試行を開始し、ゲストが待機（`sim.held`）、ホストが読み込み中になったら `release_held()` | ゲストの `release_starts` が増えない。`sim(GUEST).started` が `false`。ホストは `Starting`（`Loading`）のまま | 失敗（ゲストだけ開始する） |
| `r2_host_down_2s_after_the_guest_result_is_a_normal_round` | ゲストを `Play::GaugeOut`（先に結果を送る）、ホストを `Play::Finish { ex: 300 }` にして開始。ホストにゲストの結果が届いたあと、ホストの演奏が終わる1秒前に `disconnect(HOST)`。2秒後に `resume(HOST)`、60秒進める | 両席とも `Decided { winner: HOST, forfeits: [] }` | 通る見込み |
| `r2_host_down_16s_after_the_guest_result_forfeits_the_host` | 同じ手順で16秒 | 両席とも `Decided { winner: GUEST, forfeits: [HOST] }` | 失敗（両席ともホスト勝利） |
| `r2_host_down_31s_after_the_guest_result_is_void_on_both` | 同じ手順で31秒 | 両席とも `Void`、両席とも `Closed`、勝利数は0 | 失敗（ホスト側がホスト勝利） |
| `r3_both_back_within_3s_is_a_normal_round` | 両席の `song` を40秒にして開始。5秒後から、先に切断する席と先に復帰する席の4通り（ホスト・ホスト、ゲスト・ホスト、ホスト・ゲスト、ゲスト・ゲスト）を1秒おきに行う（どちらの切断も3秒以内）。60秒進める | 4通りとも、両席が `Decided { winner: HOST, forfeits: [] }` | ゲストが先に復帰する2通りで失敗（ゲスト棄権） |
| `r4_lost_release_and_abort_do_not_keep_the_guest_waiting` | ホストが提案。`drop_all_between(HOST, GUEST, "release")` と `"abort"`。ゲストが準備OK。ホストが `Finished`（無効）になるまで進め、さらに `heartbeat + 1` 秒進める | `sim(GUEST)` に予約も待機も残らない（`is_clear()`）。ゲストの `pending_deadline()` が `None` | 失敗（読み込み開始から65秒残る） |
| `r4_late_release_after_a_void_does_not_start_the_guest` | `hold_between(HOST, GUEST, "release")`、`drop_all_between(HOST, GUEST, "abort")`。ホストが `Finished`（無効）になってから `release_held()` | ゲストの `release_starts` が0、`sim(GUEST).started` が `false` | 失敗（ゲストが開始する） |
| `r5_lost_final_state_still_finishes_the_round_on_the_guest_auto` | `rounds: 1`。`stalls.rs` の `lost_outcome_state_...` と同じ方法で、結果を確定する `State` を1回だけ落とす（`drop_next(HOST, GUEST, "state")`）。両席を RESULT にしてから SELECT に戻し（自動遷移）、30秒進める | `round_finished` が両席とも1。内容が同じ | 失敗（ゲストが0回） |
| `r5_lost_final_state_still_finishes_the_round_on_the_guest_manual` | 同じ手順で、SELECT に戻す代わりに `next_round()` | 同上 | 失敗（ゲストが0回） |
| `r6_abort_right_after_the_start_is_a_forfeit_with_started_delayed_100ms` | ホストを `Play::Quit`（開始直後に中断する `notes`）、ゲストを `Play::Finish`。`delay(GUEST, HOST, "started", 100ms)` で開始。60秒進める | 両席とも `Decided { winner: GUEST, forfeits: [HOST] }` | 通る |
| `r6_abort_right_after_the_start_is_a_forfeit_with_started_delayed_3s` | 同じ手順で3秒。前提として、ホストの `PlayEnd(Aborted)` がゲストの `Started` より先にホストへ届くことを確かめる | 同上 | 失敗（無効、`result_missing`） |

### 10.2 その他5件

| テスト名 | 手順 | 期待値 | 現状 |
| --- | --- | --- | --- |
| `o1_applied_options_must_match_the_planned_ones` | 両席 `arrange: "off"` で準備OK（制限のない部屋）。準備OKの応答のあと、`Load` の前に `sim(GUEST).options.arrange = "mirror"` | どの席にも `ReleaseStart` が出ない。試行は中止され、`notice` が入る | 失敗（開始する） |
| `o2_srandom_room_refuses_a_missing_algorithm_at_ready` | `SetRules` で `srandom_algorithm: Fixed("x")`。ゲストが `arrange: "s-random"`、`srandom_algorithm: None` で準備OK | `Err(RulesViolation)` | 失敗（受理する） |
| `o2_srandom_room_aborts_a_missing_algorithm_at_play_start` | 同じ部屋。ゲストは `Some("x")` で準備OKし、そのあと `sim(GUEST).options.srandom_algorithm = None` | どの席にも `ReleaseStart` が出ない | 失敗（開始する） |
| `o3_ex_above_the_maximum_is_not_taken` | `total_notes` 200（満点400）。ゲストを `Play::Finish { ex: 401 }`、ホストを `Play::Finish { ex: 300 }` | 申告の401は受け取らず捨てる。ゲストの判定列がそろっているので、判定列から出した EX 400 で確定し、400対300でゲストが勝つ（`Decided { winner: GUEST, forfeits: [] }`、ゲストの `SeatResult.ex` は400）。`State` と `history` のどの `SeatResult` も `ex <= max_ex` | 失敗（ゲストが401で勝つ。勝者は同じだが EX が満点を超える） |
| `o4_revision_moves_when_the_rounds_change` | ホストが `SetSettings { rounds: 5 }` | 両席の `revision` が増え、両席に `StateChanged` が出る。ゲストの `room.settings.rounds` が5 | 失敗 |
| `o4_revision_moves_when_the_opponent_returns_to_select` | 1ラウンド終えて両席を RESULT にする。ゲストだけ SELECT に戻す | ホストの `revision` が増え、ホストに `StateChanged` が出る。ホストの `room` でゲストの `scene` が `Select` | 失敗 |
| `o5_opponent_end_follows_opponent_begin_when_the_load_fails` | ゲストの `PlayStart` がホストに届いて `OpponentBegin` が出たあと、ホストの読み込みを失敗させる（`Load::Fail`）。中止が終わるまで進める | `OpponentBegin` を出した席で、`OpponentEnd` の数が `OpponentBegin` の数と同じ | 失敗（`OpponentEnd` が0） |

### 10.3 補足1・補足2

現行の型で書ける範囲を第1段階で、新しい型が要る分を第2段階で足す。

| 段階 | テスト名 | 手順 | 期待値 |
| --- | --- | --- | --- |
| 1 | `s1_a_seat_cut_after_lost_messages_resyncs_during_a_play` | 演奏中に `block(HOST, GUEST)` で2秒ぶん黙って落とし、`disconnect(GUEST)`、`clear_drops()`、3秒後に `resume(GUEST)`。60秒進める | 両席とも同じ `Decided`（棄権なし）。`round_finished` が両席とも1 |
| 1 | `s1_a_seat_cut_after_lost_messages_resyncs_before_the_start` | `Confirm` で同じことをする | ゲストの `room` がホストの `room` と同じになる。そのあと1ラウンド遊べる |
| 1 | `s2_start_orders_of_a_finished_attempt_are_ignored` | 1ラウンド終え、次の選曲で試行2を提案する。試行1の `Prepare`・`Load`・`Release` をゲストへ `inject` | ゲストに `PrepareStart`・`StartChart`・`ReleaseStart` が出ない。試行2は通常どおり進む |
| 2 | `s1_a_relay_overflow_cut_resyncs`（`reconnect.rs`） | `Net::overflow(GUEST)`（第11.1節）を演奏中、`Loading`、`Finished` で行い、3秒後に復帰 | 演奏中は通常の結果。`Loading` は全員中止のあと再提案できる。`Finished` は `RoundFinished` が1回 |
| 2 | `s2_settled_is_taken_after_the_next_selection_began`（`settled.rs`） | 確定時の `settled` をゲスト宛てに1回落とす。次の選曲へ進み（自動、手動）、試行2を `Confirm` まで進める。`heartbeat` を待つ | ゲストに試行1の `RoundFinished` が1回出る。内容はホストと同じ。試行2は影響を受けない |
| 2 | `s2_a_resent_settled_is_acked_again_without_a_second_round_finished`（`settled.rs`） | ゲストの `settled_ack` を1回落とす。`heartbeat` を2回待つ | ゲストの `RoundFinished` は1回。ゲストは `SettledAck` を2回送る。そのあとホストは `Settled` を送らない |
| 2 | `s2_settled_of_an_old_connection_is_not_acked`（`settled.rs`） | 古い `conn` の `SettledAck` をホストへ配る | ホストの未受領が消えない |

`s1_*`（第1段階）と `r2_..._2s`、`r6_..._100ms` は現行でも通る見込み。通ればそのまま回帰テストとして残す。

### 10.4 fuzz の条件（第1段階）

`fuzz.rs` の `problems_of` に次の条件を足す。第1段階では再起動のない条件（`NONE`）だけに適用する。現行では失敗するシードが出るはず（⑤）。失敗したシードの番号を PR の説明に書く。

> 閉室・退室していない全席で、試行ごとの `RoundFinished` がちょうど1回で、内容（`outcome`）が一致する。どれかの席が `RoundFinished` を出した試行は、すべての席について数える（片方だけ0回も問題として数える）。

### 10.4b 第3回レビューの回帰テスト

| ファイル | テスト名 |
| --- | --- |
| `tests/host_reports.rs` | `h1_ticks_during_a_cut_do_not_push_out_the_hosts_quit`、`h1_ticks_during_a_cut_do_not_push_out_the_hosts_result`、`h1_a_quit_during_a_16s_cut_after_the_guest_quit_is_void`、`h2_a_start_made_while_the_host_was_cut_for_16s_forfeits_the_host`、`h2_the_same_with_a_guest_that_ends_after_the_host_is_back`、`h2_a_start_never_made_during_a_16s_cut_is_void` |
| `tests/reconnect.rs` | `q4_a_16s_outage_that_ended_while_the_host_was_cut_forfeits_the_guest`、`q4_both_away_for_16s_is_void_when_the_guest_is_back_first`、`q4_a_long_outage_is_not_hidden_by_a_short_one_after_it`、`q4_an_outage_of_an_earlier_attempt_is_not_counted`、`q4_an_outage_the_host_saw_end_is_not_counted_again`、`q4_an_outage_still_running_when_the_host_is_back_counts_from_its_start`、`deadlines_wait_while_the_host_is_cut`、`a_cut_before_the_release_aborts_everyone` |
| `tests/restart.rs` | `q1_a_seat_taken_over_while_the_host_was_cut_is_a_leave_and_a_join`、`q1_a_take_over_with_the_host_away_16s_is_void`、`q1_a_resumed_seat_keeps_its_membership` |
| `tests/cancel_races.rs` | `a_cancel_behind_a_proposal_lost_with_the_hosts_link_is_answered_by_the_host`、`no_cancel_answer_before_the_host_processed_the_proposal`、`a_proposal_refused_after_the_hosts_return_drops_the_queued_cancel`、`a_queued_cancel_fails_when_the_guests_own_link_drops`、`a_request_named_in_a_sync_is_never_processed_later`、`a_lost_answer_is_given_again_with_the_sync` |
| `tests/rules.rs` | `a_rule_set_when_finished_replaces_the_one_reserved_during_the_play`、`the_same_when_the_next_selection_begins_with_a_proposal`、`the_same_when_the_room_goes_on_by_itself` |
| `tests/host_gone.rs` | `a_guest_whose_start_failed_after_the_host_was_cut_still_gets_the_void_round`、`the_same_when_the_guests_failure_is_reported_but_lost_with_the_hosts_link`、`a_guest_that_knows_the_release_only_from_the_state_gets_the_void_round`、`no_void_round_for_an_attempt_that_was_not_released`、`no_second_round_finished_when_the_round_was_settled_before_the_room_closed` |
| `tests/values.rs` | `a_result_with_clear_255_is_taken_as_not_arrived`、`a_valid_result_after_an_invalid_one_is_taken`、`the_local_players_clear_is_sent_as_it_is` |
| `tests/outcomes.rs` | `the_remaining_player_wins_at_the_result_deadline_without_a_result`、`both_forfeit_by_the_result_deadline_is_void`、`a_forfeit_before_both_starts_are_confirmed_is_void` |
| `src/session/tests.rs` | `host_back_decides_once_after_every_fact`、`an_unstarted_host_whose_release_fell_due_while_it_was_away_is_void`、`ticks_while_the_host_is_cut_are_not_kept`、`answers::a_state_never_answers_a_pending_request`、`answers::a_sync_done_of_an_older_sync_is_ignored`、`answers::a_sync_done_ahead_of_its_state_asks_again` |
| `bmz-arena-proto/tests` | `sync_carries_its_id_and_the_request_it_names`、`a_bare_sync_still_reads`、`an_action_result_carries_the_attempt_it_made`、`joined_has_its_documented_shape`、`a_relay_that_sends_no_membership_or_lapsed_conn_is_read_as_zero_and_none`、`a_missing_lapsed_conn_is_not_written_and_a_filled_one_round_trips`（第4回で名前と中身を変更） |

追加のレビュー対応: `tests/reconnect.rs` に `a_finished_room_goes_on_when_the_guest_dropped_during_the_hosts_cut`、`a_status_given_while_the_host_was_cut_reaches_it_when_it_is_back`、`exactly_15000_ms_away_is_a_forfeit_however_the_host_learns_of_it`、`ms_14999_away_is_not_a_forfeit_however_the_host_learns_of_it`。`tests/restart.rs` に `q1_the_new_member_is_told_the_round_the_host_settled_on_its_return`。`tests/values.rs` に `a_result_the_host_cannot_take_is_not_resent_by_the_beat`。`tests/late_messages.rs` に `a_hello_of_protocol_1_is_refused`。`src/session/tests.rs` の `ticks_while_the_host_is_cut_are_not_kept` は、1000回の `Tick` のあとの `PlayEnd` が復帰後の `Match` に入ることを確かめる。

`tests/fuzz.rs` は、`seed % 4 == 0` の試行で両席が100ミリ秒ごとに `Tick` を送る（`SimPlayer::tick_interval`）。

### 10.4c 第4回レビューの回帰テスト

レビューの条件（曲の長さ、ノーツ数、秒数、EX）は各テストの doc コメントに書く。

| 番号 | ファイル | テスト名 |
| --- | --- | --- |
| 1 | `tests/host_gone.rs` | `f1_a_round_the_guest_saw_settled_is_kept_when_the_host_is_lost`、`f1_the_same_round_is_given_once_when_the_host_is_back_after_2s`、`f1_a_void_round_the_guest_saw_in_the_state_is_kept_too`、`f1_the_same_when_the_host_leaves` |
| 2 | `tests/restart.rs` | `f2_a_win_of_the_guest_that_left_is_not_given_to_the_new_member`、`f2_a_win_of_a_seat_that_stays_empty_makes_no_score`、`f2_the_same_when_the_seat_was_taken_over_while_the_host_was_cut` |
| 3 | `tests/outcomes.rs` | `f3_a_proposal_refused_as_peer_busy_keeps_the_finished_match`、`f3_the_room_still_goes_on_by_itself_after_the_refusal`、`f3_next_round_still_goes_on_after_the_refusal`、`f3_a_proposal_refused_for_the_rules_keeps_the_finished_match`、`f3_the_same_for_a_member_that_proposes`、`f3_an_accepted_proposal_in_finished_advances_once` |
| 4 | `tests/reconnect.rs` | `f4_old_outages_do_not_change_who_forfeits`、`f4_old_long_outages_alone_do_not_forfeit` |
| 4 | `bmz-arena-proto/tests/relay.rs`、`src/api.rs` | `an_outages_field_of_an_older_relay_is_ignored`、`the_shared_play_resume_is_15_seconds` |
| 1（追補） | `tests/host_gone.rs` | `f1_a_round_decided_while_both_are_back_on_select_is_kept_when_the_host_is_lost`、`f1_a_round_decided_by_the_deadline_while_both_are_back_is_kept_when_the_host_leaves`、`f1_a_void_round_the_room_moved_on_from_is_kept_when_the_host_is_lost`、`f1_a_new_member_is_not_given_a_round_it_did_not_see_when_the_host_leaves` |
| 5 | `tests/outcomes.rs` | `f5_the_host_is_shown_the_lamp_of_a_guest_that_ends_last`、`f5_the_same_when_the_guest_ends_first`、`f5_no_lamp_for_a_guest_that_quits_last`、`f5_the_guest_is_shown_the_lamp_of_a_host_whose_play_ended_during_its_cut`、`f5_a_member_that_was_down_when_the_host_ended_is_shown_its_lamp`、`f5_one_lamp_per_begin_when_nothing_was_lost`、`f5_no_lamp_for_a_host_whose_play_lapsed_during_its_cut` |
| 6 | `tests/values.rs`、`src/session/decide.rs` | `f6_a_result_with_ex_over_the_maximum_is_not_shown`、`f6_a_result_with_a_combo_over_the_notes_is_not_shown`、`f6_a_second_valid_result_is_not_shown_again`、`f6_a_result_after_the_play_was_quit_is_not_shown`、`result_fits_at_the_edges` |
| 7 | `tests/cancel_races.rs` | `f7_the_revision_of_an_answer_is_the_one_of_the_snapshot_after_it`、`f7_the_revision_of_an_answer_can_be_used_for_the_next_action`、`f7_the_same_for_set_rules_and_next_round`、`f7_a_refused_action_reports_the_current_revision` |

`Net::process` が全端末の `ActionResult.revision` を `Session::revision()` と照合するので、`f7_` 以外の全テストと fuzz でも常に確かめられる。

### 10.4d 第5回レビューの回帰テスト

レビューの条件（曲の長さ、ノーツ数、秒数、EX）は各テストの doc コメントに書く。①（`Cargo.lock`）はテストなし（`--locked` の CI で確かめる）。

| 番号 | ファイル | テスト名 |
| --- | --- | --- |
| M | `tests/restart.rs` | `gm_a_round_names_who_played_it_by_membership`、`gm_every_seat_is_given_the_same_participants`、`gm_the_participants_are_fixed_when_the_start_begins`、`gm_a_resume_keeps_the_own_membership` |
| M | `tests/host_gone.rs` | `gm_a_round_given_at_closing_names_the_same_participants` |
| M | `bmz-arena-proto/tests/relay.rs`、`messages.rs`、`src/session/tests.rs` | `a_welcome_carries_the_devices_own_membership`、`a_welcome_without_the_own_membership_reads_as_zero`、`participants_round_trip_in_the_attempt_the_record_and_last_settled`、`records_without_participants_read_as_empty`、`the_own_membership_of_a_relay_that_sends_none_is_zero` |
| 2 | `tests/cancel_races.rs` | `g2_an_unready_of_an_older_attempt_does_not_cancel_the_pending_ready`、`g2_an_unready_of_the_pending_attempt_is_queued_and_sent_once`、`g2_a_stale_revision_is_refused_as_stale_state_first`、`g2_an_unready_of_an_older_attempt_after_the_answer_is_wrong_attempt`、`g2_an_unready_behind_a_pending_proposal_is_refused` |
| 3 | `tests/host_gone.rs` | `g3_a_round_learned_released_from_the_state_is_given_when_the_room_closes`、`g3_the_same_when_the_room_stays_finished`、`g3_the_same_when_the_release_arrived`、`g3_the_same_when_the_settled_arrived`、`g3_a_device_that_took_the_seat_over_is_not_given_the_round` |
| 4 | `tests/outcomes.rs` | `g4_no_lamp_for_a_host_that_forfeited_in_an_earlier_cut`、`g4_the_same_at_exactly_15000_ms`、`g4_at_14999_ms_the_valid_lamp_is_shown_once`、`g4_no_lamp_when_the_state_arrived_before_the_second_cut`、`g4_a_third_return_does_not_send_it_either` |
| 5 | `tests/outcomes.rs` | `g5_a_device_that_could_not_start_ends_the_display_without_the_lamp`、`g5_the_lamp_is_shown_when_the_device_stays_connected`（現在の動作を固定する） |
| 6 | `bmz-arena-proto/tests/rules.rs`、`tests/rules.rs` | `g6_the_constant_rule_writes_the_same_json_as_before`、`g6_a_constant_rule_round_trips`、`g6_the_state_of_a_constant_off_room_is_read_back_by_every_device` |
| 7 | `tests/cancel_races.rs` | `g7_a_refused_duplicate_does_not_replace_the_first_answer`、`g7_the_same_request_twice_is_answered_twice_the_same`、`g7_a_duplicate_of_a_waiting_request_does_not_answer_it` |

### 10.4e 第6回レビューの回帰テスト

すべて `tests/review6.rs`。レビューの条件は各テストと補助関数の doc コメントに書く。

| 番号 | テスト名 |
| --- | --- |
| 1 | `h1_a_round_the_guest_was_cut_before_the_released_state_is_given_when_the_host_is_lost`、`h1_the_same_when_the_host_leaves`、`h1_the_state_with_the_release_arrived_is_given_once_on_both`、`h1_a_room_that_stays_finished_is_given_once_on_both`、`h1_a_settled_that_arrived_is_not_given_twice`、`h1_an_attempt_aborted_before_the_release_is_given_to_neither` |
| 2 | `h2_a_void_round_then_host_fixed_next_round_gives_the_host_the_pick`、`h2_a_void_round_then_host_fixed_auto_advance_gives_the_host_the_pick`、`h2_a_void_round_then_host_fixed_direct_proposal_gives_the_host_the_pick`、`h2_a_void_round_then_host_fixed_after_reaching_idle`、`h2_a_decided_round_then_host_fixed_gives_the_host_the_pick_by_every_path`、`h2_a_void_round_without_a_change_keeps_the_round_and_the_picker`、`h2_a_void_round_with_the_rounds_changed_keeps_the_picker`、`h2_a_void_round_then_another_pick_mode_keeps_the_round_and_the_picker`、`h2_host_fixed_and_back_to_alternate_keeps_the_host_as_picker`、`h2_a_void_round_of_the_host_under_host_fixed_stays_the_hosts` |
| 3 | `h3_a_device_that_took_the_seat_over_is_not_given_the_old_devices_round`、`h3_a_close_during_playing_gives_the_new_device_nothing`、`h3_a_device_that_joined_after_the_decision_is_given_nothing`、`h3_the_device_that_played_is_still_given_its_round` |
| 4 | `h4_a_second_different_result_is_not_shown_to_the_guest`、`h4_a_second_result_entered_during_a_host_cut_and_resent_is_not_shown`、`h4_the_same_result_twice_shows_one_lamp`、`h4_a_first_out_of_range_result_is_still_followed_by_the_correct_one` |
| 5 | `h5_the_participants_stay_during_aborting` |
| B1・B2（入室不明の中継） | `h1_without_entries_the_round_is_given_when_the_host_is_lost_or_leaves`、`h1_without_entries_a_settled_that_arrived_is_not_given_twice`、`h1_without_entries_an_attempt_aborted_before_the_release_is_given_to_neither`、`h3_without_entries_a_device_that_took_the_seat_over_is_given_nothing`、`h3_without_entries_the_device_that_played_is_still_given_its_round`（`NetOptions.unknown_membership`）。`src/session/tests.rs` の `a_participant_entry_of_0_for_my_seat_falls_back_to_the_seat_number` は `played` で判定する形に変えた |
| R1・N2 | `h2_host_fixed_and_back_gives_the_pick_back_to_the_retry`、`h2_host_fixed_twice_and_back_still_restores_the_first_picker`、`h2_a_decided_round_host_fixed_and_back_is_not_affected`、`h2_the_retry_picker_is_forgotten_after_the_next_proposal`、`h2_a_void_round_with_the_round_limit_reached_begins_a_new_match`、`h2_the_round_limit_lowered_in_idle_begins_a_new_match` |

### 10.4f 第7回レビューの回帰テスト

すべて `tests/review7.rs`。

| 番号 | テスト名の接頭辞と内容 |
| --- | --- |
| 1 | `i1_`: ゲストの入れ替わり（`Finished` 中、`Idle` 中、31秒の切断後、ホストの切断中、入室IDを送らない中継）では選曲権を渡さない。同じゲストの `Resume`・切断中の切り替えでは返す。ホストの切断中に入室したゲストが参加できる |
| 2 | `i2_`: `NextRound`・自動進行で始まる新しいマッチはホストが選曲する（`Idle` での変更と直接の提案は比較条件） |
| 3 | `i3_`: 101引き分けのあとの上限101・102、無制限への切り替えで履歴が100件になること、境界 |
| 4 | `i4_`: 2件目の結果、結果のあとの中断、中断のあとの終わりと結果は、送らず再送にも使わない（3席目の表示にもランプを出さない）。範囲外のあとの訂正は通る |
| 往復 | `i5_`: `Idle` での往復、`Decided` の結果画面から `Idle` をまたぐ往復で元の選曲者に返す。退室・新しいマッチ・受理した提案で忘れる |

### 10.4g 第8回レビューの回帰テスト

| 場所 | テスト名の接頭辞・テスト名と内容 |
| --- | --- |
| `tests/review8.rs` | `j1_`: ゲストが選んだラウンドのあとは、ゲストの入れ替わり（結果画面、`Idle`、演奏中の結果の前後、31秒の切断後、ホストの切断中、入室IDを送らない中継）、同じゲストの `Resume`、空席のいずれでもホストが選ぶ |
| `tests/review8.rs` | `j2_`: ホスト固定の往復で、`Host` を挟まないときと同じ選曲者になる |
| `tests/review8.rs` | `j3_`: `Void` と未消費の選曲権、提案し直した席が起点になること、新しいマッチの初回（変えない動作の確認） |
| `tests/review8.rs` | `j4_`: 3席の `Rotate`（空席、引き継ぎ、先頭への折り返し、切断中の席、ホスト固定の往復、ホストの切断中の自動進行） |
| `tests/review8.rs` | `j5_`: ホストが選んだラウンドのあとの、入れ替わりの時点と切断の時点（切断は、第9回レビューで1対1では飛ばさないことに決めた） |
| `src/session/release.rs` | `the_plan_of_a_turn`、`seats_in_the_rotation` |
| `src/session/tests.rs` | `the_room_and_a_device_plan_the_same_round`、`a_state_without_the_attempts_picker_goes_by_the_rooms_picker` |
| `bmz-arena-proto/tests/messages.rs` | `the_attempt_names_the_seat_that_picked_it` |
| `tests/restart.rs` | `q1_a_seat_taken_over_while_the_host_was_cut_is_a_leave_and_a_join` の期待値を変えた（ゲストが選んだ第2ラウンドのあとは、ホストが第3ラウンドを選ぶ） |

### 10.4h 第9回レビューの回帰テスト

| 場所 | テスト名の接頭辞・テスト名と内容 |
| --- | --- |
| `tests/review9.rs` | `k1_`: 1対1では切断中のゲストの番を飛ばさない（結果画面と SELECT での10msの切断、切断中のホストの提案、退室・保持の期限切れ・入れ替わりでホストに移ること、ホスト固定の往復、両者の切断、席の数による違い） |
| `tests/review9.rs` | `k2_`: テスト用の決定・取消（`Net::decide_action`、`Net::back_action`）。結果画面からの提案、応答待ちの提案の取消、提案していない側の準備OKの撤回 |
| `src/session/release.rs` | `seats_in_the_rotation`（席の数による違いを足した） |

テスト用の決定は、`Idle`・`Finished` では常に `Propose` を送り、選曲権の判定はセッションに任せる。取消は、`Idle`・`Finished` と自分が選曲者のときは `Cancel { attempt_id: None }`、それ以外（準備OKの撤回）は試行を名指しした `Ready(false)` を送る。`fuzz.rs` も同じ関数を使う。

### 10.5 第2段階での扱い

`regressions.rs` は残し、新しい API に合わせて直す。

- `r1`: ホストの再起動は閉室になるので、手順を2つに分ける。`r1_a_release_of_an_old_connection_does_not_start_the_guest`（`Net::inject_stale` で古い `conn` の `Release` を配る）と `r1_a_release_of_a_finished_attempt_does_not_start_the_guest`（`floor` 以下の `Release`）。ホストの再起動は第11.2節の `restart.rs` で確かめる。
- `r4`、`r5`: 落とすメッセージに `settled` を足した版も加える（`State` だけ、`Settled` だけ、両方）。
- `o1`、`o2`: `notice.code` が `options_mismatch`、`rules_violation` であることを足す。
- `o3`: 満点を超える申告は捨て、結果待ちの期限のあと、判定列がそろっていれば判定列の EX で確定することを足す（400対300でゲストの勝ち）。
- `o5`: `OpponentEnd { seat }` の席が一致することを足す。
- 両者の中断: `outcomes.rs` に `both_quit_at_the_same_time_is_void`、`both_quit_one_after_the_other_is_void`、`a_quit_and_a_lapsed_disconnection_is_void`、`a_quit_and_a_leave_is_void` を足す。どれも `Void`、ラウンド番号と選曲者が変わらない、勝敗と引き分けが増えない、準備OKが全席解除、次の提案の `attempt_id` が新しい、を確かめる。
- 分岐: `rules.rs` に `branch_hashes_must_match_even_when_the_layout_is_free`（片方の `branch_hash` を変える → 解除の前に中止、`branch_mismatch`）、`a_missing_branch_hash_aborts`、`matching_branch_hashes_start` を足す。proto に `tests/branch_hash.rs`（空の値、順序で値が変わること、`random` と `switches` の境界を動かすと値が変わること）。

## 11. 第2段階: テストの整理

### 11.1 テスト基盤

`tests/common` の `Net` と `SimPlayer` は残す。`Net` を中継の模型にする。

- `conn` を席ごとに発行し、`Msg` に付ける。`Welcome` で `Session` を作る。
- `disconnect(seat)`: その席との間で配送中のメッセージを捨て、ほかの席へ `Down`、本人へ `LinkDown`。
- `resume(seat)`: 新しい `conn` を発行し、ほかの席へ `Up`、本人へ `Welcome { resumed: true }`（各席の `conn` と `down_ms` つき）。
- 30秒の保持: `advance` の中で、切断から30秒たった席を `Left` にする。ホストなら全員へ `Closed { HostLost }`。保持を過ぎた `resume` は `Closed { ResumeRefused }`（ホストは `HostLost`）を返す。
- `leave(seat)`: ほかの席へ `Left`。ホストなら全員へ `Closed { HostLeft }`。
- `rejoin(seat)`: アプリの再起動。古い席を `Left` にし、新しい `membership_id` を発行して、新しい `Session` と `SimPlayer` を作って `Joined`（`membership_id` つき）を配る。ホストが切断中のときはホストへ配らない（`Welcome` の `membership_id` で伝わる）。
- `Welcome.membership_id`: `Net` は `Join`・`rejoin` で発行した入室を、本人の `Welcome`（`welcome_for`）に載せる。`Net::membership(seat)` で中継の模型が持つ値を読める。`fuzz.rs` の「全席で内容が一致」の比較に `participants` を入れた。
- `membership_id` と `lapsed_conn`: `resume` は、切断が `PLAY_RESUME_MS` 以上なら切れていた `conn` を `lapsed_conn` に入れ（新しい `conn` を発行する前に。`Join`・`rejoin` で空に戻す）、`Welcome` の各席に載せる。`process` は、全端末の `ActionResult.revision` が処理後の `Session::revision()` と等しいことを `assert_eq!` で確かめる。`SimPlayer` は `tick_interval`（`Some(d)` なら演奏中 `d` ごとに `Tick`）と `clear`（結果のクリアランプ。既定5）を持つ。
- `kill_host()`: ホストのアプリの終了。`Down` を配り、30秒で閉室。
- `overflow(seat)`: 配送を保証できなくなった席。その席宛ての配送中のメッセージを捨ててから `disconnect(seat)` と同じ通知をする。
- `inject_stale(to, from, conn, message)`: 古い `conn` の `Msg` を配る（中継の保証の外。照合の確認用）。
- `drop_next`・`drop_all`・`block`・`hold`・`delay` は残す。接続中の欠落は中継の保証の外なので、「保険の経路でも回復する」ことを確かめるテストだけで使い、その旨をテストの doc コメントに書く。

`SimPlayer` には `branch_hash`（既定は空の列の値）を足す。

### 11.2 既存テスト

件数は `#[test]` の数。

| ファイル | 件数 | 扱い |
| --- | --- | --- |
| `flow.rs` | 4 | 残す |
| `release.rs` | 3 | 残す |
| `busy_seats.rs` | 4 | 残す |
| `trial_stall.rs` | 8 | 残す（合格条件は変えない） |
| `rules.rs` | 10 | 残す。第10.5節の分岐のテストを足す |
| `values.rs` | 12 | 残す。入力の形だけ直す |
| `cancel_races.rs` | 13 | 残す。`locked`・`cancelling` の期待値を変えない |
| `limits.rs` | 4 | 直す。`resend` が無くなるので `holds_zero_resend_does_not_spin` は `heartbeat` の下限のテストにまとめる |
| `outcomes.rs` | 13 | 直す。`both_forfeit_is_a_draw_with_forfeits` を `both_quit_at_the_same_time_is_void` に置き換え、第10.5節の3件を足す |
| `lost_messages.rs` | 16 | 直す。期限で決まるものは残す。1秒の再送に頼る `lost_first_abort_is_resent_after_1s`、`lost_first_result_is_resent`、`lost_abort_and_state_...`、`lost_aborted_...` は、`Beat` と `Sync` の応答で回復する形に書き直す（回復までの時間は `heartbeat` 以内） |
| `stalls.rs` | 15 | 直す。`lost_outcome_state_...` は `Settled` で書き直す。`start_ready_before_play_start_...` と `prepare_before_its_state_...` は、順序が入れ替わったら保留せず無視し、期限で全員中止になって何も残らないことを確かめる形にする。`guest_closes_although_...` と `member_that_lost_its_own_link_...` は第9節の表に合わせて書き直す |
| `reconnect.rs` | 11 | 直す。`old_generation_messages_are_ignored_after_abort` は `conn` の照合に書き直す。`host_gone_for_30s_closes_the_room` は中継の `Closed` で確かめる。`s1_a_relay_overflow_cut_resyncs` を足す |
| `host_loss.rs` | 6 | 置き換える。第9節の表のホストの行（15秒未満、15〜30秒、30秒、ほかに誰もいない場合）を1件ずつ。自分の回線の60秒の2件は削る |
| `host_gone.rs` | 10 | 直す。`Beat` の `epoch`・60秒に頼るものを削り、重複したメッセージが無害であること、`owes` の解除、取消の待ち行列は残す |
| `epoch.rs` | 11 | 削る。`restart.rs` に置き換える |
| `restart.rs` | 5 | 置き換える。`host_restart_closes_the_room_and_voids_the_round`、`host_restart_in_select_closes_the_room`、`member_restart_during_a_play_is_a_forfeit`、`member_restart_during_loading_aborts_everyone`、`member_restart_in_select_then_a_round`、`requests_of_the_old_application_are_forgotten`、`a_quiet_room_only_beats` |
| `late_messages.rs` | 10 | 置き換える。古い `conn` の `Hello`・`State`・`Beat`・`Release`・`Result`・`SettledAck` を配っても何も変わらないこと（`inject_stale`） |
| `wire.rs` | 6 | 直す。新しい形の基準 JSON、未知の `type`・未知の `body`・未知のフィールドの読み捨て、切れた入力で落ちないこと |
| `regressions.rs` | 第10節 | 残す（第10.5節） |
| `settled.rs` | 新規 | 第10.3節の3件と、`settled_is_emitted_once_per_attempt`、`a_left_seat_is_not_waited_for` |
| proto `tests/messages.rs` | 7 | 書き直す（`Attempt` の形、`Settled`、`Beat`） |
| proto `tests/relay.rs` | 新規 | `ToRelay`・`FromRelay` の往復、未知の `type`、未知の `CloseReason` |
| proto `tests/layout_hash.rs`、`rules.rs`、`track.rs` | 36 | 残す。`rules.rs` に `uses_srandom` と方式IDの必須を足す |

単体テスト（`src` の中）を足す。

- `decide`: 第4.2節の各行を1件ずつ。事実を足す順を全通り入れ替えても結果が同じこと（2席、席ごとの `end` を固定した後の `Facts` を入力にする）。
- `view`: `Match` の各値から `Phase`・`StartStage`・`SeatStart`・`SeatLink` が決まること。
- 遷移: `Match` の各値と各入力の組で、期限を持つ値を抜けたあと、古い期限が `next_deadline()` に出ないこと。`poll` を同じ時刻で繰り返すと2回目は何も出さないこと。
- `admit`: 第5.2節の表の各行。

### 11.3 fuzz

`fuzz.rs` の骨組み（60秒の混乱、回復、もう1ラウンド）は残す。条件を次のように置き換える。

| 条件 | 内容 | 固定シード | 長時間（`--ignored`） |
| --- | --- | --- | --- |
| 保証どおり | 接続中は欠落・重複・入れ替えなし。遅延と切断（15秒未満、15〜30秒、30秒超を含む）だけ | 300 | `FUZZ_SEEDS`（既定1万） |
| 保証どおり＋`Sync` | 上に、端末が自分から `Sync` を呼ぶ | 100 | 同上 |
| 配送の打ち切り | 上に、`overflow` をランダムに入れる | 300 | 同上 |
| メンバーの再起動 | 上に、`rejoin` をランダムに入れる | 300 | 同上 |
| ホストの終了 | 上に、`kill_host` を1回入れる | 100 | 同上 |
| 保証の外（欠落・重複） | 接続中のメッセージをランダムに落とし、重複させる | 200 | 同上 |
| 保証の外（入れ替え） | 送り手ごとの順序を保たない | 200 | 同上 |

全条件で確かめること（問題0件）:

1. 回復のあと、どの端末にも待ちが残らない（予約、読み込み、待機、応答待ち、`pending_deadline()`）。
2. 閉室していなければ、メンバーの `room` がホストの `room` と同じ。
3. **閉室・退室していない全席で、試行ごとの `RoundFinished` がちょうど1回で、内容（`outcome` と `results`）が一致する。** どれかの席が出した試行は全席について数える。試行は `attempt_id` だけで見分ける（`epoch` との組をやめる）。再起動で作り直した `Session` は、作り直した後の試行だけを数える。
4. 1つの端末が同じ試行の `RoundFinished` を2回出さない（閉室・退室した席も含む）。
5. 閉室していなければ、回復のあとにもう1ラウンドが最後まで進む。
6. 閉室は、中継の模型が `Closed` を配ったときだけ起きる。「ホストの終了」では全端末が閉じ、閉室した端末の `RoundFinished` は 4 だけを確かめる。

「保証どおり」の4条件では、さらに `Output::Disconnect` が0件であること。

過去に失敗したシード（206073、202488）は条件が変わるので外す。作り直しの途中で見つけた失敗シードは、`seeds_that_failed_before_pass_under_every_condition` に足す。

## 12. 受け入れ条件

リポジトリの root で、すべて通ること。

```sh
cargo fmt --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test -p bmz-arena-proto -p bmz-arena --locked
cargo test --workspace --locked
cargo test -p bmz-arena --locked --test fuzz -- --ignored
```

- 第10節のテストがすべて通る（第10.5節の変更を含む）。
- fuzz の固定シードが、第11.3節の全条件で問題0件。長時間版は、既定の1万シードを各条件で1回流し、結果（条件ごとの件数と所要時間）を PR の説明に書く。
- `crates/bmz-arena/src` に、回数の上限つきの「変化がなくなるまで回す」ループが無い。`epoch` の語が `bmz-arena`・`bmz-arena-proto` に残っていない（`rg -n epoch crates/bmz-arena crates/bmz-arena-proto` が0件）。
- `bmz-arena-proto`・`bmz-arena` の依存 crate が増えていない。
- `#![forbid(unsafe_code)]` と「入出力を持たない」（ソケット、ファイル、時計、乱数に触れない）を保つ。
- `docs/arena.md` と作業記録を更新している（下記）。

### 12.1 文書の更新

`docs/arena.md`:

- 「crate の役割」に `ToRelay`・`FromRelay` を足す。
- 「進行の決め方」を、`Match`・`LocalPlay`・席の表の3つと、`RoomState` がホストの状態から生成される表示用の値であることに書き換える。
- 「勝敗」を第4.2節・第4.4節の内容にする（全員の終了がそろうまで確定しない、全員が棄権相当なら無効でラウンドを消費しない、満点を超える結果は受け取らない）。
- 「開始手順」に、`Loading` の検査（予定値との一致、S-RANDOM の方式ID、分岐のハッシュ）を足す。
- 「期限の現在値」から、ホストの再接続の `Sync` の説明と、自分の回線の60秒を削る。`Beat` の役割を第5.3節に合わせる。
- 「組み込み側との約束」を、第6.1節の表、第8.2節の入出力、第9節の表に置き換える。ホストの再起動、メンバーの再起動、`IdSource` と `generation`、遅れて届く古いメッセージ、自分の回線の断、メンバーの閉室の各項目は削るか、短く書き直す。
- 結果の確定通知（`RoundFinished` が次の選曲の後に出ることがある）と、`branch_hash` の計算方法を足す。

`notes/2026/2026-12-20-arena-extraction.md`: 末尾に日付つきで追記する。Q5（両者の中断は無効）、Q11（通信型をこの PR に入れた）、Q12（分岐の照合）の変更、削った仕組み（`epoch`、`Beat` の推測、ホスト再起動の引き継ぎ、自分の回線の60秒）、fuzz の条件と実行結果。過去の節は書き換えない。

`AGENTS.md` の `bmz-arena-proto` の行に、中継との通信型を足す。
