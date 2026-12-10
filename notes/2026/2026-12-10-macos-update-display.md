# macOS版の更新中の表示

## 対象

- 開始時のmain: `71b1bd9`。Issue #229の「macOSの更新中の進捗や再起動前後の分かりやすさ」。
- 仕様は[auto-update.md](../../docs/auto-update.md)の「利用者向けの動作」と「macOS」にまとめた。

## 変更前

- Sparkleの`SPUUserDriver`のうち、`showExtractionReceivedProgress:`を空にしていた。
  展開中の更新ダイアログは「更新ファイルを検証・展開しています。」の横で、ダウンロード完了（100%）のバーを出したままだった。
- 「更新して再起動」の前の案内は、Windows portableとLinux tar.gzにだけあった。
  macOSではSparkleがアプリを閉じてから置き換えるため、BMZのウィンドウが消えて新しい版が開くまでの間を、落ちたと誤解されうる。

## 判断

- Windows・Linuxと同じ進捗ウィンドウは作らない。Issueの方針どおりSparkleの仕組みに任せ、置き換えの前後は案内で補う。
  Sparkleの置き換えはbundleのrenameが中心で、Windows・Linuxの照合を伴う置き換えより短い。
- 展開の進み具合は`DownloadProgress::extracted_permille`で渡す。WindowsとLinuxは展開の進み具合を報告しないため、0の間はダウンロードのバーを出したままにして、表示を変えない。
- Sparkleの値は0〜1に収める。`NaN`はJSONに入らず、Foundationの`MIN`/`MAX`では1になってしまうため、`progress > 0.0`で判定して0にする。
- 案内（`update-macos-restart-note`）は、Sparkleで更新できるとき（`sparkle::available()`）の「更新して再起動」の前と準備中に出す。設定やスコアは`~/Library`にあり、置き換えの対象ではないことも書く。
- マニュアル（6言語）に「macOSでの保存先と更新」を足した。

## 確認

- Linuxで`cargo rustc -p bmz-player --lib --profile check -- --cfg bmz_sparkle`を実行し、Sparkle有効時のRust側を型検査した（一時的な`compile_error!`で、cfgが効いていることも確かめた）。
- Objective-Cの変更と`scripts/test-sparkle-bridge.m`に足した確認は、この環境にmacOSのSDKがないためコンパイルしていない。macOSで`docs/auto-update.md`の手順（`clang ... scripts/test-sparkle-bridge.m`）を実行して確認する。

### 2026-12-11 macOS実機での確認

- `main`の`6d5ae5232`へリベースした。更新ダイアログの競合を解消し、Windows portableとLinux tar.gzの案内を維持した。
- Apple Silicon、macOS 27.2.1、公式のSparkle 2.9.6で`cargo fmt --check`、Sparkle有効の`cargo check -p bmz-player --locked`、ネイティブブリッジのテスト、`sparkle_winit_handoff`、サンプル曲の自動プレイからリザルト3フレームまでのsmokeが通った。
- `cargo test -p bmz-player --locked`は3915件通過、8件失敗、77件ignore。今回追加した進捗のテスト2件は通過した。失敗した8件は同じ環境の`main`でも再現した。`cargo clippy -p bmz-player --all-targets --locked -- -D warnings`は`main`にもあるmacOSでの`install_egui_cjk_fonts`の未使用警告で停止した。
- 本番と別のbundle ID、保存先、ローカル配信用の鍵を使い、署名したZIPをSparkleで更新した。展開13%の表示と再起動前の案内を撮影した。bundleのバージョンが0.5.5から0.5.6に変わり、別PIDでウィンドウが開き、テスト用の設定・DB所在と保存先の目印が残ることを確認した。
- 更新元と更新先は同じPRビルドを使い、bundleのバージョンを変えた。バイナリのバージョン変更に伴う更新完了通知と、公開配布物からの更新は未確認。

### 2026-12-11 展開開始時の0%表示

- PR #234のP3指摘を受け、展開率の未報告と報告済みの0%を区別した。Sparkleの展開開始時に0%へ切り替え、展開率を報告しないWindowsとLinuxではダウンロードのバーを維持する。
- ネイティブブリッジとRustの回帰テストで、未報告、展開開始、0%の通知、最初の正値を確認した。Sparkle有効の型検査とwinit引き継ぎテストも通った。隔離した署名済みZIP更新では、展開バーの0%、1%、42%の表示を撮影し、アプリの置き換えと再起動を再確認した。
- 全件テストは3914件通過、9件失敗、77件ignore。前述の8件に加え、動画出力のロックテストが`WouldBlock`で一度失敗した。PRと`main`での単独再実行は両方とも通った。厳格なClippyは前述の警告で停止した。
