# MY BESTフォルダの読み込み改善

MY BESTはプレイ回数上位10譜面を求めるため、有効な曲ルートの全譜面を読み込み、譜面ごとのスコアを照会していた。
ランプ・スコア分布の集計も同じ抽出を実行していた。

`play_count > 0` が必須の仮想フォルダでは、現在のルールと通常のDPオプション区分でプレイ回数が正の譜面のハッシュを先に読む。
ライブラリは既存のSHA-256インデックスを使って候補を読み、有効な曲ルートで絞る。
譜面ごとのLN設定によるスコアキー解決、抽出条件、同回数時の順序、重複排除と件数制限は既存の処理を通る。
スコアDBの候補抽出とスコア照会を同じ読み取りトランザクションで実行する。

## 計測条件

Windows、Core i9-12900K、releaseビルド。比較対象のベースは `1a9018bd8`。
SQLiteのbackupで作った127,623譜面・ベストスコア5,104行のDBを使用した。
有効な曲ルートは10件、ルールはbeatoraja、LN設定はAUTO(LN)。
候補抽出後に読み込む譜面は5,845行だった。

同じreleaseバイナリの `profile_select_navigation` で、組み込みMY BESTと、同じ結果になる `clear > 0 && !(play_count == 0)` を指定したプロファイル上書きを比較した。上書き側は従来の全譜面を読む経路を通る。
`BMZ_SELECT_BENCH_FOLDER=bmz-filter:my-best` を指定し、`enter` と `bmz-filter:my-best` の出力をそれぞれ一覧と集計の計測値に使った。他の設定とDBは両方で共通とした。
一覧の時間にはworker内のDB接続、行の補足情報、ソート、登録元の解決を含む。集計の時間はDB接続後の処理を測った。
入力から実ウィンドウに表示されるまでの時間は未計測。

## 計測結果

別プロセスで実行順を交互にし、最初の1組を除く8組の中央値を比較した。

| 処理 | 従来 | 改善後 | 短縮率 |
| --- | ---: | ---: | ---: |
| MY BESTを開く一覧の読み込み | 1,235.2 ms | 138.4 ms | 88.8% |
| ランプ・スコアランク集計 | 1,485.8 ms | 132.2 ms | 91.1% |

全試行で一覧11行（譜面10件とRANDOM SELECT）の内容と順序をハッシュ照合し、ランプ・スコアランク両方の件数も一致した。
生ログは `.local/my-best-perf-EL4eG8/benchmark.ndjson` に保存した。

仮想フォルダの仕様は [select-folders.md](../../docs/select-folders.md)、計測用データとコマンドは [選曲画面のフォルダ読み込みとスキン描画の計測](2026-11-24-select-performance.md#再計測) を参照。

## 検証

`cargo fmt --all --check`、`cargo check -p bmz-player --locked`、`cargo clippy -p bmz-player --all-targets --locked -- -D warnings` が成功した。
`cargo test --release -p bmz-player --locked --no-fail-fast` は3,567件成功、失敗0件、無視117件。
回帰テストでは有効な曲ルート、書庫内譜面、LN・ルール・DP区分、同回数時の順序、重複排除後の上限、集計、未プレイを含むプロファイル上書きを確認した。
