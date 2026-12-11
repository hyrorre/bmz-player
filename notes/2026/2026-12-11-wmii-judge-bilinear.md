# WMII の判定文字とコンボ数字の補間

WMII FHD の Lua 版と LR2 版の `default.png` は同一で、判定文字と数字の黒い輪郭の外に
アルファ 0 の白画素がある。従来の BMZ では RGBA を個別に線形補間していたため、
透明画素の白が黒い輪郭に混ざり、拡大・縮小時に明るい縁が見えた。

Lua / JSON の `judge.images` と `judge.numbers` に対し、`filter` が非0なら beatoraja の
`SkinObject` と `bilinear.frag`（`83574048`）に合わせて描画する。等倍では最近傍を使い、
拡大・縮小時は各近傍画素の RGB にアルファを掛けてから補間し、中心画素のアルファで合成する。

Windows の DX12 実ウィンドウで、WMII FHD WIDE 7K、判定素材 `default.png`、サイズ
`BIG(AC SCALE)`、1600×900 と同梱サンプル譜面を使い、オートプレイ中に前後を撮影した。
前後とも緑色の `GREAT 8` を選び、判定文字とコンボ数字の外周の白い縁が解消したことを
確認した。比較元のフレームは `.local/wmii-judge-live/before-600.png` と
`.local/wmii-judge-live/after-594.png` に保存した。

[スキン仕様](../../docs/skin.md)

## 2026-12-11 の追確認

Qwilight 本体では、判定文字の `JudgmentPaint.Paint` とコンボ数字の `Band` がともに
`PaintDrawing` を呼び、Win2D の `CanvasImageInterpolation.Linear` を指定する。
BMZ の Qwilight ローダーが生成する判定文字にも通常の線形サンプラーを使う。
[判定文字](https://github.com/thenist/Qwilight/blob/6d3887f6688a1f97c1fbe2bffd28feaedc9920b6/Qwilight/PaintComponent/JudgmentPaint.cs#L41)
· [コンボ数字](https://github.com/thenist/Qwilight/blob/6d3887f6688a1f97c1fbe2bffd28feaedc9920b6/Qwilight/System/DrawingSystem/DrawingSystem.cs#L733-L765)
· [Win2D の指定](https://github.com/thenist/Qwilight/blob/6d3887f6688a1f97c1fbe2bffd28feaedc9920b6/Qwilight/Utilities/PaintUtility.cs#L24-L30)

LR2 CSV の判定画像は、`DST_NOWJUDGE` / `DST_NOWCOMBO` のフィルターを OpenLR2 と同様に
通常の線形サンプラーへ渡す。beatoraja の専用シェーダーは Lua / JSON の判定部品に限定する。
専用シェーダーの対象外のブレンドは通常の線形補間へフォールバックし、回転画像は画面上の
拡縮後の寸法で等倍を判定する。
