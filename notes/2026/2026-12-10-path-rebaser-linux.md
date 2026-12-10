# 保存済みパスの付け替えの共通化と `data rebase-paths`

2026-12-10。Issue #229 の「`Migrate data...`（必要な配布形式のみ）」と、#230 のレビューで
別 PR に回した「`PathRebaser` の共通化」の作業記録。仕様は
[Linux tar.gz 配布](../../docs/linux-tar.md#保存済みのパスを付け替える)に記載した。

## 背景

Linux tar.gz のポータブル配置を別の場所へ移したり、XDG・Flatpak の保存先から `data` へコピーしたりすると、
`config.toml` と `library.db` などに記録された絶対パス（HTTP/IPFS で取得した譜面の保存先が自動登録された
曲フォルダなど）が古い場所を指したままになる。これまでは「曲フォルダを登録し直して再スキャン」と案内していた。
Windows の旧 AppData → `data` の自動移行（#222）には同じ問題を解く `PathRebaser` があったが、
`paths/migration.rs` の中にあり、Windows 以外では使われていなかった。

## 判断

- hyrorre の方針（#230 のレビュー）どおり、新しい自動移行は足さない。起動時に保存先が移ったかを判定する処理も
  入れず、利用者が `bmz-player data rebase-paths FROM [TO]` を実行したときだけ書き換える。
- GUI のボタンにはしなかった。BMZ の起動中は設定と DB を開いているため、書き換えるには BMZ を終了する必要がある。
  コマンドは `.bmz-data-migration.lock` の排他ロックを取り、同じ保存先を使う BMZ が動いていれば何もしない。
- 既定は確認だけ（`--dry-run`）で、`--apply` で書き換える。`songs merge` などの既存のコマンドに合わせた。
  書き換えるファイルは先に `backups/rebase-paths-*` へ保存する。
- `PathRebaser` と各ファイルの付け替えを `paths/rebase.rs` へ移し、移行と共通にした。変えた点:
  - 件数と例（`RebaseReport`）を返す。DB は `apply` が false ならトランザクションを取り消す。
  - TOML は一時ファイルに書いてから置き換える（Unix では元の権限を引き継ぐ）。
  - 曲フォルダの一覧と統合時に優先するフォルダは、付け替え先が既にあれば元のまま残す（以前は重複していた）。
  - 新しい場所が元の場所の中にある場合（`/old` → `/old/data`）、その中のパスを二重に付け替えない。
  - 付け替え先がデータの保存先でなければ、スキンを `data:` ではなく絶対パスで付け替える（`SkinRefs`）。
  - お気に入りの手がかりが NULL の行を飛ばす（以前は読み込みでエラーになりえた）。
- 付け替えの対象は #222 と同じ（`config.toml`、`library.db`、各プロファイルの `profile.toml`・`collection.db`）。
  付け替える列が今のスキーマにあることをテストで確かめる。

## 検証

- `paths::` のテスト（移行のテストを含む 100 件）、`data_cmd`、CLI の解析テストが通過。
- debug ビルドで、`songs add`・`songs load` した保存先を別の場所へ移し、`data rebase-paths` の確認 →
  `--apply` → `songs list`・`songs load`（2 件とも変更なしとして読み飛ばし）を確かめた。2 回目の実行は
  書き換えるものなし。GUI を同じ保存先で起動している間は「BMZ Player is using ...」で終了した。
- Windows 向けには、`/mnt/project-files/tools/winmig` の手順で `migration.rs`・`rebase.rs` を
  `x86_64-pc-windows-gnu` の clippy に通した。stub の crate には `data_cmd.rs` が無いため
  `SkinRefs::Absolute` が未使用と出るので、`-A dead_code` を付けて確認した（それ以外の警告は無し）。
- 実際の tar.gz パッケージ・Flatpak からのコピーでの確認はしていない。
