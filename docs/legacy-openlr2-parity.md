# LR2とOpenLR2の一致の検証

BMZ PlayerのLR2モードの譜面の読み込み・判定・ゲージ・CustomIRの送信値を、明記した対象と条件でOpenLR2と比較し、差分が0であることを確認した記録です。対象の外の条件での一致は保証しません。
StellaverseなどOpenLR2のCustomIRを受け付けるIRの運営者に、BMZのスコアを同じ基準で扱えるかを判断してもらうために書いています。
LR2の仕様は[rule.md](rule.md#lr2)、比較ツールの使い方は[scripts/legacy-compare/README.md](../scripts/legacy-compare/README.md)、経緯と途中の計測は[作業記録](../notes/2026/2026-11-23-legacy-comparison.md)を参照してください。英語版は[legacy-openlr2-parity.en.md](legacy-openlr2-parity.en.md)です。

## 結論

以下は従来の比較結果です。[DP FLIPの追加比較](#dp-flipの比較)は別集計です。

OpenLR2の本体のライブラリをそのまま動かした結果とBMZを、許容誤差0で比べました。比較した範囲では、BMZに由来する差は見つかっていません。範囲の外の条件は確認していません。

| 比較 | 件数 | 一致 | 差 |
|---|---:|---:|---:|
| 新規の実プレイ（OpenLR2計測版の判定呼び出し） | 1プレイ・2,028判定 | 2,028判定・EX 3,760 | 0 |
| 保存リプレイ（判定・地雷・ゲージ・送信値） | 234プレイ | 232 | 0 |
| 譜面の読み込み（song.dbの全譜面） | 98,051譜面 | 98,036 | 11（キーモードのみ） |
| 合成した譜面とプレイ（判定・地雷・ゲージ・送信値） | 6,500譜面 | 6,095 | 0 |

- 保存リプレイの残る2件は、比較の対象外です。1件はBMZにないP-ATTACKゲージのプレイ、1件は`#LNMODE 2`の譜面のプレイです。
- 読み込みの残り4件は、OpenLR2自身が読み込めない譜面です。内訳は、`ParseBmsFile`がアクセス違反で落ちる2譜面（同じ内容のファイルが2か所にあるので3ファイル）と、BPMが0で時刻が無限大になる1ファイルです。キーモードの11件は[既知の差](#既知の差と未定義動作)で説明します。
- 合成した譜面の残り405件は、OpenLR2自身が再生できない譜面、1時間を超える譜面、ノーツの無い譜面、OpenLR2の未定義動作です。

## 検証の方法

### OpenLR2のオラクル

比較の基準には、OpenLR2 v261101（4ae445ad）を無改変でビルドしたライブラリ（`OpenLR2Lib.lib`）にリンクするコンソールプログラムを使います（`scripts/legacy-compare/openlr2_oracle.cpp`）。
DP FLIPの追加比較とIRの送信値の比較を除き、この文書の表の比較を実行したときのオラクルは、v261101ではなく、OpenLR2の研究用ソースツリー（`local/battle-link`、1a2d086。対戦用の変更を含む）のライブラリにリンクしていました。無改変のv261101で作り直したオラクルは、保存リプレイと合成した入力で、同じ標準出力になることを確かめています（OpenLR2の未定義動作で、同じオラクルでも実行ごとに出力が変わる入力を除く）。
[DP FLIPの追加比較](#dp-flipの比較)には、Linux用にビルドした読み込み・判定処理を使いました。どれも画面・音声なしで、次の関数を呼びます。

- `ParseBmsFile`：譜面の読み込み、配置、判定幅、ゲージ表
- `ProcNoteOnTiming`：1ミリ秒ごとに全レーンを、スクラッチ・鍵盤の順に判定。その前に、`ProcGame`と同じく、時刻がポーリングより前の不可視ノートを通過させ、レーンの最後のキー音（`noteVal`）を記録する（ほかのオブジェクトは処理しない）
- `LogGraphPlayData` / `LogGraphPlayerDataToEnd` / `CheckClear`：グラフとクリア種別
- `PLAYSCORE::EncodeGhostData`：ゴースト

判定・地雷は`ApplyJudgeNote` / `ApplyJudgeMine`のリプレイ記録から取ります。そのためOpenLR2自身が記録する順序と同じです。
オラクルにリプレイの入力を与えると、OpenLR2が保存した判定984件と、順序まで一致しました。

### BMZ側

BMZ側は、本体と同じ譜面の読み込み、LR2の判定、ゲージ、スコアの処理を使うランナーです（`crates/bmz-gameplay/examples/legacy_compare.rs`）。
本体のLR2モードと同じく、1ミリ秒ごとにレーン順で判定し、判定と地雷をレーンごとにスコアとゲージへ反映します。
CustomIRの項目は、比較ツール（`crates/bmz-gameplay/examples/legacy_compare/lr2_score.rs`の`Lr2ScoreRecorder`）が判定イベントから組み立てます。製品のコードには入っていないので、BMZがIRへ送る値の根拠にはしません。送る値は[IRの送信値の比較](#irの送信値の比較)で比べます。

### 比べたもの

| 比較 | 内容 |
|---|---|
| 新規の実プレイ | OpenLR2の計測版で、実際に`ProcNoteOnTiming`へ渡された時刻と入力を記録し、同じ呼び出しをBMZに与えて判定を1件ずつ比較 |
| 保存リプレイ | 保存済みのリプレイ234件の入力を、オラクルとBMZの両方に与えて比較 |
| 譜面の読み込み | song.dbのSP/DP全譜面について、ノーツ数・判定幅・ゲージ表・全ノート・LN終点・地雷の時刻（µs単位）と、BGM・BGA・BPM・STOPのイベントの時刻、各BPM変更の後のBPMを比較 |
| 合成した譜面とプレイ | 乱数で作った譜面とキー入力を両方に与えて比較。4つのseedで6,500譜面 |

保存リプレイと合成プレイでは、次の項目を許容誤差0で比べます。

- 各判定のポーリング時刻・レーン・判定値
- 地雷のポーリング時刻・レーン・ダメージ
- ポーリングごとのゲージ（倍精度）・EX・コンボ・最大コンボ・判定数・処理済みノーツ数
- 閉店の時刻
- 下のCustomIRの送信値すべて

保存リプレイをOpenLR2の保存判定と直接比べると、234件中158件しか一致しません。
OpenLR2は入力を記録用の時計（41）で保存し、判定には別の時計（142）を使うので、保存リプレイから実際の判定時刻を復元できないためです。
不一致の76件はオラクルでもまったく同じように不一致になり、BMZとオラクルは234件とも一致しました。
このため、BMZの正しさはオラクルとの比較と、計測版による実プレイの比較で示しています。

## CustomIRの送信値

OpenLR2は、リザルトでCustomIRモジュールに`IRScoreV1`を渡します（`LR2_customir.cpp`）。プレイから決まる項目と、比較の状況は次のとおりです。

| 項目 | OpenLR2での出どころ | 比較 |
|---|---|---|
| 早/遅のPGREAT〜POOR、コンボ切れ、FAST / SLOW、処理済みノーツ数（全体と20レーン） | `ProcSinglenote` / `ProcLongnote`の分岐ごとの集計 | 一致 |
| レーンごとのノーツ数（地雷を含む） | `bmsobj_note[lane].count` | 一致 |
| 最大コンボ、スコア、EX、レート | `ApplyJudgeNote` | 一致 |
| ゲージ6種の最終値 | `ApplyJudgeNote` / `ApplyJudgeMine`、プレイ終了時の0化 | 一致 |
| クリア種別 | `CheckClear` | 一致 |
| ノーツ数、`song_runtime` | `ParseBmsFile` | 一致 |
| グラフ（ゲージ6種・コンボ・EX、各1000点） | `LogGraphPlayData` / `LogGraphPlayerDataToEnd` | 一致 |
| ゴースト | `PLAYSCORE::EncodeGhostData` | 一致 |
| レートのグラフ | 自己ベスト・目標スコアの値 | 対象外（プレイの結果ではない） |
| 曲情報・設定・入力機器 | 選曲データ・設定 | 対象外（プレイの結果ではない） |

LR2の集計はBMZの通常のスコアと数え方が違います。BMZは送信値を、LR2と同じ規則で別に組み立てます。

- PGREATはFAST / SLOWに数えません。見逃しのPOORは遅いPOORでコンボ切れ、空POORは早いPOORでノーツ数に入りません。
- LNは始点を押した時点でGREAT〜BADのFAST / SLOWを数え、終点で始点の早遅のまま判定を数えます。
- ゲージは選んだゲージに関係なく6種すべてが動きます。未処理のノーツが残ったまま終わると、6種とも0になります。

BMZ本体からStellaverseへの送信は、まだ実装していません。
CustomIR向けの送信値を実装するときは、`lr2_score.rs`を土台に、LR2のプレイで`Lr2ScoreRecorder`に全判定イベントと地雷を渡し、各ポーリング後に`log_graph`、終了時に`finish`を呼びます。これで、ここで比べた値がそのまま得られます。

## IRの送信値の比較

上の比較は`GameSession`と送信値の組み立てを通りません。BMZがIRへ送る値は、本体と同じ関数（`GameSession`、`play_score_submission`、LR2にないランプを変換する`score_as_sent`）で作り、同じ譜面と入力を与えたオラクルの値と比べます。対象は、判定数・EX・BP・CB・最大コンボ・ノーツ数・ランプ・ゲージ、`#TOTAL`の書き方、GAS、G-BATTLEです。SPに残った2P側の配置オプションが、1Pの配置に影響しないことも確かめます。

オラクルは`SaveResult`とDB・通信を動かさないので、`minbp`、保存する条件、GASのリザルトのゲージは、OpenLR2の式を書き写して比べます。出典と手順は[scripts/legacy-compare/README.md](../scripts/legacy-compare/README.md#lr2-irの送信値の比較)にあります。負のBPMの譜面は、オラクルが判定時刻の折り返しを再現しないので、この比較では扱いません。

乱数で作った11,882件（seed 1。ほかに手で作った18件を含む）を比べた結果です。原因の分からない差はありません。値の合計だけでなく、判定を1件ずつ（時刻・レーン・判定・早い／遅い）突き合わせています。

| 比較 | 件数 | 一致 | 既知の差 | 両方とも保存しない | 原因の分からない差 | 対象外 |
|---|---:|---:|---:|---:|---:|---:|
| 送信値（5 / 7 / 10 / 14鍵、途中終了と地雷を含む） | 4,000 | 2,281 | 1,177 | 539 | 0 | 3 |
| `#TOTAL`の読み込み（ノーツ数9通り × 書き方36通り） | 324 | 324 | 0 | 0 | 0 | 0 |
| `#TOTAL`の書き方ごとのプレイ | 2,700 | 1,505 | 893 | 302 | 0 | 0 |
| GAS | 2,600 | 1,325 | 1,264 | 8 | 0 | 3 |
| G-BATTLE（5 / 7鍵） | 1,600 | 738 | 340 | 159 | 0 | 363 |
| SPで2P側の配置オプションを変えたプレイ（5 / 7鍵） | 640 | 354 | 153 | 98 | 0 | 35 |
| 手で作った形 | 18 | 5 | 10 | 3 | 0 | 0 |

既知の差は次の形です。1つのプレイに2つの形が出ることがあります。

| 形 | 件数 | 違い |
|---|---:|---|
| ずれ0 msの押下 | 3,799 | BMZはFAST、OpenLR2は遅い側に数える。判定ごとの合計は同じ。該当する判定がOpenLR2のノートの時刻ちょうどの押下であることも確かめた |
| 処理数がノーツ数を超える譜面 | 25 | BMZのBPは0未満にならず、OpenLR2の`minbp`は負になりうる |
| BMZのGASの設定では選べないゲージ | 35 | SelectToUnder、HardToGroove、Continueと、下限を上げたBestClearは、終われるゲージが限られる。BMZのランプは、OpenLR2の最終HPを使って選べるゲージの中で最良のランプと同じ |

GASのランプは、BestClearではOpenLR2と同じです。低くなったのは、下限をEASY / NORMALにしたBestClearで500件中6件、SelectToUnderで500件中4件、HardToGrooveで300件中11件、Continueで300件中14件です。高くなった例はありません。
OpenLR2の空POORには地雷の被弾を足して、BMZの空POORと比べています。

対象外の404件は、BMZがBMS-IRへ送らないプレイが295件（配置がOpenLR2の手順と違うG-BATTLEが261件、1PがS-RANDOMで2PがRANDOMのSPが34件）、BMZ独自の配置が100件、OpenLR2が配列の外を読むプレイが8件（[既知の差と未定義動作](#既知の差と未定義動作)）、1時間を超える譜面が1件です。配列の外を読むプレイは、実行のたびに結果が変わったり異常終了したりするので、BMZが検出した時点で対象外にします。
OpenLR2は、GOOD以上が1つも無いプレイや、ノーツを1つも処理していないプレイを保存せず、IRにも送りません。BMZのLR2ルールの単曲も同じです。「両方とも保存しない」は、この条件が一致したことだけを確かめた件数で、値は比べていません。

## 対象範囲

| 区分 | 対象 |
|---|---|
| 鍵数 | 5鍵・7鍵・10鍵・14鍵（SP/DP） |
| DP FLIP | 10鍵・14鍵の正規、MIRROR、RANDOM、S-RANDOM、S-RANDOM-EXの全組み合わせ。固定キーなし。合成入力で比較 |
| 配置 | 正規、MIRROR、RANDOM（固定キーを含む）、S-RANDOM（SPとDP。片側のみ、両側、RANDOMとの組み合わせ）、S-RANDOM-EX（皿の配置を含む。`randSC`）。SPは、1P側がS-RANDOMのときの2P側のS-RANDOM（残った2P側のノーツの乱数消費）も含む |
| ゲージ | GROOVE、HARD、DEATH、EASY |
| 譜面 | BMS / BME / BML。LNチャンネル、`#LNOBJ`、地雷、不可視ノート、`#RANDOM`、拡張BPM、STOP、小節長 |
| プレイ | 単曲 |
| [IRの送信値の比較](#irの送信値の比較)のみ | 5鍵・7鍵のGASとG-BATTLE（自分側） |

次は検証の対象外です。

- SPIRAL、H-RANDOM、RANDOM-EXなど上表にない配置、SPの2P側のRANDOM + `randSC`、アシスト、再生速度の変更
- OpenLR2が配置を終えられない譜面（S-RANDOMで置けるレーンが無くなる譜面）。OpenLR2は乱数の引き直しを続けて終わらないため、BMZはその譜面を検出して、OpenLR2の配置を使いません。比較ツールは、オラクルが時間内に終わらない譜面とBMZの検出が1対1で対応することを確かめます
- P-ATTACK / G-ATTACKゲージでのプレイ（BMZにゲージがありません。送信値に入る両ゲージの値は、ほかのゲージでのプレイで一致しています）
- コースの最終ランプ、段位でのゲージの強制、マニアックオプション、上表のIR送信値を除くGASとバトル。コースのステージのゲージは[下の節](#コースのステージの比較)で比較しています
- PMS（9鍵）、BMSON、`#LNMODE`のCN / HCN
- BMZ拡張（動的な`#CONDITIONAL`、POTION、FREE ZONE、HLN、`#CNOBJ` / `#HCNOBJ` / `#HLNOBJ`）と、LNの設定でCN / HCNにしたLN。OpenLR2にない機能なので、比較の対象外です。LR2での動作はBMZの仕様として[legacy-judge.md](legacy-judge.md)に定め、BMZのテストで保証します。拡張を足した譜面で、通常ノートの時刻と判定が変わらないことも、同じテストで確認しています。動的な`#CONDITIONAL`の譜面は、選んだ枝を静的に書いた譜面と、ノート・イベントの時刻、レーンの格納順、ノート数が一致することをBMZのテストで確認しています。静的に書いた譜面は、ほかの譜面と同じくOpenLR2との比較の対象です

### 確認の区分

確認の程度は、次の3つに分かれます。

| 区分 | 内容 |
|---|---|
| 比較ツールで確認した範囲 | 上の表の対象。オラクルとBMZのランナーの出力を、許容誤差0で比べた。CustomIRの項目は、比較ツールの`Lr2ScoreRecorder`が判定イベントから組み立てた値 |
| 本体の表示や保存値まで確認した範囲 | リザルトで確定するクリア種別（全コンボのときのFULL COMBO）と、スキンに渡す通常SCORE。本体の経路を通すテストで、OpenLR2の式（`CheckClear`、`ApplyJudgeNote`のスコア）と同じ値になることを確認した。これ以外の画面表示とスコアの保存は、比較ツールを通らず、OpenLR2と個別には比較していない |
| BMZの仕様を維持する範囲 | 上の「検証の対象外」のうち、BMZ拡張、24K / 48K、PMS、BMSON、バトル（上表のIR送信値を除く）、アシスト、コース（LR2ルールのゲージとクリア条件を除く）、リザルトのCB、スコアの保存。BMZの仕様どおりに動くことを基準にし、OpenLR2との差は合わせない。プレイが終わらない、採点対象と総ノーツ数が食い違う、判定やゲージが不整合になる、といった重大な問題だけを直す |

## コースのステージの比較

`fuzz.py --course`で、合成譜面の5鍵・7鍵・10鍵・14鍵を段位とその他のコースのステージとしてプレイし、判定列、地雷、ポーリングごとのGROOVE・HARD・DEATH・EASYのHP（段位はEASYを除く）、閉店、ステージのクリア種別を許容誤差0で比べます。半分は持ち越しを模した開始HPで始め、続けて2譜面を組にして、1譜面目の後のHPをOpenLR2の値のまま2譜面目へ渡します。OpenLR2のコースの読み込みが単曲と違い、結果に差がある譜面は、単曲の読み込みにコースのダメージ表を使う `single_load 1` で比べ直します。`--completed`は、ステージが完走する入力で比べます。結果は[notes/2026/2026-12-29-lr2-course-gauge.md](../notes/2026/2026-12-29-lr2-course-gauge.md)に記録しています。コースの最終ランプ（`CheckCourseClear`）はオラクルが呼ばないため対象外です。

## S-RANDOMの配置の比較

S-RANDOMとS-RANDOM-EX（皿の配置`randSC`）の配置は、OpenLR2のライブラリと同じ手順で決めます（[legacy-judge.md](legacy-judge.md#s-randomの配置)）。比較は次の4つで行いました。許容誤差は0で、各レーンのノーツの並び順と、OpenLR2の`realtime`と同じ倍精度の時刻まで比べます。

| 比較 | 件数 | 一致 | 差 |
|---|---:|---:|---:|
| 譜面の読み込み・SP（5鍵・7鍵。1P S-RANDOMと皿の配置。seed 1〜3。各5,000譜面の無作為抽出） | 6実行・30,000譜面 | 29,976 | 0 |
| 譜面の読み込み・DP（10鍵・14鍵。1Pのみ、2Pのみ、両側、片側RANDOM、両側と皿の配置。seed 1〜3。各2,000〜5,000譜面の無作為抽出） | 20実行・55,000譜面 | 54,939 | 0 |
| 譜面の読み込み・DP、DPフリップとの併用を含む11設定（seed 1・2。各300譜面） | 22実行・6,600譜面 | 6,561 | 0 |
| 譜面の読み込み・song.dbの全譜面（1P S-RANDOM、seed 1） | 98,051譜面 | 97,933 | 1（下記） |
| 保存リプレイ（判定・地雷・ゲージ・送信値） | 237プレイ | 236 | 0 |
| 合成した譜面とプレイ（配置を乱数で選んだもの。S-RANDOMを含む860件は、読み込みの並びも比較。seed 1〜4） | 1,900件 | 1,682 | 0 |

- 保存リプレイのS-RANDOMのプレイ4件は、BMZの判定がリプレイに記録された判定と一致（`match`）し、OpenLR2のオラクルとも一致しました。以前は`unsupported arrangement 3`で比較できなかった譜面です。
- 一致の欄に入らない譜面は、次の2種類で、差ではありません。
  - `wont_terminate`: OpenLR2が配置を終えられない譜面。オラクルが30秒で終わらず、BMZも同じ譜面を`would_not_terminate`と答えました。1対1で対応し、片方だけの譜面はありません。
  - `not_placed`（実行によって`bmz_error`の理由が"the chart cannot take the placement"と出るもの）: BMZ拡張のノート（`F1`〜`O9`チャンネルのPOTIONとdummy）を含む譜面。OpenLR2の配置を使わないので比べません。
- 全譜面の比較の内訳は、一致97,933、`wont_terminate` 69、`not_placed` 32、不一致14、OpenLR2が読み込めない3です。不一致14のうち、12はNORMALの読み込みでも出る差で、S-RANDOMとは関係がありません（キーモード11と、`#RANK`が空の1譜面の判定幅）。1つはBPM 0で時刻が無限大になる譜面で、OpenLR2はS-RANDOMの配置で止まり、BMZは配置を返しました（OpenLR2自身が再生できない譜面です）。残る1譜面（`[ATM] No.337`）は、同じ時刻のLNの始点と通常ノートの並びが、OpenLR2とBMZで入れ替わり、配置が一部のレーンで入れ替わります。同時刻のオブジェクトの順序（OpenLR2の`qsort`の同値の扱い）の差が疑われますが、原因は調べていません。
- オラクルは、OpenLR2の研究用ソースツリー（`local/battle-link`、1a2d086）のライブラリにリンクしています。このツリーのS-RANDOMの配置の処理は、v261101（4ae445ad）と同じです（異なるのは、通常は動かない対戦用の処理だけです）。
- 上表の6,600件はDP FLIPを含む11設定での読み込み比較です。FLIPだけの件数やプレイの比較には含めません。

## DP FLIPの比較

10K・14Kの共有譜面で、FLIPのOFF・ONと左右それぞれの正規、MIRROR、RANDOM、S-RANDOM、S-RANDOM-EXを組み合わせました。
各設定にLR2のseed 1、7、391、32766を使い、同じ譜面・seed・入力をOpenLR2とBMZに渡しました。
各レーンの並び、開始時刻、LN終点、皿、地雷、判定列、ゲージ、EX、コンボ、閉店時刻、最終ランプ、CustomIR用の集計を許容誤差0で比べました。

| 比較 | 件数 | 一致 | 差 | 対象外 |
|---|---:|---:|---:|---:|
| 共有譜面、FLIP OFF | 200 | 200 | 0 | 0 |
| 共有譜面、FLIP ON | 200 | 200 | 0 | 0 |
| 追加で生成したDP譜面、FLIP ON | 200 | 134 | 0 | 66 |

共有譜面の400件は計3,318判定です。FLIP ONのうち128件は片側以上にS-RANDOMかS-RANDOM-EXを使いました。
追加の66件は、配置が終わらずBMZも配置不能を検出した54件、BPM 0で時刻が有限にならない11件、
OpenLR2のレーン配列の範囲外参照で結果が未定義になる1件です。最後の1件には判定差があり、一致に数えていません。

この追加比較ではLinux上でOpenLR2 v261101の読み込み・判定処理をビルドしました。
Windows版に合わせてUCRTの並べ替えを使い、長いASCII行を読み切れるよう文字コード変換用のバッファを広げました。
実機入力とWindows版の保存リプレイは今回の比較に含みません。
BMZ本体のプレイ開始経路では、同じ100設定について、OpenLR2から採取した配置表とレーン・時刻を照合しました。
さらに10K・14KそれぞれのFLIP付き共有入力で、本体の判定と地雷、ゲージ、EX、コンボ、アシスト適用前のクリア判定が一致しました。
条件と再現手順は[作業記録](../notes/2026/2026-12-27-lr2-battle-dp-flip.md)にあります。

## 既知の差と未定義動作

### リザルトのCB

BMZのリザルトのCBは、記録用の値です。FAILEDのプレイでは、処理していないノートの数をCBに足します。OpenLR2は、実際に起きたコンボ切れの数を表示します。途中で終了したプレイでは、2つの値が違います。BMZの仕様として維持します。

### キーモード

song.dbの`mode`とBMZのキーモードが違う譜面が、98,051譜面中11件あります。BMZは5鍵、song.dbは7鍵です。

- 10件はノーツのチャンネルを1つも含まず、1件はスクラッチ（16）だけを含みます。
- OpenLR2の`ParseBMSMETA`（`LR2_songmanage.cpp`）の規則で数えると5鍵になり、BMZと一致します。
- このsong.dbは、OpenLR2より前に登録された値を引き継いでいる可能性があります。原因は確かめていません。
- ノーツの無い10件では判定が発生しません。スクラッチだけの1件では、OpenLR2はsong.dbの7鍵でプレイするため、レーン配置が変わる可能性があります。

### ポーリングの間隔

OpenLR2の`ProcGame`は、前回の処理から2ms以上たっていないと何もしません（`Scene04_Play.cpp`の`POLLGAP`）。実際のプレイでは、ポーリングの時刻は環境と負荷で決まり、整数msを飛ばすことがあります。BMZのLR2と比較用のオラクルは、どちらも1msごとにポーリングします。

OpenLR2の判定は、ポーリングのたびに各レーンの先頭のノートを1つ処理します。このため、同じ時刻の打鍵でも、途中のポーリングの有無で結果が変わります。

| 例（同じレーンに2000msと2200msのノート、2202msにだけ押す） | 2000msのノート | 2200msのノート |
|---|---|---|
| 2201msにポーリングがある | 2201msで見逃しのPOOR | 2202msの押下でPGREAT |
| 2200msの次が2202ms | 2202msの見逃しの処理が押下を消費してPOOR | 押下が残らず、後で見逃しのPOOR |

- BMZのLR2は、上の1行目と同じ結果になります。
- この比較で確認しているのは、同じ1msごとのポーリングを与えたときの一致です。OpenLR2の実際のプレイで、ポーリングがmsを飛ばした場合の結果とは、上の例のように違うことがあります。
- 新規の実プレイの比較は、OpenLR2の計測版が記録した実際の判定の呼び出しを与えているので、そのプレイのポーリングの時刻での一致を確認しています。

### D-BATTLEとBATTLE AS

D-BATTLEとBATTLE ASは、比較の対象外です。OpenLR2は、DBATTLEで通常ノート・不可視ノート・LNだけを読み込みの途中で2P側へ複製し、地雷は複製しません。BMZは、読み込みの後の1P側の譜面をそのまま複製します。

### OpenLR2の未定義動作

OpenLR2はレーンのノートを100個単位の配列に置き、空きを時刻-1msのノートとして判定することがあります（地雷だけのレーン、最後のノートのBADから続く判定）。BMZはこの判定も再現しています。

動的な`#CONDITIONAL`を含む譜面は、この比較の対象外です。分岐を評価する前は、レーンの最後のオブジェクトと採点ノーツ数が決まらないので、BMZは空きスロットと処理済みノート数の上限を適用しません。時刻計算は枝ごとにOpenLR2に揃えていますが、この扱いは変えていません。

空きを使い切ると、OpenLR2は配列の外を読みます。結果は実行ごとに変わり、出力が壊れたり、ヒープ破壊で落ちたりします。
BMZは同じ場面を検出して印を付けるので、比較ではそのプレイを未定義動作として対象から外しています。合成プレイ6,500件中14件が該当し、実際の譜面で起きるのはまれです。

### `#RANDOM`と`#IF`の引数

OpenLR2は、`#RANDOM`と`#IF`を前方一致で見つけ、引数をCの`atol`で読みます。`#RANDOM 2 x`、`#RANDOM 1.0`、`#RANDOM2`、`#IF1`、`#IFEND`のような行では、選ぶ分岐と乱数の消費がOpenLR2と違います。分岐の解決は全ルール共通の読み込みが行います。LR2だけを変えると、選曲画面の譜面情報やほかのルールと分岐が食い違うため、合わせていません。

### 先頭がカンマの行

OpenLR2は、行頭のカンマを外してから読みます（`,#00111:01`はデータ行になります）。BMZはこの行を読みません。全ルール共通の読み込みの動作なので、合わせていません。

### 比較できない譜面

- OpenLR2自身が読み込めない譜面（`ParseBmsFile`がアクセス違反で落ちる2譜面）
- BPMが0になり、OpenLR2の時刻が無限大・NaNになる譜面
- ノーツの無い譜面。OpenLR2は判定幅とゲージ表を設定しないので、プレイは比べず、オブジェクトの時刻だけを比べます

## 再現の手順

OpenLR2のソースを置いたフォルダとそのビルド済みライブラリ、OpenLR2のsong.dbと保存リプレイが必要です。
コマンドはリポジトリのルートで実行します。各コマンドの詳細は[scripts/legacy-compare/README.md](../scripts/legacy-compare/README.md)にあります。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\legacy-compare\build_openlr2_oracle.ps1 -SourceDirectory <無改変のv261101をビルドしたツリー>
```

```powershell
cargo build -p bmz-gameplay --example legacy_compare --locked --offline
```

```powershell
python scripts/legacy-compare/oracle_vs_bmz.py --results .local/legacy-parity-mines --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/oracle-vs-bmz-submission --tolerance 0 --openlr2 <OpenLR2のフォルダ>
```

```powershell
python scripts/legacy-compare/loader_vs_oracle.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/loader-all --jobs 10 --openlr2 <OpenLR2のフォルダ>
```

```powershell
python scripts/legacy-compare/fuzz.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/fuzz-1 --count 500 --seed 1 --jobs 10
```

`--openlr2`には、OpenLR2のインストール先（`LR2files`がある場所）を渡します。環境変数`OPENLR2_DIR`でも指定できます。`-SourceDirectory`は環境変数`OPENLR2_SOURCE_DIR`でも指定できます。
`--results`には、`compare.py`で保存リプレイを列挙した結果のディレクトリを渡します。合成プレイはseed 1〜4、件数500・1,000・2,000・3,000で上の表の結果になります。

### Air -GOD-の判定照合テスト

`legacy_matches_openlr2_recorded_judgement_of_air_god`（bmz-gameplay）は、OpenLR2が実際に記録した3,418件の判定を照合します。譜面は第三者のもの、リプレイは個人のプレイなので、CSVはリポジトリに入れていません。環境変数`BMZ_LEGACY_AIR_GOD_DIR`にCSVのフォルダを指定したときだけ走り、未指定なら飛ばします。

CSVは、OpenLR2のオラクルと保存リプレイから作ります。`--chart`は`air7god.bme`、`--replay`はそのプレイの`.lr2rep`です。

```powershell
python scripts/legacy-compare/air_god_csv.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --chart <air7god.bmeのパス> --replay <.lr2repのパス> --output <CSVの出力先>
$env:BMZ_LEGACY_AIR_GOD_DIR = '<CSVの出力先>'
cargo test --package bmz-gameplay --lib air_god
```

出力は`air_god_notes.csv`（RANDOMなしで読んだノートの時刻）、`air_god_presses.csv`（押下）、`air_god_judgements.csv`（記録された判定）です。
