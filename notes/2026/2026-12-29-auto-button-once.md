# AUTOボタンをその1回の開始だけにする

## 対象と判断

- 基点: `origin/main`、`bb86090b`。ブランチ: `fix/auto-play-one-shot`。
- 選曲画面のevent 16（AUTO）/ 315（PRACTICE）がSESSION MODE設定を書き換えていたため、
  次の決定もAUTOになっていた。指定は開始処理の間だけ有効な値に変え、設定は書き換えない。
- 設定でAUTOPLAY / AUTOPLAY BATTLEを選んで始めたプレイは、選曲へ戻ると設定をNORMALにする。
  決定画面でのキャンセルも、戻る経路として同じ扱いにした。
- フォルダ内Autoplay、リプレイ、Viewer、CLIでAUTOPLAYを指定した起動は対象外。
- リトライは設定ではなく`last_play_session_mode`で始める。
  この変更で不要になった`keep_session_of_openlr2_placement`とそのテストは削除した。
- 保存済みの`auto_play`をプレイのAUTO判定に使うのをやめ、開始オプションだけで判定する。
  設定と開始モードが違うプレイが、意図せずAUTOになる（スコアが残らない）ことを防ぐ。
- 現在の操作は[controls.md](../../docs/controls.md)、スキンのactは[skin.md](../../docs/skin.md#bmz-attempt-session-mode-ref)。

## 検証（Windows）

- `cargo fmt --all --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`: 成功。
- `cargo test --workspace --locked --no-fail-fast`: 9288件成功、失敗0、ignored 288。
- `bmz-player`の`app::`のignoredテスト104件を1件ずつ実行した。新規4件は成功。13件は失敗。
  - `profile_*`の計測用プローブ（`--release`や環境変数が必要）、
    `export_lr2_ir_parity_submissions`、WMIX素材が必要なテストは、実行条件を満たしていない。
  - `late_ir_effective_target_reaches_play_and_result_after_score_settlement`と
    `result_video_export_shortcut_queues_unsaved_play_once_without_leaving`は、
    変更前の`bb86090b`でも同じ失敗になった。
- 新規テストは、ボタン処理を元に戻す、NORMALへ戻す処理を外す、リトライを設定に従わせる、
  のそれぞれで失敗することを確認した。

## 実機確認

Windows、WASAPI共有、debugビルド、内蔵の選曲スキンで確認した。キーとクリックは自動送信。

- AUTOボタンで最後まで再生した。スコア履歴に残らず、SESSION MODEの設定も変わらない（設定がAUTOPLAYのときも同じ）。
- E1+KEY7でAUTOPLAYを選んで始め、途中でやめて選曲へ戻ると、設定がNORMALに戻った。
- PRACTICEボタンで練習画面が開いた。選曲へ戻って次に決定した曲は、手動で始まった。
- 未確認: コース、AUTOPLAY BATTLE、KEY7以外での設定変更。
