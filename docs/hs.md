# ハイスピード

BMZのハイスピードは、基準方式のNormal / Classic / LR2と、表示時間を基準にする
Floatingを組み合わせて扱います。HS-FIXはこれとは別にBPM基準を選択します。

[LOCAL BATTLE](controls.md#local-battle)では、両者がそれぞれ5K / 7Kの設定を使います。
左右のE1とE2の操作は、同じ側のHS、緑数字、SUDDEN+、LIFT、HIDDEN+に反映されます。

## 設定

設定画面の`HS CONFIG`には次の6種類があります。

| 設定 | 基準方式 | Floatingの扱い |
| --- | --- | --- |
| `NORMAL` | Normal | 無効 |
| `CLASSIC` | Classic | 無効 |
| `FLOATING` | Classic | 常時有効 |
| `NORMAL+FLOATING` | Normal | プレイ中に切替可能 |
| `CLASSIC+FLOATING` | Classic | プレイ中に切替可能 |
| `LR2` | LR2 | 無効 |

既定値は`CLASSIC+FLOATING`です。HS設定を保存していないprofileもこの設定として読み込み、
直接倍率とFloatingを使います。

profileでは、基準方式を`base_hispeed`、Floatingの扱いを`floating_policy`、
Normalの段階を`normal_hispeed_level`に保存します。直接倍率は`classic_hispeed`、
Floatingの目標緑数字は`floating_target_green`に保存します。旧名の`hispeed`、
`target_green_number`、`hispeed_step_nhs`、`hispeed_step_fhs`は読込時の別名として
受け付けます。

## Classic

Classicは`classic_hispeed`の倍率をそのまま使い、HS-FIXでは変換しません。
倍率の範囲は`0.01..=20.0`です。操作刻みは`classic_hispeed_step`で、既定値は0.25、
設定範囲は`0.01..=1.00`（0.01単位）です。

HS値の直接操作（プレイ中、選曲画面、設定画面）は結果を0.01単位へ丸めます。
f32の加算誤差で`2.30`が`2.2999995`のようにならず、刻み通りの値を保ちます。
skinのHS表示（`NUMBER_HISPEED` 310 / 311、LR2 HS）も0.01単位へ四捨五入してから
整数部と小数部に分けます。

## LR2

LR2はClassicと同じ直接倍率で、`classic_hispeed`と`classic_hispeed_step`を
CLASSICと共有します。Floatingは使えません。profileの`base_hispeed`は`Lr2`、
`floating_policy`は`Disabled`になります。

HS-FIXが`OFF`のときはClassicと同じです。HS-FIXが`OFF`以外ではLR2のHS-FIXと
同じく、`classic_hispeed`をBPM150での倍率として扱います。HS-FIXの基準BPMで
ノーツが流れる速さは、BPM150・同じHS値と一致します。

```text
effective_hispeed = classic_hispeed * 150 / (hsfix_base_bpm * playback_rate)
```

- HS操作、設定UIでの変更、profileへの保存、skinのHS表示
  （`NUMBER_HISPEED` 310 / 311、LR2 HS）は`classic_hispeed`の値で行います。
  HS操作は実効倍率ではなくこの値を0.01単位で刻むため、実効倍率との往復で表示がずれません。
  たとえばMAX BPM 300の譜面でHS 3.00は実効倍率1.50で、表示と保存は3.00のままです。
- `NUMBER_DURATION`等の表示時間と緑数字は実効倍率から求めます。
- 基準BPMは次節「HS-FIX」の表と同じ定義を使います。LR2のMAX/MIN BPMはノーツのある
  BPMだけで決まるが、BMZは初期BPMとBPM変化イベント全体で決めます。
- プレイ中にCLASSICとLR2を切り替えた場合は、表示中のHS値を保ったまま実効倍率を
  求め直します。CLASSICとLR2でHS値を共有するため、同じ値でもHS-FIX使用時の速さは変わります。
- skinの基準方式 (1900 / 1916)はClassicと同じ`0` / `CHS`で、`1918`だけが`5=LR2`です。

LR2のHS-FIXの倍率は`150 / 基準BPM`です。

## Normal

Normalは1〜20の段階を持ちます。各段階はレーンカバーとLIFTを除外した全レーンの
目標緑数字に対応します。

| 段階 | 緑数字 | 段階 | 緑数字 | 段階 | 緑数字 | 段階 | 緑数字 |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1200 | 6 | 600 | 11 | 440 | 16 | 340 |
| 2 | 1000 | 7 | 550 | 12 | 420 | 17 | 320 |
| 3 | 800 | 8 | 500 | 13 | 400 | 18 | 300 |
| 4 | 700 | 9 | 480 | 14 | 380 | 19 | 280 |
| 5 | 650 | 10 | 460 | 15 | 360 | 20 | 260 |

段階を変更すると、その時点の基準BPMとSCROLL/SPEED倍率から実際のHS倍率を
再計算します。SUDDEN+、LIFT、HIDDEN+の量はNormalの計算に含めません。

FloatingからNormalへ戻すときは、現在のHS倍率から全レーン緑数字を求め、最も
近い段階を選びます。同距離は速い側、つまり小さい緑数字を選びます。ただし700〜500の
50刻み区間では、速い側の緑数字に30を加えた位置を境界にします。たとえば580は550、
581は600へ変換します。

## Floating

Floatingは`floating_target_green`を保つように、BPM、SCROLL/SPEED倍率、
SUDDEN+、LIFTからHS倍率を逆算します。緑数字の範囲は`1..=6000`、既定値は300です。
HIDDEN+は可視レーン長を変えないため計算に含めません。

HS倍率の直接操作は`floating_hispeed_step`刻みで行います。既定値は0.50、設定範囲は
`0.05..=1.00`（0.05単位）です。緑数字、SUDDEN+、LIFT、またはカバー表示を操作して再計算が起きる
までは、直接操作した倍率を維持します。

切替可能な設定で基準方式からFloatingへ入るときは、現在の見た目から緑数字を取得
して`floating_target_green`にします。FloatingからClassicへ戻る場合は現在の倍率を
維持します。FloatingからNormalへ戻る場合は前節の規則でNormal段階へ変換します。

LIFTとHIDDEN+が両方有効な場合、`E1 hold + E2`は両者の操作対象切替を優先します。
それ以外では、Floatingが「切替可能」の設定でのみ基準方式との切替を行います。

## HS変更方式

プレイ中のE1 hold + 鍵盤とLeft / Rightで、Classic / LR2 / Floatingの倍率を変えるときの
変更量は`hispeed_change_type`で選びます。既定値は`Fixed`で、保存していないprofileも`Fixed`として
読み込みます。変更方式、比率、ClassicとFloatingの変更幅は操作するキー数ごとに保存します。
同じ設定をほかのキー数にも使う場合は、[キー数別設定](settings.md#プレイ)で項目ごとにコピーできます。

| 方式 | 1回の変更量 |
| --- | --- |
| `Fixed` | Classic / LR2は`classic_hispeed_step`、Floatingは`floating_hispeed_step` |
| `Ratio` | プレイ開始時のHS × `hispeed_change_ratio` |

`hispeed_change_ratio`はClassic / LR2 / Floatingで共有します。既定値は0.25、範囲は
`0.01..=10.00`（0.01単位）です。たとえばプレイ開始時のHSが3.00で比率が1.00なら、
3.00 → 6.00 → 9.00と変わります。

- 基準にするHSは、プレイ画面に入った時点の表示上のHS値です。LR2 + HS-FIXでは
  `classic_hispeed`の値を使い、操作も表示上のHS値に対して行います。
- 基準はプレイ中に変わりません。変更したHSはprofileへ保存するため、次のプレイ
  （リトライやコースの次の曲を含む）では変更後のHSが基準になります。`Ratio`では、
  保存時にClassicの0.25刻みへの丸めを行わず、表示上のHS値をそのまま保存します。
- 曲のロード中は、選曲時の情報から求めた仮のHSで操作を表示します。実譜面の準備ができた
  時点で、実際のプレイと同じ規則で初期HSと基準を求め直し、ロード中の操作を最初から
  適用し直します。実譜面の準備後は、ロード中の表示時間と緑数字にもREADYと同じく、
  スキンの `playstart` による開始前の時刻に表示調整を加えた位置のBPM、SCROLL、
  実効SPEEDを反映します。初期HSと開始前の操作には表示調整を加えません。
  0秒にBPM変更がある場合も、HS-FIXのSTARTは
  ヘッダの初期BPMを使います。MAINの基準BPMでHSを再計算するときは、倍率を二重に掛けません。
- 変更量は0.01単位に丸めます。操作後のHSは他の操作と同じく0.01単位に丸め、
  `0.01..=20.0`に収めます。
- HS-FIXの設定とは連動しません。beatorajaの「HI-SPEED変化間隔」は、HS-FIXが有効なときだけ
  基準HSとの積を変化量にしますが、BMZでは`Ratio`を選んだときにHS-FIXによらず比率を使います。
- Normalの段階操作、選曲画面のHS変更、操作できるカバーがないときのカバー操作による
  HS操作は、`Ratio`でも`Fixed`の刻みを使います。選曲画面で固定の刻みを使うのはbeatorajaと同じです。

## 計算式

BMZの表示時間計算は次の式を使います。

```text
visible = 1.0 - lane_cover - lift
duration_ms = 240000 / bpm / hispeed / scroll_multiplier * visible
green_number = round(duration_ms * 0.6)
```

Floatingの逆算は次のとおりです。

```text
hispeed = 240000 * visible * 0.6
          / (floating_target_green * bpm * scroll_multiplier)
```

Normalも同じ逆算式を使うが、`visible = 1.0`、目標緑数字は段階表の値とします。
計算後の倍率は`0.01..=20.0`に収めます。現在位置のSCROLL/SPEED倍率が正でない
場合は譜面先頭の正の倍率、それも利用できなければ1.0を使います。

`scroll_multiplier`は現在位置のSCROLL倍率とSPEED値の積です。ノーツ描画、緑数字、
HSの初期値と再計算で同じSPEEDを使います。描画では現在のSPEEDがレーン全体に掛かります。
小数BPMにFREQを適用する場合は、速度を掛けてから表示時間の計算に使う精度へ丸めます。
ロード中とREADYで表示位置のBPMが変わると、緑数字とHS-FIXのカバー補正もその位置に合わせて更新します。

beatoraja 0.9.0に合わせ、`#SPEED`（SPチャンネル）を指定した譜面では最初の指定値を
曲の冒頭から使います。指定がなければ1.0、最後の指定以降はその値で固定です。
前後の指定の間は、小節長の変更を含む譜面上の拍位置で線形補間します。
たとえば4拍の間に1.0から3.0へ変わる場合、2拍進んだ位置で2.0になります。
初打の前に余白を加えても、元の小節の中で同じ拍位置に対応する倍率は変わりません。
リプレイ入力枠、秒線、判定範囲、CONSTANTで切り詰めたLNの端も、ノーツと同じ拍位置に合わせます。
BPMが変わると1秒間に進む拍数が変わり、STOP中は補間も止まります。
負BPMの折り返しやSCROLLによる逆方向の移動は、補間に使う拍位置には影響しません。
同じ時刻に複数の指定がある場合はその時刻から最後の指定を使います。
CONSTANT中はSPEEDを1.0として扱い、SCROLLだけを掛けます。

skinの`NUMBER_DURATION` (312)には導出した表示時間、
`NUMBER_DURATION_GREEN` (313)には緑数字を渡します。CONSTANTは導出した表示時間を
表示境界に使い、`constant_fade_ms`は`-1000..=1000ms`の範囲で境界前後を
フェードさせます。LNとフリーゾーンは始点が表示境界に入ると現れ、胴体はその境界の譜面位置まで伸びます。
LN・CN・HCN・HLNの実際の終端が境界より先にある間は、終端画像の領域まで胴体を描きます。
STOPや低速スクロールで境界がレーンの途中にあっても終端画像は表示しません。
終端が境界に達した時点から、通常の終端表示設定を適用します。
Practiceの区間プレビューと区間プレイではCONSTANTを無効にします。

選曲画面の`NUMBER_DURATION`と`NUMBER_DURATION_GREEN`は、選択中の譜面に適用される
キーモードの「ノーツ表示時間」と、その時間に対応する緑数字を返します。
設定の「ノーツ表示時間」は`floating_target_green`から換算した値です。
ハイスピード方式やレーンカバーの設定にかかわらず、この値を使います。

Decide画面の312・313は、これから開始する譜面に適用するキーモードの設定から同様に求めます。
Luaスキンの読み込み時と描画時で共通の値を使います。

## HS-FIX

HS-FIXの選択肢とBPM基準は次のとおりです。

| option | BPM basis |
| --- | --- |
| `OFF` | 初期BPM |
| `START BPM` | 初期BPM |
| `MAX BPM` | 初期BPMとBPM変化イベントの最大BPM |
| `MAIN BPM` | Tap / LN始点ごとの`BPM × SCROLL × SPEED`が最も多い値 |
| `MIN BPM` | 初期BPMとBPM変化イベントの最小BPM |

MAIN BPMの集計対象はTapとLN始点です。ノーツ位置の`SCROLL`が正のものだけを数え、負値と0は除外します。
BPM、SCROLL、SPEED、および積が有限かつ正でないノーツも除外します。SPEEDは各ノーツの拍位置で評価します。
SPEED指定からの拍の差は譜面読み込み時の精度で求め、離れた小節で同じ配置を繰り返しても同じ倍率として数えます。
CONSTANT有効時は集計でもSPEEDを1.0として扱い、CONSTANTを切り替えたときはMAINの基準値を更新します。

`FLOATING`はHS-FIXにかかわらずFloatingで開始します。Floating無効の`NORMAL`、`CLASSIC`、
`LR2`は常に基準方式で開始します。切替可能な2設定は、HS-FIXが`OFF`なら
基準方式、その他ならFloatingで開始します。

Floatingの再計算は、READY前と曲タイマー開始前には選択したHS-FIXの基準BPM、
曲開始後には現在BPMを使います。Normalの初期倍率は開始時の基準BPM、段階操作時は
その時点のBPMを使います。LR2は基準BPMから求めた実効倍率をプレイ中に固定し、
BPM変化では再計算しません（前述のLR2を参照）。

MAINの基準値にはSCROLL / SPEEDを含むため、MAINを基準に初期HSやカバー変更後のHSを
求めるときは、現在位置のSCROLL / SPEEDを追加で掛けません。
曲開始後に現在BPMを基準として再計算するときは、その位置のSCROLL / 実効SPEEDを掛けます。

設定UIと選曲中の巡回順は次のとおりです。

```text
OFF -> START BPM -> MAX BPM -> MAIN BPM -> MIN BPM -> OFF
```

play skinの`event_index(55)`は`0=OFF`, `1=START`, `2=MAX`, `3=MAIN`,
`4=MIN`です。

## 操作

曲中にHS倍率が変わると、表示用のHS倍率を既定150msでeaseOutCubic（`1 - (1 - t)^3`、`t`は経過時間の割合）で補間します。
ノーツ・LN・地雷・小節線などの描画位置は、最初に速く動き、終わりに向けて減速します。
「BMZ メニュー → プレイ → 表示」の最後にある「HS変更時のアニメーション時間」で、0〜1000msに変更できます。
0msでは即座に反映します。保存先はプロファイルの `lane.hispeed_transition_ms` で、全キーモード共通です。
設定は演奏中もすぐに反映し、移動中なら現在位置から変更後の時間でつなぎ直します。
0msへ変更するとその場で移動を完了します。時間は再生速度にかかわらず実時間で測ります。

HS・緑数字の設定値は即座に反映します。判定と音声はそれぞれの時計で進めます。表示する位置だけを補間し、
途中で再操作した場合はその時点の表示倍率から新しい倍率へつなぎます。初期表示とリトライ・Viewer seekでは
新しい演奏の倍率から開始します。BPM・SCROLL・SPEEDの変化にこのHSアニメーションは適用しません。

主な操作は次のとおりです。詳細は`docs/controls.md`を参照してください。

| 操作 | 動作 |
| --- | --- |
| `Left` / `Right` | Normalは段階を変更、Classic/Floatingは設定刻みで倍率を変更 |
| `Up` / `Down` | SUDDEN+表示中はSUDDEN+、非表示中は有効なLIFT/HIDDEN+を変更 |
| `E1 hold + E2` | LIFT/HIDDEN+両方有効時は操作対象を切替します。それ以外は許可されたFloating切替 |
| `E1 hold + 鍵盤` | Left/Rightと同じ方式で速度を変更 |
| `E2 hold + 鍵盤` | Floatingが利用可能なら緑数字を変更 |
| `E2 hold + Scratch Up/Down` | Floatingが利用可能なら緑数字を変更 |
| `E1 double press` | SUDDEN+が有効な場合だけ表示を切替 |

9Kでは、E1 hold + KEY8 / KEY9はUp / Downと同じカバー操作です。
E2 hold + KEY8 / KEY9はE2 hold + Up / Downと同じ1刻みの微調整です。
長押しの連続移動も共通です。詳細は[レーンカバーとHS](controls.md#レーンカバーとhs)を参照してください。

HIDDEN+を操作対象にした場合は、カーソルキーと`E1 hold + Scratch Up/Down`の
どちらでもUpで量を増やし、Downで減らします。

SUDDEN+が無効または非表示でLIFT/HIDDEN+も無効な場合、カバー操作は仮想的な
SUDDEN+=0操作として扱います。HS Auto AdjustがOFFならデジタル入力は現在方式の速度
操作、アナログ入力は1 tickあたり倍率0.01の操作になります。HS Auto AdjustがONの
Floatingでは、SUDDEN+=0、LIFT=0として再計算だけを行います。無効なカバー値は変更・
保存しません。

Floating無効の設定では緑数字操作を受け付けません。Floating固定の設定では
切替操作を受け付けません。Courseの`NoSpeed`制約中は、速度、緑数字、レーンカバーの
操作をすべて無効にします。

## スキンの参照ID

| ref | kind | meaning |
| ---: | --- | --- |
| 1900 | number / event_index / text | numberは`0=基準方式`, `1=Floating`です。textは`CHS` / `NHS` / `FHS` |
| 1901 | number / option | Floating active flagです。`0=OFF`, `1=ON` |
| 1902 | number | Floating中は固定目標緑数字、それ以外は現在緑数字 |
| 1916 | number / event_index / text | 基準方式です。`0=Classic`, `1=Normal`です。textは`CHS` / `NHS` |
| 1917 | number / event_index | Normal段階`1..=20` |
| 1918 | number / event_index / text | 6設定のindexと設定名 |

ref 1918は`0=NORMAL`, `1=CLASSIC`, `2=FLOATING`,
`3=NORMAL+FLOATING`, `4=CLASSIC+FLOATING`, `5=LR2`です。

E1/E2操作に連動する共通HSパネルには、押下中option `1928`、共通press / hold timer
`19008`、共通release timer `19009`を使えます。詳細は`docs/skin.md`を参照してください。

## BMSの負のBPM

BMS系譜面でチャンネル08が負の `#BPMxx` を参照すると、LR2互換で絶対値を
テンポとして使います。たとえば `-83` は83 BPMでノーツ・BGM・STOPの時刻を
計算し、BPM表示にも83を使います。
SCROLLの倍率変更と負のBPMの折り返しには、ティックの端数を含む譜面位置を使います。
プレイ中は負のBPMが発生した位置でのSCROLL適用後の座標を基準に、ノーツ・LN・小節線の描画位置を
折り返します。正のBPMへ変わっても折り返しは続き、次の負のBPMで基準位置を
更新します。手動判定も同じイベントを境界として時刻を折り返します。
HLNは始点の見逃しや早離しで採点が済んでも、保持処理が続く終端まで胴体を表示します。

BMZの開始余白はノーツと負のBPMイベントの両方に適用します。再生時刻が厳密に
0のイベントはテンポを変更し、折り返しは発動しません。

## 実装入口

- Configと段階表: `crates/bmz-player/src/config/profile_config/`, `config/play.rs`
- Session初期化: `crates/bmz-player/src/screens/play_session/`
- プレイ中操作と再計算: `crates/bmz-player/src/app/play_support/`
- 表示時間とSCROLL/SPEED: `crates/bmz-player/src/screens/play_snapshot/`
- Skin refs: `crates/bmz-render/src/skin/`
