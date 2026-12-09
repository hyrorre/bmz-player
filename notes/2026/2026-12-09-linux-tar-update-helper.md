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

## 2回目のレビューへの対応

- 後片付けで`result.json`を書けなかった場合、作業ディレクトリは古いリース扱いになり、24時間後の削除で変更されたファイルのバックアップまで消えていた。
  - `backup`に何か残っている作業ディレクトリは、記録がなくても削除しないようにした。取り消した更新は`backup`を空にして作業ディレクトリごと消すので、区別できる。
  - `result.json`も`journal.json`も書けなかった場合は`updater/active.json`を残し、次の起動で後片付けをやり直す。
  - `crates/bmz-updater/src/linux_tar/tests.rs`の`a_backup_without_its_record_is_never_pruned`で、`result.json`（と`journal.json`）の書き込み失敗→リース解放→猶予経過→削除処理の後もバックアップが残ることを確認した。
- 本体をパッケージ内のディレクトリ（例：`resources/skins/default`）から起動していると、Linuxの作業ディレクトリはinodeで保持されるため、置き換えでバックアップへ移り、後片付けで消える。helperから再起動した本体の作業ディレクトリは、消えたディレクトリかバックアップの中になっていた。
  - helperは起動時（置き換えの前）に作業ディレクトリのパスを記録し、再起動するランチャーの`current_dir`をそのパスにする。新しい版の同じ位置がなければパッケージのディレクトリにする。`--version`の確認はパッケージのディレクトリで実行する。
  - ランチャーも、復旧の後に呼び出し元の作業ディレクトリのパスへ戻る（`pwd -P`で保存し、なければパッケージのディレクトリ）。
  - `linux_tar_helper.rs`の偽の本体は作業ディレクトリ（`pwd -P`）も記録する。`resources/skins/default`から起動したhelperが新しい版を同じパスで起動し、古いディレクトリは消えていることを確認した。SIGKILLの各手順の後に`resources/skins/default`から通常起動したときも、同じパスで起動することを確認した。
- 負荷をかけて`linux_tar_helper.rs`を繰り返すと、コピーした直後のhelperの起動が`Text file busy`（ETXTBSY）で失敗することがあった。別スレッドが同時にforkした子プロセスが、execするまで書き込み用のファイルを開いたままになるため。本体でも別スレッドがプロセスを起動すると起こり得るので、helperの起動は25ミリ秒間隔で最大40回再試行する。
- 同じ理由で、テストの`wait_for_helper`が`update.lock`を取得して閉じるだけだと、別のテストが同時にforkした子プロセスにロックが残り、ランチャーの復旧が「更新中」で止まることがあった。テスト側で明示的に`unlock`する（本体の起動時の確認は元から明示的に解放している）。修正後、4並列×40回の繰り返しで失敗なし。

## 未確認

- 公式ビルド（AlmaLinux 8.10、release）のhelperがAlmaLinux / Ubuntuのコンテナで動くことは、Optional Linux tar.gz workflowの`verify.py`で確認する。
- 公開鍵を含むLinux tar.gzのReleaseはまだないため、GitHubの実際のReleaseからの更新は未確認。
