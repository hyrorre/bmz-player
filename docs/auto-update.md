# 自動更新

BMZ Playerの更新確認・ダウンロード・適用の動作と、更新の署名・公開設定・検証手順をまとめた文書です。
アプリ内の更新はWindows portable、macOSの配布`.app`、Linux tar.gzが対象です。Linux tar.gzは、更新用の公開鍵を含む公式ビルドを書き込める場所へ展開した場合だけで、それ以外は[手動](linux-tar.md#手動で更新する)で更新します。Releaseの`.flatpak`は更新元を含まないため、新しい`.flatpak`を同じインストール先へ入れ直します（[Flatpak版の更新](linux-tar.md#更新とflatpakからの移行)）。
更新確認の設定は[配布パッケージ](packaging.md#アプリの更新確認)、Release添付の`release.json`は[Releaseメタデータ](release-metadata.md)を参照してください。

## 利用者向けの動作

- Windows portableは現在の配置を更新します。installerへの切替はしません。
- macOSの配布`.app`はSparkle 2.9.6でbundle全体を更新します。
  更新ダイアログにダウンロードと展開の進み具合を表示し、「更新して再起動」の前に、本体を閉じてアプリを置き換え、自動で起動し直すことと、置き換えの間はウィンドウを表示しないことを案内します。
- Linux tar.gzは展開したディレクトリの配布ファイルを置き換えます。保存先と、利用者が追加したファイルはそのまま残します。
- 更新確認の設定・チャンネル・スキップ版は既存の`config.toml`の`[updates]`を使います。
- 確認・通知・更新適用は、起動準備が終わった後の選曲画面だけで行います。Viewer、CLIの動画出力、プレイ画面、リザルト画面では適用しません。
- 「アップデート」で取得・検証し、「更新して再起動」で適用します。自動ダウンロード・無人更新は行いません。
- ダウンロードはキャンセル可能です。Selectを離れると中断し、戻ってから再試行できます。部分ダウンロードは再利用せず先頭から取得します。
- macOSの展開はSparkleの処理で、途中キャンセル要求は遅くともインストール準備完了時に反映します。
- 再起動は同じデータ・キャッシュ・ログ・リソースの保存先とプロファイルを引き継ぎ、Selectへ戻ります。譜面起動・Viewer・export等の元の引数は再実行しません。
- Windows portableでは、本体を閉じてから再起動するまで、更新helperが進捗ウィンドウを表示します。
  更新前のダイアログでも、一度閉じて別のウィンドウに進み具合を表示することを案内します。詳細は[適用中の表示](#適用中の表示)です。
- Linux tar.gzでも、本体を閉じてから起動し直した本体のウィンドウが開くまで、別のウィンドウに進み具合を表示します。
  更新前のダイアログで、そのことと、失敗したときは元の版を起動することを案内します。詳細は[適用中の表示](#適用中の表示-1)です。
- 新しい版を初めて起動すると、選曲画面で「BMZ Player x.y.z に更新しました」を表示します。
  「リリースページを開く」はその版のReleaseを開きます。判定は`[updates].last_run_version`で、全OSと手動更新でも表示します。
  この通知は更新の確認結果とは別に持ちます。閉じる前に新しい版が見つかった場合は、閉じた後にその案内を表示します。
- 既存の旧版からは、この機能を搭載する版まで一度手動更新します。

## Windows installer

インストーラー版はアプリ内更新でもWindows Setupを実行するため、旧版からの更新時にも
[`.bmzreplay` の関連付け](packaging.md)を登録します。通常起動時のレジストリ変更はありません。
portable版の更新では関連付けを登録しません。

Windows Setupは配布ファイルのみを上書きし、`resources`を一括削除しません。
配布物に含まれない追加スキン・フォント等は、同梱スキン内の追加ファイルも含めて残します。
SxS 版への上書きでは、新しい本体と `dll/` のハッシュを確認してから、旧 installer manifest に記録された
exe 横 DLL のうち SHA-256 が一致するものを `updater/installer-dll-backup/` へ退避します。
旧 manifest で確認できない DLL、利用者が変更した DLL、ほかの旧配布ファイルは保持します。
使用中の DLL は元の場所に残り、アプリを閉じて同じ Setup を再実行すると退避を再試行します。
配布ファイルのインストールが完了しなかった場合や、新しい本体と `dll/` の検証に失敗した場合は、旧 DLL を保持します。
アンインストール時の既定動作では未知ファイル、退避した DLL、ユーザーデータを保持します。
対話式アンインストールでユーザーデータ削除オプションを明示的に選択した場合（2段階確認・既定は「いいえ」）、またはサイレント実行で `/PURGEDATA` を指定した場合のみ、
そのインストール先に属する管理データ（`{app}\data` 配下の設定・DB・プロファイル・スキン・キャッシュ・ログ、および `{app}\updater` 配下の状態・バックアップ）を `bmz-updater.exe` 経由で削除します（外部 BMS フォルダ、環境変数指定フォルダ、BMZ IR 上の記録、未知のファイルは削除しません）。
他インストールと共有され得る旧 AppData（`%APPDATA%\BMZ Player` / `%LOCALAPPDATA%\BMZ Player`）はサイレント `/PURGEDATA` では削除せず、対話式アンインストールで実パスを明示した別の2段階確認に同意した場合のみ削除します。
削除時は親ディレクトリを含む全パス構成要素でシンボリックリンク・Windows ジャンクション（reparse point）を拒否し、リンク先の外部ファイルを削除しません。また、削除開始前に `updater/instance.lock`・`updater/update.lock` → `<data_dir>/.bmz-data-migration.lock`（プレイヤー起動側と同じ取得順、非ブロッキング `try_lock`）の排他ロックと Windows 上での SQLite DB・ログファイル使用中チェックを行い、他の BMZ Player（exe 横の `data/`・旧 AppData のいずれを使用中のプロセスやロック非対応の旧版を含む）が使用中または移行中であれば管理データを一切削除せずに中止します。使用中や権限不足・リンク検出で削除できなかったパスはアンインストールログ（`/LOG=...`）に記録し、`BMZ_PURGE_STATUS=OK` / `BMZ_PURGE_STATUS=FAILED` を出力します。対話時は警告ダイアログを表示し、サイレント実行時は `/LOG=...` または `/PURGESTATUS=<ファイル>` で削除成否を判別できます（`bmz-updater.exe --purge-installer-data` / `--purge-legacy-appdata` 単体は失敗時に非ゼロ終了コードを返します）。
また、Setup は en / ja / ko / zh-CN / zh-TW の多言語に対応し、完了画面から選択言語のマニュアルを開くチェックボックス（サイレント時は実行しない）を提供します。
配布物と同じパスの編集済みファイルはSetupの上書き対象なので、編集用コピーは`data_dir/skins`へ置きます。
この仕様は修正版Setupから適用され、旧Setupによって既に消えたファイルを復元するものではありません。

## Windows portable

`updater/bmz-package.json`は配布形式・target・version・updater protocol・配布物のファイル一覧とSHA256を持ちます。
`data`の有無やカレントディレクトリから配布形式を推測しません。メタデータのない旧版・開発ビルドは自動適用しません。
installer作成中だけ`kind=installer`とし、ZIP用stagingは`kind=portable`に戻します。
旧配置の直下`bmz-package.json`も読み込めます。新配置のメタデータが存在する場合は優先し、
壊れていても旧配置や別の保存先へフォールバックしません。
portableのデータは環境変数の上書きを最優先とし、未指定時は必ずexe横の`data`を使います。
保存先の詳細は[Windowsの保存先と優先順位](packaging.md#windows-の保存先と優先順位)を参照してください。

更新アーカイブには`BMZ Player/`が一つあり、本体exe、DLL、`resources/`、
`updater/bmz-updater.exe`、`updater/bmz-package.json`、空の`updater/instance.lock`だけを収録します。
protocol 4 の SxS パッケージでは、DLL と SxS manifest を `dll/` に置きます。
manifestにないファイル・リンク・Windowsの特殊名・展開先外のパスを拒否します。
ダウンロードは署名済みのサイズ・SHA256を照合し、展開ファイルも個別に照合します。

更新先の`updater/job-*/stage`に展開し、同一ボリューム内のrenameで適用します。
空き容量の確認と適用時のrenameには Windows の拡張長パスを使います。
SxS 版の起動確認では空の隔離ディレクトリを使います。更新作業パスが長い場合は、起動確認用のディレクトリを Windows の一時フォルダに作ります。
配置先のパスが Windows の作業ディレクトリの上限（約258 UTF-16コード単位）を超える場合、自動再起動はヘルパーの作業ディレクトリを引き継ぎます。
更新の適用後、自動再起動のプロセスを開始できなかった場合や、再起動した本体が入力を受け付ける前に異常終了した場合は、
適用済みのバージョンを手動で起動するよう案内します。理由は `update.log` に記録します。
`updater/bmz-updater.exe`は`job-*/helper.exe`にコピーして実行するため、updater自身も更新できます。
helperが準備完了してから本体を正常終了し、すべてのpackaged BMZプロセスの共有ロック解放を待ちます。
60秒以内に終了しない別プロセスがあれば更新を中止し、強制終了はしません。
新規配置では共有ロックを`updater/instance.lock`、更新排他ロックを`updater/update.lock`に置きます。
旧配置からの移行時は旧ロックとも協調します。新配置のポータブル版は起動時に、
完了済みの`.bmz-update/job-*`をバックアップとログごと`updater/legacy-backups/`へ移し、
空になった旧フォルダを削除します。同名の退避先が存在する作業フォルダや、結果記録がない作業フォルダは元の場所に残します。
旧配置の本体メタデータやヘルパー、未完了の更新記録がある場合は旧配置の整理を見送ります。
整理は起動時の共有ロックを保持したまま行います。別の起動や更新ヘルパーが整理中の旧ロックを開く場合は短時間再試行します。
旧ロックを別プロセスが開いている場合は整理を見送り、次の起動で再試行します。
`.bmz-instance.lock`と`.bmz-updater.lock`のうち、削除できるのは空で書き込み可能な通常ファイルです。
読み取り専用や空でないファイル、ディレクトリ、reparse point は残します。残したファイルは、
バックアップの退避や旧ロックの削除を行った起動で、対象と理由をまとめて報告します。整理する対象がない起動では報告を繰り返しません。
旧ロックとして使用できるファイルに競合がなければ、残すファイルがあっても完了済みのバックアップを退避します。
アクセス権限により旧ロックを確認・整理できない場合は、その理由を報告して整理を見送ります。

本体と更新ヘルパーは既存のロックファイルを読み取りアクセスで開くため、読み取り専用属性が付いたロックも使用できます。
新配置に残った任意の旧ロックの位置にあるディレクトリや reparse point はそのまま残します。
旧配置の起動や、旧ロックとの協調が必要な更新・復旧では、必要な旧ロックが通常ファイルでなければ処理を中止します。
新配置で旧ロックを作成するのは、旧配置の本体メタデータか、旧作業フォルダの未完了記録がある場合だけです。
v0.5.4 以前の更新ヘルパーはロックファイルを書き込みアクセスで開きます。
これらの版から更新する際にロックファイルが読み取り専用の場合は、BMZを閉じて属性を外してから更新します。

設定、DB、スコア、リプレイ、追加曲、ユーザースキン、未知のファイルは更新対象にしません。
旧版で管理していた廃止DLLも退避して除去します。新しい配布ファイルと未知の既存ファイルが衝突した場合は更新を拒否します。
同梱ファイルへのユーザー変更を含め、旧ファイルは`job-*/backup`に保持します。
protocol 4 の `dll/` 移行では、新しい同梱 DLL と同名の未管理ルート DLL がある場合も適用前に停止します。
flat 版へ SxS 版を手で上書き展開した場合など、ルートに残った DLL のうち、
インストール済みの manifest かルートに残った旧 `bmz-package.json` に同名・同じ SHA-256 の記録があるものは、
同梱ファイルと同様に退避します。記録と一致しない DLL はユーザーのファイルとして扱い、同名なら適用前に停止します。
排他ロック中に新版を配置し、旧 DLL を退避した状態で新版の `--version` を実行します。
loader エラー・タイムアウト（30 秒）・version 不一致なら旧配置を復元し、失敗のメッセージを閉じた後に旧版を起動します。
`--version` は保存先の初期化や DB migration より前に終了します。
更新結果と退避ファイルの対応表は`job-*/result.json`、結果ログは`job-*/update.log`に残ります。
退避ファイルは自動削除しません。容量を空ける際は内容を確認して、完了済みjobディレクトリを削除します。

### 適用中の表示

本体を閉じてから再起動するまでは、helperが表示を担当します。
本体がhelperへ適用を指示した後、helperはWindows標準の進捗ダイアログ（`IProgressDialog`）を開きます。
キャンセルと最小化はできません。Windowsの仕様で、表示までに約1秒かかります。

1行目は現在の段階、2・3行目は「更新が終わると自動で起動する」「このウィンドウが閉じるまで起動しない」の案内です。
段階は次の順に進みます。

| 段階 | 進捗バー |
|---|---|
| BMZの終了を待つ | なし |
| 更新ファイルを確認する | 確認済みのファイルサイズの合計 |
| ファイルを置き換える | 置き換え・退避の操作数 |
| 新しいバージョンの起動を確認する（SxS版のみ） | なし |
| BMZを起動する | 完了 |

ダイアログは行を折り返さないため、翻訳の各行は短くします。
再起動した本体が入力を受け付ける状態になるまでダイアログを閉じません。
本体が終了した場合や30秒を過ぎた場合も閉じます。
それまでに本体が0以外の終了コードで終了していた場合は、再起動の失敗として扱います。
30秒を過ぎた場合や、入力待ちを確認できない場合（コンソール版等）は失敗にしません。
ダイアログの文言は、本体がUIの表示言語で`request.json`の`texts`に入れて渡します。
`texts`がない、または一部の項目がない要求は、その項目を英語で表示します。

適用の失敗はhelperがメッセージボックスで知らせます。

- 旧版の配置が残っている場合は「以前のバージョンのまま使えます」と表示します。
  メッセージを閉じた後に旧版を起動します。先に起動すると、そのウィンドウにメッセージが隠れるためです。
  メッセージの表示中にBMZが起動された場合は、重ねて起動しません。
- 未完了の更新記録が残る場合や、その確認に失敗した場合は、実行中のhelperを使う`--recover`コマンドを表示します。
  BMZは起動しません。コマンドはPowerShell用の形式です。パスは`'`で囲み、`$`等を展開させません。
  メッセージボックスはCtrl+Cで本文をコピーできます。
- 末尾に英語のエラー詳細を付けます。同じ内容は`update.log`にも記録します。旧版を起動できなかった理由も追記します。
- 適用後に再起動できなかった場合や、再起動した本体が起動中に異常終了した場合は、
  更新は完了したことと、手動で起動する方法を警告として表示します。更新は戻しません。

helperへ適用を指示する前の失敗（helperの起動・準備の失敗等）は、本体のダイアログに表示し、本体は閉じません。
helperは更新前にインストールされていた版を使います。そのため、この表示はこれを搭載した版から次の版へ更新する時から有効です。
搭載した版への更新では、旧helperで適用するため表示されません。更新後の通知は新しい本体が表示するため、搭載した版への更新でも表示します。

### 中断・復旧

複数ファイルの置換は一括の原子的操作ではありません。`updater/active.json`の記録と退避ファイルから復旧します。
旧`.bmz-update/active.json`も検出・復旧できます。両方に未完了記録がある場合は処理を拒否します。
通常の適用失敗は自動で旧版へ戻します。途中でプロセス終了・電源断が起きた場合、次回起動は未完了状態を検出して停止します。
すべてのBMZプロセスを閉じてから実行する:

```powershell
& 'C:\Games\BMZ Player\updater\bmz-updater.exe' --recover 'C:\Games\BMZ Player'
```

本体やupdaterの置換途中で通常のexeが存在しない場合は、該当jobのコピーを使う:

```powershell
& 'C:\Games\BMZ Player\updater\job-...\helper.exe' --recover 'C:\Games\BMZ Player'
```

これは適用途中の復旧用です。新版起動後にDB migrationが済んだ状態での旧版への自動ダウングレードは行いません。
旧配置に残っている場合は直下の`bmz-updater.exe`、旧更新作業なら`.bmz-update/job-*/helper.exe`を使います。

### updater の互換性

実装上の最新 protocol は4です。新しい本体は署名付き`release.json`を優先し、assetが存在しない場合だけ
従来の`updates.json`を読みます。新形式の取得・署名・内容検証が失敗した場合は旧形式へ戻りません。
署名済み更新情報の`min_updater_protocol`を満たさない場合は、
`bridge_tag`が指す旧形式の橋渡し版へ先に更新します。次回起動後、新updaterが最新版を取得します。
橋渡しは現在版より新しく、目的版より古く、選択チャンネル内にあることを検証します。最大8段で打ち切ります。
橋渡し版のReleaseと`updates.json`を削除しません。
`bmz-package.json`の`min_updater_protocol`も「このパッケージを読んで適用するのに必要なprotocol」を指します。
新helper自身がprotocol 2でも、橋渡し版のパッケージ形式とこの値は1を維持します。

protocol 1から2への配置移行は次の順序で行う（このコード変更だけではReleaseを公開しない）:

1. Repository variable `BMZ_WINDOWS_UPDATER_LAYOUT=legacy`を設定し、新旧配置対応の本体と
   updaterを旧配置で含む橋渡し版を公開します。package / releaseのminimum protocolは1です。
2. 橋渡し版を公開後、`BMZ_WINDOWS_UPDATER_LAYOUT=grouped`（既定値）に戻し、
   `BMZ_UPDATE_BRIDGE_TAG`にその公開済みタグを設定します。
3. それより新しい版を公開します。minimum protocolは2です。protocol 1の利用者は橋渡し版を
   経由してから新配置へ進みます。移行時は旧helper・旧メタデータを退避して除去し、新メタデータを最後に確定します。

新配置で橋渡しタグが未設定の場合、公開workflowと更新情報生成は失敗させます。
`BMZ_MIN_UPDATER_PROTOCOL`を下げても、新配置をprotocol 1として公開することはできません。
ローカルのパッケージ作成・公開しないdry runには橋渡しタグは不要です。

protocol 3は統合Releaseメタデータへの対応を示します。groupedパッケージ内部の形式は変わらず、
`updater/bmz-package.json`の最低protocolは2を維持します。protocol 3の本体・helperを含む
橋渡し版Bも、旧`updates.json`の最低protocolは2にします。B公開後に最低protocolを3へ
引き上げる場合は、`BMZ_UPDATE_BRIDGE_TAG`をBへ切り替えます。
形式・公開設定・段階的な移行は[Releaseメタデータ](release-metadata.md)を参照してください。

### protocol 4 の配布順

1. Windows 8.1 または Server 2012 R2 の app-local UCRT と更新経路を
   [互換ビルドの手順](windows-compat.md#sxs-版の検証)で検証します。
2. exe 横 DLL と旧 updater 配置の橋渡し版を公開します。本体と helper は protocol 4、
   package / release の最低 protocol は 1 です。`BMZ_WINDOWS_DLL_LAYOUT=flat`、
   `BMZ_WINDOWS_UPDATER_LAYOUT=legacy`、`BMZ_MIN_UPDATER_PROTOCOL=1` を使います。
3. 次の版で `dll/` と grouped updater に移行します。package / release の最低 protocol は 4、
   `BMZ_WINDOWS_DLL_LAYOUT=sxs`、`BMZ_WINDOWS_UPDATER_LAYOUT=grouped`、
   `BMZ_MIN_UPDATER_PROTOCOL=4`、`BMZ_UPDATE_BRIDGE_TAG=橋渡し版のタグ` を使います。
   旧版向けに橋渡し版と `updates.json` を保持します。

初期設定は `flat` です。SxS の公開 CI は、橋渡しタグの updater protocol、公開済み portable ZIP と Setup、
互換 `updates.json` の両形式の最低 protocol を照合します。Windows-only 検証の `windows_sxs` は、
repository variable にかかわらず検証対象の配置を選びます。

## Linux tar.gz

展開したディレクトリ（以下、パッケージ）の配布ファイルを置き換えます。
本体がダウンロードと検証を行い、置き換えは本体の終了後に更新helper（`bin/bmz-updater`）が行います。
helperは`updater/`にコピーしたものを実行するため、置き換え中の`bin`・`lib`に依存しません。
実装は`crates/bmz-updater/src/linux_tar*`と`crates/bmz-player/src/update/linux_tar.rs`です。

### 対象

次の条件をすべて満たすときだけ、アプリ内で更新します。満たさない場合、更新ダイアログと「一般 → 保存先」は[手動の手順](linux-tar.md#手動で更新する)を案内します。

- `bin/bmz-player`の隣にランチャーと`build-manifest.json`があり、そのversionが実行中の版と一致する
- `build-manifest.json`に更新helper（`bin/bmz-updater`）がある
- `BMZ_UPDATE_PUBLIC_KEY`を埋め込んだビルドである（[公開設定](#linux-targz-1)）
- パッケージと、その直下のディレクトリ（`bin`・`lib`・`resources`など）に書き込み権限がある

### 確認とダウンロード

署名付き`release.json`を公開鍵で検証し、`linux-x64-tar` / `tar`のartifactのURL・サイズ・SHA256を使います。
既存のWindowsクライアントは`update`をWindows以外のartifactに付けると検証に失敗するため、Linux tarのartifactには`update`を付けません。
`updates.json`は読まず、橋渡し版もありません。
更新に必要なprotocolは、展開後の`build-manifest.json`の`min_updater_protocol`（省略時は1）で判定します。
実装のprotocol（現在は1）を上回る場合は適用せず、リリースページからの手動更新を案内します。
ダウンロード先とサイズ・SHA256の照合はWindowsと同じです。

### 展開と準備

パッケージ内の`updater/job-*/stage`へ展開します。同じファイルシステムに置くことで、適用をrenameだけで行えます。

- 受け付けるのは`bmz-player-v<version>-linux-x64/`の下のディレクトリ・通常ファイル・相対symlink・hard linkだけです。symlinkの参照先はパッケージの外を指せません。
- 展開したファイルのSHA256・サイズ・実行権限、symlinkの参照先が、同梱の`build-manifest.json`の`files.runtime`と完全に一致することを確認します。manifestにないディレクトリも受け付けません。
- ファイルの書き込み後に、実行ファイルには`0755`、それ以外の通常ファイルには`0644`を設定します。`umask 0077`でも配布時の権限を復元し、プロセス全体の`umask`は変更しません。
- パッケージは`data/`（ポータブル配置）と`updater/`を含められません。

続けて、パッケージを変更せずに次を確認し、展開した`build-manifest.json`のSHA256とともに`prepared.json`へ記録します。ここで失敗した場合は何も変わりません。

- 新しい版であることと、targetが一致すること
- インストール済みの`build-manifest.json`にないエントリ（利用者が追加したファイル）が、新しい版の配布ファイルやディレクトリと重ならないこと
- `bin`・`lib`・`resources`などがsymlinkに置き換えられていないこと
- 書き込み権限と、空き容量（旧パッケージの合計サイズの1.25倍＋256 MiB）

更新ダイアログでキャンセルした場合や、適用せずに終了した場合は作業ディレクトリを削除します。
プロセスが途中で終了して残ったものは、次の起動時に削除します。使用中の作業ディレクトリは`lease.lock`で判別します。
作成時は`lease.lock`を取得するまで作業ディレクトリ自体もロックします。
起動時の削除処理は作業ディレクトリごとに排他ロックを取り、使用中やほかのプロセスが削除中のものは待たずに飛ばします。
`lease.lock`が残っている場合は削除が終わるまでそのロックも保持し、リースのない未適用の作業ディレクトリは最終更新から24時間を過ぎたものだけを削除します。

### ロック

`updater/`の2つのロックファイルで、更新と実行中のプロセスを分けます。共有ロックを排他ロックへ変えることはしません（`flock`ではこの変更が不可分にならないため）。

| ファイル | 保持するプロセス |
|---|---|
| `update.lock` | helperが受け渡しの確認から新しい版の起動まで、復旧が処理中に排他で保持します。各プロセスは起動時の確認の間だけ共有で保持します。 |
| `instance.lock` | パッケージから起動したBMZ（Viewerや動画出力を含む）が、終了まで共有で保持します。helperは本体の終了後に排他で取得します。 |

起動時の確認は次の順に行います。読み取り専用の配置でロックファイルを作成できない場合は、確認とロックを行いません。

1. `update.lock`を共有で取得します。取得できない場合は、更新中である旨を標準エラー出力へ表示して終了します。
2. `updater/active.json`が残っていれば、後述の「中断・復旧」の処理を行います。
3. `build-manifest.json`のversionが実行中の版と異なる場合は、更新が終わった後に古いバイナリで起動したものとして、ランチャーから同じ引数で起動し直します。起動し直したプロセス（`BMZ_UPDATE_RESTARTED`）と、BMZが自分で起動するプロセス（動画出力のworkerなど）はそのまま続けます。
4. `instance.lock`を共有で取得し、使われていない作業ディレクトリを削除して、`update.lock`を解放します。

### 適用

1. 「更新して再起動」を押すと、本体はインストール済みのhelperを`build-manifest.json`と照合して`updater/bmz-updater`へコピーします。helperが読み込む`libgcc_s.so.1`も`updater/lib/`へコピーします。
2. 本体はhelperを`--apply`で起動します。helperは`update.lock`を排他で取得し、準備した内容を確認して`READY`を返します。ここで失敗した場合は本体がダイアログに表示し、BMZは閉じません。
3. 本体は進捗ウィンドウを開いてから`APPLY`を返して終了します（[適用中の表示](#適用中の表示-1)）。helperは、同じパッケージのBMZがすべて終了して`instance.lock`を排他で取得できるまで最大60秒待ちます。
4. 置き換えの直前に、展開した新しい版のすべてのファイル・ディレクトリを`build-manifest.json`と照合し直し、manifestのSHA256が`prepared.json`と同じであることを確認します。旧版の状態も改めて確認します。
   準備時と置き換えの直前に、上書きを防ぐ操作と2つのファイルを一度に入れ替える操作（`renameat2` の `RENAME_NOREPLACE` と `RENAME_EXCHANGE`）を作業フォルダで試します。新版の起動確認中にもファイルが追加・変更される可能性があるため、更新前に追加ファイルがない場合も確認します。利用できない環境ではファイルを移す前に更新を中止します。手動で更新してください。
5. `updater/active.json`に手順を記録します。
6. 利用者が追加したエントリを、新しい版の同じ位置へ移します。
   パッケージ直下の項目と利用者のファイルの親ディレクトリは、削除後の再作成で inode 番号が再利用されないよう、照合中にファイル記述子を保持します。配布ファイルの検証後に直下の項目を確認し、利用者のファイルを移す前に親を上から順に照合します。
   元のディレクトリをバックアップへ移した後にも、配下に新しい項目やフォルダの差し替えがないか確認します。同期ソフトなどが移動中にファイルを追加していた場合は更新を中断し、元に戻します。移動済みのファイルと同名で保存された場合は両方を残し、下記の競合解消を待ちます。
7. 直下のエントリを順に置き換え、元のものを`backup/`に残します。順序はディレクトリ、`lib`、`bin`、ファイル、ランチャー、`build-manifest.json`です。
   ディレクトリは2回のrenameで入れ替えます。ランチャーなどのファイルは適用時も復旧時も1回で入れ替え、どちらも残します。作業側のファイルのinodeを`exchange.json`に記録し、中断後も入れ替えの前後を判別します。
   ダウンロード後の準備、helperの起動、本体の終了待ち、配布ファイルの検証の各段階で、直下のどの名前が空いていたかを確認します。同期ソフトなどがその場所にファイルを復元した場合は、上書きせずに更新を中止します。元のディレクトリを退避した直後に同名の項目が作られた場合は、その項目を`updater/recovered-job-*`に移して元のディレクトリを戻します。
8. 新しいランチャーで`--version`を実行し、30秒以内に新しいversionを表示することを確認します。共有ライブラリの読み込みもここで確認します。
   確認後、退避した元のディレクトリをもう一度調べます。更新前から開いていた端末などで元のディレクトリに追加したファイルを検出した場合も、更新を中断して元の版に戻します。
9. `active.json`に完了を記録し、後片付けをします。
10. helperはロックを解放し、保存先の4つの環境変数（絶対パス）と`--profile`を引き継いでランチャーを起動します。PipeWireの環境変数は本体を起動したときの値に戻します。
    作業ディレクトリは、本体の作業ディレクトリと同じパスにします。パッケージ内のディレクトリ（`resources/skins/default`など）から起動していた場合も、置き換えた新しい版の同じ位置になります。そのパスがなくなっていればパッケージのディレクトリにします。
    8の`--version`の確認は、パッケージのディレクトリで実行します。

8までに失敗した場合は、逆の順にrenameして元の版に戻し、元の版を起動します。
起動した元の版は「BMZ Player x.y.z に更新できませんでした」と英語の詳細を表示します。
helperは結果を`updater/notice.json`に書きます。本体は選曲画面で通知を表示できるようになったときに読み取って削除し、BMZのログにも記録します。バックアップを残した場合は`updater/job-*/update.log`にも記録します。
更新確定後の後片付けに失敗した場合は、中断からの復旧時にも選曲画面で警告を表示します。通知が JSON で 64 KiB を超える場合は、エラー件数と保存先を表示します。詳細は該当する `updater/job-*/result.json` の `cleanup_errors` と同じフォルダの `update.log` で確認できます。
旧版の `build-manifest.json` を削除した直後に中断し、残った空フォルダをすべて削除できた場合は警告を出しません。照合できないファイルが残っていれば、バックアップを保持して通知します。
適用に失敗した場合は、更新前後のバージョンと理由を`updater/update.log`に追記します。元の版に戻して作業フォルダを削除した後も確認できます。
更新後に新しい版のランチャーを起動できなかった場合や、元の版に戻した後にそのランチャーを起動できなかった場合も、
起動しようとしたバージョンと理由を`updater/update.log`に追記します。バックアップを残した場合は`updater/job-*/update.log`にも追記します。

### 適用中の表示

helperは`glibc`と`libgcc_s.so.1`だけで動くため、ウィンドウを開けません。進捗ウィンドウは、本体の実行ファイルを`--bmz-update-progress`で起動した別のプロセスです。
実装は`crates/bmz-player/src/update/linux_tar/progress_window.rs`です。

1. helperが`READY`を返した後、本体は進捗ウィンドウを起動し、helperの標準出力をその標準入力につなぎます。
   文言（UIの表示言語）とフォントのディレクトリは環境変数`BMZ_UPDATE_PROGRESS`でJSONとして渡します。
2. 進捗ウィンドウは、フォントを読み込み、最初のフレームを画面に出せてから`SHOWN`を返します（Waylandではウィンドウは最初のフレームで表示されるため）。本体は最大10秒待ってから`APPLY`を返して終了します。
   10秒以内に`SHOWN`が来ない場合や、別の応答・応答なしで終了した場合は、本体が進捗ウィンドウを終了させ（`SIGKILL`の後に回収）、表示なしで更新を続けます。
   開けなかった場合も更新は続けます。進捗ウィンドウは`instance.lock`を持たず、パッケージのファイルを読まないため、置き換えを妨げません。
3. helperは`APPLY`の後、1行ずつ報告を書きます。書き込みは別のスレッドで行い、読む側が止まっても更新を待たせません。

| 行 | 意味 |
|---|---|
| `PROGRESS <段階> <済> <全体>` | 段階は`waiting`、`verifying`（確認済みのファイルサイズ）、`replacing`（置き換え・退避の操作数）、`checking`、`cleaning`（照合した旧ファイルの数）、`starting` |
| `OUTCOME updated` / `failed` / `interrupted` | 新しい版にした / 元の版に戻した / 元に戻せずに止まった |
| `READY` | 起動し直した本体のウィンドウが開いた |

同じ段階の進捗は、30ミリ秒ごとに最新のものだけを書きます。段階が変わったときと、その他の行は必ず書きます。
進捗ウィンドウは、段階の名前、進捗バー、Windowsと同じ2行の案内を表示します。
進捗バーは確認・置き換え・後片付けで進み具合を示し、起動では満たした状態にします。終了待ちと新しい版の確認は量を測れないため、バーの代わりに回転する印を表示します。

4. helperはランチャーを起動するとき、標準出力のパイプを10番以上のファイル記述子に複製し、その番号を`BMZ_UPDATE_READY_FD`で渡します。
   起動し直した本体（元の版に戻した場合も含む）は、起動時にこの記述子を引き取り（以後に起動するプロセスへは渡しません）、最初のフレームを画面に出せたとき（描画が失敗・省略されたフレームは数えません）に`READY`を書いて閉じます。
5. 進捗ウィンドウは`READY`で閉じます。`starting`から90秒たっても`READY`が来ない場合も閉じます。
   `READY`より先に入力が終わった場合は、次のメッセージと「閉じる」ボタンを表示します。

| 入力が終わる前の最後の報告 | 表示 |
|---|---|
| 報告なし（本体が`APPLY`を返さなかった） | 何も表示せずに閉じる |
| `OUTCOME updated` | 更新は完了したが、起動できなかったこと |
| `OUTCOME failed` | 更新できず、元の版のままであること |
| `OUTCOME interrupted`、または結果なし | 更新が途中で止まったことと、もう一度起動すると完了または元に戻してから起動すること |

作業中はウィンドウを閉じられません。この表示は、これを搭載した版から次の版へ更新する時から有効です（進捗ウィンドウはインストール済みの本体、報告はインストール済みのhelperが担当します）。

### 後片付け

完了後、展開した作業用のファイルを削除し、旧配布ファイルのバックアップは`build-manifest.json`と一致するもの（SHA256・サイズ・実行権限、symlinkの参照先）だけを削除します。
変更されていたファイルや、照合できなかったファイルは`updater/job-*/backup`に残し、`result.json`に一覧を記録します。残すものがなければ作業ディレクトリごと削除します。
後片付けに失敗しても更新は完了しています。新しい版を起動し、残したものと手順の記録（`journal.json`）を保持して、更新完了の通知に警告を添えます。

`backup`に何か残っている作業ディレクトリは、`result.json`や`journal.json`がなくても、使われていない作業ディレクトリとして削除しません。
`result.json`も`journal.json`も書けなかった場合は、`updater/active.json`（完了の記録）を消さずに残します。次の起動で後片付けをやり直し、記録を書けた時点で`active.json`を削除します。
選曲画面を開く前に後片付けが成功した場合は、同じ更新元・更新先の後片付けに関する古い警告を通常・予備の両方の保存先から取り除きます。別の版の警告や復旧時の退避先の通知は残します。

### 中断・復旧

ランチャーは、`updater/active.json`があり`updater/bmz-updater`を実行できる場合、`bin/`のものを起動する前に`updater/bmz-updater --recover`を実行します。
復旧で作業ディレクトリが移動する場合があるため、ランチャーは復旧の後に呼び出し元の作業ディレクトリと同じパスへ戻ります。そのパスがなくなっていればパッケージのディレクトリから起動します。
起動時の確認でも同じ処理を行います。復旧は`update.lock`と`instance.lock`の両方を排他で取得できるときだけ行い、取得できない場合は起動を中止します。

- 完了の記録がない場合は、記録した手順を逆にたどって元の版に戻します。ランチャーは戻した版を起動し直し、その版は更新できなかったことを表示します。
- 完了の記録がある場合は、後片付けだけを行い、新しい版を起動します。

元の版に戻すときは、入れ替えたディレクトリを新版の配布一覧と照合します。
入れ替え後に追加されたファイルは、元の版と衝突しなければ同じ場所へ戻します。
中断中に利用者が改名したファイルやスキンも新しい名前で扱い、旧名が見つからなかったことを通知します。
旧名が複数あれば件数と名前を通知します。長い一覧は救出先の `missing-entries.json` に保存し、通知にファイル名を表示します。同名のファイルがあるときは `missing-entries-1.json` から順に空いている名前を使います。
配布ファイルと同じ名前に変わったディレクトリは、中身ごと救出先へ移します。
同名の項目がある場合や元のディレクトリに書き込めない場合、同期のためにディレクトリを開けない場合は、追加されたファイルを`updater/recovered-job-*`に残します。編集された配布ファイルもここに残します。
新版の配布一覧を検証できない場合も、照合できないファイルをそこに退避します。このディレクトリは自動削除しません。
復旧中も別のアプリが作業中のディレクトリや開いているファイルへ保存できるため、残りの新版も救出先の`remaining/`にまとめて残します。
同名の項目がある場合は`remaining-1/`から順に空いている名前を使います。
元の版へ追加ファイルを戻せなかった場合、復旧処理が新たに作成した親フォルダは、空のままなら取り除きます。こうして更新の再試行時に余分な空フォルダが新版と衝突するのを防ぎます。
読み取り専用で個別に移せなかった追加ディレクトリ、一覧を取得できなかったディレクトリや、復旧後に開いたままのファイルに保存した変更は、この中も確認してください。
パッケージ1個分ほどの容量を使う場合があります。ほかのアプリを閉じて必要なデータを取り出したら、救出先を削除できます。
退避した場合は、更新失敗直後に元の版に戻したときも、次回の起動時に復旧したときも、通知に退避先を表示します。
復旧が終わる直前に再び中断しても起動時に通知できるように、`updater/active.json` を削除する前に退避先と旧名の情報を `updater/notice.json` に保存します。
通常の通知ファイルを保存できない場合は `updater/notice-fallback.json` を使います。両方とも保存できない場合は、復旧した版を起動できるように、標準エラー出力に退避先と旧名の情報を出して復旧を終えます。
CLI や Viewer を先に起動しても通知は残ります。ウィンドウを開けなかった場合や、プレイやリザルトに直接進んで選曲画面に戻らず終了した場合も、次に選曲画面を開くまで通知を残します。旧名が多い場合は、通知の本文をスクロールして確認できます。

更新前からあった利用者のファイルやディレクトリを戻せない場合は、復旧を停止し、
両方のデータと `updater/active.json` を残します。次のように対処し、ランチャーを起動し直してください。

- 復旧先に同名の項目が再作成された場合は、エラーに表示された復旧先の項目をパッケージ外へ退避します。復旧後に両方の内容を確認できます。
- 直下の配布ファイルが同名の読み取り専用ディレクトリに置き換わっていて移動できない場合は、そのディレクトリを退避するか、書き込み権限を戻します。
- 移動元や復旧先の親ディレクトリがリンクやファイルに変わった場合は、エラーに表示された場所のリンクやファイルを退避し、そこに元のディレクトリを中身ごと戻します。`updater/job-*/stage` 内の場合もあります。リンクを外すだけでは元のデータを復旧できません。

どのrenameの直後に強制終了しても、通常の起動で新旧どちらか一方の版がすべて揃うことを、`crates/bmz-updater/tests/linux_tar_helper.rs`で確認しています。
DB migration後の旧版への自動ダウングレードは行いません。

## 更新の署名と公開設定

### Windows

- Repository variable `BMZ_UPDATE_PUBLIC_KEY`: Ed25519公開鍵のraw 32 bytesをbase64化した値です。
- Repository secret `BMZ_UPDATE_PRIVATE_KEY`: 対応するEd25519秘密鍵のPKCS8 PEMです。
- 本体のビルド時に`BMZ_UPDATE_PUBLIC_KEY`を埋め込みます。キー未設定のローカルビルドではportable自動適用を無効にします。
- `scripts/generate-release-metadata.mjs`はキーの対応を確認し、統合`release.json`と互換用
  `updates.json`を同じ配布物情報から生成・署名します。旧形式のpayload bytesへの署名も維持します。
- SHA256だけでなく、公開鍵で署名を検証してから対象URL・サイズ・version・protocolを使用します。

キーは管理者が一度生成し、安全にバックアップします。秘密鍵をリポジトリや配信先へ置きません。
鍵交換時は、旧鍵で署名した橋渡し版に新公開鍵を埋め込んで先に配布する必要があります。
同じ版の更新ファイルを後から異なる内容へ差し替えず、新しいversionを発行します。

### Linux tar.gz

Windowsと同じ`BMZ_UPDATE_PUBLIC_KEY`を使います。`scripts/package-linux-tar.sh`は、環境変数にあればビルド用コンテナへ渡します。
値は`build-manifest.json`の`update_public_key`にも記録します。対応ソースから再ビルドする場合も、同じ値を指定するとアプリ内の更新を使えます。
**Release Apps**の公開時に未設定なら、Linux tarジョブを失敗させます。
**Optional Linux tar.gz** workflowやローカルのビルドは公開鍵を持たないため、アプリ内の更新を行いません。

### macOS

Apple Developer Program未加入でも公開できます。アプリ本体・同梱framework/helperは
アドホック署名し、更新ZIPにはSparkleのEdDSA署名を付けます。両者は別の署名で、
Developer ID署名・公証を使わない場合も更新ZIPの署名検証は必須とします。

- Repository variable `BMZ_SPARKLE_PUBLIC_KEY`: Sparkle `generate_keys`が表示する公開鍵です。
- Repository secret `BMZ_SPARKLE_PRIVATE_KEY`: Sparkle `generate_keys -x <ファイル>`が書き出す秘密鍵ファイルの内容です。
- 公開には上記の公開鍵・秘密鍵が必要です。鍵は一度生成して継続使用し、安全にバックアップします。
- Appleの証明書・Keychain・`BMZ_MACOS_NOTARY_*` secretsは任意です。未設定ならアドホック署名で公開し、公証・staplingを省略します。
- Developer ID署名用secretsが揃っていればその証明書を使い、公証用secretsも揃っていれば公証・staplingを行います。設定済みの署名・公証処理が失敗した場合は公開を中止します。
- ローカルで組み込む場合は`bash scripts/prepare-sparkle.sh /tmp/bmz-sparkle`を実行し、
  `BMZ_SPARKLE_DIR=/tmp/bmz-sparkle`と`BMZ_SPARKLE_PUBLIC_KEY`を指定し、package scriptに`--bundle-dylibs --ad-hoc-sign`を渡します。
- 配布用`.app`にSparkle.frameworkをコピーし、入れ子のhelper / XPC / frameworkから順に署名します。
- 更新ZIPはコード署名後（公証する場合はstapling後）に最終生成し、SparkleのEdDSA署名を付けます。展開前の署名検証を有効にします。
- Feedは`update-feed` prereleaseの`appcast-{stable|prerelease}-{x64|arm64}.xml`です。
- Sparkleの自動スケジューラー・自動ダウンロード・システム情報送信は無効です。BMZが確認時刻を管理します。
- Sparkleの表示は独自の`SPUUserDriver`（`crates/bmz-player/native/sparkle.m`）が受け取り、本体の更新ダイアログへ渡します。
  ダウンロードは受信量と全体のサイズを進捗バーに使います。Sparkleが展開開始を通知すると0%の展開バーに切り替え、以降は`showExtractionReceivedProgress:`の値（0〜1）を使います。
  展開率を報告しないWindowsとLinuxでは、ダウンロードのバーを表示したままにします。
- Read-only mount、App Translocation、権限不足などの失敗はSparkleのエラーとReleaseページへの導線で扱います。
- 再起動時の保存先は`~/Library/Caches/net.hyrorre.bmz-player/update-restart.json`に一時保存します。
  同じインストール先で引数なしに起動した時だけ消費し、10分で失効します。
- 「更新して再起動」の承認後もwinitのイベントループと`NSApplication.delegate`を維持します。
  Sparkleが再起動延期handlerを渡した場合は、winitループ内で設定・未完了スコアを保存し、
  音声・入力・スキン・BGA等のワーカーと描画資源を停止してからhandlerを一度だけ呼びます。
  Sparkleが契約上このdelegate callbackを呼ばず直接終了する場合も、winitの通常終了処理が
  同じ冪等な終了準備を実行します。EventLoop終了後にCocoa run loopを再開しません。

未加入での最小設定はSparkleの公開鍵variable・秘密鍵secretのみです（Windows用更新署名キーは別途必要）。
Appleの署名・公証secretsは未設定のまま、通常のRelease公開または`upload_to_release=true`で配布します。
アドホック署名はAppleによる開発元確認・公証を提供しないため、ダウンロードしたアプリの
初回起動などでGatekeeperの警告や利用者による許可操作が必要になる場合があります。
ZIPを展開して`.app`をApplications等の書き込み可能な場所に配置し、
[Appleの案内](https://support.apple.com/ja-jp/102445)に従って起動します。

API / 配布仕様: [Sparkle](https://sparkle-project.org/documentation/)、
[SPUUserDriver](https://sparkle-project.org/documentation/api-reference/Protocols/SPUUserDriver.html)です。

### CI の公開順

1. Windows portable / installer、macOS両CPU版、Flatpak、Linux tarと対応ソースを生成・検証です。
2. 最終macOS ZIPに署名し、署名付き`release.json` / `updates.json`とSHA256SUMSを生成します。
3. 配布アーカイブ・SHA256SUMSをReleaseへ添付です。
4. 完成した`release.json`、互換用`updates.json`、Sparkleフィードを最後に公開します。

`update-feed`の書込みはworkflow間で直列化します。既存フィードの履歴を保持し、古いOSで動く過去版を消しません。
署名キーを扱わないworkflow_dispatchは配布生成のdry runとして利用できます。

## 検証

```text
cargo test -p bmz-updater
cargo test -p bmz-player update
node --test scripts/generate-update-metadata.test.mjs
node --test scripts/generate-release-metadata.test.mjs
node --test scripts/verify-sparkle-signature.test.mjs
python scripts/test_sparkle_appcast.py
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
pwsh -NoProfile -File scripts/test-windows-installer.ps1
cargo build -p bmz-player -p bmz-updater
pwsh -NoProfile -File scripts/test-windows-package-paths.ps1
```

公開前には、更新署名付きの旧版→新版でWindows実配布物とmacOS両CPUの更新・再起動・最低対応OSを確認します。
Linux tar.gzは、公開鍵を含む旧版を既定の配置とポータブル配置に展開し、新版への更新・再起動・利用者の追加ファイルの保持を確認します。
GUIを通した更新は、次のスクリプトでも確認できます。チェックアウトを旧版、次のpatch versionにしたコピーを新版としてテスト用の鍵でdebugビルドし、
GitHubの代わりのローカルサーバーと署名付き`release.json`を用意して、Xvfb上で更新ダイアログのボタンをxdotoolで押します。
新しい版への更新・再起動と、新しい版が起動できないReleaseで元の版に戻ることを確認します。

```bash
python3 scripts/e2e-linux-tar-update.py
```

debugビルドだけが、`BMZ_TEST_UPDATE_SERVER`（GitHubへの要求の送り先）と`BMZ_TEST_UI_BUTTONS`（更新ダイアログのボタン位置の書き出し先）を読みます。
helperのdebugビルドは`BMZ_UPDATE_TEST_KILL_AT`で指定した手順の直前に自身を強制終了し（`crates/bmz-updater/tests/linux_tar_helper.rs`）、`BMZ_UPDATE_TEST_STEP_DELAY_MS`を指定すると各手順の前にそのミリ秒だけ待ちます。
GUIの確認スクリプトはこれで進捗ウィンドウを数秒間表示させ、`WORK_DIR/screens`にスクリーンショットを保存します。
Setupの回帰検証はInno Setupの`iscc.exe`を必要とします。独自AppIdと`.local/installer-test-*`の
隔離配置を使い、新規・更新・再インストール・アンインストールで未知ファイルを保持することを検証します。
テスト用のHKCUアンインストール登録とショートカットはアンインストール時に除去し、検証ログは残します。
保存先テストは実exeを`.local/package-path-test-*`に配置し、AppData・環境変数・作業フォルダも
隔離して新旧配置、初回起動、installer、上書き、書込失敗、メタデータのバージョン不一致を検証します。
配布済みstagingで検証する場合は`-BinaryDirectory "dist/windows/BMZ Player"`を指定します。
macOSはアドホック署名・未公証の実配布物をダウンロードして、初回起動とSparkle更新後の再起動を確認します。
通常データとは別のテスト用データを使い、通信中断、容量不足、別プロセス、読み取り専用配置も確認します。

macOSでは固定SDKを用意してネイティブブリッジのコンパイルとJSON境界も確認する:

```bash
BMZ_SPARKLE_DIR=/tmp/bmz-sparkle cargo check -p bmz-player
clang -fobjc-arc -fblocks -F/tmp/bmz-sparkle -framework AppKit -framework Sparkle \
  -Wl,-rpath,/tmp/bmz-sparkle scripts/test-sparkle-bridge.m -o /tmp/bmz-test-sparkle-bridge
/tmp/bmz-test-sparkle-bridge
BMZ_SPARKLE_DIR=/tmp/bmz-sparkle DYLD_FRAMEWORK_PATH=/tmp/bmz-sparkle cargo run -p bmz-player \
  --example sparkle_winit_handoff
```

後者は実際のwinit `EventLoop`とnative bridgeを同時に初期化し、Sparkleへの引き継ぎ待ちに
user eventが届いても処理できること、継続handlerが一度だけ実行されることを確認します。
リリース前の実機確認では、修正を含む更新元テストビルドから、より新しい更新先テストビルドへ
更新し、入力中の再起動、設定・スコア・profile保存先の継承、キャンセルとエラー経路も確認します。

公開時は秘密鍵のバイト長を仮定せず、Sparkleで生成したアーカイブ署名を
`verify-sparkle-signature.mjs`で埋込み公開鍵に照合します。32バイトseed形式と旧形式は
Sparkleの署名ツールが読み込みます。
