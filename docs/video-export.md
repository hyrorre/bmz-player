# 動画出力

`export video`はPlayスキンへの入場から退場までを、実時間から独立してフレーム単位で生成します。入場演出、READY、演奏、終了演出、フェードアウトを含みます。決定画面・リザルト画面は含みません。

## 選曲画面から出力する

所持譜面を選び、「F1 → ツール → 動画出力」を開きます。
プロファイルや出力設定を選び、「動画出力を開始」を押します。出力先の初期値はデータフォルダ内の
`videos/{table} {title} {subtitle}.mp4` です。ファイル名を編集するか、「参照…」で保存先を選べます。
相対パスはデータフォルダ内の `videos` を基準にします。

「キーコンフィグ → 共通・選曲」の `EXPORT VIDEO` にキーを割り当てると、同じ設定で選択中の譜面を直接出力できます。
既定は未割り当てです。出力中も選曲と設定変更を続けられます。「出力キューに追加」またはショートカットで次の譜面を登録すると、登録時の譜面・出力設定で1件ずつ順番に処理します。
エラーが起きた場合も次の出力へ進みます。待機キューは本体の起動中だけ保持します。

現在の進捗と待機件数は動画出力パネルと画面左上に表示します。譜面ダウンロードと同じ `songlist.graph` の描画に対応する選曲スキンでは、出力中の譜面の曲バーにも進捗を表示します。
コマンドラインからの出力と同じく、下記のFFmpegが必要です。

## コマンドライン

```powershell
bmz-player export video "D:\BMS\song\chart.bms" -o "out.mp4"
bmz-player --profile default export video "chart.bms" -o "replay.mp4" --replay-slot 1
bmz-player export video "chart.bms" -o "out.mp4" --resolution 2560x1440 --fps 120
bmz-player export video "chart.bms" -o "out.mp4" --fps 60000/1001 --seed 42
bmz-player export video "chart.bms" -o "{table} {title} {subtitle}.mp4" --battle --metadata
bmz-player export video "chart.bms" -o "out.mp4" --codec h265 --encoder auto --bitrate 8000
```

## 必要環境

入力には`"D:/BMS/set.zip!/song/chart.bms"`のようなZIP / RAR / 7z内の譜面も指定できます。
音声・画像・動画BGAは書庫からメモリへ読み込み、ディスクへ展開せずに出力します。リプレイスロットの照合には
内部譜面のハッシュを使うため、同じ譜面を通常フォルダでプレイした記録も利用できます。

- ウィンドウや音声出力デバイスは不要です。wgpu対応GPUは必要です。
- 選択した映像エンコーダーと `aac` を使える外部FFmpegが必要です。PATHに置くか、`--ffmpeg "C:\tools\ffmpeg.exe"` で指定してください。開始前に設定した解像度とFPSで試験エンコードします。
- 出力先の親フォルダは事前に用意してください。生成中は同じフォルダの一時ディレクトリへ圧縮映像とステレオf32 PCM（約23MB/分）を保存します。正常終了・通常のエラーでは一時ファイルを削除します。プロセス強制終了時は`.bmz-export-*`が残る場合があります。

## オプション

配置・ゲージ・GAS・HSなどは[共通CLIオプション](cli-overrides.md)でも指定できます。

| オプション | 既定値・意味 |
|---|---|
| `-o` / `--output` | 出力先の `.mp4` です。CLIでは現在のフォルダの `{table} {title} {subtitle}.mp4` が既定 |
| `--profile ID` | 現在のprofileです。読み込みだけで、active_profileは変更しません |
| `--resolution WIDTHxHEIGHT` | `1920x1080`です。各辺2〜8192の偶数、GPUの上限以内 |
| `--fps N[/D]` | `60`です。1〜240fps、有理数指定可 |
| `--codec h264\|h265\|av1` | 映像コーデックです。既定は `h264`。`hevc` は `h265` と同義 |
| `--encoder MODE` | 既定は `auto`。`software`、`nvenc`、`qsv`、`amf`、`videotoolbox`、`vaapi` を選択可能 |
| `--bitrate KBPS` | 映像の目標ビットレートを1〜1,000,000 kbpsで指定します。省略時は選択エンコーダーの既定の画質またはビットレート設定 |
| `--replay-slot 1..4` | 未指定ならオートプレイです。現在のScoreKeyの保存スロットを使用 |
| `-B` / `--battle` | 5K・7K譜面をBATTLEスキンでオートプレイ出力します。リプレイスロットとの併用は不可 |
| `--seed N` | オートプレイのBMS分岐・配置の固定です。未指定なら生成して記録 |
| `--ffmpeg PATH` | `ffmpeg` |
| `--overwrite` | 既存の動画を上書きします。`--metadata` 指定時はメタデータも上書きします。 |
| `--metadata` | 動画と一緒に `.export.json` を保存します。既定はオフ |

ファイル名の `{table}` は難易度表の記号とレベル（例 `sl1`）、`{title}` は曲名、`{subtitle}` はサブタイトルに置換します。
選曲画面から出力すると、選択行の難易度表を使います。CLIでは有効な難易度表の順番に従って参照します。
対応する値が空欄なら省略し、ファイル名に使えない記号は置換します。

`auto` は動作するハードウェアエンコーダーを優先し、利用できなければ同じコーデックのソフトウェアエンコーダーを使います。
種類を明示した場合は、GPU・ドライバー・FFmpegがそのコーデックに対応していなければエラーを出します。
WindowsでPlay画面の描画にNVIDIAのDirectX 12デバイスを使い、H.264またはH.265を `auto` / `nvenc` で出力する場合、同じGPU上のテクスチャをNVENCへ渡します。CPU側には圧縮済みの映像データを取り出します。直結経路はBフレームを使いません。
AV1と直結できない環境では、CPUへ読み戻してFFmpegへ渡す経路を使います。出力中に直結経路が失敗した場合は、開始時に読み込んだプロファイル設定、リプレイ、譜面・配置を使って最初から出力し直します。
直結経路の終了通知や圧縮データの取得に失敗して安全に解放できないNVENCリソースは、その出力プロセスが終了するまで保持します。読み戻しで再試行するときは描画デバイスを作り直します。
読み戻し経路は2枚のバッファを交互に使い、前のフレームの読み戻しと次の描画を重ねます。2枚目を確保できない場合は、1枚でフレームごとに読み戻します。比較や動作確認で読み戻し経路を指定するには、出力プロセスの環境変数 `BMZ_VIDEO_EXPORT_DISABLE_DX12_NVENC=1` を設定します。

スキン、配置、ハイスピード、ゲージ、音量などはprofileから取得します。リプレイ時は保存された配置・分岐・入力・FREQを優先し、`--seed`は併用できません。記録時のFREQを譜面時計・音声の速度とピッチ・描画時刻・判定窓に適用します。FREQ記録のない旧リプレイは100%で出力します。再現に必要なBMS分岐記録が不足するリプレイはエラーにします。物理入力向けオフセットと自動入力補正は無効にし、ノーツの表示オフセットは保持します。

## 時刻・終了条件

- 入場を0秒とし、メディアは生成前に読み込み済みとします。実機のロード待ち時間は動画へ含めません。
- READYは`max(loadstart,0) + max(loadend,0)`ミリ秒後に始まり、さらに`max(playstart,0)`ミリ秒後が譜面時刻0です。
- `#STAGEFILE`がアニメーション画像の場合、READYはロード演出時間とその初回1周の長い方の後に始まり、
  `playstart`と初回1周の長い方だけ続きます。延長中は譜面を開始せず、READYで画像を先頭から再生し直します。
  BGA・BANNER・BACKBMPのアニメーションも実プレイと同じ規則です。詳細は[譜面の画像](chart-images.md)を参照してください。
- 通常のセッション終了条件を使用し、終了後は`finishmargin`とフルコンボ演出の残り時間の長い方を待ちます。
- フェードアウトは`fadeout`とtimer 2のアニメーション長の長い方です。両方0なら通常プレイと同じ500msです。FAILEDはtimer 3と`close`で退場します。
- 映像はフレーム番号から有理数で時刻を計算します。音声・判定は48kHzのサンプル時計で進み、映像FPSや処理待ちに依存しません。
- 退場時刻未満の映像フレームをすべて生成し、最後のフレーム境界まで音声を出力します。退場後の端数は無音です。映像との終端差は1音声サンプル未満です。
- PlayスキンのLua `customEvents`が描画中に要求した`audio_play` / `audio_loop` / `audio_stop`と`set_volume_*`も、通常プレイと同じく描画後に適用します。音声fileはその場でdecodeし、次のサンプルから鳴らします。音量の変更は書き出し中の設定だけに反映し、profileへは保存しません。
- BGAは対象時刻の表示画像が確定するまで待ちます。遅いGPUやエンコーダーでは生成時間が延び、フレームを捨てません。

## 成果物と保存

`out.mp4` は選択した映像コーデックと AAC（48kHz、ステレオ、320kbps）を含みます。既定の映像コーデックは H.264 です。H.264 をソフトウェアで出力する場合、ビットレート未指定時は CRF 18、プリセットは medium、ピクセル形式は yuv420p です。
`--metadata` を指定すると、`out.export.json` に実際の映像エンコーダーと転送経路（`dx12_nvenc` または `readback`）、譜面hash、seed・分岐、リプレイ、表示・音声設定、スキンパス、バージョン、フレーム数、音声サンプル数を保存します。IR認証設定は含めません。

library DBはメモリ内に作り、必要な既存score DBは読み取り専用で開きます。スコア・リプレイ・IRの保存処理やネットワーク取得は実行しません。IR / ライバルのオンライン目標は取得しません。

同じ入力・設定からの再現を目的とし、GPU・フォント・スキンの変更やエンコーダーバージョンをまたぐ画素 / ファイルの完全一致は保証しません。スキン自身が呼び出し回数に応じて状態を変えるLua callbackは、FPSによって演出が異なる場合があります。

FFmpegの入出力仕様: [rawvideo・MP4](https://ffmpeg.org/ffmpeg-formats.html)、[libx264・AAC](https://ffmpeg.org/ffmpeg-codecs.html)です。

## 開発時検証

```powershell
cargo test -p bmz-player video_export
cargo test -p bmz-video offline_selection
$env:BMZ_TEST_FFMPEG = 'C:\tools\ffmpeg.exe'
cargo test -p bmz-player generates_complete_mp4 -- --ignored --nocapture
```
