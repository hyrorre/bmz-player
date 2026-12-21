# LR2ルールの動的`#CONDITIONAL`譜面の判定ランクを選曲画面とプレイで揃える

- 日付: 2026-12-21
- 対象: Issue #327（#308 のレビューコメント 7877088513 の3番）
- 起点: `origin/main` ab651e88（#308 マージ済み）、ブランチ `fix/lr2-conditional-rank`

## 原因

`ChartImportAnalysis::encode`（`crates/bmz-player/src/storage/library_db/query_helpers.rs`）が、`lr2_rank` を
`openlr2::uses_lr2_headers(chart)` が true のときだけ保存していた。動的`#CONDITIONAL`のBMSは、プレイ時の
LR2読み直し（`apply_from_bytes`）の後でしか true にならず、スキャンは読み直さないため、必ず `lr2_rank = NULL` で登録された。
LR2ルールの選曲画面は `judge_rank`（`#DEFEXRANK 150` → 112%）へ落ち、プレイ時は共通部分の `#RANK`（50% / 75%）になって食い違った。

分岐の中には `#` のチャンネル行しか書けないので、`#RANK` は必ず共通部分にあり、どの枝を選んでも値は同じ。
読み直す前の `metadata.lr2_rank` は読み直し後と等しい（A18）。足りないのは「プレイ時にLR2ヘッダーで読まれるか」の判定だけだった。

## 修正

- bmz-chart: `ConditionalProgram` に取り込み時に確定する `openlr2_unreadable`（UTF-8 BOMが先頭の指示行を隠し、
  OpenLR2のテキストから分岐を見つけられない）を追加。`openlr2::reads_lr2_headers_in_play` を追加（BMSで、動的でない、
  読み直し済み、または分岐が読める、のいずれか）。`uses_lr2_headers` / `keeps_bmz_clock` の意味は変えない。
- bmz-player: `encode` の述語を `reads_lr2_headers_in_play` に差し替え。
- migration 51: `lr2_rank IS NULL` かつ `kaleid_json` が `"conditional":true` の行を `import_version = -1` にし、次回スキャンで再取り込みする。

## 採らなかった案

- `CHART_IMPORT_VERSION` を上げる: 全譜面・全書庫の再取り込みになる。対象は動的譜面だけ。
- SQLだけの補正: `#RANK` の生値がDBに残っておらず（`judge_rank` は `#DEFEXRANK` の値）、復元できない。
- `uses_lr2_headers` の意味変更: BOMで指示行が隠れた譜面まで true になり、選曲とプレイが逆にずれる。
- スキャン時に `apply_from_bytes` まで実行: 値は読み直し前に決まるので不要で、コストだけ増える。
- 表示時（`judge_percent`）の補正: 生の `#RANK` がなく復元できない。

## 範囲外

- `compile` に失敗して静的に落ちた譜面で、分岐内に `#RANK` 行がある場合のずれ（壊れた`#CONDITIONAL`の扱い）。
- `#RANDOM` / `#IF` の中の `#RANK` / `#CONDITIONAL`（スキャン時とプレイ時の乱数が違えば値が変わる。静的譜面も従来から同じ）。
  UTF-8 BOMのBMSで `#CONDITIONAL` が `#RANDOM` / `#IF` の中にある場合は、`openlr2_unreadable` の判定も乱数で変わり得る。
- 判定の版が7以前のリプレイは、BMZのヘッダーで判定するため選曲画面の値と違う場合がある（意図した差。`docs/legacy-judge.md`）。

## テスト

- bmz-chart: `a19_the_song_list_knows_the_lr2_rank_of_a_dynamic_chart_before_the_reread`、`a20_the_prediction_matches_the_reread`
- bmz-player: `lr2_rank_of_a_dynamic_conditional_chart_matches_play_through_the_library`（`library_db/tests/cases_01.rs`）、
  `conditional_lr2_rank_migration_reimports_only_dynamic_conditional_charts`（`storage/migration.rs`）
- `cargo fmt --all`、`cargo check --workspace --all-targets`、`cargo clippy --workspace --all-targets -- -D warnings`: 警告なし。
- `cargo test -p bmz-chart`: 345件通過。`cargo test -p bmz-player`: 4263件通過、失敗28件はすべて mz-select サブモジュール未初期化による `skin_loader::tests`。
- `query_helpers.rs` の述語を `uses_lr2_headers` に戻すと、bmz-player の追加テスト2件は `lr2_rank` が None で失敗した。
- 実機確認（LR2ルールで動的譜面の選曲表示とプレイ表示の一致、既存DBでのスキャン後の値の変化）は未実施。

## 参照

- Issue #327、#308 のレビューコメント 7877088513
- `docs/legacy-judge.md`、`docs/song-sources.md`
