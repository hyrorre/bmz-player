# Kaleidの24K・48Kプレイスキン

## 条件

Windowsでmainの `8aa901942` とKaleid対応の `039a37aef` を比較した。
提供されたKaleidのLuaと画像をそのまま使い、合成したPlayスナップショットを
1920×1080でGPUオフスクリーン描画した。

| スキン | レーン数 | 配置の組み合わせ |
|---|---:|---|
| play24.luaskin（type 16） | 26 | Piano / Separate × 情報欄の左右 × ホイールの左右 |
| play48.luaskin（type 17） | 52 | Piano / Separate × 1Pホイールの左右 × 2Pホイールの左右 |

## 結果

- 両コミットで各8配置、計16配置を読み込めた。各レーンに通常ノーツ、地雷、LN / CN / HCN、
  KEYON、HOLD、判定を個別に与え、描画命令の増加を確認した。
- main単体ではPianoの同時押しで黒鍵ノーツの一部が白鍵に隠れた。
  Kaleid対応版は `drawOrder` に従って黒鍵を前面に描いた。
  48K Separateで判定文字と4桁コンボの間隔も比較し、対応版で重なりが解消した。
- 実譜面の通しプレイ、MIDI実機、他OS、KaleidBeat本体との同条件比較は未確認。
  Kaleidに24K BATTLE専用定義はない。

## 回帰テスト

`data/skins/Kaleid` に両スキンを配置して以下を実行する。

```sh
cargo test -p bmz-player --locked --lib kaleid_keyboard_layouts -- --ignored
```

テストはGPUを使わず、全16配置のレーン座標、重なり順、ホイール、KEYON / HOLD / BOMBの
タイマー対応と、各レーンに通常ノーツを追加した際の描画命令を確認する。

## 判定タイミング表示（24K・48K検証時点）

PlayのJudge Historyは上下で別の定義を使う。下段の `judgegraph` はプレイ中の判定集計を参照する。
上段の `timingvisualizer` は `result_timing_points` を参照し、Playでは空のため色帯も履歴線も出ない。
beatorajaの `SkinTimingVisualizer.prepare` はプレイ中に `JudgeManager` の直近の判定履歴を読む。
BMZでも `HitErrorRing` に直近100件を保持しているが、上段には接続していない。
これは鍵盤数によらない制限で、後続の[判定タイミング表示の修正](../../docs/skin.md#playの判定タイミング表示)で解消した。
