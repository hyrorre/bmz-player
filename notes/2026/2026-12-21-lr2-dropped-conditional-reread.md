# 無効にした`#CONDITIONAL`の譜面をLR2の読み直しでも共通部分とDEFAULTだけで読む

Issue #326。起点は `origin/main` の `ab651e88`（#308 マージ済み）。変更は `bmz-chart` だけ。選曲画面とライブラリの値は、UTF-8 BOM つきの譜面の `lr2_rank`（後述）を除いて変えない。

## 原因

読み込みは、不正な`#CONDITIONAL`のプログラムを無効にし、指示行と`#WHEN` / `#ELSEWHEN`の枝を除いた「共通部分 + 最も外側の`#DEFAULT`」の譜面にする（`conditional::compile` の退避処理）。無効化はファイル単位で、`metadata.conditional` は `None` になる。

LR2ルールのプレイは、読み込みの後に `apply_from_bytes` で譜面をOpenLR2の解釈と時刻に置き換える。このとき `conditional == None` の譜面は静的な譜面として扱われ、指示行と全枝のチャンネル行が残ったテキストをそのまま渡していた。結果、次の食い違いが起きていた。

- 両方の枝にある行が2回読まれてノートが重複する。`#WHEN`の枝だけにある行も読まれる。
- 枝をまたぐLNの組や、枝の行とのLNの重なりで、共通部分のタップが欠ける。
- `#WHEN`の枝の `#RANK` / `#TOTAL` を、プレイだけが使う。

選曲画面の `total_notes` と `lr2_rank` は読み込みの譜面から作るので、元から正しかった。ずれていたのはプレイ側だけ。ただし、UTF-8のBOMつきの譜面の `lr2_rank` だけは、読み込み後に `openlr2_resolved_source` から作り直すため、絞り込みを入れると選曲画面側がずれる。同じ絞り込みを通して揃えた（下記）。

## 修正

- `conditional.rs`: 退避処理の状態機械を `DroppedProgramLines`（`keeps` / `is_directive`）に切り出し、`compile` と共有した。`compile` の出力は変えていない。
- `import/openlr2.rs`: `apply_from_bytes` が、`conditional == None` で指示行のある譜面だけ、OpenLR2用のテキストを `DroppedProgramLines` で絞る。指示行のない譜面のテキストは1バイトも変えない。UTF-8のBOMで消える1行目が指示行なら、その行で状態だけ進める。絞る関数（`dropped_conditional_text`）は `bms_rs_adapter.rs` のBOM時の `lr2_rank` の作り直しも共有する。キーモードも、プログラムを無効にした譜面では、残した行に対応する元のバイト列の行だけから `lr2_scan_key_mode` で決める（`#IF 1`以外の`#IF`を数えない規則はそのまま）。何も絞らない譜面は元のバイト列の全行のまま。

## 採らなかった案

- 実機のLR2は指示行を知らないので全枝を読む、という動作を仕様にする案。文書にそのような方針はなく、BMZ拡張の有効・無効は読み込みが決める（[読み込み](../../docs/legacy-judge.md#読み込み)）。
- `openlr2_resolved_source` の側で常に絞る案。BOM時の `lr2_rank` と #334 が同じ関数を使うため、影響が広い。
- 判定の版を上げ、旧リプレイを全枝で再生する案（`REPLAY_JUDGE_REVISION`）。呼び出し側すべてに引数が増え、不具合の動作をコードに残す。

## 既存のリプレイ

修正前にLR2ルールで記録した、無効な`#CONDITIONAL`の譜面のリプレイは、全枝を読んだ譜面で記録されている。修正後は譜面のノートが変わるので、記録どおりに再現できないことがある。互換の経路は作らない（ユーザーの判断）。対象は不正な`#CONDITIONAL`の譜面に限られ、スコアDBにも選曲画面の総ノーツ数と合わないEXスコアが残っている可能性がある。ライブラリDBに保存した値は読み込みの譜面から作るため、ほとんどの値はマイグレーションが要らない。例外は、UTF-8 BOM つきで、`#RANDOM` があるか1行目が `#RANK` の無効な譜面の `lr2_rank` で、修正前は全枝から取っていた。この組み合わせはまれなので、再読み込みのマイグレーションは足さない。該当する譜面の保存済みの値は、その譜面が読み直されるまで古いまま残る。

## 範囲外

- UTF-8のBOMつきで1行目が `#RANDOM` / `#IF` の譜面。BMZとOpenLR2で分岐の選び方が変わる既存の差で、#334 の記録も範囲外としている。

## テスト

`crates/bmz-chart/src/import/tests/lr2_conditional/dropped.rs` の D1〜D14 と、`conditional::tests::dropped_program_lines_keep_common_and_outer_default`。`openlr2.rs` の絞り込みだけを無効にした状態で、D1〜D7が失敗し、D8と単体テストは通ることを確認した。D12〜D14（BOMつきの `lr2_rank` の選曲画面とプレイの一致、キーモードの一致）は、それぞれの修正だけを無効にして失敗することを確認した。D3 は、ランダムな行の探索で見つけた、再読み込みのノート数が静的な譜面より少ない譜面（共通部分にタップ、`#WHEN`の枝にLNの始点、`#DEFAULT`の枝に別のLN行）を使う。LNが枝をまたいで組になり、共通部分のタップを巻き込んでいた。このLN行の扱いは読み込みとOpenLR2で元から違う（読み込みは単独のLN行をタップごと捨てる）ため、D3だけは読み込みの譜面と比べず、静的な譜面と比べる。`bmz-chart` のテストは 358 件通過、`bmz-player` は 4261 件通過・28 件失敗（すべてサブモジュールを初期化していない環境の `skin_loader::tests`）。実機のLR2との比較はしていない。

## 参照

- [読み込み](../../docs/legacy-judge.md#読み込み)、[KaleidBeat拡張](../../docs/kaleid.md)
