# OpenLR2 S-RANDOM配置（PR #309）のレビュー対応

`feat/lr2-srandom`。`origin/main`（#335、#308などを含む）をマージした状態が起点。

## 原因と修正

- **配置の準備と適用のキーモードの食い違い**（マージで発生）。#335 は、無効にした`#CONDITIONAL`の譜面のキーモードを絞り込む。プレイの読み込みは、絞り込む前の`lr2_scan_key_mode`で配置を準備していた。RANDOMの置換表の乱数の引き方はキーモードで変わるので、`bmz_chart::import::openlr2::lr2_play_key_mode`を適用側と共有した。`legacy_compare`も同じ関数を使う。
- **SPで2P側がRANDOMのリプレイがG-BATTLEの相手にできない**。2P側の配置seedを持たないため。`openlr2_v1`の配置と、その前に引くSPの2P RANDOMは`lr2_seed`から再現できるので、seedを要求しない。DPのRANDOM側などの検証は変えない。
- **G-BATTLEの自分側を新しく配置するときにBMZの配置になる**。相手の譜面の有無ではなく、自分側が新しい配置かどうかで決める（`new_play_takes_lr2_placement`）。複製は`Lr2PlacementMode::Copied`などで区別する。
- **リプレイを指定しない動画出力がBMZの配置になる**。`offline_play_options`を`Lr2PlacementMode::Auto`にし、リプレイの出力では`Recorded`に戻す。

## 2回目のレビュー

- **ライブラリがDP、LR2がSPで読む譜面のリプレイがG-BATTLEの相手にできない**。`openlr2_v1`の記録は、`lr2_play_key_mode`のキーモードでSP / DPを判定する（`prepare_battle_replay`）。IRのダウンロード側の先行チェックは無くし、起動時の1か所で判定する。
- **相手の譜面に自分のランダムトレーナーが掛かる**（`origin/main`にもある）。`opponent_play_options`で`random_trainer_seed`を消す。
- **相手の譜面があるG-BATTLEでBATTLEを指定すると、自分側がBMZの配置になる**。BATTLEは譜面に効かないので、対象外の判定でも無視する（`takes_battle_option`）。
- **`openlr2_v1`の相手をLR2以外のルールで読むと、相手のレーンが違うまま始まる**。相手の譜面は`Lr2PlacementMode::Recorded`で読み、再現できなければエラーにする。通常の操作では、リプレイスロット、MYBEST、IRランキングがルールごとなので、到達するのはプレイ後にルールを変えてリトライする場合などに限られる（コードを読んで確認。GUIでは未確認）。

## S-RANDOM補正

OFF / 40MS / LM 120HZのどれでも、新しいプレイはOpenLR2の配置を使う。将来変える場合は`new_play_takes_lr2_placement`を変える。DPで片側がRANDOM、もう片側がS-RANDOMのときは、この選択でRANDOM側の配置も変わる。

## テスト

`lr2_placement_tests`、`openlr2_battle_placement_tests`、`video_export::prepare::tests`、`play_start::tests`に追加した。挙動を直した点は、修正を外すと（2回目は修正前に）追加したテストが失敗することを確認した。
