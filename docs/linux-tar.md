# Linux tar.gz配布

Linux x86_64向けに、GitHub Releasesで実行用アーカイブと対応ソースのアーカイブを配布します。
この文書では、実行方法・更新・ビルドと検証・ライセンス表記と対応ソースを扱います。
入力・音声の依存関係、権限、診断、元に戻す手順は[Linux遅延検証](linux-latency.md)を参照してください。

## 概要

- ビルドと全ELFの基準はAlmaLinux 8.10（glibc 2.28）、対象は汎用x86_64です。同一tarballをAlmaLinux 8.10とUbuntu 22.04のコンテナで検証します。個々のビルドの合否はActionsログと検証サマリーで確認してください。Flatpak版も引き続き利用できます。
- 一般の利用者に必要なのは実行用アーカイブだけです。ソースのアーカイブは再ビルド用です。
- ビルドでは`pulseaudio,pipewire,linux-evdev`を有効にします。
- バージョンを固定したPipeWire 1.4.9のクライアント、native-protocol / client-node / adapter / metadata / rtモジュール、SPAのsupport / audioconvertプラグイン、専用のクライアント設定を同梱します。
- 音声サーバー、サービス、PAM、udevのポリシーは同梱しません。
- 音声のAutoはPulseAudio、次にALSAを優先します。PipeWireとevdevは明示的に選んだ場合だけ使います。

ランチャーは、呼び出し元がPipeWire / SPA / 設定の検索パスを設定していない場合だけ、パッケージ内のパスを設定します。
quantumは強制しません。
ランチャーは呼び出し元の値を記録し、BMZはxdg-open・ブラウザ・ファイルマネージャーを起動するときにその値へ戻します（元の値がなければパッケージ内のパスを外します）。
これにより、外部のプログラムが同梱のPipeWireモジュールをホストのクライアントライブラリへ読み込むことはありません。

## 実行

`bmz-player-v<version>-linux-x64.tar.gz`を展開し、中の`./bmz-player`ランチャーを実行します。
`bin/bmz-player`を直接実行せず、ランチャーを使ってください。
展開先は読み取り専用でも構いません。`bin`、`lib`、`resources`の各ディレクトリは同じ場所に置いたままにします。
Flatpakのインストール、rootでのインストール、システムのFFmpegは不要です。

実行ファイルと共有ライブラリは、相対パスのELF RUNPATHを使います。
ランチャーは、動画出力のエンコーダーやデスクトップのブラウザなどの外部プログラムへ、パッケージ全体の`LD_LIBRARY_PATH`を渡しません。

ホスト側には次のものが必要です。

- x86_64のglibc実行環境
- デスクトップセッション（X11またはWayland）
- 動作するVulkanドライバー（`--renderer gl`を指定する場合はOpenGL）
- ALSA、またはPipeWire-PulseなどのPulseAudio互換サーバー経由の音声デバイス

GPUドライバーとそのloader / ICD、ディスプレイサーバー、音声サーバー、デバイスの権限はホスト側で用意します。
最小構成のUbuntu 22.04では、次のコマンドで連携用のパッケージをインストールできます。

```sh
sudo apt-get install libvulkan1 libgl1 libegl1 libx11-6 libxcursor1 libxi6 \
  libxrandr2 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libwayland-cursor0 libwayland-egl1 \
  libasound2 libasound2-plugins libpulse0 libfontconfig1 libudev1 ca-certificates
```

GPUドライバー（Mesa Vulkanドライバーや、ディストリビューションのNVIDIAドライバーなど）は別途インストールし、デスクトップのサウンドサーバーを設定してください。
ほかに、機能によって次のものが必要です。

- OSの認証情報ストア：セッションのD-BusとSecret Service
- URLを開く操作：デスクトップの`xdg-open`
- 動画出力：必要なエンコーダーを含む外部のFFmpeg実行ファイル（同梱のFFmpegはデコード専用です）

既定の書き込み先は次のとおりです。

| 内容 | 場所 |
| --- | --- |
| 設定、ライブラリDB、プロファイル、スコア、リプレイ、追加スキン | `${XDG_DATA_HOME:-$HOME/.local/share}/bmz-player` |
| キャッシュ | `${XDG_CACHE_HOME:-$HOME/.cache}/bmz-player` |
| ログ | `${XDG_STATE_HOME:-$HOME/.local/state}/bmz-player/logs` |

空でない`BMZ_RESOURCE_DIR`、`BMZ_DATA_DIR`、`BMZ_CACHE_DIR`、`BMZ_LOGS_DIR`は、これらの既定値と次のポータブル配置より優先します。
`BMZ_DATA_DIR`を明示した場合、個別に指定しない限り、キャッシュとログはアプリの既定どおり`BMZ_DATA_DIR/cache`と`BMZ_DATA_DIR/logs`になります。
アプリと同じく、空のBMZ変数は未設定として扱います。
ランチャーは呼び出し元の作業ディレクトリを変えないため、相対パスの引数や相対パスのBMZ変数も同じ意味のまま使えます。
中断したアプリ内更新を復旧した場合も、同じパスの作業ディレクトリで起動します（なくなっていればパッケージのディレクトリ）。
呼び出し元の`data/`ディレクトリは、パッケージの既定値より優先されません。
XDG変数には絶対パスを指定してください。
実際の保存先は、BMZ メニューの「一般 → 保存先」で確認・コピーでき、各フォルダを開けます。

### ポータブル配置

展開先の`./bmz-player`ランチャーの隣に`data`ディレクトリを作ると、ランチャーはXDGの代わりにその`data`を`BMZ_DATA_DIR`にします。
キャッシュとログは、個別に指定しない限り`data/cache`と`data/logs`になります。
展開先ごとにデータを分けたい場合や、ホームディレクトリの外へデータを置きたい場合に使います。

- 既定ではポータブル配置になりません。`data`がなければ、これまでどおりXDGの保存先を使います。
- 展開先は書き込みできる場所に置いてください。`data`がシンボリックリンクでも、そのリンク先を使います。
- 呼び出し元の作業ディレクトリにある`data`は使いません。判定するのはランチャーの隣だけです。

#### 保存済みの絶対パス

設定とライブラリDBは、曲フォルダなどを絶対パスで記録します。
HTTPやIPFSで取得した譜面の保存先（`data/songs/http`など）も、曲フォルダとして絶対パスで自動登録されます。
`data`を別の絶対パスへ移したりコピーしたりしても、これらのパスは自動では書き換わらず、古い場所を参照し続けます。
Windowsの旧AppDataからの自動移行（[配布パッケージ](packaging.md)）と違い、Linux tar.gzでは利用者が[`data rebase-paths`](#保存済みのパスを付け替える)を実行したときだけ書き換えます。

- ポータブル配置では、`data`の絶対パスを変えずに使ってください。更新の手順は[次の節](#更新とflatpakからの移行)のとおりです。
- 展開先ごと別の場所へ移した場合は、`data rebase-paths`で元の`data`の下を指すパスを付け替えます。
  BMZ メニューの「ライブラリ」で古いパスの曲フォルダを外し、新しい場所を登録し直して再スキャンしても構いません。
- XDGの保存先からポータブル配置へ切り替えるときは、BMZを終了してから既存のデータディレクトリの中身を`data`へコピーします。データは自動では移しません。
  コピーした設定は、XDG側の`songs/http`などの古いパスを参照したままなので、`data rebase-paths ~/.local/share/bmz-player`で付け替えてください。
- `data`を相対パスのシンボリックリンクにした場合、展開先を移したり別名にしたりするとリンクが切れることがあります。絶対パスのリンクを使ってください。

#### 保存済みのパスを付け替える

```sh
./bmz-player data rebase-paths FROM [TO] [--dry-run|--apply]
```

設定とDBに記録された絶対パスのうち、`FROM`の下を指すものを`TO`の下へ付け替えます（`crates/bmz-player/src/data_cmd.rs`、`paths/rebase.rs`）。
`TO`を省くと、今の保存先（ポータブル配置なら新しい展開先の`data`）です。`FROM`はもう存在しなくても構いません。相対パスは作業ディレクトリを基準にします。
`FROM`・`TO`でリンクの直後に`..`を指定すると、リンク先の親を使います。`TO`が`/`の場合、`FROM`自体を指す設定にも`/`を保存します。

- 既定（`--dry-run`）は、ファイルごとの件数と最初の5件の付け替え（元 → 先）を表示するだけで書き換えません。付け替え先が無い場合は`(not found)`と表示するので、`FROM`・`TO`の指定違いに気づけます。
  確認時は元のDBの横に`-wal`や`-shm`を作りません。WALに変更が残っている場合は、DBとWALを一時フォルダへコピーして読み取ります。この場合はDBとWALの合計サイズ分の空き容量が必要です。
- `--apply`で書き換えます。書き換えるファイルは、先に保存先の`backups/rebase-paths-YYYYMMDD-HHMMSS/`へ保存します（DBは`VACUUM INTO`で、WALの内容も含めて保存）。
  書き換えを始める前にバックアップ先を表示します。途中で失敗すると、完了したファイル、失敗したファイル、未処理のファイルを表示します。失敗したファイルにも変更が残っている場合があります。
  元に戻すには、BMZを終了し、対象ファイルと対象DBに付随する`-wal`・`-shm`ファイルを別の場所へ退避してください。表示されたバックアップの中身をすべて、フォルダ構成を保ったまま保存先にコピーします。
- 対象は、保存先の`config.toml`（曲フォルダ、スクリーンショット・取得した譜面の保存先、統合時に優先するフォルダ）、`library.db`（曲フォルダ、譜面ファイル、譜面フォルダ、書庫の記録）、各プロファイルの`profile.toml`（システムサウンド、ライバル、スキンと外部アクセスの許可）と`collection.db`（お気に入りの場所の手がかり）です。Windowsの旧AppData移行と同じ範囲です。
- `library.db`に保存された部分スキャンの対象と正規化済みのパスも付け替えます。設定にない曲フォルダを部分スキャンした場合も、移動後の譜面を読み込めます。
- `TO`が今の保存先なら、スキンは`data:`からの相対で記録します。それ以外は絶対パスのまま付け替えます。
- 付け替え先が曲フォルダの一覧やDBの一意な列に既にある場合、その値は元のまま残し、件数を表示します。スキン履歴や外部アクセス許可のキーが重複する場合も、元の設定と付け替え先の設定を両方残します。
- `TO`が`FROM`の中にある場合（`/old` → `/old/data`）、`TO`の下のパスは付け替え済みとして扱い、二重に付け替えません。
- 同じ保存先を使うBMZ（ウィンドウ、Viewer、動画出力、ほかのコマンド）が動いている間は、`.bmz-data-migration.lock`の排他ロックが取れないため、何もせずに終了します。
- `data`自体にリンクを使うと、リンク先を基準にロック、バックアップ、パスの付け替えを行います。その下の`profiles`、各プロファイルのフォルダ、書き換えるファイル、バックアップ先の`backups`がリンクの場合は書き換えを中止します。設定は同じフォルダに新しく作成した一時ファイルで置き換えます。
- 書き換えるDBやその付随ファイル（`-wal`・`-shm`・`-journal`）がハードリンクで別の場所と共有されている場合、`--apply`はバックアップや書き換えを始める前に中止します。複製元と複製先のBMZを終了し、独立したコピーを用意してからやり直してください。
- 自動では実行しません。起動時に保存先が移ったかを判定する処理もありません。

## 更新とFlatpakからの移行

### アプリ内の更新

Releaseの実行用アーカイブを、書き込める場所へ展開して使っている場合は、Windows portableと同じくアプリ内で更新できます。
選曲画面で更新が見つかったら「アップデート」でダウンロード・検証し、「更新して再起動」で適用します。
BMZは一度閉じ、更新用のプログラム（`bin/bmz-updater`）がファイルを置き換えてから、新しい版を起動します。置き換えの間は、進み具合（BMZの終了待ち、確認、置き換え、新しい版の確認、後片付け、起動）を別のウィンドウに表示します。このウィンドウは、起動し直したBMZのウィンドウが開くと閉じます（[適用中の表示](auto-update.md#適用中の表示-1)）。

- 展開したディレクトリの配布ファイル（ランチャー、`bin`、`lib`、`resources`の同梱ファイル、`build-manifest.json`など）を新しい版に置き換えます。
- 展開先のパスは変わりません。ポータブル配置の`data`、XDGや`BMZ_*`の保存先、利用者が追加したスキンやファイルはそのまま残るため、保存済みの絶対パスも使い続けられます。
- 同梱ファイルを編集していた場合、配布時の内容から変わっていたファイルだけを`updater/job-*/backup`に残します。必要な変更は新しい版へ移し直してください。
- 同じ展開先から別のBMZ（Viewerや動画出力を含む）を起動している場合は、それらの終了を最大60秒待ちます。終了しなければ更新せずに元の版を起動し、その旨を表示します。
- 置き換えに失敗した場合は元の版に戻して起動し、更新できなかった理由（英語）を表示します。
- 置き換えの途中でPCが停止した場合なども、次にランチャーから起動したときに、途中までの更新を元に戻すか完了させてから起動します。`bin/bmz-player`を直接起動した場合も、起動前に同じ処理を行います。
- 展開先の`updater`には、更新用のプログラムのコピーや復旧に必要なファイルがあります。後片付けはBMZに任せてください。BMZの終了後も、更新中や`updater/active.json`が残っている間は`updater`を削除しないでください。
- 更新が中断したら、展開先のランチャー（`./bmz-player`）から起動して[復旧](auto-update.md#中断復旧-1)を行います。復旧に失敗した場合も`updater`はそのまま残してください。復旧後に`updater/job-*/backup`が残っている場合は、中身を確認し、必要なファイルを別の場所に保存してから不要なバックアップを削除してください。

次の場合はアプリ内で更新できないため、更新ダイアログとBMZ メニューの「一般 → 保存先」は[手動の手順](#手動で更新する)を案内します。

- 展開先が読み取り専用、またはroot所有の`/opt`などで書き込み権限がない
- 対応ソースから、更新用の公開鍵を指定せずに再ビルドした（[ローカルでのパッケージ作成](#ローカルでのパッケージ作成)）
- 更新用のプログラムを同梱していない古い版（v0.5.5以前）

次の場合は、ダウンロード後の準備で中止して理由（英語）を表示します。展開先は変更しないので、「リリースページを開く」から手動で更新してください。

- `bin`・`lib`・`resources`などをシンボリックリンクに置き換えた
- 展開先に追加したファイルやディレクトリが、新しい版の配布ファイルと同じ名前になる
- 空き容量が足りない
- 新しい版が、より新しい更新の手順を必要とする

動作と検証の詳細は[自動更新](auto-update.md#linux-targz)を参照してください。

### 手動で更新する

BMZを終了し、新しい実行用アーカイブを新しいディレクトリへ展開して、その直下の`./bmz-player`を起動します。
既定の利用者データはパッケージの外にあるため、そのまま引き継がれます。
ポータブル配置では、`data`の絶対パスを変えないように、展開先のディレクトリ名を固定して更新します。
たとえば`~/bmz-player`に展開して使っている場合は、次の順に行います。

1. BMZを終了し、`~/bmz-player`を`~/bmz-player.old`のように別名にします。
2. 新しい実行用アーカイブを展開し、できたディレクトリを`~/bmz-player`という名前にします。
3. `~/bmz-player.old/data`を`~/bmz-player/data`へ移し、`~/bmz-player/bmz-player`を起動します。
4. 問題がなければ`~/bmz-player.old`を削除します。

別の場所や名前で展開した新しいディレクトリへ`data`を移した場合は、BMZを終了してから、新しいディレクトリで`./bmz-player data rebase-paths 元のdataのパス --apply`を実行して、[保存済みのパスを付け替え](#保存済みのパスを付け替える)ます。
アプリ内で更新できない配置では、更新が見つかった場合に、更新ダイアログとBMZ メニューの「一般 → 保存先」へ配置に合わせたこの手順を表示します。
`BMZ_*`を明示している場合は、新しい版でも同じ絶対パスを指定してください。相対パスで指定していると、起動したディレクトリによって別の保存先になります。
`BMZ_DATA_DIR=./custom-data`のように、展開先の中を保存先にしている場合は、ポータブル配置と同じく展開先の名前と場所を固定し、保存先のディレクトリを新しい展開先の同じ位置へ移します。
ただし、`BMZ_DATA_DIR=.`（展開先そのもの）や`BMZ_DATA_DIR=./resources`のように、保存先が展開先や`bin`・`lib`・`resources`などの配布ファイルと重なる場合は、ディレクトリごと移さないでください。
新しい版のファイルを古いファイルで置き換えたり、両方が混ざったりします。
BMZを終了してユーザーデータをバックアップし、展開先を別名にしてから新しい展開先を元と同じ名前・場所に置き、`config.toml`・`library.db`・`profiles`・`skins`・`songs`などのユーザーデータだけを同じ位置へ移します。配布ファイルは移しません。
このような保存先は避け、展開先の外か展開先の`data`を使ってください。
BMZ メニューの「一般 → 保存先」と更新ダイアログは、保存先が展開先の中にあるときはその実際のパスを示して、重なりの有無に合わせた手順を案内します。
古い展開先は、中にユーザーデータ、取得した譜面、追加したファイルが残っていないことを確認してから削除してください。
追加スキンは利用者データのディレクトリに置きます。

### Flatpak版の更新と移行

Flatpak版の更新にBMZのupdaterは使いません。
GitHub Releasesの`.flatpak`は`flatpak build-bundle`に`--runtime-repo`だけを付けて作っており、BMZ本体の更新元（`--repo-url`）を含みません。Flathubはruntimeの取得元で、BMZの更新元ではありません。
そのため、Releaseの`.flatpak`から入れた場合は、新しい`.flatpak`をダウンロードし、前と同じインストール先（`--user`か`--system`）で入れ直します。

```sh
flatpak install --user --reinstall ./bmz-player-v<version>-linux-x64.flatpak
```

`flatpak update`やソフトウェアセンターで更新できるのは、更新を配信しているremoteから入れた場合だけです。
Flatpak版は`~/.var/app/net.hyrorre.BMZPlayer/`以下のsandbox用パスを使います。
そのため、配布形式を切り替えてもプロファイルやスコアは自動では移行されません。
移行する場合は、両方のバージョンを終了してそれぞれのデータをバックアップし、既存のファイルを確認してから、Flatpak版のデータディレクトリの中身をtar.gz版のデータディレクトリへコピーしてください。
ホスト側の譜面のパスやアクセス権限は、Flatpak環境と異なる場合があります。
コピーした設定とライブラリDBの絶対パスは`~/.var/app/net.hyrorre.BMZPlayer/`以下を指したままです。HTTPやIPFSで取得した譜面の保存先などは、tar.gz版で`./bmz-player data rebase-paths ~/.var/app/net.hyrorre.BMZPlayer/data/bmz-player`を実行して付け替えるか、曲フォルダを登録し直して再スキャンしてください。Flatpak版のデータディレクトリは、通常この`data/bmz-player`です。

## 完全に削除する

削除する前に、残したいスコアや設定をバックアップしてください。BMZ IRに送ったスコアは、ローカルのデータを消しても残ります。
削除するのはBMZ専用と確認できるディレクトリだけにします。外部の曲フォルダ、他のアプリと共有しているディレクトリ、中身を確認していないファイルは削除しないでください。

- tar.gz版：BMZを終了し、展開したディレクトリを削除します。ポータブル配置のデータはその中の`data`にあります。
  既定のXDGの保存先を使っていた場合は、`${XDG_DATA_HOME:-$HOME/.local/share}/bmz-player`、`${XDG_CACHE_HOME:-$HOME/.cache}/bmz-player`、`${XDG_STATE_HOME:-$HOME/.local/state}/bmz-player`も削除します。いずれもBMZ専用のディレクトリです。
- `BMZ_DATA_DIR`・`BMZ_CACHE_DIR`・`BMZ_LOGS_DIR`・`BMZ_RESOURCE_DIR`で指定した場所は、指定先を丸ごと削除しないでください。
  共有のディレクトリや別のBMZの保存先を指定している場合があります。中身を確認し、BMZだけが使っているディレクトリと確認できた場合だけ削除します。
- Flatpak版：`flatpak uninstall --delete-data net.hyrorre.BMZPlayer`で、アプリと`~/.var/app/net.hyrorre.BMZPlayer/`のデータをまとめて削除します。
  `--delete-data`を付けずにアンインストールした場合、データは残ります。

## ビルドと検証

### ローカルでのパッケージ作成

DockerとGitがあり、同梱スキンのsubmoduleを初期化済みのLinux x86_64ホストで実行します。

```sh
git submodule update --init --recursive
scripts/package-linux-tar.sh
# rootless Podmanを使う場合:
CONTAINER_ENGINE=podman scripts/package-linux-tar.sh
```

先に、追跡しているファイルの変更をコミットしてください。
スクリプトはコミット済みのソースと、記録されたスキンsubmoduleのコミットだけをビルドします。
追跡していないファイル、ローカルでのスキン編集、認証情報、設定、DB、外部スキン、追加曲は含めません。
ホストの実行時データはコピーしません。
Gitで管理しているフォント・スキン・サンプル曲は、すべてそのまま含めます。
Docker / Podmanはビルド用イメージをキャッシュします。数GBのディスク容量、依存関係の取得に使うネットワーク、Rustのコンパイル時間が必要です。

環境変数`BMZ_UPDATE_PUBLIC_KEY`に更新用の公開鍵を指定すると、ビルド用コンテナへ渡して本体に埋め込み、`build-manifest.json`の`update_public_key`にも記録します。
指定しない場合はアプリ内の更新を行わず、[手動の手順](#手動で更新する)を案内するパッケージになります（[自動更新](auto-update.md#linux-targz-1)）。

`dist/linux-tar/`には次のファイルを出力します。

- `bmz-player-v<version>-linux-x64.tar.gz`：実行ファイル、ライブラリ、リソース、ライセンス表記
- `bmz-player-v<version>-linux-x64-sources.tar.gz`：対応するソースのworkspace、Cargoのvendor、FFmpegのアーカイブ、対応するRPMのSRPM
- `SHA256SUMS.txt`：2つの圧縮ファイルのSHA256

すべての確認が成功すると、実行用アーカイブの隣に`validation.md`を書き出します。
ビルドしたコミット、サイズ、チェックサム、検証結果の要約を記録したローカル用のレポートで、配布する3つのファイルには含めません。

各アーカイブは、[GitHub Releasesのファイルごとの上限](https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases)である2,147,483,648 bytes未満にする必要があります。
ビルドはgzipのレベル9で圧縮し、どちらかのファイルが上限に達した場合は失敗します。
上限に収めるために、必要なソースやライセンス表記を削ることはありません。
確認に失敗した場合も、調査用にアーカイブを残します。コマンドが成功した場合だけ、検証済みとして扱ってください。
2つのアーカイブを再検証するには、実行用アーカイブの隣に`SHA256SUMS.txt`を置いて次を実行します。

```sh
scripts/package-linux-tar.sh --verify \
  dist/linux-tar/bmz-player-v<version>-linux-x64.tar.gz \
  dist/linux-tar/bmz-player-v<version>-linux-x64-sources.tar.gz
```

### 手動のworkflow

**Optional Linux tar.gz** workflowを手動で実行すると、検証済みの2つのアーカイブとチェックサムを1つのActions artifactとして取得できます。
すべての確認が成功した後、その実行で明示した出力パスだけをアップロードします。
job summaryには、サイズ、SHA256、完全なコミットID、検証結果を記録します。
GitHubでは、手動実行の前にworkflowがリポジトリの既定ブランチに存在する必要があります。
その後は、実行ダイアログで別のブランチを選べます。
詳しくは[GitHubの説明](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow)を参照してください。
この手動のworkflowはReleaseを公開しません。
検証後、パッケージ作成スクリプトはRelease連携用に`*-linux-x64-tar-client-manifest.json`も書き出しますが、手動実行のartifactに含めるのは2つのアーカイブとチェックサムだけです。

### 正式リリースのworkflow

`release-apps.yml`は、解決したリリースタグのコミットから同じ2つのアーカイブをビルドします。
アーカイブのバージョンとコミットをリリースメタデータと照合し、Linux tar.gz版のクライアントハッシュをWindows・macOS・Flatpak版のビルドとまとめます。
このハッシュは、`patchelf`を適用した後の検証済み実行ファイルから求めます。ランチャーやtarballのハッシュではありません。
両方のアーカイブと、署名付きの統合`release.json`を最終的な`SHA256SUMS.txt`へ含めます。
リリースには個別のclient manifestを添付しません。rianIRは`release.json`のトップレベルの`builds`を読みます。
詳しくは[Releaseメタデータ](release-metadata.md)を参照してください。
対応ソースは、実行用アーカイブと同じReleaseから取得してください。
GitHubが自動で作るソースのスナップショットには、vendorした依存関係やSRPM / FFmpeg / PipeWireのソースが含まれません。

`upload_to_release=false`を指定すると、workflowは検証した後、まとめたファイルを`verified-release-files`としてActionsへアップロードします。
この場合、Releaseのassetや更新用のfeedは公開しません。
一般へ配布する前に、実機でのGPU・音声・入力の動作を確認し、`docs/rian-ir.md`のとおりにrianIRのallowlistへの登録を依頼してください。

### ビルド段階

ビルドと対応ソースの再ビルドは公式`almalinux:8.10`を使います。
GCC Toolset 14、Python 3.12、Meson 1.7.2、Ninja 1.11.1.4、NASM 2.16.03を両方に用意し、実際のツール・RPMのバージョンを記録します。
NASMはSHA-256を固定した公式リリースのソースを取得し、同梱の`configure`でビルドします。既存のRPMはDNFで更新します。
手動と正式リリースのLinux tarジョブはUbuntu 26.04 runnerから同じスクリプトを実行し、ホストUbuntuのライブラリはコピーしません。
バージョンを固定したFFmpegのソースを、GPL / nonfreeのコーデックや自動検出した外部コーデックを含めずにビルドします。
その後、release buildの前に`cargo fmt --check`、`cargo check`、`cargo clippy`、`cargo test`を実行します。
テストは、既存のUI文字列とファイル権限のテストに合わせて、日本語ロケールを既定とし、権限のないユーザーで実行します。
ビルドイメージには`dbus`を追加し、アイドル抑止テストが専用のD-Busを起動できるようにします。
一時的なディスクとメモリの使用量を抑えるため、テストのデバッグシンボルは省きます。
releaseでは`pulseaudio,pipewire,linux-evdev`を有効にします。C/C++とRustのCPU基準は`x86-64`で、runner固有の最適化は有効にしません。

### 実行用アーカイブの検証

通常ビルドと`--verify`は同じ経路で、同一SHA256の実行用tar.gzを展開し、読み取り専用で独立したAlmaLinux 8.10とUbuntu 22.04コンテナへマウントします。
両方でネットワークなし・一般ユーザーで同じ検査を実行します。どちらにもビルド段階のファイルシステム、コンパイラ、FFmpegはありません。
AlmaLinux 8.10の検証用コンテナでは、MesaのソフトウェアVulkanを有効にするために`RH_SW_VULKAN=1`を設定します。
全ELF（BMZ、共有ライブラリ、PipeWire/SPAモジュール）の要求シンボルを調べ、`GLIBC_2.28`を超える要求を拒否します。
`GLIBCXX_*`、`CXXABI_*`を含む要求を、`ldd -r`が実際に解決したライブラリの提供バージョンと照合します。
PipeWireサーバー不在時の初期化エラーをライブラリのロード失敗と区別し、PulseAudioのnull sinkで実際のフレーム出力を確認します。
Xvfbは両OSで直接起動し、lavapipeでVulkanの描画を確認します。

- 同梱したすべてのELFの依存関係が解決できることを確認します。glibc以外の依存関係は、ホストの連携用パッケージが同じものを提供していても、アーカイブ内で解決される必要があります。
- 更新用のプログラム（`bin/bmz-updater`）が、glibcと`libgcc_s.so.1`以外を必要としないことを確認します。アプリ内の更新と同じく`updater/`へコピーし、隣の`lib/`の`libgcc_s.so.1`で起動できることも確認します。
- 対照として、ライブラリのディレクトリを除いた実行ファイルのコピーでは、FFmpegを解決できないことを確認します。
- help、相対パスでの曲スキャン、SQLiteへの書き込み、既定と上書きしたdata / cache / log / resourceのパス、シンボリックリンク経由のランチャー、Xvfb・ソフトウェアVulkan・null PulseAudio sinkでのサンプル曲のプレイを確認します。
- ファイルを開けたことで、同梱のスキン、CJKフォント、譜面、音声サンプルにアクセスできることを確認します。

この実行用コンテナからは、ソースのアーカイブや元のビルドツリーにアクセスできません。

### ビルド情報とソースの検証

両方のアーカイブには、同じ`build-manifest.json`（schema 2）が入っています。
次の内容を記録します。

- バージョン、コミット、submoduleのコミット
- target / features / コマンド、lockfileのハッシュ
- コンパイラとPython/Meson/Ninja/NASMのバージョン、AlmaLinuxのリリース、ビルド用イメージのID
- FFmpegのURL / ハッシュ / configure設定
- 実ファイルを所有するバイナリRPMのname / epoch / version / release / archと正確なSOURCERPM、SRPMの取得URL・SHA256・ヘッダー

ファイルの一覧には、ハッシュ、サイズ、実行権限、シンボリックリンクの参照先を記録します。
コミット済みのスナップショットはビルド前に一覧を作り、配置後と展開後にソースとスキンのファイルをその一覧と比較します。
manifest自身は一覧から除きます。圧縮ファイルのハッシュは、外部のチェックサムファイルだけに記録します。

ソースのアーカイブは別のパスへ展開します。
その一覧と識別情報は、実行用アーカイブ、Cargo workspaceのバージョンとlockfile、FFmpeg・PipeWireのソースと設定、RPMの対応関係と一致する必要があります。
すべてのSRPMのSHA256、RPMヘッダーとペイロードのダイジェスト、ファイルごとのサイズ・ハッシュを確認し、spec・パッチ・上流ソースを展開します。
ビルド済みFFmpeg・PipeWireや元checkoutを含まないAlmaLinux 8.10ツール専用コンテナへ、展開したソースだけを読み取り専用でマウントします。
空のCargoキャッシュでvendorをオフライン解決し、`--network=none`でFFmpeg・PipeWireクライアント・BMZのreleaseビルドを最後まで実行します。
両OSの実行検証と再ビルドの結果が揃うまでアップロード先を出力しません。
検証サマリーにはOS別の結果、ELF数、要求された最大GLIBCと同一tarballのSHA256を記録します。
全RPMライブラリの再ビルドと、バイト単位の同一バイナリ再現は確認しません。

### 検証できない項目

コンテナはホストのカーネルを共有し、両OSのユーザー空間の互換性を検証します。このsmoke checkでは、実機のカーネル、GPUとの互換性、Waylandでの動作、音が実際に鳴るか、タイミング・遅延、物理コントローラーへのアクセスは確認できません。
一般向けのバイナリリリースを提案する前に、両OSの実機デスクトップで確認してください。

## ライセンス表記と対応ソース

`resources/licenses/`には、次のものが入っています。

- 既存のBMZと第三者のライセンス表記
- 必須のcargo-aboutのレポート
- Rustの実行時ライブラリのライセンス表記
- NotoのOFL
- FFmpegのライセンスとconfigure設定
- ビルドの出所情報

スキン固有のライセンス表記は、変更していない素材の隣に置きます。
非営利・改変禁止などの既存のスキンの制限は、引き続き適用されます。
詳しくはアーカイブ内の`resources/licenses/license-notes.md`（ソースツリーでは`docs/licenses.md`）を参照してください。

FFmpeg 9.1は動的リンクし、ライブラリ名を変えずに同梱します。
検証済みの上流アーカイブそのものを、対応するソースのアーカイブの`ffmpeg/`に入れています。
記録したconfigureコマンドと`installer/linux-tar/build-ffmpeg.sh`に、再ビルドの方法が書かれています。
これは[FFmpegの配布チェックリスト](https://ffmpeg.org/legal.html)に従ったものです。

ほかの同梱ELFライブラリは、AlmaLinuxのビルドコンテナにインストールされたRPMから取り出します。
それぞれについて、次のものを用意します。

- `resources/licenses/rpm/packages.{json,txt}`に記録した所有RPMとSOURCERPM
- 元のRPMの`%license`本文と`%doc`の通知。`lz4-libs`のように`%doc`に収録されるライセンス本文も含みます。
- ソースのアーカイブの`srpms/`に重複なく収録した正確なSRPMと、`srpms.json`の取得URL・SHA256

ソースやライセンス表記が欠けている場合は、パッケージ作成が失敗します。
同梱ライブラリごとのバイナリと対応ソースをログに出し、ソースが取得できない場合も
別のバージョンに置き換えず失敗します。所有元不明・版違い・破損も拒否します。
SRPMは新しいディレクトリで`rpm2cpio <file>.src.rpm | cpio -id`を実行して展開できます。
specのビルド手順とパッチを保持しており、適用・再ビルドにはRPMの開発ツールと個別の依存関係が必要です。
ELF RUNPATHは同梱のパッケージ作成スクリプトで調整しますが、ライブラリのコードには変更を加えません。
これらのファイルは、将来のソース提供の申し出に頼らず、バイナリと一緒に配布します。
ホストのglibc / loaderとGPUドライバーは同梱しません。

ソースのアーカイブには、アプリのworkspaceがそのまま入っています。
実際に同梱したsubmoduleのファイル、スクリプト、lockfile、Cargoのvendorも含みます。
`.cargo/config.toml`は相対パスの`vendor`を使い、既存の設定はそのまま残します。
開発用パッケージ、オフラインでの再ビルドのコマンド、SRPMの展開方法は、アーカイブ内の`BUILDING.md`（リポジトリでは[`installer/linux-tar/SOURCE-README.md`](../installer/linux-tar/SOURCE-README.md)）を参照してください。
再配布するときは、対応する2つのアーカイブとすべてのライセンス表記をそのまま保ってください。
同梱した依存関係のセキュリティ更新には、アーカイブの再ビルドと再検証が必要です。
キャッシュしたイメージのレイヤーを再利用せず、RPMと安定版Rust toolchainを更新するには、先に次を実行します。

```sh
docker build --pull --no-cache --target build -t bmz-linux-tar-build installer/linux-tar
```

Podmanでビルドする場合は、同等のPodmanのコマンドを使ってください。

## 検証記録

分割アーカイブ・単一アーカイブでの過去の検証結果、artifactのハッシュ、workflowの記録は[2026-09-15の作業記録](../notes/2026/2026-09-15-linux-tar-validation.md)にまとめています。
