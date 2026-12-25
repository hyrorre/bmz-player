# License Notes

This document is a working checklist for BMZ Player distribution. It is not legal advice.

## BMZ Player

BMZ Player source code is licensed as `GPL-3.0-only`.

- The workspace license is declared in `Cargo.toml`.
- The full GPLv3 text is in `LICENSE`.
- First-party crates under `crates/` inherit the workspace license.

## Lua pattern matcher

`crates/bmz-skin/native/lua_patterns.c` is derived from the pattern operations in
Lua 5.4.7's MIT-licensed `lstrlib.c`, with work accounting added by BMZ.
It uses the same Lua headers as `mlua-sys` and does not replace the interpreter.
The original notice is kept in `crates/bmz-skin/native/LICENSE.lua` and in
[THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt) for binary distributions.
When updating Lua, review the upstream matcher changes and run the differential,
resource-limit and required skin tests described in [development.md](development.md).

## DXArchive format reader

`bmz-skin-assets` reads legacy DXArchive assets without linking or bundling DxLib.
The Rust implementation references GARbro's MIT-licensed `ArcDX.cs` / `DxKey.cs`
and the legacy DXArchive 1.02 format implementation. GARbro's copyright and MIT
notice are preserved in [THIRD-PARTY-NOTICES.txt](../THIRD-PARTY-NOTICES.txt).
No third-party skin archives are included; the small test archive is generated
specifically for BMZ's tests.

## Qwilight play skins

The Qwilight play-skin adapter uses `serde_yaml_ng` (MIT) and the
existing `zip` reader. It independently implements the skin file contract and
does not include Qwilight program source or third-party skin assets. Users supply
their own skin packages; tests generate their own minimal images and archives.
Installed-package compatibility tests are ignored by default and do not redistribute
their inputs. Preserve the generated dependency notices for `serde_yaml_ng` and
`unsafe-libyaml` when packaging releases.

## BMS text encoding

BMS text detection uses `chardetng` (Apache-2.0 OR MIT) and `encoding_rs`
((Apache-2.0 OR MIT) AND BSD-3-Clause). Preserve their generated dependency notices.

## Song archive readers

ZIP, RAR, 7z, tar.gz and LZH song playback uses Rust library decoders. Releases do not require
or bundle the `7z`, `unrar`, or `unar` command-line programs. `rars` 0.10.2 is
Apache-2.0 and is built with default features disabled (reading only);
`sevenz-rust2` 0.27.0 is Apache-2.0, and `zip` 9.8.2 is MIT. Filename decoding
uses `encoding_rs` ((Apache-2.0 OR MIT) AND BSD-3-Clause), and collision detection
uses `unicode-normalization` (MIT OR Apache-2.0). LZH decoding uses `delharc`
0.8.0 (MIT OR Apache-2.0). The existing release scripts
discover these dependencies through `cargo-about generate --workspace --locked
--fail`; the Linux source archive uses `cargo vendor --locked`. Preserve the
generated notices and corresponding sources. No UnRAR-licensed decoder is linked.

The small RAR regression archives are generated from BMZ-owned test data with
the `rars` writer; see their [fixture README](../crates/bmz-player/src/song_archive/fixtures/README.md). Third-party song archives used for
local validation are not distributed with BMZ.

## Windows runtime

Windows互換パッケージには、Visual Studio 2022とWindows SDKの再配布用VC/UCRT DLLも含みます。
`resources/licenses/windows-runtime-notice.txt`と`windows-runtime.json`へ出所・version・hashを記録します。
System32のDLLを配布用にコピーせず、SDK/Visual Studioの再配布ディレクトリを使います。
Microsoftの[再配布手順](https://learn.microsoft.com/en-us/cpp/windows/redistributing-visual-cpp-files)と
[UCRT配置手順](https://learn.microsoft.com/en-us/cpp/windows/universal-crt-deployment)を参照してください。

## FFmpeg

WindowsのDX12動画出力は、NVIDIAドライバーに含まれるNVENC API DLLを実行時に読み込みます。ビルドには [FFmpeg/nv-codec-headers n13.0.19.0](https://github.com/FFmpeg/nv-codec-headers/tree/n13.0.19.0) のMITライセンス付き `nvEncodeAPI.h` を使用します。著作権とライセンス表記は[ヘッダー](../crates/bmz-player/native/nvenc/nvEncodeAPI.h)と[配布物の通知ファイル](../THIRD-PARTY-NOTICES.txt)に掲載しています。

BMZ Player uses FFmpeg through the Rust `ffmpeg-next` crate.

Current use sites:

- `crates/bmz-ffmpeg` initializes FFmpeg once per process.
- `crates/bmz-audio` decodes audio samples through FFmpeg.
- `crates/bmz-video` decodes video BGA frames through FFmpeg.

FFmpeg itself is normally licensed under `LGPL-2.1-or-later`, but optional GPL components make the resulting FFmpeg build GPL. Optional nonfree components can make a build non-redistributable. The official FFmpeg legal page is the source of truth:

- https://ffmpeg.org/legal.html

BMZ Player is already GPLv3, so using a GPL-enabled FFmpeg build is compatible with the application license. For redistributable BMZ Player releases, do not ship an FFmpeg build configured with `--enable-nonfree`.

Recommended release policy:

- Prefer dynamic linking to FFmpeg shared libraries.
- Record the exact FFmpeg version and build configuration used for each release.
- If FFmpeg binaries or libraries are bundled, provide the corresponding FFmpeg source or a clear source offer matching the bundled binaries.
- Preserve FFmpeg license notices and mention FFmpeg in any release notes / about dialog.
- Do not rename FFmpeg dynamic libraries in a way that hides their origin.
- Treat codec patent risk as release-jurisdiction dependent, especially for commercial distribution.

Development installs are not redistributable artifacts by themselves:

- Windows development instructions currently use `vcpkg install ffmpeg:x64-windows`;
  the release workflow uses the repository's `x64-windows-release` triplet so only
  Release FFmpeg artifacts are built.
- macOS development instructions use `brew install ffmpeg`. The release workflow
  instead builds the pinned FFmpeg source with `scripts/build-ffmpeg-macos.sh`
  so the shared libraries have a controlled deployment target and configuration.
- Linux instructions currently use distribution packages such as `ffmpeg-free` / `ffmpeg-free-devel`.

Before publishing an installer, archive, app bundle, or container image, check the concrete FFmpeg binaries included in that artifact.

The [Linux tar.gz build](linux-tar.md) builds FFmpeg from a verified
upstream source archive and includes that archive in the matching
`bmz-player-vX-linux-x64-sources.tar.gz`. Its configure command and license notices
also remain in the runtime archive. Both archives carry identical build manifests.
Other bundled RPM shared libraries include their %license and %doc notices,
exact binary RPM NEVRA, SOURCERPM and matching SRPM archives with source URLs
and SHA256. The application
source and vendored Cargo dependencies also accompany the binary. Keep these
sources and notices available together when redistributing: supply both matching
archives and `SHA256SUMS.txt` from the same build. Source contents, exact versions,
checksums and an offline FFmpeg/PipeWire/BMZ rebuild are checked before artifact upload;
the RPM libraries' full rebuild is a separate, unperformed check.

## Linux PipeWire client

The Linux tar archive bundles PipeWire 1.4.9 client libraries, selected modules
and SPA plugins, built from the checksum-pinned source in
`installer/linux-tar/build-pipewire.sh`. Preserve its unmodified MIT `COPYING`
as `resources/licenses/PipeWire-MIT.txt`, the configure record as
`resources/licenses/pipewire-build.txt`, and the complete corresponding source
archive in `sources/pipewire/`. Include notices and exact source packages for
the ELF dependency closure. No PipeWire server or host service files ship.
Flatpak uses the SDK/runtime's PipeWire libraries instead. The optional Rust
evdev/x11rb/zbus dependencies remain covered by the feature-enabled cargo-about
inventory and vendored sources. Keep this inventory aligned with build features.

## ASIO SDK

BMZ Player enables ASIO support on Windows through `cpal/asio`, which depends on
the Rust `asio-sys` crate. ASIO support is Windows-only in this project.

Current use sites:

- `crates/bmz-player/Cargo.toml` enables the `asio` feature by default.
- `crates/bmz-audio/Cargo.toml` maps that feature to `cpal/asio`.
- `docs/packaging.md` documents the Windows release job as an ASIO-enabled build.

Steinberg's current public ASIO open-source license page states that ASIO
technology is available under `GPLv3`, and that the ASIO name and logo are
Steinberg trademarks whose use is separate from the GPL terms:

- https://www.steinberg.net/developers/asiosdk-open/
- https://www.steinberg.net/asiosdk

BMZ Player is already `GPL-3.0-only`, so the ASIO SDK's GPLv3 open-source
variant is compatible with the application license direction. For release
artifacts that include ASIO support:

- Preserve ASIO SDK and Steinberg notices in the third-party notice file.
- Do not bundle or alter the ASIO logo unless the release follows Steinberg's
  ASIO usage guidelines.
- Do not use `ASIO` as part of the BMZ Player product name, company name, or
  release artifact name. Descriptive phrases such as "ASIO support" are safer.
- Record the `asio-sys` and `cpal` versions used by each release.
- If the ASIO SDK license files are copied into the build cache or artifact,
  keep them unmodified and include them alongside the other license texts.

## Noto Sans CJK

BMZ Player bundles the unmodified `NotoSansCJK-Regular.ttc` so the application
can render CJK UI and skin text even when a packaged runtime has no usable
system font (for example, Flatpak).

- Source repository: https://github.com/notofonts/noto-cjk
- Pinned source commit: `f8d157532fbfaeda587e826d4cd5b21a49186f7c`
- Source file: `Sans/OTC/NotoSansCJK-Regular.ttc`
- License: SIL Open Font License, Version 1.1
- Repository asset and provenance: `data/fonts/noto-cjk/README.md`

Release packages must preserve the font unchanged and install its `LICENSE` as
`resources/licenses/NotoSansCJK-OFL-1.1.txt` (or the corresponding location in
a macOS app bundle / Flatpak resource directory).

## System Symbol and Emoji Fonts

Skin text falls back to symbol and color emoji fonts that are already installed
on the user's system (for example Segoe UI Symbol / Segoe UI Emoji on Windows,
Apple Symbols / Apple Color Emoji on macOS, and Noto Sans Symbols / Noto Color
Emoji on Linux). BMZ Player maps these files read-only at runtime and does not
copy, modify, or redistribute them, so release packages must not bundle them.
See `docs/skin.md` for the lookup order.

The fonts under `crates/bmz-render/testdata/fonts/` are generated from simple
polygons by `scripts/generate_test_fonts.py`. They contain no third-party font
data, are used only by tests, and are not part of release artifacts.

## Bundled Skins

`data/skins/default` is BMZ Player's first-party minimal skin.

`data/skins/Rmz-skin` is a Git submodule pointing to the BMZ bundled fork of Rm-skin. Its license terms are not identical to BMZ Player's source license. Check the submodule files before distribution:

- `data/skins/Rmz-skin/README.md`
- `data/skins/Rmz-skin/readme.txt`
- `data/skins/Rmz-skin/_license/`

Rmz-skin contains files under `GPLv3` and files under `CC BY-NC-ND 4.0`. Files covered by the NoDerivatives condition must not be modified in the BMZ Player repository. Compatibility fixes should be implemented in `bmz-skin`, `bmz-render`, or `bmz-player` instead of editing the bundled skin assets.

`data/skins/mz-select` is a Git submodule pointing to the BMZ bundled copy of mz-select / m-select. Check the submodule files before distribution:

- `data/skins/mz-select/readme.txt`
- `data/skins/mz-select/license/`

mz-select's readme permits use, modification, and redistribution of the skin and included images. Bundled fonts and VOICEVOX audio have separate terms documented under `license/` and `readme.txt`; preserve those notices in release packages.

`data/skins/Luxez-Flat` is a Git submodule pointing to the BMZ bundled fork of Luxez-Flat. Its `readme.txt` permits use, modification, and redistribution subject to the stated restrictions, including restrictions on commercial distribution and unauthorized BMS or image content. Preserve the following notices in release packages:

- `data/skins/Luxez-Flat/readme.txt`
- `data/skins/Luxez-Flat/font_license/`

Luxez-Flat also includes third-party BGM, sound, image, and font materials. Keep the upstream readme and bundled font license directory together with the skin assets.

BMZ Player uses the skin's `bgm/` and `sound/` folders as the default system sound sets when the profile's sound set roots are left at their defaults and contain no sets (see [system-sound.md](system-sound.md#同梱のサウンドセット)). The player reads them in place from the bundled resources and never copies or moves them into the user data directory, so the credits in `readme.txt` stay next to the materials. Packages must keep both folders inside `skins/Luxez-Flat/`.

The BMZ DETAIL OPTIONS part additionally bundles the unmodified Noto Sans CJK JP
Medium font (weight 500), under SIL Open Font License 1.1. Preserve
`select_skinparts/default_detailoptions/font/` including its `LICENSE` and
`README.md`. The README records the source path, pinned commit, and SHA-256.
The upstream file is `Sans/OTF/Japanese/NotoSansCJKjp-Medium.otf` at the same
Noto commit listed above.

Third-party skins copied under `data/skins/` for manual compatibility testing remain gitignored and must not be committed unless they are intentionally added as a documented bundled asset.

## Third-party Notices

Release artifacts include human-readable license notice files:

- Non-Cargo notice source: `THIRD-PARTY-NOTICES.txt`
- Non-Cargo notice path on Windows portable / installer staging:
  `resources/licenses/third-party-notices.txt`
- Non-Cargo notice path inside macOS app bundles:
  `Contents/Resources/licenses/third-party-notices.txt`
- Generated Rust dependency report on Windows portable / installer staging:
  `resources/licenses/rust-dependency-licenses.txt`
- Generated Rust dependency report inside macOS app bundles:
  `Contents/Resources/licenses/rust-dependency-licenses.txt`

The egui license panel reads the packaged `third-party-notices.txt` and
`rust-dependency-licenses.txt` from `resource_dir/licenses/` and displays them
together. Local development can use a repository-root
`rust-dependency-licenses.txt` generated with the command below. In-app display
is useful, but it should not replace shipping readable text files in the release
artifact because users must be able to inspect notices outside the running app.

`THIRD-PARTY-NOTICES.txt` is the hand-maintained notice for bundled components
that are not covered by Cargo crate metadata, such as FFmpeg, the ASIO SDK, and
bundled skins. Before a public binary release, also generate a complete Rust
dependency license report from the exact release lockfile and include it in the
package as `rust-dependency-licenses.txt`.

BMZ Player uses `cargo-about` for the Rust dependency report:

```sh
cargo install --locked --features cli cargo-about
cargo-about generate --workspace --locked --fail \
  --output-file rust-dependency-licenses.txt \
  about.hbs
```

The package scripts pass the relevant target/features when they create release
artifacts. Review `about.toml` before accepting newly introduced license IDs.
The generated report includes the MIT license for `midir`, the Rust library
used for MIDI input.

## BMZ IR Web

The BMZ IR web application is built from the repository root `package.json` and
`bun.lock`. The package is private, but it declares `GPL-3.0-only` so generated
dependency reports have an explicit first-party license.

The [LN table snapshot](../bmz-ir-web/public/table/ln_header.json) credits
[奈那樹 and the third LN table](http://flowermaster.web.fc2.com/lrnanido/bmsln.html).
It contains chart metadata and reconstructed Mocha-compatible course definitions.
The [source notes](http://flowermaster.web.fc2.com/lrnanido/LNabout.html) do not
specify a redistribution license for the table. Verify the terms before public release.

For Cloudflare Worker releases, generate the web dependency report from the
Wrangler dry-run bundle metafile instead of from all installed `node_modules`.
This avoids treating dev-only or optional native packages as deployed code.

```sh
bun install --frozen-lockfile
bun run build
```

The generated report is written to:

- `.output/public/licenses/web-dependency-licenses.txt`
- `bmz-ir-web/public/licenses/web-dependency-licenses.txt` (local dev copy, gitignored)

`scripts/generate-web-license-report.mjs` reads the Wrangler `--metafile`
inputs and the matching Nuxt/Nitro sourcemaps under `.output/server`, maps
bundled files back to installed npm packages, applies `web-license-policy.json`,
and fails when a bundled package has an unaccepted or review-required license.
The policy's `browserPackages` list includes browser-only dependencies loaded by
interactive features, such as SnapDOM for report PNG exports.
It also includes the Lucide icons bundled for server rendering. The icon package
does not ship a license file, so the site serves the [upstream notices](https://github.com/lucide-icons/lucide/blob/main/LICENSE)
at [`/licenses/lucide.txt`](../bmz-ir-web/public/licenses/lucide.txt).
The policy currently chooses the BSD side of
`node-forge`'s `(BSD-3-Clause OR GPL-2.0)` expression and does not accept GPL /
LGPL / AGPL-only packages without review.

The deployed BMZ IR site exposes the raw report at
`/licenses/web-dependency-licenses.txt` and renders it inside the application at
`/licenses`.

## Release Checklist

The macOS automatic updater bundles Sparkle 2.9.6 (MIT license).
`scripts/prepare-sparkle.sh` pins the official archive and SHA256. Preserve its
`LICENSE` in `Contents/Resources/licenses/Sparkle-LICENSE.txt` and in the combined
third-party notices. The Sparkle framework and its helper/XPC bundles are signed
with the application's signing identity (ad-hoc by default, or Developer ID when configured).
Developer ID builds may additionally be notarized; Sparkle update archives are EdDSA-signed in either case.

Before publishing a binary release:

1. Confirm `Cargo.toml` still declares the intended BMZ Player license.
2. Generate a third-party Rust dependency license report with `cargo-about --fail`.
3. Record the FFmpeg version, configure flags, source URL, and binary source/provenance.
4. Confirm no bundled FFmpeg build uses `--enable-nonfree`.
5. Include `THIRD-PARTY-NOTICES.txt`, `rust-dependency-licenses.txt`, the Noto Sans CJK OFL text, FFmpeg, ASIO SDK, and bundled-skin notices in the release package.
6. Confirm bundled skin submodules such as `data/skins/Rmz-skin`, `data/skins/mz-select`, and `data/skins/Luxez-Flat` point at the intended commits.
7. Confirm Windows release artifacts built with default features are intended to include ASIO support.
8. Confirm no gitignored third-party skins, songs, databases, profiles, credentials, or `.env` files are included.

Before deploying BMZ IR web:

1. Run `bun install --frozen-lockfile`.
2. Run `bun run build`.
3. Confirm `/licenses` can display `/licenses/web-dependency-licenses.txt`.
