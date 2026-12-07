# DeviceLost・SurfaceLost後のrenderer再作成と排他フルスクリーンのDX12 swapchain

## 対象

- 開始時のmain: `68320d6f1`（v0.5.5の後）。
- [Issue #208](https://github.com/hyrorre/bmz-player/issues/208): 描画が止まった後、BMZが終了するか
  画面が止まったままになる。報告のログには、排他フルスクリーン起動時のDX12 swapchain作成失敗
  （`0x887A0001`）も含まれていた。
- 依存: wgpu 29.0.3、egui / egui-wgpu / epaint 0.34.2、winit 0.30.13。依存は更新していない。
- 確認環境: Windows 11 Pro 10.0.26300、NVIDIA GeForce RTX 5090、driver 32.0.16.2101（621.01）。

変更前は、DeviceLost、SurfaceLost、Surface再設定の上限到達のいずれでも、
通常の終了処理とエラーダイアログに進んでいた。仕様は
[frame-pacing.md](../../docs/frame-pacing.md#rendererの再作成)にまとめた。

## renderer再作成の判断

- 失敗は`SurfaceFailureKind`（`DeviceLost`・`SurfaceLost`・`ConfigureExhausted`）として
  一度だけappへ渡す。appは同じウィンドウでinstanceからSurfaceまでを作り直す。
  1つのウィンドウは同時に1つのswapchainしか持てないため、古いrendererを先に解放する。
- 再作成が繰り返し失敗し続けないよう、60秒間に3回まで（`ConfigureExhausted`は1回まで）、
  1回の失敗につき1秒間隔で最大3回試す。上限に達したら従来の終了処理とダイアログに進む。
- 古いdeviceのtextureを確実に拒否するため、`PreparedTexture`にrendererの世代を持たせた。
  最初は`wgpu::Device`の比較で判定したが、GPUテストで古いtextureを受け入れてしまった。
  `Device`の比較はinstanceごとのIDで行われ、新しいinstanceで作ったdeviceと一致し得る。
  このため、プロセス内で単調増加する世代番号へ変えた。
- `GpuUploader`は、rendererと共有する現在のdeviceを参照する。uploaderを取得した後に
  再作成があっても、新しいdeviceへアップロードする。GPU未接続中のアップロードは失敗にする。
- app側は失敗を受け取った時点でskin loadの世代を全種別で進め、GPU texture cacheを空にする。
  worker側も同じcacheのArcを持つため、置き換えずにその場で空にする。
  cacheの`clear()`は外から確保した行バナーを残すため、行バナーは別途無効化する。
- 新しいegui painterはtextureを持たない。eguiはフォントatlas全体をContext作成時にしか送らないため、
  再作成後の最初のフレームでatlas全体を先頭に差し込み、同じフレームの部分更新を捨てる。
  egui-wgpuは未確保textureへの部分更新でpanicするため、painter側でも未確保textureへの部分更新を捨てる。
- 画面は、取消と同じ扱いで離れる。プレイ中のスコアは保存しない。リザルトのスコアはプレイ終了時に
  保存済みなので、選曲画面へ戻るだけにする。
- 通知のトーストは、最初2秒で出していた。実機の確認で、文が長く、選曲画面に戻った直後に
  読み切れないことが分かったため、難易度表取得失敗の通知と同じ5秒にした。

## 排他フルスクリーンのDX12 swapchain作成失敗

同じ日に、別のセッションで原因を調べた。その実験用プログラムとログはローカルのscratchpadにだけあり、
共有していない。

- winit 0.30.13の`Fullscreen::Exclusive`は、ウィンドウを必ずTOPMOSTにする。
- DXGIの`CreateSwapChainForHwnd`は、モニター全体を覆うTOPMOSTのウィンドウに対して
  `DXGI_ERROR_INVALID_CALL`（`0x887A0001`）を返す。表示モードの変更やタイミングは関係なかった。
- BMZを使わない最小プログラム（winit + wgpu）での結果は次のとおり。
  - 作成直後にconfigure、待ってからconfigure、100ms間隔で40回やり直し、のいずれも失敗した。
  - `HWND_NOTOPMOST`にしてからconfigureすると成功した。
  - TOPMOSTのborderlessは失敗し、TOPMOSTでも1280x720のウィンドウは成功した。
  - WARPでも失敗したため、NVIDIAドライバではなくDXGI側の挙動と判断した。
- DXGIを直接呼んだ確認でも、swapchainの設定をどう変えても失敗した。`HWND_NOTOPMOST`にすると
  成功し、TOPMOSTに戻すと再び失敗した。
- 実行中の表示モード切り替えは、既存swapchainの`ResizeBuffers`なので影響しない。

この問題は、起動時にDX12指定ならborderlessへ、Autoなら次の候補のVulkanへ切り替わる原因だった。
再作成では、新しいswapchainを作るため、排他フルスクリーンのDX12では必ず失敗する。
そこで、起動時の`attach_surface`と再作成の両方で、swapchainを作る間だけTOPMOSTを外し、
作成の成否に関わらず戻すことにした（`crates/bmz-player/src/app/swapchain_topmost.rs`）。
DirectComposition方式は、DX12の全利用者の表示経路が変わるため採用しなかった。

修正後、報告と同じ環境のAutoでは、排他フルスクリーンでVulkanではなくDX12を使うようになる。

## 自動テスト

- `cargo fmt --check`、`cargo check --workspace --locked`、
  `cargo clippy --workspace --all-targets --locked -- -D warnings`: 成功。
- `cargo test --workspace --locked --no-fail-fast`: 失敗0件。
- bmz-renderのGPUテスト（`recovery_tests`、ignored、15件）: DX12とVulkanの両方で成功。
  - 古い世代のtextureを拒否し、再作成前に取得したuploaderが新しいdeviceへアップロードする。
  - 新しいegui painterは、全体更新が届くまで部分更新を捨てる。
- bmz-playerのappテスト（ignored、Windowsのみ）: 隠しウィンドウのリザルト画面でDeviceLostを
  起こし、選曲画面へ戻ること、skin世代が進むこと、トースト、uploaderの向き先を確認した。
- 再作成の回数・間隔の上限、`--simulate-device-loss`、フォントatlasの差し込み、
  TOPMOSTを外して戻す処理（Win32の隠しウィンドウ）の単体テストを追加した。

## 実機確認

`--boot-play-sample --autoplay-on-start --simulate-device-loss <秒>`で確認した。
開発用ビルドを使い、独立した`BMZ_DATA_DIR`で実行した。ログとキャプチャは
`.local/device-loss-check/`にだけ残っている。

| バックエンド | 表示 | 間隔 | 結果 |
|---|---|---|---|
| DX12 | ウィンドウ | 15秒 | プレイ中に再作成して選曲画面へ戻った。その後2回再作成し、4回目で上限に達してエラー終了した |
| DX12 | 排他フルスクリーン | 5秒 | borderlessへ切り替わらずにDX12で起動した。3回の再作成とも、TOPMOSTを外して戻した。4回目でエラー終了した |
| Vulkan | ウィンドウ | 5秒 | 3回再作成した後、4回目でエラー終了した |
| Vulkan | 排他フルスクリーン | 5秒 | DX12の排他フルスクリーンと同じ |

- どの実行でもpanicはなかった。`--smoke-*`指定のため、ダイアログは出さずに終了コード1で終了した。
- 再作成後の選曲画面で、スキン、フォント、eguiの表示と、5秒間のトーストを確認した。
  再作成直後のフレームではスキンの読み直し中の表示になるが、その後は通常の表示に戻った。

## 未確認・残課題

- 実際のGPUリセット（TDR）は起こしていない。DeviceLostは`device.destroy()`で再現した。
- AMD・IntelのGPU、Windows 10.0.26300より前のOS、macOS・Linuxの実機では確認していない。
  非Windows向けの`SwapchainTopmostSuspension`はこの環境ではコンパイルしていない。
- TOPMOSTを戻した後の排他フルスクリーンで、Alt+Tabでの切り替えは手動で確認していない。
- 再作成に失敗した場合のborderlessへの切り替えは行わない。上限に達すると終了する。
- GPUドライバ内部のネイティブ例外は防げない。
- eguiで送り直すのはフォントatlasだけ。他のmanaged textureは警告をログに出すだけで、
  現在のBMZでは使っていない。
