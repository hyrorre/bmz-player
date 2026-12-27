# LR2のS-RANDOM履歴とDP FLIPの再現

2026-12-27。[PR #395](https://github.com/hyrorre/bmz-player/pull/395) で [#365](https://github.com/hyrorre/bmz-player/issues/365) と [#367](https://github.com/hyrorre/bmz-player/issues/367) に対応しました。基点は `afbd178cb` です。
BMS-IRの受付・送信は [#8](https://github.com/hyrorre/bmz-player/issues/8) の範囲です。今回はIRの形式や送信可否を変えていません。

## 配置の保存と対戦

1. [score.dbのスキーマ55](../../docs/score-persistence.md#鍵盤配置の保存と再生) に履歴ごとの配置記録を追加しました。
   EXの代表履歴をキーに、リプレイの自動保存を切っても配置方式、左右のseed、静的分岐、譜面変更を読み出せます。
   既存の9鍵の表で復元できる場合はそちらを使います。既存の行を推定で補完しません。
2. G-BATTLEの相手と `RIVALCHART` の自分側に同じ配置記録を渡しました。
   ルール名や `seed_scheme` からS-RANDOMの方式を決めると、LR2ルールでBMZ方式を使ったプレイが変わります。
   配置記録がない旧履歴や外部IRのS-RANDOMは、[従来の対戦条件](../../docs/score-persistence.md#g-battleのゴースト) を保ちます。

同じプレイの入力リプレイ、配置記録のみ、配置記録とゴーストを使い、通常ノート、LN、地雷、不可視ノートをレーンごとに照合しました。
この検証での「配置記録のみ」は、ゴーストを付ける前の配置情報から対戦譜面を作る経路です。
選曲のMYBESTでは、入力リプレイがなければ従来どおり有効なゴーストが必要です。
SPでの2P側の乱数消費、BMZ方式の静的分岐、相手側だけの譜面変更、破損した配置記録、`NONE` と `RIVALOPTION` もテストしました。
スキーマ55の追加でローカルライバルの読み込みが旧DBを拒否することが全体テストで分かりました。
ベスト一覧に新しい配置表は不要なため、ローカルライバルの参照に必要なバージョンは50に保ち、50〜55を読み取り専用でテストしました。

## DP FLIPの比較条件

[比較ツール](../../scripts/legacy-compare/README.md) でリプレイのop 206と計測ログの `dp_flip` を扱い、
通常の判定と地雷について記録された側も確認します。比較用の譜面・入力は合成したものです。
BMZはRust 1.101.0のデバッグビルド、比較スクリプトはPython 3.12.14、実行環境はLinux x86-64です。

- [OpenLR2 v261101](https://github.com/GOMazk/OpenLR2/tree/4ae445ad1825eb48735cbbe6e35fa95d032bc38e) のBMS読み込み、判定、集計とDxLibの乱数処理を、GCC 14.2で `openlr2_oracle.cpp` にリンクしました。
  画面、音声など比較に使わない呼び出しはスタブに置き換えました。BMZの配置や判定コードは参照側に含めていません。
- 生成した200譜面をLinux標準の並べ替えで比較すると、通常の読み込みの時点で31件に差がありました。
  OpenLR2の比較関数は小さい時刻差を整数に切り捨てるため、同値とみなすオブジェクトの順序が実装に依存します。
  [UCRTのqsort](https://github.com/huangqinjin/ucrt/blob/master/stdlib/qsort.cpp)（取得時のblob `986bcb7e51d5cce87159dbcc9ef048e7e229c214`）をリンクすると、通常読み込みの差は1件、配置時の差は5件になりました。
- 残る6件にはすべて40,029バイトのBGM行がありました。Linux用の `En_fileutil.cpp` は文字コード変換の出力が32 KiBを超えると行を空にします。
  Windows版は変換後の長さに合わせて領域を確保します。比較用ビルドでLinux版のバッファを128 KiBに広げ、同じASCII譜面を再比較したのが以下の結果です。
  Windowsのビルド済みライブラリや実機での確認はしていません。

## 再現手順

リポジトリのルートから実行します。`OPENLR2_ORACLE` はビルドした比較用実行ファイルの絶対パスです。
`fuzz.py` は出力先を作り直すので、専用ディレクトリを使います。

```bash
cargo build -p bmz-gameplay --example legacy_compare --locked
cargo test -p bmz-gameplay --example legacy_compare --locked
python3 -I -m unittest discover -s scripts/legacy-compare
python3 -I scripts/legacy-compare/fuzz.py --runner target/debug/examples/legacy_compare --oracle "$OPENLR2_ORACLE" \
  --dp-matrix 1 7 391 32766 --seed 1 --jobs 3 --hang-timeout 3 --output .local/dp-matrix-winlines
python3 -I scripts/legacy-compare/fuzz.py --runner target/debug/examples/legacy_compare --oracle "$OPENLR2_ORACLE" \
  --dp-flip --count 200 --seed 367 --jobs 3 --keymodes 10 14 --hang-timeout 3 --output .local/dp-fuzz-winlines
cargo test -p bmz-player --lib --locked -- dp_flip openlr2_battle_placement_tests
```

## 比較結果

固定譜面の各側は正規、MIRROR、RANDOM、S-RANDOM、S-RANDOM-EXの5通りです。
固定鍵は使いません。ゲージはGROOVE、HARD、DEATH、EASYから選び、同じ入力を両方に与えました。
配置後のレーン内の順序と開始時刻の倍精度値、LN終点、地雷、判定列、ゲージ、EX、コンボ、閉店、最終ランプ、CustomIR用の集計を比較しました。

| 譜面 | FLIP | 実行 | 一致 | 差 | 配置不能 | 時刻が非有限 | 未定義 | 一致した判定数 |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 固定10K | OFF | 100 | 100 | 0 | 0 | 0 | 0 | 831 |
| 固定10K | ON | 100 | 100 | 0 | 0 | 0 | 0 | 829 |
| 固定14K | OFF | 100 | 100 | 0 | 0 | 0 | 0 | 796 |
| 固定14K | ON | 100 | 100 | 0 | 0 | 0 | 0 | 862 |
| 生成10K | ON | 106 | 71 | 0 | 29 | 6 | 0 | 8,975 |
| 生成14K | ON | 94 | 63 | 0 | 25 | 5 | 1 | 10,787 |

- 配置不能の54件は、OpenLR2の配置が3秒で終わらず、BMZが `would_not_terminate` を返したものです。
  別途、2P側の5本のLNを保持中にタップが来る10Kを1P S-RANDOM、2P正規、seed 1234で確認しました。
  FLIP OFFでは両者が終了し、ONのときだけ同じ配置不能を検出しました。
- 時刻が非有限の11件ではBPM 0によりOpenLR2のノート時刻が無限大またはNaNになりました。うち生成ケース118と120は初期BPMを指定していません。
  生成ケース146はレーン配列の範囲外参照に相当する `lr2_undefined` が立ち、実際に判定差がありました。
  生成分の集計ファイルの20,115判定にはこの353判定も含まれるため、表では `equal` の19,762判定だけを集計しました。
- 実行ログと参照用のビルドは `.local/` 以下だけに置き、共有していません。比較用の14譜面と期待値は `scripts/legacy-compare/cases/` にあります。

## 本体のプレイ開始と保存

[DP FLIPの仕様](../../docs/legacy-judge.md#dp-flip) に従い、ローダーが配置を確定したときだけ後段の反転を省きます。
本体では、10Kはseed 1、14Kは391で、各50設定の配置をOpenLR2から採取した `placements.csv` と照合しました。
10Kのseed 391はRANDOMが正規と同じ表になるため、全50設定の違いを検出できるseedを選びました。
各ノートの格納先とレーン内の順序、LNの両端とペア、皿、地雷のダメージと時刻も照合しました。
左右を入れ替えても不可視ノートが移動しないこと、配置不能・BMZ拡張時の代替配置も確認しました。

さらに、両譜面の `case.json` にあるseed 391と入力を本体の `GameSession` に渡しました。
10Kは1P S-RANDOM・2P RANDOM、14Kは1P MIRROR・2P S-RANDOM-EXで、どちらもFLIPを有効にしました。
各11判定と地雷2個の時刻・レーン・判定またはダメージが `expected.csv` と一致しました。
両方ともEX 20、最大コンボ11、BP 2、GROOVE 100、判定ルール上の結果はFULL COMBOでした。
この比較にはS-RANDOM-EXに対するBMZ固有のアシストによる保存制限を含めていません。

リプレイ、同一配置リトライ、G-BATTLEでは、以前のBMZ方式と新しいOpenLR2方式を区別します。
レビューで見つかった、空の2Pチャンネルで一覧の7KをLR2が14Kと読むケースも追加しました。
一覧の鍵数でFLIPを解除したり、リプレイから2P側の入力・開始時のホールドを取り除いたりしないことを確かめました。
LR2のseedがなく静的分岐を記録した場合も、`RIVALCHART MIRROR` の反転には読み込み後の鍵数を使います。
FLIPなしで一覧の5KをLR2が7Kと読む場合も、BMZ方式のS-RANDOMで6・7鍵の入力を保持します。
ルール欄がない旧リプレイは選曲時のルールをメモリ上で補います。判定リビジョン9のDSCが記録時にBMSの鍵数を維持した場合も、2Pの入力が残ります。

## PRレビュー後の追加確認

- FLIPもS-RANDOMも使わない正規・MIRROR・RANDOMでも、LR2で読み込んだ鍵数で対戦入力を検証しました。
  空チャンネルで5Kから7K、7Kから14Kになる譜面と、逆に一覧の14Kを7Kでプレイする譜面を使いました。
- 旧共有seed方式で2Pの値がなくても、1Pから両側を復元できました。左右独立の方式では、
  固定側の配置表だけでノートごとに配置する側のseed不足を見逃さないようにしました。
- 10K・14Kの正規・MIRROR・RANDOMとDP FLIPの組み合わせもスキーマ55に記録し、入力リプレイと
  MYBESTの配置を照合しました。旧履歴では実際に適用したFLIPと左右のseedを使い、
  元の分岐が分からない場合は対戦開始時に選んだ分岐を同一配置リトライでも使いました。
  seedのないRANDOMは反転せず、インポート履歴にはローカルの配置情報を使わないことも確認しました。

## 検証結果

- `cargo fmt --check`、`cargo check --workspace --locked`、`cargo clippy --workspace --all-targets --locked -- -D warnings` が通りました。
- `cargo test --workspace --locked --no-fail-fast` は初回実装時に8,963件、PRレビュー後の修正時に8,971件成功しました。
  いずれも失敗0件、既定で対象外170件でした。子プロセスの集計は重複するため除きました。
- 既定で対象外のうち、[選曲の対戦入力テスト](../../docs/development.md#テストの一時リソースと並列実行) は修正後もXvfb上で単独実行して成功しました。
- 初回実装時に、比較ツールのRustテスト28件と、OpenLR2の比較用実行ファイルを指定したPythonテスト18件が通りました。
- 実機の入力・音声・GPU、Windows版の実プレイ記録と実際のIRでは確認していません。
