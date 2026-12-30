# OpenLR2 / BMZ LR2 一括比較

OpenLR2のローカルスコアDBにある全譜面と単曲リプレイを列挙し、保存済みリプレイの入力を、このチェックアウトのBMZ LR2判定エンジンに与えます。OpenLR2がリプレイに記録したP1/P2判定（op 210/211）とEXスコア・各判定数を比較します。DBとリプレイは読み取り専用で扱い、IRへ接続しません。

## 実行

ローカルの場所は引数か環境変数で指定します。引数を省略したときは環境変数を使います。

| 環境変数 | 内容 |
|---|---|
| `OPENLR2_DIR` | OpenLR2のインストール先（`LR2files`がある場所）。`--openlr2` / `-OpenLr2Directory`の既定 |
| `OPENLR2_SOURCE_DIR` | OpenLR2のソースとビルド済みツリー。`build_openlr2_oracle.ps1`と`build_openlr2_trace.ps1`の`-SourceDirectory`の既定 |
| `OPENLR2_ORACLE` | ビルド済みの`openlr2_oracle.exe`。`test_oracle_cases.py`だけが読む。未設定ならそのテストはスキップする |
| `BMZ_BUILD_TOOLS_DIR` | ビルドツールのフォルダ。`run.ps1`と上の2つのビルドスクリプトの`-BuildToolsDirectory`の既定 |

BMZのビルド環境を設定したPowerShellで、リポジトリのルートから実行します。

```powershell
cargo build -p bmz-gameplay --example legacy_compare --locked --offline
python scripts/legacy-compare/compare.py --openlr2 <OpenLR2のフォルダ>
```

ビルドツール一式（Visual C++、Cargo、FFmpeg、libclangをまとめたフォルダ）がある場合、次の1行で環境設定・ビルド・全件比較まで実行できます。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\legacy-compare\run.ps1 -OpenLr2Directory <OpenLR2のフォルダ> -BuildToolsDirectory <ビルドツールのフォルダ>
```

`-EnvironmentScript <ps1>`で別の環境設定スクリプトも使えます。既にビルド済みなら`-SkipBuild`、一覧のみなら`-InventoryOnly`を指定できます。ビルド環境のFFmpeg DLLディレクトリを実行時のPATHにも設定してください。

`target`が別の場所の場合は`--runner <exeの絶対パス>`を指定します。

```powershell
# ビルドなしで全譜面の対応状況を調査
python scripts/legacy-compare/compare.py --inventory-only
# 1譜面だけ再実行
python scripts/legacy-compare/compare.py --profile lightning_23k --md5 751738dea1169c5c39db935adfc9e85f --output .local/legacy-air
```

出力は`.local/legacy-compare/`の`results.csv`（Excel向け）、`results.jsonl`（判定数・最初の判定列の差分）、`summary.json`、`report.md`です。`traces/`には各プレイの全判定を1行ずつ出し、記録判定・再計算判定・時刻・BMZレーン・ノートID・判定差分時刻を確認できます。個人の曲名・パス・スコアを含むためGit管理対象外です。`--limit N`は実行数のみを制限し、残りは`not_run`として一覧に残します。

## 結果の意味

| status | 意味 |
|---|---|
| match | 完走分の判定列・各判定数・EXスコアがすべて一致 |
| judgement_sequence_mismatch | 判定数・EXスコアは一致するが、判定列が異なる |
| mismatch | 完走分の記録判定数と再計算判定数に差がある |
| incomplete_reference | 記録の判定対象数が譜面ノーツ数と異なる。途中終了等の可能性があり、合否判定から除外 |
| unsupported_or_error | 未対応オプション・形式、MD5不一致、破損、読込エラー等。reasonに理由を記録 |
| missing_replay / missing_chart | 比較に必要な入力または譜面がない |
| not_run | 一覧のみの実行または実行数制限 |

同じ譜面の異なるプロファイルは別行です。`score`と、そこに同一ハッシュがない`imported_score`を対象とします。リプレイのみ存在する譜面も追加します。コースのステージリプレイは対象外です。

`database_best_ex`は集約自己ベスト、`reference_ex`は**対象リプレイの実プレイ**の記録です。別プレイに由来し得るため、集約自己ベストとの差を判定不具合として数えません。

## 対応範囲と比較の限界

- PMS 9Kの入力・出力・レーン別集計は1Pの1～9鍵です。8・9鍵はDPの2P側の1・2鍵と区別します。1Pと2PのMIRROR・RANDOMは同じ表を順に更新します。PMSのRANDOMでは固定鍵を適用しません。
- 9鍵のS-RANDOMは、Rustの `legacy_compare` で配置と判定を出力できます。1PをS-RANDOM（`arrange: 3`）にし、2Pは0～3、両側の `randsc` は0にします。抽選値10は消費して再抽選し、配置を決められない場合は `would_not_terminate` を返します。通常の比較先には範囲外アクセスの可能性があるため、9鍵のS-RANDOMを渡す自動比較は引き続き除外します。
- SP 5K/7K・DP 10K/14K、NORMAL/MIRROR/RANDOM（randFixを含む）、標準LNと標準LNのスクラッチに対応します。RANDOMは記録seedとLR2乱数実装で復元し、正解判定からの配置推測はしません。DPはop 210/211で判定の左右も比較します。DP FLIP（op 206が1）では左右を入れ替えてから移動先の配置を適用します。0と1以外の値、SPのFLIPは対象外です。計測ログでは`dp_flip`列を読み、途中で値が変わるログは除外します。
- 地雷は、BMZ LR2のレーン内処理で再計算し、OpenLR2が`ApplyJudgeMine`で記録した被弾（op 214/215、値はダメージ）と回数・左右・ダメージを比較します。被弾数が違えば`mismatch`です。`mine_hit_ms_deltas`に各被弾の時刻差、`bmz_mine_hit_list`・`reference_mine_hit_list`・`chart_mines`に全件を出します。押しっぱなしの判定には、リプレイの押下・解放から求めた保持状態を使います。計測ログ（`--poll-trace`）では保持状態を照合できないため、地雷入り譜面は除外します。
- S-RANDOMとS-RANDOM-EXは、譜面の読み込みでOpenLR2の配置を再現します（記録した`seed`、op 103 / 153、op 106 / 156を使います）。SPでもop 153 / 156のS-RANDOMを使い、譜面に残った2P側のオブジェクトを置きます。SPの2P RANDOM + `randSC`とS-RANDOMの併用、SPでop 153が4以上かつ2P側のノーツがある譜面は除外します。SPの2P側のMIRRORとRANDOMでは、残った2P側のノーツを動かしません（1P側の配置は同じです）。配置を終えられない譜面（OpenLR2が止まらない譜面）は`would_not_terminate`として除外します。ALL-SCRATCH、アシスト、EXTRA、ピッチ変更、動的判定変更などは理由を記録して除外します。
- OpenLR2を新しく起動して採点するツールではありません。記録したOpenLR2の実行バージョンはリプレイだけでは確定できません。
- BMZの実際のimportとLR2 JudgeEngineを使いますが、GameSession全体、HAZARD等のゲージによる途中終了、スコア保存処理は再現しません。
- LR2専用のBMS時刻を使い、1ms周期でレーンごとに入力・見逃しを処理します。元のOpenLR2の全ポーリング時刻は保存されていません。また、記録は時計41、実際の判定は時計142で行われるため、記録の入力時刻をそのまま実際の判定引数とはみなせません。結果の完全一致を確認するには以下の計測経路を使います。
- `match`も両アプリの全面的な一致を意味しません。`mismatch`は譜面タイミング、ポーリング、配置復元、判定処理を調べるための候補です。
- 判定列の順序一致は`sequence_equal`にも別記します。同時刻のレーン処理順だけが異なる場合も、厳格な一致とは数えません。op 210/211はサイドを区別できますが個別レーン・ノートIDがないため、元の判定を1ノート単位で対応付けられない場合があります。

ローカルの結果はPRへ自動投稿しません。

## 実際のOpenLR2判定引数による比較

`build_openlr2_trace.ps1`は既存OpenLR2ソースとビルド済みライブラリを読み、元のソース・本体を変更せず`.local/openlr2-parity-trace/`へ計測版をビルドします。通常は無効で、`OPENLR2_PARITY_TRACE`指定時のみ実際の`ProcNoteOnTiming`引数、ノートの倍精度時刻、判定幅、各判定とEXを記録します。入力のあったポーリングや状態変化だけを記録します。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/legacy-compare/build_openlr2_trace.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/legacy-compare/start_openlr2_trace.ps1
```

起動スクリプトは`OPENLR2_NO_CD=1`と通常のOpenLR2フォルダを使い、普段の設定・曲・入力で起動します。NORMALかRANDOMで1曲プレイし、通常終了してバッファを保存します。既存capture.csvは上書きしません。再採取には`-TracePath <新しいCSVパス>`を指定します。

BMZのビルド環境を設定してランナーをビルド後、以下で照合します。MD5はCSVから読みます。過去のリプレイが自己ベスト時のままでも、配置seed・判定幅・判定時刻は新しい計測ログを使用します。

```powershell
cargo build -p bmz-gameplay --example legacy_compare --locked --offline
python scripts/legacy-compare/compare.py --poll-trace .local/openlr2-parity-trace/capture.csv --output .local/legacy-captured-comparison
```

同じ判定になっただけでなく、実際のノート時刻も一致するか確認します。実測の引数を使うため、スコアから時刻・配置を推測して補正する処理はありません。ゲージ全体の再現はこの比較の対象外です。異なるOpenLR2ビルドのソースとライブラリを混在させず、同じビルドツリーを指定してください。

### 初版のハッシュ未記録CSV

初版の計測実行ファイルにMD5取得箇所の誤りがあり、MD5列が空のCSVが生成される場合がありました。自動的に別譜面を選ぶことはせず、`--md5 <別の記録から確認した譜面MD5>`を必須とします。指定したファイル自体のMD5と、計測ノート時刻・配置seedを照合し、`trace_hash_present=false`を結果に残します。現行計測版はスコア保存と同じ選曲リストのhashを記録します。

## OpenLR2判定オラクルとの直接比較

保存リプレイの記録時刻は時計41で、OpenLR2が実際に判定に使った時刻ではありません。そのため、記録との差だけではBMZの誤りか記録の限界かを区別できません。`openlr2_oracle.cpp`は、ビルド済みの未改変`OpenLR2Lib`（v261101をそのままビルドしたもの）をリンクし、画面・音声なしで`ParseBmsFile`と`ProcNoteOnTiming`を1msごとに呼びます。同じキー入力をオラクルとBMZに与えれば、両プログラムの挙動だけを比べられます。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/legacy-compare/build_openlr2_oracle.ps1
cargo build -p bmz-gameplay --example legacy_compare --locked --offline
python scripts/legacy-compare/oracle_vs_bmz.py --results .local/legacy-compare --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target/debug/examples/legacy_compare.exe --output .local/oracle-vs-bmz --tolerance 0
```

- コースのステージは、オラクルへ `course <0|2>`（コース / 段位）と、任意で持ち越しの6ゲージのHP `hp h0 h1 h2 h3 h4 h5` を与えます。BMZのランナーには要求の `course`（`"other"` / `"grade"`）と `start_hp`（6個の10進文字列）を渡します。ステージには`IRScoreV1`の比較がなく、代わりにステージのクリア種別（`R,clear`）を比べます。
- オラクルは、`ProcGame`と同じく、ポーリングの時刻より前の不可視ノートを通過させ、レーンの最後のキー音（`noteVal`）を記録します。ほかのオブジェクトは処理しません。`cases/`に、譜面・入力・期待する判定の例があり、`test_oracle_cases.py`がオラクルで、`cargo test --package bmz-gameplay --example legacy_compare`がBMZのランナーで、同じ出力になることを確かめます。
- `cases/<名前>/`は、オラクルとBMZのランナーで同じ出力になるべき1件の例です。次の3ファイルで構成します。
  - 譜面のファイル名は既定で `chart.bms` です。PMSの場合は `case.json` に `"chart": "chart.pms"` を指定します。
  - `case.json`：入力。`keymode`は鍵数（5、7など）、`arrange`はリプレイが保存する配置（op 103）の値、`edges`はキーの操作の配列で、各要素は`[ms, レーン, 1|0]`（1が押下、0が解放。レーンはリプレイのopで、DPの2P側は20～27。オラクルに渡すときに10～17へ変換）です。
  - `expected.csv`：期待する出力。`J,ms,レーン,判定値`（判定）と`M,ms,レーン,ダメージ`（地雷）の行だけを比べます。
- 入力はテキストで、譜面・鍵数・配置（RANDOM、seed、固定キー、皿配置、DPフリップ）・ゲージ・キーの押下/解放です。`replay_to_oracle.py`が`.lr2rep`から作ります。
- 出力は判定（`J`）、地雷（`M`）、ポーリング後のゲージ6種・EX・コンボ・判定数（`S`）、全ノートの倍精度時刻（`N`）、閉店（`E`）です。判定は`ApplyJudgeNote` / `ApplyJudgeMine`のリプレイ記録フックから取るので、OpenLR2自身が記録する順序と同じです。
- ゲージ確認と閉店はScene04_Playと同じく各ポーリングの前に行います。
- `oracle_vs_bmz.py`は、compare.pyで比較したプレイごとに、同じ入力をオラクルとBMZのランナー（`oracle_output_path`付き）へ与え、出力を1行ずつ比べます。対象は、判定のポーリング時刻・レーン・判定値、地雷の時刻・レーン・ダメージ、各ポーリング後のGROOVE / HARD / DEATH / EASYのHP・EX・コンボ・最大コンボ・判定数・処理済みノーツ数、閉店です。HPは`--tolerance`（既定1e-3、0で完全一致）以内を一致とします。
- BMZ側はGameSessionのLR2 1msポーリングと同じく、レーン順に判定と地雷をスコア・ゲージへ反映し、ポーリング後に閉店を確認します。

### CustomIRの送信値

OpenLR2はリザルトでCustomIRモジュール（Stellaverseなど）へ`IRScoreV1`を渡します（`LR2_customir.cpp`）。オラクルは`E`行のあとに、そのうちプレイから決まる値を出力します。

- `R,total` / `R,col0`〜`R,col19`：早/遅のPGREAT〜POOR、コンボ切れ、FAST / SLOW、処理済みノーツ数、ノーツ数（全体とレーンごと）
- `R,score`：最大コンボ、ゲージ種別、スコア（20万点満点）、EX、レート、クリア種別、ノーツ数
- `R,hp`：ゲージ6種の最終値。未処理のノーツが残ると、OpenLR2はすべて0にします
- `R,runtime`：`song_runtime`（グラフの時間軸）
- `G,hp0`〜`G,hp5` / `G,combo` / `G,exscore`：1000点のグラフ
- `R,ghost`：LR2形式のゴースト

BMZ側は`crates/bmz-gameplay/examples/legacy_compare/lr2_score.rs`の`Lr2ScoreRecorder`が、判定イベント（LN始点の、スコアに影響しないイベントを含む）と地雷から同じ値を組み立てます。`oracle_vs_bmz.py`と`fuzz.py`はこれらを許容誤差0で比べ、結果の`submission`に最初の差を書きます。

差を調べるときは、オラクルに`columns 1`を与え、ランナーを環境変数`BMZ_LR2_COLUMNS=1`付きで動かすと、両方がレーンの集計の変わったポーリングごとに`X,ms,レーン,…`を出力します。

## 譜面の読み込みの全数比較

`loader_vs_oracle.py`は、OpenLR2の`song.db`にある譜面を1つずつオラクルとBMZのランナー（`dump_path`付き）で読み込み、ノーツ数・判定幅・ゲージの増減量と、全ノート・LN終点・地雷の時刻（µs単位に切り捨て）を比べます。

あわせて、BGM・BGA（基本・POOR・レイヤ）・BPM・STOPの各イベントの時刻が、同じ種類のOpenLR2のオブジェクトの時刻のどれかと一致するかを比べます。BMZが鳴らさずに捨てたオブジェクト（`#WAV`の無いBGMなど）は数えません。BMZが`#BMP00`から0ミリ秒に置くPOOR画像は、OpenLR2にオブジェクトがないので比べません。

BPMは値も比べます。BMZの各BPM変更の時刻で、BMZが最後に適用するBPMと、その時刻までのOpenLR2のBPMの推移の最後の値が一致するかを確かめます。同じ時刻に複数のBPM変更があるときは、適用順の差もここで分かります。OpenLR2はSTOPを、BPMの推移にBPM 0の区間として書き込みます。STOPはイベントとして比べるので、BPMの値の比較ではBPM 0のエントリを除きます。

```powershell
python scripts/legacy-compare/loader_vs_oracle.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/loader-all --jobs 10
```

- `--sample N`で無作為にN譜面、`--only <ファイル>`でファイルに書いたMD5の譜面だけを比べます。
- `--keymodes 10 14`のように、鍵数を絞れます。
- 結果は`results.jsonl`（譜面ごと）と`summary.json`（集計）です。
- オラクルへ`objects 1`を与えると、OpenLR2が読み込んだ全オブジェクトを、最終的な並び順で`O,番号,チャンネル,時刻,値`として出力します。イベント時刻の比較に使います。あわせて、時刻計算の中で作るBPMの推移を、作った順に`T,番号,BPM,時刻`として出力します。

### S-RANDOMの配置の比較

`--config P1,P2[,randSC1,randSC2[,flip]]`で、配置を指定して読み込みます（繰り返せます）。P1とP2は各サイドのOPTION_RANDOM（0 正規、1 MIRROR、2 RANDOM、3 S-RANDOM）、`randSC`は皿の配置（1でS-RANDOM-EX）、`flip`はDPフリップです。`--lr2-seed`でLR2の乱数のseedを複数指定できます（既定は1）。配置を指定したときは、各レーンのノーツの並び順と、OpenLR2の`realtime`と同じ倍精度の時刻まで比べます。結果は設定とseedごとのフォルダ`<output>/<設定>-seed<N>/`に書きます。

```powershell
python scripts/legacy-compare/loader_vs_oracle.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/loader-srandom --jobs 10 --config 3,0 --config 3,0,1,0 --config 0,3 --config 3,3 --config 3,2 --lr2-seed 1 2 3
```

OpenLR2は、置けるレーンが無い譜面でS-RANDOMの引き直しを終えません。オラクルが`--hang-timeout`秒（既定30）で終わらないとき、BMZのランナーが`would_not_terminate`を返していれば`wont_terminate`（一致）、そうでなければ`differs`です。BMZ拡張のノート（`F1`〜`O9`チャンネルのPOTIONとdummy）を含む譜面は、OpenLR2の配置を使わないので`not_placed`として比べません。

## 合成入力での差分テスト

`fuzz.py`は、乱数で作った譜面とプレイをオラクルとBMZのランナーに与え、読み込みとプレイの結果を比べます。

- 譜面には、LR2の読み込みで扱いが変わる要素を混ぜます。BPM・拡張BPM・STOPの変化、小節長、細かい分割、LNチャンネル、`#LNOBJ`、地雷、不可視ノート、同じ位置のオブジェクト、`#RANDOM`、0小節目先頭のオブジェクト、範囲外の文字などです。
- `--keymodes 9` で標準・BME・混在形式のPMSを生成します。既定の生成対象と乱数列は維持します。9KではLR2のS-RANDOMが範囲外を抽選し得るため、自動生成時は正規・MIRROR・RANDOMを両側別々に選びます。
- キーモードは、LR2が曲を登録するときの規則をPythonで別に移植して決め、BMZの判定と比べます。
- 同じ時刻の複数のノーツ、同じ鍵の通常ノートとLNの重なり、LNの途中のノーツ、1ms未満の間隔、14Kの皿と鍵の同時押しも混ぜます。
- プレイは、正確な押下・早押し・遅押し・見逃し、LNの保持と早離し、地雷の被弾、無関係な押下を混ぜ、配置（正規・MIRROR・RANDOM・S-RANDOM。DPは両サイドを別々に選びます。皿の配置`randSC`も）とゲージも乱数で選びます。`--s-random-share`でS-RANDOMを含む件の割合を指定できます。
- `--dp-flip`で生成した譜面のうち10K・14KにFLIPを適用します。指定しなければ従来どおりFLIPは無効です。
- `--dp-matrix 1 7 391 32766`は、共有譜面`dp_flip_10k`と`dp_flip_14k`について、指定したLR2のseedごとに100設定を比較します。10K・14K、FLIPのOFF・ON、左右それぞれ正規・MIRROR・RANDOM・S-RANDOM・S-RANDOM-EXの全組み合わせです。ランダムな譜面生成と配置の指定を置き換え、`--seed`はゲージと入力の生成に使います。固定鍵は使いません。
- S-RANDOMまたはFLIPを含む件と`--dp-matrix`の全件は、NORMALの読み込みの後に、その配置でも読み込んで、各レーンの並びと時刻を比べます。S-RANDOMでオラクルが`--hang-timeout`秒以内に終わらない場合、BMZが`would_not_terminate`と答えていれば`wont_terminate`に分類します。S-RANDOMを使わない場合のタイムアウトは`oracle_error`です。
- 読み込みは`loader_vs_oracle.py`、プレイは`oracle_vs_bmz.py`と同じ方法で、許容誤差0で比べます。

```powershell
python scripts/legacy-compare/fuzz.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/fuzz-1 --count 500 --seed 1 --jobs 10
python scripts/legacy-compare/fuzz.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/dp-matrix --dp-matrix 1 7 391 32766 --seed 1 --jobs 4
```

`--course`は、すべてのプレイを段位かその他のコースのステージにします。半分は持ち越しを模した開始HPで始め、その後に2件ずつ組にして、1件目の後のOpenLR2のHPから2件目を始める段も比べます。コースではS-RANDOMを選びません。OpenLR2はコースの読み込みでキー音のIDを登録せず、S-RANDOMの配置が単曲と変わるためです。OpenLR2のコースの読み込みでは、レーン内の近いオブジェクトの順序や総ノーツ数が単曲の読み込みと変わることがあります。結果に差があり、単曲とコースの読み込みも違う譜面は、オラクルの `single_load 1` で比べ直します。単曲の読み込みにコースのダメージ表を使い、総ノーツ数がコースの読み込みと違えば、BMZのランナーにも `gauge_notes` で同じ数を渡します。比べ直して一致すれば `course_load_differs`（差は読み込みによるもの）、一致しなければ `play_differs` です。`--completed`は、ほとんどのノートを正確に叩く入力にして、ステージが完走する場合を比べます。`completed_stages`と`completed_second_stages`は、完走して一致した段の数です。

`summary.json`の集計と`results.jsonl`の各件の`status`を確認します。終了コード0でも差や対象外を含む場合があります。差がある譜面は`cases/`に残ります。配置差では両方の配置後の読み込み出力（`*.bmz-s-load.csv`、`*.oracle-s-load.csv`）、プレイ差ではリプレイと両方のプレイ出力が残ります。

| status | 意味 |
|---|---|
| `equal` | 読み込みとプレイが一致 |
| `equal_no_notes` | 読み込みが一致したノーツの無い譜面。OpenLR2は判定幅を0のまま残すので、プレイは比べない |
| `oracle_unplayable` | OpenLR2でも時刻が無限大・NaNになる譜面（BPM 0など） |
| `oracle_undefined` | OpenLR2がレーンの配列の外を読んだプレイ。結果が不定なので見かけ上一致した場合も含めて集計から分ける |
| `skipped_over_one_hour` | ランナーの1時間の上限を超える譜面 |
| `wont_terminate` | OpenLR2がS-RANDOMの配置を終えられない譜面。BMZの検出と1対1で対応し、プレイは比べない |
| `not_placed` | 拡張ノーツなどにより配置できない譜面。プレイは比べない |
| `load_differs` / `s_random_differs` / `arrangement_differs` / `play_differs` / `bmz_play_error` | 調べるべき差 |

## LR2 IRの送信値の比較

上の比較の送信値は、比較ツールの`Lr2ScoreRecorder`が組み立てた値です。この比較は、BMZがアプリでIRの送信値を作る経路（`GameSession`と`play_score_submission`）を通した値を、OpenLR2の同じプレイの値と比べます。

- `fuzz.py --parity <セット>`が、1シャード分の譜面、`cases.jsonl`（BMZへの指定）、`manifest.csv`（各ケースの条件）を書きます。
- bmz-playerの`#[ignore]`テスト`export_lr2_ir_parity_submissions`（`crates/bmz-player/src/app/play_flow/launch/preload/lr2_ir_parity_export.rs`）が、環境変数`BMZ_PARITY_CASES`のケースを1msごとに進め、送信値を`BMZ_PARITY_OUTPUT`へ書きます。BMZが送る形への変換（`ir/bms_ir.rs`の`score_as_sent`）も通します。書き出しは、保存するか（`recorded`）、BMS-IRに送らない理由（`refusal`）、配置の出所（`lr2_placement`）も出します。
- `submission_vs_oracle.py run`が同じ譜面と入力をオラクルに与えて比べ、`results.jsonl`を書きます。`report`は複数のシャードをまとめて表にします。

```powershell
# BMZのクレートだけを最適化します（最適化しないと1ケースに数秒かかります）。
$opt = foreach ($p in 'bmz-player','bmz-gameplay','bmz-chart','bmz-core','bmz-audio') { '--config', "profile.test.package.$p.opt-level=2", '--config', "profile.dev.package.$p.opt-level=2" }
cargo test -p bmz-player --lib --locked --no-run @opt
python scripts/legacy-compare/fuzz.py --parity A --shard 0 --count 500 --seed 1 --oracle <オラクル> --output .local/parity/A-0 --jobs 4
$env:BMZ_PARITY_CASES = (Resolve-Path .local/parity/A-0/cases.jsonl); $env:BMZ_PARITY_OUTPUT = "$PWD/.local/parity/A-0/bmz.jsonl"
& <上でビルドしたテストの実行ファイル> --ignored export_lr2_ir_parity
python scripts/legacy-compare/submission_vs_oracle.py run --cases .local/parity/A-0 --bmz .local/parity/A-0/bmz.jsonl --oracle <オラクル>
```

| セット | 内容 |
|---|---|
| `A` | 送信値。5 / 7 / 10 / 14鍵、正規 / MIRROR / RANDOM、GROOVE / HARD / DEATH / EASY、地雷の有無、最後まで / 途中終了 / 開始直後の終了 / 全ノーツ処理後の退出 |
| `B1` | `#TOTAL`の読み込みだけ（ノーツ数9通り × 書き方36通り）。`--runner`に`legacy_compare`を指定する |
| `B2` | `#TOTAL`の書き方の種類（`--total-kind 0`〜`8`）ごとのプレイ |
| `C1`〜`C6` | GAS。`C1`はゲージ設定AutoShift（オラクルはDEATHとHARDの2通り）、`C2` BestClear、`C3` SelectToUnder、`C4` HardToGroove、`C5` Continue、`C6` 下限Easy / NormalのBestClear |
| `D` | G-BATTLE。相手の配置4種 × CHART REPLICATION 4種 |
| `E` | 5 / 7鍵で2P側にオプションがあるSP。1P・2Pそれぞれ正規 / MIRROR / RANDOM / S-RANDOM。`--count 640`で5鍵と7鍵が320件ずつ。2Pの送信値が`normal`であることと、送らないのが1P S-RANDOM・2P RANDOMだけであることも確かめる |
| `hand` | 乱数ではまず作れない形（フルコンボ、閉店と重なる地雷、空POORだけの閉店など） |

`--count`には1シャードの件数（1以上）、`--shard`にはシャード番号（0始まり）を指定します。件数が固定の`B1`と`hand`にも効きます。`B1`は324件なので、既定の`--count`（200）では`--shard 0`と`1`に分かれます。範囲にケースがない`--shard`は、フォルダを作らずに失敗します。`B2`のidには`--total-kind`の番号が入ります（`B2-<seed>-<種類>-<番号>`）。

`D`は、相手なしのプレイと送信値を比べます。違ってよいのは`g_battle`だけで、G-BATTLEで`true`、相手なしで`false`でなければ`diff`（`g_battle`）です。

`D`のRIVALCHART MIRRORで相手がRANDOMの場合、左右の反転はBMZ独自の指定なので、オラクルには反転前の配置と、左右を反転し戻した入力を与えます。

`fuzz.py`の`--output`は、新しいフォルダか空のフォルダだけを受け付けます（`--parity`の有無によりません）。ファイルがあるフォルダやファイルを指定すると、何もせずに終了します。元からあるファイルは削除しないので、流し直すときは別のフォルダを指定するか、手で削除します。

判定は`equal`、`known`、`unrecorded`、`diff`、`error`、`excluded`です。`error`は比較できなかったケース、`excluded`は比較する相手がないケースです。`run`と`report`は、`diff`か`error`が1件でもあれば、結果とレポートを書いたあと終了コード1で終わります。`bmz.jsonl`や`manifest.csv`のidの重複、`manifest.csv`にないid、壊れたJSONの行があると、その場で失敗します。

`report`は、集計の前に各フォルダの`results.jsonl`を`manifest.csv`と照合します。結果の欠け、重複、`manifest.csv`にないid、不明な判定、指定したフォルダの間で重なるid（同じフォルダの2回指定を含みます）があると、レポートを出さずに失敗します。

`run`は、BMZの送信値の`chart.sha256`（`D`は相手なしのプレイも）が譜面ファイルのSHA-256と違うか、ない場合は、別の譜面のプレイとして`error`にします。

送信値に加えて、判定を1件ずつ突き合わせます。

- 書き出しは、スコアに数える判定を`judge_events`（`[ms, レーン, 判定, ずれms]`）に書きます。これから作り直した判定数が送信値と合わなければ`error`です（地雷の踏みはFASTの空POORに足します）。
- オラクルには`columns 1`を指定し、`X`行の差分からレーンとmsごとの判定と早い・遅いを求めます。BMZ側は、ずれ0msの判定を遅い側に数えて比べます。合わなければ`diff`（`events`、最初に違うmsとレーン）です。合計が一致していても同じです。
- ずれ0msの判定は、OpenLR2のノートでも確かめます。レーンごとに判定（空POORを除く）とノートを順番に対応させ、`int(realTiming)`のmsに押下があったことを確かめます。通常ノートはそのmsちょうどの判定だけを認めます。LNは始点から終点の次のポーリングまでを認めます。1ms未満のLNも区別できるよう、OpenLR2の`ProcNoteOnTiming`と同じく、時刻を整数にする前に`realTiming < realTiming_ln`を判定します。違えば`diff`（`zero_offset_without_note`）です。

BMZが保存しないプレイ（`recorded`が`false`）は、オラクルでも処理ノーツが0かGOOD以上が0であることだけを確かめ、値は比べません（`unrecorded`。`equal`には数えません）。逆にオラクルがそうなら、BMZが保存しないことを求めます。1つのケースを複数の条件（ゲージ、`D`のゴーストバトルの有無）で比べる場合は、オラクルが保存しない条件を飛ばして残りの条件も比べます。`unrecorded`は、どの条件でも双方が保存しないケースだけです。一部の条件だけでオラクルが保存しない場合は、BMZの保存の有無がどちらかの条件と食い違うので`diff`（`recorded`）です。BMS-IRに送らないプレイ（`refusal`があるもの）は`excluded`にし、件数を出します。

`known`は、両方のソースから説明できる次の形だけで、値もケースごとに確かめます。

| 形 | 内容 |
|---|---|
| `zero_offset_is_fast_in_bmz` | ずれ0msの押下を、BMZはFAST（`score.rs`の`ScoreState::apply`）、OpenLR2は遅い側（`Scene04_Play.cpp`の`isFast = offset < 0`）に数えます。LNの終点は始点のずれを引き継ぎます。上の突き合わせがすべて合った場合だけです |
| `d4_more_processed_than_total` | 処理数がノーツ数を超える譜面。OpenLR2の`minbp`は負の残りノーツ数を足します。BMZの`min_bp`が、その項を除いた値と同じ場合 |
| `gas_mode_limits_the_gauge` | `C3`〜`C6`でBMZのランプが低い場合。BMZのモードが終われるゲージ（`SelectToUnder`は開始ゲージから下限まで、`HardToGroove`は開始ゲージとGROOVE（開始がGROOVEより上のとき）、`Continue`は開始ゲージ、`BestClear`は下限以上）のうち、OpenLR2の最終HPで取れる最良のランプがBMZのランプで、OpenLR2の結果ゲージがその外にあるとき。OpenLR2がフルコンボなら説明しない（どちらもゲージよりフルコンボを優先する） |

BMZのランプが高ければ常に`diff`です。低い場合は、`C1`・`C2`では`diff`、`C3`〜`C6`では`gas_lamp`として調べ、ゲージの制限で説明できなければ`diff`です。

`C1`〜`C6`では、BMZが送ったゲージ（`rule.gauge`）が、BMZのモードとプレイ終了時のゲージから決まる結果ゲージ（`gauge.rs`の`result_gauge`）と同じことも確かめます。違えば`diff`（`gauge`）です。`SelectToUnder`で最初の判定や地雷の被弾より前に中断した場合は、開始ゲージのままです。ASSIST EASYゲージのクリア（`LightAssistEasy`）を`Failed`に変換して送ったかは、OpenLR2のランプとは別に確かめます。

オラクルに追加した指定と行は次のとおりです。指定しなければ、出力は追加前と同じです。

- `gas 1`：`config.play.m_gas`。`stop <ms>`：そのmsのポーリング以後を判定しません（BMZ側は、その1ms前まで進めてから中断または退出を要求します）。`ghostbattle 1`：G-BATTLEと同じ順で譜面を読み込みます。
- `lr2ir 1`：次の行を出します。`H,total_from_groove`（GROOVEのPGREATの回復量 × ノーツ数。ゲージに使われたTOTAL）、`R,lr2ir`、`R,save`、`R,mines`、`R,gas`。

OpenLR2の式をオラクルへ書き写した箇所は次のとおりです（v261101、4ae445ad）。本体が変われば、ここも合わせます。

| 値 | 出典 |
|---|---|
| `minbp` | `LR2_statplay.cpp` 994-999行（`SaveResult`） |
| 保存する条件 | `Main.cpp` 1733-1751行 |
| GASのリザルトのゲージ | `LR2_statplay.cpp` 214-240行（`GetBestClearedGauge`の単曲の分岐） |
| G-BATTLEの読み込み | `Scene04_Play.cpp` 1905-1935行 |

BMZ側とオラクル側の入力の与え方は、次の2点を揃えています。

- 書き出しは、記録済みの入力でセッションを進めます。この形のセッションは、時計が`ms`の更新で`ms - 1`のポーリングまでを行うので、先に`ms`の更新をしてから中断と退出を要求します。
- OpenLR2はキーの状態をポーリングごとに1回読むので、皿を1msの中で離して押し直すと、離した状態は残りません。`submission_vs_oracle.py`は、この解放をオラクルの入力から除きます（BMZの`legacy_scratch_edges`と同じ扱いです）。

`excluded`は次の理由だけです。それ以外（BMZの出力がない、ほかのエラー、`manifest.csv`の`oracle_error`、比較中のオラクルの異常終了や打ち切り、`B1`の読み込み失敗）は`error`です。

- `oracle_hang`、`oracle_unplayable`、`no_notes`、`over_600_s`：`fuzz.py`がプレイできる譜面を作れなかったケース。
- `bmz: chart_over_1_hour`：譜面の終わりが1時間を超える譜面（`#BPM01 0`の後に不可視ノートがある譜面など）。
- `bmz_own_arrangement`：BMZ独自の配置（OpenLR2で置けないもの）。
- `oracle_undefined`：BMZがOpenLR2のレーンの配列の外の読み出し（`legacy_read_past_lane_buffer`）を検出したプレイ。OpenLR2の結果は実行のたびに変わり、異常終了することもあるので、比べません。

この比較は、負のBPMの譜面を扱いません。OpenLR2の`Scene04_Play.cpp`は判定の時刻を折り返し、`song_runtime`でプレイを終えますが、オラクルにはどちらもないためです。生成する譜面では、負のBPMの符号を外します。

## テスト

比較ツールのPythonのテストは、リポジトリのルートで次のように実行します。`-I`は、カレントディレクトリや環境変数から意図しないモジュールを読み込まないための指定です。

```powershell
python -I -m unittest discover -s scripts/legacy-compare
```

`OPENLR2_ORACLE`にビルド済みの`openlr2_oracle.exe`を指定すると、`test_oracle_cases.py`が`cases/`の全件をオラクルで確かめます。未設定のときは、オラクルを使うテストだけを飛ばします。`cases/`の`case.json`には、任意で`seed`（LR2の乱数のseed。既定は1）、`arrange_2p`、`randsc`、`randsc_2p`、`dpflip`を書けます。`dp_flip_10k`と`dp_flip_14k`は、FLIPと左右で異なる配置、分岐、LN、皿、地雷、不可視ノートを組み合わせた例です。

両譜面の`placements.csv`は、左右の配置の違いが全設定で現れるseed（10Kは1、14Kは391）で`--dp-matrix`と同じ計100設定をオラクルに渡した結果です。先頭6列はseed、左右の配置番号、左右の皿を含める指定、FLIPの順です。残る列は各時刻（ms）のノート・LN始点・地雷のレーンで、皿を0と10、鍵盤を1〜7と11〜17で表します。`test_player_dp_placement_tables`でオラクルに再照合します。

`srandom_*`の7件は、S-RANDOM（SP、DP、皿の配置、2P側だけ、SPの2P側がRANDOM、SPの両側S-RANDOMで2P側のノーツが残る譜面）の配置が判定のレーンに現れる例で、期待する判定は、オラクルの出力から作りました。`srandom_7k_p2_random`と`srandom_5k_p2_random`は、1P側がS-RANDOM、2P側がRANDOMのSPで、全レーンをノートごとに押して、ノートが置かれたレーンを判定に出します。BMZのプレイヤー側の配置（`lr2_arrange_plan`）も、同じ`expected.csv`と照合します（`bmz-player`の`the_player_places_the_shared_single_play_random_second_side_cases_as_openlr2_does`）。
