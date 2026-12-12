# 所属難易度表の表示順

[Issue #233](https://github.com/hyrorre/bmz-player/issues/233) では、表を再取得するとスキンの所属表示順が変わると報告された。所属照会が使っていた `rowid` は、表の更新で所属行を削除して挿入し直すと変わり得る。

所属照会を選曲一覧と同じ順序に合わせた。通常表の順位は既存の照会引数から取得し、現在の IR アカウントの表は通常表の後に表名・取得元 URL 順で並べる。表内の複数レベルと重複処理には従来の行順を使う。設定 UI で取得元リストを編集した場合は既存の Select 再読み込みを呼ぶ。

単曲 Result は Play 開始時の所属を保持する。動画出力も同じ照会を使い、出力準備時点の所属を保持する。スキン向けの契約は [BMZ Difficulty Table Refs](../../docs/skin.md#bmz-difficulty-table-refs) に記載した。

## 検証

- Windows の `cargo fmt --check` と `cargo check -p bmz-player --locked` は成功した。
- `cargo test -p bmz-player --locked -- --test-threads=1` は3,917件成功、失敗0件、無視138件。設定順の入れ替え、再取得後の Select と単曲 Result、IR 表の順序、旧 DB の読み取りを確認した。
- `bmz-skin` と `bmz-render` の所属難易度表テストは各1件成功した。Lua コールバックと `20400`、`20401〜20410` を確認した。
- `cargo clippy -p bmz-player --all-targets --locked -- -D warnings` は、既存の `install_egui_cjk_fonts` が Windows で未使用になる `dead_code` で停止した。実ウィンドウでの操作確認は未実施。

## PR #243 のレビュー対応

現在の IR アカウントの表が通常の取得元にも登録されている場合、Select は IR 表の一覧を末尾に追加し、重複する URL の最後の順位を使う。所属照会もこの場合は IR 表として並べるようにした。回帰テストでは同じ設定を現在の IR アカウントあり・なしの両方で照会し、順序を確認する。

SQLite のメモリ DB で修正前の不一致と修正後の順序を確認した。Windows の `cargo fmt --check`、`cargo check -p bmz-player --locked`、`cargo test -p bmz-player --locked -- --test-threads=1` は成功した。全テストは3,917件成功、失敗0件、無視138件。
