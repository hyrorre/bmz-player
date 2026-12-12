# LR2 CSVの合成と鍵数分岐の確認

[Issue #242](https://github.com/hyrorre/bmz-player/issues/242) の調査。比較元は `8f49cdfdd`。
[スキン仕様](../../docs/skin.md) に合成式と条件を、[互換性一覧](../../docs/skin-compatibility.md) に対象を記載した。

## 参照した実装と測定

OpenLR2 の `LR2_skindraw.cpp` は区間の開始行から合成指定を選び、画像と文字の両方で
`SetDrawBlendMode(blend, a)` と `SetDrawBright(r, g, b)` を呼ぶ。
同梱の DxLib を使い、Windows の Direct3D 9 / 9Ex で各番号を直接指定して描画し、`GetPixel` で読み戻した。
素材 RGB は (64,120,160)、背景は (160,120,80)。以下は素材 alpha 128、DST alpha 255、白色指定の結果。

| blend | 描画後の RGB |
| --- | --- |
| 0 / 1 | 112,120,120 |
| 2 / 5 | 192,180,160 |
| 3 | 128,60,0 |
| 4 | 40,56,50 |
| 9 | 24,64,110 |
| 10 | 176,128,88 |
| 11 | 100,88,65 |

5 は内部名が SUB2 だが、番号を直接渡すと 2 と同じ加算になった。
10 は素材色の反転後に色指定を反映する。11 は DST alpha を 127 にすると (130,104,72) になった。
[GPUテスト](../../crates/bmz-render/src/renderer/tests/cases_05.rs) で BMZ の DX12 出力と比較し、
各色の差が1階調以内に収まることを確認した。LR2 beta3 本体での測定は未実施。

## 実スキンでの確認

`data/skins` の AppleDouble ファイルを除く 104 定義（Play 68）を既定のスキン設定で変換した。
修正前後で source 数、destination 数、合成指定別の件数、警告数は一致した。
LITONE5 の AC9 や一部の KeyConfig / SkinSelect には従来から未解決の include がある。
この比較は全画面の描画や全カスタマイズの確認を含まない。

Windows の BMZ でスキンを読み込み、同じ時刻・同じサンプル状態を DX12 のオフスクリーンに描いた。
比較は 960×720、WMII のみ 1280×720。差分は RGB のどれかが変わった画素数。

| スキンと条件 | 差分 | 確認内容 |
| --- | ---: | --- |
| OVER ACTiVE DX+ AC1P、1,750 ms、進捗56% | 4,464 | ロード表示の画像・数字が10で反転し、進捗バーの9と重なる |
| RED_BELT Result、2,500 ms、ANOTHER | 366,490 | 背景の11が通常合成からalpha付き乗算になる |
| Girlish Cafe for Eb v1.1.7、4,800 ms、Score Graph On | 1,816 | ターゲット名の5で文字が明るくなる |
| 同 Off、第3鍵の押下から30 ms | 2,170 | 画面下のカップケーキ周辺の発光が変化する |
| LR2 STANDARD 7鍵、1,150 ms | 0 | 別途、曲名の最終描画命令が1,299 msで加算、1,300 msで通常合成となることを確認 |
| WMII FHD AC、4,800 ms | 0 | ボムと判定を含む場面が一致 |

LR2 STANDARD、OVER ACTiVE DX+、WMII FHD、WMIX HD では、timer 53 / 73 / 103 / 140 の
加算画像を個別に取り出し、背景 RGB (70,96,132) に合成した。31定義中、指定条件で描画された21件は
修正前後とも暗くなった画素が0だった。残り10件は描画されず比較対象外。
Girlish Cafe の原版 Ver.2014_05_10 は入手できていない。派生版の結果から原版の黒表示の原因は断定できない。

## 条件分岐

- Girlish Cafe for Eb の同じ7鍵用エントリを使い、5鍵で鍵数表示の切り出し位置が x=413、
  7鍵で x=444 となることと、ノーツ定義がそれぞれ5鍵＋皿、7鍵＋皿になることを確認した。
  Score Graph の Off / On で destination は218 / 224件。option 39 をそのまま使った。
- 4鍵・6鍵で全条件を無効にすると、このスキンのノーツ定義が空になった。
  LR2 に対応する鍵数がない場合は従来のスキン種別による読み込みを維持した。
- OVER ACTiVE DX+ の AC1P / ACEX / ACW1P / CS1P / CSW1P は5鍵と7鍵、Score Graph の Off と On の
  計20通りで変換し、警告は0件。鍵数による `#SCRATCHSIDE` の入力・リプレイへの反映は今回の対象外。
- OpenLR2 の `LR2_skinload.cpp` では `#SETOPTION` は0以外で有効になる。
  BMZ では既存の負号による条件反転や拡張 ID を維持し、整数として表現できない条件は不成立とした。

スキン本体、比較画像と調査用プログラムはローカルの `.local/issue242/` 等に置き、Git 管理に含めていない。
