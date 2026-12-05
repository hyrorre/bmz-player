# WMII FHD 261204版のリザルトパネル互換修正

調査時のBMZ Playerは `5a0cd8cd4`。Windows上の `WMII_FHD_result_oraja_bmz_261204.zip` と、インストール済みの `result.luaskin`、`resultMain.lua`、`resultExpand.lua` は一致した。

- WMIIは描画時に `option(51)` が偽なら `Expand_op` をGRAPHへ変更する。Autoの推論もIR無効の状態を試すため、推論後に初期値を読み取るとIR設定がGRAPHになっていた。初期値はLuaの読込直後に記録し、パネルを書き換える描画条件はLuaで実行する。
- IRボタンはクリック時の `option(51)` を読むため、Luaの `act` として実行される。コールバックのスコープが `Expand_op` を復元する前に、変更先をBMZのリザルト切替イベントとして渡す。
- テストの読込状態と描画状態の双方にIRの利用可否を渡す。261204版が読まなくなった `config_sys.json` と `config_player.json` の依存は、専用の[仮想ファイルテスト](../../crates/bmz-skin/src/tests/cases_02.rs)で扱う。

[リザルトパネルの回帰テスト](../../crates/bmz-player/src/skin_loader/tests/lua/result_panels.rs)は、外部素材に依存しないLuaとインストール済みスキンを使用する。AutoとCompatの双方で、IR初期表示、GRAPHとIRのボタン切替、IR無効時のGRAPH表示とIRボタンの非表示を確認する。実ウィンドウ、ライブIRは検証範囲外。

ローカルHTTPの待受を許可した環境で `cargo test --workspace --locked --offline --no-fail-fast` が成功した。`bmz-player` は3715件、`bmz-skin` は443件が成功し、失敗はどちらも0件だった。

[スキン互換性](../../docs/skin-compatibility.md)に、リザルトパネルの現在の扱いを記載した。

## 追記（2026-12-05）: 入力待機中のE2

`f206107d4` までの未pushコミットのレビューで、入力待機中にE2を押すと1フレームだけ反対のパネルが表示されることを確認した。

- BMZは `result_input_ready()` が偽の間、E2のパネル切替を受け付けない。WMIIの `input_handler` は入力待機を確認せず、押下ごとに `Expand_op` を反転する。
- 修正前は、BMZがE2を受け付けたフレームに限って、`result_panel_toggled_by_e2` を条件にWMII側の反転を戻していた。受け付けない押下では反転がそのフレームの描画条件に残り、次のフレームでBMZのパネルに戻っていた。
- E2の切替はBMZのパネル値だけで決める。数値コールバックがE2の押下を読んだあとにパネルを反対側へ変えた場合は、受け付けたかどうかに関係なく戻す。押下の記録は維持する。フラグは不要になったため削除した。
- 回帰テストに、入力待機中の押下と、BMZの切替が先のフレームに入り、WMIIが次のフレームで押下を読む場合を追加した。押下の観測を無効にした状態では、入力待機中の押下でGRAPHが表示され、テストが失敗することを確認した。
