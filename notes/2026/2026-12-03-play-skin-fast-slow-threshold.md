# プレイスキンのFAST/SLOW文字にms閾値を適用

WMII WIDEとECFNのEARLY/LATEはbeatorajaの判定条件 `1242/1243` を使う。BMZの閾値モードでPGREATのタイミング方向が残っても、従来の条件はPGREATを除外していた。

GenericThemeとModernChicはこの判定条件をボムにも使い、SocialSkinは判定画像とコンボにも使う。ModernChicのLuaにはこれらの条件を参照する演出処理もあるため、判定詳細オフセット `33` と対応する判定タイマーを持つdestinationの正の条件だけに閾値を反映する。仕様は[プレイスキンのFAST/SLOW文字表示](../../docs/skin.md#標準のfastslow文字表示)を参照。

## 導入済みスキンの確認

- Windowsの `data/skins` 40フォルダにあるLua、JSON、LR2 CSV、Qwilightの定義と部品3,393ファイルを調べた。1P・2P・3PのFAST/SLOW条件を、Luaの定数名とLR2の描画条件列も含めて確認した。
- スキン入口287件のうち267件をロードできた。標準設定、ECFNのEARLY/LATE、LR2の判定詳細、Qwilightのキーモードを含めた346設定で、合計2,076ケースのCPU描画リストを比較した。閾値を通過したPGREATで変わった204ケースはFAST/SLOW文字の追加だった。判定詳細の該当destinationを除いた描画リストはすべて一致した。
- WMII WIDE 7鍵とECFN WIDE 7鍵の両方でFAST/SLOW文字が追加された。閾値未満に相当する方向なしのPGREATとGREATでは描画リストが一致した。GenericThemeとModernChicのボム、SocialSkinの判定・コンボ、Luaからの共通option参照は従来の条件を使う。
- ロードできなかった20件は、Hub系の合成元不足・初期化エラーなど14件と、Result・Decide・Key Configの6件。これらはソースを確認した。比較には合成入力と仮テクスチャを使い、実プレイと全カスタマイズの組み合わせは未確認。

検証用のプローブと生ログは `.local/fast-slow-threshold-20261203/` に保存した。

## Rustの検証

Windowsで `cargo fmt --check`、workspaceの `check` とall-targets Clippy（`-D warnings`）を実行した。workspaceテストは、制限下でローカルHTTPがソケット権限エラーになったため、ローカル通信を許可して再実行し、6,414件成功、186件skipだった。
