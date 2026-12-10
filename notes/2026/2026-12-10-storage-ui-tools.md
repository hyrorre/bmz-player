# 保存先の補助操作（キャッシュの削除・マニュアルを開く）

2026-12-10。Issue #229 の「Data / Storage」の補助操作のうち、`Clean cache` と
`Open manual` / `Open troubleshooting docs` を BMZ メニュー「一般 → 保存先」に追加した。
`Show package type / update method` は PR #230 で追加済み、`Migrate data...` は別の PR で扱う。
仕様は [設定](../../docs/settings.md#一般) に記載した。

## キャッシュの中身の調査（main 71b1bd9）

`AppPaths::cache_dir` に書き込むものを `rg cache_dir` でたどった結果:

| 場所 | 書き込む処理 | 削除してよいか |
| --- | --- | --- |
| `song-archive-assets/` | `song_archive::cache::materialize_entry`（選曲画面の画像・プレビュー・曲テキストを書庫から1件ずつ取り出す） | よい。次に必要になったとき取り出し直す |
| `system-bgm-loudness-v1.json` | `system_sound_manager`（システム BGM の音量解析） | よい。メモリ上の結果から書き直すか、次の解析で作る |
| `updates/` | `bmz_updater::cleanup::prune_update_cache_dir` が管理 | 使っていない版だけ。ダウンロード中のもの（`.bmz-download.lock`）は更新処理の lease が守る |

`partial-songs` はテスト用の名前で、実際には書かれない。
`BMZ_CACHE_DIR` は任意のフォルダを指定でき、ほかのアプリと共有しうるため、フォルダごと消す実装にはしなかった。

## 判断

- `song-archive-assets` は先に `.song-archive-assets-deleting-<pid>-<n>` へ改名してから消す。
  削除中に選曲画面が取り出しても、新しい `song-archive-assets` に作られて混ざらない。
  Windows では開いているファイルを含むフォルダを改名できないので、その場で消して、消せないファイルは飛ばす。
- 改名と取り出しがちょうど重なると、取り出したファイルが改名先に入り、その1件の画像・プレビューが
  表示されないことがある。選曲画面は結果を Missing として持つため、その曲を選び直すまで出ない。
  まれで実害が小さいので、取り出し側にロックは足していない。
- 削除は別スレッドで行い、egui 側は `mpsc::Receiver` を `try_recv` で待つ。WinitApp のサイズ上限
  （`app/tests/runtime.rs` の `winit_app_stack_size_stays_bounded`）に触れないよう、状態は `Option<Box<CacheCleanupUi>>` にした。
- 「マニュアル」「困ったとき」は既存の BMZ メニューの「マニュアル」ボタンと同じ処理（`manual_link_button`）で開く。
  「困ったとき」の URL は `manual/<locale>/NN-troubleshooting.md` の slug。全言語にそのページがあることをテストで確かめる。

## 検証

- `cargo test -p bmz-player --lib -- cache_cleanup ui::tests i18n app::tests::runtime`（Linux features）：通過。
  `cache_cleanup` は、BMZ が作るものだけを消すこと、途中で止まった削除の続き、フォルダが無い場合、
  リンクをたどらないこと（unix）を確かめる。UI は、別スレッドの削除が終わると結果を表示し続けることと、
  スレッドが結果を返さずに終わった場合に失敗として表示することを確かめる。
- Windows での改名失敗時の動作は、実機では確認していない。
