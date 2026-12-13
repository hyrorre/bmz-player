# Playの判定タイミング表示

## beatorajaとの比較

参照したbeatorajaは `83574048`。以下はソースコードの比較で、同一リプレイによる画面比較は未実施。

- `JudgeManager.java` の `recentJudges` はノーツ時刻から入力時刻を引いた値をミリ秒に直し、100件記録する。
  BMZの `HitErrorRing` は逆符号で記録する。描画側でだけ符号を変え、採点や保存は変更しない。
- `SkinTimingVisualizer.java` の背景は中央の1列を含めて `2 * judgeWidthMillis + 1` 列。
  BMZでは各列の範囲を矩形に変換し、現在の判定幅で色帯を描く。10msごとの目盛りも重ねる。
  極端な設定で描画量が増え続けるのを防ぐため、片側の目盛りが1,024本を超える場合は目盛りを省く。
- 古い順に位置を0〜99とし、履歴線の不透明度を `(位置 + 1) / 100` 倍にする。
  `drawDecay=1` のときは高さも `位置 / 100` 倍にして縦の中央に置く。
  範囲外の判定は描かず、残りの線の年齢は詰めない。
- `SkinHitErrorVisualizer.java` は横方向の符号が逆。Rmz-skinはこの別機能を使う。
  `play.lua` の `Hiterror Visualizer` をOnにすると、判定ランクに応じた背景画像に
  直近80件、±100ms、赤い指数移動平均線を重ねる。個別線の高さは一定。

## 検証

通常テストは `cargo test -p bmz-render --locked --lib timing_visualizer`。
初回判定前、非対称の判定幅、リングの折り返し、表示範囲、線の高さ・色・透明度、90度回転を確認する。

実スキンを `data/skins` に配置し、Windowsで以下を実行した。
`BMZ_TIMING_PREVIEW_DIR` を指定すると、合成判定を与えた後のPNGも保存できる。

```sh
cargo test -p bmz-player --locked --lib play_visualizers_follow_live_history -- --ignored --nocapture
```

| スキン | 設定 |
|---|---|
| Kaleid 7K | Judge History を On |
| simple-play 7K | Timingvisualizer を ON |
| k24m-wide 24K | FRAME と JUDGELINE |
| Rmz-skin 7K | Hiterror Visualizer を On |

1920×1080のGPUオフスクリーン描画で同一時刻の空履歴と80件の履歴を比較した。
合成スナップショットを使用し、実入力、実ウィンドウ、他OSの確認は行っていない。
