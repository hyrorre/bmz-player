# ルールモード

BMZの`RuleMode`は、判定窓、判定ランク、ゲージ、コンボ、score / replay
の保存キーを切り替えるための設定です。元譜面のキー数ごとに`[source_options.7k]`などの`rule_mode`に保存し、
score DB / replay slotでも別条件として扱います。

画面上のルール名は beatoraja / LR2oraja / DX / LR2 です。設定や保存データの値はそれぞれ `Beatoraja` / `Lr2Oraja` / `Dx` / `Lr2` です。

互換確認の基準は次のコミットです。

- beatoraja `93e704d9eedcb3b52e558f6581c00d6077ceb639`。[JudgeManager](https://github.com/exch-bms2/beatoraja/blob/93e704d9eedcb3b52e558f6581c00d6077ceb639/src/bms/player/beatoraja/play/JudgeManager.java)
- LR2orajaの `lr2oraja` ブランチ `c1c8e4e0148abd318a9375de1631227cc383d0e4`。[JudgeManager](https://github.com/wcko87/lr2oraja/blob/c1c8e4e0148abd318a9375de1631227cc383d0e4/src/bms/player/beatoraja/play/JudgeManager.java)
- LR2oraja Endless DreamのDX MODE `3bc4b9b40dc6a44f7ebf0594a6ec1b8ffb7370fe`。[JudgeManager](https://github.com/rian-eimu/lr2oraja-endlessdream/blob/3bc4b9b40dc6a44f7ebf0594a6ec1b8ffb7370fe/core/src/bms/player/beatoraja/play/JudgeManager.java)
- OpenLR2 `v261101`（`4ae445a`）。LR2の読み込み・判定・ゲージの基準です。比較の方法と結果は[legacy-openlr2-parity.md](legacy-openlr2-parity.md)にあります。

## モードの概要

単曲の手動プレイとリプレイ再生では複数ルールで同時に採点できます。主ルールが音・表示・動的な譜面分岐・プレイ終了を決めます。追加ルールは同じ配置、分岐、補正済みの入力を使い、ノート消費・長押し・ゲージをそれぞれ計算します。追加ルールのゲージが先に閉店した場合はその成績を固定し、主ルールのプレイを続けます。最終ノーツ処理後の終了操作でも、比較ルールは追加入力なしで自身の判定窓まで採点します。主ルールの手動中断・閉店で未確定の比較ルールを打ち切った場合は「途中終了」と表示します。

主ルールと追加ルールは[元譜面のキー数ごとに設定](settings.md#プレイ)します。7Kを9Kに変換して遊ぶ場合も、比較用のルールは7Kのタブで選びます。`#RANDOM`の選択やLR2による再読み込みでキー数が変わっても、比較ルールと判定アルゴリズムはライブラリ登録時のキー数から選びます。主ルールと同じルールを選んでいても、同じ採点を二重に行うことはありません。

単曲リプレイの主ルールは[録画の情報](score-persistence.md#リプレイファイル)から決まります。比較には現在の「採点するルール」で自分でチェックしたルールを使います。現在の主ルールに自動で付くチェックだけでは比較に加わりません。再生後のリザルトで KEY4 / F7 を押すと各ルールの成績を確認できます。どの成績も保存しません。

beatoraja・LR2oraja・DX・LR2のどれも主ルールと比較ルールに選べます。LR2とほかのルールを組み合わせる場合も、主ルールで読み込んだ譜面を全ルールで使います。たとえば、主ルールがbeatorajaなら、LR2の比較採点もbeatorajaが加えた開始前の余白を含む時刻で行います。LR2を主にすると、ほかのルールもOpenLR2の読み込みで決まった時刻と配置を使います。比較側を主ルールにして同じ曲をプレイした場合とは、ノート数や時刻、配置が異なることがあります。

LR2を比較側にしたときも、LR2がヘッダーを読み取れるBMS・PMSでは[LR2の判定幅](#読み込みと判定幅)を使います。`#DEFEXRANK`があっても`#RANK`を参照し、未指定ならNORMALです。動的分岐の前後とリザルトでも同じ値を使います。BMSONや、LR2で動的分岐を読み取れずBMZのヘッダーを使う譜面では、通常の読み込みで得た判定ランクを使います。

LR2を主にしたときも、beatorajaとLR2orajaの比較には通常の読み込みで決まる判定ランクを使います。`#DEFEXRANK`が有効ならその値を使い、DXの判定幅は固定です。`#TOTAL`も各ルールの読み方に従います。たとえば`#TOTAL 160.5`をLR2が整数の160として読み取っても、ほかのルールは元の160.5を参照します。

先頭のBOMでLR2から`#RANDOM`が見えず、単独での読み込み結果が異なる場合も、比較には実際に演奏する分岐のヘッダーを使います。LR2の読み込みで同じレーンのノートが時刻順に並ばない場合は、従来ルールの比較側だけ時刻順に並べます。ノートの時刻・配置・IDと、同時刻のノートの順序はそのままです。

LR2の読み込みで地雷がLNに置き換わると、LR2が数えたノート数と判定できるノート数が異なることがあります。ほかのルールでは共有した譜面の採点対象を数え、CN・HCNの終端も加えてスコアの分母を決めます。動的分岐では分岐後のノート数で分母を更新し、ゲージの計算には各ルールの開始時のノート数を使い続けます。

LR2の読み込みで7鍵と判定した後、選んだ分岐に2P側のノートが残る場合があります。従来ルールの比較では、演奏するレーンだけを判定し、ノート数と採点の終了時刻もその範囲で決めます。HLNやFREE ZONEも同様です。

コース（リプレイを含む）・Practice・Autoplay・Viewer・対戦相手を持つプレイは単一ルールです。比較成績はそのリザルトでだけ参照できます。[保存とIR送信](score-persistence.md#通常プレイのベスト更新条件)は主ルールの条件に従います。

| item | beatoraja | LR2oraja | DX | LR2 |
| --- | --- | --- | --- | --- |
| 主な参照 | beatoraja | LR2oraja | LR2oraja Endless Dream DX MODE | OpenLR2 |
| 判定property | key mode別`JudgeProperty` | `JudgeProperty.LR2` | 9K（PMS 5K含む）は`JudgeProperty.POP`、それ以外は`IIDX` | OpenLR2のRANK別の4段階（[LR2](#lr2)） |
| ゲージproperty | key mode別`GaugeProperty` | 既定は`GaugeProperty.LR2`、コース・Practiceの明示指定を優先 | 9K（PMS 5K含む）はPOP用、それ以外はIIDX用gauge | OpenLR2の単曲ゲージとコースゲージ |
| `#RANK`未指定 | 75%（PMSは70%） | 75% (`#RANK 2`相当) | 固定窓のため無視 | `#RANK 2`相当 |
| `#RANK 4` | 125% (`PMS`は133%) | 75% (`#RANK 2`相当) | 固定窓のため無視 | `#RANK 2`相当 |
| `#EXRANKxx` / chA0 | importはするがruntimeでは無視 | importはするがruntimeでは無視 | 固定窓のため無視 | 無視 |
| MultiBad | 無効 | 有効 | 有効 | 有効（OpenLR2の再帰による連続判定） |
| LN start late BAD抑制 | 無効 | 有効 | 有効 | 有効 |
| BAD消費 | 消費 (`PMS`だけ非消費) | 消費 | 9Kは非消費、それ以外は消費 | 消費 |
| EmptyPoor combo break | 5K / 10K / 9Kだけbreak | 継続 | 9Kはbreak、それ以外は継続 | 継続 |
| CN/HCN早離し猶予 | 9Kは200ms、それ以外は0 | 0 | 9Kは165ms、それ以外は0 | 0 |
| score / replay保存 | `rule_mode=Beatoraja` | `rule_mode=Lr2Oraja` | `rule_mode=Dx` | `rule_mode=Lr2`（IRへは、条件を満たす単曲をBMS-IRにだけ送信） |

DX固有のIR抑制はBMZ公式IR / rianIRには適用しません。
BMS-IRは対応rule modeの制約によりDXを送信対象にしません。
LR2のスコアはローカルに保存し、BMS-IRへは[IR送信条件](score-persistence.md#lr2ルールのスコア)の範囲だけを送ります。

## LR2

元から9鍵の `.pms` と、登録時に `#FP/DSC` を認識したBMSもこのルールを使えます。[9鍵の読み込み](legacy-judge.md#lr2ルールでの9鍵)では `#RANK` のみで判定幅を決め、`#TOTAL` を整数として読みます。たとえば `#RANK 0` と `#DEFEXRANK 100` が併記されたPMSのPGREAT幅は±8msです。

BMS-IRへ送れるプレイの範囲は[IR送信条件](score-persistence.md#lr2ルールのスコア)を参照してください。

LR2は従来のLR2系に近い単曲判定を選べるモードです。タイミング判定には入力とノートをそれぞれ整数ミリ秒に変換した値を使います。ただし見逃しと地雷の判定は、OpenLR2と同じく整数ミリ秒の時刻と倍精度のノート時刻を比べます。整数ミリ秒のわずかに手前の時刻では、倍精度の引き算の丸めにより、µs単位の時刻で比べた場合より1ミリ秒遅く確定することがあります。キーとスクラッチには同じ判定幅を適用します。

OpenLR2との読み込み・判定・ゲージ・CustomIRの送信値の一致は、[legacy-openlr2-parity.md](legacy-openlr2-parity.md)で検証の方法と結果をまとめています。

10K・14Kの[DP FLIP](legacy-judge.md#dp-flip)では、左右を入れ替えた先の配置を使います。片側または両側のS-RANDOM・S-RANDOM-EXにも対応します。

[LOCAL BATTLE](controls.md#local-battle) では、両者とも元の5K・7Kの判定幅を使います。S-RANDOMの配置は、譜面の分岐が決まった後に左右それぞれに[BMZ方式で適用](legacy-judge.md#s-randomの配置)します。

判定エンジンの構成、1ミリ秒ポーリングの処理順、入力の種類（手動、リプレイ、AUTO、G-BATTLE）ごとの扱い、譜面の読み込み、閉店、BMZ拡張（CN / HCN / HLN、FREE ZONE、POTION、動的な`#CONDITIONAL`、BPM反転）の判定は、[legacy-judge.md](legacy-judge.md)が定めます。この節は、判定幅、ゲージ、地雷の数値と規則を定めます。

### 読み込みと判定幅

LR2のBMS読み込みは、OpenLR2（`LR2_bmsload.cpp`の`ParseBmsFile`）と同じ手順で譜面の本文を読み直します。時刻の計算、オブジェクトの並び順、LNの組み立て、不要なノートの破棄、キーモードの決め方も、OpenLR2に合わせます。手順は[legacy-judge.md](legacy-judge.md#openlr2の読み込みの手順)を参照してください。

判定幅には`#RANK`を使い、`#DEFEXRANK`は適用しません。LNの種別は、他のルールと同じく譜面の定義とLNの設定（AUTO / FORCE）で決まります。既定のAUTO LNでは、種別を定義していないLNは通常のLNになり、OpenLR2と同じ判定になります。スコアとリプレイも、他のルールと同じくLNの設定に応じたキーで保存・検索します。CN / HCN / HLNなどのBMZ拡張の判定は、[legacy-judge.md](legacy-judge.md#lnとbmz拡張)を参照してください。新規プレイのBMS分岐・対応するRANDOM配置にはLR2乱数を使い、seedをリプレイへ保存します。

| BMSの #RANK | PGREAT | GREAT | GOOD |
| --- | ---: | ---: | ---: |
| 0 | 8 ms | 24 ms | 40 ms |
| 1 | 15 ms | 30 ms | 60 ms |
| 2、4、未指定 | 18 ms | 40 ms | 100 ms |
| 3 | 21 ms | 60 ms | 120 ms |

BADは200 ms以内です。早押しでBAD範囲外かつ1,000 ms未満なら空POORとなり、ノートは残ります。タップにBADが付くとそのノートを消費し、同じ押下で次のノートも通常判定に入る場合は続けて判定します。LNは終点よりGOODの幅を超えて早く離すとBADになり、それ以外では始点の判定を使います。早離しかどうかは整数ミリ秒の差で決め、始点のキー音を止めるのも早離しのときだけです。

判定エンジンは、押下を評価する時点で同じレーンの先頭ノートが期限切れなら、そのノート1個をPOORとして押下を消費します。タップBADでの後続判定とは区別します。

### スクラッチの上下方向

スクラッチの上下2方向は、OpenLR2の入力処理（`En_input.cpp`）と同じく、ポーリングごとに1つのキー状態へまとめて判定します。

- そのポーリングに押下があれば、最後の押下を判定します。同じ方向を後で離していても、押下は判定します。
- 押下を判定した後、どちらの方向も押していなければ、最後の解放も続けて判定します。同じポーリングで押して離した入力は、押下、解放の順に処理します。
- 押下がなく、どちらかの方向を押している間は、何も判定しません。一方の方向を離しても、もう一方を押している間はLNの早離しになりません。
- 押下がなく、どちらの方向も離したときは、最後の解放を判定します。LNを始めた方向とは関係なく、早離しの判定をします。
- 解放の後に別の方向の押下が同じポーリングに届いた場合は、押下だけを判定します。解放は判定しません。

LNを最後まで処理したとき、終点のキー音は鳴らしません。

NO GOOD / NO GREATとLR2を併用した場合は、LNの始点見逃し期限と早離し許容に、有効なPGREAT / GREAT / GOOD帯の最大幅を使います。これはBMZのコース制約との併用仕様です。HLNの見逃しは専用の保持状態処理が担当します。

### 地雷

地雷は、OpenLR2と同じくレーン内のノート列に並べて処理します。

- 地雷がレーンの先頭にある間は、その後ろのノートを判定しません。地雷より前の押下でも後ろのノートの空POORにはならず、キー音も鳴りません。
- 地雷の時刻よりGREAT幅未満早い押下（`地雷時刻 - 押下時刻 < GREAT`）で被弾します。被弾した押下は消費され、同じ押下で後ろのノートは判定しません。
- 地雷の時刻を過ぎた最初のポーリングで、押下中または保持中なら被弾します。その時点で離していれば被弾せずに通過します。
- タップBADの連続判定で、次の地雷がBAD幅内にあれば、同じ押下で地雷も処理します。
- 被弾すると、ダメージ値をそのままゲージから引きます。POORの件数とBPに1を加えます。コンボ、EXスコア、処理済みノート数、コンボブレイク（CB）は変わりません。
- ダメージ値はOpenLR2と同じく、`#BASE 62` より後の行では62進数、それより前の行と `#BASE 62` のない譜面では36進数として読みます（例: `#BASE 62` の後の `zz` は3843）。動的`#CONDITIONAL`を含む譜面も、OpenLR2の時計で読む場合（LR2ルールの新しい記録）は同じで、`#BASE 62` より後の `0a` は36、`zz` は3843です。BMZの時計のまま読む場合（BMSONの動的分岐、判定の版が7以前のリプレイなど）は、BMZの読み込みと同じく常に36進数です。

### 総ノーツ上限と空きスロット

OpenLR2の処理済みノート数（`note_current`）の上限と、レーン末尾の空きスロットも再現します（`judge/engine/legacy/cap.rs`）。規則は[legacy-judge.md](legacy-judge.md#総ノーツ上限と空きスロット)を参照してください。

### ゲージ

GROOVE / HARD / HAZARD / EASYのゲージは、OpenLR2の単曲ゲージ（`judge_damage`と`ApplyJudgeNote` / `ApplyJudgeMine`）と同じ式・同じ順序で、倍精度で計算します。HAZARDはOpenLR2のDEATHにあたります。単曲のASSIST EASY / EX-HARDはOpenLR2にないBMZのゲージで、LR2oraja方式のままです。コース（段位を含む）のゲージは[コースのゲージ](#コースのゲージ)を参照してください。

- TOTALはOpenLR2と同じく整数です。`#TOTAL`は`atol`と同じ読み方で小数点以下を捨て、1未満または未指定ならOpenLR2の既定式の値を整数に切り捨てて使います。
- PGREAT〜GOODの増加量は`TOTAL / ノーツ数`を単精度で割った値です（EASYはその1.2倍）。HARDの減少倍率はOpenLR2の式（ノーツ数による値と`100 / int((TOTAL - 80) / 16)`の大きいほう）です。
- 判定前のHPを整数に切り捨て、さらに偶数に切り下げた値が30以下なら、HARD / HAZARDのBAD・POOR・空POORのダメージは0.6倍です。
- GROOVE / EASYは2未満になりません。HARD / HAZARDは2未満になると0と表示して閉店し、次の判定でHPが0に固定されます。地雷ではこの0.6倍と固定がありません。
- 1回のポーリングでは、レーンを処理した順に判定と地雷をゲージへ反映し、全レーンの処理後に閉店を確認します。
- クリアの判定には倍精度のHPを使います。LR2のスコアとリプレイは`rule_mode=Lr2`のキーでローカルに保存します。BMS-IRへは[IR送信条件](score-persistence.md#lr2ルールのスコア)の範囲だけを送り、ほかのIRへの送信とランキング照会の対象からは外します。OpenLR2との比較では、比較ツールが対象にする範囲で差は見つかっていません。範囲外の条件は確認していません。対象の範囲は[legacy-openlr2-parity.md](legacy-openlr2-parity.md)を参照してください。

#### コースのゲージ

LR2ルールのコースは、OpenLR2のコースゲージで採点します。段位ゲージ（CLASS / EXCLASS / EXHARDCLASS）は使いません。`CourseKind::Dan`（`grade` / `grade_mirror` / `grade_random`）はOpenLR2の段位（`courseType == 2`）、それ以外のコースはOpenLR2のコース（`courseType == 0`）にあたります。

| 選択ゲージ | 段位 | その他のコース |
| --- | --- | --- |
| ASSIST EASY / EASY | GROOVE | EASY |
| NORMAL | GROOVE | GROOVE |
| HARD / EX-HARD / GAS | HARD | HARD |
| HAZARD | HAZARD | HAZARD |

1判定の増減量は次のとおりです。順は空POOR、POOR、BAD、GOOD、GREAT、PGREATです。HARDの `dmg` は単曲と同じ式で、ステージごとのTOTALとノーツ数から決まります。GROOVE・EASY・HAZARDの値はTOTALとノーツ数によりません。

| ゲージ | 段位 | その他のコース |
| --- | --- | --- |
| GROOVE | -2, -3, -2, 0.04, 0.1, 0.1 | -1.5, -2, -1.5, 0.04, 0.1, 0.1 |
| HARD | dmg×-2, dmg×-10, dmg×-6, 0.04, 0.1, 0.1 | dmg×-2, dmg×-10, dmg×-6, 0.05, 0.1, 0.1 |
| HAZARD | 0, -100, -100, 0, 0, 0 | 段位と同じ |
| EASY | なし | -1.2, -1.6, -1.2, 0.048, 0.12, 0.12 |

- 1曲目は全ゲージが100で始まります。
- 判定前のHPの偶数切り下げが30以下なら、GROOVEとEASYを含む全ゲージのBAD・POOR・空POORが0.6倍です。
- 判定では下限がなく、GROOVEとEASYも2未満で閉店します。地雷だけは、GROOVEとEASYが2で止まります。
- ステージのクリアはHPが2以上です。コースの最終ランプは、全コンボでなければHPが2より大きい必要があります。ちょうど2で完走し、全コンボでない場合はFAILEDです。
- コースのステージのリプレイは、ゲージがLR2のコースゲージであることと種類（段位・その他）を `lr2_course_gauge` に記録します。曲間リザルトで単曲のスロットへ保存したものを単曲として再生しても、同じコースゲージで採点します（通常の再生、再生のやり直し、シーク、動画出力、G-BATTLEの対戦相手）。開始値は全ゲージ100で、2曲目以降の持ち越しHPは復元しません。コースのリプレイとして再生する場合は、そのコースの種類を使います。
- G-BATTLEの対戦相手にしたステージのリプレイは、開始ゲージに加えてGASのモードと下限も記録した値を使います（ほかのリプレイの対戦相手は自分のGAS設定です）。脱落の確定も通常の再生と同じく、対戦相手の各ポーリングの終わりに行います。
- コースゲージはLR2ルールにだけ使います。同じリプレイをほかのルールで比較するゲージは、記録した種類の単曲ゲージです。
- 段位にないゲージなど、`lr2_course_gauge` と記録したゲージの組が合わないリプレイは、単曲のゲージで再生します。
- リザルトのゲージグラフの切り替え（KEY6）は、記録したゲージだけを巡回します。
- LR2リザルトスキンのゲージグラフは、コースのGROOVE / EASYを80%で色分けしません（曲間、総合、単曲として再生したステージのリプレイ）。
- 次のステージへは、全ゲージのHPを倍精度のまま持ち越します。
- 採点ノーツが0のステージは、OpenLR2と同じく判定の増減がすべて0です。増減するのは地雷と、BMZ独自のポーション（回復）だけで、HPは倍精度のまま持ち越して総合判定に使います。開始時が0でも、動的分岐で採点ノーツが現れた場合は、そこから判定で増減します。このときのHARDの `dmg` は1です（ゲージは開始時のノーツ数で作り、分岐では作り直さないため）。
- コース制約の `gauge_lr2` / `gauge_5k` / `gauge_7k` / `gauge_9k` / `gauge_24k` は、LR2ルールではゲージの数値に影響しません。
- GASの候補は段位がHAZARD・HARD・GROOVE、その他のコースがそれにEASYを加えた4種です。下限は段位が常にGROOVE、その他のコースはASSIST EASY / EASYならEASYです。GASの各モードはBMZの仕様のままです。ただしLR2コースのBEST CLEARは、結果の判定でもこの下限より下のゲージを使いません（単曲は選んだゲージと下限の易しい方まで）。SELECT UNDERは選んだゲージより上へは移らないため、選んだゲージが下限より下なら、どの曲でもそのゲージで判定します。
- GASがOFFでないときは閉店しないため、ポーリングの終わりに2未満のゲージは脱落します。0のままになり、回復せず、クリアにも選択にも使わず、次のステージへも0で持ち越します。同じポーリングの後の地雷で2に戻る場合は、OpenLR2と同じく脱落しません。OpenLR2では選択していないゲージが後で2に戻ることがあり、その点が異なります。
- コースの最終ランプは、HPが2未満なら全コンボでもFAILEDです（地雷でHARDが尽きた場合など）。
- [判定の版](score-persistence.md#判定リビジョンと処理済み数)が11より前のLR2コースのリプレイは、記録した段位ゲージで再生します。

次のステージへ進むには、ステージの終わりに使っているゲージ（GASの切り替え後。曲間リザルトに表示するゲージとは限りません）の倍精度のHPが2以上である必要があります。偶数への切り下げはしません。GASではゲージが脱落してもフルコンボになることがあり、その場合もステージはフルコンボのまま、次曲を先読み・開始せずに総合リザルトへ進みます。残りの曲があるコースはFAILEDです。

OpenLR2と違い、BMZはステージがFAILEDになるとコースを終えます（OpenLR2はHPが2以上なら次へ進みます）。

### LR2のBAD連続判定で次がLNになる場合

LR2では、タップのBADから同じ押下で次のLN始点を判定するときに、通常ノートのBAD幅を使います。

- 通常LNはその入力で確定し、保持を始めません。終点での加算はなく、始点がBADならさらに次のノートへ判定を続けます。
- CN / HCN / HLNは始点で保持を始めます。始点がBADでもその押下での連続判定はここで止まります。CN / HCNは始点と終点を各1回、HLNは始点と終点を合わせて1回採点します。

## 判定幅

### リプレイ視聴速度とPractice

リプレイの入力時刻と判定窓は譜面時間を基準にし、記録時のFREQによる判定窓の
補正を再現します（FREQ記録のない旧リプレイは100%）。視聴速度による判定窓の
拡大・縮小は行いません。本人・対戦相手のリプレイ採点は譜面時間の1ms間隔で
入力、見逃し、Mine、HCN継続ゲージを進めます。同じリプレイの判定、EX、BP、
コンボ、ゲージは、25〜300%の視聴速度、途中の速度変更、描画間隔に依存しません。
入力に記録された時刻自体は丸めず、そのままノーツ時刻と比較します。
Viewerのシークでは、次の入力、見逃しの期限、押下中のMine、判定ランクの変化のどれにも
当たらない1ms間隔を処理せずに進めます。対戦以外では、HCNを押し続けている間と、
離してキー音が消えた後も、これらの時刻、200msごとのゲージ増減、終点のうち
最も早いものの直前までまとめて進めます。それ以外のロングノーツの処理中と、
押していないHCNの区間では、すべての間隔を処理します。結果はすべての間隔を
処理した場合と同じです。

Practiceなどの実入力は、譜面時間の判定窓を再生速度倍に補正して
実時間の判定幅を保ちます。表示オフセットは採点には適用しません。

### タイミンググラフの判定帯

スキンのTimingVisualizer / TimingDistributionGraphは、プレイ中に実際に使う
通常ノートの判定窓を表示します。`#RANK`だけから再推定せず、DXの7K / 9K固定窓、
LR2orajaのランク変換、custom judge・コース制約を適用した窓に追従します。
グラフの判定差分と窓はともに譜面時間で扱うため、Practiceは速度補正後の窓、
replayは視聴速度に依存しない窓を使います。`#EXRANK` / chA0の非適用も各ルールと同じです。

Resultは終了時点の最終判定窓を保持し、終了後のプロフィール設定から再計算しません。
コース全体のグラフは最後にプレイした曲の最終窓を使います。履歴の各判定時点や各曲ごとに
背景の判定帯を切り替える表示ではありません。セッション未生成のplaceholder / debug表示は
rule modeとkey mode・判定ランクから補完し、不明なrule modeはbeatoraja相当とします。
この表示情報は実行時だけ保持し、スコア・replayの保存データや採点処理には使いません。

### beatoraja

key modeからbeatorajaのplayer ruleに対応する`JudgeProperty`を選びます。

- 5K / 10K: `FIVEKEYS`
- 7K / 14K: `SEVENKEYS`
- 9K: `PMS`
- 24K / 48K は `KEYBOARD`
- 4K / 6K / 8K: beatorajaに対応modeが無いため`SEVENKEYS`相当

`#RANK`の倍率は、key modeから選ばれるbeatoraja `JudgeWindowRule`に従います。
5K / 7K / 10K / 14K / 24K / 48KとBMZ拡張の4K / 6K / 8Kは`NORMAL`、9Kは`PMS`です。

`NORMAL`:

| `#RANK` | percent |
| ---: | ---: |
| 0 | 25 |
| 1 | 50 |
| 2 | 75 |
| 3 | 100 |
| 4 | 125 |

`PMS`:

| `#RANK` | percent |
| ---: | ---: |
| 0 | 33 |
| 1 | 50 |
| 2 | 70 |
| 3 | 100 |
| 4 | 133 |

BMSでは、選ばれた分岐の中で最後に有効な `#RANK`（0～4）または `#DEFEXRANK`（1以上）を使います。
`#RANK:3` のようなコロン区切りや、`#RANK ４`、`#DEFEXRANK:１１０` のような全角数字も読み取ります。
不正な値は直前の指定を上書きしません。有効な指定がなければ `#RANK 2`（通常は75%、PMSは70%）です。

`#DEFEXRANK`はbeatoraja `BMSPlayerRule.validate`と同じく、そのruleの`#RANK 2`
を基準にします。たとえば`#DEFEXRANK 100`は`NORMAL=75%`, `PMS=70%`です。
BMSON `judge_rank` の整数値が0～4のときは、同じ値の `#RANK` として扱います。
5以上は整数部を百分率として使い、未指定は100%、負の整数は `#RANK 2`、明示的なnullは `#RANK 0` として扱います。
たとえば7KEYの `#DEFEXRANK 110` は整数除算で82%、BMSONの `judge_rank: 110` は110%です。
`#DEFEXRANK 1` は整数除算で一度0%になります。beatorajaとLR2orajaでは譜面読み込み時に再検証し、通常プレイとPracticeの初期値に100%を使います。
旧形式のPractice設定は、保存値が旧版の譜面由来の初期値と一致する場合に限り、現在の初期値に変換します。
スキンへの渡し方は[判定ランクの表示](skin.md#判定ランクの表示)を参照してください。

判定窓の倍率適用もbeatoraja `JudgeWindowRule.create`に合わせます。`PMS`では
PGREAT / BAD / MISSが固定、GREAT / GOODだけがrankで変化します。`NORMAL`でも
PGREAT / GREAT / GOODがBADを超えないようにし、狭い上位判定が広い下位判定を
逆転した場合は単調化します。

24K / 48Kの鍵盤とホイールには同じ判定窓を使います。次の表は判定ランク100%、倍率変更なしの値です。単位はmsです。

| 対象 | PGREAT | GREAT | GOOD | BAD | 空POOR |
| --- | ---: | ---: | ---: | ---: | ---: |
| 押下 FAST | 30 | 90 | 200 | 240 | 650 |
| 押下 SLOW | 30 | 90 | 200 | 320 | 200 |
| LN終端 FAST | 25 | 75 | 140 | 240 | — |
| LN終端 SLOW | 160 | 200 | 260 | 320 | — |

離鍵の猶予は0msです。ホイールの上と下は別のレーンで、終端での反転は不要です。
LR2orajaとDXではそれぞれ通常のLR2判定、IIDX判定を使います。

`PMS`はbeatoraja `judgeVanish[Bad] = false` / `MissCondition.ONE`に従います。
BADはスコア/ゲージへ反映するがノーツを消費しないため、同じノーツを後続の
GOOD以上で再判定できます。通常LNの始点で出た非消費BADも、この時点で判定数・BP・コンボ・ゲージへ反映します。
`MissCondition.ONE` ではBADと空POORの履歴があるノーツをGOOD以上の窓で取り直せます。
消費済みノーツは候補から除外します。履歴のあるノーツを見逃すとノーツを消費し、
処理済み数を増やしてghostにPOORを記録します。判定数・BP・コンボ・ゲージへの追加は抑止します。

任意の`play.play_keysound_on_miss`（既定OFF）は採点を変えず、見逃しPOOR確定時に
通常ノート・LN始端、押したまま見逃したCN/HCN終端のキー音を再生します。

任意の`play.assist_easy_equal_damage`（既定OFF）は、beatorajaルールのASSIST EASYについて、
同じゲージプロパティのEASYと同じ判定別増減量を使用します。開始値・下限・上限・クリアボーダー・
ランプ種別はASSIST EASYのままです。GASでASSIST EASYに移る場合にも最初の判定から適用し、
直接の地雷ダメージやポーション処理、IR送信条件は変更しません。
この設定が有効なときは、録画時の主ルールや比較の有無にかかわらず[リプレイに設定を記録](score-persistence.md#ゲージと自動移行)します。再生時はbeatorajaだけに適用します。
CN/HCN始端を見逃すと始端・終端の2判定を集計するが、発音は始端だけとなります。
非消費BAD・空POOR済みノートの見逃し、空POOR、早離しPOOR、地雷、不可視ノートに
追加の発音は行いません。通常の自動キー音ON時は重複発音を抑えます。

`#EXRANKxx` / chA0はimport結果として`judge_rank_events`に残すが、
beatorajaのruntime判定窓には反映しません。互換上、ヘッダ側の判定ランクだけを使います。

### LR2oraja

LR2oraja modeはkey modeに関係なく`JudgeProperty.LR2`相当を使います。

通常ノート / scratch:

- PGREAT: `±21000us`
- GREAT: `±60000us`
- GOOD: `±120000us`
- BAD: `±200000us`
- EMPTY POOR FAST: `1000000us`
- EMPTY POOR SLOW: `0us`

LN end / long scratch end:

- PGREAT / GREAT / GOOD: `±120000us`
- BAD: `±200000us`
- EMPTY POOR: なし

`#RANK`は元祖LR2互換のfallbackを使います。

| source | behavior |
| --- | --- |
| 未指定 | 75% (`#RANK 2`) |
| `#RANK 0` | 25% |
| `#RANK 1` | 50% |
| `#RANK 2` | 75% |
| `#RANK 3` | 100% |
| `#RANK 4` | 75% (`#RANK 2`) |
| 不正 / 範囲外 | 75% |

`#DEFEXRANK`はLR2orajaの`BMS_DEFEXRANK`と同じくNORMAL 75%を基準にします。
たとえば`#DEFEXRANK 100`は75%、`#DEFEXRANK 125`は整数除算で93%です。

BMSON `judge_rank` の整数値が0～4のときは上表を使うため、4は75%です。
5以上は指定値の整数部を百分率として使い、未指定は100%、負の整数は75%、明示的なnullは25%になります。

`#EXRANKxx` / chA0はimportしてもruntimeでは無視します。
LR2orajaのjbms-parser経路ではchA0がruntimeの判定ランク変更として使われないためです。

### DX

DXは9K以外で`JudgeProperty.IIDX`、9Kで`JudgeProperty.POP`を使います。
EXPAND JUDGEの任意倍率と再押下猶予倍率は設定に保持され、DXの実効窓には使いません。
上流の`BMSPlayer`に従い、設定中の倍率が100%を超える場合のAssist・スコア保存・IR送信の制限は
他ルールと同じです。コースのNO_GOOD／NO_GREATはDXにも適用します。
参照側の`POP`対象はPOPN_5K / POPN_9Kです。BMZはPMS 5K譜面も9K（`KeyMode::K9`）として
取り込むため、同じPOP判定・POPゲージになります。beatoraja 5K（BEAT_5K）はIIDXのままです。

9K以外の通常ノート / scratch:

- PGREAT: `±16666us`
- GREAT: `±33333us`
- GOOD: `±116666us`
- BAD: `±200000us`
- EMPTY POOR FAST: `500000us`（LR2oraja Endless Dream rian 1.5.0の短縮に追従）
- EMPTY POOR SLOW: `200000us`

9K以外のLN end / long scratch end:

- PGREAT / GREAT / GOOD: `±116666us`
- BAD: `±200000us`
- EMPTY POOR: なし

9Kの通常ノート:

- PGREAT: `±25000us`
- GREAT: `±50000us`
- GOOD: `±116667us`
- BAD: `±183333us`
- EMPTY POOR FAST: `529167us`（候補走査の上限は排他的）
- EMPTY POOR SLOW: `183333us`

PMS 5K / 9KのLN / CN / HCN / HLN終端（早離し側だけ広い）:

- PGREAT / GREAT / GOOD: FAST（早離し）`281667us`、SLOW `116667us`
- BAD: FAST `366667us`、SLOW `183333us`
- EMPTY POOR: なし

FAST側のPGREAT / GREAT / GOOD幅は、判定幅116667usと離し猶予165000usの合計です。
[LR2orajaED-rian #50](https://github.com/rian-eimu/lr2oraja-endlessdream/pull/50)

9KではBADがノーツを消費せず、後続入力でGOOD以上へ再判定できます。
MultiBadで付いたBADも同じく非消費とします。EMPTY POORはコンボを切り、
`MissCondition.ONE`として1ノーツにつき1回まで扱います。

PMSのLN / CN / HCN / HLNをBAD / POOR相当の早さで離した場合は、165000usの
release margin中だけ終端判定を保留します。その間に押し直せば早離しを取り消し、
押し直さなければ保留した判定を確定します。long scratchのmarginは0です。

DX POPのリプレイは記録時の判定窓と離し猶予を使います。

- `judge_revision`がない、または0の場合は旧POP窓です。通常ノートのGOODは`±87500us`、BADは`±100000us`、
  EMPTY POORはFAST `500000us`、SLOW `112500us`です。LN終端のPGREAT / GREAT / GOOD / BADは
  `±120000` / `150000` / `217000` / `283000us`、離し猶予は`200000us`です。
- リビジョン1〜4では早離しでGOOD以上になる幅が`233333us`、離し猶予が`116667us`です。
- リビジョン5の新規記録には現在の幅と離し猶予を使います。

`#RANK`, `#DEFEXRANK`, `#EXRANKxx` / chA0は固定IIDX / POP窓へ反映しません。
BMZの実装でもDX modeの`judge_percent_at_time`は常に100%を返し、
`judge_windows_for_rule_mode`は倍率を無視します。

### コース制約と任意倍率

ランクを適用した後、PGREAT／GREAT／GOODの任意倍率にコース制約を反映します。
NO_GOODはGOODの倍率を0%、NO_GREATはGREATとGOODの倍率を0%にします。
各側でBAD幅を上限として、PGREATから順に幅が狭くならないよう補正します。
beatoraja／LR2orajaでは、上流と同じく鍵盤側の任意倍率をスクラッチとlong scratch endにも使います。
スクラッチ側の任意倍率は設定に保持しますが、実効窓には使いません。
LR2orajaの `#RANK 2` では、通常ノーツのPGREAT／GREAT／GOOD窓は
NO_GOODで18／40／40ms、NO_GREATで18／18／18msです。

## 判定アルゴリズム

判定対象ノーツの選択アルゴリズムは[元譜面のキー数ごとに設定](settings.md#プレイ)し、プロフィールの
`source_options.7k.judge_algorithm` などに保存します。
LR2だけを選んだときは設定値を保持し、変更できません。ほかのルールと併用するときはLR2が主ルールでも変更できます。

設定画面から選べる値は次の3つです。

- `Combo`
- `Duration`
- `Lowest`

`Duration`は時間差最小、`Lowest`は先に見つかったノーツ優先、`Combo`はコンボ継続寄りの比較を行います。
beatoraja / LR2oraja / DXで同じ設定値を使います。LR2はレーン先頭の未判定ノーツを判定し、この設定を使いません。
DURATIONは未消費のBADと空POORを同じ走査で比較し、同じ距離では先に見つかった候補を維持します。
通常・スクラッチの窓から求めた全体のFAST側走査上限は排他的です。各判定窓の端は含みます。

リプレイに判定アルゴリズムの記録があれば、再生・動画出力・G-BATTLEでその記録を使います。
録画の `Score` はスコアを優先する判定で再生します。記録がなければプロフィールの設定を使います。

beatoraja 0.9.0のリプレイでは、曲ごとに`scoringSettings.customJudge`が有効なとき、
ランク反映後のPGREAT・GREAT・GOODの幅に`keyPerfectGreat`・`keyGreat`・`keyGood`を掛けます。
上流の`AbstractJudgeManager`と同じく、スクラッチとLN終端の実際の判定にも鍵盤の倍率を使います。
皿専用の倍率は上流の候補探索に使われますが、各幅はBAD以内に収まるため探索範囲の両端は変わりません。
`longnoteMargin`は鍵盤LNの解放猶予だけに適用します。9Kの200 msは50%なら100 msです。
各倍率の省略値は100%です。鍵盤・皿のPGREATは25〜400%、他の倍率は0〜400%を受け付け、
有効な設定がこの範囲を外れる録画は取り込みを中止します。
コースのNO GOOD・NO GREATはカスタム判定の有無にかかわらず適用します。

## MultiBad

LR2oraja / DX modeでは、押下時に選ばれたノーツ周辺のBAD範囲ノーツへ追加BADを出します。
これはLR2oraja Endless Dreamの`MultiBadCollector`相当です。

beatorajaではMultiBadを出しません。
9KのDX POPでは、非消費BADの履歴があるノーツにも、上流と同じくMultiBadのBADを再度付けます。
主判定が空POORでも、先行ノーツが追加BADの条件を満たせば両方を記録します。
HLNの始点がMultiBadの対象になった場合は、押下が終端時刻以降のときだけBADにします。
終端前のHLNは未処理のまま残し、後の押下や見逃しで通常どおり判定します。
LR2oraja / DX modeでは、上流と同じくLNの始点（HLNを含む）にGOOD幅より遅いBADを付けません。
MultiBadで消費されたCN／HCNの始点に対応する未処理終端は、終端時刻を通常ノーツの
late BAD幅より過ぎた時点でPOORにします。

## HCN中の空POOR

BMZはbeatoraja／LR2oraja／DX／LR2の全4ルールで、同一レーンの実効HCN本体を通過中に
発生する空POORを抑止します。保持復帰の押し直しに追加ペナルティを与えないための仕様です。
DXはLR2oraja Endless Dreamの`state.passing != null && judge >= 4`の分岐と同じ扱いで、
beatoraja／LR2orajaについては上流と異なる意図的な互換例外です。通常プレイ・リプレイ・コースで共通です。
対象区間と維持する判定は[LNの仕様](ln.md#実行時の判定)を参照してください。

## Mine

地雷の時刻にレーンが押されていれば通過時に1回被弾します。スクラッチの上下を重ねて押した場合は、
片方向を離しても、もう一方を離すまで押下が続きます。
同時刻の入力は、その時刻の全Press／Releaseを反映した保持状態で通過を判定します。
譜面のダメージをゲージから直接引き、被弾音を再生します。ダメージは地雷チャンネルの値を大文字小文字を区別しない36進数として読んだ数値です。`#BASE 62` の譜面でも、beatoraja・LR2oraja と同じく36進数として読みます。BP、コンボ、処理済み数は増減しません。
BSSの同方向Release後に吸収した逆方向Pressは、そのPressと同時刻の地雷を起動しません。
押したまま後続の地雷を通過すれば被弾します。

## ゲージ

### beatoraja

`GaugeProperty`はkey modeから選びます。

- 5K / 10K: `FiveKeys`
- 7K / 14K: `SevenKeys`
- 9K: `Pms`
- 24K / 48K は `Keyboard`
- 4K / 6K / 8K: `SevenKeys`
- course constraintのgauge指定がある場合はそれを優先

`#TOTAL`が正値ならそれを使います。未指定または0以下ならbeatoraja互換の既定TOTAL:

```text
max(260.0, 7.605 * total_notes / (0.01 * total_notes + 6.5))
```

24K / 48K の既定TOTALは `max(300, 7.605 * (total_notes + 100) / (0.01 * total_notes + 6.5))` です。
通常ゲージは20%で始まり、クリアに70%必要です。BADで2%、POORで4%減ります。
コース編集で24KEYSを指定すると、コースのゲージ種別にKeyboardを使います。

ゲージの増減量には beatoraja 0.9.0 の
[ゲージ定義](https://github.com/exch-bms2/beatoraja/blob/16d41cb6dd9df1c7d09f38d1858b17184e5115d2/src/bms/player/beatoraja/play/GaugeProperty.java#L81)と
[ノーツ数補正](https://github.com/exch-bms2/beatoraja/blob/16d41cb6dd9df1c7d09f38d1858b17184e5115d2/src/bms/player/beatoraja/play/GrooveGauge.java#L135-L162)を使います。

- TOTAL に比例する回復量は、判定ごとの係数と TOTAL の積を判定数で割ってから単精度に丸めます。
  HARD 系で回復量に上限を設ける場合は、上限を倍精度で計算してから単精度の比率を掛けます。
- FiveKeys の EX-HARD は、TOTAL やノーツ数によらず BAD で10、POOR で20、空 POOR で10ポイント減ります。
- `GAUGE_LR2` を指定した HARD と EX-HARD は、TOTAL から求めた倍率とノーツ数から求めた倍率の大きい方を使います。
  ノーツ数による倍率は、20以下で10倍、30で7倍、60で5倍、125で4倍、250で3倍、500で2倍、1,000以上で1倍です。
  21〜29は1ノーツ増えるごとに10倍から0.2ずつ引き、30以上は区間ごとに直線補間します。
- [判定リビジョン](score-persistence.md#判定リビジョンと処理済み数)が8以前のリプレイでは録画時の計算を維持します。

### LR2oraja

コースで明示されたゲージpropertyを使います。指定がなければ`GaugeProperty.LR2`です。

`#TOTAL`が正値ならそれを使います。未指定または0以下ならLR2oraja Endless Dreamの既定TOTAL:

```text
160.0 + (total_notes + clamp(total_notes - 400, 0, 200)) * 0.16
```

BMSONの正のTOTALは、実効LN種別を反映した採点ノーツ数でルール別の既定TOTALを求め、
その値にかける百分率です。BMSONの未指定・0以下は既定の100%相当です。
正のBMS `#TOTAL` は絶対値です。

beatorajaの `GAUGE_LR2` ではHARD／CLASS／EXCLASSの減少量が30%未満で0.6倍になります。
`ModifyDamage` はbeatorajaとLR2orajaでそれぞれの `GrooveGauge` の式を使います。

LR2orajaのLR2 propertyではEXHARDCLASSを含む閉店ゲージが2%未満で閉店し、2%ちょうどなら継続します。
HARD / CLASS系のgutsやdeath borderは`crates/bmz-gameplay/src/gauge.rs`の
`lr2oraja_gauge_definitions()`を正とします。

### DX

DXはcourse gauge propertyに関係なく、9KではPOP用gauge定義、
それ以外ではIIDX用gauge定義を使います。

9K以外の主な値:

| gauge | init | border | PG/GR/GD | BAD/POOR/EMPTY POOR |
| --- | ---: | ---: | --- | --- |
| AssistEasy | 22 | 60 | `IIDX total * 1.0/1.0/0.5` | `-1.6/-4.8/-1.6` |
| Easy | 22 | 80 | `IIDX total * 1.0/1.0/0.5` | `-1.6/-4.8/-1.6` |
| Normal | 22 | 80 | `IIDX total * 1.0/1.0/0.5` | `-2.0/-6.0/-2.0` |
| Hard | 100 | 0 | `0.16/0.16/0.0` | `-4.5/-9.0/-4.5` |
| ExHard | 100 | 0 | `0.16/0.16/0.0` | `-9.0/-18.0/-9.0` |
| Hazard | 100 | 0 | `0.16/0.16/0.0` | `-100.0/-100.0/-9.0` |
| Class | 100 | 0 | `0.16/0.16/0.04` | `-1.5/-2.5/-1.5` |
| ExClass | 100 | 0 | `0.16/0.16/0.04` | `-3.0/-5.0/-3.0` |
| ExHardClass | 100 | 0 | `0.16/0.16/0.04` | `-6.0/-10.0/-6.0` |

AssistEasy / Easy / Normalの回復量はchart `#TOTAL`ではなくIIDX用TOTALで計算します。

```text
iidx_total = max(260.0, 7.605 * total_notes / (0.01 * total_notes + 6.5))
recovery = base * iidx_total / total_notes
```

Hard / Classは30%未満でダメージを0.5倍にします。

Hard / ExHard / Hazard / Class / ExClass / ExHardClassのdeath borderは2%です。
残量が2%未満になった時点で0%（閉店）にします（LR2oraja Endless Dream rian 1.5.0に追従）。
9KのPOP gaugeには適用しません。

9KのPOP gauge:

| gauge | min / max | init | border | PG/GR/GD | BAD/POOR/EMPTY POOR |
| --- | --- | ---: | ---: | --- | --- |
| AssistEasy | 2 / 120 | 30 | 65 | `POP total * 1.2/1.2/0.6` | `-0.937/-2.929/-2.929` |
| Easy | 2 / 120 | 30 | 85 | `POP total * 1.2/1.2/0.6` | `-0.937/-2.929/-2.929` |
| Normal | 2 / 120 | 30 | 85 | `POP total * 1.2/1.2/0.6` | `-1.992/-5.976/-5.976` |
| Hard | 2 / 120 | 30 | 85 | `POP total * 1.2/1.2/0.6` | `-3.984/-11.952/-11.952` |
| ExHard | 2 / 120 | 30 | 85 | `POP total * 1.2/1.2/0.6` | `-7.968/-23.906/-23.906` |
| Hazard | 0 / 100 | 100 | 0 | `0.15/0.06/0` | `-100/-100/-100` |
| Class | 0 / 100 | 100 | 0 | `0.15/0.15/0.06` | `-1.5/-3/-3` |
| ExClass | 0 / 100 | 100 | 0 | `0.15/0.15/0.03` | `-3/-6/-6` |
| ExHardClass | 0 / 100 | 100 | 0 | `0.15/0.15/0` | `-5/-10/-10` |

AssistEasyからExHardまでの減少量は、LR2orajaED-rianの
`c980834957b03195880544ced49c9ee94890557b`に合わせます。
この補正は9K DXのBAD / POOR / EMPTY POORと、BADの半分を適用する
HCN早離し中の継続ダメージに反映されます。回復量、下限・上限・クリア境界、
Hazard / Class系、9K以外のDXと他のRuleModeには適用しません。

AssistEasyからExHardまでの正の回復量には次のPOP TOTALを使います。
除算と`floor`はLR2oraja Endless Dreamと同じ整数切り捨てを含みます。

```text
total_notes == 0: recovery = 0
total_notes <= 3072:
  pop_total = min(300, floor(3072 / total_notes) * total_notes / 1024 * 100)
total_notes > 3072:
  pop_total = floor(0.097 * total_notes)
recovery = base * pop_total / total_notes
```

さらに9K DXで`total_notes >= 1537`の場合は、POP TOTAL適用前にGOODの
基礎回復量を2倍にします。Classは30%未満でダメージを0.5倍にします。

Practiceでも同じrule mode・判定用key modeのゲージ定義を使います。新規DX設定の初期値と
ゲージ種別切替時の初期値、編集上限をこの定義から取得し、保存済みの初期値は範囲内なら保持します。
9Kで120を設定した場合も、開始時に100へ一律に制限しません。GASでは各ゲージをそれぞれの
上限で制限するため、POPゲージの120とHazard / 段位系の100を同時に保持できます。
変換済み譜面を扱う開始経路では表示レーン数ではなく実セッションの判定用key modeに合わせます。
7→9の7KルールならIIDX、9KルールならPOPとなります。通常のPractice開始は原譜面のkey modeを使います。

Practiceのゲージカテゴリ・判定ランク・TOTALの保存値はDX採点では使わず、設定画面では
固定表示とします。TOTAL式と判定窓は上記の通常DXと共通であり、Practice独自の計算へ置き換えません。

## スコアとリプレイの区別

`RuleMode`はscore DBとreplay slotのキーに含めます。
同じ譜面でもbeatoraja / LR2oraja / DX / LR2は別スコアとして保存します。

保存箇所:

- `score_history.rule_mode`
- `score_best.rule_mode`
- `replay_slots.rule_mode`
- replay slot filename suffix
- `course_scores.rule_mode`
- `course_replay_slots.rule_mode`

`RuleMode::Beatoraja`は後方互換のためreplay slot filename suffixを省略します。
`RuleMode::Lr2Oraja` / `RuleMode::Dx` / `RuleMode::Lr2`はsuffixを付けます。
コースリザルトも同じcourse hashでbeatoraja / LR2oraja / DX / LR2を別スコアとして保存します。
コースの集計キーは`(course_hash, ln_policy, rule_mode)`とし、`ln_policy`には
全譜面の`ChartLnProfile`とコースLN constraintから正規化した`LnScorePolicy`を保存します。
LR2ルールのコース記録の `gauge_type` は、判定の版11から `Normal` / `Easy` / `Hard` / `Hazard` です。それより前の記録は `Class` / `ExClass` / `ExHardClass` で、移行せず同じ集計キーに並びます。

### 9K DX ゲージ補正と過去の記録

上記のゲージ減少量補正で、保存済みのスコア・ランプ・履歴は書き換えません。
replayはゲージ係数の世代を保存しておらず、入力を再生時のルールで採点するため、
補正前の9K DX replayは保存当時とゲージ推移・クリア成否が異なる場合があります。
replay再生結果はローカルスコアを更新せず、IRにも送信しません。

新規プレイは補正後のゲージで保存・IR送信を行います。score / replayの形式と
`RuleMode::Dx`の保存キーは変えず、IRのルール識別子も既存のまま扱う
（BMZ公式IRは`Dx`、rianIRは`body=DX MODE`）です。BMS-IRはDXを
送信対象にしません。
ゲージ係数の世代ではランキングを分離しないため、過去のDXスコアと同じ区分になります。
送信条件は[score-persistence.md](score-persistence.md)を参照します。

## 既知の注意点

- DX固有のIR抑制はBMZ公式IR / rianIRには適用しません。BMS-IRはDX非対応です。
- beatorajaの`#DEFEXRANK`実機挙動は、必要になった時点で改めて
  beatoraja実行結果と突き合わせます。LR2oraja modeは元種別を保持して実装済みです。
- ルールの選択は判定・スコア・ゲージに加え、スキンに渡す[判定倍率](skin.md#判定ランクの表示)にも反映されます。LR2 CSVスキンの対応範囲は[スキン互換性](skin-compatibility.md)を参照してください。

## 実装の入口

- rule mode enum: `crates/bmz-gameplay/src/rule.rs`
- judge windows / rank conversion: `crates/bmz-gameplay/src/judge/window.rs`
- judge engine / MultiBad: `crates/bmz-gameplay/src/judge/engine/mod.rs`
- judge algorithm enum: `crates/bmz-gameplay/src/judge/model.rs`
- score / combo policy: `crates/bmz-gameplay/src/score.rs`
- gauge definitions / TOTAL: `crates/bmz-gameplay/src/gauge.rs`
- play session wiring: `crates/bmz-player/src/screens/play_session.rs`
- profile UI / settings: `crates/bmz-player/src/ui.rs`, `crates/bmz-player/src/config/settings_registry.rs`
- score DB / replay persistence: `crates/bmz-player/src/storage/score_db.rs`,
  `crates/bmz-player/src/storage/replay.rs`
