# 24K・48KとMIDI入力の互換性調査と検証

2026-12-13。公開 `main` の `e2372607c` から、BMSONのランク修正（`4eac5918a`）、MIDI（`c5d8e4a22`）、譜面・ゲームプレイ（`935e48aa0`）、スキン・画面操作の順に実装した。
利用方法は[操作](../../docs/controls.md)、[設定](../../docs/settings.md)、[判定](../../docs/rule.md)、[スキン](../../docs/skin.md)を参照。

## 比較した実装

| 系統 | 配列と参照版 | 入力 | 判定窓 | ゲージ |
| --- | --- | --- | --- | --- |
| beatoraja | [5ab208b6](https://github.com/exch-bms2/beatoraja/blob/5ab208b606b91c56a01ea8f3a7ef608342db1af8/src/bms/player/beatoraja/PlayModeConfig.java) | [MIDI](https://github.com/exch-bms2/beatoraja/blob/5ab208b606b91c56a01ea8f3a7ef608342db1af8/src/bms/player/beatoraja/input/midi/MidiInputProcessor.java) | [判定](https://github.com/exch-bms2/beatoraja/blob/5ab208b606b91c56a01ea8f3a7ef608342db1af8/src/bms/player/beatoraja/play/JudgeProperty.java) | [ゲージ](https://github.com/exch-bms2/beatoraja/blob/5ab208b606b91c56a01ea8f3a7ef608342db1af8/src/bms/player/beatoraja/play/GrooveGauge.java) |
| LR2oraja | [c1c8e4e0](https://github.com/wcko87/lr2oraja/blob/c1c8e4e0148abd318a9375de1631227cc383d0e4/src/bms/player/beatoraja/PlayModeConfig.java) | [MIDI](https://github.com/wcko87/lr2oraja/blob/c1c8e4e0148abd318a9375de1631227cc383d0e4/src/bms/player/beatoraja/input/MidiInputProcessor.java) | [判定](https://github.com/wcko87/lr2oraja/blob/c1c8e4e0148abd318a9375de1631227cc383d0e4/src/bms/player/beatoraja/play/JudgeProperty.java) | [ゲージ](https://github.com/wcko87/lr2oraja/blob/c1c8e4e0148abd318a9375de1631227cc383d0e4/src/bms/player/beatoraja/play/GrooveGauge.java) |
| LR2orajaED | [30a26928](https://github.com/seraxis/lr2oraja-endlessdream/blob/30a26928c8b0487152eceafbe2332b4fb7e65a91/core/src/bms/player/beatoraja/PlayModeConfig.java) | [MIDI](https://github.com/seraxis/lr2oraja-endlessdream/blob/30a26928c8b0487152eceafbe2332b4fb7e65a91/core/src/bms/player/beatoraja/input/MidiInputProcessor.java) | [判定](https://github.com/seraxis/lr2oraja-endlessdream/blob/30a26928c8b0487152eceafbe2332b4fb7e65a91/core/src/bms/player/beatoraja/play/JudgeProperty.java) | [ゲージ](https://github.com/seraxis/lr2oraja-endlessdream/blob/30a26928c8b0487152eceafbe2332b4fb7e65a91/core/src/bms/player/beatoraja/play/GrooveGauge.java) |
| LR2orajaED-rian | [264f31b4](https://github.com/rian-eimu/lr2oraja-endlessdream/blob/264f31b4837094e07c248bb707f034f0729fcf76/core/src/bms/player/beatoraja/PlayModeConfig.java) | [MIDI](https://github.com/rian-eimu/lr2oraja-endlessdream/blob/264f31b4837094e07c248bb707f034f0729fcf76/core/src/bms/player/beatoraja/input/MidiInputProcessor.java) | [判定](https://github.com/rian-eimu/lr2oraja-endlessdream/blob/264f31b4837094e07c248bb707f034f0729fcf76/core/src/bms/player/beatoraja/play/JudgeProperty.java) | [ゲージ](https://github.com/rian-eimu/lr2oraja-endlessdream/blob/264f31b4837094e07c248bb707f034f0729fcf76/core/src/bms/player/beatoraja/play/GrooveGauge.java) |

- [jbms-parserのBMSONDecoder](https://github.com/exch-bms2/jbms-parser/blob/9c99046682a70bb8cb60c9fb7b7201beb88c4e3b/src/bms/model/BMSONDecoder.java#L87-L96) に合わせ、`judge_rank` の整数値0〜4はBMSランク、5以上は百分率として扱う。旧BMZリプレイは記録時の倍率を維持した。
- ホイールの上下は同じ位置の独立した2レーン。通常の鍵盤と同じ判定を使う。AUTO SCRATCHや一部の配置オプションでの扱いは判定と分けた。
- beatorajaはKEYBOARD、LR2oraja系はLR2、ED-rianのDXはIIDXを採用。ソースにある定数と実際に選ばれるルールを区別した。
- 既存16レーンのIDを維持し、追加分のスキンrefを別の範囲に割り当てた。任意の24鍵の置換は24bitのseedだけで表現できないため、配置そのものを保存する経路を設けた。
- MIDIは全モードで既存のキーボードやゲームパッドと併用できる。機器の選択とチャンネルはプロファイルに保存し、IRには機器種別だけを渡す。Web側を先に更新する。

## 実譜面と判定

登録済みの読み込み失敗BMSONのうち、対象の100ファイルをすべて読み込んだ。
beatoraja 0.8.9同梱のjbms-parserと原本のSHA-256、各設定での譜面別・レーン別のヘッド数と採点数を照合した。
重複を除いた採点数の合計を示す。

| モード | ファイル | SHA-256別 | LN | CN | HCN |
| --- | ---: | ---: | ---: | ---: | ---: |
| 24K | 62 | 61 | 22,504 | 23,249 | 23,249 |
| 48K | 38 | 38 | 19,042 | 19,706 | 19,706 |

全100ファイル × 3種のLN設定 × 3ルールの計900回でゲームセッションを自動進行させた。
すべてで判定済みノート数が採点数と一致し、EXスコアは満点だった。音声出力や動画の負荷はこの試験に含まない。
通常ファイル、ZIP、7zの失敗記録と再登録は別途テストした。

4系統の `JudgeProperty` をJavaで実行し、判定倍率5〜200%の19通りについて、通常・終端の早側と遅側を全対象レーンで比較した。
beatoraja、各LR2、ED-rianのIIDXを合わせた133,380個の境界値が一致した。
ゲージはbeatorajaとED-rianの `GaugeProperty`、`GrooveGauge` の更新部分とTOTAL計算を切り出し、ノート数とTOTALを渡す比較用コードで実行した。
24Kと48K、3ルール、9ゲージ、18〜4,000ノートの12条件、TOTAL 75 / 100 / 150%で、PG・GR・GD・BD・PR・空PRを順に25回繰り返した。
ボーダーが一致し、初期値を含む293,544点で差の絶対値は最大0.000013未満。各ゲーム本体を操作した比較ではない。

## MIDI

- 旧ED-rian（pre0.5.0rian）の受信処理に合成メッセージを入れ、全チャンネル・全ノートの押下と解放、velocity 0、Pitch Bendの中立帯・直接反転とCC無視を照合した。
- BMZで全10モードの合成MIDI、キー設定、スコア・リプレイの保存と再採点、旧16要素の配置、切断・フォーカス・再設定をテストした。
- Windowsで入力ポートを2件列挙。仮想MIDIポートのチャンネル16で送受信し、4回の予熱後、128回の押下を計測した。送信直前から受信コールバックでの時刻取得まで中央値162 µs、p95は202 µs、最大235 µs。テストで入力キューを取り出すまで中央値189 µs、p95は238 µs、最大268 µsだった。
- 48〜95、97、99と正のPitch Bendの計51入力を保持した。方向反転時に解放が先に届き、保持中の再接続後に再度押下できた。解放後に保持は0件、キューのあふれも0件だった。物理鍵盤の走査、USB、音声や画面に出るまでの遅延は含まない。

さらに、仮想ポートからチャンネル16に限定してNote On / OffとPitch Bendを送り、Windows上のBMZ本体で以下の無音譜面を演奏した。
24K / 48Kは初期配列、既存8モードは各モードで「デフォルトに戻す」と同じ処理を使った。
リザルト到達、スコアDBの `device_type=midi`・`autoplay=0`・BP 0、全イベントの入力元、レーンの網羅、押下・解放の対応を確認した。
各スロット1を `-r1` で再生してリザルトに到達し、履歴が増えないことも確認した。

| モード | 操作レーン | 保存イベント | EXスコア / 満点 |
| --- | ---: | ---: | ---: |
| 4K | 4 | 16 | 16 / 16 |
| 5K | 6 | 24 | 24 / 24 |
| 6K | 6 | 24 | 24 / 24 |
| 7K | 8 | 32 | 32 / 32 |
| 8K | 8 | 32 | 32 / 32 |
| 9K | 9 | 36 | 36 / 36 |
| 10K | 12 | 48 | 48 / 48 |
| 14K | 16 | 64 | 64 / 64 |
| 24K | 26 | 72 | 82 / 82 |
| 48K | 52 | 144 | 164 / 164 |

48Kの別試行では2PのDとホイールを入力してもリザルトを退出せず、2PのD♯を保持すると同じseed、次にC♯を保持すると新しいseedで再試行した。
3回とも正規配置、EX 164、BP 0。実際のRANDOM置換の再現は別途自動テストで確認した。

## 描画と再生

BMZ標準 `play24.json`、`play48.json`、`battle24.json` と、手元のbeatoraja標準 `play24.json`、`play24double.json`、`play24.luaskin` を変更せずにGPUのオフスクリーン描画で確認した。
各レーンの通常ノート、ビーム、HCN、判定、LIFT、カバーで画素が変化した。BATTLEでは左右に異なる判定とコンボを表示した。
外部素材がそろった環境では `cargo test --locked -p bmz-player --lib skin_loader::tests::keyboard -- --include-ignored --test-threads=1` で実行できる。

無音の検証用BMSONを使い、Windowsの実ウィンドウで24K・48K・24K BATTLEの自動演奏からResultまで、Viewerの3パターン、48KのPractice設定を確認した。
動画出力は各モードで1280×720、H.264、30 fps、434フレームとAACのストリームを確認した。

## 既存モードの負荷

基準はMIDI追加前の `4eac5918a`、比較対象はスキン対応後のreleaseビルド。両方に同じ計測用モード選択を使った。
初回のCPU計測で約3 µsの増加を確認したため、Luaを使わない場合の状態の複製を省き、キー履歴をフレーム間で共有して参照時に経過時間を計算した。

`play_plan_profile` のCPU時間。標準スキン、各レーンに同数の単ノート、300フレームの予熱後に8,000フレームを各4回。各実行の平均値の中央値。新旧で描画コマンド数は一致した。

| モード | 1レーンあたり | 変更前 µs | 変更後 µs | コマンド数 |
| --- | ---: | ---: | ---: | ---: |
| 7K | 1 | 29.82 | 27.44 | 116 |
| 7K | 8 | 32.59 | 30.44 | 172 |
| 7K | 32 | 40.79 | 38.47 | 364 |
| 14K | 1 | 32.18 | 30.64 | 132 |
| 14K | 8 | 37.76 | 36.01 | 244 |
| 14K | 32 | 58.47 | 59.97 | 628 |

14Kの32個は各実行の平均が変更前53.9〜64.3 µs、変更後53.1〜62.8 µsとばらついた。
この条件だけ30,000フレームを各8回追加し、平均値の中央値は57.24→52.09 µs、各回のp95の中央値は89.5→82 µsだった。

実ウィンドウはWindows、GeForce RTX 5090、DX12、1280×720、Immediate、フレーム上限なし、標準スキン。
BPM 150、片側640ヘッド、9個に1個はCNの自動演奏を使用した。変更前をA、変更後をBとしてABBA・BAABの順で各4回実行した。
各7,200フレームのうち最初の2,400を省いた。FPSは120フレームごとのログの時刻差、各処理時間は同区間の平均から求めた。表は4回の中央値。

| モード | FPS | 描画計画 µs | surface取得 µs | present µs | 再描画全体 µs |
| --- | ---: | ---: | ---: | ---: | ---: |
| 7K | 2,459 → 2,474 | 45.91 → 44.19 | 8.59 → 8.26 | 93.59 → 93.66 | 356.84 → 353.91 |
| 14K | 2,416 → 2,407 | 47.45 → 45.80 | 7.56 → 8.23 | 94.10 → 94.51 | 362.40 → 363.71 |

FPSの差は1%未満で、実行間のばらつきの範囲に収まった。モニターの表示更新数や他のスキンでの速度を示す値ではない。
比較用コード・ログ・譜面別集計・画像は検証用worktreeの `.local/` 以下にあり、共有しない。
物理MIDI鍵盤の手動演奏、音の聴取、本番IR送受信、macOS・Linuxでの実動作は未確認。

## 2026-12-13 のリベース

`main` の `1e8b9cd54` に #252、#253、#254 を順に積み直した。#251 のランク修正は `main` 側を使用した。
MIDI 設定の同期と IR 認証を維持し、24K・48K を BMSON の直接音声取り込みと G-BATTLE の判定列に統合した。
先行ビルドで移行48を適用したライブラリは、移行49で音声IDの上限警告が残る譜面を再解析する。

Windows で fmt、workspace check、全ターゲットの Clippy、workspace test（6,869 件成功、失敗 0 件、206 件除外）が通過。
IR Web の整形・型検査・IR・翻訳テストと、BMZ 標準3種・beatoraja 参照3種のオフスクリーン描画も通過した。

## MIDI の機器設定と画面の整理

MIDI の有効化・入力ポート・チャンネルを本体共通に変更した。モードごとのキー割り当てはプロファイルに保存する。
BMZ メニューでは3種の入力を一行にまとめ、MIDI のポート・チャンネル・再接続をページ下部に移した。
選曲画面の「入力」でも同じ本体設定を編集できる。未マージのプロファイル形式からの自動移行は組み込んでいない。

Windows の bmz-player テストは4,049件成功、失敗0件、144件除外。
確認用ウィンドウで MIDI の有効化と入力ポートの表示を確認し、有効化が確認用の本体設定に保存されたことを確認した。
