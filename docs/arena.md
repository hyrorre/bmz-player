# 対戦（アリーナ）

`bmz-arena-proto` と `bmz-arena` は、2〜8席の対戦で端末同士が交わすメッセージと、その進行を決める状態機械です。
ソケット、ファイル、時計、乱数、画面には触れません。
中継との接続は [`bmz-arena-client`](#通信タスクbmz-arena-client) が行います。`bmz-player` への組み込みと表示はまだありません。
[全体設計と実装順](../notes/2026/2026-12-20-battle-link-design.md#12-実装順と確認項目)の第1段階に当たります。
設計時の判断は [PR #321](https://github.com/hyrorre/bmz-player/pull/321)、実装時の変更は [PR #329](https://github.com/hyrorre/bmz-player/pull/329) と[切り出しの記録](../notes/2026/2026-12-20-arena-extraction.md)にあります。

## crate の役割

| crate | 内容 |
| --- | --- |
| `bmz-arena-proto` | `PeerMessage`（`Attempt { attempt_id, body }` の封筒を含む）、識別子（`Seat`、`AttemptId`、`Conn` ほか）、部屋の状態（`RoomState`）と、試行の開始時の席と入室の対応（`Participant`）、部屋の条件（`RoomRules`）、FREQ・アシスト・キーモード変換の型（`PlayExtras`、`KeyConversion`、`assist`）と席ごとの適用値（`SeatPlay`）、譜面と判定列の型（`ChartInfo`、`PlayTrack` ほか）、分岐のハッシュ（`branch_hash`）、中継との通信型（`ToRelay`、`FromRelay`、`Welcome`、`SeatInfo`、`CloseReason`、`Recipient`） |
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
`ActionResult.revision` は、その入力の処理が終わった時点の値で、直後の `snapshot().revision` と同じです。応答の値をそのまま次の操作の `expected_revision` に使えます。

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

`Finished` での提案は、受理できるときだけラウンドを進めます。次の選曲者、ラウンド番号、予約中の規則を仮に計算して、相手の状態（`PeerBusy`）や規則（`RulesViolation`）などの検査を済ませてから進行を確定します。断ったときは `Finished` のまま、直前の集計（勝ち数、履歴、`session_id`）を保ちます。`NextRound` と、全員が SELECT に戻ったときの自動進行は、これまでどおりラウンドを進めます。

`Void` の試行では、ラウンド番号と選曲者を保ちます（同じ人がもう一度選びます）。**ホストが `Finished`（`Void`）の間に `pick` を `Host` へ変えたとき**だけは、そのときにホストを選曲者にします。ラウンドは消費せず、`NextRound`、自動進行、`Finished` からの直接の提案のどれでも、次の提案からホストが選曲し、ゲストは `NotPicker` です（`allowed.propose` も同じ答えです）。`Alternate`・`Rotate` へ変えても選曲者は動かしませんが、`Idle` か `Void` の結果画面で `Host` へ変えたときの元の選曲者は覚えておき、次の提案の前に `Host` 以外へ戻したときはその人に返します（`Decided` の結果画面で `Host` にし、部屋が `Idle` へ進んでから戻したときは、交互なら次に選ぶはずだった人（そのラウンドを選んだ席の次の席にいる人。次がホストなら、覚えるものは無く、ホストのままです）に返します。勝敗が決まった時点で `Host` だった部屋では、ホストのままです）。ラウンドは消費しません。`Decided` の同じ結果画面の中だけの往復では、何も変わりません。返すのは、同じマッチで、その人が同じ入室（`membership_id`）のまま在室し、次の提案がまだ受理されていない間だけです。同じ人の切断（`Down`）と `Resume` では維持し、退室（30秒を超える切断、ホストの切断中の退室や入れ替わりを含む）と新しいマッチでは忘れます。同じ席に入った別の端末には渡しません。入室IDを送らない中継では、退室の通知（またはホスト復帰時にその席が無いこと）でだけ別の端末と区別します。ホストの切断中の入れ替わりは区別できません。`rounds` を、すでに終えたラウンド数以下へ下げたときは上限が効きます。終えたラウンド数は、`Finished`（`Decided`）では `round`、`Idle` と `Finished`（`Void`）では `round - 1` です（`history` は無制限の部屋では直近100件なので、件数からは数えません）。`Void` の後の次の提案は新しいマッチ（ラウンド1、ホストが選曲）の提案になり、`Idle` では設定の変更でそのまま新しいマッチに入ります。`Decided` の次の選曲者は、変更後の `pick` で決まります。`Host` 以外なら、下の順番で決まります。

**選曲の順番**: `Decided`（引き分けを含む）でラウンドを消化したら、その曲を選んだ席（`AttemptView.picker`。提案を受理したときの席）を起点に、席の番号順で一度だけ順番を進めます。次は、起点より番号が大きい最初の席で、無ければ先頭に戻ります。起点の席の人が退室していても、同じ席に別の端末が入っていても、起点は変わりません（1対1の交互選曲でゲストが選んだラウンドの次は、ゲストが入れ替わってもホストです）。`NextRound`、自動進行、`Finished` からの直接の提案のどれでも同じで、`allowed.propose` も同じ計算です。部屋にある席（切断中で保持されている席も数えます）が3つ以上のときは、進む時点で切断中の席を飛ばします。2つのとき（1対1）は飛ばしません。相手がいなければどのみち始められず、短い切断で同じ人が続けて選ぶことになるためです。部屋は `Idle` へ進み、同じ入室の `Resume` ならゲストの番のまま、退室や保持の期限切れならホストに移ります。席の数は進む時点で数え、そのあとに3人目が入っても選び直しません（切断中の席の番なら、復帰か保持の期限切れまで待ちます）。入室IDを送らない中継では、ホストの切断中にゲストが入れ替わると見分けられず、新しいゲストが番を引き継ぎます。ホストの席は、人数によらず飛ばしません（ホストの切断中でも、ホストが SELECT に戻れば部屋は次へ進むため）。`RoomState.picker` は、いまの選曲権の持ち主です。`Idle`、進行中の試行、`Void` の結果画面で持ち主が退室するとホストに移り、同じ入室の `Resume` では本人に残ります。`Decided` の結果画面では、そのラウンドを選んだ席（退室していればホスト）を指し、次の選曲者ではありません。

メッセージは `PeerMessage::Attempt { attempt_id, body }` の封筒で送ります。
受け取った端末は、内容を見る前に `admit` という1つの関数で照合します（送り手の席と `conn`、メッセージの種類と宛先、試行の番号と `floor`）。個々の処理は照合をしません。

## 開始手順

| 段階 | ホストが送る | 各端末の応答 | 失敗したとき |
| --- | --- | --- | --- |
| `Preparing` | `Prepare` | `PrepareStart` を BMZ へ。`Prepared` | 全員中止 |
| `Loading` | `Load` | `StartChart`（保持つき）、`PlayStart`、`StartReady` | 全員中止 |
| `Released` | `Release`（解除時刻は席ごとにずらす） | `ReleaseStart`、`PlayStarted`、`Started` | 無効試合。開始済みの席は演奏を続ける |

`Loading` の検査は、全員の `PlayStart` がそろったときにホストが行います。次のどれかなら、解除の前に全員中止します。

- 部屋の条件に反する選択（`rules_violation`。S-RANDOM の方式IDが無い場合を含む。CONSTANT は「自由」か「OFF に固定」だけで、型（`ConstantRule::Off`）でも ON 固定は作れません。JSON は `{"fixed": false}` のままで、`{"fixed": true}` は読めません。FREQ は部屋の条件に関係なく 0〜+12 だけで、範囲外は提案、準備OK、`PlayStart`、端末の予約のどれでも断ります。ARRANGE を制限した部屋では、2P の ARRANGE が「無し」（空か off）のまま通るのは `sides` が 1 の演奏だけです。それ以外では、空は断り、off は制限に照らします。提案、準備OK、`PlayStart`、端末の予約で同じです）
- 提案のときの予定値と、適用された値が違う（`options_mismatch`。S-RANDOM の方式は比べません。譜面の読み込みで別の方式に決まることがあるためです。方式を固定した部屋では、適用値が部屋の条件に反すると `rules_violation` です。FREQ は一致が必要です。キーモード変換は、予定した変換が適用されず OFF になった場合だけ通します（LR2 ルールは、ライブラリの表示と違うキー数を譜面から読むことがあり、そのときは変換が当てはまらないためです）。予定に無い変換が適用された場合と、別の変換に変わった場合は `options_mismatch` です。表示には適用値を使います。DOUBLE オプションと 2P の ARRANGE は、空と off を同じ「無し」として比べます。適用値の主ルールが LR2 で `PlayStart.sides` が 1 の演奏に限り（LR2 ルールは DP の譜面を片側だけと読む場合があります）、予定値が「無し」でなく適用値が「無し」でも通します。DOUBLE オプションは、予定値の `sides` が 1 のときは通しません（0（不明）は両側として扱います）。2P の ARRANGE は片側を予定した演奏でも通します（OpenLR2 の S-RANDOM 用に予定した値が、譜面によっては使われないためです）。両側が残る演奏と LR2 以外では `options_mismatch` です。「無し」は空か off（大文字小文字は区別しません）で、`Normal` や `NORMAL` は「無し」ではありません。`sides` の値そのものは比べません。アシストは、予定値が設定、適用値がその譜面で実際に効いたものなので、適用値が予定値に含まれていれば通します）
- 同一配置を求める部屋で、配置のハッシュが違う（`layout_mismatch`）
- 分岐のハッシュ（`branch_hash`）が違う、または小文字16進64桁でない（`branch_mismatch`。古い端末が送らなかった場合を含む）。違いを通すのは、主ルールが LR2 の席とそれ以外の席の組だけです（LR2 は分岐の決め方が違うため）。LR2 同士、LR2 以外の同士、同一配置を求める部屋では一致が必要です。欠落と形式の誤りは常に拒みます

`branch_hash` は、`#RANDOM` と `#SWITCH` で実際に選ばれた値の列を、同一配置の指定とは無関係に常に照合するための値です。
SHA-256 に、`random` の個数（`u64` リトルエンディアン）、各値（`i32` リトルエンディアン）、`switches` の個数（`u64`）、各値（`u64`）を、記録された順のまま与えて小文字16進64桁にします。
分岐の無い譜面と BMSON はどちらも空で、値は `374708fff7719dd5979ec875d56cd2286f6d3cf7ec317a3b25632aab28ec37bb` です。

制限: `#SETRANDOM` で値を固定した分岐は `branch_hash` に入りません。LR2 とほかのルールで残る行が違っても同じ値になり、分岐の違いとしては表示されません。

本体は予定値（`PlayOptions`）を次のように作ります。DOUBLE オプションと 2P の ARRANGE は、登録のキー数で実際に効くものだけを予定値にします（SP の DOUBLE の FLIP は off、SP の 2P の ARRANGE は空か off です。OpenLR2 の S-RANDOM が片側の演奏でも 2P の抽選をする場合は、2P の値を入れます）。キーモード変換は、設定を登録のキー数に当てはめた結果を予定値にします（当てはまらない設定は off）。このため、予定した変換が読み込みで OFF になった演奏は通り、登録のキー数には当てはまらず読み込んだキー数に当てはまる変換が適用された演奏は、予定に無い追加として中止になります。

解除の前に失敗した場合は全員が予約を捨てます。解除の後は巻き戻しません。
部屋の条件（規則）は、開始手順の途中に変更すると、その試行が終わってから反映する予約になります。予約したあとに規則をすぐ反映できる段階で別の規則を指定したときは、予約していた規則を捨てて、最後に指定した規則だけが残ります。
1つの試行で1席が登録できる演奏は1回です。別の `play_id` は無視します。

## 勝敗

`decide` は次の順で判定します。席は、手動中断・退室・15秒超過の切断を「棄権相当」、結果の届いた席を「結果あり」、終了の知らせが無い席を「未終了」と分けます。

- 開始していない席に失敗か終了がある、または開始の期限切れなら無効です。
- 全員の終了がそろうまで確定しません。片方が先に棄権しても、相手の終了（結果、中断、期限）を待ってから1回だけ確定します。
- 全員が棄権相当なら**無効**で、ラウンドを消費しません（両者が同時に中断しても、時間差でも、中断と切断の混在でも同じです）。
- 棄権相当でない席のうち EX スコアが最大の席が1席なら勝ち、複数なら引き分けです。棄権相当の席は `forfeits` に入り、相手の勝ちです。
- 途中の FAILED と最後のノーツ後の終了は通常の結果です。
- 分岐やノーツ数が違っても EX スコアで決めます。条件の違い（分岐、主ルール、演奏した LN の種別、満点、FREQ、アシスト、キーモード変換）は `conditions_differ` で分かり、表示では参考比較と示します。LN は LN MODE の設定ではなく、譜面に当てはめた結果（`PlayedLn`）を比べます。棄権で決まった勝敗は、参考比較にしません。
- 範囲外の値を持つ結果（満点を超える EX、ノーツ数を超えるコンボ、10を超えるクリアランプ）は、補正せずに受け取りません（届かなかった扱い）。部屋も相手の表示（`OpponentResult`）も同じ検査（`result_fits`）を通し、どちらも受け取りません。正しい結果があとから届けば、どちらもそれを採用します。部屋がすでに採用した結果（`State` の席の結果か `last_settled`）がある演奏に、値の違う結果が届いたときは、メンバーの表示はそれを受け取りません（部屋は最初の有効な結果を残すので、表示のランプも部屋と同じにします。同じ値の再送は影響しません）。受け取る側が検査してから正規化するので、送る側も `clear` を切り詰めません。送る側（その演奏の端末）も、最初に成立した終わりを保ちます。範囲内の結果を出したあとの2件目の結果と中断（`PlayEnd(Aborted)`）、中断したあとのすべての終わりと結果は、送らず、再送にも使いません。範囲外の結果のあとの正しい結果は受け付けます。
- `OpponentResult` は、自分の演奏を開始した端末（`PlayStarted` を返した端末）で、`OpponentBegin` ごとに、部屋が有効な結果（クリアランプ）を持つなら、どちらが先に終えても、切断やホストの断を挟んでも、`OpponentEnd` の前に1回だけ出ます（ホストは、最後の `Result` で勝敗が決まるときも、表示を先に処理します）。直接届いた `Result` は、部屋が受け取る間だけ表示します（その席が棄権した後、期限切れの後には表示しません）。表示が結果を受け取れないまま終わるとき（その席の演奏が終わったときにこの端末が切れていて、中継が `Result` を捨てた場合など）は、`OpponentEnd` の直前に、部屋が持つその演奏の結果から出します。棄権して結果の無い席には出しません。ホストは、自分の演奏が自分の切断中に終わったときも、復帰したときに自分の `PlayEnd` と `Result` を、部屋の進行より先に全席へ送り直します。ただし、部屋がホストの演奏を棄権として持っているときは、`Result` を送り直しません（`PlayEnd` は送ります）。ホストの切断が15秒以上で、その演奏の結果を部屋がまだ取っていないときは、部屋がその演奏を棄権（`Lapsed`）にして結果を捨てます。すでに棄権（`Quit`、`Left`、`Lapsed`）になっている演奏は、その後に何度復帰しても送り直しません（復帰直後にまた切れて、相手がまだ棄権を知らないときに、棄権した演奏のランプが出ないようにするためです）。部屋が結果を取っている演奏（`Result`）は、送り直します。**例外**: 自分の演奏を開始できなかった端末（`ReleaseStart` の前に切断した、`ReleaseStart` のあと開始の期限までに `PlayStarted` を返さなかった、開始に失敗した）は、その時点で試行を手放し、相手の表示もそこで終わります。そのとき部屋が結果を持っていなければ、`OpponentResult` は出ません。相手のランプは、あとで届く `RoundFinished.results[].clear` にあります。
- 結果の期限は、解除決定、`lead_ms`、譜面の終了時刻、猶予の合計です。期限までに結果が無ければ、判定列がそろっている席は判定列の EX で確定し、欠けていれば無効試合です。
- 相手が棄権相当で、残った1席の結果が届かない場合は、両者の開始を確認できていれば、結果の期限まで待ったうえで残った1席の勝ちです（EX は判定列の値）。期限までに残った席も棄権相当になれば無効です。「結果が欠けていれば無効」は、棄権相当でない席が2席以上のときだけです。両者の開始を確認できる前の棄権は無効です。
- 確定した試行で `Decided` のときだけ、`scores`、`draws`、`history` を更新します。`Void` は理由を `notice` に入れ、ラウンドを消費しません。
- ホストは、確定した試行（`Decided` と `Void` の両方）を `RoomState.last_settled`（`attempt_id`、`outcome`、`results`）に残し、次の試行が確定するまで毎回の `State` に載せます。`history` の各 `RoundRecord` も `attempt_id` を持ちます。`Void` は `history` に入らないので、`last_settled` が、確定と同じ手順で次のラウンドへ進んだ後の `State` にも確定を残します。`last_settled` と `RoundRecord` は `participants`（試行の開始時の席と入室の対応。下の「参加者の識別」）も持ちます。
- `Decided` の勝ち数は、その試行の途中で退室した席・入れ替わった席には足しません（勝ちは `history` に残ります）。席が空のままなら行も作りません。このため、`scores` の合計と `draws` の和が `history` の件数より少ないことがあります（ラウンドは消費されます）。

### 結果の確定通知

ホストは、解除の後に終わった試行（`Decided` と `Void` の両方）を `Settled { attempt_id, record }` で全席へ知らせます。
全端末の `RoundFinished` は、この通知か、ホスト自身の確定か、閉室（`HostLeft`、`HostLost`）からだけ出ます。`State` の `outcome` からは、通常は出しません。閉室のときだけ、`Settled` が届いていない試行について、最後の `State` が示す `outcome` と結果で出します（下記）。
このため、**`RoundFinished` が次の選曲の後に出ることがあります**。通知を受け取った端末は、次の選曲に進んでいても処理します。
受け取った端末は、1つの試行につき `RoundFinished` を1回だけ出し、すでに出していても、毎回 `SettledAck` を返します（受領確認だけが欠けて再送されたとき、二重に表示しないため）。
ホストは、受領確認の無い席へ `Sync` の応答と `Beat` のたびに送り直します（新しい16件まで）。
閉室（`HostLeft`、`HostLost`）のとき、`RoundFinished` は**ホストでもメンバーでも**、試行ごとに1回だけ、`Closed` の前に出します。

1. `State` で確定を知っている試行は、`Settled` が届いていなくても、その `outcome` と結果で出します（ホストは `State` を `Settled` より先に送るので、その間に切れたメンバーも、ホストと同じ内容を出します）。確定は、`State` の `last_settled` か `history` の `attempt_id` が一致する記録から探します。全員が選曲画面に戻っていると、ホストは確定と同じ手順で次のラウンド（`Idle`）へ進み、最初の `State` から `attempt` が消えるので、これで探します。`last_settled` と `history` の `results` はホストの `RoundFinished` と同じです。`attempt.outcome` だけが残る古い形の `State` では、`Void` の `results` は `State` に載っている席の分だけです。
`State` の `attempt` が示す確定は、この端末がその試行を進行中（`outcome` が無い `State`）で見ていたときだけ使います。席を引き継いだ端末や、確定の後に入った端末は、その試行を演奏していないので、閉室でも出しません。進行中に見ていても、`participants` に自分の席と入室が無い端末（その席を別の端末が演奏した試行）は出しません（第6回レビュー）。自分が参加して解除を知った試行は、下の 2 で出します。
2. 解除の後でまだ確定を知らない試行は、無効（`Disconnected`）で出します。対象は、この端末が参加した試行のうち、`ReleaseStart` を出したとき、または `State` で解除を知ったとき（`stage` が `Released`、または `Playing` で、`outcome` が無い）から、`RoundFinished` を出すまで保持したものです。`Release` が届いていなくても、`State` で解除を知っていれば対象で、その後に部屋が次へ進んで `attempt` が消えていても同じです。閉室のとき、最後の `State` の `last_settled`・`history` に確定があればその内容、無ければ無効（`Disconnected`）で出します。席を引き継いだ端末（`participants` に自分の席と入室が無い）は、対象にしません。入室が不明なとき（中継が `Welcome.membership_id` を送らない、ホストが `participants` を送らない、またはホストが記録した自分の席の入室が 0 〔中継が `Joined`・`SeatInfo` で伝えなかった〕）は、この `Session` 自身が、その試行の `Prepare` を受けたか（`played`。復帰では保たれ、席を引き継いだ端末の新しい `Session` では空）で判定します（席番号や結果の席では、同じ席に座った別の端末と区別できないためです。第6回レビュー）。

3. 進行中に見ていた試行（`seen_live`）で、最後の `State` の `last_settled`（か `history`）の `participants` に自分の席と入室があり、まだ出していないものも出します（第6回レビュー）。解除を知る直前に切れ、復帰した時点でホストが無効にして `Idle` へ進んでいると、`attempt` も解除の記録も残らないので、1 と 2 では漏れるためです。内容は `last_settled` の記録で、ホストの `RoundFinished` と一致します。入室が不明なときの判定は 2 と同じです（`played`）。1試行1回は変わりません。

解除に至らなかった試行は出しません。確定通知で出し済みの試行は出し直しません。

**通信の形の変更**: `RoundRecord.attempt_id` と `RoomState.last_settled` は第4回レビューの対応で足しました。第5回レビューの対応で、`Participant`、`AttemptView.participants`、`RoundRecord.participants`、`SettledRecord.participants`、`Welcome.membership_id` を足しました。`PROTOCOL` は 2 のままです（2はまだ配布していないため。すべて `#[serde(default)]` で読み、未知のフィールドは読み捨てるので、足す前の形とも読み取りは失敗しません）。第8回レビューの対応で、`AttemptView.picker`（試行を提案した席）を足しました。`#[serde(default)]` で読み、無ければ `RoomState.picker` を起点にします。`PROTOCOL` は 2 のままです。その後、`PlayExtras`（`Status`、`PlayOptions`、`PlayStart`、`SeatView`）と `SeatPlay`（`SeatView.play`、`SeatResult.play`）を足しました。演奏した LN の種別は `PlayStart.played_ln` と `SeatPlay.played_ln` です。`Status` の値はいまの設定、`PlayOptions` は決定時の予定値、`PlayStart` と `SeatPlay` は適用値です。`SeatPlay.branch` は分岐のハッシュが同じ演奏に同じ番号を付けたもので、同じ `State` か同じ記録の中でだけ比べます。すべて `#[serde(default)]` で読み、`PROTOCOL` は 2 のままです。さらに後で、`PlayOptions.sides` と `PlayStart.sides`（DOUBLE とキーモード変換を当てた後、その演奏で使う側の数。1 = 片側、2 = 1P と 2P の両側、0 = 送られていない）を足しました。`#[serde(default)]` で読み、`PROTOCOL` は 2 のままです。

制限: ホストが確定したものの、`State` も `Settled` もメンバーに届かないまま閉室したときは、メンバーは確定を知らないので、無効（`Disconnected`）になります（ホストだけが確定した内容を出します）。これは通信では解けません。`last_settled` は最新の1件だけです。`State` で解除を知った試行の `Settled` を受け取れないまま、次の試行まで確定して閉室した場合、`Decided` は `history` から引けますが、`Void` は引けないので無効（`Disconnected`）になります（`ReleaseStart` を出した試行も同じで、新しくできた制限ではありません）。ホストは `Settled` を `Beat` ごとに送り直すので、接続が続く限り起きません。`HostLeft`・`HostLost` 以外の理由（自分の退室、`Kicked`、`ResumeRefused`、`RelayError`）では `RoundFinished` を出しません。

### 参加者の識別

席番号は、席に座る端末が替わると別の人を指します。そこで、ホストは試行の開始手順に入る（`Prepare` を決める）時点で、player の席と、その席にいた入室（`membership_id`）の対応を `participants` に記録し、以後は変えません。`AttemptView.participants`（提案・確認の間は空。`Aborting` の間も開始時のまま）、`RoundRecord.participants`、`SettledRecord.participants`、`RoundFinished.participants` に同じ値が載ります。`players` は「いまの player」で、退室や入れ替わりで減りますが、`participants` は開始時の対応で減りません。`AttemptView.picker` は、その試行を提案した席です。`participants` と同じく、試行の間は変わりません。

- 自分の入室は `snapshot().my_membership_id` です（中継が `Welcome.membership_id` で渡した値。`Resume` では変わりません）。
- 「自分がその試行の参加者か」: `participants` に `(my_seat, my_membership_id)` がある。
- 「自分の勝ちか」: 上が真で、`winner == Some(my_seat)`。
- `my_membership_id` が 0、`participants` が空、または `participants` の自席の入室が 0 のときは判定できません（このライブラリが閉室で `RoundFinished` を出すかどうかは、この場合 `Session` が自分で受けた `Prepare` で決めます）。席番号だけで判定するか、勝敗の表示を控えるかは組み込み側で決めます。
- `RoundFinished` は部屋全体に出します。席を引き継いだ端末にも `Settled` は届きますが、その `participants` に自分の入室が無いので、参加していないと分かります。去った席の勝ち（`winner = Some(2)`）が新しい端末の「勝ち」に見えないよう、表示の前に必ずこの判定を通してください。
- 各席の現在の入室を `SeatView` には載せていません（必要になれば `#[serde(default)]` で足せます）。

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
| 演奏中の再接続（席） | 15秒（ちょうど15秒は期限切れ。ホストもメンバーも同じ）。ホストの不在中に終わった切断にも同じ15秒を当てる（中継が `PLAY_RESUME_MS`（15秒）で判定し、`Welcome` の `lapsed_conn` で伝える） |
| ホストの切断 | 15秒未満は通常、15秒以上30秒未満で棄権、30秒で中継が閉室（`HostLost`）。ホストの切断中は期限を止め、復帰時に `resync` ぶんの猶予を置く。解除の前の切断は全員中止 |
| 結果の猶予 | 15秒 |
| ホストの `Beat` | 5秒ごと |

席の保持（30秒）と閉室は中継が決めます。`Session` は自分の回線の時間を数えません。

## 組み込み側との約束

`Hello.protocol` は2です（`SyncDone` と `ActionResult.attempt_id` を前提にするため、1の端末とは組みません）。メンバーは、ホストとの接続が戻るたび（自分の復帰、ホストの復帰）に `Hello` を送り直します。ホストの切断中に入室した端末の最初の `Hello` は届かないためです（送り直さなくても次の `Beat` で送りますが、それまで参加できません）。

`Session` は入出力を持たないので、次の点は組み込み側が守ります。

### 中継との保証

中継はこのリポジトリの [`bmz-arena-relay/`](#中継bmz-arena-relay) にあります。以下の表は、中継と本体を実装するときの前提です。

| 中継が保証すること | `bmz-arena` が保証すること |
| --- | --- |
| 接続ごとに世代 `conn` を発行する（部屋の中で増える一方） | `admit` の照合 |
| 同じ席の新しい接続を受け入れたら、古い接続を切る。古い接続のメッセージは以後配らない | 配られた場合も `conn` の不一致で捨てる |
| 接続中は、送り手ごとの順序を保ち、欠落させない | 取消・中止の確認、結果確定通知の保持 |
| **送信キューの上限超過などで配送を保証できなくなったら、黙って捨てずに、その席の接続を切る**（ほかの席へ `Down`）。席は保持し、その端末は `Resume` で戻れる | 切断・復帰の通知と `Sync` の応答で再同期する |
| 入室・退室・切断・復帰を全員へ通知する。復帰した端末には、各席の `conn` と切断からの経過時間（`down_ms`）を渡す | 席の表を通知だけで更新する |
| 席ごとに `membership_id` を発行する。入室のたびに新しい値で、`Resume` では変わらない。`Joined` と `Welcome` の各席に載せる。**`Welcome` には、その端末自身の `membership_id` も載せる（`Join` と `Resume` の両方。`Resume` では同じ値）** | 復帰した `Welcome` で値が替わっていた席は、`Left` のあとの `Joined` と同じに扱う（旧席は退室、新しい席は何も引き継がない）。試行の開始時の席と入室の対応を記録し、履歴・`last_settled`・`RoundFinished` に載せる |
| 入室ごとに、15秒（`PLAY_RESUME_MS`）以上の切断をした最後の接続世代 `lapsed_conn` を1つだけ持ち、`Welcome` の各席に載せる（復帰した本人の分は載せない）。`Resume` の成功時に、切れていた接続の世代で更新し（15秒未満なら変えない）、入室（席の入れ替わりを含む）のたびに空に戻す。ちょうど15秒は「以上」に入る。まだ終わっていない切断は `down_ms` で伝える | ホストは、`lapsed_conn` が自分の知っていた世代以降なら、棄権として数える。過去の切断の件数に左右されない |
| 配送の打ち切りは、ソケットを閉じるだけでよい（Close Code は任意）。`Resume` の応答は `Welcome { resumed: true }` | 切れた接続は `Input::LinkDown` で受け、`Resume` する |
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

- 入室（`Join`）は組み込み側が行い、`Welcome` を受けてから `Session` を作ります（`SessionConfig.welcome`）。入室を断られたとき（`Closed`）は作りません。`Welcome.membership_id` は `snapshot().my_membership_id` になります（中継が送らないと 0）。
- 再接続は、組み込み側がソケットをつなぎ直し、`Session::resume_request()` を送り、中継の応答（`Welcome` か `Closed`）を `Input::Relay` で渡します。
- `Output::Disconnect` が出たら、接続を切り、`Input::LinkDown` を渡し、上の再接続を行います。
- 再接続を諦めるときは `Input::Relay(FromRelay::Closed { reason: RelayError })` を渡します。
- `Session::is_closed()` は `Closed` を出力した時点で真になります。以降の入力は無視します。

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
| メンバーの切断、15秒以上30秒未満で復帰 | `Down`、`Up` | 未確定の演奏は15秒で棄権。同じ入室のまま部屋には戻れる。受理済みの結果は維持 |
| メンバーの切断、30秒 | `Left` | 席を解放。以後の `Resume` には `Closed { ResumeRefused }` を返す |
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
- **`Sync` と `Beat`**: 通常は呼ぶ必要がありません。ホストは `Beat` で `host_seq` を知らせ、メンバーは自分より新しければ `Sync` を送ります。`Beat` のときにホストは、接続中の各席へ、未受領の `Settled`、未確認の `Abort`、未送の `Prepare`・`Load` を送り直します（保険で、中継が保証を守る限り起きません）。メンバーも `Beat` のときに、ホストへ届いていない報告を送り直します。演奏中は `Started` が届いていないときだけで、結果が無いことを理由に送り直すのは、端末の演奏が終わってからです。`ArenaCommand::Sync` は、画面を開き直したときなどに使えます。`Release` は送り直しません（解除時刻がずれるため）。
- **`Sync` の応答**: 順に、`State`、未受領の通知、名指しされた要求の `ActionResult`（記録から。処理していない要求なら失敗として記録し、あとで届いても処理しません）、最後に `SyncDone { id, host_seq }` です。メンバーは `State` から要求の成否を決めず、`SyncDone` で名指しの要求の答えが無ければ `timeout` で失敗にします。`SyncDone` が `State` より先に届いたときは、同じ期限のうちに `Sync` を2回まで送り直します。
- **`stale_state`**: `expected_revision` が古い操作は `stale_state` で拒否されます。最新の `snapshot()` を取り直してから、同じ操作をもう一度試します。応答（成功も拒否も）の `ActionResult.revision` は、その入力の処理が終わった時点の値なので、そのまま次の操作に使えます。
- **操作の記録と予約**　同じ `request_id` で内容が違う操作は `DuplicateRequest` で断ります。元の操作の答えは変わらず、あとで同じ内容の操作を送ると元の答えが返ります。選曲者は提案または自分の `Ready(true)` の応答待ちに `Cancel { attempt_id: None }` を予約できます。選曲者以外は `Ready(true)` の応答待ちに同じ試行を指定した `Ready(false)` を予約できます。違う試行の `Ready(false)` や、提案の応答待ちの間の `Ready(false)`（まだ試行の番号が無い）は `WrongAttempt` で、応答待ちの準備OKを取り消しません。
- **予約した取消の答え**: 先行する提案が拒否されたときは、取り消すものが無いので成功です。先行する `Ready(true)` は、拒否されても、それ以前の提案や準備OKが残るので、受理でも拒否でも取消をホストへ送り、ホストの答えを返します。拒否のあとに送った取消が `WrongAttempt` のときは、その試行がもう無いので成功にします。試行が `Aborting` の間に届いたときは、直接の `Cancel` と同じ `WrongPhase` です（演奏は始まりません）。先行する要求の成否が分からないとき（切断、期限切れ）は、取消を送らずに失敗を返します。
- **取消・準備撤回ができる範囲**: `Cancel` は `Proposed`・`Confirm`・`Starting` の `Preparing`、`Ready(false)` は `Confirm`・`Starting` の `Preparing` で受け付けます。`Loading`・`Released` では `AlreadyLoading`、`Playing`・`Aborting`・`Finished` では `WrongPhase` です。準備撤回は、選曲者と、その試行の player でない席は `NotAllowed` です。`allowed.cancel`・`allowed.unready` も同じ判定ですが、`Confirm` でまだ準備OKをしていない席の `allowed.unready` は `NotAllowed` にします（取り消すものが無いため。ホストは、届いた場合は何も変えずに受理します）。応答待ちの `Ready(true)` と同じ試行がすでに `Loading` 以降と分かっているときは、予約も受け付けません。提案の応答待ちの間は、旧試行の表示に関係なく取消を予約できます。
- **入室の識別**　中継は `Join` と `Resume` の両方で `Welcome` にその端末自身の `membership_id` を載せます。省略すると `my_membership_id` が 0（不明）となり、同じ席にいた別の人と区別できません。[参加者の識別](#参加者の識別)を参照してください。
- **切断の記録**　中継は `SeatInfo.outages` に代わる `lapsed_conn` を送ります。`outages` だけを受け取った場合も読み取れますが、ホストの不在中に終了した15秒以上の切断を認識できず、その席の結果が届くか期限が来るまで待ちます。
- **結果を失ったゲストの棄権**: ホストが切れている間にゲストの `Result` が失われ（ホストに届かず、ゲストの再送もまだ届かない）、そのゲストが15秒以上切断すると、完走していても棄権として扱われます（既存の設計で、解けません）。
- **ラウンド数の無制限**: `rounds = 0` の部屋の `history` は、新しい100ラウンドだけを残します（有限の上限から無制限へ変えたときは、超えた分をその場でまとめて落とします）。
- **値の範囲**: 受け取った `end_time_us`（6時間まで）、`total_notes`、往復時間（2秒まで）、判定列の番号などは範囲に収めて使います。送る前の NaN と無限大は0にします。
- **版の違うメンバー**: 版が違って `Hello` の `caps` が足りないメンバーは、ホストが提案を拒否します。中継が版を確認して入室を断る方が通信も少なくなります。
- **`Timeouts` の下限**: `Session::new` は `Timeouts::clamped()` を通します。期間は100ミリ秒、`heartbeat` は1秒を下回らず、`ping_count` は10までです。
- **未知の値**: `Phase`、`SeatLink`、`SeatStart`、`PickMode`、`Scene` の未知の値は `Unknown`（`Scene` は `Other`）として読めます。`Phase::Unknown` では、メンバーは部屋を表示するだけで、`Leave` 以外の操作は `WrongPhase` です。`Leave` は、端末に開始処理・演奏・応答待ちが無ければ、`State` の自席が `ready` でもできます。`SeatLink::Unknown` は切断と同じに扱います。

## 中継（bmz-arena-relay）

`bmz-arena-relay/` は、BMZ IR とは別の Cloudflare Worker です。1部屋につき1つの Durable Object（SQLite ストレージ、WebSocket の Hibernation API）で接続を管理します。
第2段階では `wrangler dev` でローカルの1対1を確認し、第3段階で BMZ IR の認証・公開一覧・入室券と連携します。**第3段階までは配備しません。**
起動とテストの手順は [bmz-arena-relay/README.md](../bmz-arena-relay/README.md) にあります。

| ファイル（`src/`） | 内容 |
| --- | --- |
| `index.ts` | 経路の振り分け、公開防止の検査、Durable Object への転送 |
| `room.ts` | Durable Object。WebSocket、保存、alarm と `RoomCore` の橋渡し |
| `core.ts` | 部屋の状態機械。Cloudflare の型に依存せず、時刻を外から受け取る |
| `wire.ts` | `ToRelay` の読み取りと `FromRelay` の組み立て |
| `limits.ts`、`guard.ts` | 大きさ・頻度・時間の定数、認証モードとホスト名の検査 |

### 入口

| 経路 | 内容 |
| --- | --- |
| `POST /rooms` | 本文 `{"capacity":2}`（2〜8）。応答 `{"room_id":"…","host_ticket":"…"}`。`room_id` は英数字8文字 |
| `GET /rooms/{room_id}/ws` | WebSocket。テキストフレーム1つが1メッセージで、最初は `Join` か `Resume` |
| `GET /health` | `{"ok":true,"mode":"…"}` |

- 部屋を作る操作は通信型に無いので、HTTP で行います。ホストは `Join.ticket` に `host_ticket` を入れて席1に入ります。`host_ticket` は入室に使うと失効します。ホストが入るまで、ほかの `Join` は `not_found` です。ホストが60秒以内に入らない部屋は消します。
- ゲストは番号の小さい空席に入ります。`name` は前後の空白を落として32文字に切り、空なら `player{seat}` にします。
- 本体は2秒ごとにテキスト `ping` を送ります。中継の実行環境が Durable Object を起こさずに `pong` を返します。8秒何も受け取らない接続は切断として扱います（5秒ごとの alarm で調べるので、気づくまで最大約13秒です）。

### 転送

中継は `Send` の `body` を、受け取った文字列のまま `Msg` に入れます。`Prepare.bms_random_seed` などの64ビット整数は、JavaScript の数値を通すと値が変わるため、解析した結果は転送に使いません。
`body` は検査だけします。入れ子が100段を超えるもの、JSON として読めないもの、有限でない数や対になっていないサロゲート（キーも含む）があるものは規約違反で、送り手を 4002 で切ります。`type` の重複や項目の不足は見ません（受け手が捨てます）。
このため、`Send` は `serde_json` の出力と同じ形（`{"type":"send","to":…,"body":` で始まり、`body` で終わる）でなければ受け付けません。
`ToRelay`・`FromRelay` の形を変えるときは、`src/wire.ts` と `crates/bmz-arena-proto/tests/fixtures/relay/` も合わせて直します。このフィクスチャは Rust と TypeScript の両方のテストが読みます。

### 上限と Close Code

| 上限 | 値 |
| --- | --- |
| 受信する1フレーム | 1,048,576バイト。転送する `Msg` は `from` と `conn` が付くため、これを数バイトから数十バイト超えることがあります。受け手の上限はこれより大きくします |
| 接続ごとの受信数 | 毎秒120件、瞬間240件 |
| 接続ごとの受信量 | 毎秒512 KiB、瞬間2 MiB |
| 入室前の接続 | 部屋ごとに4本（5本目が来たら、いちばん古いものを 4000 で閉じて受け入れる）。10秒以内に `Join`／`Resume` が無ければ閉じる。10秒を過ぎて届いた要求も受け付けない |
| `Join.name` | 4,096文字（超えたら規約違反） |

部屋番号を知る人が短い間隔で接続し続けると、ほかの端末の入室前の接続が先に閉じられます。この対策は第3段階（入室券）の課題です。

超えた接続は、メッセージを捨てるのではなく切ります。席は30秒保持するので `Resume` で戻れます。
Workers の WebSocket は送信待ちの量を読めないので、送信キューの超過は直接には検知しません。受信の上限と無通信の確認で代え、`send` が例外を投げた宛先は切断として扱います。

保存した時刻が現在より先にある（時計が戻った）場合は、現在の時刻に直します。`ping` に応答した時刻が現在より先にある場合は、その時刻を接続の情報に残して以後は数えず、気づいた時点から無通信の8秒を数え直します。時計が追いついたあとも、中継を作り直したあとも同じです。中継の処理が例外を出したときは、Durable Object を破棄して保存から作り直します。部屋の接続はすべて切れ、各端末は `Resume` で戻ります。

Close Code はログ用で、本体はどれも切断として扱います: 4000 入室の要求が来ない（入室前の上限で閉じた場合も）、4001 新しい接続に置き換えた、4002 規約違反、4008 上限超過、4009 無通信、1000 退室・閉室・入室の拒否。

### 公開の防止

入室券を検証しないので、何も設定しなければ閉じています。

- `ARENA_AUTH_MODE` が `open-local` でなければ、`/health` 以外はすべて503です。`open-local` は `bun run relay:dev` の引数でだけ渡し、ファイルには書きません。
- `open-local` でも、`Host` が `localhost`・`127.0.0.1`・`[::1]` でなければ403です。このため別の PC からはつなげません。
- `Origin` ヘッダーの付いた要求（ブラウザのページからの要求）は、`/health` も含めて403です。
- トンネルやリバースプロキシで外に出さないでください。`Host` を書き換える手段のほか、`wrangler dev` が `MF-Original-URL` ヘッダーで `Host` を置き換えるため（中継のコードには届きません）、この検査では防げません。
- `wrangler.jsonc` は `workers_dev` と `preview_urls` を無効にし、`routes` を持ちません。配備用の script もありません。

## 通信タスク（bmz-arena-client）

`crates/bmz-arena-client` は、1回の入室につき1つの tokio タスクを立てます。タスクは `Session`、WebSocket、時計を持ちます。画面にも `bmz-player` にも依存しません。

### 公開 API

| 型 | 内容 |
| --- | --- |
| `RelayUrl` | 中継の URL。`RelayUrl::parse` は `http://host[:port]` だけを読み、ホストが `localhost`・`127.0.0.1`・`[::1]` でなければ `NotLoopback` を返します |
| `ArenaOptions`、`RoomTarget` | 中継、部屋を作る（`Create { capacity }`）か入る（`Join { room }`）か、表示名、版、ホストになるときの設定と条件 |
| `ArenaHandle::spawn(link_generation, options)` | タスクを始めます。tokio のランタイムの中で呼びます。`spawn_with_ids` は乱数の源を渡すテスト用です |
| `command(ArenaCommand)` | 命令を積みます。`Full` か `Stopped` なら、タスクは使えません。タスクが終わりに入ると（`Closed` のイベントを出す前、入室の失敗を `status()` に出す前から）、`Tick` を含めて `Stopped` を返します。`Tick` は積まずに最新の1件を置き換えます |
| `try_event()` | 進行のイベントを順に1件取り出します |
| `take_display_events()` | `Opponent*` のイベントを取り出します |
| `snapshot()` | 最新の `ArenaSnapshot`。取り出したイベントより古くなることはありません。入室前は `None` です。最初のスナップショットには初回の `poll()` の処理結果が反映されます |
| `status()` | `ArenaStatus`。接続状態 `link` は `Connecting`、`Connected`、`Reconnecting`、`Ended(EndReason)` のいずれかです |
| `stalled_for()`、`is_running()` | タスクが最後にループを回ってからの時間（何も無くても1秒ごとに回ります）と、動いているか |
| `shutdown(limit)` | ハンドルを捨て、席を返し終えるのを `limit` まで待ちます。超えたらタスクを打ち切ります。アプリの終了用です |

どの呼び出しもネットワークを待ちません。`StateChanged` は積みません（`snapshot()` で代えます）。`ClientEvent` には `link_generation` が付きます。

タスクは、切断や復帰をスナップショットに反映してから、対応する `Reconnecting` または `Connected` を公開します。
退室時に `Leave` の送信が失敗しても、席を返すための再接続では新たに `Reconnecting` を公開しません。
`status()` と `snapshot()` は別々に読み取るため、同じ時点の状態を取得できるとは限りません。
復帰時には、`status().link` がまだ `Reconnecting` でも、スナップショットの `reconnecting` がすでに偽になっていることがあります。
入室中の操作可否は `snapshot()` の `allowed` で判断し、操作を送るときは同じスナップショットの `revision` を `expected_revision` に指定します。

入室できなかったときは、イベントは出ず、`status()` が `Ended(Entry(…))` になります（`Unreachable`、`Refused(CloseReason)`、`NoResponse`、`BadResponse`）。入室した後の終わりは、`ArenaEvent::Closed` が出てから `Ended(Closed(…))` になります。自分の退室では、`Closed` の後にその操作の `ActionResult` が出ます。`Closed`（入室の失敗では `Ended`）の前に `Ok` で積んだ命令のうち、まだ処理されていなかったものは捨てます。`Closed` と `Ended` が、応答を待っている操作すべての終わりです。

ハンドルを捨てると、タスクは `Leave` を送って席を返してから終わります。入室の応答を待っている間に捨てた場合も、後から来た `Welcome` に `Leave` を返します。この `Leave` と、`Join` の応答が遅れて取れた席の `Leave` も、確認できなければ同じように `Resume` します。`Welcome` を受け取る前に切れた場合は、席番号もトークンも無いので何もできず、中継が30秒後に席を空けます。接続が切れている間に退室したか捨てた場合は、`Leave` を送るためだけに `Resume` します。`Leave` を送ったあと、中継が閉じるのを2秒以内に確認できない場合も同じです。黙って切れた回線では、書けた `Leave` が届いていないことがあるからです（届いていた場合、中継は `Resume` を断ります）。確認とみなすのは中継の Close フレームで、番号が4000以上のもの（無通信などで中継が接続を手放したとき）は含めません。中継からの `Closed` で終わる場合は `Resume` しません。

### キュー

| キュー | 上限 | あふれたとき |
| --- | --- | --- |
| 命令（本体 → タスク） | 256件 | `command` が `Full` を返す |
| `Tick`（本体 → タスク） | 最新の1件。通常の送信間隔は34ミリ秒以上です。演奏開始・終了時と切断時の扱いは下記のとおりです | あふれない |
| 進行のイベント | 256件（ほかに、満杯に近くても `Closed` とその後の `ActionResult` が入るように2件分） | 捨てずに、`Closed { RelayError }` を最後に積んで退室する（`Ended(EventQueueFull)`） |
| 表示のイベント | 4096件 | 古いものから捨てる |
| ソケットへの書き込み | 512件、4 MiB | 接続を切って `Resume` する |

`Tick` は、`Session` が `PlayStarted` を受け付けた演奏の `play_id` に限って送ります。

- 開始前に受け取った `Tick` は、同じ演奏の `PlayStarted` を受け付けた後に最新の1件を送ります。
- 同じ演奏の `PlayEnd` または `Result` を処理する直前には、34ミリ秒を待たずに保留中の `Tick` を送ります。別の演奏の終了通知では送信を早めません。
- 演奏中の切断では、復帰の `Welcome` を受け取るまでの `Tick` を復帰後に持ち越しません。開始待ちの演奏の `Tick` は残し、復帰後にその演奏の `PlayStarted` を受け付けたら送ります。

### 接続と再接続

- 部屋の作成（`POST /rooms`）と接続は5秒、`Join` と `Resume` の応答は10秒で打ち切ります。`Join` の応答が遅れた場合は、さらに30秒待ち、席が取れたら返します。`POST /rooms` はシステムのプロキシを使わず、リダイレクトに従いません。応答が 16 KiB を超えたら読むのをやめて `BadResponse` にします。`localhost` の WebSocket は IPv4 を先に試し、100ミリ秒で次の番地も試し始めます。
- 2秒ごとに `ping` を送ります。4秒間ソケットに1バイトも届かない（下の大きいフレームの扱いを参照）、1つのメッセージ（Text か Binary）が22秒たっても届き終わらない（途中の制御フレームでは数え直しません）、フレームの封筒が読めない、バイナリが来る、書き込みのキューがあふれる、`Session` が `Disconnect` を出す、のどれかで接続を切ります。
- 封筒が読めて `body` だけが読めない `Msg` は、その1件を捨てて記録し、切りません。
- タスクが予定より0.5秒以上遅れて動いたとき（スリープ、デバッガなど）は、すぐには切らず、`ping` を送って無受信の時間を数え直します。数え直しは、次に何かが届くまで1回だけです。止まることを繰り返しても、切れた接続は残りません。
- 切れたら0.5秒後、1秒後、以後2秒おきに `Resume` を試し、35秒で `Closed { RelayError }` にします。応答は、`resumed` が真で席番号が自分と一致する `Welcome` だけを受け入れ、ほかは失敗した試行として扱います。
- 書き込みは別のタスクなので、大きいフレームを書いている間も受信と期限の処理は進みます。
- フレームには再開用のトークンと `host_ticket` が入るので、ログに出しません。`tungstenite` の `trace` ログはフレームの中身を出すので、有効にしないでください。

**大きいフレーム**: 90万バイト近い `PlayStart` は、遅い回線では通し終えるのに何秒もかかり、その間はフレームが1つも完成せず、`pong` も返りません。このため生存の判定はバイトで見ます。ソケットに何か届いていれば生きています。64 KiB 以上のフレームを書いている間は、ソケットがその続きを受け取っていれば生きています（小さい `ping` が OS のバッファに入っただけでは数えません）。どちらも止まれば、今までどおり4秒で切ります。少しずつ届くだけで何も完成しない接続は、22秒（中継の最大フレーム 1 MiB を約 48 KiB/s で受ける時間）で切ります。送信バッファは 64 KiB にしています。

**支えられる回線の速度**（約89万バイトの `PlayStart` を手元の中継へ、帯域を絞って送った実測）:

| 向き | 通った | 切れた（そのラウンドは無効） | 制限しているもの |
| --- | --- | --- | --- |
| 上り | 1000, 300, 200, 150, 125, 110, 100 kB/s | 90, 80, 70, 60 kB/s | 中継の8秒の無通信（完成したフレームだけを数える） |
| 下り | 300, 200, 150, 100, 60, 50, 45 kB/s | 35 kB/s | 上の22秒の上限 |

上りは約110 kB/s を下回ると、中継の掃除の時機によって切れることがあります。また、`PlayStart` の送信中にホストの `Beat` が届くと、`bmz-arena` はまだ受け取られていないとみなして同じ `PlayStart` をもう一度送ります。`Beat` 1回ごとに1通増えるので、遅い上りでは送信量が2倍以上になります。これより遅い上りに対応するには、中継、通信型、`bmz-arena` のいずれかの変更が要ります。

## テスト

```sh
cargo test -p bmz-arena-proto -p bmz-arena -p bmz-arena-client --locked
bun run test:relay
cargo test -p bmz-arena --locked --test fuzz -- --ignored   # 長時間（各条件1万通り。FUZZ_SEEDS で件数）
```

- `tests/regressions.rs`: 作り直しの前に壊れていた事例の再現（①〜⑥、その他、補足）。
- `tests/trial_stall.rs`: 開始の拒否が相手に伝わらず両端末が演奏中に残った事例の再現。拒否から34秒後に予約、開始待機、結果待ちが残らないことを確認します。
- `tests/settled.rs`: 結果の確定通知の保持、受領確認、二重表示の防止。
- 第4回レビューの回帰テスト（`f1_`〜`f7_`）:
  - `f1_`（閉室時に確定を保つ）: `tests/host_gone.rs`
  - `f2_`（去った席の勝ちを足さない）: `tests/restart.rs`
  - `f3_`（拒否した提案で集計を保つ）、`f5_`（相手のランプの順）: `tests/outcomes.rs`
  - `f4_`（過去の切断の件数に依らない棄権）: `tests/reconnect.rs`。通信型は `bmz-arena-proto/tests/relay.rs`
  - `f6_`（表示も同じ検査）: `tests/values.rs`、`result_fits` の単体テストは `src/session/decide.rs`
  - `f7_`（応答の `revision`）: `tests/cancel_races.rs`。`Net` が全応答の `revision` を `Session::revision()` と照合します
- 第5回レビューの回帰テスト（`gm_`、`g2_`〜`g7_`）:
  - `gm_`（入室者の識別）: `tests/restart.rs`、`tests/host_gone.rs`、`src/session/tests.rs`。通信型は `bmz-arena-proto/tests/messages.rs`、`relay.rs`
  - `g2_`（古い試行の準備取消）、`g7_`（要求番号の衝突）: `tests/cancel_races.rs`
  - `g3_`（解除を知った試行の保持）: `tests/host_gone.rs`
  - `g4_`（棄権した演奏の結果を送り直さない）、`g5_`（開始できなかった端末のランプ。現在の動作を固定）: `tests/outcomes.rs`
  - `g6_`（CONSTANT の型）: `bmz-arena-proto/tests/rules.rs`、`tests/rules.rs`
- 第6回レビューの回帰テスト（`h1_`〜`h5_`）: `tests/review6.rs`
  - `h1_`（解除の `State` の直前に切れた端末の閉室）、`h2_`（無効試合のあとのホスト固定）、`h3_`（席を引き継いだ端末に旧端末のラウンドを出さない）、`h4_`（同じ演奏の2件目の結果）、`h5_`（`Aborting` の `participants`）
- 第7回レビューの回帰テスト（`i1_`〜`i5_`）: `tests/review7.rs`
- 第8回レビューの回帰テスト（`j1_`〜`j5_`）: `tests/review8.rs`。`j1_`（ゲストが選んだラウンドのあとはホスト）、`j2_`（ホスト固定の往復）、`j3_`（無効試合と未消費の選曲権）、`j4_`（3席の順番）、`j5_`（現状を固定する比較）
- 第10回レビューの回帰テスト（`l1_`〜`l5_`）: `tests/review10.rs`。`l1_`（拒否された準備OKのあとの予約した取消）、`l2_`（取消・準備撤回の表示と答えの一致、未知のフェーズ）、`l3_`（別の試行の応答で予約の期限を延ばさない）、`l4_`（`Started` の再送）、`l5_`（3席で最後の未準備者が抜けたときの開始）
- `bmz-arena-client` の `src/tests/`: 偽の中継（loopback の実ソケット）に対する通信タスクのテスト。時間の定数は crate の中のテストからだけ短くできます。tokio の時刻の停止は、実ソケットの待ちと合わせると期限が先に進むので使いません。
- `bmz-arena-client/tests/relay_e2e.rs`: 起動した中継に、通信タスク2つと `tests/common/sim.rs` の模擬の本体をつなぎます。既定では実行しません。中継の時間は本番の値なので、並べて実行して40秒ほどかかります。1件ずつだと4分ほどです。

  ```sh
  bun run relay:dev   # 別の端末で
  BMZ_ARENA_RELAY_URL=http://127.0.0.1:8787 cargo test -p bmz-arena-client --locked --test relay_e2e -- --ignored --test-threads 16
  ```
- `bmz-arena-relay/tests/`: 中継の状態遷移と期限（偽の時計）、封筒の読み取り、公開防止、フィクスチャ。`e2e.test.ts` は `ARENA_RELAY_E2E=1` のときだけ `wrangler dev` を起動します。
- `tests/fuzz.rs`: 中継の模型に、ランダムな操作と配送の異常をかけます。条件は、保証どおりの配送、保証どおり＋`Sync`、配送の打ち切り、メンバーの再起動、ホストの終了、保証の外（欠落・重複）、保証の外（順序の入れ替え）です。60秒の操作のあと、回線を戻して、待ち残りが無いこと、部屋の一致、閉室・退室していない全席で試行ごとに `RoundFinished` がちょうど1回で内容（結果と `participants` を含む）が一致すること、次のラウンドが終わること、中継が閉室したときだけ閉じることを確かめます。保証どおりの4条件では `Output::Disconnect` が0件であることも確かめます。
- `src/session/` の単体テスト: `decide`（判定表の各行と順序に依らないこと）、`RoomState` の生成、期限の解放、`admit`。
