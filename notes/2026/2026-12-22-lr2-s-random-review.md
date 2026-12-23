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

## 3回目のレビュー

- **DPの`RIVALCHART MIRROR`で、保存リプレイの再生と同一配置リトライの配置が変わる**。コピーしたパターンをseedに直せず、固定配置の側を反転しないまま両側のseedを消していた。`seeds_for_lane_pattern`はノートごとに置く側を恒等として扱う。直せない固定配置（R-RANDOMなど）は、コピーしたseedがパターンを再現すると確かめてseedを使う。旧方式のseedでノートごとに置く側があるときは、新しい方式のseedに直さない。OpenLR2が置いた側があるプレイは`pattern_is_partial`にする。
- **SPの譜面に残った2P側のノーツで、両側S-RANDOMの後続の1P配置がLR2と違う**。SPの2P側を配置の対象から外していた。1P側がS-RANDOMのときは、2P側のS-RANDOMも配置ループに指定し、SPの2Pオプション（S-RANDOM / S-RANDOM-EX）をリプレイに記録する。1P側がS-RANDOMでないSPは、1P側に影響しないので対象にしない（#318の既知の差）。
- **比較ツールで、2P側だけがS-RANDOMのSPリプレイを比較できない**。配置の要求をどちらかの側のS-RANDOMに揃え、結果の判定も配置を要求したかで決める。再現しないSPの2Pオプション（RANDOM + `randSC`とS-RANDOM、op 153が4以上で2P側のノーツあり）はエラーにする。
- **残した差**。SPで2P側がH-RANDOMのときは、LR2に同じ配置が無いのでNORMALと同じに扱う。比較ツールは、SPの2P MIRROR / RANDOMで残った2P側のノーツを動かさない（1P側の配置は同じ）。

## S-RANDOM補正

OFF / 40MS / LM 120HZのどれでも、新しいプレイはOpenLR2の配置を使う。将来変える場合は`new_play_takes_lr2_placement`を変える。DPで片側がRANDOM、もう片側がS-RANDOMのときは、この選択でRANDOM側の配置も変わる。

## テスト

`lr2_placement_tests`、`openlr2_battle_placement_tests`、`video_export::prepare::tests`、`play_start::tests`に追加した。3回目は、`arrange_mirror`、`openlr2_placement`、`legacy_compare`のテストと、共有ケース`srandom_7k_p2_notes_both`（期待する判定はOpenLR2のオラクルの出力）も足した。挙動を直した点は、修正を外すと（2回目は修正前に）追加したテストが失敗することを確認した。
