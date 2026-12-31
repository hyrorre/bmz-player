# bmz-player

Next-Generation BMS Player (beta)

Supported OS
- Windows
- macOS
- Linux

Supported Format
- BMS (5K / 7K / 10K / 14K)
- PMS (9K)
- Qwilight / UE-style BMS (4K / 6K / 8K)
- Base 62 BMS (62進数BMS)
- BMSON

Supported Skin
- beatoraja json skin
- beatoraja lua skin
- LR2 csv skin
- Qwilight play skin

Features
- score database migration from LR2 / beatoraja
- auto-adjust (自動判定調整)
- normalizing volume per-chart (譜面ごとの自動音量調整)
- internet ranking ([BMZ IR](https://bmz-player.hyrorre.workers.dev/) / [rianIR](https://rianir.link/) / [BMS-IR](https://bms-ir.org/))
- selectable rule-mode (beatoraja / LR2oraja / DX MODE / LR2)
- advanced selectable ln-mode (AUTO(LN) / AUTO(CN) / AUTO(HCN) / FORCE(LN) / FORCE(CN) / FORCE(HCN))
- on-demand preview generation
  - #PREVIEW 定義や preview.wav(.ogg) がない曲のプレビューを再生することができます
- FAST/SLOW 表示ms指定機能
- BMSエディタ連携
  - エディタからbmzを起動してプレビューすることができます。カーソルキーなどでシークも可能。
- 圧縮ファイル(ZIP / RAR / 7z)内の譜面のロードに対応
- Discord Rich Presence
- OBS WebSocket control integration
- [oraja_helper integration](docs/oraja-helper.md) via Windows named pipe
- [ローカル連携 API](docs/local-chart-api.md)（譜面照会・演奏通知・登録済みの単曲の選択と開始制御）

<details>
<summary><a name="local-api-performance"></a>ローカル連携 API の演奏性能（2026-12-31 計測）</summary>

選曲・開始制御の追加前（`7b7b33861`）と追加後（`63c9fe202`）を Linux の Release ビルドで比較しました。
Vulkan のソフトウェア描画（llvmpipe）と仮想音声出力を使い、無音の譜面で BGA を無効にしました。

API を無効にして通常起動した場合の中央値を、スキンと FPS 制限ごとにまとめました。

- **標準スキン、480 × 270、120 FPS 制限**では、追加前後とも 120.0 FPS でした。
  入力キューの待ち時間の p99 は追加前が 0.180 ms、追加後が 0.172 ms でした。
- **標準スキン、480 × 270、FPS 制限なし**では、追加前が 361.0 FPS、追加後が 363.9 FPS でした。
- **Rmz、1280 × 720、FPS 制限なし**では、追加前が 63.7 FPS、追加後が 63.6 FPS でした。

全 66 回のうち、模擬入力を送った 50 回では計 61,600 件の入力に取りこぼしはありませんでした。
残りの 16 回は高密度譜面の自動演奏です。

演奏中に毎秒 16 回 `lookup` を送る条件でも、再描画間隔の p99 を比較しました。数値は各回の差の中央値です。

- 外部ツールから開始した演奏に照会を加えると、6 回とも間隔が延びました（+0.221 ms）。
- 両版をコマンドラインから起動して同じ頻度で照会し、追加後のみ開始制御を有効にすると、6 回中 4 回で間隔が延びました（+0.197 ms）。

実機での表示や発音の遅延、複数端末での同期精度は未計測です。
選曲・読み込み時間や開始通知の遅れは[計測条件と結果](notes/2026/2026-12-29-local-start-control.md#2026-12-31-の性能再計測)にまとめています。

</details>

> [!CAUTION]
> Don't use this application to play non-permitted copyrighted contents.

## Manual

使い方・初期セットアップ・困ったときの対処は [マニュアル](https://bmz-player.hyrorre.workers.dev/manual) を参照してください。
ゲーム内では F1 →「マニュアルを開く（ブラウザ）」から開けます。原稿は [manual/](manual/README.md) にあります。

See the [manual](https://bmz-player.hyrorre.workers.dev/en/manual) for setup, controls, and troubleshooting.

## Linux downloads

Download `bmz-player-v<version>-linux-x64.tar.gz` from
[GitHub Releases](https://github.com/hyrorre/bmz-player/releases), extract it, and
run `./bmz-player` from the extracted directory. Keep `bin`, `lib`, and `resources`
together. No build or source archive is needed to play.

The build baseline is AlmaLinux 8.10 / glibc 2.28 on generic x86_64, with runtime
checks on AlmaLinux 8.10 and Ubuntu 22.04. Host graphics and audio support are
required; see each build's validation summary for results. Flatpak remains available.
The separate `linux-x64-sources.tar.gz`
contains corresponding application and dependency sources for rebuilding.
See [Linux tar distribution](docs/linux-tar.md) for prerequisites, storage paths,
manual updates and source verification.

## Recommended Skins

- m-select (bundled)
- Rm-skin (bundled)
- Luxe Flat (bundled)
- EC:FN / Starseeker ([https://kaidou0912.hatenablog.com/entry/2025/03/01/151604](https://kaidou0912.hatenablog.com/entry/2025/03/01/151604))
- WMII ([https://wispworks-web.vercel.app/](https://wispworks-web.vercel.app/))
- PeacefulPlay ([https://ralba-gear.hateblo.jp/entry/PeacefulPlay](https://ralba-gear.hateblo.jp/entry/PeacefulPlay))

F1 → 設定 → スキン →「追加スキンのフォルダーを開く」から配置先を開き、スキンをフォルダーごと配置してください。
「スキン一覧を更新」を押し、画面ごとに使用するスキンを選択します。表示される配置先が、現在使用中の `data_dir/skins` です。

Open F1 → Settings → Skin → **Open additional skins folder**, copy the complete skin folder there,
then **Refresh skin list** and select it for each scene.

`resource_dir/skins` はアプリ側のリソースです。配布物と同じパスのファイルは更新で上書きされるため、
追加スキン・編集用コピーは上記の配置先へ置いてください。Windows Setup は未知のファイルを残しますが、
macOS はアプリ全体を更新します。移動・バックアップからの復元手順は [スキン配置案内](docs/skins-README.txt) を参照してください。

## Clone

Bundled skin assets are managed as Git submodules. Clone with submodules, or initialize them after cloning.

```sh
git clone --recurse-submodules https://github.com/hyrorre/bmz-player.git
```

```sh
git submodule update --init --recursive
```

Currently bundled submodules:

- `data/skins/Rmz-skin` — BMZ bundled fork of Rm-skin. See the skin repository's README and `_license/` directory for license details.
- `data/skins/mz-select` — BMZ bundled copy of m-select. See the skin repository's `readme.txt` and `license/` directory for license details.
- `data/skins/Luxez-Flat` — BMZ bundled fork of Luxe Flat. See the skin repository's `readme.txt` and `font_license/` directory for license details.

## System Requirements

- Windows: release binaries target Windows 8.1 compatibility, but execution on 8.1 is not yet verified. Rendering tries DirectX 12, Vulkan, then OpenGL; compatible GPU drivers are required. See [Windows compatibility](docs/windows-compat.md).
- macOS: macOS 10.13 High Sierra or newer is required to utilize Apple's Metal API.
- Linux: Vulkan support is required. You must ensure you have the correct Vulkan drivers installed (e.g., the proprietary drivers for your dedicated GPU or mesa-vulkan-drivers for Intel/AMD graphics).

## How to build

Install latest graphics driver.

Use the same version of FFmpeg as specified in Cargo.toml

### Windows (stable-x86_64-pc-windows-msvc)

Use PowerShell 7 in the repository root. Install the MSVC C++ build tools,
the Windows SDK and Scoop first. If you installed vcpkg manually, set
`VCPKG_ROOT` to your installation directory and skip the Scoop commands.

```powershell
# Install vcpkg
scoop install vcpkg
vcpkg integrate install

# Install Rust and LLVM
winget install Rustlang.Rustup
winget install LLVM.LLVM
rustup toolchain install stable-msvc
rustup default stable-msvc

# Install dependencies
vcpkg install ffmpeg:x64-windows
```

The default build includes ASIO. Run the following in each new PowerShell
session before using Cargo. The [SDK setup script](scripts/prepare-asio-sdk.ps1)
downloads Steinberg ASIO SDK 2.3.4, checks the release CI's SHA-256 and caches
the SDK under `.local`. It sets `CPAL_ASIO_DIR` for the current session.

```powershell
if (-not $env:VCPKG_ROOT) { $env:VCPKG_ROOT = (scoop prefix vcpkg) }
$env:VCPKGRS_DYNAMIC = '1'
$env:PATH = "$env:VCPKG_ROOT\installed\x64-windows\bin;$env:PATH"
.\scripts\prepare-asio-sdk.ps1
cargo build --locked
cargo run
```

If you do not need ASIO, you can skip the SDK setup and use
`cargo build --locked --no-default-features` and `cargo run --no-default-features`.

### macOS (stable-aarch64-apple-darwin)

Install Homebrew beforehand.

```sh
# Install rust
brew install rust rustup
rustup toolchain install stable

# Install dependencies
brew install ffmpeg

cargo build
cargo run
```

### Linux (stable-x86_64-unknown-linux-gnu)

Example in `fedora`

```sh
# Install rust
sudo dnf update -y
sudo dnf install -y rustup
rustup-init
source ~/.bashrc

# Install dependencies
sudo dnf install -y gcc g++ make clang llvm git ffmpeg-free ffmpeg-free-devel openssl-devel dbus-devel alsa-lib-devel rust-libudev-devel fontconfig-devel pipewire pipewire-devel pipewire-pulseaudio wireplumber alsa-utils alsa-plugins-pulseaudio google-noto-sans-cjk-fonts google-noto-sans-cjk-vf-fonts

cargo build
cargo run
```

Linux builds include native PipeWire by default and require PipeWire / SPA development
headers (libpipewire 0.3.53 or newer). The resulting binary links `libpipewire-0.3.so.0`
dynamically, so the PipeWire client library must be installed to start it even when
PulseAudio or ALSA is selected. Example in Ubuntu:

```sh
sudo apt-get install build-essential clang libclang-dev pkg-config \
  libavcodec-dev libavformat-dev libavutil-dev libavfilter-dev libavdevice-dev \
  libswscale-dev libswresample-dev libasound2-dev libudev-dev libfontconfig1-dev \
  libssl-dev libdbus-1-dev libpipewire-0.3-dev libspa-0.2-dev
```

Audio backend Auto continues to prefer PulseAudio, then ALSA.
See [Linux build and audio setup](docs/linux-latency.md#ビルド) for backend selection,
Ubuntu 22.04 limitations, and building without PipeWire.

## Roadmap

- [x] WASAPI exclusive
- [x] practice mode
- [x] more beatoraja-compatible features
- [x] battle mode
- [x] rec mode (譜面動画作成モード)
- [x] ギミック系BMSへの対応
- [x] LR2-style csv skin
- [x] マニュアルの整備
- [ ] デフォルトスキンの改善
- [ ] Arena Mode
- [ ] 正式版(v1)リリース？

## Out of Scope (but welcome your contributions)

- [ ] 24K / 48K BMS
- [ ] 18K PMS (9K DOUBLE PLAY)
