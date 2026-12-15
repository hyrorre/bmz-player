# Frame pacing と計測

描画周期の待機方式、surface再設定の復旧、描画まわりの遅延を診断するログと回帰テストをまとめた文書です。
プレイ中の入力・判定・音声の時計は[Gameplay runtime](gameplay-runtime.md)で扱います。
過去の計測結果は末尾の[計測・検証記録](#計測検証記録)からnotesを参照してください。

## 待機方式

描画周期は`FramePacer`のmonotonic deadlineで管理します。通常の起床ジッターでは
deadline列を維持します。遅れを取り戻すため次の間隔が周期の半分未満になる場合は、
現在時刻から再開して長短フレームの連発を防ぎます。スキン更新の即時描画は周期を変更せず、
FPS・focus・実効present mode・window modeが変わった場合は周期をリセットします。

focusedかつsurfaceが正常な場合、実効present modeがFifo / FifoRelaxedで、設定されたFPS上限が
現在の表示リフレッシュレート以上なら、アプリ側の周期待機を省きます。保存する`target_fps`は変更せず、
内部の待機だけをUnlimitedと同じ経路へ切り替えます。Mailbox / Immediate、Hz未満の上限、
background、0サイズ・surface復旧中は従来の制限を維持します。設定値0の経路も維持します。

Hzは分子・分母を保持して比較し、整数Hzへの丸めや許容幅は設けません。59.94Hzなら60FPSが対象、
240.084Hzなら240FPSは制限を維持し、241FPS以上が対象です。Windowsでは既存のQueryDisplayConfig経路を使い、
winitの整数Hz由来の値で代用しません。macOSではウィンドウ表示・排他全画面とも現在の表示modeをCoreGraphicsで読みます。
取得できた正のHzはFPS上限を誤って解除しないようmHzへ切り上げ、modeにHzがない場合はCoreVideoの公称周期を反転して
分子・分母を保持します。ほかのOSはwinitのmHzを使い、排他全画面ではそのVideoModeを参照します。
X11（Xlib / Xcb）では、既存ウィンドウのmonitor情報がxrandrによるHz変更に追従しないため、取得不能として上限を維持します。
取得不能・無効値・異なるHzの複製出力は上限を維持します。このHzはVRRの作動状態を示す値ではありません。

表示情報の取得は専用workerで行い、描画・イベント配送の経路では完了結果の非同期な読み取りと要求だけを行います。
対象条件で現在のmonitorを照合し、問い合わせ開始は最短1秒間隔、同時実行は1件までに制限します。
移動・resize・scale・focus・window mode／表示先の設定変更は、実行中の古い結果を適用しないための再取得要求です。
連続するイベントでも問い合わせ頻度は増やしません。イベントのない外部mode変更も定期的に再確認しますが、
取得にかかる時間や起床・描画の間隔が加わるため、反映時間の上限は保証しません。
初回やmonitor変更後の取得待ち・取得不能時は設定上限を維持します。同じmonitorの再取得中は直前の有効値を使います。
表示世代はmonitorまたは取得Hzが実際に変化した場合だけ進めます。次の待機を予約する前に
古いdeadline・wake情報とFPS sampleをリセットします。実効present modeの変更も同じ状態同期を通します。
workerの起動・通信に失敗した場合は設定上限を維持し、同期問い合わせへ戻しません。
Windowsで取得予約後にmonitorが切断されても、`GetMonitorInfoW`の失敗はHz不明として扱い、workerは次の取得を継続します。
`bmz_player::app::frame_runtime::display=debug`で問い合わせ時間`query_us`と結果を記録できます。
Waylandのframe callback待ちと、Windows Immediateの既存の短時間待機は維持します。

Windowsのfocused Immediate・FPS制限ありの場合だけ、期限の
`min(600us, frame_budget / 8)`前にwinitの`WaitUntil`で起床します。
RedrawRequested到着後、残りがこの範囲に収まる場合のみrender threadで短く待ちます。
winit 0.30.13自体がWindowsの高精度waitable timerを使っているため、同じtimerを
二重に追加しません。600usは実測した約0.5〜0.6msのwake p95を踏まえた上限であり、
OSによる長いpreemptionを防ぐものではありません。

FIFO / Mailbox / background / Unlimited / Windows以外ではこの短時間待機を使いません。
設定上のImmediateが別modeへfallbackした場合も、surfaceの実効modeで判断します。
待機中にgameplay/input/audio/GPUのlockは保持せず、GameplayRuntimeのwakeは変更しません。
追加のCPU実行時間は必要になるが、長い待機はOSへ返します。通常のperiodic frameで
短時間待機に使う上限は1周期の1/8、120FPSでは600us、240FPSでは約521usとなります。

これはdisplay/compositorとの位相同期を実装したものではありません。VSync、VRR、driver設定や
present queue設定は変更しません。ImmediateのtearingやGPU stallを解消する保証もありません。

Waylandで実効present modeがFifo/FifoRelaxedのときは、取得できたsurfaceをpresentする直前に
winitの`pre_present_notify()`を呼びます。winitのframe callback待機中も入力・user eventは処理できます。
取得失敗や描画スキップでは通知せず、commitされないframe callbackを残しません。
このcallbackを使う場合はUnlimited FPSでもControlFlow::Waitとし、callback待ちをPollでspinしません。
Immediate/Mailboxおよび他のウィンドウbackendの待機方式は維持します。
イベント配送の比較方法と限界は[Linux遅延検証](linux-latency.md)を参照してください。

## Surface再設定の失敗と復旧

resize（Windows標準タイトルバーでの最大化・復元を含む）、Outdated、
present mode・frame latency変更は同じSurface復旧処理を使います。希望設定と最後に
正常適用できた設定を分け、再設定開始から成功確認まではSurfaceを取得・描画・presentしません。
`render_target_size()`、実効present設定、スキンのscreen-sizeは正常適用した値を使い、
復旧成功時に新しいサイズをスキンへ通知します。通常のウィンドウ最大化を排他フルスクリーンへの
切り替えとして扱うものではありません。

Outdatedでは取得処理内で保存済みサイズを再設定せず、ウィンドウを管理するappへ戻ります。
appは復旧処理の前に`window.inner_size()`で現在の物理サイズを取得し、最新の希望設定へ
反映します。Resizedの配送より先にOutdatedが届いた場合もこの経路を使います。
取得後にサイズが変化する可能性は残るため、再設定失敗後の利用抑止は引き続き必要です。
Suboptimalは有効な画像として通常どおり描画・presentし、それだけでは再設定しません。
再設定は描画関数から戻り、取得画像とtexture/view参照を解放した後で行います。

失敗時は250ms間隔、初回を含む最大5回で再設定します。ウィンドウ操作の一時的な状態変化を
待つ余地を残し、約1秒の待機期間に制限するための値です（configure自体の所要時間やOSの
イベント配送遅延は別）。イベントループの`WaitUntil`と既存のフレームスケジューラを使い、
resizeイベントの再到着やsetterの再呼び出しには依存しません。復旧待ち・0サイズ中のCPU側
フレームは最大30FPSとし、通常のFPS上限やバックグラウンドFPS上限がそれより低ければ低い値を
維持します。入力・終了操作・egui更新を継続し、再試行の期限はCPUフレームの期限と別に管理します。
描画保留中はWindowsの期限直前の短時間待機も使わず、復旧のためのsleepやspinは行いません。
正常時のフレーム待機・GPU同期の方式は変えません。
Windowsの移動・リサイズ中は通常の`about_to_wait`が止まるため、既存の再描画timerから届く
`RedrawRequested`でも同じ期限チェックを実行します。

復旧中にサイズや設定が変わった場合は、次回試行で最新の希望値を使います。同一設定の再要求、
連続リサイズ、最小化で期限・試行回数をリセットしません。幅または高さが0ならconfigureも
取得も行わず、試行予算を消費しません。非0サイズへ戻ったら残りの予算で復旧します。
eguiのテクスチャ作成・部分更新はスキップ中も順序どおり適用し、解放も処理します。
スキップしたフレームはpresent成功・FPS・smokeの描画件数には数えません。
スクリーンショット要求は描画成功まで保持し、復旧後の画像を保存します。

試行ごとに契機、バックエンド、GPU・ドライバ、取得した物理サイズ、希望・正常適用設定、試行回数、
元のエラーと成功／打ち切りをログへ記録します。上限に達したら、次節のrenderer再作成へ進みます。

SurfaceLostは新しいSurfaceが必要な状態、DeviceLostはSurface再設定だけでは復旧できない
状態として区別します。どちらもSurfaceの再設定は試さず、次節のrenderer再作成へ進みます。
DeviceLost callbackは状態を通知するだけでGPU操作を行わず、app側で通知を消費します。
正常終了とrenderer再作成に伴うDestroyed通知は無視します。error scopeが空でもDeviceLost
通知があれば描画を再開しません。通常の未捕捉GPUエラー検出は維持し、GPUドライバ内部の
ネイティブ例外まで防ぐものではありません。上位層から得られないVkResultは推測しません。

失敗注入による検証・Windows確認の結果は[作業記録](../notes/2026/2026-11-09-surface-reconfiguration-recovery.md)を参照してください。

## Rendererの再作成

`take_surface_failure()`は失敗の種類（`DeviceLost`・`SurfaceLost`・`ConfigureExhausted`）と
診断用のメッセージを一度だけ返します。appは同じウィンドウ上で`Renderer::recreate_surface`を呼び、
instance・adapter・device・Surfaceを作り直します。1つのウィンドウは同時に1つのswapchainしか
持てないため、古いrendererを解放してから新しいSurfaceを作ります。バックエンドは起動時と
同じ設定と候補順で選びます。排他フルスクリーンで作成に失敗しても、borderlessへの切り替えは
行いません。

Windowsでは、新しいswapchainを作る間だけウィンドウのTOPMOSTを外します。winitの排他
フルスクリーンはウィンドウをTOPMOSTにしますが、DXGIの`CreateSwapChainForHwnd`は、モニター
全体を覆うTOPMOSTのウィンドウに対して`DXGI_ERROR_INVALID_CALL`（0x887A0001）を返します。
そのため、排他フルスクリーンのDX12は、起動時にborderless（Autoでは次の候補のVulkan）へ
切り替わり、再作成では必ず失敗していました。起動時の`attach_surface`と再作成の両方で外し、
作成の成否に関わらずTOPMOSTへ戻します。TOPMOSTでないウィンドウには何もしません。
実行中の表示モード切り替えは既存swapchainのサイズ変更で済むため、対象外です。

- 再作成は60秒間に3回までです。`ConfigureExhausted`は新しいdeviceで直る見込みが低いため、
  60秒間に1回までとします。
- 作成に失敗したら1秒間隔で、初回を含め最大3回試します。待機中はSurface復旧中と同じく
  描画を保留し、CPU側フレームを最大30FPSで続けます。
- 上限に達したら一度だけ通常の終了処理へ入り、保存・音声等の終了後にネイティブのエラー
  ダイアログを表示してエラー終了します。`--smoke-*`指定時はダイアログを表示せず、ログを残して
  エラー終了します。描画不能なegui上の通知には依存しません。
- オフスクリーン動画出力、起動時のバックエンド候補試行、Windows排他フルスクリーン起動時の
  フォールバックは変えません。ウィンドウがない場合は再作成せずに終了処理へ進みます。

再作成で、古いdeviceへアップロードしたtextureはすべて失われます。Rendererに残るのは、
フォント、圧縮したまま保持するスキンのフレーム（`deferredSources`）、GPU未接続中に予約した
textureです。予約はtexture IDごとに最新の画像だけを保持します。
`GpuUploader`はrendererと共有する現在のdeviceを参照します。再作成後は取得済みのuploaderも
新しいdeviceへアップロードし、GPU未接続中のアップロードは失敗します。`PreparedTexture`は
作成したrendererの世代を持ち、`insert_prepared_texture`は古い世代のtextureを拒否します。
`wgpu::Device`の比較はinstanceごとのIDで行われ、作り直したdeviceと一致し得るため使いません。

appは失敗を受け取った時点で、古いdeviceへ向かう処理を止め、表示中の画面を離れます。
作成に失敗すると次の試行まで待ち、その間もCPU側のフレームは進みます。画面を残すと、
待機中にプレイが終わってスコアを保存したり、コースや連続オートプレイの次の譜面を始めたりします。

- skin loadの世代を全種別で進め、処理中のdecode・upload・prewarmを無効にします。
- GPU texture cacheを空にし、4つのskin contextとスキン動画を破棄します。
  CPU側のcache、フォント、Luaの保存ファイルは残します。
- 選曲画面の行バナーとSTAGEFILE・BACKBMP・BANNERは、保持している画像を次の表示で再アップロードします。
- 表示中の画面を、キャンセルと同じく次のとおり離れます。

| 画面 | 失敗の検知時 |
|---|---|
| 選曲 | 同じ画面のままです。再作成後にskinを読み直します。 |
| 決定・プレイ・練習 | リザルトを出さずに選曲画面へ戻ります。保存を始めていないプレイのスコア・リプレイは保存しません。コース中はコースを中断し、フォルダの連続オートプレイも止めます。 |
| リザルト | 選曲画面へ戻ります。スコアはプレイ終了時に保存済みです。コースの途中のリザルトではコースを中断します。 |
| 専用起動のViewer | 次の譜面の指示を待つ状態へ戻ります。 |
| 選曲画面から開いたViewer | 元の選曲画面へ戻ります。再作成後にスキンを読み直します。 |

プレイ終了時に始まったスコア・リプレイの保存は止めません。完了を待たずに選曲画面へ戻り、
完了したら選曲画面の一覧を読み直します。終了時は、プレイ中の保存と同じく完了を待ちます。

プロファイルの切り替え中なら、切り替えを中止して現在のプロファイルを維持します。切り替え先の
選曲スキンは失ったdeviceへ読み込まれ、世代も進んだため、待ち続けると切り替えが終わりません。

- 作成・複製・読み込みのworkerが動いている間は、終わるまで待ちます。作成・複製は完了させ、
  切り替えだけを行いません。
- 切り替えのために止めたIRの送信workerは、送信中の1件の保存を終えてから、現在のプロファイルで再開します。
- 終えるまではmaintenanceを止めたままにします。終えたら、プロファイル管理に中止を表示します。

再作成を待つ間は、次のとおり処理します。

- 入力で始まった決定・プレイは、次のフレームで同じく取り消して選曲画面へ戻します。
- プロファイルの切り替えは受け付けません。
- 画面のskinは読み込まず、待機中に完了したアップロードは捨てます。読み込みの失敗としては記録しません。
- 外部Viewerからの再生・停止の指示は受け取った順に保持し、再作成後に実行します。終了の指示はすぐに実行します。

再作成に成功したら、Viewer以外では選曲画面のskinを読み直します。
新しいegui painterはtextureを持たないため、次のフレームでフォントatlas全体を送り直します。
全体更新より前に届いた未確保textureへの部分更新は、egui-wgpuのpanicを避けるため捨てます。
再作成後は`toast-renderer-recreated`の通知を5秒表示します。

`--simulate-device-loss <SECONDS>`（開発用）を指定すると、描画中の時間がSECONDS秒経つごとに
deviceを破棄し、DeviceLostとして通知します。破棄後のGPU呼び出しも実際の喪失と同じく失敗します。
短い間隔にすると、再作成の上限と終了ダイアログも確認できます。

設計の経緯と実機確認の結果は[作業記録](../notes/2026/2026-12-07-renderer-recreation.md)を参照してください。

## 診断

```powershell
$env:RUST_LOG = 'info,bmz_player::play_profile=debug,bmz_player::frame_pacing=debug'
```

`CPU frame cadence`は描画開始間隔と、理想周期からの絶対誤差を5秒ごとに集計します。
`snapshot cadence`は描画時刻へ投影したsnapshotのage、前回描画との時刻差、
同じ描画時刻を使った回数を集計します。`publication_age_us`は投影前のgameplay状態の古さで、
描画時刻のageとは別に記録します。histogramのp95/p99はbucket上限の近似値です。
`bmz_player::frame_pacing=trace`にすると個々のsampleを記録でき、offlineで正確な分位を計算できます。
通常プレイでTRACEは必要ありません。既存profilerのwake latenessはOSへ渡した早期wake期限に
対する遅れなので、この変更後の描画期限の遅れそのものとは区別します。

選曲画面は`bmz_player::select_profile=debug`で、120フレームごとに`select frame profile`を記録します。
文字の準備時間（`text_ms` / `text_p99_ms` / `text_max_ms`）と、文字atlasのGPU転送を含みます。
`text_instance_upload_ms`は文字インスタンスバッファの確保と`write_buffer`、
`text_atlas_upload_ms`（`text_atlas_upload_p99_ms` / `text_atlas_upload_max_ms`）は
文字atlasテクスチャの作成と`write_texture`にかかったCPU時間で、どちらも`upload_ms`の内数です。
GPU上で転送が終わるまでの時間は含みません。atlasに変更がないフレームでは
`text_atlas_upload_ms`はほぼ0になります。`text_atlas_writes`は
`write_texture`の呼び出し回数、`text_atlas_max_writes`は1フレームの最大回数です。
`text_atlas_upload_kib`は転送量です。`text_atlas_full_uploads`はテクスチャ全体の転送、
`text_atlas_region_uploads`はグリフごとの部分転送、`text_atlas_rebuilds`はatlasの作り直しの回数です。
回数と転送量は区間の合計です。

文字atlasの空きがなくなった場合は、現在と過去3フレームにグリフまたはレイアウトから参照した
行を残し、古い行だけを空けて再利用します。残すグリフの座標・RGBA画素は変えず、
画素コピーや再転送はしません。追い出した行を含むレイアウトだけを無効にします。
新しい転送領域は、CPU側もGPU側も透明な1pxのパディングごと上書きします。
GPUテクスチャの寸法・倍々の確保・部分転送・Shrink倍率の量子化は変えません。

古い行を空けられた場合だけ、GPUへ渡す前にそのフレームを組み直します。
最初の組立で追加した文字の転送も引き継ぎます。新しい文字も収まらなければ空のatlasでも試します。
救えなかった溢れは従来どおり次のフレームで全消去し、1フレーム分が収まらない場合の
60フレームの再試行待ちを維持します。`text_atlas_rebuilds`は行の回収と全消去の合計です。

満杯の原因を調べるときは、通常の選曲profileに
`bmz_render::text_atlas=debug`を加えます。個別の時計と全グリフの集計は、この診断を
有効にしたときだけ動きます。診断ありの値と診断なしの値は分けて比較してください。

```powershell
$env:RUST_LOG = 'info,bmz_player::select_profile=debug,bmz_render::text_atlas=debug'
```

- `text atlas inventory`: 満杯時のグリフ数、font数、font内glyph IDの組の数
  （`characters`。Unicode文字数ではありません）、縦横倍率の組の数、種類別の数、
  装飾用レイアウト数、パディングを含む格納面積と現在・過去3フレームの参照面積。
  `kinds`はvector / bitmap / tofu / color / color silhouette / styled fallbackの順です。
  通常の縁取り・影はvector画素を共有し、別グリフにはしません。
- `text atlas frame`: フレーム番号、準備・ラスタライズ時間と回数、layout hit/miss、
  行の回収（`recycles`）・全消去（`full_clears`）の累計、atlas寸法、CPU画素バッファの確保容量。
  `layout_and_pack_us`は準備時間からラスタライズ時間を引いた値で、配置、行の回収、
  インスタンスの符号化、診断の時間も含みます。純粋なlayout時間ではありません。
  `missing_glyphs`は最終的に返すフレームの容量不足による未描画要求数、
  `attempted_misses`は救済前を含む要求数です。影・縁取りの重複を含み、文字数ではありません。
- `text atlas recycling`: 行の回収時間、追い出したグリフ数、保持したグリフ数、
  行の総数と直近に参照された行の数。
- `text atlas upload`: 同じフレーム番号で転送CPU時間、書き込み回数、転送量、
  GPUテクスチャ再作成の有無。GPU上で転送が終わるまでの時間は含みません。

さらに`bmz_render::text_atlas=trace`では満杯時に個々のグリフキー（font内glyph ID、
倍率のfloat bits、種類）と寸法を記録します。`bmz_player::select_profile=trace`では
各フレームのrender内訳も記録します。ログ出力の負荷が増えるため、通常の性能比較では
debugの区間集計を使います。Windowsの比較条件と検証限界は
[2026-10-24の計測記録](../notes/2026/2026-10-24-text-atlas-recycling.md)にあります。

FPS表示とアプリのpresent間隔だけでは実際の表示間隔を証明できません。
[PresentMon](https://github.com/GameTechDev/PresentMon)の対象process限定CSVと併用します。
Vulkanで取得できない値（NA等）はゼロ遅延として扱いません。Composed Flipから
Independent Flipへの遷移、focus喪失、ロード中を分け、計測中は他のbuildを走らせません。

設定の比較には`BMZ_DATA_DIR` / `BMZ_LOGS_DIR`を作業用ディレクトリへ向け、
`BMZ_RESOURCE_DIR`だけ同梱dataを参照させます。普段のconfig/score DBを上書きしません。
既存configからコピーする場合はOBS・IR等の外部連携を検証用環境へ持ち込みません。

## スキン準備中の画面遷移

初回起動のSelectだけは最初の描画前にスキンの準備を待ちます。
起動後のSelect・Decide・Play・Resultへの遷移は、decode/uploadの完了を
フレーム間で確認します。待機中もウィンドウのイベントとeguiを処理し、
直前の描画プランを表示し続けます。古いスキンのLua callbackへ
次の画面の状態を渡さず、READY・Resultの入力解禁・自動退出を進めません。

現在の世代のスキン準備が終わったら、その画面のタイマーを開始します。
Playの音源先読みは同時に進め、スキン完成後にセッションを適用します。
Decideの読み込み中のキャンセルは、スキンの完成を待たずに選曲へ戻ります。
通常の設定変更によるスキン再読み込みとResultの表示内容更新は、
画面への新規入場としてタイマーをリセットしません。

次の画面が決まっているときは、スキンを前の画面の間に先読みします。

| 先読みするスキン | 読み込みを始める時点 | 先読みしない場合 |
|---|---|---|
| Result（通常プレイ） | スコアの確定時（判定確定後の保存完了、またはFinished/Failedへの遷移） | コースのステージ結果、Viewer、`--skip-result` |
| Select | Resultのスキン準備が終わった時点 | コースの途中のステージ結果（次の曲へ進む） |

upload済みの結果はwindow threadへの組み込みに数msかかるため、表示中の画面では保持し、
次の画面への入場時に組み込みます。入場時は次の条件をすべて満たすときだけ先読みを使い、
満たさなければ従来どおり入場時に読み込みます。

- 先読みした世代が最新で、スキン設定の変更や別の読み込みで置き換わっていない。
- 入場時点でdecode/uploadが終わっている。終わっていなければ待たずに読み直す。
- Selectでは、ロード時の値（プレイヤー統計、カーソル位置の譜面、スキン設定）が先読み時と同じ。
- 先読みのロード中とロード後に、他のLua VMが[メモリ上のスキンファイル](skin.md#メモリ上のスキンファイル)へ書いていない。

ランダム要素は画面への入場1回につき1回の選択のままです。ResultからPlayへ入った場合は、
読み込み中の先読みも破棄し、Play中に組み込みません。

## 選曲のDB処理

難易度表の保存はSelect中に同時1件のworkerへ渡します。開始済みのtransactionは
画面遷移後もworker上で完了させ、新しい保存と結果のUI反映は次のSelectまで保留します。
取得済みの表を待機させるchannelは2件に制限し、保存より取得が速い場合のメモリ増大を抑えます。
アカウント変更時の旧表削除は進行中の保存後に行い、旧世代の結果を画面へ反映しません。

一覧の読み取りにはworker専用のread-only DB接続を使います。
検索・並べ替え・譜面の取得元照合を終えた一覧をwindow threadへ返し、世代を確認して適用します。
同一フォルダ情報・クリア履歴のDB取得に失敗した場合は、毎フレーム再試行せず1秒空けます。

## 設定の保存

アプリ実行中の`profile.toml` / `config.toml`の書き込みは、1本のworkerが受け付け順に行います。
スキン履歴の多いprofileはTOML化に数msかかるため、window threadは設定を複製して渡すだけにします。
同じファイルへの未処理の保存は、最新の内容1件にまとめます。

- プレイ終了・クイックリトライ・詳細オプションを閉じたときは、保存を待たずに進みます。
  失敗はログに残し、次の保存で全体を書き直します。
- 失敗時に編集を戻す設定変更や、結果を表示する設定画面は、先行する保存の後に完了を待ちます。
- ファイルを読み直す処理（曲scan完了時のroot確認、スキン設定のリセット）と終了処理は、
  未処理の保存がすべて終わるまで待ちます。

## 描画時刻でのノーツ投影

ノーツ位置は最新のimmutableな描画用状態から、consumerのAudioClock時刻で計算します。
gameplayの公開周期やrendererとの位相差に座標更新周期を固定しません。
描画時刻の単調性はconsumer内で保持し、seek/retryの新しいgenerationでリセットします。
FPS制限、present mode、gameplay wake、判定・音声の処理はこの変更の対象外です。

自動テストは120/240FPS、5種類の公開位相、0/16/33/100/250msの描画停止を組み合わせ、
等速区間の座標と移動量を数式に照合します。さらに、公開データを受け取れないconsumer、
新たに可視範囲へ入るノーツ・Mine・LN、STOP、BPM/SCROLL/SPEED、CONSTANT、
PMS/retention、LN/CN/HCN状態、表示offsetの変更とclock resetを検証します。
既存のruntimeテストは、描画停止の有無で判定・replay・score・audio schedulingが
従来のsession advanceと一致することを引き続き確認します。

## 回帰テスト

SCROLLがすべて有限の正倍率なら、区間積分の逆変換でノーツ・LN・小節線等の可視候補を
絞ります。0・逆向き・非有限倍率では全候補を評価します。判定履歴の公開は同容量の
HashMapを再ハッシュせずコピーし、BGA選択は描画と動画更新で同じ種類別の時系列cacheを使います。

`cargo test -p bmz-player frame_runtime`で次を検証します。

- 120/240FPSの待機区間と短時間待機の上限
- FIFO / Mailbox / background / Unlimited / 他OSで短時間待機しないこと
- 即時描画を連続して要求しても周期が変わらないこと
- 16/33/100/250ms遅延から復帰しても極端な短間隔を連発しないこと
- FPS切替、通常のdeadline維持、wakeの統計、FPSカウンターの既存動作

gameplayの独立性は既存の`gameplay_runtime::tests`とworkspace testでも検証します。

## 計測・検証記録

過去の比較条件・実測値・テスト実行結果は
[2026-09-08からの作業記録](../notes/2026/2026-09-08-frame-pacing.md)を参照してください。
