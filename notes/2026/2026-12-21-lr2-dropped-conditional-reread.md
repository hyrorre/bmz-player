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
- `import/openlr2.rs`: `apply_from_bytes` が、`conditional == None` で指示行のある譜面だけ、OpenLR2用のテキストを `DroppedProgramLines` で絞る。指示行のない譜面のテキストは1バイトも変えない。UTF-8のBOMで消える1行目が指示行なら、その行で状態だけ進める。絞る関数（`dropped_conditional_text`）は `bms_rs_adapter.rs` のBOM時の `lr2_rank` の作り直しも共有する。キーモードは、`conditional == None` でファイルのどこかに指示行がある（`#RANDOM` が選ばなかった枝も含む。指示行かどうかは、読み込みと同じ復号器で行ごとにテキストにして判定する。`decoded_source`。CP932の全角空白の字下げ `0x81 0x40` を `from_utf8_lossy` では読み違えた）譜面で、`dropped_scan_bytes(bytes, resolved, decoded)` が作ったバイト列から `lr2_scan_key_mode` で決める。元のバイト列を走査と同じ規則（`#IF 1`以外の`#IF`の中は読まない。長い行は走査と同じ102,399バイトごとの断片）で歩き、走査が反応する `#IF` / `#ENDIF` の行はそのまま残して対応を保つ。他の行は、`#RANDOM` 解決後のテキストの同じ行番号と突き合わせる。選ばれた行（解決後が空でない行）は、ノーツと同じ状態（`DroppedProgramLines`）で残すか決める。この状態は走査が読み飛ばす行でも進める。走査は読むが選ばれなかった行（選ばれなかった `#IF 1*` の枝、解決器が無視する `#ELSE` 以降、小文字や字下げの `#if` など）は、その並びの先頭で取った状態の写しで判定し、選ばれた行・`#RANDOM` の制御行（`#RANDOM` / `#IF` / `#ELSE` / `#ENDIF` など）・走査の `#ENDIF` で写しを捨てる（間に空行やコメントがあるかで2つの並びが合流するかが変わらないように）。BOMで隠れるのは1行目の最初の断片だけ。写しは本物の状態を動かさない。指示行がないファイルは元のバイト列のまま。キーモードは抽選結果に依存しうる。

## 採らなかった案

- 実機のLR2は指示行を知らないので全枝を読む、という動作を仕様にする案。文書にそのような方針はなく、BMZ拡張の有効・無効は読み込みが決める（[読み込み](../../docs/legacy-judge.md#読み込み)）。
- `openlr2_resolved_source` の側で常に絞る案。BOM時の `lr2_rank` と #334 が同じ関数を使うため、影響が広い。
- 判定の版を上げ、旧リプレイを全枝で再生する案（`REPLAY_JUDGE_REVISION`）。呼び出し側すべてに引数が増え、不具合の動作をコードに残す。

## 既存のリプレイ

修正前にLR2ルールで記録した、無効な`#CONDITIONAL`の譜面のリプレイは、全枝を読んだ譜面で記録されている。修正後は譜面のノートが変わるので、記録どおりに再現できないことがある。互換の経路は作らない（ユーザーの判断）。対象は不正な`#CONDITIONAL`の譜面に限られ、スコアDBにも選曲画面の総ノーツ数と合わないEXスコアが残っている可能性がある。ライブラリDBに保存した値は読み込みの譜面から作るため、ほとんどの値はマイグレーションが要らない。例外は、UTF-8 BOM つきで、`#RANDOM` があるか1行目が `#RANK` の無効な譜面の `lr2_rank` で、修正前は全枝から取っていた。この組み合わせはまれなので、再読み込みのマイグレーションは足さない。該当する譜面の保存済みの値は、その譜面が読み直されるまで古いまま残る。

## 範囲外

- UTF-8のBOMつきで1行目が `#RANDOM` / `#IF` の譜面。BMZとOpenLR2で分岐の選び方が変わる既存の差で、#334 の記録も範囲外としている。

## テスト

`crates/bmz-chart/src/import/tests/lr2_conditional/dropped.rs` の D1〜D25 と、`conditional::tests::dropped_program_lines_keep_common_and_outer_default`。`openlr2.rs` の絞り込みだけを無効にした状態で、D1〜D7が失敗し、D8と単体テストは通ることを確認した。D12〜D14（BOMつきの `lr2_rank` の選曲画面とプレイの一致、キーモードの一致）は、それぞれの修正だけを無効にして失敗することを確認した。D3 は、ランダムな行の探索で見つけた、再読み込みのノート数が静的な譜面より少ない譜面（共通部分にタップ、`#WHEN`の枝にLNの始点、`#DEFAULT`の枝に別のLN行）を使う。LNが枝をまたいで組になり、共通部分のタップを巻き込んでいた。このLN行の扱いは読み込みとOpenLR2で元から違う（読み込みは単独のLN行をタップごと捨てる）ため、D3だけは読み込みの譜面と比べず、静的な譜面と比べる。`bmz-chart` のテストは 358 件通過、`bmz-player` は 4261 件通過・28 件失敗（すべてサブモジュールを初期化していない環境の `skin_loader::tests`）。実機のLR2との比較はしていない。

## 参照

- [読み込み](../../docs/legacy-judge.md#読み込み)、[KaleidBeat拡張](../../docs/kaleid.md)

#335 のレビュー対応の検証: D15（`#IF` の枝をまたぐブロック、14K）、D16（枝ごとのブロック、7K）、D17（`#IF 1` の `#DEFAULT` の2Pは14K、`#IF 2` の側は7K）は、`Lr2Seed(0)` / `Lr2Seed(1)`、LF / CRLF、BOMの有無で、キーモード・有効レーン・ノート・読み込み結果を静的な譜面と比べる。レビュー前の実装では、`Lr2Seed(1)` でD15〜D17が失敗する（`Lr2Seed(0)` は通る）ことを確認した。AUTOの入力数は `bmz-gameplay` の `h1_auto_on_a_dropped_block_spanning_if_branches_matches_the_static_chart`（レビュー前は4件中2件）。

#335 の2回目のレビュー対応: D18（`#ELSE`）、D19（小文字・字下げ）、D20（`#IF 10`）、D21（別の `#IF` で閉じるブロック）、D22（選ばれなかった `#IF 1` だけにあるプログラム）、D23（`#IF 2` で開いて外で閉じるブロック）は、通常の読み込みとキーモード・有効レーンが一致し、有効レーン外にノーツがないことを、2つのシード × LF / CRLF × BOM で確認する。1回目の実装では D18〜D23 が失敗する。D24・D25（長い行の断片）は、走査自身が断片に分けるため1回目の実装でも通る回帰テスト。

選曲画面のキーモードは通常の読み込み（`query_helpers.rs:368`）から来る。そのため、`#CONDITIONAL` がなく `#IF 2` に2P側の行があるだけの譜面で、選曲画面とプレイ中のキーモードが食い違う既存の差は残る。この修正の対象外。

#335 の3回目のレビュー対応: D26（CP932の全角空白字下げ。字下げをASCII空白にした場合も）、D27（2つの選ばれなかった並びの間が空・コメント・ヘッダ・プログラムでもキーモードが同じ）、D28（BOMと長い先頭行）。復号と写しの破棄を戻すとD26・D27が、BOMの断片の扱いを戻すとD28が失敗する。D27は、シード1で選ばれなかった `#IF 1` の `#00121:01` を走査が読む（静的な譜面と同じ10キー）ため、読み込みの5キーとは一致しない。この差は元からあり、ノーツは有効レーンの外に出ない。

#335 の4回目のレビュー対応: (1) 写しを捨てる判定は、`#RANDOM` の解決器と同じ制御行の判定（`bms_rs_adapter::is_random_control_line`。コマンド名全体で一致）にした（5回目の対応で、解決器が分岐の状態を動かす行だけを見る `lr2_resolver_moves_branch_state` に置き換えた）。前方一致だった `is_random_control` は `#ELSEWHEN` を `#ELSE` とみなし、`#ELSEWHEN` の枝の `#00121:01` を共通部分として数えていた（シード1で7Kが14K）。走査自身の `#IF` / `#ENDIF` の前方一致は、LR2の `strncmp` を再現するもので変えていない。D29・D30。(2) BOMで隠れる1行目も、読み込みと同じ復号器の結果（`decoded_source`）の1行目から読む。`from_utf8_lossy` では BOM + 全角空白 `0x81 0x40` の字下げの `#CONDITIONAL` を読み違え、`#00121:01`・`#RANK 0`・`#TOTAL 999` が残っていた。D31 と `bmz-gameplay` の `h2_auto_on_a_bom_hidden_dropped_program_with_a_full_width_indent_matches_the_static_chart`。(3) 復号は1回だけにし、行ごとの `String` を作らず `&str` を借りる。UTF-8の譜面は復号結果も借用なので、指示行のない譜面の割り当ては増えない。

#335 の5回目のレビュー対応: 写しを捨てる境界を、「制御行か」ではなく「LR2の解決器が `#IF` の状態を動かす行か」にした（`lr2_resolver::moves_branch_state`。`#RANDOM`、整数の引数がある `#IF`、`#ENDIF`。`keep_line` と同じ判定で、単体テストで `keep_line` の状態の変化と突き合わせる）。解決器は `#SWITCH` / `#CASE` / `#SKIP` / `#DEF` / `#ENDSW`、`#SETSWITCH`、`#SETRANDOM`、`#ELSE` / `#ELSEIF`、`#ENDRANDOM`、`#END IF` も行としては落とすが状態は動かさない。以前は制御行すべてで写しを捨てたため、選ばれなかった `#IF 1` の `#WHEN` の枝を `#SWITCH` で囲むと、`#00121:01` が共通部分として数えられ、シード1で14K（BATTLEが6ノーツに複製されず、スコア保存が無効になり、7Kから9Kへの変換も14Kのまま）になった。走査自身の `#IF` でも写しを捨てる。D32（所有者の譜面）、D33（`#SETSWITCH` / `#SKIP` / `#DEF` / `#SETRANDOM` / `#ENDRANDOM` / `#ELSE` / `#ELSEIF` / `#END IF` / 小文字・字下げ / 整数でない `#IF`）、`bmz-gameplay` の `h3_auto_on_a_dropped_branch_wrapped_in_a_switch_matches_the_static_chart`、`bmz-player` の `p1_a_switch_wrapped_dropped_branch_plays_as_the_static_7k_chart`（ライブラリDB経由で、通常は7K 3ノーツ、BATTLEは14K 6ノーツでスコア保存可、7Kから9Kは9K）。判定を戻すと D32・D33・H3・P1 が失敗する。
