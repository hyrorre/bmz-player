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

## 2026-12-08: PRレビューへの対応

[PR #210](https://github.com/hyrorre/bmz-player/pull/210)のレビューで受けた2点に対応した。

### 再作成を待つ間のプレイ進行と保存

- 変更前は、画面を離れるのは再作成に成功した後だった。作成に失敗すると次の試行まで1秒待ち、
  その間もCPU側のフレームは進む。待機中にプレイが終わるとスコアを保存し、コースや
  フォルダの連続オートプレイでは次の譜面を始め得た。
- 失敗を検知した時点で画面を離れるよう変えた。検知時に保存を始めていないプレイは保存しない。
- 保存を始めていた場合（`pending_finished`）は止めない。workerは既にDBへ書き込んでいる
  かもしれず、取り消すと記録が残るかどうかが不定になる。保存はappで保持し、完了したら
  選曲画面の一覧を読み直す。終了時は、プレイ中の保存と同じく完了を待つ。
- 待機中に入力で始まった決定・プレイは、次のフレームで取り消す。画面のskinは読み込まず、
  待機中に完了したアップロードは捨てる。GPUがない状態のアップロードを読み込みの失敗として
  記録すると、壊れたスキンとして扱われるため。外部Viewerの再生・停止の指示は保持し、
  再作成後に受け取った順で実行する。

### 非WindowsでのDrop

- `SwapchainTopmostSuspension`の`Drop`をWindowsでだけ実装していた。呼び出し側は
  `drop(topmost)`で終えるため、非Windowsでは`clippy::drop_non_drop`により`-D warnings`が失敗する。
- `Drop`を全OSで実装し、TOPMOSTを戻す処理だけを`#[cfg(windows)]`にした。

### 自動テスト

- 追加したbmz-playerのappテスト（ignored、Windowsのみ）:
  - フォルダの連続オートプレイが終わる直前に失敗し、作成に1回・2回失敗して待つ間、
    プレイが終わらず、次の譜面も始まらない。
  - コース中の失敗でコースを中断し、待機中に始めた決定を選曲画面へ戻す（失敗1回・2回）。
  - 失敗前に始まった保存を保持し、終了時に完了を待つ。
- 既存のリザルト画面のテストは、検知時点で選曲画面へ戻り、再作成後に選曲画面のskinを
  読み込むことを確認するように変えた。
- 検知時に画面を離れる処理を外すと前2件のテストが失敗し、待機中の取り消しを外すと
  コースのテストが失敗することを確認した。
- Viewerの指示を保持する処理の単体テストを追加した。
- `cargo fmt --check`、`cargo check --workspace --locked`、
  `cargo clippy --workspace --all-targets --locked -- -D warnings`: 成功。
  `cargo test --workspace --locked --no-fail-fast`: 失敗0件。ignoredのappテスト4件は個別に実行して成功。
- 非Windows: WSL（Ubuntu、cargo 1.100）にはpkg-configとFFmpegの開発パッケージがなく、
  bmz-playerをビルドできない。代わりに`swapchain_topmost.rs`をそのまま取り込み、
  `winit::window::Window`だけを空の型にした小さなcrateでclippyを実行した。変更前のファイルは
  `drop_non_drop`で失敗し、変更後は警告なしで成功した。bmz-player全体のLinux・macOS向け
  clippyは実行していない。

### 実機確認

DX12・ウィンドウ表示で`--simulate-device-loss 15`を指定し、前回と同じ条件で再実行した。
最後のノーツの後、リザルトへ移る前のプレイ画面で失敗し、古いrendererを解放する前に
選曲画面へ移った（ログ: `leaving the scene for renderer recovery scene=Play`）。
その後の3回の再作成と、4回目に上限に達してのエラー終了は前回と同じだった。
オートプレイはスコアを記録しないため、保存を保持する処理は自動テストだけで確認した。
ログとキャプチャは`.local/device-loss-check/dx12-review1/`にだけ残っている。
変更はバックエンドによらないため、Vulkanと排他フルスクリーンは再実行していない。

## 2026-12-08: プロファイル切り替え中の失敗（2回目のレビュー）

2回目のレビューで、プロファイル切り替え中にrendererが失敗すると、切り替えが終わらない
場合があると指摘を受けた。

- 切り替えは、切り替え先の選曲スキンを自分が発行した世代で待つ。失敗の検知時に
  skin loadの世代を全種別で進めるため、その世代の結果は届かないか、待機中に捨てられる。
  再作成後は現在のプロファイルの選曲スキンが別の世代で読み込まれるため、切り替えは
  旧世代を待ち続ける。`jobs.profile_change`が残ると`select_maintenance_allowed()`がfalseの
  ままになり、曲のスキャンなどのmaintenanceも止まる。
- 復旧後に切り替え先のスキンを読み込み直す方式も検討した。この方式では、検知時に失った
  現在のプロファイルの選曲スキンを、切り替えが失敗した場合に読み直す必要がある。決定・プレイを
  取り消す扱いにも合わせて、切り替えを中止する方式にした。
- 検知時に切り替えを中止済みとし、動いているworkerが終わってから終える。
  - 読み込みのworker（`Preparing`）は、作成・複製でprofileのファイルを書いている場合がある。
    終わるまで待ち、作成・複製は完了させ、切り替えだけを行わない。
  - 切り替えのために止めたIRの送信worker（`WaitingForIr`）は、送信中の1件の保存を終えてから、
    現在のプロファイルで再開する。止めた後に選曲スキンを待ち直す場合もあるため、段階ではなく
    workerに停止を要求したかで判断する。
  - 終えるまでは操作中のまま残し、maintenanceも止めたままにする。終えたらプロファイル管理の
    処理中表示を解除し、中止を表示する。作成・複製した場合は、その完了も表示する。
- 再作成を待つ間は、新しい切り替えを受け付けない。
- 中止した切り替えは選曲スキンの読み込みを扱わない。選曲スキンのアップロードを切り替え先の
  ものとして保留せず、画面サイズの変更では現在のプロファイルの選曲スキンを読み直す。

### 自動テスト

- 追加したbmz-playerのappテスト（ignored、Windowsのみ）: `Preparing`・`WaitingForSkin`・
  `WaitingForIr`のそれぞれで失敗を起こす。切り替えを中止して現在のプロファイルを維持すること、
  処理中表示の解除と表示内容、待機中に切り替えを受け付けないことを確認した。作成中のworkerと
  送信中のIR workerを待つこと、IR workerの再開も確認した。復旧後に、maintenanceが再開し、
  別の切り替えが完了することも確認した。
- 検知時の中止を外すとこのテストは失敗した。IR workerの再開を外した場合も失敗した。
- `cargo fmt --check`、`cargo clippy -p bmz-player --all-targets --locked -- -D warnings`: 成功。
  `cargo test -p bmz-player --locked --no-fail-fast`: 3,751件成功、失敗0件。ignoredのrenderer
  再作成関連のappテスト5件は個別に実行して成功。
- 追加したテストはWindowsのみでコンパイルする。テスト用のアクセサも同じ条件にし、
  非Windowsで未使用にならないようにした。非Windows向けのビルドは、この環境では実行していない。
- 実機では確認していない。切り替えの途中で失敗を起こす開発用の手段がないため。
