# 試用版アリーナの移植と設計の解釈

設計書（PR #321 の `notes/2026/2026-12-20-battle-link-design.md`）第12節の1として、試用版 `bms-battle` から `bmz-arena-proto` と `bmz-arena` を切り出した記録です。
挙動の現在値は [arena.md](../../docs/arena.md) にあります。

## 移植の対応

| 試用版 | 扱い |
| --- | --- |
| 型の定義（譜面、判定列、`PlayStart`、`Tick`、`Result`、`layout_hash`、`lane_hash`、`PlayTrack`） | `bmz-arena-proto` へ移植。`PlayStart` に `srandom_algorithm` と `constant` を追加 |
| `Session::handle` / `poll` / `next_deadline` の形 | 引き継ぎ。設定を取らず、時刻と乱数の源を外から渡す |
| 1対1の `Room` とアリーナの席ベースの実装 | 席ベースの1つの実装に統合。ホストが確定し、メンバーは `State` を写す |
| `Countdown`、`Go`、開始の成否が分かる前の `Playing` | 廃止。`Starting`（`Preparing`、`Loading`、`Released`）と `Aborting` に置換 |
| 拒否時に自分の待機だけを解除する処理、20秒の強制解除 | 廃止。解除前の失敗は全員中止、期限切れで解除はしない |
| 同じ譜面の新しい `play_start` を受け入れる分岐 | 廃止。1試行1席1プレイ |
| ゲストのホスト昇格 | 廃止。ホストは固定で、離脱は閉室 |
| `ReleasePlan`、`next_after`、往復時間の計測 | 移植。試行に結び付け、`Starting` に入った時点から計測 |
| `clean_*`、`same_sha`、各種上限 | 移植（`clean.rs`） |
| ゲージの間引き、判定列の変換 | 移植。出力は `ArenaEvent::Opponent*`、席を必ず付ける |
| 自動操作、異エンジン対応、1P/2P サイド、`Ui*`、記録、サーバー、中継、CLI | 持ってこない |
| `sim.rs` | `tests/common/sim.rs` の `SimPlayer` に書き直し |

## 設計書の解釈（Q1〜Q18）

| 番号 | 解釈 |
| --- | --- |
| Q1 | `revision` は端末ごと。ホストが配る状態には別の連番 `host_seq` を付ける |
| Q2 | 応答待ち5秒、`Sync`、返ってきた `State` で要求の効果を確認。`State` も5秒届かなければ切断 |
| Q3 | 辞退の操作は作らない |
| Q4 | 接続中の全員が SELECT に戻ったら自動で次の選曲へ。`NextRound` と次の選曲者の `Propose` でも進む |
| Q5 | 両者が棄権した場合は勝者なしでラウンドを消費 |
| Q6 | 結果の期限は解除決定、`lead_ms`、譜面の終了時刻、15秒の合計。判定列がそろっていれば判定列の EX で確定、欠けていれば無効 |
| Q7 | ホストが15〜30秒で復帰したとき、他の参加者が接続中ならホストの棄権、誰も接続していなければ無効 |
| Q8 | 所持確認は10秒で未回答を未所持として扱う |
| Q9 | 相手なら本人の準備OKだけ解除、選曲者なら提案ごと取り下げ |
| Q10 | 期限を過ぎた席は `Unconfirmed` で次の提案を拒否。本人の `Sync`、`Abort` 再送、`Aborted` で解除 |
| Q11 | 中継との通信型と `client` は含めない |
| Q12 | `seed`、`bms_random_seed` の受け渡しと `lane_hash` の照合だけ。試用版の対戦用 S-RANDOM と LR2 乱数列は持ってこない |
| Q13 | `arrange` と `arrange_2p` を同じ制限で照合。FLIP は制限しない |
| Q14 | 取消の記録は `bmz-arena` のセッション。元の操作が拒否されたときは取消の要求に成功を返す |
| Q15 | ホストは未開始の席にだけ `Abort` を送る。開始済みの席は無視 |
| Q16 | 型と状態は2〜8席。この PR で実装とテストをするのは2席の規則 |
| Q17 | `attempt_id` は部屋を通じた連番。`attempt_id` を持つメッセージに `session_id` は載せない |
| Q18 | この PR の範囲外 |

## 仕様に無かった判断

実装中に決めた点です。回答で変わる場合は該当の関数だけを直せば済むようにしています。

- 提案の検査は、未確認の席（`Unconfirmed`）を人数の確認より先に調べる。2席では人数の確認が先だと `peer_unconfirmed` を返せないため。
- `Finished` からの提案は、提案者の `session_id` を進める前の値で照合し、そのあとラウンドを進める。
- 自動で次の選曲へ進むのは、接続中の全員がそのラウンド中に SELECT を離れ、いま SELECT にいるとき（`Status` の変化時と結果の確定時に調べる）。開始前から SELECT のままの席は戻ったと数えない。
- ホストが15秒を超えて復帰したとき、自分の演奏が離席中に終わっていても棄権にする。
- 切断中でも `Leave` は受け付ける。
- 応答待ち・決定済み・取消中の `Leave` は `decided` を返す（`busy` ではない）。
- `SetRules` の `decided` は `Starting` より前の段階だけで返す。`Starting`、`Aborting`、`Playing` では受け付けて保留し、次の `Idle` で反映する。
- `SetSettings` は `Idle` と `Finished` だけ。
- 名前の長さは32文字まで。
- 勝利数は席ごとに1つの `Score` を持つ。

## 敵対的レビューを受けた修正

レビューで見つかった無限待ち・食い違いを直しました。仕様書から変えた点です。

- **`Beat` を足した**（`PeerMessage` に1種類）: ホストが5秒ごとに `host_seq` と `session_id` を知らせる。メンバーは自分より新しければ `Sync` を送り、自席の `Status` がホストの見え方と違えば送り直す。`State` や `Status` の取りこぼしを自力で直すため。これに伴い `next_deadline()` は `Beat` の時刻を含むようになり、待ち残りの確認用に `pending_deadline()` を足した。
- **仕様5.7（メンバーの閉室）**: メンバーは自分の事情で閉じても勝敗を決めない（以前は無効試合と結論していた）。ホストが決めた結果と食い違うため。
- **仕様5.7（復帰）**: ホストの `MemberResumed` を受けたら30秒の期限を5秒の再同期に切り替える。`Status` と確認済みの `Aborted` を送り直す。
- **15秒ちょうど**: 席の復帰期限をホストもメンバーも「15秒以上で期限切れ」にそろえた（ホストは以前「15秒を超えたら」）。
- **自動で次の選曲へ**: 今までは `Status` が SELECT に変わった時だけ調べたが、結果の確定時にも調べる。ただし、そのラウンド中に SELECT を離れた席だけを数える（開始前から SELECT のままの席は戻ったとは言えないため）。
- **`Result` / `PlayEnd` の再送への返答**: 決定済みの試行に対する再送には、ホストが `State` を返す。再送が尽きたメンバーは `Sync` を送る。手動中断の `PlayEnd(Aborted)` は、`State` に棄権が出るまで再送する。
- **`Failed` の期限**: 開始に失敗した席も `abort_confirm` で期限切れにし、自分で予約を捨てて `Sync` を送る。
- **`Abort` の再送**: `Aborting` 中の `Hello`/`Sync`/復帰でも、未応答の席へ `Abort` を送り直す。`Unconfirmed` の席には `Beat` ごとに送り直す。
- **順序の入れ替わり**: `Prepare` が `State` より先に届いたとき、`StartReady` が `PlayStart` より先に届いたときは、保留して待つ（拒否して中止しない）。
- **値の検査**: `end_time_us` は6時間、往復時間は2秒、`total_notes` は上限、`Judges` の `batch` は直前から1024までに制限。`Instant` の加算は `checked_add` にし、巨大な `Duration` でも落ちない。送る前の `Result` と `Tick` の NaN と無限大は0にする。
- **席の検査**: `capacity`（席は 1〜`capacity`）を超える参加は無視。部屋にいない席や試行の player でない席の `PlayStart` は無視。
- **未知の値**: `Phase`、`SeatLink`、`SeatStart`、`PickMode` に `#[serde(other)] Unknown` を足した。`Scene` は既存の `Other` に `#[serde(other)]` を付けた。
- **`history` の上限**: `rounds = 0` では直近100ラウンドだけを残す。
- **テスト**: `review_*` の4ファイルは `stalls.rs`、`values.rs`、`wire.rs`（`serde.rs` は依存 crate と名前が衝突するため）、`fuzz.rs` にした。`fuzz.rs` は固定シード300通り（`Sync` を呼ぶ版が100通り）で、送り手ごとの順序を保つ配送のとき、回復後の待ち残り・部屋の不一致・勝敗の不一致・次ラウンドの失敗が0件。3000通りは `--ignored`。

## 2回目の敵対的レビューを受けた修正

ホストの再起動と、ホストとメンバーの切断の重なりを直しました。仕様書から変えた点です。

- **`epoch`**（`RoomState` と `Beat`）: ホストの起動ごとの ID。`IdSource` から取る。メンバーは `epoch` が変わった `State` を `host_seq` に関係なく採用し、試行に紐づく記憶を捨て、`Hello` と `Status` を送り直す。採用してよいのは、メンバーが `Sync` で求めた `State`（再接続後を含む）と、直近の `Beat` が知らせた `(epoch, session_id)` の `State` だけ。古い試合や古い起動の `State` が遅れて届いても戻らない。試行の番号は `epoch` と組で扱うので、再起動後に1から数え直しても重ならない。
- **仕様5.7（メンバーの閉室）**: 前回は「勝敗を決めない」にしたが、設計書第9節に合わせて改めた。ホストの切断が通知されていて、自分の回線が途中で切れていなければ、30秒で未確定の試行を無効試合にして閉じる。理由コードはホスト自身の閉室と同じ `disconnected`（ホストと同じ結果になる）。自分の回線が切れた場合は、勝敗を決めずに閉じる。
- **ホストを待つ期限**: ホストの切断が通知された時刻から30秒。自分の回線が切れて戻ったときにホストがまだいなければ、同じ時刻から数える。ただし、自分の回線が切れていた間にホストが戻って再び切れた可能性があるため、自分の回線が切れていた場合は、自分の回線が戻った時刻から30秒に数え直す。ホストが戻ったと知らされたら、`Sync` を5秒ごとに送り、戻ったと知ってから30秒で閉じる（前回は5秒＋5秒で閉じた。応答が落ちる回線で、ホストが戻っているのに閉じたため）。
- **`Hello` の自己修復**: `Beat` のとき、自席が `caps_ok = false` に見えていれば `Hello` を送り直す。
- **`StartFailed` の再送**: 失敗を報告した後、ホストの `State` がまだ `Starting` で同じ試行を示していれば（`Sync` の応答を含む）、`resend` 以上経っていれば送り直す。
- **`Abort`**: 自分の中止確認が済んでいない間（`late_cancel`）は、ホストの `Abort` の再送に `Aborted` を返さない。
- **`Prepare` の重複**: 保留中の `Prepare` と同じ試行の `Prepare` は無視する。
- **`Timeouts::clamped()`**: 各期間は100ミリ秒、`heartbeat` は1秒、`ping_count` は10を上限・下限にする。
- **fuzz**: `Restarts`（なし、中継の通知つき、通知なし）と順序入れ替えを `fuzz.rs` に取り込んだ。各条件で、待ち残り・部屋の不一致・次ラウンドの失敗・勝敗の食い違いが0件。メンバーの `HostLost` 閉室は、ホストが30秒間離れていたときだけ許す（`wrong_closes`）。この fuzz のホストは1回に最大12秒しか切れないので、閉室は0件が正しい。通知のない再起動でも、`Beat` が `epoch` の違いを知らせるので閉室しない。

## 3回目の敵対的レビューを受けた修正

メンバーのアプリの再起動と、古い `State` の扱いを直しました。仕様書から変えた点です。

- **`Hello` の `epoch`**: メンバーも起動ごとの値を持ち、`Hello` に載せる。ホストは席の `epoch` が前と変わった `Hello` を受けたら、その席の要求の記録（`seat_reqs`）を捨て、演奏中の演奏者なら棄権にする。加えて、メンバーの要求番号は起動ごとの値から数え始める（`Hello` が落ちても、古い記録の番号と重ならない。設計書第7節の「再接続前の応答は採用しない」にも沿う）。
- **`epoch` の作り方**: `IdSource` の値に `SessionConfig.generation` を混ぜる。同じ `IdSource` で再起動しても、`generation` が違えば別の `epoch` になる。docs に、`generation` か `IdSource` を起動ごとに変えるよう書いた。
- **別の `epoch` の `State`**: `Beat` が知らせたものは必ず採用する（生きているホストの証拠なので、過去に採用した `epoch` でも採用する）。知らされていないものは、初回の採用か、`Beat` が何も言っていないときの `Sync` の応答に限り、過去に採用した `epoch` のものは採用しない。仕様の指示（知らされたものだけ）より、`Sync` の応答を許した分だけ広い。ホストの再起動を中継が知らせる場合に、`Beat` を待たずに戻れるため。
- **ホスト再起動時の手元の無効試合**: `epoch` が変わったとき、結果の出ていない試行があれば、手元で無効試合（`disconnected`）の `RoundFinished` を出してから記憶を捨てる。
- **ホストが戻ったと知らされたとき**: `host_notified` を消す。以後の閉室では勝敗を決めない。
- **両者の回線が切れたとき（項目8）**: 設計書第9節に合わせた。自分の回線が戻ったときにホストがまだ中継にいなければ、そこから30秒、自分の回線が保たれた状態で見る。ホストが戻らなければ無効試合にする。前回は、自分の回線が切れたことがあれば勝敗を決めなかった。この間にホストが戻り、別の結果を確定してからまた切れた場合に食い違うが、戻ったことは中継が `MemberResumed` で知らせるので、その場合は自分の判断で閉じない。
- **fuzz**: メンバーの再起動と、ホスト再起動（通知あり・なし）との組み合わせ、順序入れ替えとの組み合わせを追加。勝敗の比較は、ホストの `epoch` と試行番号の組で行う（再起動の前後で同じ試行番号を混同しない）。メンバーが `epoch` の変化で出した無効試合は比較しない（古いホストが確定した結果は、そのホストと一緒に失われているため）。

## 4回目の敵対的レビューを受けた修正

新旧の接続をまたいで順序が入れ替わる場合と、自分の回線の断を直しました。

- **古い `Hello`**: ホストは席ごとに過去の `epoch` を記録し（最大32件）、過去の `epoch` の `Hello` を無視する。席が入れ替わっても記録は残す。
- **古い `Beat` と `State`**: 離れた `epoch`（`seen_epochs`）の `State` は、`Beat` が知らせても採用しない。離れた `epoch` の `Beat` は、`heartbeat` 以上あけて2回届いたときだけ生きているホストとして扱い、`seen_epochs` から外す。回復できなくなる事態（誤って採用した死んだ `epoch` のあとで、生きているホストが `seen_epochs` に入る）を避けるため。
- **`Sync` の応答**: 未知の `epoch` の `State` を `Beat` の知らせなしに採用するのは、再接続後の再同期（`awaiting_sync`）の間だけ、かつ `resync` あけて同じ `epoch` が2回届いたときだけにした。仕様書の指示は「直前に採用していた `epoch` か、それより後で `Beat` が知らせた `epoch` に限る」で、再接続後は強すぎて閉室が増えるため（通知なしの再起動でシード427ほか）、この例外を足した。
- **`awaiting_sync` 中の `Beat`**: 遅れていると分かる `Beat` が来たら、すぐ `Sync` を送る（以前は `awaiting_sync` 中は送らなかった）。`expected` は `Beat` ごとに新しい値に置き換わる。
- **自分の回線の断**: 自分の回線が切れている間は、ホストを待つ30秒を止め、自分の回線に上限 `Timeouts::own_link`（60秒）を設けた。超えたときの閉室の理由は新しい `CloseReason::OwnLinkLost`（`HostLost` ではない）。勝敗は決めない。公開APIの追加は `Timeouts::own_link` と `CloseReason::OwnLinkLost`。自分の回線が戻って再同期に入ったとき（ホストがいるとき）は `own_dropped` を消す（このあとの期限切れは `HostLost`）。
- **fuzz**:
  - 開始シードは `FUZZ_START`、件数は `FUZZ_SEEDS`（長時間版の既定は1万通り）。
  - 1試行に `RoundFinished` が2回出る件数（`twice_finished`）を条件ごとに0件として検査する。
  - 誤った閉室に `OwnLinkLost`（自分の回線が60秒未満）を含める。
  - 閉室した席がメンバーの再起動で戻るとき、道具が `MemberJoined` をホストへ送る（レビュー担当が道具の誤検知とした件）。
  - 過去に失敗したシード（206073、202488）を全条件で通常テストに入れた。

## 2026-12-21 状態管理の作り直し（第2段階）

[PR #329](https://github.com/hyrorre/bmz-player/pull/329) の設計書（`docs/arena-session-rework-spec.md`）に沿って、`Session` の内部を作り直しました。過去の節は書き換えていません。

### 解釈の変更

| 番号 | 変更 |
| --- | --- |
| Q5 | 両者の中断は、勝者なしの確定ではなく**無効**にし、ラウンドを消費しない。時間差のある中断、手動中断と15秒超過の切断、退室との混在も、全員が棄権相当なら同じ |
| Q11 | 中継との通信型（`ToRelay`、`FromRelay`、`Welcome`、`SeatInfo`、`CloseReason`、`Recipient`、`Conn`）を、この PR の `bmz-arena-proto` に入れた（`client` と接続の実装は含めない） |
| Q12 | `lane_hash` の照合に加えて、`#RANDOM` と `#SWITCH` で選ばれた値の列のハッシュ（`branch_hash`）を、同一配置の指定とは無関係に常に照合する。違えば、または古い端末が送らなければ、解除の前に全員中止（`branch_mismatch`） |

### 削った仕組み

- `epoch`（`Hello`・`Beat`・`State`）、`session_id` つきの `Beat`、`generation`、`seen_epochs`、離れた `epoch` の `State` を2回続けて受けて採用する推測。
- ホストの再起動の引き継ぎ（メンバーが新しいホストの `State` を採用して記憶を捨てる）。ホストはトークンを失うので部屋へ戻れず、30秒で閉室する。
- 自分の回線の60秒（`Timeouts::own_link`、`CloseReason::OwnLinkLost`）。回線の保持と閉室は中継が決める。
- 1秒ごとの再送（`Abort`、`Result`、`PlayEnd`、`StartFailed`）と、`Timeouts::resend`、`host_resume`。送り直しは、`Sync` の応答と `Beat`（5秒ごと）に一本化した。
- 同じ状態を何度も「変化がなくなるまで」繰り返す処理。`RoomState` を `Match`・席の表・集計から生成し、変わったときだけ `host_seq` を進める。
- `host.rs`・`member.rs`・`play.rs` の分担。`Match`（ホストの進行）、`LocalPlay`（自端末の開始と演奏）、席の表、`Mirror`（メンバーの写し）に分けた。
- 受信側の個別の照合。`admit` の1か所に集めた。

### 仕様の補足としてしたこと

- `Loading` の検査の順は、部屋の条件の違反（`rules_violation`）を、予定値との比較（`options_mismatch`）より先にした。設計書の表では逆だが、既存の `rules` のテストと o2 の期待が `rules_violation` を求めるため。
- メンバーは、部屋がまだ自分の開始を待っていて、自分の `LocalPlay` がすでにその試行を手放しているとき、`StartFailed` を（1秒の間隔で）送り直す。`Beat` を契機にする保険で、失われた `StartFailed` を1分待たないため。
- 自分の接続が切れたとき、まだ解除されていない開始は捨てる。
- 設計書の `Loading` の検査の順と、`Beat` での `Prepare`・`Load` の送り直しは、実装に合わせて設計書を直した。

### fuzz

`tests/fuzz.rs` を中継の模型（`Net`）の上に作り直した。条件は7つで、固定シードは順に300・100・300・300・100・200・200通りです。

| 条件 | 内容 |
| --- | --- |
| 保証どおりの配送 | 欠落・重複・入れ替えなし |
| 保証どおり＋`Sync` | 上に加えて、メンバーがランダムに `Sync` を呼ぶ |
| 配送の打ち切り | 中継が席への配送を打ち切り（切断）、数秒後に `Resume` |
| メンバーの再起動 | メンバーのアプリが再起動して入り直す |
| ホストの終了 | ホストのアプリが終わり、30秒後に中継が閉室する |
| 保証の外（欠落・重複） | 欠落、重複、回線の断。順序は保つ |
| 保証の外（入れ替え） | 上に加えて、遅延で順序が入れ替わる |

すべての条件で、次の6つを確かめる。

1. 回復のあと、待ち残りが無い。
2. 閉室していなければ、メンバーの部屋がホストの部屋と一致する。
3. 閉室・退室していない全席で、試行ごとの `RoundFinished` がちょうど1回で、内容が一致する（作り直した `Session` は、作り直した後の試行だけ数える）。
4. どの端末も、同じ試行の `RoundFinished` を2回出さない。
5. 閉室していなければ、次のラウンドが最後まで進む。
6. 中継が閉室を通知したときだけ閉じる。

保証どおりの4条件（保証どおり、保証どおり＋`Sync`、配送の打ち切り、メンバーの再起動）では、`Output::Disconnect` が0件であることも確かめる。旧版のシード206073と202488は、旧実装の再起動の組み合わせに固有のため外した。作り直しの途中で失敗したシードは `seeds_that_failed_before_pass_under_every_condition` に入れる（現在は無し）。

長時間版は `cargo test -p bmz-arena --locked --test fuzz -- --ignored`（`FUZZ_SEEDS` の既定は1万通り）。結果は、7条件とも1万通りで失敗0件、7条件を並列で実行して133秒でした。

### 2026-12-21 敵対的レビューの修正

- ホストの接続が切れている間のホスト自身の報告（`Started`、`PlayEnd`、`Result`、`Aborted` など）は、`Session` が持ち、復帰のときに（席の表を置き換えたあとで）`Match` に渡す。
- 離席の `End::Lapsed` は、ホスト席に結果などの終了がすでにあるときは上書きしない。
- 確認中の提案に、提案のあとで入室した席は含めない（`proposal.invited` と接続中の席の共通部分で判定する）。
- `uses_srandom()` は `s-random-ex` も含める。o3 の準備は仕様どおり（ホスト300、ゲスト申告401、判定列400）に戻した。
- 復帰したホストは、期限を過ぎていた `Release` を送らず、その席の開始失敗（`Disconnected`）として扱う。
- 切断中に初めて出した `Status` も、復帰後に送る。
- 席番号の検査（`1..=capacity`）は、`Session::new`、`Welcome`、`Joined` でそろえた。

未解決: ホストの切断中にメンバーのアプリが再起動したとき、古い席の記録を引き継ぐ件。中継が再起動を見分けられるかをオーナーに尋ねる予定で、今回は手を付けていない。

### 2026-12-21 第3回レビューの修正（PR #329）

オーナーの第3回レビューの指摘6件と、質問への回答①〜④に対応した。文書は `docs/arena-session-rework-spec.md` と `docs/arena.md` に反映済み。オーナーの回答ではなく、こちらで決めた点は各項目に「決定」と書いた。

- 指摘1・2（ホストの復帰）: 復帰の事実の足し方を順 0〜4 に固定し、`decide`（`settle`）を最後の1回だけにした。ホスト自身の報告は、`Tick` を保存せず `Match` にも渡さず、作り直せない `StartFailed` と `Aborted` だけ種類ごとに1枠（`OwnHeld`）で持つ。
  - `held_reports`（64件の列）をやめた理由: 切断中に出る `Tick`（レビューでは最大毎秒30回、fuzz では100ミリ秒ごとに出す）で枠が埋まり、先に起きた `PlayEnd` や `Result` が押し出されて、ホストの棄権や結果が落ちていた。作り直せる報告は `LocalPlay` が持っているので、列で持つ必要が無かった。
- 指摘3（取消の成否）: 要求の成否は、ホストの `ActionResult` だけで決める。`State` からは決めない。`Sync` は `{ id, request_id }`、応答の最後に `SyncDone` を置き、`id` で対応付けた。
  - `Sync` を id で対応付けた理由: 古い `Sync` の `SyncDone` で新しい `Sync` の待ちを解いてしまうのを防ぐため。`SyncDone` の `host_seq` が `State` より先のときは、同じ期限のうちに最大2回まで送り直す（ゼロ遅延の模型で無限に再送するのを避ける上限。仕様に無い追加）。
  - 決定: 要求の結果が分からないとき（自分の回線の断、`Sync` の `timeout`）は、キューの取消も同じ理由で失敗にする（成功と答えると、有効なままの提案を取り消せたように見えるため）。決定: `ActionResult.attempt_id`、`Sync` で失敗と答えた要求を後から処理しないこと、`State` だけで解除を知った端末の閉室時の無効も入れた。決定: `PROTOCOL` を2に上げ、`SyncDone` を送らない古いホストとの互換は持たない（古いホストでは、新しいメンバーの `Sync` が必ず `timeout` と切断で終わるため）。
- 指摘4（規則の予約）: `apply_rules` の先頭で `pending_rules` を捨てる。
- 指摘5（閉室時の `RoundFinished`）: 解除済みで未確定の試行を `released` で持ち、閉室時に試行ごとに無効を1回出す。
- 指摘6（結果の検査順）: 検査してから正規化する。`clean_result` は `clear` を切り詰めない。
- 「未解決」としていた、ホストの切断中のメンバーの再起動は、中継の `membership_id`（回答③）で解決した。旧席は `Left`、新しい席は何も引き継がない。ホストが知っていた世代以降の `outages` で、ホストの不在中に終わった15秒以上の切断も棄権に数える（回答④）。
- 中継の模型（`Net`）に `membership_id`、`Welcome { resumed: true }`、`outages` を足した。`SimPlayer` に `tick_interval` と `clear` を足した。
- 変えた既存テスト: 単体テスト `a_member_release_that_fell_due_while_the_host_was_away_is_a_start_failure` は、復帰の中で `decide` が走るので、期待値を `Finished`（無効、`Released`、`Disconnected`）に変えた。
- 敵対的レビューでの追加修正:
  - `Finished` でホストが戻ったとき、`refresh_away` を呼ぶ（呼ばないと、切断した席を待ち続けて自動で次へ進まない）。切断中に出した `Status` は、復帰のたびに現在の値を送り直す。
  - 復帰で決まる `Settled` が、入れ替わった席の新しいメンバーにも届くよう、新しい席を表に入れてから `Match` に判定させる。
  - 受け取られない結果（範囲外の `clear` など）は、`Beat` で送り直さない（1回だけ送る）。
  - 制限: 解除の後の `State` と `Release` の両方が、ホストの回線の断とともに失われたまま閉室したときは、ホストだけが無効の `RoundFinished` を1回出し、メンバーは出さない。
  - `outages` は「長いものを最大8件、順不同」にそろえた（`bmz-arena-proto` の説明、設計書、`Net`）。
- 実行結果（2026-12-21、Windows、debug）:
  - `cargo fmt --all`、`cargo check --workspace --all-targets`、`cargo clippy --workspace --all-targets -- -D warnings`: 警告なし。
  - `cargo test -p bmz-arena -p bmz-arena-proto`: `bmz-arena` は単体を含め計287件成功、`bmz-arena-proto` は62件とドキュメントテスト3件が成功。失敗0件。
  - `cargo test -p bmz-arena --test fuzz -- --ignored`: 7条件（既定の各1万通り）と summary の8件が成功。162秒。`seed` が4の倍数のときは両席が100ミリ秒ごとに `Tick` を送る。

### 2026-12-21 第4回レビューの修正（PR #329）

オーナーの第4回レビューの7件（P1が3件、P2が4件）に対応した。文書は `docs/arena.md` と `docs/arena-session-rework-spec.md`（第10.4c節ほか）に反映した。実装の順は 7、3、2、6、5、1、4。

- 指摘7（`ActionResult.revision`）: `emit_result` が `commit_view` を呼んで応答の版を決めたあと、`finish` の `sync_state` で `host_seq` が進んで版がもう1つ進み、応答の版が次の操作に使えなかった。`emit_result` は `commit_view` を呼ばず、`finish` が最後の `commit_view` のあとで、出力の中の `ActionResult` の `revision` を書き換える。`Net::process` が全端末の応答の版を `Session::revision()` と照合する。
- 指摘3（拒否された提案）: `Match::propose` は検査の前に `advance` を呼んでいたので、`PeerBusy` などで断っても勝ち数、履歴、`session_id` が戻らなかった。次の選曲者、ラウンド、予約中の規則を仮に計算して検査をすべて済ませ、受理が決まってから `advance` する（`Cx::rules_when_idle` を追加）。`NextRound` と自動進行は変えない。
- 指摘2（去った席の勝ち）: `Cx::finish` は `taken_over` を見る前に席番号で勝ち数を足していた。勝者の席が `taken_over` にあるか席の表に無いときは足さず、行も作らない（`history` には残す）。`scores` の合計と `draws` の和が `history` より少なくなることがある。
- 指摘6（結果の検査）: 部屋は EX とコンボを検査するが、表示（`Watch::result`）は `clear` と `play_id` だけを見ていた。検査を `decide::result_fits` にまとめ、`Shown` に `total_notes` を持たせて表示も同じ検査を通す。無効な結果は `result_shown` を立てない。
- 指摘5（`OpponentResult`）: ホストは `Match` に先に渡していたので、最後の `Result` で勝敗が決まると表示が終わってから `local_side` に届き、`OpponentResult` が出なかった。`on_attempt` で表示を先に処理する。
- 指摘1（確定後のホストの断）: ホストは `State` を `Settled` より先に送る。その間に切れたゲストは、`State` で確定を知っていても `released` に試行が残り、閉室で `Void { Disconnected }` になった。メンバーの `close(HostLeft | HostLost)` は、最後の `State` が `outcome` を示す試行（`settled` に無いもの）を、その `outcome` と結果で `RoundFinished` にする。`Decided` の結果は `history` の末尾、`Void` は席の表の `result` から作る。それ以外の試行は今までどおり `Void { Disconnected }`。
  - 決定: 対象は `HostLeft`・`HostLost` だけ。送信の順は変えない。
  - 制限: `State` も `Settled` も届かないまま閉室したときは、メンバーは確定を知らず無効になる。`Void` の `results` は、`State` に載っている席の分だけ。
- 指摘4（過去の切断の件数）: 中継が長い順に8件を残す方式では、ホストが見逃した切断が1件だけでも、過去の件数で落ちて勝者が変わった。`SeatInfo.outages` と `Outage` を削り、`lapsed_conn: Option<Conn>`（入室ごとに、15秒以上の切断をした最後の接続世代）に置き換えた。15秒は `bmz-arena-proto` の `PLAY_RESUME_MS` を中継と端末で共有する。`Timeouts::default().play_resume` もここから取る。ホストは `lapsed_conn >= 知っていた conn` の席を棄権にする。
  - `PROTOCOL` は2のまま進めない: 変わるのは中継との `Welcome` の形だけで、2はまだ配布していない。未知のフィールドは読み捨てるので、`outages` を送る古い中継とも読み取りは失敗しない（`lapsed_conn` は `None`）。
  - このブランチに中継の実装は無い。通信型、`Net`、文書の「中継との保証」を直した。実物の中継は後続の PR で、この約束に合わせて作る。
- 追補（敵対的レビュー後、同日）:
  - 指摘1の穴（B1）: `shown_settlement` は最後の `State` に `attempt.outcome` が残っているときしか効かなかった。全員が選曲画面に戻っていると、`Cx::finish` から `maybe_auto_next` が同じ手順で `Idle` に進むので、最初の `State` に `attempt` が無く、ゲストが無効（`Disconnected`）になった（`Void` も `history` に入らず同じ）。通信の形を変えた: `RoundRecord.attempt_id` と `RoomState.last_settled`（`attempt_id`、`outcome`、`results`。`Decided`・`Void` の両方で、確定のたびにホストが更新）を足した。`PROTOCOL` は2のまま（未配布。どちらも `serde(default)` で読む）。メンバーの閉室は、`last_settled`、`history`、`attempt` の順に `attempt_id` で探す。
  - R1: ホストの復帰処理は `match_step(on_host_back)` を先に回していたので、自分の演奏が切断中に終わると、ゲストは `Result` より先に `Settled` を受けた。`to_all` の再送を `match_step` の前に移した。
  - R2、N1: 表示が受け取れないまま `Watch::end` になる（切断中に相手の演奏が終わり、中継が `Result` を捨てた）と、`OpponentBegin`・`OpponentEnd` だけになった。`Watch::end` は、`result_shown` が立っていなければ、部屋の結果（`last_settled`、Settled の記録、席の表）から `OpponentResult` を出す。棄権して結果の無い席には出さない。表示側の `Result` は、部屋が受け取る間だけ採る（`Watch` が `PlayEnd { aborted }` を覚える。ホストは `facts` の `end` が `Some` の席の分を採らない。メンバーは席の表が棄権のときは採らない）。
  - R3（制限）: ホストが切れている間にゲストの `Result` が失われ、そのゲストが15秒以上切断すると、完走していても棄権になる（既存の設計）。`docs/arena.md` の「そのほか」に書いた。
  - 回帰テスト: `host_gone.rs` の `f1_` 3件（2 の `Decided`、期限での確定、`Void` の自動進行）、`outcomes.rs` の `f5_` 3件、`values.rs` の `f6_a_result_after_the_play_was_quit_is_not_shown`。通信の形を変える前の動作（`last_settled`・`history` を引かない）に戻すと `f1_` の3件が失敗する。R2 と N1 は、該当の修正だけを外すとそれぞれ失敗する。R1 は、`Result` が `Settled` より先に出ることを確かめる検査で、再送の順だけを戻すと失敗する（R2 の補完と重なるので、`OpponentResult` の並びだけでは見えない）。
  - 追補後の実行結果（2026-12-21）: `fmt --check`、`check --workspace --locked`、`clippy --workspace --all-targets --locked -- -D warnings` は警告なし。`cargo test -p bmz-arena -p bmz-arena-proto --locked` は389件成功、失敗0件。`--test fuzz -- --ignored` は8件成功、149秒。
- 追補2（2回目の敵対的レビュー後、同日）:
  - B-A（R1 の退行）: ホストの不在が15秒以上で、その演奏の結果を部屋がまだ取っていないとき、復帰処理は `Match` の手順1で演奏を `Lapsed` にして `Result` を捨てるのに、先に送り直した `Result` をゲストの表示が採って、棄権のホストのランプを出した。このときだけ `Result` を送り直さない（`PlayEnd` は送る）。`match_step` を先に回す案は、R1（15秒未満）の順序を壊すので採らなかった。
  - R-B: 席を引き継いだ端末や確定後に入った端末が、`Finished` の部屋でホストの退室を受けると、演奏していない試行の `RoundFinished` を出した。`Mirror.seen_live`（進行中の `State` で見た試行、新しい16件）に入っている試行だけを、`State` の確定から出す。
  - N-1: メンバー側の棄権の判定に `play_id` の照合を足した（`result_fits` が先に別の演奏の結果を落とすので、挙動は変わらない）。
  - R-C（文書）: `outages` を `lapsed_conn` に置き換えたので、中継を同時に更新すること、古い中継では席が棄権に数えられないことを書いた。
  - 回帰テスト: `f5_no_lamp_for_a_host_whose_play_lapsed_during_its_cut`、`f1_a_new_member_is_not_given_a_round_it_did_not_see_when_the_host_leaves`。修正前のコードで両方が失敗することを確かめた（前者は `["begin","result:6","end"]`、後者は `Decided { winner: None }` の `RoundFinished` が1件）。
  - 追補2の実行結果: `fmt --check`、`check --workspace --locked`、`clippy -D warnings` は警告なし。`test -p bmz-arena -p bmz-arena-proto --locked` は391件成功、失敗0件。`--test fuzz -- --ignored` は8件成功、148秒。
- 決定（指摘2の周辺）: 席を引き継いだ新しい入室者が受け取る `RoundFinished` の `winner` が、旧ゲストの席番号になる件は、今回は変えない（第3回の `q1_the_new_member_is_told_the_round_the_host_settled_on_its_return` を保つため）。
- 回帰テスト: `f1_`〜`f7_`（一覧は設計書の第10.4c節）。修正前のコードで各節の最初のテストが失敗することを、その節の修正だけを外して確かめた。指摘4は、HEAD の作業ツリーの写しで確かめた（過去の切断が8件のとき、ゲストの棄権が数えられず勝者が逆になる。7件では通る）。
- 実行結果（2026-12-21、Windows、debug）:
  - `cargo fmt --check`、`cargo check --workspace --locked`、`cargo clippy --workspace --all-targets --locked -- -D warnings`: 警告なし。
  - `cargo test -p bmz-arena -p bmz-arena-proto --locked`: `bmz-arena` は単体を含め計314件成功（長時間版の8件は除く）、`bmz-arena-proto` は63件とドキュメントテスト3件が成功。失敗0件。
  - `cargo test -p bmz-arena --locked --test fuzz -- --ignored`: 7条件（既定の各1万通り）と summary の8件が成功。160秒。

### 2026-12-22 第5回レビューの修正（PR #329）

オーナーの第5回レビュー（必須1件、P1が2件、P2が2件、P3が3件）に対応した。文書は `docs/arena.md` と `docs/arena-session-rework-spec.md`（第10.4d節ほか）に反映した。実装の順は ①、⑦、⑥、②、M、③、④、⑤、文書。判断はすべて仕様書の推奨（第12節）に従った。

- ①（`Cargo.lock`）: main（0.5.6）を `git merge --no-ff` で取り込み、`cargo update --workspace --offline` で `bmz-arena` と `bmz-arena-proto` の2か所だけを 0.5.6 にして、同じマージコミットに入れた。`origin/main` との lock の差分は、この2つの `[[package]]` の追加だけ。
- ⑦（要求番号の衝突）: `emit_result` が、内容の違う同じ `request_id` への `DuplicateRequest` で元の記録を書き換えていた。`record_result`（最初の答えだけを書く）と `answer_event`（イベントだけ出す）に分け、内容違いの応答は `answer_event` だけにした。
- ⑥（CONSTANT）: `ConstantRule { fixed: bool }` を `enum ConstantRule { Off }` にした。`Serialize` を手で書き、JSON は `{"fixed": false}` のまま。`{"fixed": true}` は今までどおり読めない。ON 固定を値として作れない。
- ②（古い試行の準備取消）: 応答待ちの間の `Ready(false)` が、番号を見ずに予約され、応答のあと応答待ちの試行宛てに送られて、新しい試行を中止していた。`precheck` で、提案の応答待ちの間と、応答待ちの `Ready(true)` と別の番号は `WrongAttempt`、同じ番号だけ予約にした。`Then` は宛先（`ThenKind::Unready { attempt }`）を持つ。
- M（入室者の識別）: 席番号だけでは、席を引き継いだ端末と去った席の勝ちを区別できなかった。`Participant { seat, membership_id }` を足し、ホストは `Prepare` を決める時点で `Attempt.participants` を記録して、`AttemptView`、`RoundRecord`、`SettledRecord`、`ArenaEvent::RoundFinished` に載せる。自分の入室は `Welcome.membership_id`（新しいフィールド。`Join` と `Resume` の両方）から取り、`snapshot().my_membership_id` で見せる。`SeatView` には載せない。
  - 中継の更新が要る: 中継は `Welcome` に本人の `membership_id` を載せること（`lapsed_conn` と同じ更新で）。載せない中継では本人の値が 0（不明）になり、`participants` の判定は席番号だけになる。読み取りは失敗しない。
  - `PROTOCOL` は 2 のまま進めない: 足したフィールドはすべて `#[serde(default)]` で読み、未知のフィールドは読み捨てる。2はまだ配布していない。
- ③（解除を知った試行の保持）: ゲストが `State` で解除を知ったあと `Release` の前に切れ、部屋が次へ進むと、閉室で `RoundFinished` が出なかった。`adopt_state` が、自分が参加した試行（`participants` に自席と入室がある。不明なら `players`）で、解除を示す `State` を採用したときに `released` へ記録し、`give_round` まで保持する。`released` は `BTreeMap<AttemptId, Vec<Participant>>`。メンバーが閉室のときに最後の `State` の `attempt` を見る枝は削った。席を引き継いだ端末は対象にならない（今までは無効の `RoundFinished` を受け取っていた。仕様書の判断8）。
  - 制限: `last_settled` は最新の1件だけなので、`Settled` を受け取れないまま次の試行まで確定して閉室した `Void` は無効（`Disconnected`）になる。
- ④（棄権したホストのランプ）: ホストの復帰で `Result` を送り直す条件が、今回の不在の長さだけだった。`Match` が持つ自席の `end` で決める（`Quit`・`Left`・`Lapsed` は何度復帰しても送らない。`end` が無ければ今回の不在。`Result` なら送る）。
- ⑤（開始できなかった端末のランプ）: 動作は変えず、`OpponentResult` の保証の例外として文書と doc コメントに書いた。ランプは `RoundFinished.results[].clear` にある。現在の動作を `g5_` 2件で固定した。
- 回帰テスト: `gm_`、`g2_`〜`g7_`（一覧は設計書の第10.4d節）。修正前のコードで次のテストが失敗することを確かめた: `g2_an_unready_of_an_older_attempt_does_not_cancel_the_pending_ready`、`g2_an_unready_behind_a_pending_proposal_is_refused`、`g3_a_round_learned_released_from_the_state_is_given_when_the_room_closes`、`g3_a_device_that_took_the_seat_over_is_not_given_the_round`（M の後、③の前）、`g4_no_lamp_for_a_host_that_forfeited_in_an_earlier_cut`、`g4_the_same_at_exactly_15000_ms`、`g4_a_third_return_does_not_send_it_either`、`g7_a_refused_duplicate_does_not_replace_the_first_answer`（`record_result` を書き換える形に戻して）。`g5_` と比較条件のテスト（`g2_` の2件、`g3_` の3件、`g4_` の2件）は修正前も通る。
- 実行結果（2026-12-22、Windows、debug）:
  - `cargo fmt --all -- --check`、`cargo check --workspace --locked`、`cargo clippy --workspace --all-targets --locked -- -D warnings`: 警告なし。`cargo tree -p bmz-arena --locked --offline` は成功。
  - `cargo test -p bmz-arena -p bmz-arena-proto --locked`: `bmz-arena` は単体を含め計350件、`bmz-arena-proto` は53件が成功。失敗0件。
  - `cargo test -p bmz-arena --locked --test fuzz -- --ignored`: 7条件（既定の各1万通り）と summary の8件が成功。154秒。「全席で内容が一致」の比較に `participants` を入れた。
- 未確認: 実際の BMZ の画面、WebSocket 経由の通信、実物の中継（`Welcome.membership_id` を載せる更新を含む）。

### 2026-12-22 第6回レビューの修正（PR #329）

オーナーの第6回レビュー（P2が2件、P3が3件）に対応した。文書は `docs/arena.md` と `docs/arena-session-rework-spec.md`（第10.4e節ほか）に反映した。

- ①（解除の `State` の直前に切れた端末の閉室）: 切れた時点では解除を知らず、復帰したときには `attempt` が無いので、閉室の列挙（`unsettled_released`、`shown_attempt`）に入らなかった。`close` に、進行中に見ていた試行（`seen_live`）で `last_settled`・`history` の `participants` に自分の席と入室がある試行を足した（`seen_settled`。入室の 0 は `took_part` と同じ扱い。`participants` が空なら記録の `results` の席）。内容は記録のものでホストと一致し、1試行1回は `settled` で保つ。
- ②（無効試合のあとのホスト固定）: `Void` は選曲者とラウンドを保つ作りで、`SetSettings` が選曲者を更新するのは `Idle` のときだけだった。判断: `Finished(Void)` で `pick` を `Host` に変えたとき、選曲者をホストにする（ラウンドは消費しない）。それ以外（変更なし、`Alternate`・`Rotate` への変更）は動かさない。`Decided` の次の選曲者は従来どおり変更後の `pick` で決まる。部屋側（`next_round_plan`）と端末側（`proposal_plan`）はどちらも `State.picker` を読むので、更新を1か所（`SetSettings`）に置けば `allowed.propose` と `Propose` が一致する。`Rotate` へ変えた場合の `Void` 後の選曲者は元のまま。
- ③（席を引き継いだ端末への閉室時の通知）: `shown_attempt` が `saw_live` だけを見ていたので、旧端末の試行を見ていた新端末に旧端末のラウンドが出た。`took_part` を加えた。
- ④（同じ演奏への2件目の結果）: メンバーの表示が、部屋がすでに採用した結果（`State` の席の結果、`last_settled`）と値の違う結果を受け取っていた。`room_takes_result` が `clear` も受け取り、採用済みの結果と違うものは受け取らない（同じ値、採用済みの結果が無い、範囲外で採用されなかった場合は従来どおり）。
- ⑤（`Aborting` の `participants`）: `Match::Aborting` に `participants` を持たせ、`AttemptView.participants` を `Aborting` でも開始時のまま返す。doc コメントの約束（試行の間は不変）に合わせ、例外を作らなかった。
- 回帰テスト `h1_`〜`h5_`（`tests/review6.rs`）。修正前のコード（8842e534 の `src/`）で失敗することを確かめた: `h1_a_round_the_guest_was_cut_before_the_released_state_is_given_when_the_host_is_lost`、`h1_the_same_when_the_host_leaves`、`h2_a_void_round_then_host_fixed_next_round_gives_the_host_the_pick`、`h2_a_void_round_then_host_fixed_auto_advance_gives_the_host_the_pick`、`h2_a_void_round_then_host_fixed_direct_proposal_gives_the_host_the_pick`、`h2_host_fixed_and_back_to_alternate_keeps_the_host_as_picker`、`h3_a_device_that_took_the_seat_over_is_not_given_the_old_devices_round`、`h4_a_second_different_result_is_not_shown_to_the_guest`、`h4_a_second_result_entered_during_a_host_cut_and_resent_is_not_shown`、`h5_the_participants_stay_during_aborting`。残りの比較条件のテストは修正前も通る。
- 未確認: 実際の BMZ の画面、WebSocket 経由の通信、実物の中継。
- 第6回レビューの修正への敵対的レビュー（B1、B2、R1、N1、N2）への対応:
  - B1・B2: 入室が不明な中継（0）では、`seen_settled` の「記録の `results` に自席がある」判定が、`Void` の結果に載らない席を取りこぼし（①の再現でゲスト0回）、席を引き継いだ端末には旧端末の結果を出していた。`Session.played`（`Prepare` を受けた試行。復帰では保たれ、新しい `Session` では空）で判定する形に変え、`took_part` も同じにした。入室が分かるときの判定は変えない。テストは `NetOptions.unknown_membership`（`Welcome`・`SeatInfo`・`Joined` の入室を0にする）で行う。
  - R1: `Host` へ変えたときの元の選曲者を `Agg.retry_picker` に覚え、次の提案・確定の前に `Host` 以外へ戻したら返す。
  - N1: コメントを条件に合わせて整理（`set_picker_for` の doc に移した）。
  - N2: `next_round_plan`・`proposal_plan` が `Void` にも `rounds` の上限を適用し、済んだラウンド数以下に下げたときは新しいマッチにする。`Idle` では設定の変更で新しいマッチに入る。
  - 修正前の（第6回レビュー対応のままの）コードで失敗することを確かめた: `h1_without_entries_the_round_is_given_when_the_host_is_lost_or_leaves`、`h3_without_entries_a_device_that_took_the_seat_over_is_given_nothing`、`h2_host_fixed_and_back_gives_the_pick_back_to_the_retry`、`h2_host_fixed_twice_and_back_still_restores_the_first_picker`、`h2_a_void_round_with_the_round_limit_reached_begins_a_new_match`、`h2_the_round_limit_lowered_in_idle_begins_a_new_match`。

### 2026-12-22 第7回レビューの修正（PR #329）

オーナーの第7回レビュー（P2が2件、P3が2件）に対応した。

- ①②（`retry_picker` が席と部屋に残る）: `(席, membership_id)` で持つようにし、`forget_seat`（`on_left` もここを通るようにした）と `restart_match()` で消す。戻すときは入室の一致も確かめる。`Down` では残す。入室IDを送らない中継（0）では、退室の通知かホスト復帰時の不在でだけ消える（ホストの切断中の入れ替わりは区別できない）。
- ③（`history.len()` を消化数にしていた）: `release::rounds_reached` を部屋側（`next_round_plan`、`set_picker_for`）と端末側（`proposal_plan`）で共有する。無制限へ変えたときは `trim_history` で超過分をまとめて落とす。
- ④（2件目の結果）: `LocalPlay` が、範囲内の結果を持つ間は次の結果と `PlayEnd(Aborted)` を無視し、中断のあとは結果を無視する（いずれも部屋の「最初の終わりを残す」と同じ）。
- あわせて直したもの: ホストの切断中に入室したメンバーは、起動時の `Hello` が中継で失われ、ホストの復帰の直後は `caps_ok` が偽だった。次の `Beat`（既定で5秒後）で `recheck_after_beat` が `Hello` を送り直すので自然に直るが、それまでは提案が `unsupported` になり、相手の提案の参加者にもならなかった。接続の復帰のたびに `Hello` を送り直して、この間をなくした。
- ④の追加: 中断（`Quit`）のあとは、どの終わり（`PlayEnd(Finished)`・`PlayEnd(Failed)`）も受け付けない。以前は `Finished` に置き換わり、次の結果が送られて棄権が勝ちになり得た。
- ホスト固定の往復: `Idle` で `Host` にして戻したときも、元の選曲者に返す（これまでは `Void` の結果画面だけ）。`Decided` の結果画面で `Host` にし、部屋が `Idle` へ進んでから戻した場合も順番がずれていたので、進むときに、交互なら次に選ぶはずだった人を覚える（勝敗が決まった時点の方式 `Agg.decided_pick` が `Host` 以外のときだけ）。結果画面の中だけの往復は、もともとずれない。
- 回帰テスト `i1_`〜`i5_`（`tests/review7.rs`、30件。3席の試験のために `Net::join` を足した）。6b15c081 の `src/` では最初の24件のうち18件が失敗し、残る6件は比較条件。追加の6件は、追加の修正の前のコードで `i4_no_later_end_replaces_a_quit`、`i4_a_third_seat_is_not_shown_a_lamp_after_a_quit`、`i5_` の3件が失敗した（`i5_comparisons_of_the_decided_round` は比較条件）。
- 未確認: 実際の BMZ の画面、WebSocket 経由の通信、実物の中継。

### 2026-12-23 第8回レビューの修正（PR #329）

オーナーの第8回レビュー（P2が1件）に対応した。文書は `docs/arena.md` と `docs/arena-session-rework-spec.md`（第10.4g節ほか）に反映した。

- 原因: 退室した選曲者の `agg.picker` を `forget_seat` がホストに替え、`Decided` のあとの「次の席」をそのホストから計算していた。ゲストが入れ替わる時点が進行の前か後かで、次の選曲者が変わった。
- 直し方: 試行を提案した席を `agg.picker` とは別に `Agg.attempt_picker` に持ち、`State` に `AttemptView.picker` として載せる（`PROTOCOL` は 2 のまま）。次の選曲者とラウンド番号の計算は `release.rs` の `Turn` にまとめ、部屋側の進行、端末側の提案判定、`advance` の `retry_picker` の記録がそこだけを呼ぶ。`RoomState.picker` の意味と、退室でホストに替える処理は変えていない。
- 同じ種類の漏れ: ゲストが選んだラウンドのあと、ホストの切断中にホスト自身が SELECT へ戻ると部屋が次へ進み、切断中のホストの席を飛ばしてゲストが続けて選べた（以前からの動作）。`Turn::next_in_rotation` で、ホストの席は接続の状態にかかわらず順番に入れる。
- 相談中の現状（`j5_` で固定）: ホストが選んだラウンドのあとは、ゲストが入れ替わる時点で次の選曲者が変わる。進行の時点で切断中のゲストの席は順番を飛ばす。
- 回帰テスト `j1_`〜`j5_`（`tests/review8.rs`、33件）。修正前のコード（12094cb8）に `AttemptView.picker` を見る確認を外して最初の30件を足すと13件が失敗し、17件は比較条件として通る。失敗するもの: `j1_` の7件、`j2_` の3件（`j2_comparisons_after_the_guests_round` は演奏中に入れ替える場合で失敗する）、`j4_` の3件。ホストの切断中の自動進行の3件は、ホストの席を入れる修正だけを外すと失敗する。
- 期待値を変えた既存テスト: `q1_a_seat_taken_over_while_the_host_was_cut_is_a_leave_and_a_join`（不具合を期待値にしていた）。
- 実行結果（2026-12-23、Windows、debug）:
  - `cargo fmt --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`: 警告なし。
  - `cargo test -p bmz-arena -p bmz-arena-proto --locked`: `bmz-arena` は454件、`bmz-arena-proto` は76件が成功。失敗0件。
  - `cargo test -p bmz-arena --locked -- --ignored`（fuzz）: 8件が成功。
- 未確認: 実際の BMZ の画面、WebSocket 経由の通信、実物の中継。
