# macOS 26 runnerへの移行と配布物の互換性検証

2026-12-04にmainの `392ba3edb9b13ff3d97b1d01724c0768ffc0db51` を起点に、
[PR #200](https://github.com/hyrorre/bmz-player/pull/200) を作成した。

| 配布対象 | runner | Rust target | 最低対応macOS |
| --- | --- | --- | --- |
| Apple Silicon | `macos-26` | `aarch64-apple-darwin` | 11.0 |
| Intel | `macos-26-intel` | `x86_64-apple-darwin` | 10.13 |

runner既定のXcodeとmacOS SDKを使い、実際の構成をActionsのartifactに記録する。
Appleが案内するXcode 26のdeployment target範囲はmacOS 11以降のため、Intel
では `-mmacosx-version-min=10.13` と `MACOSX_DEPLOYMENT_TARGET=10.13` の
実際のコンパイル・リンク結果を検査する。
[AppleのXcodeサポート表](https://developer.apple.com/xcode/system-requirements/)

## ローカルでの事前確認

- シェル構文、release workflow、更新メタデータ、Sparkleブリッジが通過。
  Mach-O回帰テストはApple Clang 21.0.0、macOS SDK 27.2で、必要なsliceの
  欠落とUniversal binaryのarm64 sliceだけが指定の最低OSを超えるケースを検出した。
- 固定のSparkle 2.9.6の公式アーカイブをSHA256で照合した。
  framework本体、Autoupdate、Updater.app、Downloader.xpc、Installer.xpcは
  いずれもarm64が11.0、x86_64が10.13を記録していた。
- macOS 27.2.1 arm64、Command Line ToolsのApple Clang 21.0.0、SDK 27.2、
  Rust 1.100.1で、FFmpeg 9.1とBMZを空の作業ディレクトリからビルドした。
  配布用と同じSparkle入りのad-hoc署名済みZIPを作り、展開後の署名・Mach-O・
  アプリ内依存と `--help` を検査した。デスクトップセッションではサンプル自動演奏が
  Play画面を3フレーム描画して終了コード0で完了した。
- このarm64 ZIPのシステムimportをmacOS 11.0 SDKの同じライブラリとその
  re-exportと照合した。SDKにない4件はすべてweak importだった。
  FFmpegの `CVBufferCopyAttachments` はmacOS 12.0でavailability判定し、
  古いOSでは `CVBufferGetAttachments` を使う。Sparkleの
  `NSMultipleUnderlyingErrorsKey` はmacOS 11.3、Markdownの
  `NSPresentationIntentAttributeName` はmacOS 12.0でavailability判定する。
  `xar_get_safe_path` はmacOS 12.0で導入され、Sparkleはweak参照が解決された
  場合に呼び出す。
  [SDK 11.0の参照元](https://github.com/phracker/MacOSX-SDKs/releases/tag/11.3)、
  [Sparkle 2.9.6ソース](https://github.com/sparkle-project/Sparkle/tree/2.9.6)。
- Intelの比較ビルドでは、SDK 27.2で `LC_VERSION_MIN_MACOSX` が10.13のままでも、
  FFmpegの `CMBlockBufferCreateWithMemoryBlock` などのC APIが
  `@rpath/libswiftCoreMedia.dylib` を参照した。配布検査は未解決の依存として
  拒否した。同じClang・最低OSでsysrootをSDK 26.1に切り替えるとプローブの
  参照先がシステムのCoreMedia.frameworkになり、FFmpegとBMZを再ビルドしたIntel
  パッケージも署名と依存関係の検査を通過した。新しいSDKを選ぶ際はload commandの
  最低OSとシステムライブラリへのimportを両方確認する。
  [比較用SDK 26.1の参照元](https://github.com/joseluisq/macosx-sdks/releases/tag/26.1)

## Actions検証

[Release Apps の非公開dry run](https://github.com/hyrorre/bmz-player/actions/runs/47236347851)
を `codex/macos-26-release` 上で起動した。workflowの実行元とビルド対象は
`967696cafef0823f03a3be6eff20b1c1a91aab80`。公開用の署名・公証・リリースへの
アップロードは省略する。配布ZIPと診断artifactの追試手順は
[パッケージング](../../docs/packaging.md) を参照。

両ジョブともコンパイル済みキャッシュが空の状態から、固定SHA256で照合した公式
FFmpeg 9.1ソースとBMZをビルドした。ソースのSHA256は
`1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433`。
runner既定のXcode 26.6 / SDK 26.5で両方の
deployment targetを保持でき、最低OSの引き上げや無視を示す警告は見当たらなかった。
同梱FFmpegのVideoToolbox設定を維持したまま依存解決と起動を検証できたため、
このXcode / SDKを使用した。Sparkle appcast生成テストとZIP内の
`LSMinimumSystemVersion` はともにアーキテクチャごとの最低OSと一致した。

### Apple Silicon

- Image `macos26 / 20261123.0526.1`、macOS 26.7.2（25G332）、Xcode 26.6
  （17F113）、SDK 26.5、Apple Clang 21.0.0（clang-2100.1.1.101）、
  Rust 1.100.0 / Cargo 1.100.0。deployment targetは11.0。
- ZIP展開後の署名と11件のMach-Oが合格した。BMZ本体1件、FFmpeg dylib 5件、
  Sparkle本体と補助プログラム5件は全てarm64 / 11.0。既知の非互換importはなく、
  非システム依存はアプリ内で解決した。旧SDKとのimport照合で追加の強参照は
  見つからず、weak参照はローカル検証と同じ4件だった。
- `--help` とPlayスモークはいずれも終了コード0。サンプルのPlay画面を3フレーム描画。
  [arm64ジョブ](https://github.com/hyrorre/bmz-player/actions/runs/47236347851/job/144716671181)、
  [診断artifact](https://github.com/hyrorre/bmz-player/actions/runs/47236347851/artifacts/15790971351)。
- `bmz-player-v0.5.4-macos-arm64.app.zip` のSHA256は
  `1cf5f0a32e364a4b139c6f62ba4d9680d54d08419c91d4cb15f8457d8410cbc2`。
  [配布artifact](https://github.com/hyrorre/bmz-player/actions/runs/47236347851/artifacts/15791330628)

### Intel

- Image `macos26 / 20260824.0517.1`、macOS 26.6.1（25G76）、Xcode 26.6
  （17F113）、SDK 26.5、Apple Clang 21.0.0（clang-2100.1.1.101）、
  Rust 1.98.0 / Cargo 1.98.0。deployment targetは10.13。
- ZIP展開後の署名と11件のMach-Oが合格した。BMZ本体1件、FFmpeg dylib 5件、
  Sparkle本体と補助プログラム5件は全てx86_64 / 10.13。既知の非互換importはなく、
  非システム依存はアプリ内で解決した。
- システムimportをmacOS 10.13 SDKの同じライブラリとre-exportに照合した。
  SDKにない27件は全てweak importだった。GameControllerの入力名と
  GCKeyboardはmacOS 11.0で導入され、BMZは11.0のavailability判定後に初期化する。
  FFmpegの `VTRegisterSupplementalVideoDecoderIfAvailable` も11.0で判定する。
  SparkleのTextKit 2はmacOS 12.0で導入され、使用箇所は `@available(macOS 16, *)` の条件内にある。
  Clangの `_availability_version_check` はweak参照で、未提供時は
  SystemVersion.plistによるバージョン判定に移る。残る4件はarm64で確認したものと同じ。
  [SDK 10.13の参照元](https://github.com/phracker/MacOSX-SDKs/releases/tag/11.3)、
  [BMZのGameController連携](../../crates/bmz-player/native/gamecontroller.m)、
  [compiler-rtのバージョン判定](https://github.com/llvm/llvm-project/blob/main/compiler-rt/lib/builtins/os_version_check.c)。
- `--help` とPlayスモークはいずれも終了コード0。サンプルのPlay画面を3フレーム描画。
  [Intelジョブ](https://github.com/hyrorre/bmz-player/actions/runs/47236347851/job/144716671212)、
  [診断artifact](https://github.com/hyrorre/bmz-player/actions/runs/47236347851/artifacts/15789992640)。
- `bmz-player-v0.5.4-macos-x64.app.zip` のSHA256は
  `ec213c93db969053357621585fb823921421b7dc8cf8fb8e721162a526640737`。
  [配布artifact](https://github.com/hyrorre/bmz-player/actions/runs/47236347851/artifacts/15791446806)

### 他OSの検証結果

両macOSジョブ、Windows x64、Linux Flatpakは成功。Linux tarのworkspaceテストで
`tests::export_restart_preserves_elementary_video_frames_and_timestamps` が失敗した。
Linux tarのFFmpegは `--disable-encoders` でビルドされ、テストが
`MPEG1VIDEO` のエンコーダを要求して `None` をunwrapした。前提が食い違う箇所は
mainにも存在し、このPRの差分はmacOSリリースに絞った。run全体の結論はLinux tarに
よる失敗で、`Publish release assets` はスキップされた。
[Linux tarジョブ](https://github.com/hyrorre/bmz-player/actions/runs/47236347851/job/144716671085)、
[FFmpeg設定](../../installer/linux-tar/build-ffmpeg.sh)、
[対象テスト](../../crates/bmz-video/src/decode/tests.rs#L330)

### 最低対応OSの実行確認

macOS 11.0 arm64とmacOS 10.13 Intelは、利用可能な実機・VMがないため未検証。
実行互換の確認には上記と同じSHA256のZIPを使い、各OSで署名、`--help`、
サンプル譜面のPlay到達を確認する。[追試手順](../../docs/packaging.md#github-actionsのリリースビルド)

## 2026-12-04 Linux tarテストの修正

元のテストをエンコーダ無効のFFmpeg 9.1で実行し、MPEG-1エンコーダの取得が
`None` になる失敗を再現した。テストには、輝度がフレームごとに変わる32×32、
25 fps、16フレームのMPEG-1 elementary streamを使用する。
同じフレームの画素と時刻を2回の再開後に比較する検証は維持した。
フィクスチャはテスト専用で、生成時に使ったFFmpegのコマンドは次のとおり。

```sh
ffmpeg -f lavfi -i "nullsrc=size=32x32:rate=25,geq=lum='30+10*N':cb=128:cr=128" \
  -frames:v 16 -c:v mpeg1video -g 12 -bf 0 -q:v 2 -f mpeg1video \
  crates/bmz-video/tests/fixtures/export-restart.m1v
```

同じエンコーダ無効のFFmpegで `bmz-video` はcheckとall-targets Clippyを通過し、
55テストが成功した。計測用の2件は既存の `#[ignore]` に従った。
