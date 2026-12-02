# スコア比較に採用したターゲット名のtext ref

[Issue #190](https://github.com/hyrorre/bmz-player/issues/190)に対応。開始時の`main`は`10b44c257`。

- BMZ text ref `20278` / `bmz_effective_target_name`を追加。G-BATTLE一覧の`20200..20229`、レーン成績の`20230..20277`、LR2の内部text変換領域`95000..95999`と重ならない。LR2の`#SRC_TEXT`では値を変換せず共通のtext評価に渡す。
- `ResolvedTarget`の名前とEX SCOREをPlayの比較に使う。試作時は未プレイの選択ライバル名をref 1に保持した（後述の統合で廃止）。採用スコアがなければ通常TARGETの解決結果を使う。ref 3はTARGET設定名を返す。
- Playの終了演出中にIRターゲットが採用されることがある。スコアを先行保存した場合も、Resultの比較表示にはPlayを離れる時点のスコアと名前を引き継ぐ。コース総合Resultの比較値は各ステージの合算で、対象名が混在する場合は`COURSE TARGET`と表示する。
- 利用例と返値は[スキン仕様](../../docs/skin.md#ターゲット名のtext-ref-bmz仕様)に記載。

## Windowsの検証

- `cargo fmt --check`、`cargo check --workspace --locked`、`cargo clippy --workspace --all-targets --locked -- -D warnings`が成功。
- `cargo test --workspace --locked --no-fail-fast`は6,317件成功、182件除外。JSON、LuaのAuto / Compat、LR2 CSVの実ローダーを経由し、比較スコア0、固定目標と同点、未プレイ、未選択、比較対象なしを確認した。
- `late_ir_effective_target_reaches_play_and_result_after_score_settlement`をWindowsで単独実行して成功。先行保存済みの結果を模した状態でテスト用IR応答を投入し、PlayとResultのスコア・名前、同点の別プレイヤーの応答が採用済みの対象を置き換えないことを確認した。
- 初回の全体テストで`WinitApp`が64 KiBに達したため、コース総合Resultのスキン用集約キャッシュをヒープに移した。既存サイズ上限の回帰テストは再実行で成功。
- 実サービスのランキング取得、実ウィンドウでの目視、macOS / Linuxは未確認。

## ref 1への統合（2026-12-02）

- Play / Resultの比較対象名の公開をtext ref `1`に統合し、試作した`20278`と`bmz_effective_target_name`を削除した。試作refではSelectに比較対象を決める処理を追加せず、Selectでの返値は空文字だった。Selectのref 1はbeatoraja同様に選択中のライバル名を返し、未選択時は空文字。ref 3は通常TARGETの設定名。
- DecideとPlayのLuaロードで、スコアの計算前でも`NEXT RANK`の名前を返す。
- Play終了時の比較対象反映とResultスキン事前ロードの無効化、コース最終ステージの比較対象反映を通常の単体テストに追加した。
- Windowsでfmt、workspace check、全ターゲットの厳格なClippy、workspaceテスト6,319件、遅延IRの単独テストが成功。実サービスのランキング取得、実ウィンドウでの目視、macOS / Linuxは未確認。

## Playロード中の表示とリリース時の扱い

- Play入場時と変換済み譜面の反映時に、EX SCOREの確定前でも`NEXT RANK`の名前を表示する。
- Selectのライバル未選択時と練習モードでref 1が空文字になる変更を[リリースノート](../../CHANGELOG.md#未リリース)に記載した。
- マージ時はsquash mergeで、未公開のref `20278`を追加・削除した途中の状態を`main`の履歴に含めず、ref `1`への統合結果を取り込む。
- Windowsでfmt、workspace check、全ターゲットの厳格なClippy、workspaceテスト6,319件が成功。JSONとLua（Auto / Compat）で、ロード中のref 1、譜面反映後も未確定の比較スコア、READY時のスコア確定を確認した。

## beatorajaのIR・ライバル目標の表示

- 参照ソースはbeatorajaの`83574048`。IR・ライバル目標を解決できない場合は、比較EX SCORE 0と`NO DATA`または`NO RIVAL`を対にした。遅延取得で採用した記録が実際に0点の場合も、取得前の0点と区別して表示名を更新する。
- IRランキング行の空名は`YOU`。既に対応していた選曲・リザルト由来のランキングと、明示的に指定するランキング対戦相手で同じ表示を使う。
- Selectのref 1は選択ライバル名専用とする。beatorajaは練習でターゲットスコアを設定しない。BMZの練習も比較スコアを持たないため、ref 1は空文字のままとした。
- Windowsでfmt、`bmz-player`のcheck、全ターゲットの厳格なClippy、crateテスト3,609件が成功。Windows限定の遅延IRテストを単独で実行し、`NO DATA`から`YOU`への更新とResultへの引き継ぎを確認した。

## 動画出力への適用

- 動画出力はIR・ライバルの記録を取得しない。前節の変更後、Luaロード時のref 1は`NO DATA` / `NO RIVAL`を返す一方、描画中のref 1は空文字で、比較スコアもなかった。
- 準備時にTARGET設定とプロフィールの選択可能なライバル数から、比較EX SCORE 0の仮の対象を作る。描画中のスコアグラフ・ref 1とLuaロード時のref 1は、この同じ対象を使う。ライバル登録済みの`RIVAL_1`は、通常プレイと同じく`NO DATA`になる。
- `ranking_targets_keep_the_live_play_placeholder_in_lua_load_and_frames`で、IR目標、ライバル未登録・登録済みのライバル目標について、Luaロード時と描画中の名前と比較スコア0を確認する。準備時の修正を外すと、描画中の名前が空になり失敗することを確認した。
- Windowsでfmt、`bmz-player`のcheck、全ターゲットの厳格なClippy、crateテスト3,610件、遅延IRの単独テストが成功。実スキンでのMP4出力と目視は未確認。

## リトライとプロフィール切替

- 通常開始、Resultからのリトライ、クイックリトライで、譜面の変換設定、通常TARGET、選択ライバルの順に同じ準備処理を適用する。PlayのLuaロードと再利用する譜面の両方に、解決済みの比較対象を渡す。
- 起動直後とプロフィール切替時のSelectスキンは、読み込むプロフィールから選択ライバル名を取得する。ローカルライバルとIRライバルの選択条件は、Selectの描画に使う条件を共有する。
- Decideの描画ではref 3が空文字になることをスキン仕様に明記した。
- Windowsでfmt、`bmz-player`のcheck・全ターゲットのClippy・テスト3,619件が成功。Windows限定の結合テストも個別に実行し、Resultリトライとクイックリトライの両方で、ロードしたLuaスキンとプレイ中の描画が`NO DATA`、比較EX SCOREが0になることを確認した。

## 選択ライバルIDの空白

- ローカルライバルの選択も、IRライバルと同じく`active_rival`の前後の空白を除いて照合する。両者は同じ関数で選択IDを取り出す。
- `main`（`a048a7068`）を統合した状態で、Windowsでfmt、workspaceの全ターゲットの厳格なClippy、workspaceテスト6,341件、遅延IRの単独テストが成功。`bmz-video`の`playback_decoder_applies_canvas_size_at_open_and_after_restart`が全体実行で1回失敗したが、このブランチは同crateを変更しておらず、単独3回と同crateの全体2回の再実行では成功した。
