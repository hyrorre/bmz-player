# スクリーンショットのファイル名に譜面レベルを補う

beatoraja の参照ソース `83574048` では、プレイと単曲リザルトで難易度表のレベル文字列を優先し、空なら譜面レベルを `LEVEL12` の形式で付ける。
BMZ でも手動撮影の決定・プレイ・単曲リザルトにこの優先順位を適用する。
譜面レベルも空なら難易度を省略し、コース総合はコース名とクリアタイプを使う。

譜面レベルは撮影フレームのスナップショットから取得する。コースの決定画面では表示用のコース名を設定する前のステージ譜面を参照する。
命名規則は[操作方法](../../docs/controls.md#スクリーンショットのファイル名)を参照。

Windows では `cargo fmt --check`、対象 crate の `cargo check --locked` と `cargo clippy --all-targets --locked -- -D warnings` が通過した。
制限環境ではジャンクションやハードリンクなどに依存するテストが失敗した。通常の Windows 環境で `cargo test -p bmz-player --locked --no-fail-fast` を再実行し、ライブラリテスト 4095 件が通過した。
オフスクリーン GPU テストでは、選曲中に出した撮影要求を単曲リザルトで処理し、`LEVEL12` 付きの PNG が保存されることを確認した。
操作ガイドの Prettier チェックと `bun test bmz-ir-web/tests/manual.test.ts` も通過した。実ウィンドウの手動撮影と Windows 以外での実行は未確認。
