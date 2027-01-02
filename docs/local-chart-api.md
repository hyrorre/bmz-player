# ローカル連携 API

外部ツールから、選曲画面でカーソルが合っている譜面を取得したり、既知の SHA-256 で
ライブラリを照会したりできます。別途有効にすると、通常プレイの進行状況と結果も受け取れます。
照会と通知は読み取り専用です。信頼できる起動ツールに限り、登録済みの単曲の選択と開始制御を
追加で許可できます。
選曲画面に一時的な仮想フォルダーを追加し、操作を受け取る機能も個別に有効にできます。

## 接続手順

通常起動時は無効です。信頼できる起動ツールから利用してください。

1. 起動ツールは IPv4 ループバックだけで TCP の空きポートを確保し、接続を待ち受けます。
2. 起動ごとに暗号学的に安全な乱数で 32 バイトのトークンを生成し、16 進数 64 桁に変換します。
3. 起動ツールから BMZ Player を子プロセスとして起動し、そのプロセスにだけ環境変数 `BMZ_COMPANION_V1=<ポート番号>:<トークン>` を渡します。
4. BMZ Player が同じ端末の指定ポートに接続し、最初の 1 行として次の形式の `hello` を送ります。

```json
{"event":"hello","version":1,"token":"<起動時のトークン>","commands":["selected","lookup"]}
```

起動ツールは `version` と `token` を確認してから要求を送ってください。トークンは起動ツールが
接続元を照合するためのものです。BMZ Player 側で接続先を認証する機能はありません。
トークンはログに残さず、環境変数をシステム全体に設定しないでください。

この API では BMZ Player 側に待ち受けポートを設けません。接続先にホスト名やアドレスは指定できません。
ポート番号は 1～65535 の 10 進整数です。設定が不正な場合や Viewer として起動した場合は接続しません。
接続に失敗した場合や切断後もプレイヤーは動作を続けます。自動再接続は行いません。

## 要求と応答

UTF-8 の JSON Lines を使用します。1 行に 1 件の JSON オブジェクトを記述し、末尾に LF を付けます。
`id` は起動ツールが付ける符号なし 64 ビット整数です。各要求には下記の項目だけを指定してください。
起動ツールは応答を受け取ってから次の要求を送ることを推奨します。複数の要求をまとめて送った場合も、
受信順に 1 件ずつ処理します。通常の要求は、種類を問わず処理開始の間隔を 50 ミリ秒以上空けます。
開始制御を有効にした接続では、形式と値が正しい `release` と `cancel` に限り、
それぞれ同じコマンドの間でだけ 50 ミリ秒の間隔を空けます。予約番号を変えてもこの間隔は変わりません。

```json
{"cmd":"selected","id":1}
{"cmd":"lookup","id":2,"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}
```

- `selected` はウィンドウスレッドで要求を受け取った時点の選曲行を参照します。応答を待つ間に
  カーソルが移動することがあります。選曲が変わっても自動通知はしません。
- `lookup` は選曲位置を変更せず、指定された SHA-256 を照会します。大文字・小文字のどちらも受け付けます。
  演奏中も利用できます。

成功時はどちらも同じ形式で応答します。`sha256` は小文字、`title` は先頭 512 文字まで、
`length_ms` はミリ秒単位の長さです。BMS 譜面に `#RANDOM`、`#SWITCH`、`#SETRANDOM`、
`#SETSWITCH` のいずれかが含まれている場合、`has_bms_random` は `true` になります。
この値はプレイヤーが選んだ配置オプションを表すものではありません。

```json
{"event":"chart","id":2,"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","title":"Example","length_ms":90000,"has_bms_random":false}
```

照会にはライブラリに登録済みのハッシュとメタデータを使用し、読み取り可能な譜面があるかを確認します。
ファイルの再ハッシュやライブラリの更新は行いません。スキャン後にファイルを差し替えた場合は再スキャンしてください。

## 非公開の譜面とエラー

譜面照会の応答にはファイルパス、アカウント情報、スコアを含めません。任意のパスの指定や一覧の取得もできません。
IR 送信除外の判定には保存済みの設定と本体で適用中の設定の両方を使います。どちらかの設定で
除外対象となるフォルダーに同一譜面のコピーが登録されている場合は、他のフォルダーに
公開可能なコピーがあっても両方の照会で `missing` を返します。

```json
{"event":"error","id":1,"code":"missing"}
```

| `code` | 条件 |
| --- | --- |
| `missing` | フォルダー、未所持の難易度表項目、未登録・読み取り不能・除外対象の譜面、設定や DB の読み取り失敗など |
| `busy` | 起動処理中、プロファイル切り替え中、選曲画面から一時的に Viewer を開いている間、終了処理中など。`selected` では演奏中、選曲リストの切り替え中、検索入力中なども該当。仮想フォルダーの編集ではウィンドウスレッドの受け付け待ちが時間切れになった場合 |
| `invalid` | SHA-256 が 16 進数 64 桁ではない場合や、`delay_ms` が 32 ビット符号なし整数の範囲内で 10,000 を超えた場合は要求の `id` を返す。未対応のコマンド、余分な項目、型の不一致、JSON の構文エラーなどは `id: null` を返す |
| `stale` | 開始制御で古い予約番号を使った場合や、許可・取り消しができる段階を外れた場合。仮想フォルダーの二重登録や、未登録のフォルダーの更新・解除 |
| `limit` | 登録できる仮想フォルダーの上限を超えた場合 |

LF を含めて 1 行 8,192 バイトまで受け付けます。上限までに LF が届かなかった場合は応答せずに切断します。
接続・送信は各3秒、譜面照会と開始制御の応答待ちは1件10秒までです。これらの時間切れで接続を閉じます。
仮想フォルダーの登録・更新・解除を3秒以内に受け付けられない場合は、接続を保ったまま `busy` を返します。
切断後も実行中のファイル読み取りが続くことがありますが、BMZ Player の終了時にはその完了を待ちません。
要求待ちに時間制限はありません。

## 演奏通知（任意）

スコアを共有する場合に限り、起動ツールから子プロセスに `BMZ_COMPANION_V1` と併せて
`BMZ_COMPANION_PLAYBACK=1` を渡してください。通知だけを有効にしても接続しません。
未指定の場合や値が `1` 以外の場合は、演奏通知を送りません。

演奏通知を有効にすると `hello.events` に `ready`、`started`、`progress`、`finished`、`aborted` が加わります。
仮想フォルダーだけを有効にした場合も `events` があるため、使いたい通知の名前を確認してください。
追加の要求は不要です。起動ツールは接続中、要求の有無にかかわらず読み取りを続けてください。
通知は照会の応答の間にも届きます。照会の応答には `id`、演奏通知には `play_id` が付きます。

```json
{"event":"hello","version":1,"token":"<起動時のトークン>","commands":["selected","lookup"],"events":["ready","started","progress","finished","aborted"]}
{"event":"ready","play_id":1,"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","length_ms":10000,"rule_mode":"Beatoraja"}
{"event":"started","play_id":1}
{"event":"progress","play_id":1,"time_ms":2500,"ex_score":4,"combo":2}
{"event":"finished","play_id":1,"rule_mode":"Beatoraja","reason":"finished","ex_score":34,"max_combo":17,"bp":0,"counts":[17,0,0,0,0,0],"clear":10}
```

### 通知の順序と各項目

`play_id` は接続内で 1 回の演奏を識別する整数です。同じ譜面のリトライでも新しい番号を使います。

| `event` | 送信のタイミングと内容 |
| --- | --- |
| `ready` | READY の準備ができ、共有可能と確認できた時点。`sha256`、今回の譜面の長さ `length_ms`、判定ルール `rule_mode` を通知。外部からの開始要求では、この後に開始許可を待つ |
| `started` | 譜面時刻が 0 以上になったことを確認した時点 |
| `progress` | 演奏中の譜面時刻 `time_ms`、EX SCORE `ex_score`、現在のコンボ `combo`。実時間で最大 20 回/秒 |
| `finished` | 演奏終了時の確定結果。`reason` は通常終了で `finished`、ゲージ切れなどによる途中終了で `failed`。クリアの有無は `clear` を参照 |
| `aborted` | 開始前の取り消し、手動中断、演奏中のリトライ、数値スコアの保存対象から外れた場合など。例は `{"event":"aborted","play_id":1}`。スコアは含めません |

`ready` と `finished` の `rule_mode` は実際に使った `Beatoraja`、`Lr2Oraja`、`Dx`、`Lr2` のいずれかです。
同じ譜面でも判定ルールによって EX SCORE が変わるため、外部ツールで比較する際は両者のルールを表示し、
異なる場合は参考比較であることを示すことを推奨します。

`finished` は最終 EX SCORE、最大コンボ `max_combo`、記録用の BP `bp`、判定数 `counts`、
クリアランプ `clear`（[ClearType](../crates/bmz-core/src/clear.rs) の値、0～10）を含みます。
`counts` は PGREAT、GREAT、GOOD、BAD、POOR、空 POOR の順で、各判定の FAST と SLOW の合計です。
途中落ちの BP には未処理のノーツも含みます。
`finished` は演奏結果の通知です。スコアの保存は[単曲の保存判定](score-persistence.md#単曲の保存判定)に従います。
例えば LR2 ルールで PGREAT、GREAT、GOOD が 1 つもない場合、演奏が終わっても履歴は増えません。

時刻と長さの単位はミリ秒です。分岐などにより今回の `length_ms` とライブラリの登録値が異なることがあります。
後奏や終了待ちの間は `time_ms` が `length_ms` を超えることがあります。
最後の `progress` から結果を推定せず、`finished` または `aborted` で演奏の終了を判断してください。
開始前の取り消しでは `ready` の直後に `aborted` が届くこともあります。

### 対象と共有範囲

通常の単曲プレイが対象です。Viewer、リプレイ再生、フルオートプレイ、練習、コース、AUTOPLAY BATTLE、G-BATTLE、
スコア保存が無効なプレイは対象外です。キー入力・アカウント情報・ファイルパスは送信しません。

READY の時点で[アシスト](score-persistence.md#アシスト設定の実効レベル)や[配置オプション](score-persistence.md#配置オプション)により
数値スコアを保存できない場合は、クリアランプやプレイ回数を記録しても、演奏通知を一切送らず、
`play_id` も割り当てません。SPIRAL、判定幅を広げる EXPAND JUDGE、LR2 ルールでの CONSTANT などが該当します。
EXPAND JUDGE の全倍率が 100% の場合など、数値スコアを保存できる演奏は通常どおり通知の対象です。

LR2 ルールでは、採点中に CONSTANT をオンにしたり、譜面の分岐で AUTO SCRATCH の対象が現れたりすると、
途中から数値スコアを保存できなくなることがあります。共有確認中なら通知を一切送らず、`play_id` も割り当てません。
すでに `ready` を通知した場合は、変更を反映したフレームから `progress` の更新を止め、
同じ `play_id` で `aborted` を 1 件だけ送り、`finished` は送りません。CONSTANT をオフに戻してもその演奏の通知は再開しません。

スキンや BGA の読み込み、操作待ちが終わると、手元で開始した演奏では READY に入った時点で、
外部ツールが開始を要求した場合は READY のカウントダウンを始める前に、共有可否の確認を開始します。
読み込んだ譜面の実際のパスと、同じ SHA-256 で登録されたすべてのコピーを、本体で適用中の設定と
保存済みの設定の両方で確認します。読み込み後の再スキャンで元のパスと SHA-256 の対応が変わっても、
演奏元が IR 送信除外の対象なら、別のコピーを `lookup` で照会できても演奏通知は届きません。
演奏元が不明な場合や、いずれかのコピーが除外対象の場合は、その回の通知をすべて省略します。
共有確認の途中で再スキャンにより登録されたコピーも確認の対象です。

共有可否の確認には 3 秒の制限があります。外部ツールからの開始要求では、共有が拒否されたり、
期限内に許可を得られなかったりすると、演奏を開始せずに選曲画面に戻ります。

手元で開始した演奏では、確認中も演奏は進みます。外部からの照会に `busy` が返ることがあります。
確認が遅れた場合は `ready` と `started` が続けて届きます。確認中に完走した場合やゲージが切れた場合は、
画面遷移を待たせずに確定結果を保持します。元の期限内に共有が許可されると、
`ready` → `started` → `finished` の順に通知します。終了が確定したフレームで許可を受け取った場合も、
この 3 件だけを送り、`progress` は送りません。

共有確認中に中断を要求した場合は、中断の可否が分かるまで、共有が許可されても通知を保留します。
手動中断が確定した場合は、そのフレームで許可を受け取っても通知を一切送らず、`play_id` も割り当てません。
採点がすでに確定しているなどの理由で中断が認められなかった場合は、元の確認結果を使って通常の通知処理に戻ります。
確認の期限は延長しません。期限内に許可を得られなかった場合は、その演奏の通知を一切送りません。

リトライなどで次の Play 画面に入った時点で、前の演奏の未公開の結果を破棄します。
次の譜面や音源の読み込み中に前の演奏の許可が届いても通知しません。

本体で IR 送信除外の設定を変更した場合も、確認中の結果を破棄し、送信中の演奏通知を打ち切ります。
共有可否の確認後に外部から設定ファイルや DB を書き換えても、変更を常時監視しません。

### 演奏中の負荷と切断

ウィンドウスレッドで既存の演奏スナップショットを参照します。追加の判定処理や入力取得は行いません。
時刻とスコアは描画用の補間前の同じスナップショットから取得します。コンボと最終結果は
実際の判定ルールが反映された本体の値を使います。
公式アリーナと共通の [演奏データ型](../crates/bmz-arena-proto/src/play.rs) を使い、
通知に必要な項目だけを通信タスクで JSON に変換します。

送信待ちのキューは最大 16 件です。未送信の `progress` は演奏ごとに最新の 1 件にまとめ、
混雑時には省略します。開始や終了の通知をキューに追加できない場合や送信がタイムアウトした場合は、
演奏を続けたまま通信を終了します。切断時や本体の終了時には、最後の通知が届かないことがあります。
接続が閉じたら、結果が届いていない演奏の待ち受けを終了してください。

## 譜面の選択と開始制御（任意）

起動ツールが子プロセスに `BMZ_COMPANION_PLAYBACK=1` と `BMZ_COMPANION_CONTROL=1` を
両方指定したときだけ有効です。`hello.commands` に `can_start`、`select`、`play`、`release`、
`cancel` が、`hello.events` に `cancelled` が加わります。照会と通知だけを使う場合は
`BMZ_COMPANION_CONTROL` を指定しないでください。

### 選択と読み込み

次の例では起動ツールから 3 件の要求を順に送り、その都度応答を待ちます。

```json
{"cmd":"can_start","id":10}
{"cmd":"select","id":11,"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}
{"cmd":"play","id":12,"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}
```

- `can_start` は `{"event":"can_start","id":10,"available":true}` の形式で、
  その時点の操作可否を返します。譜面の確認や予約は行いません。通常の単曲プレイを選べる状態で
  使用してください。演奏中、選曲画面の遷移中、設定や検索の操作中、IR 対戦中などは受け付けません。
  FREQ が負のときや CLI で AUTO SCRATCH を指定したときも `available` は `false` です。
- `select` は指定の譜面にカーソルを合わせます。表示中の一覧になければ同じ曲の譜面一覧を
  開きます。実際に選択されたことを確認してから `{"event":"selected","id":11}` を返します。
  一覧の読み込み中に Escape を押すと移動を取り消します。続けて別の曲へ移動しても、
  同じ曲の譜面一覧を閉じると元の一覧とカーソル位置に戻ります。
  読み取り専用の `selected` コマンドはこれまでどおり `chart` を返します。
- `play` には、接続中に増加する正の `id` を指定します。`select` を省略して直接指定することもできます。
  受理時に 1 件分を予約し、非同期の照合後にも開始可否を確認して、通常の Decide と読み込みへ進みます。
  `{"event":"loading","id":12}` は読み込みの開始を表します。すぐに演奏は始まりません。
  照合が失敗した場合や取り消した場合も、次の `play` には新しい番号を使ってください。

[公式アリーナ](arena.md#本体への組み込みbmz-player)に入室を要求してから退室するまで、
再接続中や退室の応答待ちも含めて `can_start` は `false`、`select` と `play` は `busy` です。
照合中に手元で別の譜面を選んだ場合や入室した場合も、元の要求は `busy` で終わります。
アリーナの提案からカーソルを戻している間は、移動が終わるまで待ってください。
部屋と起動ツールで同じ番号を使っても、部屋の演奏を `release` や `cancel` で操作することはできません。

`select` と `play` は `lookup` と同じ非公開設定を適用し、専用ワーカーで実ファイルの SHA-256 を
照合します。書庫内譜面も対象です。同じ SHA-256 のコピーが複数ある場合はカーソル位置の譜面を優先し、
ファイルが差し替わっていれば照合できた別のコピーを選びます。`play` では照合したデータを読み込みに使います。
パス、配置、判定ルール、プレイモードは指定できません。本体のスコア保存と IR 送信の設定が適用されます。
操作が競合した場合は `busy`、利用できない譜面やファイルの差し替えは `missing`、古い予約番号や
不正な順序での許可・取り消しは `stale` を返します。

### 待機、開始許可、取り消し

スキンや BGA の準備、キーを離すまでの待機、共有可否の再確認が終わると、通常の `ready` に
`request_id` と `lead_ms` が加わります。手元で開始したプレイにはこの 2 項目は付きません。
この時点では READY 演出も譜面の時計も開始していません。実際の譜面や設定で演奏通知の条件を
満たさない場合や、共有確認が 3 秒以内に完了しない場合は、`ready` を送らず予約を取り消します。
共有確認の途中で E1 / E2 を押した場合は、キーを離して 1 秒待ってから共有可否を確認し直します。
読み込みの期限は延長しません。

```json
{"event":"ready","request_id":12,"play_id":1,"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","length_ms":10000,"rule_mode":"Beatoraja","lead_ms":1200}
```

`request_id` は `play` の `id` です。演奏通知用の `play_id` とは別に扱います。
`lead_ms` は READY に必要な実時間をミリ秒に切り上げた値です。動く STAGEFILE がある場合は
再生速度 100% でスキンの `playstart` とアニメーション 1 周の長い方を使います。
それ以外は `playstart` を再生速度で割ります。例えば 2,000 ミリ秒で FREQ +12 なら 1,000 ミリ秒です。
複数のプレイヤーを揃える場合は、全員の `lead_ms` を確かめて待ち時間を決めてください。
この例では、次のいずれかを送ります。

```json
{"cmd":"release","id":12,"delay_ms":3000}
{"cmd":"cancel","id":12}
```

- `release` は `ready` の後に 1 回だけ受け付け、`released` と同じ `id` を返します。
  `play` や `lookup` の処理開始から 50 ミリ秒経っていなくても、先の要求が完了していれば処理できます。
  `delay_ms` は本体が開始許可を受理してから譜面時刻 0 までの目安で、0～10,000 の整数です。スキンの READY に必要な
  `lead_ms` を差し引き、この例では約 1,800 ミリ秒待ってから READY に入ります。
  指定時間が短い場合や描画が遅れた場合は、予定時刻までの残り時間で READY を打ち切ります。
  予定時刻を過ぎた場合は譜面時刻 0 から開始し、遅れた分を飛ばしません。
  `ready` の通知後は E1 / E2 を押し続けても開始を遅らせません。実際の開始は `started` で確認してください。
- `cancel` は `loading` の後から本体の音声時計に開始を引き渡す前まで有効です。
  許可後の待機中も、`release` の直後から 50 ミリ秒待たずに取り消せます。
  カウントダウン中は `started` の通知前でも音声時計が
  動き始めている場合があります。その時点から `cancel` には `stale` を返します。
  手元で始めた演奏やリトライも中断できません。
- `loading` から `ready` までは 60 秒、`ready` の通知から許可を待つ時間は 30 秒が上限です。許可後も予定時刻を
  30 秒過ぎると予約を取り消します。切断時は開始前の予約を解除し、開始済みのプレイは続行します。
  制御を有効にした接続では、照会中も切断を検出するために最大 32 行を先読みし、あふれると切断します。
  `release` と `cancel` は処理中の照会や先に届いた要求を追い越しません。
  開始許可や取り消しの直前に照会をまとめて送ると、受理が遅れます。

### 予約が取り消された理由

接続中に `loading` の後で予約が取り消されると、`play` と同じ `id` に対して `cancelled` が 1 件届きます。
たとえば、EXPAND JUDGE の設定により数値スコアを保存できない場合は、`ready` の代わりに次の通知が届きます。

```json
{"event":"cancelled","id":12,"reason":"settings"}
```

| `reason` | 内容 |
| --- | --- |
| `requested` | 起動ツールからの `cancel` を受け付けました。この応答が取り消しの通知を兼ねます。 |
| `user` | プレイヤーが Escape などで選曲画面に戻りました。 |
| `settings` | 演奏設定がスコア保存や演奏通知の条件を満たしていません。 |
| `unavailable` | 読み込んだ譜面が一致しないか、共有できません。除外されたファイルや設定の詳細は返しません。 |
| `load_failed` | 譜面の読み込み、音声の準備、演奏の開始処理に失敗しました。 |
| `timeout` | 読み込み、共有確認、開始許可の待機、許可後の開始処理のいずれかが時間切れになりました。 |
| `busy` | 別の読み込みなどで予約を維持できなくなりました。 |

すでに `ready` が届いている場合は、その `play_id` に対する `aborted` も 1 件届きます。
通知の順序には依存しないでください。`loading` より前の要求の拒否や取り消し済みの番号への操作は、
従来どおり `error` で返します。旧版で `reason` がない場合や未知の値の場合も、予約は取り消し済みとして扱ってください。

## 外部ツールの仮想フォルダー（任意）

起動ツールから子プロセスに `BMZ_COMPANION_V1` と併せて `BMZ_COMPANION_FOLDERS=1` を渡します。
演奏通知や開始制御とは別に有効にできます。通常の選曲方法とスキンをそのまま使えます。
起動ツールは `hello.commands` に以下の3コマンドがあることを確認し、要求への応答以外に
`hello.events` で案内された通知も受け取ってください。
仮想フォルダーだけを有効にした場合の最初の1行を示します。

```json
{"event":"hello","version":1,"token":"<起動時のトークン>","commands":["selected","lookup","folder.register","folder.update","folder.remove"],"events":["folder.opened","folder.closed","folder.selection_changed","folder.activated","folder.error"]}
```

### 登録・更新・解除

```json
{"cmd":"folder.register","id":3,"folder":"practice","title":"Practice","items":[{"type":"browse","item":"pick","title":"Select music"},{"type":"action","item":"clear","title":"Clear"}]}
{"event":"folder.registered","id":3,"folder":"practice","revision":1}
{"cmd":"folder.update","id":4,"folder":"practice","title":"Practice","items":[{"type":"chart","item":"last","title":"Last song","sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"},{"type":"label","item":"hint","title":"One song selected"}]}
{"event":"folder.updated","id":4,"folder":"practice","revision":2}
{"cmd":"folder.remove","id":5,"folder":"practice"}
{"event":"folder.removed","id":5,"folder":"practice","revision":3}
```

登録すると選曲ルートの先頭に `folder` 順で並びます。更新時はタイトルと項目をまとめて置き換えます。
項目は指定した順に表示し、同じ `item` があれば更新後もその行を選択します。
登録・更新・解除の要求が届くと、ウィンドウスレッドを起こします。バックグラウンドで描画を
制限していても、次の描画を待たずに処理します。後から届いた `release` や `cancel` が
処理中の要求を追い越すことはありません。

成功の応答は定義を受け付けたことを示します。メニューを操作できるときは、更新を受け付けた時点で
そのメニューの項目を差し替えます。別の行の `label` が更新され続けても、変わっていない
`action` や `browse` はそのまま決定できます。選択中の行の位置や内容が変わったときは、
新しい行を表示するまで決定を受け付けません。

ウィンドウスレッドへの引き渡しを始めてから3秒以内に受け付けられなかった要求には、
同じ `id` で次のように応答します。登録済みの定義と `revision` は変わりません。
時間切れの要求が後から適用されることはないので、必要であれば同じ接続で再試行してください。
受け付け済みの要求は、先に確定した操作の通知を送った後で本来の結果を返します。

```json
{"event":"error","id":5,"code":"busy"}
```

登録したフォルダーを選曲ルートに表示するときや、解除したフォルダーから移動するときは、
バックグラウンドで一覧を読み直します。読み込みに失敗すると、接続中は1秒以上の間隔を空けて最新の定義で再試行します。
同じ要求を送り直す必要はありません。演奏中に受けた変更は、選曲画面に戻ってから反映します。
別のフォルダーの変更で操作を中断することはありません。

- `browse` で曲を探している間は、更新後も同じ `item` が `browse` なら、開いている場所を保ちます。
  その項目を削除したり種類を変えたりすると、項目の一覧に戻ります。フォルダー自体の解除時は選曲ルートに戻ります。
- 開始制御も有効な場合、`select` が成功すると、選んだ譜面を通常の選曲一覧で表示します。
  `browse` で既に同じ曲にカーソルがある場合も、ツールのフォルダーを閉じます。決定の通知は送りません。
- [アリーナ](arena.md)への入室要求から退室までと、コースの作成中は、ツールのフォルダーを閉じて非表示にします。
  接続中は登録・更新・解除を受け付け、通常の選曲に戻ると最新の定義を表示します。

### 指定できる値

- 1接続に最大8フォルダー、各1〜32項目です。要求はLFを含めて1行8,192バイト以内に収めてください。
- `folder` と `item` は半角英数字と `.`、`_`、`-` からなる1〜64文字です。同じフォルダーで `item` は重複できません。
- `title` は1〜96文字です。空白だけの文字列、制御文字、改行や文字の向きを変える文字
  （U+061C、U+200E、U+200F、U+2028〜U+202E、U+2066〜U+2069）は使えません。
  タイトルは表示用です。パス、スクリプト、任意のキー操作を指定する機能はありません。
- `sha256` は `chart` に限り指定できます。省略する項目には `null` を入れずにキーごと省いてください。
- 登録済みの ID の再登録、未登録の ID の更新や解除には `stale`、フォルダー数の超過には `limit`、
  項目やタイトルの不備には `invalid` を返します。エラー時は以前の定義を維持します。

| `type` | 決定時の動作 |
| --- | --- |
| `action` | 選んだ項目をツールに通知します。操作の意味はツール側で決めます。 |
| `label` | 表示だけに使います。決定しても通知しません。 |
| `browse` | 有効な曲フォルダーを開きます。共有可能な曲を決定すると、その譜面を通知して項目の一覧に戻ります。 |
| `chart` | `sha256` で指定した譜面を照会し、共有可能な場合に通知します。この種類のみ `sha256` が必須で、`title` を省略するとハッシュを表示します。 |

### 操作の通知

```json
{"event":"folder.opened","folder":"practice","item":"pick","revision":1}
{"event":"folder.selection_changed","folder":"practice","item":"pick","revision":1}
{"event":"folder.activated","folder":"practice","item":"pick","revision":1,"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","title":"Example"}
{"event":"folder.selection_changed","folder":"practice","item":"clear","revision":1}
{"event":"folder.activated","folder":"practice","item":"clear","revision":1}
{"event":"folder.closed","folder":"practice","item":"clear","revision":1}
```

`revision` は接続内で登録・更新・解除を受け付けるたびに増える番号です。
操作の通知には対象フォルダーの登録・更新時の番号が付きます。最新の番号を `folder` ごとに記録してください。
別のフォルダーを更新しても、対象フォルダーの番号は変わりません。
通知には要求の `id` がなく、応答を待つ間にも届きます。古い定義の操作は無視してください。
同じフォルダーの更新前に確定した `folder.activated` は、`folder.updated` より先に送ります。
更新後の項目の通知は、`folder.updated` の後に送ります。
開いたとき、選択中の項目や定義が変わったとき、決定したとき、閉じたときに通知します。
選択中のフォルダーを解除した場合も、閉じた通知には最後に表示した定義の番号が付きます。
項目の変化はフレーム単位で確認するため、途中の行が省略されることがあります。

`browse` で通過した曲やディレクトリは通知しません。`browse` と `chart` で決定した譜面は、
通常の照会と同じ条件で IR 送信除外を確認します。共有できない場合は `folder.error` と
`code: "missing"` を、照会中で受け付けられない場合や確認が3秒以内に終わらない場合は
`code: "busy"` を通知します。どちらのエラーにも曲名やハッシュは含めません。

```json
{"event":"folder.error","folder":"practice","item":"pick","revision":1,"code":"missing"}
```

確認中の再決定は無視します。対象のフォルダーを更新した場合や、別の項目や曲に移った場合、
選曲画面を離れた場合などには、確認中の通知を取り消します。元の曲に戻っても、改めて決定が必要です。

フォルダーの操作通知と編集結果は、演奏通知とは別のキューで合わせて最大16件まで送信を待ちます。
満杯になった場合は接続を閉じます。
フォルダーを有効にした場合も、要求の先読みは最大32行です。切断後はフォルダーの操作を受け付けません。
定義はメモリ上にだけ保持し、切断時に破棄します。

## 実装と動作確認

本体内の連携機能からは `app/chart_query.rs` の `Query::execute` を呼び出せます。
ウィンドウスレッドは選曲状態と照会に必要な設定を取得します。DB の照会とファイルの確認には、
必要になった時点で起動する専用のワーカースレッドを使います。処理は同時に 1 件までです。
呼び出し元が応答待ちを打ち切った後も、処理が終わるまでは本体内の別の呼び出し元に `busy` を返します。
TCP 接続と JSON の処理は `app/companion.rs` が担当します。

`app/start_control.rs` はウィンドウスレッドで要求と読み込みの世代を管理します。
アリーナと共通の `ShowChart` で所持譜面を選択し、`play_launch_busy` で読み込みの競合を確認します。
通常の先読みと開始前の破棄処理を使い、`app/start_control/timing.rs` と
`app/play_loop_flow.rs` でアリーナと同じ方法で READY と譜面時刻 0 を決めます。
起動ツールから部屋の通信や乱数の種を指定することはできません。

再スキャン中も判定が食い違わないよう、譜面の候補と、IR 送信除外の判定に使う全コピーの登録パスを
同じ読み取りトランザクションで取得します。登録パスには無効化した曲フォルダー内のコピーも含めます。
ファイルの読み取り待ちで SQLite の WAL チェックポイントを妨げないよう、
読み取りトランザクションを閉じてから IR 送信除外の設定を確認します。除外対象の場合や設定を読み取れない場合は、
譜面ファイルを開いたり書庫の内容を調べたりせずに `missing` を返します。
譜面・書庫の読み取り可否を確認している間に保存済みの除外設定が変わった場合は、応答前に再判定します。

専用ワーカーは同じ読み取り専用接続で、照会の前後に SQLite の `PRAGMA data_version` を比較します。
ライブラリの更新を検出した場合だけ、候補と登録パスをもう一度取得して除外設定を適用します。
読み取りを確認した譜面が候補から外れた場合や、再確認中にライブラリや除外設定が再び変わった場合は、
照会には `missing` を返し、演奏通知は省略します。演奏中のフレームごとの照会は行いません。

```sh
cargo test -p bmz-player --locked --lib -- app::chart_query:: app::companion:: app::playback:: app::start_control:: app::external_folders:: chart_query_snapshot registered_chart_jump kaleid_owned_keys_and_difficulty_jump_respect_the_enabled_library
```

前の演奏の通知がリトライに混じらないこと、入退室との排他、選曲の取り消しも確認できます。
これらのテストはウィンドウイベントループをそれぞれ 1 つ使います。Linux では GPU のオフスクリーン描画が
できる環境で、次のように 1 件ずつ別のプロセスで実行します。

```sh
RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib app::playback::tests::retry:: -- --ignored --test-threads=1
RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib a_room_takes_priority_over_a_pending_request_until_it_is_left -- --ignored --test-threads=1
RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib a_late_list_cannot_move_the_cursor_after_escape_or_disconnect -- --ignored --test-threads=1
RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib selection_moves_to_the_verified_copy_when_the_current_file_was_replaced -- --ignored --test-threads=1
RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib cancelling_a_reservation_reports_only_the_first_cause -- --ignored --test-threads=1
```

次のテストでは、音声出力を開ける環境で EXPAND JUDGE と共有不可の譜面を区別できることを確認します。

```sh
RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib expand_judge_and_private_charts_explain_cancellation_before_ready -- --ignored --test-threads=1
```

仮想フォルダーのテストでは、再描画なしでの登録、項目の更新と選択位置、決定後のカーソル移動、スキンの決定ボタン、
アリーナ入退室時の切り替えを確認します。一覧の反映を遅らせたままメニューを更新して決定できることと、
登録直後に一度だけ DB の読み込みに失敗しても表示が追いつくことも確認します。
各テストに別のウィンドウイベントループを用意します。

```sh
for test in a_folder_edit_reaches_the_window_without_a_redraw \
    menu_edits_preserve_focus_and_do_not_reload_an_unrelated_list \
    continuous_label_updates_allow_confirmation_before_a_slow_refresh_finishes \
    removing_the_selected_tail_cannot_activate_the_unchanged_row_above_it \
    a_late_refresh_cannot_move_the_cursor_off_a_new_menu_entry \
    a_failed_root_refresh_retries_a_registration_without_another_edit \
    a_late_browse_result_cannot_confirm_a_different_cursor_or_leave_the_folder \
    skin_confirmations_leave_the_session_mode_and_play_state_untouched \
    a_room_owns_select_until_leave_and_external_edits_survive
do
    RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib "$test" -- --ignored --test-threads=1 || exit 1
done
```

Unix 環境では、テスト用の `config.toml` を一時的に FIFO に置き換えて照会を待たせる回帰テストも実行します。
書き込み側を開いたまま、別の接続で更新した内容が `PRAGMA wal_checkpoint(PASSIVE)` で書き戻されることと、
照会を実行した子プロセスが終了できることを確認します。

手動で確認する場合は、所持譜面にカーソルを合わせて `selected` を送り、返ってきた `sha256` を
`lookup` に指定します。`id` 以外の応答が一致することを確認してください。フォルダーに戻った後は
`selected` が `missing` になり、同じハッシュの `lookup` は引き続き成功します。

演奏通知の確認には、同じ起動ツールで次の手順を試してください。

1. `BMZ_COMPANION_PLAYBACK` を指定せずに起動し、通常プレイ中も要求への応答以外に行が届かないことを確認します。
2. `BMZ_COMPANION_PLAYBACK=1` を付けて起動し直します。`hello` の `events` を確認し、
   共有可能な単曲を選んで演奏します。`ready` から `finished` までの `play_id` と判定ルールを確認し、
   最終 EX SCORE と最大コンボをリザルトと照合します。
3. 演奏中に `lookup` を送り、進行通知と照会の応答を並行して受け取れることを確認します。
   途中で中断してリトライし、前の演奏の `aborted` に続いて別の `play_id` の `ready` が届くことを確認します。
4. IR 送信除外の曲フォルダーに同一譜面を登録し、別のフォルダーのコピーを演奏しても
   `ready` を含む演奏通知が届かないことを確認します。
5. 譜面の読み込み後、READY に入る前に共有が禁止された場合も、同様に通知が届かないことを確認します。
   例として、フォルダー A と B に同じ譜面を登録し、A から読み込んで E1 を押したまま待ちます。
   A の譜面のタイトルを変更し、`songs load` で再スキャンしてから、テスト用の `config.toml` で
   A を `disable_ir = true` にします。E1 を離して演奏し、元の SHA-256 の照会は成功しても、
   `score_history_ir_privacy` に演奏元 A と `disabled=1` が記録され、演奏通知が 0 件であることを確認します。
6. Unix では、除外対象外で開始から約 1.1 秒でゲージが切れる譜面を HAZARD、GAS OFF で演奏します。
   テスト用の `config.toml` を一時的に FIFO に置き換え、共有確認の読み取りが始まったらパスを
   通常ファイルに戻します。FIFO に同じ設定を書き込んで閉じるまでの時間を変えて比較します。
   0.5 秒と 1.5 秒ではどちらも `finished`（`reason=failed`）まで届き、3 秒を超えると
   演奏通知が 0 件であることを確認します。
7. 同じ方法で共有確認を遅らせ、最初のノーツを叩いた後、まだノーツが残っている間に Esc を押します。
   `stopping active play` のログが出た直後に FIFO の読み取りを再開します。期限切れと区別するため、
   READY から 3 秒以内に共有確認を終えてください。手動中断した演奏の通知が 0 件で、
   次の演奏の `play_id` が飛んでいないことを確認します。
8. 共有できる 7 鍵譜面で SPIRAL を使った場合と、正規配置で EXPAND JUDGE の PGREAT 倍率を
   400% にした場合に、どちらも演奏通知が 0 件であることを確認します。正規配置で全倍率を 100% に戻し、
   演奏通知が届くことと、`finished` の EX SCORE が保存されたスコアと一致することを確認します。

開始制御の確認には `BMZ_COMPANION_PLAYBACK=1` と `BMZ_COMPANION_CONTROL=1` を指定します。

1. 共有できる譜面の SHA-256 を `select` に渡し、`selected` で読み戻します。同じ譜面を
   `play` に渡し、`loading` と `ready` を待ちます。許可を出すまで `started` や `progress` は届きません。
2. `cancel` を送り、`reason` が `requested` の `cancelled` と `aborted` が 1 件ずつ届き、選曲画面へ戻ることを確認します。
   新しい番号で予約し直し、古い番号での `release` と `cancel` が `stale` になることを確認します。
3. 新しい番号で `release` を送って完走し、`ready` と `finished` の判定ルールと `play_id` を照合します。
   開始許可を待つ間や許可後の待機中に切断した場合は選曲画面に戻り、演奏中に切断した場合は続行します。
4. `ready` の後に Escape で戻った場合は `user`、開始許可を送らずに 30 秒待った場合は `timeout` を確認します。
   EXPAND JUDGE の PGREAT 倍率を 400% にした場合は `loading` の後に `settings` が届き、
   `ready` と `aborted` が届かないことを確認します。
