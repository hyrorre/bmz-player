# LR2 CSVの条件付き代入と描画順

[Issue #242](https://github.com/hyrorre/bmz-player/issues/242) の追加調査。
比較元は `2b9deb9e1`。仕様は[LR2の条件分岐](../../docs/skin.md#lr2の条件分岐)に記載した。

## 変換結果

Windowsで `data/skins` のAppleDoubleを除いた104定義と、Girlish Cafe for Ebの3定義を
既定設定で `load_lr2_csv_skin_value` に渡した。変更前後のJSONはオブジェクトのキー順を
無視し、配列の順序を保持して比較した。90定義は一致した。差があったのは
OVER ACTiVE DX+ の17定義で、画像の採番とdestinationの条件に限られた。
全107定義のdestination計4,533件は順序・キーフレームが一致し、既存の警告95件にも差はなかった。

- `setting/result_parts.csv` はコース時のCONTINUEまたは代替画像を24・25番に置く。
  ロード時にコース情報がない場合、以前は両方を登録して代替画像が26・27番になっていた。
  変更後は24・25番に代替画像だけを登録した。
- AC1Pの変換後の条件式を評価した。`CSV_AC/AC7left.csv` は292と293のそれぞれで982を有効にする。
  画像 `lr2-image-120` は以前は292だけで有効になり、変更後は293単独でも有効になった。
- `setting/yellow_gauge_setting.csv` は複数の分岐で978を有効にする。
  AC1Pの `lr2-gauge-217` は43と180の組み合わせに加え、43と181、43と182でも有効になった。
  43なしの181、290と43と182の組み合わせでは引き続き無効だった。
- `setting/play_skin_setting.csv` が0を代入する921・923・924などのDST条件は
  定数に展開される。スキン側のCSVは編集していない。

## 画面間の引き継ぎ

初回の全体テストで、RED_BELT Resultの24番が空になった。Decideがコース時だけ登録する
画像を、以前は通常用とコース用の両方を採番した結果として取得できていた。
同じテーマからの補完では、コース指定のないDecideが290に依存する場合に限り、
コース用の画像を別に解決して空き番号を埋める。通常の配置を上書きしないことと、
明示的な通常モードでは補わないことを外部素材不要のテストに追加した。

同じテストの3R Decideでは、ステージ画像の有無（191）が未取得だと
`decide_simple.csv` のCONTINUEがSelectから受け取った0・1番を参照できなくなった。
描画時条件のCONTINUEが参照する引き継ぎ素材は、新しい番号を消費せずに保持する。
別の有効なIMAGEが同じ番号を使う場合はそちらを優先する。

## 描画

[12月12日の比較](2026-12-12-lr2-csv-rendering.md)の修正後画像と、同じサンプル状態・時刻・
解像度で取得した今回のDX12オフスクリーン画像を比較した。OVER ACTiVE DX+、LR2 STANDARD、
RED_BELT、Girlish Cafe for Eb（Score GraphのOnとOff）、WMII FHDの6場面すべてで
RGBの差は0画素。上記の条件式の全組み合わせを描画したわけではない。
変換データ、画像、ログはローカルの `.local/issue242/` に置いた。

Girlish Cafe原版、LR2 beta3本体との比較、実ウィンドウでのプレイ、全カスタマイズは未確認。
