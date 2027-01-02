# 5K / 7K LOCAL BATTLEのレビューと回帰テスト

2026-12-30に、[PR #257](https://github.com/hyrorre/bmz-player/pull/257)をもとにした
`bb86090b8..8c9dd62dd`のレビュー14件と、2PのBPに空POORが入らない問題を確認した。
現在の仕様は[ゲーム進行](../../docs/gameplay-runtime.md#local-battle)、
[2P設定](../../docs/settings.md#local-battle)、[スキン](../../docs/skin.md#battle-session-skin)を参照。

## 両者が閉店したあとの打鍵

両者HAZARD、RANK 2、同じレーンの1,000msと1,200msにノーツを置き、先頭を両者とも見逃す。
LR2で2Pが1,202msに押すと、修正前は1,201msにも採点した場合が0対0、
1,200msから1,202msまで一度に処理した場合が0対2になった。
両者の閉店を確認する前に片側ずつ更新の末尾まで採点していたため。

両方が途中閉店する設定のときは、入力の収集と表示の更新を1回ずつに保ち、
その間の採点を音声時計の順に進めて閉店を確認する。
LR2は同じミリ秒の全レーンを処理する。片側だけの閉店なら両者が引き続き得点できる。

片側の入力補正を−50msにすると、等速で入力がないときの見逃し確定は53ms遅れる。
その間に入力が届いた場合、補正後の時刻までの採点を進められるのは打鍵した時点から。
例えば、もう一方が見逃し判定の52ms後に得点するケースで、遅延側の別レーンを
51ms後に押せば両者閉店が先、53ms後に押せば得点が先になる。両方の更新間隔で確認する。

## 確認項目

テスト列はテスト名の一部。リポジトリのルートから `rg -n 'テスト名の一部' crates` で該当箇所を探せる。

| 条件 | 確認する挙動 | テスト |
| --- | --- | --- |
| 両者の途中閉店 | 更新の間隔で得点と勝敗が変わらない。左右で入力補正が異なる場合も確認 | `double_failure_cuts_off`、`double_failure_respects`、`double_failure_orders_received_inputs`、`whole_closing_lr2_poll` |
| 分岐で5Kと7Kが入れ替わる | 2PのGAUGE AUTO SHIFTと下限は登録時のキー数、レーン設定は演奏するキー数で決定 | `random_branch_uses_registered_gauge`、`lua_load_uses_the_registered_gauge` |
| 14K選択中にGUESTが参加 | 14K用のゲージ設定で7Kの設定を上書きしない | `guest_profile_lifecycle` |
| 参加後にゲームパッドが確定 | 左右とも1Pの10K / 14K割り当てを維持し、2Pの操作も受け付ける | `late_pad_resolution` |
| FAST/SLOWの表示条件が左右で異なる | PGREATの方向・ミリ秒表示・判定詳細の表示条件を各自の設定で決定 | `fast_slow_uses_each_profile`、`judge_detail_conditions_use_each_players` |
| 同時に押した左右のスキンイベント | 2Pのレーン変換と連番の付け直し後も打鍵に判定と方向が残る | `keeps_press_results` |
| AUTO SCRATCHなどで総ノーツ数が異なる | ref 285〜289の分母には2Pの総ノーツ数を使用。0のときは値なし | `judge_rates_use_the_opponents` |
| 選曲時のTARGET SCORE | 2Pゲージを変更してもref 41は無効のまま。ref 20710はゲージを表示 | `select_target_and_second_gauge`、`guest_profile_lifecycle` |
| 同梱の対戦スキンを明示指定 | G-BATTLEとAUTOPLAY BATTLEでは通常スロットを使用 | `explicit_builtin_selection` |
| 譜面確定前後でキー数が変わる | 2Pのレーンカバー初期値を演奏するキー数にだけ反映 | `only_commits_cover_defaults` |
| 通常のオートプレイ終了演出 | 自動押下を解放し、古い入力と判定履歴を消去 | `solo_autoplay_releases_keys` |
| READY中のHS変更 | 2Pの小節線・判定範囲を維持し、再計算後に重複しない | `ready_options_preserve_projected_lines` |
| 左右反転や中央に隙間があるレイアウト | BPM・STOPのラベルを左右のレーン位置とLIFTに合わせる | `guide_labels_follow_each_skins` |
| メインパネルのact 51 | LOCAL BATTLE中だけ2Pのレーン効果を切り替えられる | `main_panel_accepts_lua_controls`、`guest_profile_lifecycle` |
| 2Pの空POOR | ref 276にBAD・POOR・空POORを合算し、見逃しPOORの判定率とは区別 | `bp_includes_empty_poor`、`lr2_battle_state_projects_live_opponent` |

## 再現確認

- 等速、RANK 2のテスト譜面で、片側の入力補正を−50msとした。
  5K / 7K、LR2 / beatoraja、補正する側、8組の打鍵時刻、逐次更新と一括更新を
  組み合わせた128通りで、閉店時刻と相手の得点の有無を確認した。
  beatorajaで1,000msの通常ノーツの見逃しが確定する時刻は、5Kが1,112,501µs、7Kが1,210,001µs。
- 5K / 7Kの両ルールで、2Pが700msに空POOR、800msに離鍵、1,000msにPGREATを取る入力を送った。
  描画用の状態でEX SCORE 2、スキンの描画コマンドでBP 1、見逃しPOOR率0%を確認した。
- LinuxのXvfb、Vulkanのソフトウェア描画とPulseAudioの仮想出力で起動し、
  同梱の5K / 7KのBPM表示と、AUTOPLAY BATTLEでの通常スキンへの切り替えを確認した。
  7K登録から5Kへ分岐する譜面では、7KのHARD → NORMAL設定が両者に適用された。
  2PのSUDDEN+初期値は5Kに150が保存され、7Kは0のままだった。

## 自動テストと確認範囲

Linux、Rust 1.101.0で以下を実行した。

- `cargo fmt --check`、`cargo check --workspace --locked`、
  `cargo clippy --workspace --all-targets --locked -- -D warnings`が成功した。
- `cargo test --workspace --locked --no-fail-fast`は9,374件成功、失敗0件、対象外185件。
  子プロセスが再掲する3件は重複を除いた。追加した18件はすべて成功した。
- 対象外のうち、選曲とGUEST参加、リザルトからの再挑戦、対戦入力と表示、
  プレイ開始とREADY、コースの再挑戦の5件をXvfbで1件ずつ別プロセスで実行し、すべて成功した。

同梱スキンと、初期化済みのRmz-skin、mz-select、Luxez-Flatを使った。
別途導入が必要な外部スキンは未確認。ゲームパッドの確定が遅れる場合は
模擬デバイスで検証した。Windowsの実機での入力、物理GPUと音声出力機器での確認は未実施。
