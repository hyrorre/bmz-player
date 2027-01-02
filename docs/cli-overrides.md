# CLI起動時オプション

通常プレイ・オートプレイ・Viewer・動画出力で共通のプレイ設定を指定できます。
設定ファイルへの保存は行いません。未指定項目にはprofile設定を使います。

```powershell
bmz-player "chart.bms"
bmz-player --play "chart.bms" --window-mode windowed --window-size 1280x720 --arrange random --gauge hard --gas off
bmz-player "chart.bms" -a --window-mode borderless --gauge ex-hard --gas select-to-under --gas-bottom easy
bmz-player "chart.bms" -P --arrange mirror --hispeed 3
bmz-player "chart.bms" -P --mark-note on --judge-area on --show-ln-tail-cap on --green-number 273
bmz-player export video "chart.bms" -o out.mp4 --arrange random --gauge hard --gas best-clear --seed 42
bmz-player --play "chart.bms" --arrange random --arrange-2p mirror --double-option flip
bmz-player --boot-play-sample --local-battle --arrange random --arrange-2p mirror
bmz-player monitors list
bmz-player "chart.bms" --gauge hard --print-effective-options
```

## 書式

譜面パスを直接指定すると、[Viewer](viewer.md)で自動再生します。登録済みの譜面も対象です。
通常プレイの直接起動には `bmz-player --play "chart.bms"` を使います。これまでパスだけで
通常プレイを起動していたスクリプトには `--play` を追加してください。`-s`も使用できます。
`-P`はエディタ連携用の常駐Viewer、`-S`は常駐Viewerへの停止要求です。
競合する再生モードを指定した場合は、後から指定したモードを適用し、警告を表示します。

リプレイは `bmz-player "play.bmzreplay"` で再生できます。Windowsのエクスプローラーで
`.bmzreplay` を `bmz-player.exe` にドロップした場合も同じ動作です。拡張子の大小文字は問いません。
旧形式のファイルは `bmz-player --boot-replay-file "old.toml"` のように指定します。
どちらもライブラリに対象譜面が必要です。一度に指定できるリプレイは1件で、譜面、コース、
Viewer、オートプレイ、バトル、練習、スロット再生との併用はできません。

譜面パスには`"D:/BMS/set.zip!/song/chart.bms"`のようなZIP / RAR / 7z内の指定も使えます。
書庫部分だけを絶対パスへ解決し、`!/`以降で内部譜面を選択します。通常起動、Autoplay、Practice、
リプレイ、Viewer、動画出力、`--print-effective-options`で共通です。書庫ファイルだけを指定した場合は、
そのフォルダを`songs load` / `songs add`で登録して選曲する案内を表示します。

- `--gauge hard`と`--gauge=hard`の両方に対応します。選択値は大小文字を区別しません。
- 共通オプションと`--profile`はサブコマンドの前後どちらにも置けます。
- 同じ項目を重ねて指定したら後勝ちです。不明な値や範囲外はエラーです。
- プレイを伴わない`songs`・`table`などには指定できません。
- `--print-effective-options`は設定値と明示したCLI上書きをJSON表示して終了します。起動・動画生成はしません。リプレイ記録とコース制約の適用前の設定確認です。
- 動画のオートプレイ出力では、鍵数変換や BATTLE の適用後の入力レイアウトに対応する HS-FIX とレーン設定を表示します。
  LR2 の `#RANDOM` は再読み込み後の分岐で鍵数と BATTLE の可否を判定します。設定確認と動画出力で分岐を揃えるには、両方に同じ `--seed` を指定してください。

## 適用期間

| 対象 | PATHなし | PATHあり | Selectへ戻った後 |
|---|---|---|---|
| 画面設定 | 適用 | 適用 | 維持 |
| プレイ設定 | 警告して無視 | 指定譜面へ適用 | 破棄してprofile値へ戻す |

`--boot-play-sample`、`--boot-course`、`--boot-replay-file`、`--boot-course-replay`も再生対象の明示として扱います。
リトライとResultでは維持し、コースでは全ステージで維持します。Decideキャンセルやプレイ開始失敗でSelectへ戻った場合も破棄します。
Viewerの再生要求はプレイ設定を毎回置き換えます。停止・同じ要求の再開では維持します。
画面設定はそのプロセスで維持し、後のViewer要求で明示した画面設定だけ変更します。
Viewer IPCはv3です。更新前の常駐Viewerは終了してから新版を起動してください。

## 指定値

| オプション | 値 |
|---|---|
| `--window-mode` | `windowed` / `borderless` / `exclusive` |
| `--window-size` | `WIDTHxHEIGHT`です。物理ピクセル、各辺1〜16384です。実効モードがwindowedの場合のみ |
| `--monitor` | `primary`または`monitors list`の1列目のID全体を引用符で囲んで指定。一覧は「ID・解像度・表示名・primary」のタブ区切りです。Windowsではデバイスパスと座標、それ以外では「モニター名 [x, y]」です。従来の「モニター名 [x, y]」も受け付けます |
| `--arrange` / `--arrange-2p` | `off` / `mirror` / `random` / `r-random` / `s-random` / `spiral` / `h-random` / `all-scratch` / `random-ex` / `s-random-ex` / `f-random` / `mf-random` |
| `--double-option` | `off` / `flip` / `battle` / `battle-auto-scratch` |
| `--gauge` | `assist-easy` / `easy` / `normal` / `hard` / `ex-hard` / `hazard` |
| `--gas` | `off` / `continue` / `hard-to-groove` / `best-clear` / `select-to-under` |
| `--gas-bottom` | `assist-easy` / `easy` / `normal` |
| `--hispeed` | `0.01`〜`20.0`です。指定中はClassic・Floating無効の固定倍率 |
| `--green-number` | `1`〜`6000`の整数。その再生をFloatingで開始し、指定値を目標緑数字にします。`--hispeed`と併用した場合は後に指定した方を使います。 |
| `--hs-fix` | `off` / `start-bpm` / `min-bpm` / `max-bpm` / `main-bpm` |
| `--auto-scratch` | `on` / `off`です。onはスクラッチレーンを自動演奏し、スコア・リプレイ保存を無効化 |
| `--bga` | `on` / `auto` / `off` |
| `--guide-se` | `on` / `off` |
| `--show-invisible-notes` | `on` / `off`。その再生だけ不可視ノーツの枠を表示・非表示にします。未指定時はプロファイルの「不可視ノーツ表示」に従います。Viewer・リプレイ・動画出力でも使えます。 |
| `--mark-note` | `on` / `off`。判定済みノーツにマークを表示します。 |
| `--judge-area` | `on` / `off`。レーン上に各判定の時間幅を表示します。 |
| `--show-ln-tail-cap` | `on` / `off`。LN・HLNの終端キャップを切り替えます。CN・HCNや独立した終端を持つQwilightスキンでは、終端を常に描画します。 |
| `--seed` | 符号なし64bit整数です。P1は下位24bit、P2は次の24bit、BMS分岐seedは指定値 |

P1配置はP2にコピーしません。`-B`のG-BATTLEと`--double-option battle`は別の設定です。
`--local-battle`で[2人対戦](controls.md#local-battle)を選択して起動できます。
`bmz-player --local-battle "chart.bms"` で5Kまたは7Kの単曲を直接開始します。Viewer、通常プレイ指定（`--play`）、オートプレイ、練習、G-BATTLE、リプレイ、コースとは併用できません。
`--boot-play-sample --local-battle`で同梱7K譜面を直接開始できます。2Pの設定には[2P プロファイル](settings.md#local-battle)を使います。
`--arrange-2p`を指定すると、その演奏だけ2Pの配置を上書きします。2P設定の保存を有効にしていても、この上書きは保存しません。
GUESTの初期値には1PのCLI上書きを含めません。両者が同じ配置を選ぶと、S-RANDOM系の補正方式が異なる場合を除き、
2Pも1Pの配置seedを使います。
コースの必須制約は引き続き適用されます。
リプレイでも緑数字やノーツ・判定幅の表示を変更できます。表示オプションを省略するとプロファイルの設定を使います。配置・seed・ゲージ・GAS・AUTO SCRATCHの明示指定はエラーにします。
動画出力には画面設定を指定できません。解像度とFPSは`--resolution`・`--fps`で指定します。

## レンダリングバックエンド

ウィンドウ起動時に `--renderer auto` / `vulkan` / `metal` / `dx12` / `gl` を指定できます。
バックエンドの指定はその起動にだけ適用します。
`--renderer gl` で OpenGL の初期化に失敗した場合も、保存済み設定で OpenGL を選んだ場合と同じ順序でフォールバックを試します。
試行した候補と実際に選ばれた方式はセッションログに出力されます。
候補の順序と BMZ メニューからの変更手順は[映像設定](settings.md#映像)を参照してください。

## Windows release版のコンソール出力

GUI subsystemを維持し、Explorerやショートカットから起動したときにコンソールを作りません。
ターミナルから起動し、標準出力先が不足している場合だけ`AttachConsole(ATTACH_PARENT_PROCESS)`を試します。
継承済みのファイル・パイプ・NULへのリダイレクトは保持します。親にコンソールがなければ接続しません。ログ初期化後のファイル出力には影響しません。
ヘルプと引数解析より前に初期化するため、FFmpeg不足やオプション指定のエラーも表示できます。

GUIアプリの終了待ちはシェル側の挙動に従います。cmdで明示的に待つ場合は`start "" /b /wait bmz-player.exe ...`を使用できます。

検証用スクリプトは非表示のコンソールホストを使い、親への接続、片側だけのファイル出力、パイプ、PowerShell、cmd、コンソールなし起動を確認します。

```powershell
cargo build -p bmz-player --release
python scripts/test-windows-cli-console.py target/release/bmz-player.exe
```

参考: [AttachConsole](https://learn.microsoft.com/en-us/windows/console/attachconsole)、[GetStdHandle](https://learn.microsoft.com/en-us/windows/console/getstdhandle)です。
## macOS遅延検証

`--latency-stall-test`はウィンドウスレッドを約2秒ごとに100ms停止し、スコア・リプレイ・
IR保存と背景IR同期を無効にする明示的な試験フラグです。通常は無効です。
`BMZ_LATENCY_DIAGNOSTICS=1`で計測を有効にできます。
測定境界・設定・比較手順は[macOS遅延検証](macos-latency.md)を参照してください。

## Linux音声診断

`audio-probe auto|pipewire|pulse|alsa auto|FRAMES RATE SECONDS`は、設定・DB・ウィンドウを
作らず、無音の出力ストリームを3〜60秒開きます。`BMZ_LATENCY_DIAGNOSTICS=1`で既存の
`BMZ_LATENCY_JSON`分布を出力します。終了コードと`audio_open_failure`で初期化失敗を確認できます。
実コールバックサイズと要求値、API推定と物理測定は別です。
既存の`--latency-stall-test`もLinuxで利用できます。詳細は[Linux遅延検証](linux-latency.md)を参照してください。

`--latency-event-loop-probe`は11ms周期の人工通知を使い、winitの通知投入→処理時間を
共通JSONへ出します。物理キー入力・発音は測りません。`--latency-legacy-wayland-present`は
Waylandの描画直前通知を無効にした方式と比較します。両方とも明示指定時だけ有効で、
停滞試験と同じスコア/リプレイ/IR保存抑止が働きます。フラグを外せば通常動作へ戻ります。
