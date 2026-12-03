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

## レビュー修正後の再確認

閾値0のPGREATでは、誤差がちょうど0 µsならFAST/SLOW文字を消して数値ref `525` に0を残し、−1 µsと+1 µsならそれぞれFASTとSLOWを表示する。標準の判定詳細では、直接指定した `op` と `draw`、負のIDと名前の `!`、LR2の入れ子の `#ELSE` が同じ条件を評価する。回帰テストはこれらに加え、Luaの `option(1242)` が従来どおりPGREATで偽になることも確認する。

- 修正前の `2e16eadcd` と修正後を、同じ合成入力・仮テクスチャで比較した。全40フォルダ・定義と部品3,393ファイルを再走査し、287入口のうち267入口をロードした。Playでは245設定を各11ケース、その他の画面では101設定の初期状態の静止画像を照合し、合計346設定・2,796ケースを比較した。
- ゲージのアニメーションと時計を同じ値にそろえた。修正前の版を繰り返しても差が出たModernChic系、mz-select、simple-resultの94ケースは、検証用コピーでLuaの乱数シード・日時も固定して再比較し、すべて一致した。
- 修正前後で差が出た110ケースは、すべて閾値0・誤差0 µsのPGREATでのFAST/SLOW表示だった。他の描画命令は内容・順序とも一致した。WMII WIDE 7鍵とECFN WIDE 7鍵（ADFX02同梱版を含む）では、LATEの画像命令が各1件消えた。
- 残る20入口は両版で同じロードエラーになり、ソースを確認した。内訳はHub関連14件、Decide 2件、Key Config 1件、Result 3件。実ウィンドウでのプレイおよび全カスタマイズの組み合わせは未確認。

Windowsでfmt、workspaceのcheck・all-targets Clippy・テストを実行し、テストは6,415件成功、失敗0件、186件skip。翻訳テスト7件とマニュアルテスト9件も成功した。比較用の生ログは同じ検証ディレクトリに保存した。

## Rmz・改造LR2・Scratch／鍵盤別表示の追加検証

修正前の `88cba94bf` と同じ合成入力で比較した。導入済み40フォルダ・3,393ファイルを再走査し、全287入口のうち267入口をロードした。428設定・4,679ケースで、対象のFAST/SLOW文字・ms数値を除くCPU描画命令は内容・順序ともに一致した。残る20入口は両版で同じロードエラーだった。PlayはAuto・閾値0/17 ms・±1 µs・閾値直前/一致・誤差0のAUTOPLAYを含む14ケース、他の画面は初期状態の静止画像を比較した。

| 導入済みスキン | 描画が変わったケース | 確認した差分 |
| --- | ---: | --- |
| Rmz-skin | 108 | Defaultで閾値以上のPGREATに文字・msが出る。中央・左右とLua互換モードで確認。文字は±1 µsでも表示し、数値はスキン指定で整数0 msを隠す。Customは全描画命令が一致した |
| WMII_FHD_LR2 / WMIX_HD / REMI-S | 44 / 64 / 16 | ref 210の文字がGREATと同じ位置に出る。WMII WIDEのON-A・ON-Bでは該当するPGREATにつき文字画像1枚が増えた。Auto、閾値未満、文字OFFは従来どおり |
| mz-select antique | 2 | Scratch／鍵盤別表示で、閾値0・誤差0の通常プレイとAUTOPLAYから、それぞれScratchと鍵盤のSLOW画像が1枚ずつ消えた |

Rmzの左右ms用画像は、FAST用とSLOW用で反対符号の数字の行が透明になっている。導入済みの3種類のPNGで透明部分を確認した。比較には仮テクスチャを使い、乱数・時計は固定した。実ウィンドウでの目視と全カスタマイズの組み合わせは未確認。生ログは同じ検証ディレクトリの `follow-before-*` と `follow-final-*` に保存した。

Windowsで `cargo fmt --all --check`、workspaceのcheck・all-targets Clippy（`-D warnings`）が通った。workspaceテストは6,418件成功、失敗0件、186件skip。

## 2026-12-04　RmzのDefをスキン側へ移行

BMZの `0a8a4e8a8` とRmzの `cb08901` を基準に再比較した。更新版RmzはDefaultのPGREATで公開数値ref `19170` を読み、文字は方向、数値は方向と整数msで表示を決める。BMZのRmz専用の書き換えを削除した。Luaの数値だけを使う描画条件の推論では、評価中にoptionを読んだサンプルを採用しない。これにより、PGREATの分岐を持つ数値表示でAutoの非表示条件が残る。submoduleを使わない回帰テストでこの分岐を検証した。

- 導入済み40フォルダの287入口を走査した。267入口・488設定・5,519ケースでCPU描画命令の内容と順序が全件一致した。FAST/SLOW文字とms数値も比較に含めた。20入口は前後とも同じロードエラーだった。
- Rmzは4～9鍵の6入口で、中央・左右の文字とms表示、DefaultとCustom、LuaのAutoとCompatの全組み合わせ、および各入口の初期設定を比較した。計102設定・1,428ケースで一致した。誤差0、±1 µs、17 msの閾値直前と一致、PGREATのAuto、GREAT、POOR、AUTOPLAYを含む。生ログは `.local/fast-slow-threshold-20261203/migration-{before,final}.tsv`。
- Rmz側の `tests/fast_slow.lua` はLua 5.4で実行し、未定義refが0を返す場合を含めて4表示形式の実際のdraw関数を検証した。参照beatorajaのLuaJ単体では移行前後とも `play.lua:1976` でローカル変数上限に達し、スキン全体をロードできなかった。beatorajaの実画面とBMZの実ウィンドウでの目視は未実施。

Rmzは `4f3fe2b` に固定した。Windowsでfmt、workspace全体のcheck・all-targets Clippy・テストが通った。テストは6,418件成功、失敗0件、186件skip。

### レビュー後の整理

公開refになった19170の定数名を `SKIN_REF_BMZ_FAST_SLOW_1P` に、Scratch／鍵盤別やref 19170でも使う方向の関数を `DisplayJudgement::display_timing_sign` に改名した。数値だけの推論でoptionを読んだサンプルを採用しない規則は、描画条件だけでなくresult・IR・ranking・repairの推論にも適用されるため、`call_draw_with_numbers` にその旨を書いた。PR前に `bf3ba584b` のscopeを書き直し、`0a8a4e8a8` になった。Rmzの変更は hyrorre/Rmz-skin#1 でmainへマージした（`4f3fe2b` はmainから辿れる）。

Windowsでfmt、workspace全体のcheck・all-targets Clippy・テストが通った。テストは6,418件成功、失敗0件、186件skip。
