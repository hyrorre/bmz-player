# 選曲の詳細オプションを宣言形式へ移行

- 本体比較元は `08730b6be`。スキン比較元は mz-select `5cf610e2`、Luxez-Flat `7f113ed4`。
- [Issue #160](https://github.com/hyrorre/bmz-player/issues/160) の可変枠、任意の選択枠、項目順を
  [宣言形式の詳細パネル](../../docs/select-detail-menu.md) に実装した。レイヤーは読み込み時に既存の
  destination へ展開する。選択は項目 ID で引き継ぎ、クリックの対象には画面に提示したスナップショットを使う。
- mz-select と Luxez-Flat は、既存画像由来の塗り・縁・ボタン・カーソルを各スキンの
  `default_detailoptions/detail-options.png` に定着させた。ECFN は既存配布物の素材を参照する
  Lua 2 ファイルの上書き差分で対応した。

## 比較条件

Windows のオフスクリーン GPU に旧版・新版のスキンを別々にインストールし、フレーム全体の RGBA を比較した。
解像度は 1920×1080、1280×720、2560×1080、3840×2160。日英の静止表示、移動、登場、退場を
各解像度で比較した。Luxez-Flat の実時間時計は比較時に同じ数字へ固定した。

```powershell
$env:BMZ_DETAIL_BASELINE = 'C:/path/to/unchanged/data/skins'
cargo test -p bmz-player --lib --locked detail_menu_reassembled_art_matches_original_rgba -- --ignored --nocapture
```

検証が読む比較元には、上記コミットの `mz-select` と `Luxez-Flat` を用意する。
解像度ごとに GPU とテクスチャを新規にインストールする。
比較はテストから与えたスナップショットを使う。実ウィンドウと実コントローラーの手動確認は別の検証範囲とする。

## 結果

両スキンの各20フレーム、計40フレームで差分は0ピクセルだった。
ECFN は別途導入したアセットで、全項目の表示、クリック、開閉、旧パネルへの復帰を含むテスト7件が通過した。

| スキン | 選曲スキン全体の destination 数（前 → 後） | デコード時間の中央値（各4回） | CPU 描画計画時間の中央値（各20条件） |
|---|---:|---:|---:|
| mz-select | 2,327 → 1,686 | 6.10 → 5.99 秒 | 8.41 → 6.97 ms |
| Luxez-Flat | 5,034 → 1,977 | 8.28 → 5.98 秒 | 44.42 → 18.94 ms |

デバッグ情報を省いたテストビルドで計測した。CPU 描画計画時間は各条件を12回実行した平均値を使った。
デコード時間は個々の計測でばらつきがあり、表示 FPS は実測していない。

## レビュー後の回帰検証

読み込みに失敗した詳細メニューの旧 Assist へのフォールバック、文字揃え後の
ヒット領域とクリップ、座標を省略した行の原点、導入済み v1 パーツと v2 の優先順位、
固定文字列や式を持つ文字への `bind` を修正し、回帰テストを追加した。

レビュー修正前の PR 本体 `a4cd717a6` と、その時点の mz-select `040d559`・
Luxez-Flat `1aa36f8` を基準にした。前述のオフスクリーン GPU テストを
修正前後で実行し、各実行の現行側の RGBA を `BMZ_DETAIL_CAPTURE_DIR` に出力した。
修正前側は `BMZ_DETAIL_CANDIDATE_SKINS` に当時のスキンを指定した。
同名のフレーム全体をバイト単位で比較することで、画像合成前のレガシー版との
比較に加え、レビュー修正の直前と直後の描画も確認した。

4 解像度の各5条件で、mz-select と Luxez-Flat の各20フレーム、
計40フレーム（562,176,000 RGBA バイト）が修正前後で完全に一致した。
レガシー版との比較でも40フレームすべてで差分は0ピクセルだった。
詳細オプションの通常テスト63件、導入済み ECFN アセットを使う詳細オプション7件と拡張の独立性1件が通過した。
Windows で `cargo fmt --all --check`、workspace 全体の `cargo check`、
全ターゲットの Clippy（`-D warnings`）、workspace 全体の `cargo test --no-fail-fast` も通過した。

## 再レビュー後の回帰検証

空または空欄だけの画像セットで旧 Assist に戻ること、選曲時の STAGEFILE・BACKBMP・BANNER の描画、
クリック可能な文字の退場中の描画とクリック無効化、v1・v2 をどちらから読み込んでも
同じ種類・ID の画像や文字定義は v2 が優先されることをテストした。

再レビュー時の本体 `b2085c11`、mz-select `867d88d`、Luxez-Flat `0d0cbea` の GPU 出力を基準にした。
4 解像度で静止（日本語・英語）、スクロール、登場、退場を比較し、各スキン20フレーム、
計40フレームの RGBA 562,176,000 バイトが完全に一致した。レガシー版との比較でも40フレームすべてで差分は0ピクセルだった。
詳細オプションの通常テスト65件と、導入済み ECFN アセットを使うテスト8件が通過した。
Windows の `cargo fmt --all --check`、workspace 全体の `cargo check`、
全ターゲットの Clippy（`-D warnings`）、workspace 全体の `cargo test --no-fail-fast` も通過した。
