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
