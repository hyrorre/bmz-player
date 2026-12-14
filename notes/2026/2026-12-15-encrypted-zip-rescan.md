# 暗号化ZIPの再スキャン通知

譜面を含まない暗号化ZIPを探索の失敗として数えていたため、ライブラリの再スキャンで処理できなかった譜面やフォルダがあると表示された。EverythingとWindows標準の探索で同じ通知が出た。

再スキャンではZIPの目録にあるファイル名に、既存の書庫内の譜面判定を適用する。譜面がない場合は空の一覧として扱う。譜面がある場合は暗号化を理由にZIP全体をスキップし、通知にZIP名を出す。複数件の場合は件数と先頭のZIP名を表示し、全パスはスキャンのログに記録する。空の一覧はスキャン用のキャッシュに保存する。

現在の仕様は [曲の書庫対応](../../docs/archive-songs.md) を参照。

Windowsの分離したデータディレクトリで、発端のZIPのコピーと、文書のみ・譜面入りのAES暗号化ZIPをCLIで走査した。Windows標準の探索とEverythingの両方で、譜面入りのZIPだけが暗号化を理由に報告された。発端のZIPを直接指定した場合も、探索スキップと取り込み失敗は0件だった。ゲーム画面の通知文は自動テストで確認した。

`cargo fmt --check`、`cargo check -p bmz-player --locked`、`cargo clippy -p bmz-player --all-targets --locked -- -D warnings`、`cargo test -p bmz-player --locked` が成功した。テストは4,086件成功、153件が対象外（`ignored`）。空になったZIPの古い譜面登録を削除する既存テストも成功した。
