# WMII FHD 261204版のリザルトパネル互換修正

調査時のBMZ Playerは `5a0cd8cd4`。Windows上の `WMII_FHD_result_oraja_bmz_261204.zip` と、インストール済みの `result.luaskin`、`resultMain.lua`、`resultExpand.lua` は一致した。

- WMIIは描画時に `option(51)` が偽なら `Expand_op` をGRAPHへ変更する。Autoの推論もIR無効の状態を試すため、推論後に初期値を読み取るとIR設定がGRAPHになっていた。初期値はLuaの読込直後に記録し、パネルを書き換える描画条件はLuaで実行する。
- IRボタンはクリック時の `option(51)` を読むため、Luaの `act` として実行される。コールバックのスコープが `Expand_op` を復元する前に、変更先をBMZのリザルト切替イベントとして渡す。
- テストの読込状態と描画状態の双方にIRの利用可否を渡す。261204版が読まなくなった `config_sys.json` と `config_player.json` の依存は、専用の[仮想ファイルテスト](../../crates/bmz-skin/src/tests/cases_02.rs)で扱う。

[リザルトパネルの回帰テスト](../../crates/bmz-player/src/skin_loader/tests/lua/result_panels.rs)は、外部素材に依存しないLuaとインストール済みスキンを使用する。AutoとCompatの双方で、IR初期表示、GRAPHとIRのボタン切替、IR無効時のGRAPH表示とIRボタンの非表示を確認する。実ウィンドウ、ライブIRは検証範囲外。

ローカルHTTPの待受を許可した環境で `cargo test --workspace --locked --offline --no-fail-fast` が成功した。`bmz-player` は3715件、`bmz-skin` は443件が成功し、失敗はどちらも0件だった。

[スキン互換性](../../docs/skin-compatibility.md)に、リザルトパネルの現在の扱いを記載した。
