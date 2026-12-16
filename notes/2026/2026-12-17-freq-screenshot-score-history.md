# FREQ をスクリーンショット名とプレイ履歴に記録する

#281。FREQ +7 で撮影すると、難易度に続く曲名が `[1.50x] 曲名` になります。LR2oraja Endless Dream の本家と rian 版は、プレイ中・単曲リザルトのファイル名に、倍率が付いたスキン用の `STRING_FULLTITLE` を使っていました。BMZ でも既存のスキン用書式と撮影フレームの基準 FREQ を使います。 [LR2oraja ED のファイル名](https://github.com/seraxis/lr2oraja-endlessdream/blob/main/core/src/bms/player/beatoraja/external/ScreenShotFileExporter.java#L49-L91) · [rian 版の曲名](https://github.com/rian-eimu/lr2oraja-endlessdream/blob/264f31b4837094e07c248bb707f034f0729fcf76/core/src/bms/player/beatoraja/skin/property/StringPropertyFactory.java#L252-L265)

`score.db` v50 で、単曲・コース各曲の履歴とコース総合成績に FREQ の半音値を保存します。移行前の履歴は `NULL`、新規の等速プレイは `0` です。コース総合はプレイ済みの全曲に共通する半音値を使います。 [スクリーンショットの操作](../../docs/controls.md#スクリーンショットのファイル名) · [スコア保存仕様](../../docs/score-persistence.md#単曲の保存判定)

## 検証

- Windows の `bmz-player` のビルド、`cargo fmt --check`、`cargo check`、全ターゲットの Clippy を確認しました。通常の Windows 環境で 4,122 件のテストが通りました。サンドボックス内ではハードリンクなどへのアクセス制限があり、通常環境で再実行しました。
- Windows のオフスクリーン GPU テストで、Select で受けた撮影要求から Result を描画し、`[1.50x]` を含むファイル名の PNG を読み戻しました。
- 実ウィンドウへのキー入力は Computer Use の操作承認が得られず、F12 操作は未確認です。
- 分離したプロファイルでアプリを起動し、FREQ +7、リプレイ自動保存オフでプレイを終了しました。`score.db` の `user_version = 50`、`score_history.freq_semitones = 7`、空の `replay_path` を確認しました。v49 からの移行と、旧履歴の `NULL` はテストで確認しました。

## PR #283のレビュー対応

- コース総合リザルトは共通FREQをスキン描画、Luaロード、スクリーンショットの命名に使います。ステージでFREQが異なるときは倍率を表示せず、BPMは等速で表示します。
- 単曲のDB履歴とリプレイには、保存時に補正した同じ半音値を使います。既存の移行を再実行する取り込みテストでは、成功後にテストDBのスキーマ番号を現行値に戻します。
- Winitの回帰テストは、通常コース、段位コース、倍率の異なるステージ終了状態を組み合わせたリプレイの総合結果を比較します。Luaの曲名とBPM、描画スナップショット、PNGのファイル名、保存対象コースのDB値を確認します。
