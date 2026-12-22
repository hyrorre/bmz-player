# スコア保存・アシスト・IR送信条件

この文書は、通常プレイ・アシスト・譜面オプション・特殊モードについて、
BMZがクリアランプ、数値ベスト、履歴、リプレイ、IRを更新する条件を整理します。
beatoraja互換を判断するときはこの文書を入口とし、IR固有の詳細は
[BMZ IR](ir.md)と[rianIR互換プロバイダー](rian-ir.md)を参照します。
KaleidBeat拡張の結果の扱いは[KaleidBeat拡張の結果](#kaleidbeat拡張の結果)にまとめています。

レビュー基準日は2026-08-27です。BMZの現行実装と、`.local/beatoraja/`の
参照ソースを静的に比較した結果です。未解決の差は「互換差分」に明記します。

## 曲フォルダでIRを無効にしたプレイ

スコア、ランプ、ベスト、プレイ回数・時間、ゴースト、リプレイは通常のローカル保存条件に従います。
IR禁止で保存した履歴には、譜面の場所と送信禁止を同じ `score.db` の保存トランザクションで記録します。
コースも保護対象を含む回の送信禁止を保持します。backfillは、履歴の禁止と現在の設定の両方を確認します。
操作と旧履歴の判定範囲は[曲フォルダのIR通信設定](ir.md#曲フォルダのir通信設定)を参照してください。

初回起動時に `score.db` v49 と `network.db` v13 へ自動移行します。履歴、ベスト、リプレイへの参照、送信待ちの内容は保持されます。
移行前に戻す場合はアプリを終了し、同時点で取得したプロフィール一式のバックアップを別のデータディレクトリに復元してください。
旧版は新しいフォルダ設定や送信禁止を参照できないため、戻した環境ではIRを無効にしてください。

## リプレイファイル

READYから演奏開始まで押し続けた鍵盤とスクラッチの方向は、リプレイの `ready_holds` に保存します。
再生時は保持状態だけを復元し、押下判定やキー音を発生させません。分岐評価の入力数にも含めません。
この項目がない旧リプレイは開始時の保持なしとして扱います。

[Viewer](viewer.md)で確認した譜面は、クリアランプ、スコア、履歴、プレイ回数・時間を更新せず、
リプレイの自動保存やスロット更新の対象にもなりません。選曲画面からドロップした場合も同じです。

通常の履歴、手動スロット、コースの各ステージ、beatorajaから変換した新規ファイルは
`.bmzreplay` を使います。UTF-8のTOML全体をgzipレベル6で圧縮し、単一memberで保存します。
内部の `version`、`judge_revision`、イベントの時刻・順序などの記録方法は変わりません。
ローカルのファイルサイズと展開後サイズの上限は各256 MiBです。

既存DBのパスはそのまま使い、旧ファイルの自動変換は行いません。
beatorajaの単曲・コースを更新再インポートした場合は、DB更新後に参照がなくなった旧インポートファイルだけを削除します。
`.toml`、IRから取得した `.bin`、`.bmzreplay` は先頭の `1f 8b` でgzipを判別します。
破損、複数member、末尾データがあれば読み込みを中止します。`.brd` は従来のインポートを使います。

```sh
bmz-player "play.bmzreplay"
bmz-player --boot-replay-file "play.bmzreplay"
bmz-player --boot-replay-file "old.toml"
```

選曲画面へのドロップも同じ再生処理を使います。外部ファイルをスロットに登録したり、再生結果をスコアやIRに記録したりすることはありません。
譜面はリプレイ内のSHA-256から検索します。新しいgzipファイルの再生には対応版が必要です。
調査用には次の例で別ファイルへ書き出せます。旧形式のダウンロードでは拡張子が同じでも中身はTOMLです。
署名や再送で使う元ファイルは変更しないでください。

```sh
python -c "import gzip,pathlib; b=pathlib.Path('play.bmzreplay').read_bytes(); open('inspect.toml','xb').write(gzip.decompress(b) if b.startswith(bytes.fromhex('1f8b')) else b)"
```

## MIDI入力の記録

リプレイは判定に渡した論理レーンと入力元 `midi` を保存します。受信ポートの名前やID、チャンネル、ベロシティは記録しません。
機器なしでも再生できます。スコアの機器種別は[IRの入力機器の集計](ir.md)と同じです。
既存の文字列列を使うのでDBの変換は不要ですが、MIDI入力未対応の旧版では `midi` のスコアやリプレイを読み込めません。

## 鍵盤配置の保存と再生

リプレイの `lane_shuffle_pattern` は、配置後のレーンごとに元レーンのIDを保存します。
4K～14Kでは16要素です。24K / 48Kでは、共通のレーンIDを使うため未使用の位置を含む54要素です。
鍵盤1～14はID 1～14、鍵盤15～48はID 16～49です。ホイール上・下は1Pが50・51、2Pが52・53です。
ID 0・15は従来のスクラッチ専用です。

単曲・コースとも、再生時には記録した配置やシード、譜面の分岐を使います。
現在のRandom Trainerの配置や譜面を変更するアシストは適用しません。
アシストのうち、ノートの目印と判定範囲の表示には現在の設定を使います。

24鍵の全配置を24ビットの乱数シードで表すことはできません。
固定配置をコピーして反転したときなどは実際の配置を保存し、その配置を再現できないシードは送信しません。
48Kの片側だけがS-RANDOMなどのノート単位の配置なら、その側は記録したシードと方式で再計算します。
beatorajaのリプレイは片側26列の配置を読み、キーコード0～25と26～51を各側の鍵盤とホイールに変換します。

## 判定リビジョンと処理済み数

判定数・BP・コンボ・ゲージと、消費した採点ノーツ数は別に集計します。
たとえば9Kで同じノーツに非消費BAD、続いてPGREATが出ると、BADとPGREATを各1回、
処理済み数は1件としてghostにPGREATを記録します。FAILED時の保存BPは
ライブBPに総採点ノーツ数と処理済み数の差を加えます。ジャストは保存・IRの判定内訳ではFAST側です。

新規BMZリプレイには `judge_revision = 9` と記録時の実効窓倍率を保存します。
リビジョン9から、beatorajaルールのFiveKeysのEX-HARDと、LR2ゲージ指定時の
HARD・EX-HARDに[0.9.0の減少量](rule.md#beatoraja-1)を使います。
回復量も公式と同じ順に計算し、TOTALを判定数で割ってから単精度に丸めます。
リビジョン8以前（省略を含む）は、回復量の丸め方と減少量の補正を録画時のまま維持します。
通常再生・コース・動画出力・G-BATTLEの相手とも、再生する記録ごとに判定します。
既存のスコアやランプは更新しません。
beatoraja・LR2orajaのリビジョン7では、選択した分岐の最後の有効な判定指定を使い、BMSONの負の判定ランクは `#RANK 2` として扱います。
両ルールのリビジョン6以前のBMZ記録は、分岐の選択や記述順にかかわらず従来の `#DEFEXRANK` 優先と負のBMSON値の100%を維持します。
旧版で有効な指定を取得できなかった記録は、現在の読み込み処理で指定が見つかっても従来の既定値で再生します。
LR2ルールでOpenLR2が読み直すBMSは、記録のリビジョンにかかわらず `#RANK` のみを使います。
リビジョン6ではBMSONの `judge_rank` 0～4を同じ値の `#RANK` として扱います。
リビジョン8では、LR2ルールの動的な `#CONDITIONAL` 譜面の分岐をOpenLR2の時計で読みます。
リビジョン7以前の記録は、通常再生・コース・動画出力・G-BATTLEの相手のどれでも、BMZの時計で読みます。
リビジョン5以前のBMZ記録では従来の百分率（0は100%）を使い、
beatorajaから取り込んだ記録ではリビジョンにかかわらず `#RANK` として扱います。
リビジョン5ではDX POPの早離し幅と押し直し猶予を更新します。
[DX POPの判定窓](rule.md#dx)は記録時のリビジョンに対応する値を使います。
リビジョン4では、次の変更をまとめて適用します。

- HCNとHLNのゲージは入力と譜面の境界時刻で区切って計算し、増減を譜面時刻順に適用します。
- 負の入力補正を使うときは、譜面の種類を問わず見逃しや地雷、長押しのゲージの採点を遅らせます
  （[入力と時計](gameplay-runtime.md#入力と時計)）。通常の入力は補正済み判定時刻だけで再生できます。
- 入力の判定時刻まで既に採点を終えていた場合は、その境界を入力ごとの `applied_after` に保存し、
  再生でも境界の後にその入力を渡します。項目のない旧記録からは、遅れて届いた入力の採点境界を復元できません。
- 分岐評価には `score_position`（採点済み時刻と処理済み入力数）を保存します。本人・対戦相手の再生で、
  その位置まで入力を渡してから記録済みの枝に切り替えます。保存時は評価をまたがない区間ごとに入力を
  到着時刻順に整え、同時刻の順序と `applied_after` を維持します。G-BATTLE 用に対象外レーンを
  除いた場合は、区間の境界に使う入力数も更新します。位置情報のない旧記録では分岐の直前まで採点して再生します。

リビジョン3では、実効HCN本体内の空POOR抑止を本人・対戦相手共通の判定処理で適用します。
リビジョンなしの既存リプレイは0として読み込みます。
既存のスコア・ランプ・履歴値は保存時の値を維持します。旧リプレイの再採点では
現行のノーツ消費・地雷・HCNの空POOR抑止とゲージ計算を使うため、当時の結果と異なる場合があります。
再生結果から過去の記録やIRスコアを更新しません。

全ノーツ処理後の早期退出と手動中断では、終了時刻（`ended_at`）と最後に採点を終えた時刻（`scored_through`）を保存します。
初回の採点前に中断した場合は `scored_through = -1` です。この項目がない旧リプレイは終了時刻まで採点します。
採点の終端が1msの採点間隔の途中にある場合も、その時刻の入力・HCNゲージ・地雷の通過まで反映します。
実プレイは入力オフセットを加えた判定時刻に入力を処理し、リプレイは記録した判定時刻で入力を渡します
（[入力と時計](gameplay-runtime.md#入力と時計)）。終端時刻までに判定時刻を迎えなかった入力は記録しません。

## 用語

- **ランプ更新**: `score_best.clear_type`と対応するgauge情報の更新です。
- **数値更新**: EX score、BP、CB、max combo、判定内訳、ghostなどの更新です。
- **履歴保存**: BMZの`score_history`に1プレイ分を追加します。
- **clear-only**: ランプ、曲別play / clear count、profile全体のplayer statsを
  更新し、数値ベスト・履歴・リプレイ・IRを更新しない保存経路です。
- **実効アシスト**: 設定がONであるだけでなく、その譜面または判定窓に実際の
  効果が発生したアシストです。DXで100%を超えるEXPAND JUDGEは上流の保存条件に従いAssist扱いです。BMZの`AssistRuntime.effective_mask` / `level`に相当します。

## 単曲の保存判定

BMZはプレイ終了時に次の順で保存可否を決めます。

1. full autoplay、replay再生、Practice、key mode変換済みなら、ランプを含めて
   ローカルscoreを保存せず、リプレイとIRも生成しません。
2. 上記に該当せず、実効アシストが`LightAssist`または`Assist`なら、クリア成立時の
   lampを`LightAssistEasy` / `AssistEasy`に制限し、clear-only更新だけを行います。
3. 実効アシストが無ければ、履歴と数値ベストを更新します。自動保存がオンなら
   各スロットの保存条件を評価します。その後、providerと`send_policy`の条件を満たすIR jobをenqueueします。

| プレイ条件 | ランプ・回数・全体統計 | 数値ベスト | 履歴 | replay | BMZ公式IR | rianIR | BMS-IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 通常手動、実効アシストなし | 更新 | 更新 | 保存 | 条件付き保存 | 送信候補 | 送信候補 | 送信候補 |
| 実効`LightAssist` / `Assist` | assist lamp・回数・player statsを更新 | 更新しない | 保存しない | 保存しない | 送信しない | 送信しない | 送信しない |
| full autoplay / `AUTOPLAY BATTLE` | 保存しない | 保存しない | 保存しない | 保存しない | 送信しない | 送信しない | 送信しない |
| replay再生 | 保存しない | 保存しない | 保存しない | 保存しない | 送信しない | 送信しない | 送信しない |
| Practice | 保存しない | 保存しない | 保存しない | 保存しない | 送信しない | 送信しない | 送信しない |
| key mode変換 | 保存しない | 保存しない | 保存しない | 保存しない | 送信しない | 送信しない | 送信しない |
| `BATTLE` / `BATTLE AS` | 専用bucketを更新 | 更新 | 保存 | 条件付き保存 | 送信候補 | 送信しない | 専用bucketへ送信候補 |
| `G-BATTLE` | 元譜面の通常bucketを更新 | 更新 | 保存 | 条件付き保存 | 送信候補 | 送信候補 | 通常bucketへ送信候補 |

アシストを有効にしていても`Failed` / `NoPlay`はassist lampへ昇格しません。

プロファイルの累計プレイ時間には、譜面時刻0から完走または中断までの再生時間を加算します。完走時は譜面の長さ、手動中断・途中FAILED・採点確定前の早期退出では譜面の末尾を上限とした停止時刻を使います。どちらもFREQの再生速度で実時間に換算し、秒未満を切り捨てます。例えば120秒の譜面をFREQ +12（2倍速）で遊ぶと、119秒地点での中断は59秒、完走は60秒です。保存対象の単曲とコース各曲に適用します。

`score.db`の移行50は`score_history`と`course_scores`に`freq_semitones`を追加します。
単曲とコース各曲の履歴には適用したFREQの半音値を保存します。`0`は100%、`7`は150%、旧履歴や倍率不明の取り込みは`NULL`です。
リプレイファイルの保存設定にかかわらず、履歴を作るプレイに適用します。コース総合にはプレイ済みの全曲に共通する値を保存します。
FREQが負のプレイは[設定のFREQ保存条件](settings.md#freq--freq-audio)に従います。

### 日別・通算打鍵数

手動のPlayとPracticeでは、空打ちやスクラッチを含めて、プレイ中に受け付けた押下を1回ずつ数えます。
キーを離したときは加算しません。コースは各曲で集計し、途中終了・リトライ・スコア保存対象外のプレイも含めます。
Autoplayとリプレイ再生では保存分を参照するだけです。自動演奏のレーンやG-BATTLEの相手、Viewerは集計対象外です。

記録先はプロファイルごとの`score.db`です。`key_press_counts`に、端末のローカル日付
（`YYYYMMDD`）とプレイ側（1Pは0、2Pは1）、KEYONと同じレーン番号ごとに押下数を加算します。
譜面やキーモードが変わっても同じ側・番号を合算します。プレイ中に午前0時を過ぎたら、
それ以降の押下を新しい日付に記録します。保存前の押下もスキンの表示に反映します。
曲別のスコア削除、リプレイ保存、IR送信には影響しません。

スコア保存と打鍵数の保存が同時に始まっても、更新前に参照したベストやリプレイスロットが
書き込み中に変わらないよう、更新用のロックを先に取得します。
打鍵数の書き込みに失敗した場合は未保存分を日付ごとに保持し、次の保存時と保存処理の終了時に
再試行します。最終書き込みにも失敗した場合や強制終了した場合、未保存分は残りません。

`score.db`の移行51では、この集計用の空テーブルを追加します。既存のスコアは維持し、
判定数やリプレイから過去の打鍵数を推定しません。ローカルライバルは移行50のままでも参照できます。
旧版へ戻す可能性がある場合は、移行前にBMZを終了してプロファイルをバックアップしてください。
旧版では打鍵数を更新できません。バックアップを戻すと、それ以降のスコアも失われます。

### リプレイの自動保存と手動保存

リプレイを保存できるプレイでは、次のように履歴とスロットを扱います。

- 「自動保存」がオンで、少なくとも1つのスロットが有効なときはプレイ終了時に履歴ファイルを作り、各スロットの自動保存条件を適用します。更新条件を満たすスロットがなくても履歴ファイルは残ります。
- 「自動保存」がオフ、または全スロットが `DISABLED` のときはリザルトで保存要求を受けるまで入力と再生条件をメモリに保持します。要求がなければファイルを作らず、リザルトを離れると破棄します。スキンからの保存イベントも保存要求に含みます。
- 手動保存は指定されたスロットだけを更新します。同じプレイを複数のスロットに保存しても履歴ファイルは1つです。手動保存でプレイ履歴・回数・IR送信ジョブを追加しません。
- [単曲リザルトからの動画出力](video-export.md#単曲リザルトから出力する)は、メモリ上の記録または今回の履歴ファイルを使います。動画出力でリプレイの履歴ファイルやスロットは作成・更新しません。未保存の記録をキューに追加した場合は、リザルトを離れても出力処理が終わるまで保持します。
- コースではプレイした各曲のデータをコース最終リザルトまで保持します。最終リザルトでコースを保存すると、曲間で保存したファイルを再利用し、残りの曲のファイルを作ります。プレイした全曲が揃った場合だけコーススロットを切り替えます。

ファイルの保存に失敗しても、スコア・ランプ・回数は残り、リザルトに通知が出ます。
手動保存では履歴とスロットをまとめて更新します。そのプレイが数値ベストの代表なら、ベストも同じリプレイを参照します。
保存済みのファイルを再利用する前に、プレイ時の内容と一致することを確認します。
失敗時は以前のスロットを保持し、同じリザルトで再試行できます。
旧形式のスロット専用ファイルは、既存の参照から引き続き再生できるよう保持します。

### ASSIST EASYゲージ

ASSIST EASYゲージのみの使用は実効アシスト扱いとせず、通常の数値スコア保存とIR送信の
対象になります。クリアランプは`LightAssistEasy`（L-ASSIST）とします。beatoraja /
LR2oraja Endless Dreamの`ClearType.getClearTypeByGauge(ASSISTEASY)`と同じです。
Gauge Auto Shiftで最終的なクリア判定ゲージがASSIST EASYになった場合も同じ扱いです。

`AssistEasy`（ASSIST）は、EXPAND JUDGEなどの実効Assistを使ったプレイ専用のランプです。
ゲージ選択だけでは付きません。

| 条件 | ランプ | 数値スコア保存 | IR送信 |
| --- | --- | --- | --- |
| ASSIST EASYゲージのみ | `LightAssistEasy` | 可 | 可 |
| GASでASSIST EASYに移行 | `LightAssistEasy` | 可 | 可 |
| BPM GUIDEなどの実効Light Assist | `LightAssistEasy` | 不可（clear-only） | 不可 |
| EXPAND JUDGEなどの実効Assist | `AssistEasy` | 不可（clear-only） | 不可 |

判定の優先順位はbeatoraja互換です。FAILED、実効アシスト、FULL COMBO以上
（`FullCombo` / `Perfect` / `Max`）、ゲージのクリア種別の順に決めます。したがって
ASSIST EASYゲージでもFULL COMBO以上はそのコンボランプになり、実効アシストがあれば
FULL COMBOでも`LightAssistEasy` / `AssistEasy`になります。

ランプの比較順は既存のID順（`AssistEasy = 2` < `LightAssistEasy = 3` < `Easy = 4`）の
ままです。修正前にASSIST EASYゲージで保存された`AssistEasy`ランプは、本来の実効Assist
由来のランプと区別できないため、自動では書き換えません。次にASSIST EASYゲージで
クリアした時点で`LightAssistEasy`へ通常どおり更新されます。

`BATTLE AS`のscratch autoplayは部分autoplayであり、BMZのfull autoplay判定には
なりません。したがって現状は`BattleAutoScratch` bucketへ通常スコアを保存します。
両側のスクラッチは[採点の対象外](#auto-scratchの採点)です。リプレイには人間の入力を
記録し、再生時も両側のスクラッチを採点から外します。

### G-BATTLEのゴースト

`G-BATTLE`はBMZ独自の対戦モードです。相手のリプレイ・ゴースト・AUTOPLAYを表示用に進めます。
スコア、ゴースト、リプレイの保存とIR送信の対象は自分のプレイだけです。

相手一覧の`MYBEST`にリプレイの登録がないときは、`score_best.ghost`と
`best_score_history_id`が指す同じ譜面の代表履歴を照合します。配置・seed・ゲージはこの履歴から読みます。
判定列の値は`0`がPGREAT、`1`がGREAT、`2`がGOOD、`3`がBAD、`4`がPOORです。
判定数が履歴の総ノーツ数と一致し、PGREAT × 2 ＋ GREAT が履歴と自己ベストのEXに一致する場合に使えます。
対戦用の読み込みでは短い列のPOOR補完や長い列の切り詰めを行いません。
通常の自己ベスト比較用の読み込みと保存形式は変わりません。

## アシスト設定の実効レベル

以下はBMZとbeatorajaで一致しています。複数設定が有効な場合は最も強いレベルを
採用し、コースでは全ステージ中の最も強いレベルを使います。

| 設定 | 実効条件 | レベル | 保存結果 |
| --- | --- | --- | --- |
| EXPAND JUDGE | key / scratchのPGREAT・GREAT・GOOD、またはLN marginのいずれかが100%超 | Assist | clear-only |
| CONSTANT (`SCROLL=REMOVE`) | BPM、SCROLL、STOPの変化を実際に除去 | Light Assist | clear-only |
| JUDGE AREA | 表示のみ | なし | 通常保存 |
| LEGACY NOTE (`LONGNOTE=REMOVE`) | LNを実際に通常ノートへ変換 | Assist | clear-only |
| MARK NOTE | 表示のみ | なし | 通常保存 |
| BPM GUIDE | 可変BPM譜面で表示 | Light Assist | clear-only |
| NO MINE (`MINE=REMOVE`) | Mineを実際に除去 | Light Assist | clear-only |
| EXTRA NOTE | BGMノートを実際に可視ノートへ追加 | Assist | clear-only |
| `SCROLL=ADD` | SCROLL変化を追加 | なし | 通常保存 |
| `LONGNOTE=ADD LN` | 通常ノートをLNに変換 | なし | 通常保存 |
| `LONGNOTE=ADD CN/HCN/ALL` | CN / HCNを実際に追加 | Assist | clear-only |
| `MINE=ADD RANDOM/NEAR/BLANK` | Mineを追加 | なし | 通常保存 |
| AUTO SCRATCH | 全譜面オプション適用後、自分側のスクラッチレーンに採点対象ノーツがある | Assist | clear-only |

EXTRA NOTEは[BMZ独自の配置制限](extra-note.md)を使います。DEPTHが正でも追加ゼロなら通常保存・IR候補です。
その場合は履歴のassist maskにもEXTRA NOTE bitを残しません。実際に追加された場合だけ
Assistのclear-only経路を使い、FAILEDを含むランプ・回数を保存します。

AUTO SCRATCHはLR2 / LR2oraja Endless Dreamの同名オプションに合わせます。両者ともスコアを保存せず、
クリアはイージー（Endless DreamはASSIST EASY）扱いにします。リプレイ再生では自動演奏せず、
全体AUTOPLAYではもともと保存しません。DP OPTIONの`BATTLE`と併用した場合は`BATTLE AS`
として専用bucketに通常保存し、アシスト扱いにしない（LR2もD-BATTLE中のAUTO SCRATCHを
イージー扱いにしない）です。CLIの`--auto-scratch on`は従来どおりスコア・リプレイを保存しません。

### AUTO SCRATCHの採点

AUTO SCRATCHとBATTLE ASは、beatoraja / LR2oraja Endless Dreamの`AutoplayModifier`と
同じく、自動演奏するスクラッチレーンのノーツを採点の対象外にします。全譜面オプションを
適用した後に変換するため、配置でスクラッチへ移ったノーツも対象です。
24K / 48Kでは、各側のホイール上・下の両レーンを対象にします。

- 判定・コンボ・EXスコア・ゲージの増減・BP・総ノーツ数に含めません。地雷のダメージもありません。
- キー音は、ノーツの位置でBGMとして鳴らします。見えないノーツはレーンに残します。
- Kaleidのフリーゾーンは区間ごと外します。
- ノーツは表示だけに残し、[非表示の設定](settings.md#auto-scratchのノーツ表示)で隠せます。
  beatorajaはノーツを表示しません。LR2はAUTO用のノーツ画像で表示し、判定しません。

BMZ v0.5.3までにプレイした`BATTLE AS`は、スクラッチをPGREATとして数えています。score DB
migration v41は、これらを履歴に残したまま集計から外します。

- `BattleAutoScratch` bucketのBMZでプレイした履歴を`normal_best_eligible = 0`にします。ベスト・ランプ・
  曲別のプレイ回数とクリア回数・デバイス別ベスト・LR2のクリアしたオプション
  （option 118..149）の集計に使いません。プロファイル全体の統計と日別の統計には残します。
- beatorajaなどから取り込んだBATTLE ASは、残る履歴からベスト・ランプ・曲別回数を再集計します。
  開発版のv40で除外された取り込み履歴も復元します。除外済みの旧BMZ履歴を重複整理で削除した場合、
  プロファイル全体の統計から削除分を引き、曲別回数は維持します。
- ローカルライバルの参照先には現在v50以降が必要です。古い場合はプロファイルの更新を案内します。
- replay slotはリプレイを残し、比較用の値（EX・BP・CB・最大コンボ・ランプ）を空にします。
  slotの規則が無効でなければ、次のプレイで更新されます。
- 旧BMZ履歴はIRの一括送信から外します。network DB migrationは、旧BMZ採点の送信待ち・失敗・
  送信中のBATTLE ASジョブを`ineligible`にします。v11はv9/v10で除外された取り込みジョブを
  送信待ちに戻します。旧BMZ採点のジョブを個別再送しても、送信前に`ineligible`に戻ります。
- BMZ IRに送信済みの旧BMZ採点はbestとランキングから外します。D1 migration 0021は、0020で
  除外された取り込み記録を復元し、有効なBATTLE ASのbestを再構築します
  （[IR](ir.md)の`auto_scratch_scoring`）。BMS-IRに送信済みの記録は変えられません。
- コースの記録（`course_scores`）は変えません。

元に戻す場合は、対象の履歴の`normal_best_eligible`を1へ戻し、ベストを履歴から集計し直します。

重要なのは「設定値」ではなく「実際に効果が出たか」です。たとえば固定BPM譜面の
BPM GUIDE、Mineの無い譜面のNO MINE、100%以下のEXPAND JUDGEはスコアを無効化しません。

## 配置オプション

BMZは`apply_chart_assists`の結果へ、実際に適用された1P/2P配置のアシストレベルを
合成します。次の5種はbeatorajaと同じ`LightAssist`とし、単曲・コースとも共通の
clear-only経路を使います。

| 配置 / DOUBLE | BMZ | beatoraja | 判定 |
| --- | --- | --- | --- |
| NORMAL / MIRROR / RANDOM / R-RANDOM / S-RANDOM | 通常保存・IR候補 | 通常保存・IR候補 | 一致 |
| FLIP | 通常bucketに通常保存・IR候補 | 通常保存・IR候補 | 概ね一致 |
| SPIRAL | Light Assist、clear-only、IRなし | Light Assist、clear-only、IRなし | 一致 |
| H-RANDOM | Light Assist、clear-only、IRなし | Light Assist、clear-only、IRなし | 一致 |
| ALL-SCR | Light Assist、clear-only、IRなし | Light Assist、clear-only、IRなし | 一致 |
| RANDOM-EX | Light Assist、clear-only、IRなし | Light Assist、clear-only、IRなし | 一致 |
| S-RANDOM-EX | Light Assist、clear-only、IRなし | Light Assist、clear-only、IRなし | 一致 |
| F-RANDOM / MF-RANDOM | 通常保存・IR候補 | 同名の直接比較対象なし | BMZ / provider固有方針 |
| BATTLE / BATTLE AS | 専用bucketに通常保存です。BMZ公式IR候補、rianIRは除外 | Light Assist、clear-only、IRなし | **設計差** |

SPIRALなど5種はprovider判定より前に共通の実効アシストで除外されるため、
BMZ公式IR、rianIR、BMS-IRのいずれにもenqueueされません。scratchのないmodeでscratch系配置が
NORMALにfallbackした場合は、適用後の配置を基準にするためLight Assistになりません。

BATTLEはBMZでは`Off` / `Battle` / `BattleAutoScratch`のscore bucketを分離して
ローカル保存する設計です。BMZ公式IRもそのbucketをpayloadに持ちます。rianIRは
BATTLE専用ランキングを持たないためclient側で除外します。BMS-IRは`Battle`と
`BattleAutoScratch`を互いに分離したnative rankingとして保存し、通常bucketへ混ぜません。
この保存・送信の仕様はBMZ独自仕様として維持します。

### H-RANDOMの閾値

H-RANDOM / ALL-SCRの鍵盤は、同じレーンの直前ノーツから閾値以内の間隔にならないよう配置します。
閾値はbeatorajaの既定`hranThresholdBPM = 120`を`ceil(15000 / BPM)`で換算した125msです。
境界と等しい間隔も避けます。7K→6K変換のスクラッチ・KEY4の移動先、7K→8K変換のスクラッチの移動先と、
7K→9K変換のスクラッチ振り分けも同じ閾値を使います。

新しいプレイは閾値をreplayへ記録します。閾値の記録が無い過去のreplayでは、
当時の配置を再現するため、H-RANDOM / ALL-SCRは100ms、7K→9Kは125msのまま扱います。
beatorajaのreplay取込は`config_player.json`の`hranThresholdBPM`から閾値を求め、
見つからなければ125msを記録します。
同じ `.brd` でも、取り込み時の入力機器（CLIでは指定なしがキーボード、`--controller` がコントローラー、`--midi` がMIDI）または換算後の閾値を変更すると、単曲・コースとも再変換します。

### 判定アルゴリズムと入力時刻

BMZで保存するリプレイに、プレイ時の判定アルゴリズムを記録します。beatorajaの単曲・コースの
`.brd`では、曲ごとに`judgeAlgorithm`を優先し、省略または未知の名前なら旧形式の
`config.judgetype`を調べます。`config`内の省略はbeatoraja既定の`Combo`です。
どちらからも判別できない場合は再生時のプロフィール設定を使います。

beatoraja 0.9.0の実効採点ルールは`primaryScoringRuleId`です。`beatoraja`の明記がある録画は
変換済みファイルを直接開く場合も再生中だけこのルールを使い、プロフィールや手動の再挑戦には反映しません。
要求した`requestedPrimaryScoringRuleId`が別ルールでも、実際に標準ルールで遊んだ記録は取り込めます。
旧形式で実効ルールの記録がない場合は従来の選択方法を維持します。
実効ルールが別の値、`scoringRuleVersion`が1以外、または`scoringFrameUs`が0以外の録画は
未対応として報告し、既存スロットを残します。版とフレーム間隔の省略値はそれぞれ1と0です。

単曲のリプレイを直接開いたときと動画出力時は、記録された `ln_policy` でLNの種別を復元します。
記録のない旧形式ではプロフィールの設定を使います。コースではコース全体の区分と各曲の制約を維持します。
リプレイのリザルトから同じ配置で手動再挑戦するときは、配置と譜面の分岐を引き継ぎ、
現在のルールとLN設定で譜面を読み直します。履歴・自己ベスト・手動保存スロットには実際に判定したルールを使います。

`scoringSettings`がある場合は、[判定窓とLNの解放猶予](rule.md#判定アルゴリズム)の実効倍率を
`judge_window_rates`に記録します。`customJudge`が無効または省略なら100%です。
有効で鍵盤・スクラッチのいずれかの判定幅またはLN解放猶予が100%を超えると、クリア時のランプはASSIST EASYです。
この判定はコースの判定制限やスクラッチ判定幅の読替えの前に行い、再生中だけ適用します。
以前の変換でこの情報が失われた場合は、元の `.brd` を再インポートすると復元できます。
設定自体がない録画は従来どおり倍率を記録しません。判定仕様の世代は、`judgeAlgorithm`、
`scoringSettings`、`primaryScoringRuleId`、`keyModeConvert`など0.9.0で追加された情報があれば
変換時の`REPLAY_JUDGE_REVISION`、旧形式は0です。`doubleoption`や`sevenToNinePattern`だけでは
新形式とみなしません。

beatorajaの入力時刻は先頭ノーツを1秒まで繰り下げる余白を除いて記録されています。
インポート済みリプレイの再生・動画出力では、再生対象の譜面に適用した余白を入力時刻にも足します。

#### 既存リプレイの更新と旧版での再生

修正前に取り込んだ単曲・コースのリプレイは、元の`.brd`を再インポートすると更新されます。
0.9.0の情報を含む録画は、同じファイルでも採点条件を一度だけ再変換します。
旧形式の変換済みファイルは、判定設定の対応だけを理由に書き直しません。
更新した件数は「置換」に数えられます。上書きを指定していない場合は、BMZで保存したスロットを保護します。
コースは取り込んだ全ステージを保存してからスロットを切り替えます。途中で変換や保存に失敗した場合は、以前のコースリプレイを再生できます。

修正前のBMZは、リプレイに記録した判定アルゴリズムの代わりにプロフィール設定を使います。
また、インポートしたリプレイは、先頭余白がある譜面で入力がその分早く再生されます。

### ゲージと自動移行

リプレイ形式v9から、プレイ開始時に選んだゲージ（`gauge_type`）、ゲージ自動移行の方式
（`gauge_auto_shift`）と移行の下限（`bottom_shiftable_gauge`）を保存します。
単曲・コースの再生と動画出力は、選曲画面とプロフィールの現在の設定ではなく、この記録を使います。
記録後に設定を変えても、記録時と同じゲージで始め、同じ方式・下限で移行します。

v6〜v8の`gauge_type`は、開始時ではなく結果のゲージです。自動移行がなければ両者は同じです。
v8以前には自動移行の記録がないため、再生時の設定を使い、記録のない値を推測しません。
保存形式の `version` と判定仕様の `judge_revision` は独立しています。
自動保存を無効にしてリザルトから手動で保存した場合も、開始時のゲージ、自動移行と
READY 中から押し続けた入力を記録します。旧版では新しい形式の読み込みを拒否する場合があります。

beatorajaからの取込では、上流`0def25a`以降の`.brd`が持つ`scoringSettings`の
`gaugeAutoShift`と`bottomShiftableGauge`を記録します。libGDXが省略した既定値は「なし」と
ASSIST EASYです。`scoringSettings`がない`.brd`と範囲外の値は、v8以前と同じく再生時の設定を使います。
以前に取り込んだ単曲・コースは、同じ `.brd` を再インポートすると一度だけ再変換します。
BMZ で保存したスロットの上書き保護は維持します。元の `.brd` と既存 DB の構造は変更しません。
IR対戦の相手のゲージは、リプレイの記録ではなく従来どおりIRが返したゲージ種別で決めます。

## Key mode 変換

BMZは`SpToDp`、`SevenToSix`、試験的な`SevenToEight`を`score_save_disabled`とし、
ランプ・回数を含めて何も保存しません。`SevenToNine`は`seven_to_nine_rule_mode`で規則を選びます。

- `7K`（既定）: 表示と入力は9Kへ変換するが、判定窓・ゲージ・スコアidentityは元の
  7Kを使います。通常7Kとしてランプ・スコア・replayを保存し、IR送信候補にできます。
  replayの入力レーンも通常7K形式で保存し、再生時は現在の7K→9K設定へ投影します。
- `9K`: 9Kの判定窓・ゲージを使い、ランプ・回数・スコア・replay・IRをすべて
  保存しません。Light Assistのclear-only保存にはしません。

BMZで保存したリプレイの再生時は、リプレイを保存しない`SpToDp`、`SevenToSix`、`SevenToEight`、9K規則の`SevenToNine`を
無効化します。7K規則の`SevenToNine`だけは変換を維持し、通常7K形式で保存された入力を
現在の7K→9K設定へ投影します。BMZで記録する入力は7K形式なので、変換の設定は記録しません。

beatorajaの7K→9K `ModeModifier`はLight Assistであり、数値・replay・IRは更新しないが
`LightAssistEasy`ランプとplay / clear countは更新します。BMZの`9K`規則はそれより
厳しい完全非保存、`7K`規則は元譜面のルールとidentityを維持するBMZ独自仕様です。

### beatorajaのキー数変換を記録したリプレイ

変換済みの7K→9KとDOUBLE MIRRORは、リプレイ再生中に限りbeatorajaの判定ルールを使います。
ほかのルールでファイルを直接開いても、譜面の読み込み、スキンへ渡すルールと判定を揃えます。
プロファイルの設定は維持し、手動の再挑戦では選択中のルールを使います。
コースの同一配置リトライで1曲でも配置前に皿を自動化したDOUBLE MIRROR AUTOがあれば、
通常のBATTLE ASとは配置条件が異なるため、コース全体が保存対象外になります。

beatoraja 0.9.0の単曲・コースの`.brd`は、曲ごとに`keyModeConvert`を読みます。
`0`（変換なし）を含め、明示された変換を優先します。省略または`-1`の旧形式では、
`doubleoption`が2 / 3ならDOUBLE MIRRORの手動 / AUTO、次に`sevenToNinePattern`が
正なら7K→9K、それ以外は変換なしです。変換対象外の譜面では元のキー数を使います。
DPでの`doubleoption = 1`はFLIPです。

| `keyModeConvert` | 元の譜面 | 取り込みと再生 |
|---|---|---|
| 1 | 7K | 元の7Kに配置を適用してから9Kに変換します。記録済みの9ボタン入力を9Kで判定します。 |
| 2 | 5K / 7K / 24K | DOUBLE MIRRORで10K / 14K / 48Kに複製し、左右の配置を個別に適用します。`doubleMirrorScratch`が1なら配置前に両側のスクラッチをBGMに移します。BMZでは手動をBATTLE、AUTOをBATTLE ASのスロットに取り込みます。 |
| 3 | 5K / 7K / 24K | 2人の判定とゲージが独立したBATTLEです。現時点では取り込みに対応していません。理由を報告し、既存スロットを維持します。 |

取り込んだ7K→9Kだけはリプレイ形式v10の`seven_to_nine`に配置、皿の扱い、閾値を記録し、
再生・動画出力で復元します。7K→9KとDOUBLE MIRRORを取り込んだリプレイは、
元の譜面のレーンに絞ると9ボタン入力や2P側の記録を失うため、G-BATTLEの相手には使えません。
元からDPの譜面は両側の入力を使えます。
BMZの通常の保存形式はv9のままです。

上流ではキー数が変わると主判定ルールはbeatorajaに戻ります。キー数変換と同時に
`chartModifiers`でスクロール、LN、地雷、追加ノーツを変更した記録は取り込めません。
`scrollMode`、`longnoteMode`、`mineMode`、`extranoteDepth`がすべて0か省略されていれば、
乱数シードや割合の記録があっても取り込めます。

- `sevenToNinePattern`は1〜6で、範囲外なら3（SC2 / KEY3〜9）です。
- `sevenToNineType`は0が固定、1が連打回避、2が交互です。省略時は取り込み元の
  `config_player.json`、そこにもなければ固定です。
- `sevenToNineHranThresholdBPM`が正なら`ceil(15000 / BPM)`ミリ秒、0以下なら0ミリ秒、
  省略時は取り込み時のH-RANDOMの閾値です。元の7Kに掛けるH-RANDOMの閾値は変更しません。

7K→9Kと配置前に皿をBGMへ移すDOUBLE MIRROR AUTOは、その配置で再挑戦する場合も
スコア・ランプ・リプレイを保存せず、IRへ送信しません。BMZの通常のBATTLE ASは従来どおり配置後に皿を処理します。

旧版で変換情報を読み落とした場合は、元の`.brd`を再インポートします。
保存先が変わるときは、同じソースパス・同じ内容から旧版が取り込んだスロットだけを、
新しい保存の成功後に整理します。BMZのスロットは明示的に上書きを選んだ場合に限り置き換えます。
未対応のステージがあるコースは全体を取り込まず、以前のリプレイを残します。

### 7K→8Kの配置

元譜面の鍵盤をフレーズごとに左右へ移します。例えば、同じ小節の前半の
`1→2→3→4`をそのまま、後半の`7→6→5→4`を`8→7→6→5`に置くと、元の階段の形を保って8本すべてを使えます。

同時刻の鍵盤を一組として読み、間隔250ms以内の縦連、2組の交互打ち、
隣の鍵へ一段ずつ動く階段をまとまりとして扱います。小節線や途中のスクラッチで分割しません。
それ以外の並びは最大4打点までまとめ、次のパターンの始まりや250msを超える休符で区切ります。

高密度の和音列では、使う鍵の左右順を保ちながら、鍵間隔を1か所だけ1レーン広げる配置も候補にします。
これにより、元の7鍵がすべて登場するフレーズでも中央のレーンを空けられます。
対象は2打点以上、異なる鍵が6本以上、合計8打以上で、最初の打点から先の密度が毎秒16打以上の和音列です。
単音の階段やトリルは形を維持します。幅広い同じ和音または2組の交互和音が16打点以上続く場合は、
8打点ごとに配置を選び直し、末尾の8〜15打点はまとめます。

各フレーズで使用する鍵の順序と間隔を優先し、同時のスクラッチにも場所を割り当てます。
鍵盤・スクラッチのLNとフリーゾーンは終点まで同じレーンを確保します。
保持中の鍵で平行移動できない場合は鍵間隔のずれが小さい候補を選びます。
許容範囲の候補では、境界で生じる縦連を避け、すぐ繰り返す同じフレーズは同じ指で弾ける配置を優先します。
高密度の和音列の反復では、同じ指を優先する期間を8打点を目安に区切ります。
そのうえでレーン別の打鍵履歴、元の鍵盤位置、前の配置からの移動量を合わせて評価し、同点なら元の鍵間隔を優先します。
履歴は配置予定の通常ノーツとLN始点を数え、4小節ごとに0.75倍します。元の小節線が2本未満の場合は8秒ごとです。

スクラッチの配置先は実際の鍵盤・LN・フリーゾーン・前後の打鍵と照合します。
予定のレーンが使えないときは他の空きレーンを試し、H-RANDOM閾値を満たす場所がない場合は音をBGMに回します。
スクラッチレーンの不可視ノーツは配置もBGM化もせずに取り除きます（7K→6K変換と同じ）。鍵盤レーンの不可視ノーツは、その時点の配置に従って移します。

## 通常プレイのベスト更新条件

BMZのscore identityはchart SHA-256、LN policy、DOUBLE bucket、RuleModeの組です。
複数ルールで採点した単曲は、主ルールだけを保存します。履歴・ベスト・プレイ回数・リプレイと各IRへの送信は従来の主ルールの保存条件に従います。比較表示を切り替えても再保存・再送信は行いません。主ルールが送信先の対象外なら、そのIRへのジョブは作成しません。

比較表示の MYBEST と差分は、その比較ルールで過去に保存したベストを読み取って表示します。比較成績の初プレイ・記録更新・同記録の各 option はオフです。ターゲットとリプレイスロットは主ルールと共通です。

通常保存では全プレイを`score_history`に追加し、次の規則で`score_best`を更新します。

- clear lampは数値スコアと独立して、より高い`ClearType`だけを採用します。
- EX scoreは最高値、BPは最小値、CBは最小値、max comboは最大値を独立して保持します。
  EX score更新時もBP / CB / comboを悪化させず、EX scoreが低いプレイからも
  各項目の改善を採用します。等値なら既存値を維持します。
- 判定内訳、ghost、replay path、device、`played_at`を代表する履歴は、
  `(EX score 高、BP 低、CB 低、max combo 高)`の辞書順で選びます。
- play countは通常保存とclear-onlyの両方、clear countは`NoPlay` / `Failed`以外で増えます。

代表履歴のタイブレークには`best_score_history_id`が指す実際の履歴のBP / CB / comboを
使います。`score_best`の独立ベスト値は異なるプレイから集約されるため、比較には使いません。
全条件が同じ場合は既存の代表履歴を維持し、判定内訳・ghostなども上書きしません。
旧データで代表履歴が欠損している場合、同EXでの代表情報の置換は行わず、EXが上がった
時点で新しい代表履歴を設定します。独立ベスト値とランプはその間も通常どおり更新します。
clear-onlyだけの中立行はBP / CBの0を実績とみなさず、最初の通常保存で初期化します。
この初期化はEX scoreが0の通常プレイにも適用します。

通常プレイ、beatoraja / LR2 / LR2oraja系のインポート、IR履歴ダウンロードは同じ
保存処理を通ります。履歴cleanup時の再集計も、独立したMIN / MAXと代表履歴の選択を
分離します。選曲・リザルト・スキン向けBESTには、この独立ベスト値が渡されます。

beatorajaはlamp、EX score、average judge、min BP、max comboをそれぞれ独立更新し、
判定内訳とghostはstrictなEX score更新時に置き換えます。このため、同EX scoreで
BP / CB / comboだけが改善した場合の代表判定内訳・ghost・option/seedはBMZと一致しません。
またBMZはaverage judgeをbest項目として保存せず、代わりにCBを保持します。

### 既存ユーザーの数値ベスト修復

修正版の初回起動時、score DB migration v33が保存済み`score_history`から最小BP・
最小CB・最大コンボを修復します。過去のEX更新や同点タイブレークで失われた独立ベストを、
同じchart SHA-256 / LN policy / DOUBLE bucket / RuleMode内の
`MIN(bp)` / `MIN(cb)` / `MAX(max_combo)`で再集計します。旧形式のRuleModeは
既存の履歴再集計と同じBeatoraja互換bucketへ正規化します。

修復はSQLiteトランザクション内で一度だけ実行し、起動ごとの全件再集計はしません。
インポート済み履歴も対象に含み、外部IRの再ダウンロードやスコア再送信は発生しません。
更新するのは`score_best.bp` / `cb` / `max_combo`だけです。EX score、ランプ、代表履歴ID、
判定内訳、ghost、リプレイ、device、日時、回数、履歴とIRの送信識別情報は維持します。

clear-onlyのみのキーや履歴が残っていないキーは変更しません。履歴から確認できない
過去の記録は復元できません。これら3項目は既存スキーマで`NOT NULL`であり、
履歴の0は有効な記録として扱います。nullableなgauge valueや旧best snapshotのNULLを
数値ベストへ流用しません。

### 外部スコアDBの最小BP

beatoraja / LR2 / LR2oraja / LR2oraja ED系の`score`は、最高EXの判定内訳と、
異なるプレイで達成した最小BP・最大コンボ・最高ランプを持つ集計行です。
インポート時は`score_history.bp`を判定内訳から従来どおり計算し、元DBの`minbp`を
nullableな`score_history.source_min_bp`へ別に保存します。
最小BPを達成した架空の履歴は追加しません。元DBに独立最小CBは無いため、
履歴CBは判定内訳からの計算を維持します。最大コンボとランプの取り込みも従来どおりです。

処理済みノーツはPGREAT〜POORの判定数の和（総ノーツ数を上限）から求め、残りを
履歴BP・CBに加算します。beatoraja系のEmpty Poorはノーツを消費しません。
集計行のランプがクリア済みでも、最高EXの判定内訳は途中終了時のものかもしれないため、
この補完を行います。例えば2006ノーツ中GREAT 1・POOR 2なら、BP・CBは2005です。

LR2形式はPoorにEmpty Poorを含むため、処理済みノーツの和は上限の推定値です。
既知のsource minbpがあれば、それをLR2行のBEST BPへの寄与として採用し、推定BPで
下回らせません。不明なら判定由来BPを使います。LR2のPoorのうち、他の判定を除いた
残ノーツ数を超える分だけはEmpty Poorと確定できるため分離し、両者の合計を維持します。
それ以外の判定内訳は変更しません。
LR2のCBは未処理分を含めて「総ノーツ数 − PGREAT/GREAT/GOODの合計」で計算し、
Empty Poorをコンボ切断に含めません。LR2の正確な履歴BPや、ランプから確定できない
独立した最小CBは元DBだけでは復元できません。

外部スコアの`FullCombo` / `Perfect` / `Max`ランプはCB 0を達成した証拠として扱い、
独立BEST CBだけを0にします。履歴CB・判定内訳・代表履歴の比較には補完前と同じ
判定由来の値を使います。根拠は保存済み履歴のランプに残し、通常ベスト対象の履歴を
削除した場合は残存履歴から再集計します。Empty Poorがあり得るため、Perfect / Maxでも
ランプだけを理由にBPを0にしません。

通常保存と履歴cleanup後の再集計は、各履歴のBPと、判明しているsource minbpの
両方から最小値を取ります（LR2の既知source minbpは上記の例外）。例えばEX 2100の判定内訳BPが20、元DBのminbpが5なら、
履歴BPは20、source minbpは5、BEST BPは5になります。既存BMZ BEST BPが3なら3を
維持します。代表履歴のタイブレークには履歴BPの20を使い、source minbpは使いません。

ローカルプレイと不明な値は`source_min_bp = NULL`です。LR2の負の未記録値（-1）、
beatoraja / LR2oraja系の`Integer.MAX_VALUE`、SQLのNULLは独立BPとして使いません。
BP 0は有効な記録です。Empty Poorを含むため、BPがノーツ数を超えるという理由だけでは
無効にしません。beatoraja形式で`score`がなく`scoredatalog`だけある場合も、既存の
fallback経路で取り込みます。この場合のminbpは、その行のプレイに対応する元の値です。

同じインポートを繰り返した場合、source minbpが未保存なら補完し、小さくなった場合は
改善を採用します。後の元DBで悪化・不明になっても、以前確認できた値を維持します。
LR2で未知だったsource minbpを初めて取得した場合は、過小な推定BPを置き換えるため
BEST BPが増える場合があります。他の履歴のより良いBPは維持します。
BP補正だけでは履歴の追加やplay / clear countの増加、判定内訳・代表履歴ID・ghost・
リプレイの更新を行いません。device補正・空ghost補完は既存規則に従い、BP補正と同じ
トランザクションで行います。根拠を持つ履歴を削除すれば、その履歴だけが提供していた
最小BPは残さず、残存履歴から再計算します。

beatoraja系の`score`では、EXが同じでもBP改善時にoption / seedが変わります。
そのため、集計行の取り込み元を`score_history_sources`の`score_db_aggregate`として
保存します。厳密一致に失敗した場合だけ、この由来が確認できる候補についてseed・
1P/2P配置・実適用DOUBLEの違いを許容して照合します。譜面SHA-256 / LN policy /
DOUBLE bucket / RuleMode / source kindと、EX・判定内訳・履歴BP/CB・コンボ・
ランプ・ゲージなどの一致は引き続き要求し、既存のseedや配置情報は書き換えません。

確認済み集計候補が1件ならBP等を補完し、同じ結果を再インポートしても履歴や回数を
増やしません。確認済み候補が複数なら、代表履歴の優先順位で勝手に選ばず、未対応理由を
表示してスキップします。由来が未確認の旧履歴しか候補にない場合も同様です。これらの
場合はBPも推測補正せず、重複履歴も追加しません。旧履歴へ厳密一致できた場合には
集計行との対応を記録し、以後のoption / seed変更を照合できるようにします。
`scoredatalog`・通常プレイ・IR履歴にはこの補完照合を適用せず、既存の照合規則を維持します。
由来の記録は履歴と同じトランザクションで保存し、履歴削除時に一緒に削除されます。
既存の出所テーブルを使うため、追加マイグレーションやIR識別情報の変更はありません。

score DB migration v34は、このNULL可の列を追加します。既存のEX・ランプ・判定内訳・
ghost・リプレイ・IR識別情報・回数・履歴値は変更せず、過去のminbpを推測して埋めません。
**旧バージョンで失われたインポート最小BPを復旧するには、修正版で元のスコアDBを
同じインポート種別・設定で再インポートしてください。** 対応する既存履歴へ値を補完し、
BEST BPを改善します。外部IRへの自動送信は行いません。

score DB migration v37は旧取り込みの未処理ノーツ欠落を一度だけ修復します。
外部DB由来で、BP・CBが未補完の判定合計と一致する単曲履歴を対象とし、保存済み判定数から
残ノーツを加算します。影響するScoreKeyのBEST BP・CBを、通常ベスト対象の残存履歴と
source minbpから再集計するため、誤って小さかった値は増える場合があります。
ローカル履歴・IR取得履歴・コース履歴は対象外です。LR2の確定できるEmpty Poor分離を
履歴とその履歴を代表とするBESTにも適用します。履歴ID、他の判定内訳、代表履歴、ghost、
replay、ランプ、回数、IR識別情報、過去時点のprevious-best snapshotは維持します。
移行はトランザクション内で実行され、失敗時は変更とバージョンを戻します。
既に失われたsource minbpや由来がLocalと記録された旧インポートは推測修復しません。
修正版起動前のscore.dbをバックアップすれば旧版へ戻せます。

score DB migration v38は、通常ベスト対象の外部履歴にFC以上のランプがあるScoreKeyの
BEST CBだけを0へ修復します。v37適用済みのDBも対象です。履歴のCB・BP・判定内訳、
BESTの他の値や代表履歴は変更しません。ランプだけのclear-only行や通常ベスト対象外の
履歴、ローカル履歴を根拠として補正することはありません。

上流コードと形式ごとの確認範囲は[調査記録](../notes/2026/2026-11-04-import-source-min-bp.md)を参照します。

### beatoraja系のコーススコア

設定のスコアインポートで beatoraja 系の `score.db` を選ぶと、登録済みのコースと各譜面を使って段位・コースのベストも取り込みます。
譜面の SHA-256 を曲順に連結した値と、`score.mode` に記録されたゲージ指定、判定制約、ノースピ、正規・MIRROR・RANDOM の配置区分、LN モードを照合します。
たとえば GENOCIDE 2018 発狂初段の正規・LN は、通常版が `10000`、No Good が `1000`、ノースピが `100` です。
種別未定義の LN がないコースでは LN モードの桁が常に 0 になります。1曲コースで単曲とキーが同じ場合は従来どおり単曲として扱います。

一致する保存先（`course_hash`）が1つなら、クリアランプ・EX・最大コンボ・最小BP・元の日時をコース履歴に1件保存します。
別の表やローカルに同じ保存先のコースが登録されていても1件として扱います。保存先が複数、該当なし、最小BP不明の場合はスキップします。
構成譜面のメタデータを取得できない場合や、照合した LN モードで各譜面の採点対象ノーツ数を曲順に合計して元の `notes` と一致しない場合は失敗として報告します。
1曲コースと判別できる行も含め、`scoredatalog` のコース履歴は取り込み対象外です。

beatoraja は最良ランプ、最高EX、最大コンボ、最小BPを個別に更新します。BMZ はこの集計行をベスト表示に使い、1回の合格プレイを前提とするトロフィー判定から除外します。
AssistEasy と LightAssistEasy はランプを保持して合格フラグを立てません。配置の十の位が2の場合は RANDOM 系の区分だけが分かるため、`Random (unspecified)` として保存します。
再取り込み時は同じルール・コース・LN・配置の取り込み済み集計と成績を照合します。元の日時だけが変わった場合はスキップし、最初に取り込んだ日時を保持します。
コース内の各曲の成績・リプレイはコース集計から復元しません。

実データで確認した件数と条件は[コーススコア移行の検証記録](../notes/2026/2026-12-02-beatoraja-course-score-import.md)を参照してください。

### LR2の段位とコース集計の再取り込み

LR2 の段位は、曲順に並んだ MD5 と段位制約が一致する登録コースに取り込みます。LN 制約だけが違う候補がある場合は、それぞれに保存します。
LR2 と beatoraja 系のコース集計は、取り込み元・コース・ルール・LN・配置・成績が同じなら初回の履歴を使います。再取り込みでプレイ回数やクリア回数は増えません。
どちらの集計も最高 EX と最小 BP が別プレイに由来する可能性があるため、トロフィー判定から除外します。

score DB v42 の `imported_course_aggregates` は、集計の履歴 ID と取り込み元を記録します。
以前に取り込んだ LR2 の段位についても、各曲の履歴がなく、合格・EX・最大コンボから通常プレイと区別できる行を集計として登録します。失敗で EX・最大コンボがともに 0 の旧履歴は由来を特定できないため、そのまま保持します。過去の重複履歴も削除しません。

### 曲別・コース別のプレイ回数とクリア回数

曲・コース別のプレイ回数とクリア回数は、LR2 と beatoraja 系のスコア集計行の
`playcount`・`clearcount` から取り込みます。以前にスコアを取り込んだ場合も、
同じ元 DB をもう一度取り込むと回数が反映されます。score DB v43 の
`imported_play_counts` に元の集計行ごとの回数を保存し、再取り込みではその値を置き換えます。
たとえば正規6回・MIRROR3回の同じ段位には計9回を表示します。単曲では配置が分かる履歴を
実際の DOUBLE 区分で数え、集計の残りを元のベストの区分に割り当てます。OFF と FLIP は同一区分です。
たとえば BATTLE の集計が5プレイ・4クリアで、そのうち1回が OFF のクリア履歴なら、
OFF は1プレイ・1クリア、BATTLE は4プレイ・3クリアです。
BMZ で遊んだ回数（ランプのみの更新を含む）は加算します。単曲の `scoredatalog` は
同じ取り込み元・元のモードの集計日時までの履歴が集計に含まれ、より新しい履歴は追加で数えます。
元のモードを記録していない旧履歴は BMZ の LN 区分で照合します。集計日時が不明なら同じ区分には元 DB の回数を使います。
回数列がない場合やクリア回数がプレイ回数を超える場合も、ベストやランプは取り込みます。
その行の回数は直前の有効な集計を維持し、初回は履歴件数を使います。回数から架空のプレイ履歴やトロフィーは作成しません。
score DB v44 は単曲の表示回数を取り込み・プレイ・履歴削除のトランザクション内で更新します。
選曲時は保存済みの回数を参照します。v43 の集計は DB 更新時に反映されます。
実データの照合結果は[回数の移行検証](../notes/2026/2026-12-03-import-play-clear-counts.md)を参照してください。

### LR2・beatoraja 系のプレイ統計

スコアインポートでは、beatoraja / LR2oraja EDの `score.db` にある
`player` の最新日付の1行を累計として読み取ります。累計プレイ・クリア回数、秒単位の
プレイ時間、判定内訳、最大コンボを取り込みます。譜面が未登録でも累計を取り込めます。

score DB migration v39は、プロファイルごとに1件の累計を保存する
`imported_player_stats` を追加します。このテーブルを先行版のv37で作成したDBでは、
保存済みの累計を保持しながら、未適用のBP・CB修復を実行します。
有効な累計を再インポートすると保存値を置き換えます。
`player` がないスコアDBと履歴用の `scoredatalog` は楽曲スコアのみ取り込みます。
累計の読取に失敗した場合は、スコアの結果とともにエラーを表示します。

プレイヤー統計を取得するとき、既存の `player_stats` に含まれるbeatoraja系の
スコア行のプレイ回数・クリア回数・判定内訳を差し引いて、元DBの累計を足します。
履歴を持たないBMZのclear-only分も保持します。プレイ時間は保存済みの時間と
元DBの時間を足し、最大コンボは大きい方を採用します。出所が `Local` の旧移行行は
通常プレイと同様に扱います。LR2 の `player` も同じ方法で独立に合算します。
LR2 の失敗回数と各判定の合計は `imported_lr2_player` に保存します。元 DB に FAST/SLOW の区別はありません。

beatoraja 系は `player` の各日付の累計も保存します。`imported_daily_deltas` は直前との差を返し、
日別統計に該当日のプレイ数・クリア数・判定数を加算します。最初の行は基準値です。
日中にリセットした場合など、対象期間がその暦日の一部だけなら、その日の外部日計は加えません。
再インポートすると最新の累計と日ごとの系列をまとめて置き換えます。

既存プロファイルへのDB移行では空の表を追加します。以前に取り込んだプロファイルは
元の `score.db` を再インポートすると、累計を補完できます。

### beatorajaの別ルールのスコア

beatoraja 0.9.0が別ルール用に作る`score_<id>.db`、`scoredatalog_<id>.db`、
`scorelog_<id>.db`（`lr2`、`pulsus`、`raindrop`、`bemuse`、`angolmois`）と、
旧`score-lunaticrave2.db`は取り込めません。ファイル名を変更しても、`native_score`表がある
スコアDBと`native_score`列があるプレイ履歴DBは別ルール用と判別します。
上流の`scorelog`にはルールを区別する列がないため、名前を変えた別ルールの更新履歴は判別できません。

通常のDBに`scoring_rule`列があれば、標準ルールの`Beatoraja_5`、`Beatoraja_7`、
`Beatoraja_9`、`Beatoraja_24`、`Beatoraja_Other`、`Default`、`beatoraja`と
旧形式のNULLを読みます。別ルールや未知の値の行は未対応として報告し、スコアや履歴には加えません。
既存の取り込み済みスコアは削除しません。

### 更新履歴・判定詳細・お気に入り

データ移行で beatoraja 系の `score.db` を選ぶと、同じフォルダの `scoredatalog.db`（各プレイ）、
`scorelog.db`（ベスト更新差分）、`songreview.db`（お気に入り）も読みます。これらのファイルは個別にも指定できます。
`scoredatalog` だけを取り込んだ場合は、譜面・元モードごとに日時が最新の有効な回数を採用します。
同じ区分の `score` の回数があればそちらを優先し、その日付より新しいプレイ履歴を足します。

score DB v45 の `imported_best_updates` は譜面・コースごとに、更新日時とランプ・EX・コンボ・BP・
平均判定誤差の更新前後の値を保存します。ベスト更新自体はプレイ数に加算しません。
単曲のランプ・EX 更新は選曲の更新日フィルターにも反映します。元ログの DP オプションは不明です。
`imported_chart_details` は履歴 ID に集計・個別プレイの区別と元モードを添えて、平均判定誤差（µs）と
元のトロフィー文字列を保存します。LR2 では `op_history`、最高 EX 時のゲージ番号、`clear_db/sd/ex` を保存します。
`imported_course_details` はコース集計の判定内訳と同じ追加情報を保持します。LR2 の POOR は空 POOR 込みです。
コースのベスト画面はこの判定内訳を使います。外部トロフィーと特殊ランプは元の形式のまま保存し、BMZ のコーストロフィーを授与する根拠には使いません。

お気に入りは beatoraja 0.8.8 以前のルートにある `songdata.db` の `song.favorite` と、
0.8.9 のプレイヤー別 `songreview.db` の `review.favorite` に対応します。標準の `player/<名前>/score.db` から両方を探し、
同じ SHA-256 では新形式の非ゼロ値を優先します。旧形式で曲に付いた印は同じフォルダの代表譜面にまとめ、
譜面に付いた印は SHA-256 単位で取り込みます。非表示だけの印は除外します。登録先は現在のプロファイルのコレクションです。
検証件数は[外部プレイ記録の移行検証](../notes/2026/2026-12-03-external-profile-import.md)を参照してください。

例えば、コースが初めて通常クリア以上になった日時は、プロファイルの `score.db` で確認できます。

```sql
SELECT target_hash, rule_mode, ln_policy, datetime(MIN(played_at), 'unixepoch', 'localtime') AS first_clear
FROM imported_best_updates
WHERE target_kind = 'course' AND old_clear < 5 AND new_clear >= 5
GROUP BY target_hash, rule_mode, ln_policy;
```

## 最終プレイ日時

skin数値ref `243..249`はBESTの`played_at`と別に最終保存日時を返します。
単曲はScoreKey（SHA-256 / LN policy / DOUBLE bucket / RuleMode）単位で、
non-autoplay履歴の最大`played_at`と、clear-only保存日時の大きい方を採用します。
自己ベスト未更新やFailedも対象です。保存しないAutoplay / Replay / Practice / 保存禁止の
変換などは更新しません。Selectの一覧ロード時にバッチ取得し、描画時にはDBを読みません。
Resultは今回保存に成功したattemptの日時を使い、非保存時は欠損とします。
コースはcourse hash / LN policy / RuleMode単位で`replay_only = 0`のcourse attemptの
最大日時を使います。コースのclear-only attemptも含みます。

score.db migration 31は、履歴を持たないclear-only日時を保存する
`score_unrecorded_plays`表と履歴検索indexを追加します。既存BEST日時は変更しません。
通常履歴は都度MAXを集計するため、import日時補正や履歴cleanupに追従し、削除済み
履歴の日時が残りません。clear-only日時は履歴cleanupでも保持します。

移行時には既存履歴から最新日時を取得し、履歴由来のBESTを持たない行からは
保存済み`played_at`をclear-only日時として移します。旧版ではclear-onlyを繰り返しても
この値を更新しなかったため、旧DBの最初の日時しか残っていない場合や、通常履歴と
混在する過去アシストの最終日時は復元できません。新たな保存以降は更新されます。
移行は追加のみでスコア・リプレイを削除しません。戻す場合は起動前に採ったscore.dbの
整合したbackupへ復元します。`user_version`の手動巻き戻しは行いません。

## IR送信条件

score.db migration 32は、各履歴のlocal backfill用識別キーを
`score_history_ir_identity`に追加します。既存履歴にはUUID v4を割り当て、
新規履歴では保存と同じtransactionで生成します。同じ履歴の再送ではキーを維持し、
別profileで同じ数値のhistory IDになっても衝突しません。DBを複製した場合、
複製済み履歴のキーは共通のまま、その後に追加した履歴はそれぞれ別のキーになります。
履歴を削除すると対応するキーも削除します。スコア値・BEST・リプレイは移行で変更しません。
旧版へ戻す場合は、書き込みを停止して整合したscore.db / network.dbのbackupへ復元し、
schema versionだけを巻き戻しません。送信済みの識別情報と再送本文の保持は
[IRの仕様](ir.md)を参照します。

単曲IRは、通常の履歴保存が成功して`score_history_id > 0`になった後でだけenqueue
されます。実効アシスト、autoplay、replay、Practice、保存禁止のkey mode変換はこの時点より
前に除外されるため、`send_policy=Always`でも送信されません。7K規則の`SevenToNine`だけは
元の7K譜面として送信候補になります。

| `send_policy` | BMZの単曲条件 | beatorajaの単曲条件 |
| --- | --- | --- |
| `Always` | 常に送信候補 | 常に送信候補 |
| `CompleteSong` | 手動中断しておらず、最終gauge valueが0より大きい | 最終gauge logが0より大きい |
| `UpdateScore` | 初プレイ、またはEX / lamp / max combo / BP / CBのいずれか改善 | EX / lamp / max combo / min BPのいずれか改善 |

BMZのCB改善だけでも`UpdateScore`が送信候補になる点が差です。これはclient側の
送信量制御であり、serverのbest更新規則とは別です。

その後、provider固有条件を適用します。現行rianIR providerは`BATTLE` / `BATTLE AS`を
除外し、譜面時間の妥当性も検査します。BMZ公式IRとBMS-IRはBATTLE bucketを表現できます。
BMS-IRはBeatoraja/LR2oraja ruleと実効LN/CN/HCNも分離し、DXは送りません。
LR2ルールのスコアとリプレイは、`RuleMode::Lr2`のキーでローカルにだけ保存します。
どのIRにも送信せず、ランキングの照会とIRのバックフィルの対象にもしません。

## KaleidBeat拡張の結果

KaleidBeat拡張の譜面と、拡張に部分対応した結果も、本書の既存のモード・アシスト制限を満たせば
ローカル保存とBMZ公式IR送信の対象です。
score.db 36の`score_kaleid_plays`、Replay 8の形式、provider別の条件は[KaleidBeat拡張](kaleid.md)を参照してください。

- 原本の譜面ハッシュと、既存のLN・rule等の区分へ集約します。
- 動的分岐で採択した枝の違いでは、ランキングを分けません。
- 独立したベストごとに、元のプレイと履歴の証拠を保持します。

## アシスト時の補助データ差

単曲の目に見える主要動作は、BMZもbeatorajaも「assist lampとplay / clear count
だけをbestに反映し、数値・replay・IRを更新しない」で一致します。ただし内部の補助
データは同一ではありません。

beatorajaの`PlayDataAccessor.writeScoreData(..., updateScore=false)`は、lampと回数に加え、
最新play date、lamp改善時のscore log、全プレイのscore data log、player全体の
判定数・play count・clear count・play timeを更新します。また単曲trophy判定自体は
`updateScore`で抑止されず、gauge条件によってEASY trophyが追加され得ます。

BMZのclear-onlyもprofile全体の`player_stats`へ、判定数・play / clear count・
play time・max comboを加算します。一方、`score_history`、リプレイ、IRは作らず、既存
best行の`played_at`も更新しません。日次統計は`score_history`から算出するため
アシストプレイを含まず、単曲trophy DBも現在持ちません。player totalsは一致したが、
日次統計・play log・trophy・最新日時には引き続き互換差があります。

## コース

コース中に各曲の履歴を作るときは、同じトランザクションで`score_history_course_stages`に履歴IDを記録します。
これはIRへの一括送信でコース中のプレイを判別するために使います。コース終了後に結び付ける
`course_score_id`が付かない場合もあります。単曲ベストの更新条件と、コース成績に紐付いた履歴の削除保護は変わりません。
`score.db`の移行48では既存のコース成績に紐付いた履歴に印を付けます。旧版で紐付かなかった履歴は
通常の単曲と区別できないため、推測で変更しません。

コースは全ステージの実効アシストの最大値を使います。途中FAILEDはアシストより優先して
最終lampを`Failed`とします。完走時はAssistが1曲でもあれば`AssistEasy`、
Light Assistだけなら`LightAssistEasy`になります。この優先順位はbeatorajaと一致します。

| コース条件 | BMZの保存・送信 |
| --- | --- |
| 通常手動、全譜面解決済み | course attemptと数値を保存し、条件を満たすstage履歴リンク・replay・trophyも保存します。release courseならIR jobをenqueue |
| いずれかのstageが実効assist | 各stageの曲ランプ・回数・player statsを更新し、数値を0としたcourse attemptでlampと回数だけ保存します。stage履歴リンク、replay、trophy、IRなし |
| autoplay / replay playback / key mode変換 | course attempt自体を保存せず、IRなし |
| FAILED | 未プレイ譜面を含めたBPで`Failed` attemptを保存します。非アシストなら通常の数値保存・IR候補 |

コース2曲目以降の開始前に手動で中断した場合も、完了済みステージだけで`Failed` attemptを保存します。
未開始曲のstage結果・プレイ回数・replayは追加せず、コース全体のノーツ数と未プレイ分のBPを使います。
コースリザルトのCBにも途中終了曲の未処理ノーツと未開始曲の全ノーツを加算し、空POORは除きます。
保存済みのFAILEDコースベストは、プレイした全ステージの履歴が紐付いていれば、コースのBPと空POOR数から同じCBを復元します。
2026-07-16より前のattemptはBPに判定数だけを保存しているため、紐付いたステージのCB合計を下回る値にはしません。
履歴が一部のステージにしか紐付かない場合は、紐付いたステージのCB合計を使います。
1曲目の開始前キャンセルではcourse attemptを作りません。Autoplay / Replay等の保存除外条件は上表に従います。

BMZのコースIRはproviderの単曲`send_policy`を参照せず、course definitionが
`release=true`でprovider条件を満たせばenqueueします。beatorajaもCourseResultの
`CompleteSong` / `UpdateScore`分岐が実質無効で、`updateCourseScore`とreleaseのみで
送信可否が決まるため、この点は一致します。

保存構造は異なります。beatorajaはcourse best行をclear-only更新するのに対し、BMZは
assist courseも数値0のattempt行として残し、best scoreとbest lampを別クエリで
選びます。表示上のbest数値を汚さないことはテストで固定しています。

## 譜面単位のローカルスコア削除（`/deletescore`）

選曲画面の検索欄で `/deletescore` を実行するか、BMZ メニュー（F1）の「選曲 → ローカルスコア削除」から、
選択中の1譜面（SHA-256 単位）のローカル記録を削除できます。フォルダ・コース・ハッシュ未確定の行では実行できません。

- **削除範囲**: 確認ダイアログで「現在のスコア区分（LN / DOUBLE / RuleMode）のみ」または「この譜面の全スコア区分」を選択できます。
- **削除されるデータ**: 対象範囲の `score_best`（連動して `chart_select_counts` も削除）・`score_unrecorded_plays`・`replay_slots`・通常単曲履歴（`score_history` の `course_score_id IS NULL` の行、および CASCADE で紐づく履歴付属テーブル）。
- インポートした更新履歴（`imported_best_updates`）はDOUBLE区分間で共有します。同じ譜面・LN・RuleModeに他の区分のベストや通常単曲履歴が残る間は保持し、最後の区分または全区分を削除したときに消去します。
- **維持されるデータ**: 累計プレイ統計（`player_stats` 等）・コース成績（`course_scores` 等）・コースステージ履歴（`score_history` の `course_score_id IS NOT NULL` の行）・他譜面・他プロファイル・削除対象外の区分・送信済み IR スコア。
- **コースステージ履歴と単曲表示の扱い**: コースステージ履歴行はコース記録の整合性維持のため削除しませんが、対象範囲の `score_best` は削除されるため、削除直後の単曲表示（MYBEST・ランプ・曲別回数）は NO PLAY へリセットされます。
- **リプレイファイル**: 削除後に `score_history`・`score_best`・`replay_slots`・`course_replays` のいずれからも参照されなくなったリプレイファイルのみ実ファイルを削除します。コースリプレイ等と共有しているファイルは残します。
- **IR キューと DB 間の整合性**: 削除対象となる通常単曲履歴 ID について、プロファイル単位の排他ロック（`.local-score-delete.lock` および同一プロセス内ロック）と復旧可能な 2 段階コミットで整合性を保証します。(1) 排他ロックを取得したうえで、`score.db` を変更する前に `network.db` の `ir_deleted_local_scores` へ `state = 'pending'` の一時停止マーカーを記録し（この時点では `ir_score_jobs` を物理削除しない）、`network.db` 更新に失敗した場合は `score.db` を変更せず中断します。(2) `score.db` の単一トランザクション内でローカル履歴の削除と `deleted_score_history_ids` アウトボックス記録を同時に確定します。`score.db` 側が失敗した場合は `'pending'` マーカーのみを解除し、元の IR ジョブ（状態・試行回数・ペイロード）をそのまま復元します。(3) `score.db` 確定後に `network.db` 側を `state = 'confirmed'` へ昇格して未送信および送信中ジョブ（`status IN ('pending', 'failed', 'sending')`）を物理削除し、アウトボックスを消去します。バックグラウンド IR 同期側のクラッシュ復旧処理は非ブロッキングで同じ排他ロックを確認し、削除処理の実行中は `'pending'` マーカーを解除しません。また、claim 済み・未送信の単曲ジョブについても、送信ループ先頭および認証・デバイス鍵登録・リプレイアップロード URL 取得等の非同期準備完了後の実際の HTTP 送信直前に削除・一時停止状態を再確認し、未開始の送信をスキップします（既に開始済みの HTTP リクエスト自体は強制中断しませんが、削除マーカーによりリース期限切れ後の再送・失敗後の再試行・完了時のリプレイ／attestation ジョブ追加を抑止します）。両 DB 間で途中終了した場合も、次回 IR 同期前の整合処理が `score.db` の実状態（アウトボックスおよび `score_history` の残存有無）を参照し、確定済みなら物理削除・未確定なら `'pending'` 解除によるジョブ復元を自動で行います。既に送信済みの IR スコアや台帳は変更しません。
- **削除した履歴 ID を再利用しない**: `network.db` は IR の状態（削除マーカー・送信済み台帳・ジョブ）を `score_history.id` で持ちます。`score_history.id` は AUTOINCREMENT ではないため、SQLite は末尾の行を削除するとその ID を次の行に再び割り当てます。そのままでは、直前のプレイを削除した後のプレイが削除済み扱いになり IR へ送られません。`score.db` v47 の `score_history_id_floor` に削除した ID の最大値を `AFTER DELETE` トリガーで記録し、新しい履歴はそれと現在の最大 ID の大きい方より後の ID で保存します。v47 より前や旧リリースで削除した履歴の ID は記録されていないため、`migrate_score_db` のたびに同じプロファイルの `network.db`（`ir_deleted_local_scores`・`ir_score_jobs`・`ir_score_success_ledger`・`ir_score_submissions`、コースを除く）が参照する最大 ID まで記録値を引き上げます。記録値は下がりません。`network.db` が無ければ参照は無いものとして進みますが、存在するのに読めない場合は `score.db` の移行をエラーにし、新しい履歴を保存する前に起動やコマンドを止めます。

## レビュー所見と今後の判断

優先度順の未解決事項は次のとおりです。

1. **アシスト履歴・日次統計**: beatorajaのscoredatalog相当を必要とするか決めます。
   profile全体統計とは分離したassist attempt logを追加する余地があります。
2. **通常bestと`UpdateScore`**: CBと同EX scoreのtie-breakをBMZ固有仕様として
   維持するなら、その差をIR server / UIと共有します。

## 実装参照

BMZ:

- アシスト適用: `crates/bmz-player/src/assist.rs`
- アシスト状態: `crates/bmz-gameplay/src/session/state.rs`
- 配置適用: `crates/bmz-player/src/screens/play_session/arrange/`
- 単曲終了・IR判定: `crates/bmz-player/src/screens/play_finish.rs`
- 単曲保存: `crates/bmz-player/src/storage/play_result.rs`
- best / clear-only: `crates/bmz-player/src/storage/score_db/write.rs`
- コース集約: `crates/bmz-player/src/screens/course_session.rs`
- コース保存・IR: `crates/bmz-player/src/app/course_flow/finish.rs`、`ir.rs`
- rianIR eligibility / payload: `crates/bmz-player/src/ir/rian_ir/request.rs`

beatoraja:

- アシストと配置のscore flag: `.local/beatoraja/src/bms/player/beatoraja/play/BMSPlayer.java`
- modifierのassist level: `.local/beatoraja/src/bms/player/beatoraja/pattern/`
- 単曲・コースIR / replay: `.local/beatoraja/src/bms/player/beatoraja/result/MusicResult.java`、
  `CourseResult.java`
- DB更新: `.local/beatoraja/src/bms/player/beatoraja/PlayDataAccessor.java`、`ScoreData.java`
