# 譜面音源のサンプルレート変換と3 GiB上限

Satelliteのsl9「糸引く夏のエデンにて。 [Insane]」は44.1 kHzのステレオ音源を758個使う。float PCMの容量は、元のレートで約1.57 GiB、96 kHzに変換すると約3.41 GiB、192 kHzでは約6.82 GiBになる。修正前のWindows版では96 kHzのプリロードで `chart decoded audio exceeds limit 3221225472 bytes` を再現し、44.1 kHzと48 kHzでは全音源を読み込めた。

出力レートへの事前変換を含む初回の読み込みが譜面単位の上限に達した場合、失敗した読み込みを破棄してから全音源を元のレートで読み直す。キャッシュと並列デコードを含め、再試行にも3 GiBの同じ上限を適用する。再生時はミキサーが既存の補間経路を使って出力レートへ変換する。[Play前のロード](../../docs/gameplay-runtime.md#play前のロード)

## 実譜面での検証

Windowsのreleaseビルドで、RME Babyface ProのWASAPI共有出力を使用。譜面のSHA-256は `b0f85d6a773967b3b6be224066215aa96b0e6e6f3067955392c5d49279bffe60`。各レートで新規プロセスと検証専用のデータを使い、等速のオートプレイをResultまで実行する。BGAは無効。BMZのストリーム実効レートとコールバック診断を取り、Windowsの48 kHzミックスをWASAPIループバックで監視する。

メモリは起動からResultまでのプロセス全体を、Windowsのピークワーキングセットとピークコミットで確認する。3 GiB上限は譜面PCMの予約量に適用され、プロセスには描画や別のキャッシュなどの確保もある。

| BMZの実効レート | ロード | コールバック最大処理時間 | ループバックの欠落フレーム | ピークワーキングセット | ピークコミット |
|---|---|---:|---:|---:|---:|
| 96 kHz | 758音源、1.96秒 | 2.35 ms | 0 | 3.77 GiB | 3.98 GiB |
| 192 kHz | 758音源、2.31秒 | 6.29 ms | 0 | 3.99 GiB | 4.17 GiB |

両レートで元のレートへの読み直しが発生し、Resultまで到達した。ストリームエラー、コールバック処理超過、音声エンジンのロック失敗、コマンド破棄、出力タイムライン補正は各0件。ループバックの不連続フラグも0件だった。測定範囲はソフトウェアのデジタル出力まで。ログと計測スクリプトは `.local/performance/sl9-rate-fallback/` に置いた。

## 自動検証

Windowsで `cargo fmt --check`、`cargo check --workspace --locked`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked --no-fail-fast`、`cargo build -p bmz-player --release --locked` が成功した。回帰テストでは小さな予算で事前変換を失敗させ、元のレートでの再試行、96 kHzと192 kHzでの補間、キャッシュの共有、元のレートも上限を超えたときのサンプルバンク復元を確認した。
