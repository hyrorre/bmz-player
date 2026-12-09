# Linux tar.gzのアプリ内更新をhelper方式にした記録

実施日: 2026-12-09。対象はPR #231（Issue #229の2段目）。仕様は[自動更新](../../docs/auto-update.md#linux-targz)と[Linux tar.gz](../../docs/linux-tar.md#アプリ内の更新)にまとめた。

## 変更の理由

最初の実装（PR #231のbbfb4d8）は、本体のプロセスが自分の`bin`・`lib`を置き換え、`updater/instance.lock`を共有から排他へ変えて他のプロセスを締め出していた。レビューで次の問題が指摘された。

- 置き換えの途中で止まると、次の起動で動くのは置き換え途中の`bin`・`lib`で、復旧処理そのものが起動できない場合がある。
- `flock`の共有→排他の変更は不可分ではなく、ほかのプロセスに割り込まれる。
- 準備の後に変更されたファイルを、後片付けで消してしまう。
- 準備の後に作業ディレクトリが変更された場合を、適用の直前に確かめていない。
- 後片付けの失敗を、適用の失敗として扱っている。

## 方針

- 置き換えは、本体の終了後に`updater/`へコピーした`bin/bmz-updater`が行う。Windows portableと同じREADY/APPLYの受け渡しを使う。
- ロックは`update.lock`（更新・復旧が排他、起動時の確認が共有）と`instance.lock`（各プロセスが共有、helperは本体の終了後に排他）に分け、共有→排他の変更をしない。
- ランチャーは`updater/active.json`があれば、`bin/`を起動する前に`updater/bmz-updater --recover`を実行する。
- 適用の直前に、展開した新しい版を全ファイル照合し直し、manifestのSHA256を準備時と比べる。
- 後片付けは、旧版のmanifestと一致するバックアップだけを消す。失敗しても新しい版を起動し、警告を表示する。
- helperは`glibc`と`libgcc_s.so.1`だけを使う。`libgcc_s.so.1`はhelperと一緒に`updater/lib/`へコピーし、RUNPATHを`$ORIGIN/lib:$ORIGIN/../lib`にする。

## 検証

- `crates/bmz-updater/tests/linux_tar_helper.rs`：実際のランチャーとhelperのプロセスで、置き換えの各手順の直前にhelperをSIGKILLし、通常の起動で新旧どちらか一方の版が揃うことを確認した。ランチャーの復旧処理を外すと失敗することも確認した。同時に2つの更新、更新中の起動、ほかのプロセスが終わるまでの待機も確認した。
- `scripts/e2e-linux-tar-update.py`：チェックアウトを0.5.5、コピーを0.5.6としてテスト用の鍵でdebugビルドし、ローカルのGitHub代わりのサーバーと署名付き`release.json`を用意した。Xvfb（lavapipe）上で更新ダイアログのボタンをxdotoolで押し、次の2つが通った。
  - 0.5.5 → 0.5.6：「アップデート」「更新して再起動」の後、helperが置き換えて0.5.6を起動し、「Updated to BMZ Player 0.5.6」を表示した。ポータブル配置の`data`と`resources/skins/my-skin/`は残った。
  - 起動できない0.5.6（`--version`が終了コード127）：helperが0.5.5に戻して起動し、「Could not update to BMZ Player 0.5.6」と理由を表示した。配布ファイルは更新前と同じだった。
- `cargo test --workspace --locked --features bmz-player/pipewire,bmz-player/linux-evdev --no-fail-fast`：6,660件通過、失敗0（Rust 1.100）。

## 未確認

- 公式ビルド（AlmaLinux 8.10、release）のhelperがAlmaLinux / Ubuntuのコンテナで動くことは、Optional Linux tar.gz workflowの`verify.py`で確認する。
- 公開鍵を含むLinux tar.gzのReleaseはまだないため、GitHubの実際のReleaseからの更新は未確認。
