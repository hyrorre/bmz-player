# 開発環境と動作確認

作業方針・変更範囲に応じた検証・コミット規約は[AGENTS.md](../AGENTS.md)を参照します。
OS別のRust / FFmpeg等の準備は[README](../README.md)を確認してください。
以下のコマンドは、特に記載がなければリポジトリrootで実行します。

過去の調査・実装・計測記録は[作業記録の案内](../notes/README.md)から年別に辿れます。

LinuxのPipeWire/SPA開発依存、任意evdev、共通診断、独立したデータでのA/B検証は
[Linux遅延検証](linux-latency.md)を参照してください。

Linuxのアイドル抑止テストには`dbus-daemon`とUnixソケットを作成できる環境が必要です。
`cargo test -p bmz-player --locked idle_inhibit --lib`はサービス自動起動を無効にした
専用のsession busでPortal / ScreenSaverの模擬サービスを動かし、実際のデスクトップには接続しません。

Windowsリリースの互換ビルドと通常Rustターゲットとの比較は
[Windows互換ビルドの検証](windows-compat.md)を参照してください。
Windows 8.1の正式サポートはVM・実機での確認後に判断します。

## WindowsのASIO SDK

Windowsの既定ビルドはASIOを有効にします。MSVC、LLVM、FFmpegを[README](../README.md#how-to-build)に沿って準備し、
Cargoを使うPowerShell 7のセッションごとにリポジトリ直下で次を実行します。

```powershell
.\scripts\prepare-asio-sdk.ps1
cargo build --locked
```

[準備スクリプト](../scripts/prepare-asio-sdk.ps1)は配布CIと共通です。初回にSteinbergの
ASIO SDK 2.3.4（2025-10-15）を取得し、SHA-256を照合してから`.local`以下へ展開します。
次回は取得済みの版と必須ヘッダーを確認して再利用します。`CPAL_ASIO_DIR`は
展開先の`ASIOSDK`を指し、現在のプロセスと子プロセスにだけ反映されます。
CIでは`-CacheDirectory`に`RUNNER_TEMP`を指定します。展開が中断した場合も
`-CacheDirectory`で別の保存先を指定できます。既存の配置は上書きしません。

`asio-sys`の自動取得では、SDKの構成によって`asiodrivers.h`や`host/pc/asiolist.h`が
見つからず、MSVCがC1083を返すことがあります。設定後も以前の成果物が使われる場合は
`cargo clean -p asio-sys`でこのcrateの成果物を削除し、`cargo build --locked`を再実行してください。
ASIOを省く場合は、SDKの準備を省略してCargoに`--no-default-features`を渡せます。

## ビルド識別情報

`bmz-player`はGitのHEADとコードのdirty状態をビルド時に記録します。
通常checkoutとlinked worktreeのGit管理ファイルは`git rev-parse --git-path`で解決し、
HEAD・参照先branchのref・既存のpacked-refs・参照先branchのreflogを監視します。
packed branchにloose refがない場合も、次のcommitや別worktreeでのref更新で変化する
参照先branchのreflogを使って新しいcommitを検知します。そのため、既存のpacked-refsを
変更しない他のloose branchの作成や削除では再ビルドしません。branchのreflogが無い環境では
既存の親ディレクトリを監視し、次のcommitで作られるloose refを検知します。
indexだけが変わる操作（変更のstageやunstage）ではcommitもdirty状態も変わらないため
再ビルドしません。
ビルド識別情報が監視しdirty判定に含めるのは、`bmz-player`の`Cargo.toml`からpath依存を
辿ったworkspace crateとルートの`Cargo.toml`・`Cargo.lock`です。対象はビルド時に
マニフェストから求めるため、依存を追加・削除しても`build.rs`の一覧を更新する必要はありません。
`bmz-skin-convert`や対戦crateなど依存していないcrateの変更では再ビルドしません。

Gitを含まないソースアーカイブでは、最初のビルド前にrootへ`BUILD-COMMIT`を用意します。
`BMZ_BUILD_COMMIT_OVERRIDE`が指定されていればそれを優先します。
存在しないmetadataを監視対象へ渡さず、変更のないビルドを毎回やり直さないようにします。
Linux上の回帰テストは`python3 scripts/test_build_identity.py`で実行できます。
Git・Python 3.11以降・Rustが必要で、依存を取得済みの環境でoffline Cargoを使います。

## 同梱アセット

Git管理のデフォルトスキン・サンプル曲・フォントは、そのcheckoutのファイルを使います。
同梱スキンsubmoduleが空の場合は次で初期化します。

```bash
git submodule update --init --recursive data/skins/Rmz-skin data/skins/mz-select data/skins/Luxez-Flat
```

ライセンスは[licenses.md](licenses.md)と各submodule内のREADME / licenseを確認します。
Git管理外の第三者製スキンは参照用であり、コミット・再配布の対象にしません。

Luaの資源制限・互換性を変更したときは、固定されたsubmoduleを取得した状態で
`BMZ_REQUIRE_MZ_SELECT=1 cargo test -p bmz-skin --locked`を実行します。
この指定ではmz-selectが無いとテストが失敗します。PowerShellでは先に
`$env:BMZ_REQUIRE_MZ_SELECT = "1"`を設定してください。GitHub Actionsの
`Lua skin compatibility and resource limits`もLinux / Windows / macOSでこの検証を行います。
通常の素材なしテストではmz-selectは早期returnするため、成功件数を互換確認済みとは扱いません。
CSVパターン処理の合成データ回帰テストは、素材の有無にかかわらず実行します。
実データのパターン処理時間は
`cargo test -p bmz-skin --locked benchmark_mz_select_csv -- --ignored --nocapture`で比較できます。

## worktree用のruntime data

動作確認に既存データが必要な場合だけ、元checkoutから作業用snapshotをコピーします。
worktree側のDB / config / profileを独立させ、元checkoutを直接更新しないようにします。
曲root等の設定に含まれる絶対パスはコピーしても変わらないため、scanやファイル操作の対象も確認します。

コピー前の条件:

1. 元と先のcheckoutを確認し、コピー先を作業中worktreeのrootにします。
2. コピー元へ書き込むBMZや関連ツールを正常終了します。DBはWALモードを使うため、
   書き込み中の`.db`単体コピーは使いません。未反映のWALが残る場合や停止できない場合は、
   SQLiteのbackup機能等で整合したsnapshotを別途作成します。
3. コピー先に既存データがある場合は内容を確認し、必要なものを退避します。
   以下の例は衝突時に停止します。既存データの上書きは自動で行いません。

対象は`data/profiles`、`data/config.toml`、`data/library.db`、追加スキン・曲です。
`default` / `Rmz-skin` / `mz-select` / `Luxez-Flat`と`sample-playable`はコピーから除外し、
worktree自身のGit / submodule checkoutを使います。

### macOS / Linux（Bash）

`bmz_source_root`を実際の元checkoutへ置き換えます。DBについて上の条件を満たしてから実行します。

```bash
(
  set -euo pipefail
  bmz_source_root="/path/to/main/bmz-player"
  bmz_source_root="$(cd "$bmz_source_root" && pwd -P)"
  bmz_target_root="$(pwd -P)"
  test "$bmz_source_root" != "$bmz_target_root"
  test "$bmz_target_root" = "$(git rev-parse --show-toplevel)"
  test "$bmz_source_root" = "$(git -C "$bmz_source_root" rev-parse --show-toplevel)"

  bmz_copy_paths=()
  for bmz_path in data/profiles data/config.toml data/library.db; do
    if test -e "$bmz_source_root/$bmz_path"; then
      bmz_copy_paths+=("$bmz_path")
    fi
  done
  for bmz_path in "$bmz_source_root"/data/skins/* "$bmz_source_root"/data/songs/*; do
    test -d "$bmz_path" || continue
    bmz_relative="${bmz_path#"$bmz_source_root"/}"
    case "$bmz_relative" in
      data/skins/default|data/skins/Rmz-skin|data/skins/mz-select|data/skins/Luxez-Flat|data/songs/sample-playable) continue ;;
    esac
    bmz_copy_paths+=("$bmz_relative")
  done
  for bmz_path in "${bmz_copy_paths[@]}"; do
    if test -e "$bmz_path" || test -L "$bmz_path"; then
      echo "Copy stopped: destination exists: $bmz_path" >&2
      exit 1
    fi
  done
  mkdir -p data/skins data/songs
  for bmz_path in "${bmz_copy_paths[@]}"; do
    cp -a "$bmz_source_root/$bmz_path" "$bmz_path"
  done
)
```

### Windows（PowerShell 7）

`$bmzSourceRoot`を実際の元checkoutへ置き換えます。DBについて上の条件を満たしてから実行します。

```powershell
& {
    $ErrorActionPreference = 'Stop'
    $bmzSourceRoot = (Resolve-Path -LiteralPath 'C:\path\to\main\bmz-player').Path
    $bmzTargetRoot = (Get-Location).Path
    $bmzTargetGitRoot = git rev-parse --show-toplevel
    if ($LASTEXITCODE -ne 0) { throw 'Run from the destination worktree.' }
    $bmzSourceGitRoot = git -C $bmzSourceRoot rev-parse --show-toplevel
    if ($LASTEXITCODE -ne 0) { throw 'Source is not a Git checkout.' }
    if ($bmzSourceRoot -eq $bmzTargetRoot -or
        $bmzTargetRoot -ne (Resolve-Path -LiteralPath $bmzTargetGitRoot).Path -or
        $bmzSourceRoot -ne (Resolve-Path -LiteralPath $bmzSourceGitRoot).Path) {
        throw 'Use different source and destination checkout roots.'
    }

    $bmzCopyPaths = @('data/profiles', 'data/config.toml', 'data/library.db') |
        Where-Object { Test-Path -LiteralPath (Join-Path $bmzSourceRoot $_) }
    foreach ($bmzGroup in 'skins', 'songs') {
        $bmzDirectory = Join-Path $bmzSourceRoot "data/$bmzGroup"
        if (-not (Test-Path -LiteralPath $bmzDirectory)) { continue }
        $bmzExcluded = if ($bmzGroup -eq 'skins') {
            @('default', 'Rmz-skin', 'mz-select', 'Luxez-Flat')
        } else { @('sample-playable') }
        foreach ($bmzItem in Get-ChildItem -LiteralPath $bmzDirectory -Directory) {
            if ($bmzItem.Name -notin $bmzExcluded) {
                $bmzCopyPaths = @($bmzCopyPaths) + "data/$bmzGroup/$($bmzItem.Name)"
            }
        }
    }
    foreach ($bmzPath in $bmzCopyPaths) {
        if (Test-Path -LiteralPath (Join-Path $bmzTargetRoot $bmzPath)) {
            throw "Copy stopped: destination exists: $bmzPath"
        }
    }
    New-Item -ItemType Directory -Force data/skins, data/songs | Out-Null
    foreach ($bmzPath in $bmzCopyPaths) {
        Copy-Item -LiteralPath (Join-Path $bmzSourceRoot $bmzPath) `
            -Destination (Join-Path $bmzTargetRoot $bmzPath) -Recurse
    }
}
```

コピー後は`git status --short`を確認します。runtime dataはコミットに含めません。
DB migration / storage / scanの検証でコピー先が更新されても、元へ書き戻しません。

## 起動とsmoke

初回描画までの段階別INFOログと既存集計の読み方は[起動診断](startup-diagnostics.md)を参照してください。

```bash
cargo run -p bmz-player
cargo run -p bmz-player -- --help
cargo run -p bmz-player -- --help-dev
cargo run -p bmz-player -- --boot-play-sample
cargo run -p bmz-player -- --boot-play-sample --smoke-exit-after-frames 3
cargo run -p bmz-player -- --boot-play-sample --autoplay-on-start --smoke-exit-on-result
cargo run -p bmz-player --release -- --boot-play-sample --autoplay-on-start --smoke-exit-after-play-frames 360
```

`--smoke-exit-after-play-frames`はPlay sceneの描画フレームだけを数えます。
`--smoke-exit-after-frames`と`--smoke-exit-after-result-frames`も、対象の描画が成功したときだけ
件数を進めます。Surface復旧待ち・0サイズ・画像取得失敗などのスキップは含めません。
最小化などで描画不能な状態が続くと指定件数に達しないため、無人実行には呼び出し側で
プロセスのタイムアウトを設けてください。`--smoke-exit-on-result`は描画件数によらず
プレイ終了時に終了します。rendererの再作成が上限に達したことによる終了では、
smoke指定時はモーダルダイアログを省略し、ログとエラー終了で失敗を通知します。
再作成の条件と`--simulate-device-loss`による確認は[frame-pacing.md](frame-pacing.md#rendererの再作成)を参照します。
FPS等の比較には同じ譜面・設定・バックエンド・計測条件が必要です。smoke成功だけでは性能を判断しません。
リプレイ確認は、対象profile・譜面に保存済みのslotがある場合に
`--boot-replay 1 --smoke-exit-on-result`を使います。

操作は[controls.md](controls.md)、起動時の一時設定は[cli-overrides.md](cli-overrides.md)、
外部エディタ連携は[viewer.md](viewer.md)、オフライン動画出力は[video-export.md](video-export.md)を参照します。
CLI引数・サブコマンドの一覧は`--help`と[cli.rs](../crates/bmz-player/src/cli.rs)を正とし、ここには重複して列挙しません。
`--help`はプレイヤー向けの起動・Viewer・一時設定・サブコマンドだけを表示します。`--boot-*-sample`、
`--lua-skin-runtime`、`--smoke-*`、`audio-probe`、`--latency-*`等の開発・検証用オプションは`--help-dev`で表示します。

### Windows debug起動のスタック回帰と調査ログ

次のテストは別プロセスでdebug実行ファイルを起動し、LR2 Selectスキンの初回ロードと
3フレーム描画・正常終了を確認します。GPU・音声デバイスとウィンドウ表示が必要なため、
通常のテスト実行ではignoreします。設定・DBは一時ディレクトリに作成します。
合成スキンは常に検証し、WMIXは`data/skins/WMIX_HD`に素材がある場合に検証します。

```powershell
cargo test -p bmz-player --locked --test startup_stack -- --ignored --test-threads=1
```

Selectの初回decodeはworkerで行い、ウィンドウ・GPU初期化と並行させます。
最初の描画前にinstall完了を待ち、画面寸法に依存したLuaの再要求も完了させます。
infoログの`startup select skin ready before first frame`は、その時点で残っていた待機時間です。
constructorの`skins_ms`は要求の投入時間であり、decode全体の所要時間ではありません。
JSON変換やフォント・画像処理の段階まで調べる場合は、PowerShellで次を使います。
`RUST_LOG`は設定ファイルのログレベルより優先されます。

```powershell
New-Item -ItemType Directory -Force .local | Out-Null
$bmzPreviousRustLog = $env:RUST_LOG
try {
    $env:RUST_LOG = 'info,bmz_skin=debug,bmz_player::skin_loader=debug,bmz_player::app::skin_flow_upload=debug'
    cargo run -p bmz-player 2>&1 | Tee-Object .local/startup-console.log
} finally {
    $env:RUST_LOG = $bmzPreviousRustLog
}
```

LR2のコマンド単位の追跡は`bmz_skin::lr2=trace`、個々のフォント・画像のdecode開始は
`bmz_player::skin_loader=trace`で有効にします。コマンド番号はコメント・空行を除いた
解析済みコマンドの番号です。並列workerのログが混在するため、スキンのpathと
ファイルログのthread名・IDも合わせて確認します。
原因と修正時の計測は[debug起動のスタックオーバーフロー調査](../notes/2026/2026-10-14-debug-startup-stack-overflow.md)に記録しています。

### Playロードの比較計測

Playの候補ファイル確認・decode・VOLWAV・出力レート変換は最大8 workerで処理します。
Decideでは音源とPlay skinの先読みを始めてから、画像準備とDecide skinの完了を待ちます。
Select / Decideの再要求では、同じファイル状態の適用済みフォントを再デコードしません。
フォントとsource画像も並行してdecodeするため、個別の`*_decode_us`を合計して壁時計時間にしません。
スキンの`loadstart` / `loadend` / `playstart`による演出時間とは分けて確認します。

通常ファイルは、隔離したライブラリDBと存在する譜面IDを指定して比較します。
音量解析キャッシュを書き込むため、普段使うDBを直接指定しないでください。

```powershell
$env:BMZ_LOAD_BENCH_DB = 'C:/bench/data/library.db'
$env:BMZ_LOAD_BENCH_CHART_IDS = '123,456'
cargo test -p bmz-player --release --lib --locked screens::play_session::archive_bench::native_load_latency_bench -- --exact --ignored --nocapture
```

書庫は`BMZ_ARCHIVE_BENCH_ROOT`に書庫を置いたディレクトリを指定し、
同じ書式で`...::archive_bench`を完全一致で実行します。
`BMZ_ARCHIVE_BENCH_PREFETCH=1`を設定すると、選曲中の資源先読みを先に実行します。
この場合も先読み自体の時間を別に記録し、初回処理全体が短くなったとは扱いません。
比較条件と結果は[ロードの追加最適化](../notes/2026/2026-10-26-load-latency-followup.md)を参照してください。

IR Webの環境・DB・検証コマンドは[ir.md](ir.md)の「開発環境と実装の入口」を参照します。

LN保存区分の変更では、`cargo test -p bmz-player --locked ln_policy`で16 profile × 6設定の
固定期待値・pair実効型・採点対象数・コース復元を確認します。保存済みoutbox本文の保持は
`resend_legacy_auto_outbox_retains_gameplay_and_idempotency_key`、サーバーの新旧policy受理は
`bun run test:ir`に含まれます。

Luaの画面寸法helperを変更した場合は、ロード・cache・非同期世代の回帰に加え、
GPUを使う次のテストで全sceneとoffscreen出力の物理寸法を確認します。

```bash
cargo test -p bmz-skin --locked screen_dimensions
cargo test -p bmz-player --locked screen_dimensions
cargo test -p bmz-player --locked screen_dimensions_follow_offscreen_output_and_target_replacement_in_all_scenes -- --ignored
```

ウィンドウの手動確認では、起動直後、リサイズ、高DPI環境でロード時とcallbackの
寸法を表示し、スキン設計解像度や内部解像度へ置き換わらないことを確認します。

### インストール済みLuaスキンの互換比較

Lua sandboxやAPIを変更するときは、変更前のcommitでインストール済みスキンの
スナップショットを取り、変更後と比較します。ハーネスは各`.luaskin`を初期ロード・
代表的なscene状態・compatモードで2回ずつ読み、選択肢、文書の各セクション、
font / source、警告、runtime callbackの評価結果を記録します。スキンrootへは書き込みません。
スナップショットは第三者スキン由来のため`.local/`へ置き、コミットしません。

```powershell
$env:BMZ_INSTALLED_SKIN_ROOT = "$PWD\data\skins"
# 変更前のcommit（別worktree等）で、揺れの検出用に複数回取得する
$env:BMZ_SKIN_COMPAT_OUT = "$PWD\.local\lua-api-compat\before1.json"
cargo test -p bmz-skin --locked --lib installed_lua_skins -- --ignored
$env:BMZ_SKIN_COMPAT_OUT = "$PWD\.local\lua-api-compat\before2.json"
cargo test -p bmz-skin --locked --lib installed_lua_skins -- --ignored
# 変更後
$env:BMZ_SKIN_COMPAT_BASELINE = "$PWD\.local\lua-api-compat\before1.json;$PWD\.local\lua-api-compat\before2.json"
$env:BMZ_SKIN_COMPAT_OUT = "$PWD\.local\lua-api-compat\after.json"
cargo test -p bmz-skin --locked --lib installed_lua_skins -- --ignored
```

読込失敗、選択肢・font・sourceの消失、objectの減少、新しい`ERROR`警告、runtime callback
失敗の増加でテストが失敗し、それ以外の差分は`after.report.txt`へ確認用に出力します。
複数のベースライン間で揺れる項目（時刻・乱数・Lua 5.4のハッシュ順による推論差）は除外します。
`BMZ_SKIN_COMPAT_FILTER`で対象を絞り、`BMZ_SKIN_COMPAT_OPTIONS` / `BMZ_SKIN_COMPAT_FILES`
（JSONオブジェクト）で既定外の選択肢・ファイル選択を指定できます。

## スキンのCPU計測

Lua API呼出しは次のrelease用probeで計測できます。ロードは計測外で、300フレームのwarmup後に
10,000フレーム測り、500件のdraw callbackとAPIを53回読むtext callbackを出力します。
callbackごとにscopeを作る場合と、描画と同じ共有scopeの場合を分けます。
`BMZ_LUA_PROFILE_FRAMES`で計測フレーム数を変えられます。

```bash
cargo run -p bmz-skin --release --locked --example lua_runtime_profile
```

ビットマップ文中の欠字を初めて描くときのCPUラスタライズは、次で計測します。
フォント読込・atlasへの格納・GPU uploadは計測外です。`BMZ_TEXT_PROFILE_ITERATIONS`で反復回数を変えられます。

```bash
cargo test -p bmz-render --release --locked --lib profile_styled_fallback -- --ignored --nocapture
```

実スキンの描画準備には`bmz-player`の`scene_plan_profile` / `play_plan_profile` exampleを使います。
play_plan_profile では環境変数 `BMZ_PLAN_PROFILE_MODE` に `7K`（既定）、`14K`、`24K`、`48K` を指定します。
引数のスキンと同じモードにすると、有効レーンごとに指定個数のノートを置き、対応するプロファイルのスキン設定を使います。
CPU時間とGPU・surface・presentを含む実ウィンドウの時間は別に比較します。
条件と測定例は[スキン最適化の記録](../notes/2026/2026-10-21-skin-review-optimization.md)を参照します。

## テストの一時リソースと並列実行

選曲のG-BATTLE保持・SESSION MODE snapshot回帰は、LinuxのX11環境で次のように単独実行できます。
Winitの非公開platform fieldを持つキーイベントを1件取得するため、`Xvfb`・`xauth`・`xdotool`が必要です。
テスト本体は隔離したprofile / DBを使い、キーボードとGamepadのapp入力ルートを呼びます。
音声・GPU・物理コントローラーは使いません。

```bash
RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib select_battle_input_and_snapshot_regressions -- --ignored --test-threads=1
```

[LOCAL BATTLE](controls.md#local-battle) の選曲操作・2P設定と、リザルトからの再挑戦も、それぞれ別のプロセスで確認します。
再挑戦のテストはオフスクリーン描画を使うため、wgpu が利用できる環境で実行します。

```bash
RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib local_battle_select_controls_and_guest_profile_lifecycle -- --ignored --test-threads=1
RUST_MIN_STACK=33554432 xvfb-run -a cargo test -p bmz-player --locked --lib local_battle_result_retries_discard_incompatible_arrangements_and_persistence -- --ignored --test-threads=1
```

`cargo test`は1つのテストバイナリの中で全テストを並列に動かします。さらに別のworktree、
CIジョブ、IDEとターミナルなど、別のテストプロセスが同時に動くことがあります。
テスト同士・テストプロセス同士が干渉しないよう、次の規則に従います。

- 一時ファイル・ディレクトリは`tempfile::TempDir`（`tempfile::Builder`でprefixを付けてよい）
  を作り、テストが寿命の間保持します。片付けはDropに任せ、手動の`remove_dir_all`は書きません。
  失敗したテストの残骸も残りません。
  `bmz-skin`と`bmz-player`のテストhelper（`unique_test_dir`等）は、`TempDir`の中の
  未作成パスを指す`TestDir`を返します。`TestDir`は変数に束縛して保持します。
  `unique_test_dir("x").join("skins")`のように一時値のまま使ったり、`fs::canonicalize(root)`のように
  値で渡したりすると、その時点でディレクトリが削除されます。パスが必要な箇所には`&root`や
  `root.to_path_buf()`を渡します。
- 名前にPIDだけ、時刻だけ、ファイルの長さ等を使って独自に一時パスを作りません。
  同じプロセスでは一意でも、PIDの再利用や別プロセスとの同時実行で衝突します。
- 一時ディレクトリ直下（`std::env::temp_dir()`そのもの）にファイルを置いたり、
  それをprofile root等として渡したりしません。譜面と参照する音声・画像のように
  「隣に置く」必要があるファイルも、テスト専用のディレクトリの中に作ります。
- 「まだ存在しないパス」が必要なテストは、`TempDir`の中の未作成パスを使います。
- ソケット等の待受先は、本番の固定アドレスを使わずOSに割り当てさせます（`127.0.0.1:0`）。
  実行中のBMZや別のテストプロセスと衝突しないようにするためです。
- 非同期の処理を待つときは、途中の状態ではなく最終状態（例: jobの`failed`）を条件にします。
- 別スレッドが一定の実時間（sleepの長さ等）の間にどこまで進むかをassertしません。
  CPUが混んでいるとスレッドの起床が遅れるためです。進行を確かめるときは、
  期限付きで条件が満たされるまで待ちます。
- 一時停止の解除など、待っている処理を別スレッドから進めるときは、固定時間のsleepの後に送りません。
  対象が一時停止したことをchannel等で受け取ってから送ります。並列実行中はrayonのglobal poolが
  他のテストの処理で埋まり、対象の処理が遅れて始まることがあります。先に送った解除は空振りし、
  その後に一時停止した処理が永久に待ち続けます。

再現の確認には、同じテストを2つのプロセスで同時に繰り返し実行するのが有効です。
タイミングに依存する停止は、対象の処理に一時的な遅延を入れると確実に再現できます。

### テストの実行時間に効く設定

- ルートの`.cargo/config.toml`は、bundled SQLiteを`LIBSQLITE3_FLAGS`で
  `-DSQLITE_DEFAULT_MEMSTATUS=0`付きでビルドします。メモリ統計が有効だと、すべての接続の
  メモリ確保がプロセス共通のmutexを取ります。そのためSQLiteを使うテストは並列度を上げるほど遅くなり、
  24並列では直列より遅くなります。BMZは`sqlite3_status`等のメモリ統計を使いません。
  同名の環境変数を設定している場合は、そちらが優先されます。
- ルートの`Cargo.toml`は、workspace外の依存crateだけをopt-level 1でビルドします
  （`[profile.dev.package."*"]`）。画像・フォントのdecode、Lua、SQLiteを使う実スキン・DBのテストが速くなります。
  debug buildのアプリでも依存crateは最適化されます。workspaceのcrateは最適化せず、デバッグと差分ビルドの速さを保ちます。
  `cargo build`と`cargo test`は同じ成果物を共有します。
- ルートの`Cargo.toml`は、dev profileのworkspace crateを`debug = "line-tables-only"`で、
  workspace外の依存crateを`debug = false`でビルドします。panicとbacktraceに必要な行情報は残しつつ、
  変数・型のdebuginfoと依存crateのPDBを省いて、ビルド・リンク・テストバイナリの生成を速くします。
  workspace crateの完全なdebuginfoが必要なときは`CARGO_PROFILE_DEV_DEBUG=2`を指定します。
- テストごとの所要時間は、`--no-run`で作ったテストバイナリを直接実行し、
  `-Z unstable-options --report-time`（JSONなら`--format json`も）を渡すと確認できます。
  stableのlibtestでは、実行時に環境変数`RUSTC_BOOTSTRAP=1`が必要です。作業ディレクトリは
  対象crateのディレクトリにし、WindowsではFFmpegのDLLがあるディレクトリをPATHに加えます。
- Windowsの既定機能でテストする場合は[ASIO SDKの準備](#windowsのasio-sdk)を済ませます。
  `CPAL_ASIO_DIR`で指定したディレクトリが存在しないと、初回ビルドはSDKヘッダーを読み込めず失敗します。
  成果物が残っている環境でも、Cargoが監視対象の欠落を検出し、音声関連crateと利用側を毎回再ビルドします。

### パスの別名とOS差

一時ディレクトリのパスは、そのままでは実体のパスと一致しないことがあります。
macOSの`/var`（実体は`/private/var`）、Windowsの短い名前（`RUNNER~1`等）や`\\?\`付きのパス、
シンボリックリンクを経由した曲rootやスキンrootがその例です。Windowsだけで確認すると見落とします。

- 本体コードは、受け取ったパスの表記を許可rootの別名として保持します。正規化したパスだけを
  rootとして次のloaderへ渡さず、`SkinPathPolicy::root_paths()`を使います。
  正規化済みのパスと未正規化のパスを混ぜて`starts_with` / `strip_prefix`しません。
- テストは、loaderへは未正規化のパスを渡します。返ってきたパスと比べるときは、
  期待値を`bmz_skin_assets::canonicalize_skin_path`（スキン以外は`canonicalize`）で揃えます。
- 別名の扱いを変える場合は、`#[cfg(unix)]`のsymlinkで別名を作る回帰テストを追加します
  （例: `bmz-skin-assets`の`path_policy_tests.rs`）。Linux CIでもmacOSと同じ形を再現できます。
- `#[cfg(unix)]`のテストはWindowsでは実行されません。曲scanや探索の仕様を変えたときは、
  macOSかLinuxでも対象テストを実行します。

```bash
bin=$(cargo test -p <crate> --locked --lib --no-run --message-format=json \
  | python3 -c "import sys,json;[print(m['executable']) for m in map(json.loads,sys.stdin) if m.get('reason')=='compiler-artifact' and m.get('executable')]")
for i in $(seq 1 50); do
  (cd crates/<crate> && "$bin" --exact <test path>) & (cd crates/<crate> && "$bin" --exact <test path>); wait
done
```

複数のworktreeで`CARGO_TARGET_DIR`を共有すると、内容の同じクレートは別のworktreeで
作ったテストバイナリが再利用され、`env!("CARGO_MANIFEST_DIR")`に元のworktreeのパスが残ります。
そのworktreeを削除すると、同梱データを参照するテストが存在しないパスを読んで失敗します。
worktreeごとにtargetを分けるか、削除したworktreeの成果物を`cargo clean`してから実行します。

実スキンを読むテストはメモリを多く使います。`--test-threads`を大きくしたり、
複数のテストプロセスを同時に走らせたりするとOOMで強制終了されることがあります（終了コード137）。
