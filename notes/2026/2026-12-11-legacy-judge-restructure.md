# LEGACY判定エンジンの構造見直し

PR #125（LEGACY判定、OpenLR2互換）の構造見直しの記録です。実施日は2026-12-09〜2026-12-11、対象commitは、積み直し前の`3bdbe46`（切り出し）から`410b3fd1`までです（どちらも、積み直した後の履歴にはありません）。
現在の仕様は[LR2判定エンジン](../../docs/legacy-judge.md)と[判定・ゲージ仕様](../../docs/rule.md#lr2)、OpenLR2との比較は[LR2とOpenLR2の比較](../../docs/legacy-openlr2-parity.md)と[比較の作業記録](2026-11-23-legacy-comparison.md)を参照してください。

この記録は次の内容を含みます。

- 見直しの時点の設計の全文（「概要」から「影響範囲」まで）。変更前と変更後の対比、実装の箇所、理由を含みます。
- コミットの構成、テストの条件（IDと期待値）、設計案からの変更点、判断の記録。
- 2回目のレビューの修正（2026-12-11）。

本文の「変更前」「変更後」は、その節を書いた時点のものです。`#4K` / `#6K` / `#8K`のレーン、7to9のReleaseの行き先、動的分岐の譜面の余白の条件は、[2回目のレビューの修正](#2回目のレビューの修正2026-12-11)で改めています。

## 概要

| 項目 | 仕様 |
|---|---|
| 状態の置き場所 | 共通の状態は`JudgeCore`、LEGACY固有の状態は`LegacyJudge`に置く。`JudgeEngine`は両方を束ねる |
| 時間進行 | LEGACYは譜面の内容に関係なく整数msのポーリングで進める。進行方式は判定ルールから導出し、別に保存しない |
| 読み込み | 標準のBMS要素はOpenLR2互換の解釈と時刻で読む。BMZ拡張はその上に載せる。動的`#CONDITIONAL`の譜面だけは、暫定でBMZの時計を使う |
| 通常LN | OpenLR2互換 |
| CN / HCN | 始点はLEGACY規則。終点はLR2orajaの方式を、LEGACYのRANK別GOOD幅で判定する |
| HLN | [KaleidBeat拡張](../../docs/kaleid.md)の既存仕様 |
| AUTO | 入力イベントを通常の判定経路に流さず、実ノートを直接判定する。部分AUTOも同じ |
| ゲージ | 判定・地雷・保持の増減はすべてLEGACYのゲージ規則 |
| 非LEGACY | Beatoraja / LR2oraja / DX MODEの動作は変えない |

設計案（PR #125の2026-12-09のコメント）から変えた点は[設計案からの変更点](#設計案からの変更点)、判断が必要だった点とその結論は[判断の記録](#判断の記録)にまとめます。

## 用語

| 用語 | 意味 |
|---|---|
| ポーリング | 整数ms `t`での、全レーン1巡の処理。OpenLR2の1ループに当たる |
| 再ポーリング | 処理済みのmsをもう一度ポーリングすること。遅れて届いた入力（`applied_after`）と分岐境界で起きる |
| 通過処理 | 入力によらず時刻だけで起きる処理。見逃し、地雷・ポーションの通過、空きスロットへの移行、保持ゲージ、HLNの進行 |
| AUTOレーン | `AutoplayController`が演奏するレーン。全AUTOでは全レーン、部分AUTOでは一部のレーン |
| 一括更新 | 開始から終了まで1回の更新で進めること |
| 分割更新 | 同じ区間を複数回の更新に分けて進めること |

## 型と境界

### 構成

```text
JudgeEngine
├─ core: JudgeCore        共通の状態と、ルールによらない処理
└─ rule: RuleJudge        ルール固有の状態と処理
     ├─ Standard(StandardJudge)   Beatoraja / LR2oraja / DX MODE
     └─ Legacy(Box<LegacyJudge>)  LEGACY
```

- `JudgeEngine`の公開の型名と構築関数（`new_with_rule_mode`、`new_with_window_set`、`new_with_window_set_algorithm_and_keymode`、`with_chart_index`）は変えていません。
- `StandardJudge`は`StandardRule`（`Beatoraja` / `Lr2Oraja` / `Dx`の3値）だけを持ちます。`RuleMode::Legacy`を持つ`StandardJudge`は作れません。
- `JudgeEngine`は`rule_mode`フィールドを持ちません。`JudgeEngine::rule_mode()`が`rule`から`RuleMode`を返します。
- `GameSession::rule_mode`など、セッション側が持つ`RuleMode`は表示・保存用です。時間進行の分岐には使いません。

### 進行方式の導出

進行方式は列挙型`Progression`で表し、フィールドとして保存しません。定義は`judge/engine/legacy/mod.rs`にあります。

```rust
pub enum Progression<'a> {
    /// 入力時刻順（µs）。Beatoraja / LR2oraja / DX MODE。
    Ordered,
    /// 整数msのポーリング。LEGACY。
    LegacyPoll(LegacyPoll<'a>),
}

impl JudgeEngine {
    pub fn progression(&mut self) -> Progression<'_>;
    pub fn is_legacy(&self) -> bool;
}
```

- `progression()`は`rule`の`match`だけで決まります。譜面の内容（分岐、FREE ZONE、ポーション、BPM反転、LN種別）は条件に入りません。
- `LegacyPoll`は`&mut JudgeCore`と`&mut LegacyJudge`の組です。ポーリングの関数は`LegacyPoll`のメソッドなので、`RuleJudge::Legacy`以外からは呼べません。
- `is_legacy()`は、`&self`しか持たない箇所（`natural_result_settled`、`IdleTicks::new`）で使います。
- 譜面の内容で時計を切り替えていた`uses_legacy_frame_clock`と`uses_legacy_opponent_clock`は削除しました。
- `uses_ordered_inputs`は非LEGACY専用の条件（`uses_ordered_timeline`またはBPM反転あり）です。LEGACYはこの関数を通りません。

### 状態の置き場所

| 型 | フィールド |
|---|---|
| `JudgeCore` | `windows`、`window_set`、`algorithm`、`window_rates`、`ranked_windows` |
| `JudgeCore` | `lanes`、`judged_notes`、`attempted_notes`、`orphan_charge_ends` |
| `JudgeCore` | `scratch_lane_mask`、`bad_judge_vanish`、`chart_index`、`hln`、`free_zone_scratched` |
| `JudgeCore` | `auto_lanes`。AUTOレーンの印で、FREE ZONEの確定とLEGACYのAUTOの判定に使う |
| `LegacyJudge` | `inline_mines`、`note_current`、`lane_buffers`、`read_past_lane_buffer` |
| `LegacyJudge` | `free_slots`（レーン別の空きスロットの状態）、`potion_cursor`、`scored_cap` |

`LaneJudgeState::next_mine_index`は`JudgeCore`に残しています。LEGACYは地雷だけのカーソルとして使い、ポーションは`LegacyJudge::potion_cursor`で数えます。

`crates/bmz-player`とテストは、`judge.core.lanes`、`judge.core.judged_notes`、`judge.core.window_set`の形で共通の状態を参照します。`Deref`は実装していません。

### ファイルの構成

| ファイル | 内容 |
|---|---|
| `judge/engine/mod.rs` | `JudgeEngine`、`RuleJudge`、ルールへの振り分け |
| `judge/engine/core.rs` | `JudgeCore`と、共通の処理 |
| `judge/engine/standard.rs` | `StandardJudge`、`select_press_candidate`、`lr2oraja_multi_bad_candidates`、非LEGACYの見逃し期限 |
| `judge/engine/long.rs` | CN / HCNの共有処理（`long_end_window`、`finalize_long_release`、`release_charge_end`など） |
| `judge/engine/hln.rs`、`kaleid.rs` | HLN、FREE ZONE（両ルール共通） |
| `judge/engine/legacy/mod.rs` | `LegacyJudge`、`LegacyPoll`、`Progression`、`LEGACY_LANE_ORDER`、レーンのポーリング、ポーションの通過、通常LNの押し直しと終点、`legacy_offset`などの補助関数 |
| `judge/engine/legacy/cap.rs` | 総ノーツ上限と空きスロット（`lane_buffer`、`in_free_slots`、`process_free_slot`、`judge_free_slot`） |
| `judge/engine/legacy/mine.rs` | `LegacyLaneKey`、地雷（`pending_mine`、`mine_head`、`process_mine_head`、`process_recursive_mine`） |
| `judge/engine/legacy/auto.rs` | AUTOの直接判定（`judge_auto_note`、`pass_mines_before_auto_note`） |
| `session/legacy_poll.rs` | `LegacyPolling`、`process_legacy_timed_inputs`、`legacy_poll`、`GameSession`と`LegacyOpponent`の実装 |

### 共有する処理

次の処理は共通の側に置き、両方のルールから同じ関数を呼びます。ルールごとの複製はありません。

| 処理 | 関数 |
|---|---|
| CN / HCNの終点判定 | `judge/engine/long.rs`の`release_charge_end`、`finalize_long_release`、`long_end_window`、`ln_final_event`と、`classify_normal_delta` |
| 早離しの保留と確定 | `PendingLongRelease`、`process_misses_at_filtered`の保留確定部分 |
| 終点の取りこぼし | `orphan_charge_ends`、`missed_charge_end_for_start`、`charge_pair_for_start` |
| HCN本体中の空POORの抑止 | `process_press_once`の該当部分 |
| HLN | `judge/engine/hln.rs`の`advance_hln`、`update_hln_input`、`restore_hln_seek`、`is_hln_head` |
| FREE ZONE | `judge/engine/kaleid.rs`の`mark_free_zone_input`、`filter_free_zone_outcome`、`settle_free_zones` |
| ポーションの回復イベント | `JudgeCore::potion_hit` |
| 判定窓の同期 | `sync_judge_windows`、`set_judge_windows` |

ルールで分かれるのは次の点だけです。

| 分かれる点 | Standard | Legacy |
|---|---|---|
| 始点・単ノートの候補 | `select_press_candidate` | `legacy_press_candidate`（レーンの先頭だけ） |
| 時刻差 | µs | 整数ms（`legacy_offset`） |
| 見逃しの期限 | 判定窓のBAD幅 | `legacy_note_expired` |
| BAD時の消費 | ルールと設定による | 常に消費 |
| BADの連鎖 | LR2oraja / DX MODEの`MultiBad` | `recursive_single` |
| 地雷 | `process_mine_passes_at`の通過判定 | レーンの先頭として処理（`process_mine_head`） |
| ポーションの通過の時刻 | µs（`process_mine_passes_at`） | 整数ms（`pass_potions`） |
| 総ノーツ上限と空きスロット | なし | `capped`、`process_free_slot` |
| 通常LNの終点 | 既存 | `legacy_ln_margin_us`による判定 |

## 時間進行

### ポーリングの時刻

LEGACYは整数msごとに1回ポーリングします。`process_legacy_timed_inputs`の規則を、譜面の内容に関係なく使います。

- 入力は、その入力時刻のms（切り捨て）のポーリングで処理します。
- 処理済みのmsより前の時刻で届いた入力は、最後に処理したmsを再ポーリングして処理します。その更新の境界を`applied_after`に記録します（`legacy_last_boundary`）。
- リプレイは記録済みの`applied_after`どおりに再ポーリングします。全レーンのリプレイは、そのmsの入力がすべて揃ってからポーリングします（`legacy_last_tick`）。
- AUTOは、ノート時刻以降の最初のポーリングで処理します（`legacy_auto_until`）。分岐の評価の直前を除き、再ポーリングはしません。

### 開始前の入力

入力オフセットが負のときは、採点時刻が0msに達する前に、時刻が負の入力が届きます。LEGACYの最初のポーリングは0msなので、これらの入力は0msのポーリングで処理します。

- `process_timed_inputs`は、LEGACYで`legacy_last_tick`が0より小さい間は、何も取り出さずに戻ります。`take_human_scoring_inputs`、`append_replay_inputs`、`AutoplayController::poll_until`を呼びません。入力は`pending_inputs`とリプレイに残ります。
- 0msのポーリングは、時刻が0ms台以前の入力をすべて処理します（`take_legacy_poll`の`ms_of(入力時刻) <= tick`）。時刻順に並べ、レーンごとに判定します。
- 判定の時刻差は、入力自身の時刻で求めます。ポーリングの時刻（0ms）は使いません。
- 0msのポーリングで処理する入力には`applied_after`が付きません。リプレイにも付けずに記録し、再生でも0msのポーリングで処理します。0msのポーリングの後に届いた負の時刻の入力は、ほかの遅れた入力と同じく`applied_after`を付けて0msを再ポーリングします。
- スクラッチは、0msのポーリングに入った上下方向の入力を、ほかのポーリングと同じく1つにまとめます。
- 開始前の入力のキービームとキー音は、0msのポーリングの時点で反映します。遅れは入力オフセットの大きさまでです。

取り出した入力を判定せずに捨てる経路はありません。更新の区切りが採点時刻の負の区間にあっても、結果は変わりません。

### 1ポーリングの処理順

時刻`T`（`t` ms、`T = t × 1000`µs）のポーリングは、次の順で処理します。

1. **分岐の評価**: ポーリングの中では評価しません。`advance_scoring`が、評価時刻より前のポーリングを終えてから評価します。詳細は[分岐の評価](#分岐の評価)に書きます。
2. **判定窓の同期**: `sync_legacy_windows(T)`を呼びます。
3. **保持の積分**: `integrate_legacy_holds(T)`が`apply_hcn_gauge`と`advance_hln`を呼び、`T`までのHCNの保持ゲージとHLNの進行を譜面時刻順に反映します。
4. **レーンの処理**: `LEGACY_LANE_ORDER`の順に、レーンごとに次のどれかを行います。
   - AUTOレーン: このポーリングで演奏するノートを`judge_auto_note`で直接判定します。
   - 入力があるレーン: 入力を時刻順に判定します（`judge_legacy_edge`）。スクラッチは`legacy_scratch_edge`で1つにまとめます。判定の前に`integrate_legacy_edge`で、入力時刻まで保持を積分します。
   - 入力がないレーン: 通過処理をします（`poll_legacy_lane`）。見逃し、地雷の通過、空きスロットへの移行、CN / HCNの終点の見逃し、保留した早離しの確定を含みます。
   - 上のどの場合も、そのレーンの最後にポーションの通過を処理します（[ポーション](#ポーション)）。
   - どのレーンでも、判定・地雷・ポーションは処理した順にゲージへ反映します。
5. **ポーリングの終了**: `settle_legacy_poll(T)`でFREE ZONEの終了（`settle_free_zones`）とHCNタイマーの更新（`update_hcn_lane_timers`）を行い、`finish_legacy_poll`で閉店を確認します。`processed_time = T`は、そのmsの再ポーリングまで終えた後に記録します。

閉店の確認は全レーンの処理後に1回だけ行います。途中のレーンでゲージが0になっても、そのポーリングの残りのレーンは処理します（[ポーリング途中の閉店](#ポーリング途中の閉店)）。

非LEGACYの`score_passage`（`process_mine_passes`と`process_misses`）は、LEGACYでは呼びません。通過処理は手順4だけで行います。FREE ZONEの終了も手順5だけで行い、レーンのポーリングの中では行いません。

手順5の`last_hcn_gauge_at`は`max(現在値, T)`にします。入力時刻までの積分で`T`より先へ進んでいる場合に、戻さないためです。

### ポーリング途中の閉店

LEGACYでは、ゲージが0になっても、そのポーリングは最後まで処理します。主セッションとG-BATTLEの相手で同じです。譜面がHCNやHLNを含むかどうかで変わりません。

- 閉店したポーリングの残りは、すべて処理してスコアとゲージに反映します。残りのレーンの判定、BADの連鎖、地雷、ポーション、入力時刻までの保持の積分（HCNの保持ゲージ、HLNの進行）、FREE ZONEの終了が対象です。
- 次のポーリングは行いません（`legacy_playing`）。同じmsの再ポーリングも行いません。
- ゲージが0になった後の増減は、ゲージの規則に従います。閉店するゲージは0のままで、ポーションでも回復しません。

実装は次のようにします。非LEGACYの経路は変更しません。

| 対象 | 変更 |
|---|---|
| 主セッション | ポーリング中の印（`GameSession`のフィールド）を持つ。`legacy_poll`の開始で立て、`finish_legacy_poll`で下ろす。印が立っている間、`update_failed_state_from_gauge`は`PlayState::Failed`にしない。`finish_legacy_poll`が印を下ろしてから`update_failed_state_from_gauge`を呼ぶ |
| 主セッションの`scoring_closed_at` | 保持の反映で閉店した場合は、ゲージが最初に0になったイベントの時刻を、`finish_legacy_poll`で入れる。値は変更前と同じ |
| 相手 | 同じ印を`BattleOpponentSession`に持つ。印が立っている間、`opponent_hold_failed`は`false`を返す |

- 主セッションは`PlayState::Playing`のままポーリングを終えるので、`apply_judge_outcome_with_display_time`のHLNの譜面での打ち切り、`apply_hcn_gauge`の打ち切り、`integrate_legacy_holds`の打ち切りは、どれもポーリングの途中では働きません。これらの条件は書き換えません。
- 相手は、`apply_battle_opponent_outcome`、`integrate_legacy_holds`、`advance_opponent_passage`の`opponent_hold_failed`による打ち切りが、ポーリングの途中では働きません。
- 印は`LegacyPolling`のメソッドで操作し、`legacy_poll`の1関数から立てて下ろします。

### µs境界の扱い

µsで決まる境界は、値と順序の規則を既存仕様のまま保ちます。LEGACYで変わるのは、反映する機会が整数msのポーリングになる点だけです。

| 境界 | 既存の規則 | ポーリング上の扱い |
|---|---|---|
| 分岐の評価時刻`B` | `B`より前を旧譜面で処理し、`B`ちょうどの入力は評価後に処理する | `B − 1`µsを含むmsまでを旧譜面でポーリングしてから評価する。同じmsの`B`以降の入力は、評価後にそのmsを再ポーリングして処理する（[分岐の評価](#分岐の評価)） |
| BPM反転の時刻`R` | 入力は`timing_map.reflected_judge_time`で折り返した時刻で判定する | 各ポーリングと各入力の判定時刻を`reflected_judge_time`で求めてから、整数msに切り捨てて比較する。`R`の直前の見逃しは、`R`より前の最後のポーリングで確定する |
| HCNの保持ゲージ | 始点から200msごと、保持中は回復、離している間はダメージ | `apply_hcn_gauge`が譜面時刻を付けたイベントを時刻順に返す。回数・量・イベント時刻は変えない |
| HLNの始点の見逃し | 始点 + BAD幅 + 1µs | `advance_hln`が判定する。反映は、その時刻以降の最初のポーリングになる |
| HLNの保持ゲージ | ±200msを超えた時点 | `advance_hln`が`HoldGaugeEvent`を返す。反映は同上 |

### BPM反転の直前の見逃し

非LEGACYの`conditional::advance_time`は、反転時刻`R`の1µs前（`R − 1`）と`R`を必ず処理します。1回の更新が`R`をまたいで進んでも、反転前に期限が来た見逃しを落とさないためです。

LEGACYでは、この保証をポーリングの構造で満たします。追加の境界処理はありません。

- ポーリングは整数msを1つずつ順に処理し、飛ばしません。`R`より前の最後のms（`T_last = floor((R − 1) / 1000) × 1000`）は、`R`以降のどのポーリングよりも先に処理します。
- LEGACYの見逃しの期限は、整数msのポーリング時刻とノート時刻の比較で決まります。順方向の時計が取る最大の値は`T_last`です。`R − 1`を整数msに切り捨てると`T_last`になるので、`R − 1`での処理は`T_last`のポーリングと同じ結果になります。
- `R`が整数msちょうどのときは、`R`のポーリングの判定時刻が`R`になり、非LEGACYの`R`での処理に当たります。

非LEGACYと結果が変わるのは、見逃しの期限が`T_last`より後、`R`より前の1ms未満の区間にあるノートだけです。

| 場合 | 非LEGACY | LEGACY |
|---|---|---|
| 期限が`T_last`以前 | 反転前にPOOR | 同じ（`T_last`までのポーリングでPOOR） |
| 期限が`T_last`より後で`R`より前 | `R − 1`の処理でPOOR | 反転前には確定しない。期限が`R`以降のノートと同じく、折り返した時計の上に残る |
| 期限が`R`以降 | 反転前には確定しない | 同じ |

残ったノートは、折り返した時計の上で判定幅に入れば、押して判定できます。押さないまま再生の終了時刻を過ぎると、未判定のノートが残っているので、ゲージを0にしてFAILEDで終わります（`advance_session_frame`の、反転後に未判定のノートが残る場合の処理）。期限が`R`以降のノートと同じ帰結です。

2行目は、整数msの時計による意図した差です。OpenLR2も整数msでしか時計を見ないので、この区間の期限を順方向では観測しません。µsで決まる値（反転時刻`R`、折り返しの式）は既存のままです。

### 分岐の評価

分岐は、非LEGACYと同じく`session/frame.rs`の`advance_scoring`が評価します。`LegacyPolling`に評価の処理やオーディオを持たせません。

評価時刻を`B`、`B − 1`µsを含むmsを`T0`（`T0 = floor((B − 1) / 1000) × 1000`）とします。`B`が整数msちょうどなら、`T0`はその1ms前です。

**処理の流れ（主セッション）**

1. `next_scoring_step`は非LEGACYと共通で、`until = min(score_now, B − 1)`、`branch = Some(B)`のステップを返します。リプレイに評価位置（`ReplayScorePosition`）があれば、`until`と`input_limit`はその値になります。2. `advance_scoring`は、LEGACYでは`score_primary_at(session, step.until, ..)`を1回呼びます（[経路の選択](#経路の選択)）。`process_legacy_timed_inputs`が`T0`までをポーリングします。`T0`のポーリングで処理するのは、時刻が`B − 1`以下の入力（前半の組）だけです。`take_due`が`now = B − 1`までの入力しか渡さないので、追加の振り分けは要りません。
3. `advance_scoring`は、`schedule_chart_audio(session, B − 1, audio)`、`apply_play_end_request`、`conditional::evaluate(session, B)`の順に呼びます。`evaluate`は`processed_time`（`T0`）と入力数を`ReplayScorePosition`として記録します。`rebind_audio`の前提（旧譜面のBGMを`B − 1`まで予約済み）は、非LEGACYと同じです。
4. ループの次のステップで、`T0`と同じmsにある`B`以降の入力（後半の組）が届きます。`T0`は処理済みなので、`process_legacy_timed_inputs`の既存の規則（`ms_of(入力時刻) <= 処理済みms`）で`applied_after`が付き、`T0`を新しい譜面で再ポーリングします。

後半の組は、遅れて届いた入力と同じ仕組みで処理します。専用の印や、分岐時刻から導く処理はありません。`previous`と`repoll_previous`の判定、`legacy_last_boundary`の数え方は、遅れた入力と共通です。1回の更新の中で前半と後半の両方を処理する場合も、ステップごとの`process_legacy_timed_inputs`の呼び出しを1回の更新として数えます。

**分岐の直前のステップの例外**

全レーンのリプレイは、msの入力がすべて揃うまでそのmsをポーリングしません（`legacy_last_tick`）。AUTOは再ポーリングしません。分岐の直前のステップだけ、次の例外があります。

- `ConditionalRuntime::legacy_poll_through`が例外の印です。`advance_scoring`は、LEGACYで`step.branch.is_some()`のステップを処理する間だけ`true`にし、処理後に`false`へ戻します。主セッションと相手で同じです。
- `legacy_last_tick`は、`legacy_poll_through`が`true`なら、リプレイの終了に達したときと同じ値（`now`を含むms）を返します。
- `legacy_replay_now`は、`legacy_poll_through`が`true`なら、終了に達したときと同じ値（そのmsの末尾）を返します。どの入力までを処理するかは`step.input_limit`が決めます。
- `legacy_auto_until`は、`legacy_poll_through`が`true`なら`now`（`step.until`）を返します。AUTOは、時刻が`step.until`以下のノートを評価前に処理します。ノートは`T0`と同じmsにあるので、判定の時刻差は変わりません。
- `legacy_poll_through`が`true`の間だけ、`ms_of(入力時刻) <= 処理済みms`のAUTO入力にも`applied_after`の境界を付け、`T0`を再ポーリングして処理します。更新が`T0`の後に分割されても、`T0`は処理済みで再ポーリングの対象になるため、AUTOのノートが落ちず、一括更新と同じポーリング（`T0`）で同じ判定になります。AUTOはリプレイに記録しないので、記録の内容は変わりません。

**記録と再生の一致**

| 項目 | 記録時 | 再生時 |
|---|---|---|
| 評価前に処理した入力 | `evaluate`が入力数を`ReplayScorePosition::input_count`に記録する | `step.input_limit`で同じ数まで処理する |
| 評価前に処理したms | `processed_time`を`ReplayScorePosition::time`に記録する | `step.until`がその時刻になり、`legacy_poll_through`でそのmsまでポーリングする |
| 後半の組 | `record_human_edge`が`applied_after`付きで記録する。記録の順序は前半の組の後になる | 記録どおりの`applied_after`で`T0`を再ポーリングする |

- 入力オフセットなどで、評価の時点の`processed_time`が`T0`より前になることがあります。この場合も、記録した`time`と`input_count`のとおりに再生します。
- LEGACYのリプレイは、分岐のある譜面では必ず`score_position`を持ちます。持たないリプレイは、`process_timed_inputs`が入力を`step.until`までに制限し、時刻が`B`より前の入力だけを評価前に処理します。

**G-BATTLEの相手**

- 相手も`advance_scoring`（`ScoringTarget::Opponent`）が評価します。`score_battle_opponent_through`で`step.until`までポーリングし、`conditional::evaluate_opponent(rival, B)`を呼びます。
- `legacy_poll_through`は、相手の`conditional`に同じ条件で設定します。
- 相手のリプレイは、相手のリプレイ自身の`score_position`に従います。AUTOの相手は、相手のスコアとゲージで分岐を選びます（`select_chart`）。
- 相手はオーディオを持たないので、`schedule_chart_audio`は呼びません。

### 分岐の評価後のAUTOの再開位置

分岐で譜面を置き換えた後、AUTOは、まだ押していない最初のノートから再開します。押したノートをもう一度押しません。

- `AutoplayController`は、`poll_until`に渡された最後の時刻を`polled_until`として持ちます。その時刻以下のノートは、入力として出し終えています。
- `select_chart`は、再開位置を`min(B, max(processed_time, polled_until) + 1µs)`にして`skip_before`を呼びます。`B`は評価時刻です。
- LEGACYでは、分岐の直前のステップでAUTOが`B − 1`までのノートを押します（`legacy_poll_through`）。`polled_until`は`B − 1`、`processed_time`は整数msの`T0`なので、再開位置は`B`になります。`processed_time`だけから求めると、`T0`より後で`B`より前のノートに戻り、同じノートを2回押します。
- 非LEGACYでは`polled_until`と`processed_time`が同じ時刻なので、再開位置は変わりません。
- シークの`skip_before`は、`polled_until`を開始位置の直前に合わせます。
- G-BATTLEのAUTOの相手も、同じ`select_chart`を通ります。

### 動的分岐の譜面の空きスロットと総ノーツ上限

動的な`#CONDITIONAL`を含む譜面では、空きスロットと総ノーツ上限を適用しません。OpenLR2互換の通常の譜面では、どちらも従来どおり適用します。

**理由**

- 空きスロットは「レーンの最後のオブジェクトの後ろ」を読むOpenLR2の挙動です。動的分岐の譜面では、評価前の譜面は暫定のDEFAULTで、レーンの最後のオブジェクトが決まっていません。分岐で実ノートが足されるレーンを、DEFAULTだけを根拠に空きスロットへ移すと、足されたノートを判定できなくなります。
- 総ノーツ上限は、処理済みノート数と譜面の採点ノーツ数の比較です。採点ノーツ数は分岐のたびに変わるので、分岐をまたいだ比較に意味がありません。空きスロットの実在しないPOORが上限を使うと、別のレーンの実ノートも判定できなくなります。
- 動的分岐はOpenLR2にない機能で、比較の対象がありません。空きスロットと上限はOpenLR2の配列の実装に由来する挙動で、BMZの仕様として動的分岐の譜面に持ち込む理由がありません。
- 分岐の評価のたびに空きスロットの状態を戻す方式は採りません。評価前に出した実在しないPOORが、スコア・ゲージ・上限に残るためです。すべての分岐の評価後に空きスロットを有効にする方式も採りません。最後の評価の前後で同じ入力の結果が変わるためです。

**判定の場所**

- 条件は`chart.metadata.conditional.is_some()`です。`judge/engine/legacy/cap.rs`に、この条件を返す関数を1つ置きます（例: `has_lane_buffer(chart)`が`conditional.is_none()`を返す）。
- `LegacyJudge`にフラグは持ちません。`select_chart`は置き換え後の譜面にも`metadata.conditional`を残すので、条件はプレイの開始から終了まで、シークの後も変わりません。
- 読み込みの`keeps_bmz_clock`とは別の関数にします。後続のPRで分岐後の譜面にOpenLR2の時計を掛けるようになっても、暫定の譜面で空きスロットを決められない事情は変わらないためです。

**適用する箇所**

| 関数 | 動的分岐の譜面での動作 |
|---|---|
| `in_free_slots` | `free_slots[lane].entered`を見る前に`false`を返す。地雷だけのレーンは空きスロットへ移らない |
| `recurse_into_free_slot` | `None`を返す。レーンの最後のノートのBADは、空きスロットへ連鎖しない |
| `LegacyJudge::capped` | `false`を返す。`press_candidate`、`judge_free_slot`、`settle_missed_notes_in_lane`、`is_exhausted`の上限の判定がすべて無効になる |

- `rebind_chart`は変更しません。動的分岐の譜面では`entered`と`used`が変化しないので、戻す状態がありません。
- 地雷だけのレーンは、最後の地雷の通過後は何も判定しません。押下は、対象のノートがないので判定なしです。分岐でノートが足されれば、通常のレーンとして判定します。
- 地雷そのものの処理（レーンの先頭として処理、早GREAT幅での被弾）は変えません。

### 経路の選択

LEGACYかどうかで経路が分かれる箇所は次のとおりです。`session/input.rs`の`uses_legacy_poll`（`JudgeEngine::is_legacy`を返す）で分けます。

| 場所 | LEGACYの経路 | 理由 |
|---|---|---|
| `frame.rs`の`advance_scoring`（リプレイの1msごとのループ） | ループに入らず、`score_primary_at(step.until)`を1回呼ぶ（`else`側） | 1msごとの繰り返しは`process_legacy_timed_inputs`の中にある。外側でも1msずつ進めると、`legacy_last_tick`の「msの入力が揃うまで待つ」規則と二重になる |
| `frame.rs`の`score_primary_at` | `score_passage`を呼ばない | 通過処理はポーリングの中で済んでいる |
| `frame.rs`の`natural_result_settled` | `session.conditional.processed_time`を使う | 上のループに入らないので、`ReplayPlayer::scored_until`は更新されない |
| `idle_ticks.rs`の`IdleTicks::new` | `None`を返す | LEGACYは無入力のmsでも全レーンをポーリングするので、省略できるtickがない |
| `frame.rs`の`score_passage`、`input.rs`の`advance_to_input`と`update_hold` | 通らない | 非LEGACYの経路。`uses_ordered_inputs`で分ける |
| `input.rs`の`process_timed_inputs` | 常に`process_legacy_timed_inputs` | 冒頭の早期リターンは非LEGACYだけに適用する |
| `frame.rs`の相手の更新 | 常に`score_legacy_opponent` | 同上 |

### ポーション

LEGACYのポーションは、地雷とは別のカーソルで処理します。

**カーソル**

- `LegacyJudge::potion_cursor`は、レーンのノート列の位置です。`next_mine_index`と同じ数え方をします。
- `next_mine_index`は、LEGACYでは地雷だけのカーソルです。`pending_mine`が地雷以外を飛ばしても、ポーションは失われません。
- 分岐で譜面を置き換えるときは、`next_mine_index`と同じ式で復元します（`potion_cursors`、`restore_potion_cursors`）。シーク（`skip_before`）では、開始時刻より前のポーションを通過済みにします。

**通過の処理**

通過は`LegacyPoll::pass_potions(chart, lane, judge_time, held)`が処理します。`legacy_poll`は、各レーンの入力の判定または`poll_legacy_lane`の後に、`LegacyPolling::pass_legacy_potions`経由でこれを呼びます。入力があるレーンとないレーンの両方で呼びます。

- ポーションの時刻を`P`（µs）とします。`t >= floor(P / 1000)`となる最初のポーリングで通過させます。
- 通過の時点で、そのレーンが押下中なら回復します。押下の状態は、そのポーリングの入力を処理した後の`lane_held(lane)`です。`keyon_started_at <= note.time`の条件は、この形で「押した時刻のms ≤ ポーションの時刻のms」と同じになります。
- 回復する場合は`PotionHitEvent`を返します。`time`は`note.time`、`recovery`は`note.damage`です。イベントの組み立ては`JudgeCore::potion_hit`で、`process_mine_passes_at`のポーションの枝と共有します。
- AUTOレーンでは、カーソルだけ進めて回復しません。
- 通過は、地雷と同じく、そのmsを最初にポーリングした時点のキーの状態で一度だけ決めます。同じmsの再ポーリングで後から届いた入力では、通過済みのポーションを判定し直しません。このため、ポーションと同じms内の入力が届く時点によって、結果が変わることがあります。保存したリプレイでは、`applied_after`によって同じ時点に再ポーリングするので、再生の結果はプレイ時と一致します。
- 反映は既存の経路（`apply_judge_outcome_with_display_time`のポーションの処理、`apply_potion`）を使います。`apply_potion`は、ゲージが0のときは回復しません。同じポーリングの前のレーンでゲージが0になった場合、後のポーションで復帰することはありません。

**地雷との順序**

- 同じレーンでは、1回のポーリングの中で「入力の判定・地雷」を先に、ポーションを後に処理します。
- 地雷は、押下が早GREAT幅に入ると、ポーションより前の時刻でも先に消費されます。カーソルが別なので、ポーションは失われません。
- ポーションはレーンの先頭を塞ぎません。`mine_head`、`legacy_press_candidate`、空きスロットの数（`legacy_lane_buffer`のオブジェクト数）、総ノーツ上限には含めません。

**非LEGACYとの違い**

非LEGACYは、µsの時刻で「入力の反映 → 地雷・ポーションの通過」の順に処理します（[KaleidBeat拡張](../../docs/kaleid.md)）。LEGACYは同じ順序を、整数msの単位で適用します。次の2つの場合だけ結果が変わります。

| 場合 | 非LEGACY | LEGACY |
|---|---|---|
| ポーションと同じmsの中で、ポーションより後に押した | 回復しない | 回復する |
| ポーションと同じmsの中で、ポーションより後に離した | 回復する | 回復しない |

この差は、整数msのポーリングに伴う意図した仕様差です。

- µsのまま保つのは、譜面の側で決まる値です。ポーションの時刻（`PotionHitEvent::time`）、回復量、分岐の評価時刻、BPM反転の時刻、HCN / HLNの保持ゲージの時刻と回数がこれに当たります。
- 整数msに丸めるのは、キーの状態です。LEGACYでは、同じms内の押下と離鍵に順序がなく、ポーリングの時点の状態だけがあります。地雷の被弾も同じ状態で決めています。
- ポーションだけをµsの順で判定すると、同じms内の地雷とポーションが、別々のキーの状態で判定されます。これを避けるため、ポーションも地雷と同じ状態で判定します。

### 再ポーリングの冪等性

同じmsを再ポーリングしたとき、通過処理は何も起こしません。新しく届いた入力の判定だけを行います。

| 処理 | 重複を防ぐ状態 |
|---|---|
| 見逃し | レーンのカーソル、`judged_notes` |
| 地雷の通過 | `next_mine_index` |
| ポーションの通過 | `LegacyJudge::potion_cursor` |
| 空きスロットへの移行 | `LegacyJudge`のレーン別状態 |
| HCNの保持ゲージ | `last_hcn_gauge_at` |
| HLNの進行 | `HlnState`の`body.last` |
| FREE ZONEの終了 | ゾーンごとの確定済み状態 |
| 分岐の評価 | 評価済みの分岐の数 |

AUTOは通常は再ポーリングしませんが、分岐の評価前のステップ（`legacy_poll_through`）だけは例外です。評価時刻`B`の前のノートが、処理済みの`T0`に属する場合に、`T0`を再ポーリングします。通過処理は冪等なので、再ポーリングで起きるのは、そのAUTOノートの判定だけです。

再ポーリングで入力がないレーンは、キーの状態を`LegacyLaneKey::Hold`または`Idle`として通過処理に渡します。押下の再判定はしません。

## 読み込み

### 方針

LEGACYのBMS / BME / BML / PMSは、BMZ拡張の有無に関係なく同じ手順で読みます。動的`#CONDITIONAL`を含む譜面だけは例外で、手順2と3を行いません（暫定）。

1. BMZの通常の読み込みで`PlayableChart`を作ります。BMZ拡張はここで解釈します。
2. `bmz_chart::import::openlr2::apply_from_bytes`で、標準のBMS要素をOpenLR2の解釈と時刻に置き換えます。
3. BMZ拡張のオブジェクトを、手順2の時計で時刻を付け直して残します。

拡張を足しただけの譜面で、標準の要素の時刻・並び順・ノートIDが変わらないことを条件にします。

### 変更箇所

| 場所 | 変更前 | 変更後 |
|---|---|---|
| `openlr2::apply_from_bytes` | `chart.metadata.conditional`があると何もしない | 変更なし（暫定）。動的`#CONDITIONAL`の譜面はBMZの時計のままにする。条件は`keeps_bmz_clock`の1関数にまとめた。[判断の記録](#判断の記録)の1を参照 |
| `openlr2_objects::rebuild` | FREE ZONEを消す | ゾーンを残す。`FreeZoneEnd`を`kept_from_bmz`に加え、`start_time` / `end_time`をOpenLR2の時計で付け直す。`inner_notes`は、作り直した後のノートIDでtick範囲から求め直す |
| 拡張オブジェクトの時刻 | 同じtickにOpenLR2のオブジェクトがある場合だけ求まる | ない場合も、その譜面のOpenLR2のBPM・STOP・小節長の解釈で求める（`time_ms_at`）。レーンを作り直さない`#FP/DSC`の譜面でも同じ（[`#FP/DSC`の譜面の拡張オブジェクトの時刻](#fpdscの譜面の拡張オブジェクトの時刻)） |
| `openlr2_objects::rebuild` | 全ペアを`mode: Some(Ln)`にし、`long_note_mode = Ln`にする | BMZの読み込みが決めたペアごとの`mode`と、`metadata.long_note_mode`を引き継ぐ。ペアは、レーンと始点のtickで対応付ける |
| `openlr2::apply` | `typed_lnobj`が空のときだけレーンを作り直す | `typed_lnobj`があっても作り直す |
| `openlr2_objects::load` | `#LNOBJ`の値だけを終点として扱う | `#CNOBJ` / `#HCNOBJ` / `#HLNOBJ`の値も終点として扱い、種別をペアに記録する |
| `preload.rs`と`score_db.rs`のLN設定の扱い | LEGACYは`LnScorePolicy::ForceLn`固定 | LEGACYの特別扱いを削除。保存キーも譜面への適用も、他のルールと同じ`LnScorePolicy`（AUTO / FORCE）で決める。[判断の記録](#判断の記録)の2を参照 |
| `preload.rs`の`transform_chart_for_play` | LEGACYのBMSには開始前の余白を足さない | 拡張があっても足さない。BMZの時計のままにする譜面（動的`#CONDITIONAL`）にだけ足す（[動的分岐の譜面の開始前の余白](#動的分岐の譜面の開始前の余白)） |

ポーション、不可視ノート、ダミーノートは、変更前から`kept_from_bmz`として残しています。

### 読み直すテキストから除く行

OpenLR2互換の読み直しに渡すテキストから、BMZが拡張ノートとして読む行を除きます。拡張ノートは、BMZの読み込みが作ったものを、従来どおり上に載せます。

除くのは、チャンネルの1文字目が`F`〜`O`、2文字目が`1`〜`9`のデータ行です（ポーション、ダミーノート、ダミーLN、ダミー地雷、ダミーポーション）。`bms_rs_adapter/kaleid.rs`の`extract`が拡張ノートとして取り出す条件と、同じ関数で判定します。

| チャンネル | BMZの読み方 | 除かない場合のOpenLR2の読み方 | 扱い |
|---|---|---|---|
| `F1`〜`F9` | 1P側のポーション | チャンネル151〜159。効果はないが、時刻の加算の区切りになる | 除く |
| `G1`〜`O9`（`G`、`I`、`K`、`M`、`O`は2P側） | ポーション、ダミー各種 | `G`以降の文字を0と読み、チャンネル1〜9になる。BGM、小節長、BPM、BGA、拡張BPM、STOPとして働く | 除く |
| `SF`〜`SI`、`ST` | FREE ZONEなど | 2文字目が数字でないので、行を読まない | 除かない |
| `17`、`27`（PMS以外） | FREE ZONE | `channelConvert`が捨てる。オブジェクトも時刻の区切りも作らない | 除かない |

- 除く処理は`bms_rs_adapter::openlr2_resolved_text`で、`#RANDOM`の解決の後に行います。行は空行に置き換え、行数を保ちます。
- `F1`〜`F9`を除くのは、時刻のずれを防ぐためです。OpenLR2は、オブジェクトの位置が変わるたびに倍精度で時刻を加算します。効果のないオブジェクトでも区切りが増えると、加算の丸めで通常ノートの時刻が変わり、整数msが1ずれることがあります。
- `17`と`27`は、拡張のない譜面にもある行です。読み直しの入力を、拡張のない譜面では1バイトも変えません。
- キーモードの判定（`lr2_scan_key_mode`）は、元のバイト列のまま行います。除く行のチャンネルは、OpenLR2の読み方では1〜9と151〜159で、キーモードを変えません。
- 除いた行の拡張ノートの時刻は、従来どおり`time_ms_at`で求めます。

### `#4K` / `#6K` / `#8K`の譜面のレーン

`#4K` / `#6K` / `#8K`を宣言した譜面では、BMZから引き継ぐ要素のレーンを、OpenLR2の並びに合わせます。

BMZの通常の読み込みは、この宣言があると`normalize_qwilight_lanes`でレーンを並べ替えます（`#8K`ならスクラッチをKEY1へ、KEY1〜KEY7をKEY2〜KEY8へ）。OpenLR2はこの宣言を読まないので、LEGACYの譜面は7鍵または5鍵になり、作り直した通常ノートは`lane_of`のレーンに置かれます。引き継ぐ要素が並べ替え後のレーンに残ると、通常ノートと1レーンずれます。標準の要素をOpenLR2と同じにする方針なので、引き継ぐ側を戻します。

- `openlr2_objects::rebuild`で、`source.metadata.key_mode`が`K4` / `K6` / `K8`のときに行います。
- 対象は、`kept_from_bmz`のノート（`kept`の添字と`NoteEvent::lane`）、`kept_pairs`の`lane`、`metadata.free_zones`の`lane`のうち、BMZの読み込みが並べ替えたものです。拡張ノートとFREE ZONEが並べ替えの対象になっているかは、種類ごとに実装で確認し、並べ替えられているものだけを戻します。
- 戻した結果の条件は、種類によらず同じです。レーン番号`n`のチャンネルに置いた要素は、通常チャンネル`1n`（2P側は`2n`）のノートがLEGACYで置かれるレーンに置きます。
- `bmz_modes`（LN種別の引き継ぎ）は、OpenLR2のレーンを`normalize_qwilight_lanes`と同じ対応で並べ替えた値で引きます。順方向の対応を使うので、逆変換のあいまいさがありません。
- レーンを戻す対応と順方向の対応は、`bms_rs_adapter.rs`の`normalize_qwilight_lanes`の隣に、1レーン分の関数として置きます。対応表を2か所に書きません。
- `#4K`と`#6K`の並べ替えは、使わない想定のレーン（`#6K`のKEY4、`#4K`のKEY3）にノートがあると、2つのレーンを1つにまとめます。その譜面の引き継ぐ要素は、宣言どおりの配置とみなして戻します。

LEGACYでない場合の読み込みと、宣言のない譜面は変わりません。

### `#FP/DSC`の譜面の拡張オブジェクトの時刻

`#FP/DSC`の譜面でも、拡張オブジェクトの時刻は`time_ms_at`で求めます。

`openlr2::apply`の`at_ext`は、同じtickにOpenLR2のオブジェクトがない拡張オブジェクトについて、レーンを作り直さない場合（`rebuild_lanes`が`false`）にBMZの時刻を返していました。OpenLR2が先頭に小節を足す譜面では、通常ノートだけが1小節分後ろへずれ、ポーションとFREE ZONEが早く来ます。

- `at_ext`から`rebuild_lanes`による分岐を除きます。同じtickにオブジェクトがなければ、常に`loaded.time_ms_at`を使います。
- 対象は、ノート、LNのペア、FREE ZONEの始点と終点です。
- `.pms`は、`apply_from_bytes`がこの処理より前に戻るので変わりません。

### 動的分岐の譜面の開始前の余白

BMZの時計のままにする譜面（動的`#CONDITIONAL`）には、LEGACYでも開始前の余白を足します。

`transform_chart_for_play`は、LEGACYのBMSに`apply_start_note_margin`を呼びません。読み直した譜面は、OpenLR2の時計が先頭の位置を決めるためです。動的`#CONDITIONAL`の譜面は読み直しを行わないので、余白のない譜面になっていました。[`docs/rule.md`](../../docs/rule.md)のとおり、この譜面はLEGACYでない場合と同じ譜面・分岐・時刻で読み込みます。

- `openlr2.rs`の`keeps_bmz_clock`を公開し、`transform_chart_for_play`の条件に使います。余白を足さないのは、LEGACYのBMSで、`keeps_bmz_clock`が`false`の譜面だけです。
- 分岐ごとの譜面は、既存の仕組み（`ConditionalProgram::margin`と`apply_fixed_start_margin`）で同じ余白になります。追加の処理は要りません。
- 後続のPRで分岐にもOpenLR2の時計を掛けるときは、`keeps_bmz_clock`を変えれば余白の扱いも揃います。

### LN種別

LEGACYでも、LN種別は既存の規則で決めます。

- 譜面が種別を定義したLN（`#LNMODE`、`#CNOBJ` / `#HCNOBJ` / `#HLNOBJ`、LNチャンネルの種別指定）は、その種別になります。
- 種別を定義していないLNは、LN設定（`LnPolicySetting`）のAUTO / FORCEで決まります。`apply_score_ln_policy_to_chart`の処理は他のルールと共通です。
- 既定のAUTO LNでは、未定義のLNは通常LNになり、OpenLR2と同じ判定になります。
- LEGACYのスコアの保存キーも、他のルールと同じ`LnScorePolicy`で決めます。既存の記録の移行はしません。選曲画面の採点ノーツ数（`expected_scored_note_count_for_policy`）とプレイ中の`scored_note_count`は一致します。

総ノーツ上限（`LegacyJudge::note_current`と比べる値、`scored_cap`）と、OpenLR2の既定TOTAL（`openlr2_default_gauge_total`）には、実効のLN種別を反映した採点ノーツ数（`scored_note_count`）を使います。CN / HCNの終点は1ノーツとして数えます。

### スコアの保存キーに使う値

スコアの保存キーは、読み直す前の譜面のキーモードとLNの構成から作ります。選曲画面が参照するキーと同じ値にするためです。

選曲画面とF2の表示は、ライブラリDBの`chart.mode`と`chart.ln_profile`（通常の読み込みの値）でキーを作ります。プレイ時のキーを読み直した後の譜面から作ると、次の譜面でキーが食い違います。

| 譜面 | 通常の読み込み | 読み直した後 | 食い違う値 |
|---|---|---|---|
| 空の2P側の行（`#00121:00`）がある7鍵 | 7鍵 | 14鍵 | DOUBLEオプションの区分（BATTLE） |
| `#8K` / `#6K` / `#4K`の譜面 | 8鍵 / 6鍵 / 4鍵 | 7鍵または5鍵 | 同上 |
| 負のSTOPで、終点のオブジェクトが始点の1ms前に来る譜面 | LNなし | 種別が未定義のLNあり | `LnScorePolicy`（FORCE CNなどで変わる） |

- `apply_legacy_source_timing`は、読み直しの前に`import.chart.metadata.key_mode`と`ChartLnProfile::from_chart(&import.chart)`を取り、`transform_chart_for_play`へ渡します。LEGACYでない場合と、読み直しを行わない場合は渡しません。そのときの動作は変更前と同じです。
- LNの構成: `course_score_ln_policy`に渡す値と、`TransformedPlayChart::source_ln_profile`を、読み直す前の値にします。求めた`LnScorePolicy`は、キーと`apply_score_ln_policy_to_chart`の両方に使います。LN設定に従う扱い（[判断の記録](#判断の記録)の2）は変わりません。読み直しで増えたLNは、LNのない譜面の方針（`ForceLn`）で通常LNになり、OpenLR2と同じ判定になります。
- キーモード: キーのDOUBLEオプションの区分を、読み直す前のキーモードで求めます。式は選曲画面の`play_skin_score_key`と同じにします（`battle_presentation`、鍵数変換の有無、`normalize_for_key_mode`）。
- 譜面の加工（鍵数変換、DOUBLEオプション、配置オプション、`TransformedPlayChart::source_key_mode`）は、読み直した後のキーモードのままです。判定とスコアの計算は変わりません。
- 譜面に実際に適用したDOUBLEオプションの区分が、キーの区分と違う場合は、スコアを保存しません（`score_save_disabled`）。BATTLEでない結果をBATTLEの区分に、BATTLEの結果を通常の区分に保存しないためです。食い違うのは、上の表の1行目と2行目の譜面でBATTLEを選んだ場合です。
- 結果画面とコースの経路で、プレイ中の譜面からキーを作り直している箇所（`play_finish.rs`、`play_loop.rs`の`ChartLnProfile::from_chart(&session.chart)`）がLEGACYのプレイで使われる場合は、同じ値を渡します。

## LNの判定

### 判定幅

LEGACYの判定幅は`judge/window.rs`の`legacy_window(percent)`で決まります。

| RANK | PGREAT | GREAT | GOOD | BAD |
|---|---:|---:|---:|---:|
| VERY HARD | 8ms | 24ms | 40ms | 200ms |
| HARD | 15ms | 30ms | 60ms | 200ms |
| NORMAL | 18ms | 40ms | 100ms | 200ms |
| EASY | 21ms | 60ms | 120ms | 200ms |

CN / HCNの終点の判定幅は、LR2orajaの終点の方式（`lr2oraja_long_note_end_judge_window`: PGREAT・GREAT・GOODの幅をすべて同じにする）を、この表のGOOD幅に当てはめます。

| RANK | 終点のPGREAT | 終点のBAD | 範囲外 |
|---|---:|---:|---|
| VERY HARD | ±40ms | ±200ms | POOR |
| HARD | ±60ms | ±200ms | POOR |
| NORMAL | ±100ms | ±200ms | POOR |
| EASY | ±120ms | ±200ms | POOR |

`judge/window.rs`の`legacy_judge_windows`が、`long_note_end`と`long_scratch_end`を次の値にします。EXPAND JUDGEとコース制約の倍率は、この後で`apply()`が掛けます。

- PGREAT幅 = GREAT幅 = GOOD幅 = `legacy_window(percent)`のGOOD幅
- BAD幅 = 200ms
- 空POORの幅 = なし
- `long_note_release_margin_us` = `long_scratch_release_margin_us` = 0

通常LNの終点の猶予（`legacy_ln_margin_us`）は、始点の窓（`note` / `scratch`）から求めます。終点の窓をCN / HCN用に変えても、通常LNの値はGOOD幅のままです。

### 種別ごとの仕様

| 種別 | 始点 | 終点 | 保持中 |
|---|---|---|---|
| 通常LN | LEGACY規則 | OpenLR2互換。終点 − GOOD幅より早く離すとBAD、それ以外は始点の判定 | なし |
| CN | LEGACY規則 | LR2oraja方式。上の表の幅で判定 | なし |
| HCN | LEGACY規則 | CNと同じ | LR2orajaと同じHCN（`session/hcn.rs`）。押し直しも同じ |
| HLN | [KaleidBeat拡張](../../docs/kaleid.md)の既存仕様 | 同左 | 同左 |

**始点（通常LN / CN / HCN）**

- レーンの先頭にあるときだけ押せます（`legacy_press_candidate`）。
- 時刻差は整数ms（`legacy_offset`）で、上のRANK別の幅で判定します。
- 見逃しは`legacy_note_expired`で判定します。始点はGOOD幅を過ぎた時点でPOORです。
- CN / HCNの始点を見逃すと、終点も同時にPOORにします（`settle_missed_notes_in_lane`）。
- 始点のBADは、早押しでだけ出ます。遅い側はGOOD幅を過ぎた時点で見逃しになり、BADにはなりません。CN / HCNは、BADの始点でも保持を始め、終点を終点の窓で判定します。

**終点（CN / HCN）**

- 時刻差は`legacy_offset(離した時刻, 終点の時刻)`の整数msです。
- `long_end_window`の窓を`classify_normal_delta`に渡して判定します。GOOD幅以内はPGREAT、200ms以内はBAD、それ以外はPOORです。
- 早離しの猶予は0です。早いBAD / POORはその場で確定し、`PendingLongRelease`には入りません。
- 離さずに終点 + 200msを過ぎるとPOORです（`process_misses_at_filtered`）。
- スクラッチのBSSは既存の規則（同方向のReleaseで終点を判定し、逆方向のPressを30ms抑止）を使います。

**HCNの保持**

- `apply_hcn_gauge`と`hcn_ticks`をそのまま使います。始点から200msごとに、保持中は回復、離している間はダメージです。
- 増減量は`apply_hcn_hold`（GREATの0.5倍）と`apply_hcn_drain`（BADの0.5倍）を、LEGACYのゲージ規則で計算します。
- 押し直しと、本体中の空POORの抑止は、LR2orajaのときと同じです。

**HLN**

- 状態遷移、判定、ゲージ、終端音は[KaleidBeat拡張](../../docs/kaleid.md)の表のとおりです。`advance_hln`と`update_hln_input`は非LEGACYと共通です。
- 始点は`legacy_press_candidate`の対象にしません（`is_hln_head`）。`settle_missed_notes_in_lane`は、HLNの始点で止まります。

## 入力の種類

### 共通の経路

Human、Replay、AUTOは、同じ`process_legacy_timed_inputs`と`legacy_poll`を通ります。主セッションとG-BATTLEの相手も同じ関数を使い、結果の反映先だけを`LegacyPolling`の実装で切り替えます。

| 種類 | 入力の取り方 | 判定 |
|---|---|---|
| Human | `take_human_scoring_inputs`。遅れた入力は`applied_after`を付けて再ポーリング | `judge_legacy_edge` |
| Replay | `ReplayPlayer::poll_timed_until`。`applied_after`は記録のまま | `judge_legacy_edge` |
| AUTO | `AutoplayController::poll_until`（`legacy_auto_until`まで） | `judge_auto_note` |

`LegacyPolling`の実装は、`GameSession`と`LegacyOpponent`の2つのままです。ポーリングの手順は`legacy_poll`の1関数に置き、実装ごとに複製しません。

### AUTOの直接判定

AUTOレーンは、手動入力の判定経路を通りません。`judge_auto_note`（`judge/engine/legacy/auto.rs`）が、対象の実ノートをノートIDで指定して判定します。

**構造**

`process_press_once`を、候補の選択と、選んだ候補の反映の2つに分けます。

| 関数 | 内容 | 呼び出し元 |
|---|---|---|
| `process_press_once` | スクラッチの逆方向Pressの抑止、保持中の押し直し、候補の選択（`press_candidate` / `select_press_candidate`）を行い、`apply_press_candidate`を呼ぶ | 手動入力とリプレイ |
| `apply_press_candidate` | 候補のノートに判定を付ける。LNの保持の開始、HLNの始点、FREE ZONE、キー音を含む | `process_press_once`と`judge_auto_note` |

`judge_auto_note`のPressは、次の順で処理します。

1. 対象より前の地雷を、被弾なしで通過させます（`pass_mines_before_auto_note`）。
2. レーンの次の未判定の採点ノートを取ります（`next_unjudged_press_reference_note`）。
3. そのノートの時刻がAUTOの入力時刻と違う場合、またはノートがない場合は、何も判定せずに戻ります。空POORも出しません。デバッグビルドでは`debug_assert!`で検出します。
4. 候補を`PressCandidate { note_id, judge: PGreat, delta: 0 }`として作り、`apply_press_candidate`を呼びます。

AUTOのReleaseは`process_release`を呼びます。終点の時刻差は0なので、終点の窓によらずPGREATです。

LNの保持、HLN、FREE ZONEの処理は`apply_press_candidate`と`process_release`にあり、手動入力と共有します。

**AUTOに適用されないもの**

AUTOは候補の選択を行わないので、手動入力のための次の処理を通りません。`LegacyJudge::press_candidate`の`InputSource::Auto`の特別扱いは削除します。

| 手動入力の処理 | ある場所 | AUTOが通らない理由 |
|---|---|---|
| 空きスロット | `process_press`、`in_free_slots` | `judge_auto_note`は`process_press`を呼ばない。AUTOレーンの`in_free_slots`は常に`false` |
| 総ノーツ上限 | `press_candidate` | 候補を選択しない |
| スクラッチの上下方向の統合 | `legacy_poll` | AUTOの入力は統合の対象から除く |
| スクラッチの逆方向Pressの抑止 | `process_press_once`の前半 | 前半を通らない |
| 地雷の先頭 | `process_press`、`process_mine_head` | `process_press`を呼ばない。手前の地雷は手順1で通過させる |
| BADの連鎖 | `process_press`、`recursive_single` | `process_press`を呼ばない。判定は常にPGREAT |
| 空POOR | 候補の選択 | 候補を選択しない |
| 期限切れの先頭のPOORによる入力の消費 | `process_press` | `process_press`を呼ばない |
| 保持中の押し直し | `process_press_once`の前半 | 前半を通らない |

**判定の内容**

- 判定はPGREAT、時刻差は0です。`note_current`を1進めます。
- 通常LNは、終点の時刻のポーリングでPGREATを1回出します。CN / HCNは始点と終点をそれぞれPGREATにします。
- 総ノーツ上限で除外しません。実ノートだけを数えるので、上限を超えません。

AUTOレーンの通過処理には、次の制限があります。

- 空きスロットへ移行しません。`in_free_slots`は、AUTOレーンでは常に`false`を返します。
- 期限切れのPOORで入力を消費する処理（`process_press`の該当部分）を通りません。
- 地雷は被弾しません。キーの状態は常に`LegacyLaneKey::Idle`として扱います。
- ポーションは回復しません。FREE ZONEはPGREATで確定します。どちらも[KaleidBeat拡張](../../docs/kaleid.md)の既存仕様です。

AUTOレーンは`JudgeCore::auto_lanes`で判定します。`start_legacy_polls`が、更新ごとに`AutoplayController`の対象レーンから設定します。分岐で`AutoplayController`が変わっても追従します。

### 地雷だけのレーンの不具合（P2）

変更前は、地雷だけのレーンでAUTOが空きスロットへ入り、実在しないノートをPOORで採点していました。その結果`note_current`が総ノーツ数に達し、別のレーンの実ノートが上限で除外されていました。

上のAUTOレーンの制限（空きスロットへ移行しない、上限で除外しない）で解消しました。主セッションと独立AUTOの相手は同じ`legacy_poll`を通るので、同じ修正が両方に効きます。

### 部分AUTO

- G-BATTLEの2P表示レーンなど、`AutoplayController::for_lanes`の対象レーンは、全AUTOと同じ直接判定を使います。
- AUTO SCRATCHとBATTLE ASは、スクラッチのノートを`move_auto_scratch_notes_to_background`で採点対象から外します。対象レーンに採点ノートは残りません。AUTOレーンの制限により、空きスロットにも入りません。
- 同じポーリングで、AUTOレーンと人間のレーンは`LEGACY_LANE_ORDER`の順に処理します。ゲージへの反映順もこの順です。

### リプレイの再現性

- リプレイは人間の入力だけを記録します。AUTOレーンの判定は、譜面とポーリング時刻だけで決まるので、記録なしで再現します。AUTO SCRATCHは、リプレイの再生では掛けません（他のルールと同じ）。
- 分岐の境界の前後は、`ReplayScorePosition`と`applied_after`の記録で再現します（[分岐の評価](#分岐の評価)）。
- 一括更新と分割更新で、判定・スコア・ゲージ・イベント時刻が一致します。例外は、ポーションと同じms内の人間の入力だけです（[ポーション](#ポーション)）。

### リプレイのレーン射影（7to9）

7to9の7KEYSルールのリプレイは、ポーリングの最初に射影し、射影した後のレーンで処理します。

7KEYSルールは、9鍵に変換した譜面の入力を、元の7鍵のレーンで記録します（`ReplayLaneProjection::record_to_source`）。再生では`project_replay_input`が9鍵のレーンへ戻します。`legacy_poll`が記録のレーンのまま入力を振り分けると、元がスクラッチの入力が`LEGACY_LANE_ORDER`の先頭で判定され、スクラッチの統合（`legacy_scratch_edge`）が掛かり、本来のレーンは入力なしとして処理されます。

- `LegacyPolling`に、そのポーリングの入力を射影する処理（`project_legacy_edges`）を足します。`legacy_poll`は、`integrate_legacy_holds`より前にこれを呼び、射影した後のレーンで振り分けます。
- 主セッションは、`InputSource::Replay`の入力を、`group`の並びのまま1つずつ`project_replay_input`に通します。`take_legacy_edge`では射影しません。相手（`LegacyOpponent`）は射影を持たないので、何もしません。
- 人間の入力の記録（`record_human_edge`）は、`take_legacy_edge`のままです。
- 再ポーリング（`applied_after`）も1回のポーリングなので、その入力をその回の最初に射影します。

射影は判定の状態を見ます。元がスクラッチのPressは、未判定のノートと未通過の地雷のうち時刻が最も近いもののレーンを選び（`closest_pending_scratch_lane`）、Releaseは直前のPressのレーンを使います（`active_playback_scratch_lane`）。LEGACYでは次のように決めます。

- 射影が見る判定の状態は、そのポーリングを始める時点のものです。同じポーリングの判定の結果には依存しません。射影をすべて終えてから、最初のレーンを処理します。
- `active_playback_scratch_lane`は、射影した入力の順に更新します。同じポーリングにReleaseとPressがあれば、Releaseは前のレーン、Pressは新しく選んだレーンになります。
- Pressの時点で`active_playback_scratch_lane`があるとき（前のPressのReleaseがまだ来ていないとき）は、そのレーンを候補から除きます。記録時に別のボタンが押されているためです。候補が残らなければ、除かずに選びます。この規則はLEGACYだけに掛けます。
- Releaseの行き先は、押されている射影先のレーン（そのポーリングで先に射影したPressを含む）のうち、進行中のLN（始点を取って終点が未判定）があるレーンが1つだけのときは、そのレーンです。それ以外は、従来どおり`active_playback_scratch_lane`のレーンです。複数のレーンにLNがあるときは、記録からは行き先を復元できません。射影した後は、まだ押されている射影先のレーンがあれば、それを`active_playback_scratch_lane`にします。
- スクラッチの統合は、射影した後のレーンがスクラッチの入力にだけ掛かります。7KEYSルールで9鍵のレーンへ射影した入力には掛かりません。

LEGACYでない場合は、`project_replay_input`を入力ごとの判定の直前に呼ぶ動作のままです。2つのボタンを同時に押し続けた区間をReleaseで区別できない点は、LEGACYでない場合と同じ既存の制約です。

## ゲージとBP

| 対象 | 担当 |
|---|---|
| 判定によるゲージの増減 | `GaugeState::apply_judge`。LEGACYは`LegacyGaugeRule`（`legacy_gauge_rule`） |
| 地雷のゲージとBP | `session/judgement.rs`の`apply_mine_hit`（`apply_mine`と`ScoreState::record_legacy_mine_hit`） |
| HCNの保持 | `apply_hcn_hold` / `apply_hcn_drain` |
| HLNの保持 | `HoldGaugeEvent`を既存の経路で反映 |
| ポーション | `apply_potion`（`legacy_hp`に対応済み） |
| 閉店 | `finish_legacy_poll`が全レーンの処理後に確認 |

- 判定エンジン（`JudgeCore` / `LegacyJudge`）は結果のイベントを返すだけで、ゲージとスコアを触りません。
- 地雷の反映は`apply_mine_hit`の1関数で、ゲージとBPをまとめて行います。主セッション、2P表示レーン（`display_only`）、G-BATTLEの相手（`apply_battle_opponent_outcome`）の3か所が、この関数を呼びます。
- 変更前は2P表示レーンの経路でBPを数えていませんでした。この集約で直りました。
- BPとCBは`ScoreState::bp()` / `cb()`で求めます。
- AUTOレーンは地雷を被弾しないので、BPもゲージも変わりません。

## 影響範囲

### 非LEGACY

Beatoraja / LR2oraja / DX MODEの動作は変えていません。

- `StandardJudge`の処理は、変更前の非LEGACYの経路をそのまま移したものです。
- `apply_timed_inputs`、`InputScoring`、`conditional::advance_time`、`next_scoring_step`、`score_passage`の動作は変えていません。
- 共有する処理（CN / HCN、HLN、FREE ZONE、ポーション）は、非LEGACYから呼んだときの結果を変えていません。
- LEGACYは比較ルールを併用しません（`build.rs`の`compare`）。

### IRとランキング

LEGACYのスコアは、IRへの送信とランキングの照会の対象外です。次の箇所で除いており、このPRの構造見直しでは変更していません。

- `crates/bmz-player/src/ir/ranking.rs`、`ir_cmd/ranking.rs`、`screens/select_ir.rs`
- `crates/bmz-player/src/ir/backfill.rs`、`app/course_flow/ir.rs`、`screens/play_finish.rs`

### 保存済みのリプレイ

| リプレイの種類 | 影響 |
|---|---|
| 非LEGACY | なし |
| LEGACY、拡張・CN / HCN・BPM反転のない譜面 | なし。同じ判定を再現する |
| LEGACY、上記のどれかを含む譜面 | 時間進行と読み込みが変わるので、再生結果が変わることがある |

3行目は、互換処理も移行もしません（[判断の記録](#判断の記録)の7）。保存キーがLN設定に従うようになったので、`ForceLn`以外のLN設定で保存した変更前のLEGACYの記録は、同じ設定では検索されなくなります。こちらも移行しません。

## コミットの構成

構造見直しは、次の順のコミットに分けています。各コミットで`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test`を通しています。

| 順 | 内容 | 動作の変化 |
|---|---|---|
| 1 | `LegacyJudge`の切り出し（[型と境界](#型と境界)） | なし |
| 2 | 時間進行の統一。`Progression`、分岐の直前の例外、保持の積分、ポーションの通過 | 拡張・CN / HCN / HLN・BPM反転を含むLEGACYの譜面が1msポーリングで進む |
| 3 | AUTOの分離（`judge_auto_note`、`auto_lanes`） | 地雷だけのレーンの不具合（P2）が直る |
| 4 | 拡張を1msポーリング上で処理。読み込み、CN / HCNの終点の窓、地雷の反映の集約 | FREE ZONEと種別付きのLNがLEGACYで有効になる。2P表示レーンの地雷のBPが直る |
| 5 | スコアの保存キーをLN設定に合わせる | 種別を定義していないLNがLN設定に従う |
| 6 | 検証テストの追加と文書の更新 | なし |

意図して期待値を変えた既存のテストは、各コミットのメッセージに理由を書いています。

## テストの条件

### 共通の条件

- RANKはNORMAL（PGREAT 18ms / GREAT 40ms / GOOD 100ms / BAD 200ms）、ゲージはHARDを既定にします。
- 時刻はmsです。レーンは7鍵のSPで、KEY1〜KEY7とスクラッチです。
- 各テストは、次の3通りの更新で実行し、判定の列（ノートID・判定・時刻差・イベント時刻）、スコア、ゲージ、最終状態が3通りで一致することを確認します。

| 更新 | 進め方 |
|---|---|
| 一括 | 終了時刻まで1回で進める |
| フレーム分割 | 16.667msずつ進める |
| ms未満の分割 | 0.4msずつ進める（同じmsの再ポーリングが起きる） |

- ポーションと同じms内に人間の入力があるテスト（X9、X10）だけは、一括更新で期待値を確認し、分割更新では記録したリプレイの再生が一致することを確認します。

テストは次のファイルにあります。テスト名は、下の表のIDで始まります。

| ID | ファイル |
|---|---|
| T、X | `crates/bmz-gameplay/src/session/tests/legacy_progression.rs`（X15は`legacy.rs`） |
| A | `crates/bmz-gameplay/src/session/tests/legacy_auto.rs` |
| C、G | `crates/bmz-gameplay/src/session/tests/legacy_long_end.rs`、`legacy_hold.rs` |
| L1〜L3、L7 | `crates/bmz-chart/src/import/openlr2.rs` |
| L4〜L6 | `crates/bmz-player/src/screens/play_session/preload.rs` |
| R | `crates/bmz-gameplay/src/session/tests/legacy_replay.rs` |
| P | `crates/bmz-gameplay/src/session/tests/legacy_seven_to_nine.rs` |
| L11〜L15 | `crates/bmz-chart/src/import/openlr2.rs` |
| L16、L17、K | `crates/bmz-player/src/screens/play_session/preload.rs` |

### 基本の譜面と入力

次の譜面`S`と入力`I`を、複数のテストで使います。

| レーン | ノート |
|---|---|
| KEY1 | 1000、2000、3000 |
| KEY2 | 1500 |
| スクラッチ | 2500 |

| 入力`I` | 期待する判定 |
|---|---|
| KEY1 Press 1010 / Release 1050 | 1000のノートがPGREAT（+10ms） |
| KEY2 Press 1650 / Release 1700 | 1500のノートがBAD（+150ms） |
| KEY1 Press 2030 / Release 2070 | 2000のノートがGREAT（+30ms） |
| KEY1 Press 3090 / Release 3130 | 3000のノートがGOOD（+90ms） |
| スクラッチは入力なし | 2500のノートが見逃しPOOR |

期待値は、PGREAT 1 / GREAT 1 / GOOD 1 / BAD 1 / POOR 1、EX 3、BP 2です。

### T: 通常の譜面と拡張を足した譜面の一致

`S`と、`S`に拡張を1つ足した譜面で、入力`I`を与えます。`S`にあるノートの判定の列（ノートID・判定・時刻差・イベント時刻）と消費順が、`S`単独の結果と一致することを確認します。

| ID | 足す拡張 |
|---|---|
| T1 | ポーション（KEY7、1200） |
| T2 | FREE ZONE（KEY6、4000〜4500） |
| T3 | CN（KEY5、5000〜6000） |
| T4 | HCN（KEY5、5000〜6000） |
| T5 | HLN（KEY4、5000〜6000） |
| T6 | ダミーノート（KEY7、1000）と不可視ノート（KEY7、2000） |
| T7 | `#CONDITIONAL`（評価時刻7000、どちらの分岐もKEY3に8000のノート1つ） |
| T8 | BPM反転（10000。`S`のノートより後） |

足したオブジェクトには入力を与えません。足した側の判定（見逃しPOORなど）は比較から除きます。

### L: 読み込み

BMSのテキストから読み込んで確認します。

| ID | 譜面 | 期待値 |
|---|---|---|
| L1 | 通常ノート、BPM変化、STOP、小節長の変更を含むBMSと、それにポーションを1つ足したBMS | 通常ノートの時刻（µs）、`legacy_note_ms`、ノートID、レーン内の順序が両方で同じ |
| L2 | L1の基本のBMSに、FREE ZONEを足したBMS | 同上。`metadata.free_zones`が1件残り、`inner_notes`がゾーン内の通常ノートのIDを指す |
| L3 | `#LNOBJ`のLNと`#CNOBJ`のLNを1本ずつ含むBMS | 前者のペアの`mode`は未定義、後者は`Cn`。始点と終点の時刻はOpenLR2の時計 |
| L4 | LNチャンネルのLNを含むBMS、LN設定AUTO LN | 実効の種別は通常LN。総ノーツ数はLNを1と数える |
| L5 | L4と同じBMS、LN設定FORCE CN | 実効の種別はCN。総ノーツ数は始点と終点を別に数える |
| L6 | `#LNMODE 2`のBMS、LN設定AUTO LN | 実効の種別はCN |
| L7 | 拡張を含むLEGACYのBMS | `metadata.start_note_margin`が0 |

次のL8〜L10は、拡張の行がOpenLR2の読み直しに入らないことを確認します。`#BPM01 240`、`#STOP01 48`、`#WAV01`を定義した譜面を使います。

| ID | 譜面 | 期待値 |
|---|---|---|
| L8 | 通常ノートを含むBMSと、それに`#001H8:01`、`#001H9:01`、`#001H2:02`、`#001H3:80`、`#001H1:01`、`#001H4:01`、`#001J1:0101`、`#001G1:01`を足したBMS | 通常ノートの時刻（µs）と`legacy_note_ms`、BPM・STOP・小節長のイベント、BGMのイベント、BGAのイベント、キーモード、総ノーツ数が両方で同じ。足した行は、ダミーノートとポーションとしてだけ現れる |
| L9 | `#BPM 180`、1小節目の3/8の位置に通常ノートを置いたBMSと、それに`#001F1:000100`（1/3の位置のポーション）を足したBMS | 通常ノートの`legacy_note_ms`と時刻が、ポーションの有無でビット単位で同じ。ポーションの時刻はOpenLR2の時計で求めた値（0小節目のノートによる1小節の挿入があるので、ノートは1333.33+500.0ms、ポーションは1333.33+444.44ms） |
| L10 | 拡張のない譜面に`#00117:01`と`#001SF:01`を含むBMS | 読み直しに渡すテキストが、除く処理の前後で同じ |

### C: CN / HCN / HLN

KEY1に1000〜2000のロングノートを1本置きます。始点は1000でPress（PGREAT）します。

| ID | 種別・RANK | Releaseの時刻 | 終点の期待値 |
|---|---|---|---|
| C1 | CN・NORMAL | 1900 | PGREAT |
| C2 | CN・NORMAL | 1899 | BAD（その場で確定） |
| C3 | CN・NORMAL | 1800 | BAD |
| C4 | CN・NORMAL | 1799 | POOR |
| C5 | CN・NORMAL | 2100 | PGREAT |
| C6 | CN・NORMAL | 2101 | BAD |
| C7 | CN・NORMAL | 離さない | 2201のポーリングでPOOR |
| C8 | CN・VERY HARD | 1960 / 1959 | PGREAT / BAD |
| C9 | CN・HARD | 1940 / 1939 | PGREAT / BAD |
| C10 | CN・EASY | 1880 / 1879 | PGREAT / BAD |
| C11 | HCN・NORMAL | 1900 | PGREAT。保持ゲージの回復の回数と時刻が、同じ譜面・入力のLR2orajaと同じ |
| C12 | HCN・NORMAL | 1300でRelease、1500で再Press、2000でRelease | 保持ゲージの回復・ダメージの回数と時刻が、同じ譜面・入力のLR2orajaと同じ。量はLEGACYのゲージ規則 |
| C13 | 通常LN・NORMAL | 1900 / 1899 | 始点の判定（PGREAT） / BAD |
| C14 | CN・NORMAL、始点を押さない | 入力なし | 1101のポーリングで始点と終点がともにPOOR |
| C15 | HLN・NORMAL | [KaleidBeat拡張](../../docs/kaleid.md)の状態遷移表の各行 | 非LEGACYと同じ判定とゲージイベント。ゲージ量はLEGACYのゲージ規則 |
| C16 | CN・NORMAL、始点を850でPress（早いBAD） | 1900 / 1899 | PGREAT / BAD。BADの始点でも保持を始める |
| C17 | CN・NORMAL、始点を1150でPress | 1900 | 始点と終点がともにPOOR（始点は1101で見逃し済み） |

C1〜C10の終点の時刻差は整数msで求めます。Releaseの時刻に0.999msを足しても結果が変わらないことを確認します。

### X: 同時刻と再ポーリング

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| X1 | KEY1にポーション1000、KEY2にノート1000。KEY1を900から押し続け、KEY2を1000.2でPress | ポーションの回復が1回、KEY2はPGREAT |
| X2 | X1と同じ譜面。更新を1000.0、1000.5の順に行い、2回目の更新でKEY2のPress（時刻1000.2）を届ける | 1000msを再ポーリングする。ポーションの回復は合計1回 |
| X3 | KEY1にHCN 1000〜2000、KEY2にノート1200。KEY1を1000から保持。更新を1200.0、1200.4の順に行い、2回目でKEY2のPress（時刻1200.1）を届ける | 1200の保持ゲージの回復は1回。KEY2はPGREAT |
| X4 | KEY1に地雷1000、KEY2にノート1000。KEY1を900から保持。X2と同じ更新 | 地雷の被弾は1回。BPは1 |
| X5 | KEY1にFREE ZONE 1000〜1500、内側にノート1200。KEY1を1200でPress、KEY2のノート1200を1200.3でPress（遅れて届ける） | FREE ZONEの確定は1回。KEY2はPGREAT |
| X6 | `#CONDITIONAL`の評価時刻が1000.5。分岐Aを選ぶとKEY1に1001のノートが現れる（評価時刻より前の分岐差は取り込みで禁止されるため、1001に置く）。KEY1を1000.2と1000.7でPress | 1000.2の入力は旧譜面で処理し、1000.7の入力は新譜面で判定する |
| X7 | BPM反転1000、KEY1にノート980。KEY1を1025でPress | 折り返した時刻975で判定し、PGREAT（−5ms）。イベント時刻は1025 |
| X8 | 入力オフセットを−20msにして`S`と`I`を実行。T1〜T5の譜面でも実行 | オフセット0で入力時刻を20ms早めた場合と同じ判定。一括と分割で一致 |
| X9 | KEY1にポーション1000.5。KEY1を1000.7でPressして保持 | 1000msのポーリングで回復する（1回） |
| X10 | KEY1にポーション1000.0。KEY1を900から保持し、1000.3でRelease | 回復しない |
| X11 | KEY1にポーション1000、地雷1005、ノート3000。KEY1を980でPressして保持し、2000でRelease | 980のポーリングで地雷に被弾（BP 1）、1000のポーリングでポーションが回復（1回）。ポーションは失われない |
| X12 | KEY1にポーション1000、KEY1にノート1000。KEY1を1000でPressして保持 | ノートがPGREAT、ポーションが回復。ゲージへの反映はノート、ポーションの順 |
| X13 | HARDゲージを残りわずかにし、KEY1に地雷1000（ゲージが0になる量）、KEY2にポーション1001、両方のレーンに後続のノート3000。両方を900から保持 | 保持中の地雷は、地雷の時刻より後の最初のポーリング（1001）で被弾する。1001のポーリングで地雷が先にゲージを0にし、ポーションでは回復しない。1001のポーリングの後に閉店 |
| X14 | `#CONDITIONAL`の評価時刻が1000.5、両分岐ともKEY1に1000のノート。KEY1を1000.2でPress、KEY2（1000のノート）を1000.7でPress。Humanで記録し、全レーンのリプレイで再生する | 記録の`score_position`は`time` 1000ms、`input_count`はKEY1のPressまで。KEY2のPressは`applied_after`付き。再生の判定の列が記録時と一致。3通りの更新で一致 |
| X15 | X14の譜面で全AUTO。分岐前の譜面のKEY3に1000.3のノート | KEY3のノートを評価前（1000msのポーリング）にPGREATで判定する |
| X16 | X14をG-BATTLEの相手のリプレイとして再生する | 相手の判定の列が、X14の主セッションと一致 |

| X17 | X14の譜面で全AUTO。KEY3に1000.3のノートと、共通の2000のノート | KEY3の判定イベントは2つで、どちらもPGREAT。1000.3のノートのPressは1回だけ（キー音の予約が1回）。デバッグビルドで`debug_assert!`が発火しない |
| X18 | X14の譜面で全AUTO、LN設定CN。KEY3に1000.3〜1800のCN | 始点のPGREATが1回、終点のPGREATが1回。保持が途中で切れない |
| X19 | X17の譜面を、G-BATTLEの独立したAUTOの相手で実行する | 相手の判定の列がX17の主セッションと一致 |

X11とG1でレーンに後続のノートを置くのは、地雷だけのレーンの空きスロットの判定を比較に混ぜないためです。

次のL11〜L15は、レーンを並べ替える宣言と`#FP/DSC`の譜面で、引き継ぐ要素の位置を確認します。

| ID | 譜面 | 期待値 |
|---|---|---|
| L11 | `#8K`の譜面。チャンネル`11`の通常ノートと、同じレーン番号の不可視ノート（`31`）、ポーション（`F1`）、ダミーノートを別の位置に置く | キーモードは7鍵。4つのノートがすべてKEY1にある |
| L12 | `#8K`の譜面。FREE ZONEと、それと同じレーンで内側にある通常ノート、チャンネル`51`のLN（`#LNMODE 2`） | FREE ZONEの`lane`が内側の通常ノートのレーンと同じで、`inner_notes`がそのノートを指す。LNはKEY1にあり、ペアの`mode`が`Cn` |
| L13 | L11とL12の譜面から`#8K`を`#6K`（チャンネル`15`を使う）、`#4K`（チャンネル`14`を使う）に替えた譜面 | 引き継ぐ要素が、同じレーン番号の通常ノートと同じレーンにある |
| L14 | `#FP/DSC`の譜面（`#BPM 120`）。通常ノートと、その2拍後（1000ms後）のポーション、同じ位置から始まるFREE ZONE | ポーションとFREE ZONEの始点の時刻が、通常ノートの時刻+1000ms。修正前は通常ノートの1000ms前 |
| L15 | L14の譜面から`#FP/DSC`を除いた譜面と、`.pms`にした譜面 | 修正の前後で、すべてのノートの時刻が同じ |

次のL16とL17は、動的`#CONDITIONAL`の譜面の余白を確認します。最初のノートを0.5秒の位置に置いたBMSを使います。

| ID | 手順 | 期待値 |
|---|---|---|
| L16 | 動的`#CONDITIONAL`のBMSを、LEGACYとBeatorajaで読み込む | `metadata.start_note_margin`が両方で同じ（500ms）。全ノートの時刻、`ConditionalProgram::margin`、分岐を選んだ後の譜面のノートの時刻が両方で同じ |
| L17 | L16のBMSから`#CONDITIONAL`を除いた譜面を、LEGACYで読み込む | `metadata.start_note_margin`が0（L7と同じ） |

### R: リプレイ、G-BATTLE、途中閉店

T1〜T5、T7、T8の各譜面と入力`I`で確認します。

| ID | 手順 | 期待値 |
|---|---|---|
| R1 | Humanでプレイして記録し、同じ譜面でリプレイを再生する | 判定の列・スコア・ゲージ・`applied_after`が一致 |
| R2 | R1のリプレイを、途中（2500）で終了した記録として再生する | 終了時刻のmsまでの入力をすべて処理し、それ以降を処理しない |
| R3 | R1のリプレイを1000.5へシークしてから再生する | 先頭から再生した場合と、シーク位置以降の判定が一致 |
| R4 | G-BATTLEの相手にR1のリプレイを使う（`legacy_battle_host`） | 相手のスコアとゲージが、R1の主セッションの結果と一致 |
| R5 | HAZARDゲージで実行する（KEY2のBADで閉店） | 1650のポーリングで、全レーンの処理後に閉店。以降の入力は判定しない。主セッションと相手で同じ |
| R6 | 全AUTOで実行する | 全ノートがPGREAT、BP 0、ゲージ減少なし |

### A: AUTO

| ID | 譜面と条件 | 期待値 |
|---|---|---|
| A1 | KEY1に地雷だけ（1000）、KEY2に通常ノート（2000）、総ノーツ1、HARDゲージ、全AUTO、主セッション | PGREAT 1 / POOR 0 / EX 2 / BP 0、ゲージ減少なし |
| A2 | A1と同じ譜面、独立AUTOの相手（`host_with_auto_opponent`、`run_auto_opponent`） | 相手がA1と同じ結果 |
| A3 | KEY1に地雷100個（1000から10msおき）、KEY2にノート3000、全AUTO | PGREAT 1 / BP 0。空きスロットの判定イベントが出ない |
| A4 | KEY1に地雷1000とノート1500、全AUTO | ノートがPGREAT、地雷の被弾なし |
| A5 | G-BATTLEの2P表示（1P側をHuman、2P側をAUTOレーン）。2P側のKEY8に地雷だけ、1P側のKEY1にノート2000。KEY1を2000でPress | 1P側はPGREAT 1。2P側に空きスロットのPOORが出ない |
| A6 | AUTO SCRATCH。スクラッチにノート1000、KEY1にノート2000。KEY1を2000でPress | KEY1がPGREAT、総ノーツ1、BP 0。スクラッチのレーンに判定イベントが出ない |
| A7 | 全AUTO、KEY1にCN 1000〜2000、KEY2にHCN 1000〜2000、KEY3に通常LN 1000〜2000 | CNとHCNは始点・終点ともPGREAT、通常LNはPGREAT 1回。HCNの保持ゲージは回復だけ |
| A8 | 全AUTO、KEY1にポーション1000、KEY2にFREE ZONE 1000〜1500 | ポーションで回復しない。FREE ZONEはPGREAT |

| A9 | KEY1は手動で地雷だけ（1000）、KEY2はAUTOレーンでノート2000、総ノーツ1。KEY1は入力なし | KEY1は空きスロットのPOOR 1（通常の譜面の仕様のまま）。KEY2は、上限に達した後でもPGREAT |
| A10 | 全AUTO、スクラッチにノート1000.2と1000.6 | 同じポーリングで両方がPGREAT。統合されない |
| A11 | 全AUTO、KEY1にノート1000、1100、1150。1回の更新で5000まで進める | PGREAT 3、時刻差はすべて0。POOR・BAD・空POORが出ない。判定イベントの数がノート数と同じ |
| A12 | 全AUTO、LN設定CN、スクラッチにBSS 1000〜2000とノート2010 | BSSの始点・終点とノートがすべてPGREAT。ノートのPressが逆方向Pressの抑止（30ms）で消えない |
| A13 | 判定エンジンの単体テスト。KEY1にノート2000。時刻1500のAUTOのPressを`judge_auto_note`に渡す | デバッグビルド（通常の`cargo test`）では、`debug_assert!`の発火を`should_panic`で確認する。リリースビルド（`cargo test --release`）では、判定イベントがなく、レーンのカーソルと`note_current`が変わらないことを確認する。2つのテストはビルドの種類で切り替わり、同時には走らない |
| A14 | 全AUTO、KEY1に地雷1000とノート1010、KEY1にノート1020 | 地雷の被弾なし、PGREAT 2。地雷の早GREAT幅の中のPressで被弾しない |

A1〜A12とA14は、3通りの更新で結果が一致することを確認します。

### B: 動的分岐と空きスロット

NORMALゲージ（閉店しない）で実行します。評価時刻1500の`#CONDITIONAL`があり、選ばれる枝がKEY1に2000のノートを足します。DEFAULTの枝には足しません。

| ID | 譜面と条件 | 期待値 |
|---|---|---|
| B1 | KEY1に地雷だけ（1000）、KEY2に共通のノート3000。Humanで、KEY1を2000、KEY2を3000でPress。KEY1は1000の前後で押さない | PGREAT 2 / POOR 0 / EX 4 / BP 0。採点ノーツ数は2。ノートIDのない判定イベントが出ない。`legacy_read_past_lane_buffer`は`false` |
| B2 | B1を記録したリプレイを、全レーンのリプレイで再生する | B1と同じ判定の列 |
| B3 | B1のリプレイを、G-BATTLEの独立したリプレイの相手として再生する | 相手の判定の列・スコア・ゲージがB1と一致 |
| B4 | KEY1にノート10（分岐前の最後のオブジェクト）、KEY2に共通のノート3000。Humanで、KEY1を160、2000、KEY2を3000でPress | 10のノートがBAD 1回、2000と3000のノートがPGREAT。BADが空きスロットへ連鎖しない。ノートIDのない判定イベントが出ない |
| B5 | B1の譜面でDEFAULTの枝が選ばれる（KEY1にノートが足されない）。Humanで、KEY2を3000でPress | PGREAT 1 / POOR 0 / BP 0。KEY1に判定イベントが出ない |
| B6 | B1から`#CONDITIONAL`を除いた通常の譜面（KEY1に地雷だけ、KEY2にノート3000、総ノーツ1）。KEY2を3000でPress | 従来どおり、1002のポーリングで空きスロットのPOOR 1。上限に達し、KEY2のノートは判定しない |

B1〜B5は、3通りの更新で結果が一致することを確認します。B2とB3も、3通りの更新で再生します。

### F: BPM反転の直前

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| F1 | BPM反転1000.0、KEY1にノート799.5（見逃しの期限999.5）。入力なし | 1000のポーリングでPOOR。1回の更新で反転をまたいでも同じ |
| F2 | BPM反転1000.9、KEY1にノート800.5（見逃しの期限1000.5）。入力なし | 反転前にも、反転後のポーリングでもPOORにならない（期限が最後の1ms未満の区間にある場合の、意図した差）。ノートが未判定のまま残るので、再生の終了時刻にゲージを0にしてFAILEDで終わる |
| F3 | BPM反転1000.9、KEY1にノート799.5（見逃しの期限999.5）。入力なし | 1000のポーリングでPOOR |

F1〜F3は、3通りの更新で結果が一致することを確認します。

### N: 開始前の入力

入力オフセットを−20msにします。時刻は入力の時刻（採点時刻）です。

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| N1 | KEY1に地雷500とノート3000。KEY1をREADYの間から押し続け、−15でRelease | 0msのポーリングの後、KEY1は離した状態。地雷に被弾しない（BP 0）。保留入力（採点時刻を直接渡す）では、記録にReleaseが時刻−15、`applied_after`なしで残る。機器の入力では、READY中のPressは表示にだけ使い（`drain_pre_ready_visual_inputs`、全ルール共通）、判定も記録もしないので、−15のReleaseも記録されない |
| N1b | N2の譜面。READYの後、audio 5msに機器のPress（入力オフセット−20msで採点時刻−15ms）。3通りの更新 | 入力を捨てず、0msのポーリングで判定する。記録のPressは時刻−15、`applied_after`なし |
| N2 | KEY2にノート5。KEY2を−10でPress、30でRelease | ノートがPGREAT（−15ms）。判定イベントの時刻は−10 |
| N3 | N1とN2をHumanで記録し、全レーンのリプレイと、G-BATTLEの相手のリプレイで再生する | 判定の列・スコア・ゲージが記録時と一致 |

N1〜N3は、3通りの更新で結果が一致することを確認します。0.4msずつの更新では、採点時刻が負の間に更新の区切りが入ります。

### D: ポーリング途中の閉店

HARDゲージを、BAD 1回で0になる値にして始めます。主セッションと、同じ入力をリプレイで再生するG-BATTLEの相手の両方で確認します。

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| D1 | KEY1にノート1150、KEY2にノート1000、KEY4にノート1001、KEY7にHCN 3000〜4000。KEY1を1000.1でPress（BADで閉店）、KEY2を1000.4でPress、KEY4を1001でPress | BAD 1 / PGREAT 1。KEY4のノートは判定しない。1000のポーリングの後に閉店。主セッションと相手で同じ |
| D2 | D1のHCNをHLNに替える | D1と同じ |
| D3 | D1のHCNとHLNを除く | D1と同じ |
| D4 | KEY1にノート1150と1160、KEY7にHCN 3000〜4000。KEY1を1000でPress | BADが2回（閉店後もBADの連鎖を処理する）。主セッションと相手で同じ |
| D5 | KEY1にノート1350、KEY5にHCN 999.5〜2000、KEY6にノート1200。KEY5を999.5から保持、KEY1を1200.0でPress（BADで閉店）、KEY6を1200.9でPress | 保持ゲージのイベント（1200.001）を、閉店の後、KEY6の判定の前に1回処理する。KEY6はPGREAT。ゲージは0のまま。主セッションと相手で同じ |
| D6 | X13の配置を、G-BATTLEの相手のリプレイで再生する | 相手も、地雷でゲージが0になった後のポーションで回復せず、1001のポーリングの後に閉店 |
| D7 | 手動のプレイで、KEY1に地雷1000（KEY1を900から保持）、KEY2にノート1000。1001のポーリングで閉店した後、同じms（1001.5）にKEY2を押した入力を後の更新で届ける | 後の入力は判定されず、記録にも入らない。リプレイは、プレイの判定の数・EX・BP・ゲージと一致する |

リプレイの再生とG-BATTLEの相手は、そのmsの入力がそろってからポーリングするので、D1〜D6を3通りの更新で確認します。手動の入力は一括の更新で確認します。閉店したポーリングの後は、同じmsの再ポーリングをしません。そのため手動では、閉店したポーリングの後に同じms内で届いた入力は判定されず、更新の分け方で結果が変わることがあります。その入力はリプレイにも記録されないので、プレイとリプレイの結果は一致します。OpenLR2も、閉店したポーリングの後の入力は処理しません。非LEGACYの閉店の動作は、既存のテストが期待値を変えずに通ることで確認します。

### P: 7to9のリプレイ

9鍵に変換した譜面に、7KEYSルールの射影を付けたセッションで確認します。スクラッチの候補のレーンは、固定ではKEY9だけ、交互ではKEY8とKEY9です。Humanでプレイして記録し、その記録を再生して、判定の列・判定数・ゲージ・最終状態が記録時と一致することを確認します。再生は3通りの更新で行います。

| ID | 射影 | 譜面と入力 | 期待値 |
|---|---|---|---|
| P1 | 固定 | HARDゲージの初期値61.95。KEY1に1000、KEY9に1160のノート。1160でKEY1とKEY9をPress、1200で両方Release | 記録時も再生も、KEY1のBAD、KEY9のPGREATの順。最終状態はどちらも閉店 |
| P2 | 交互 | KEY8にCN 1000〜1500、KEY9に1500のノート。KEY8を1000でPress、1500でRelease。KEY9を1500でPress、1550でRelease | 始点・終点・KEY9のノートがすべてPGREAT、POOR 0。記録時と再生で同じ |
| P3 | 交互 | P2の入力で、KEY9のPressを1500.2、KEY8のReleaseを1500.7にする | P2と同じ |
| P4 | 交互 | KEY8とKEY9に1000のノート。1000で両方をPress、1050で両方Release | 2つともPGREAT。記録時と再生で同じ |
| P5 | 固定 | P1の譜面と入力。ルールをBeatorajaにする | 修正の前後で、記録時と再生の結果が変わらない |

P1とP2は、修正前の再現テスト（P1は再生だけがPGREATを先に判定して生存、P2は再生だけがCNの終点をPOORにする）を、そのままテストにしたものです。

### K: スコアの保存キー

BMSをテスト用のライブラリに取り込み、`transform_chart_for_play`が返す`score_key`と、選曲画面と同じ式でライブラリDBの`chart.mode`と`chart.ln_profile`から作ったキーを比べます。ルールはLEGACYです。

| ID | 譜面 | オプション | 期待値 |
|---|---|---|---|
| K1 | 7鍵の譜面に`#00121:00`を足したBMS | DOUBLEオプションなし、BATTLE | どちらもキーが一致。BATTLEでは`score_save_disabled`が`true`。譜面のキーモードは14鍵のまま |
| K2 | `#8K`、`#6K`、`#4K`の譜面 | DOUBLEオプションなし、BATTLE | どちらもキーが一致（区分は通常）。BATTLEでは`score_save_disabled`が`true` |
| K3 | 負のSTOPで、終点のオブジェクトが始点の1ms前に来る`#LNOBJ`の譜面 | LN設定AUTO LN、FORCE CN、FORCE HCN | キーが一致（`ForceLn`）。読み直した譜面のLNは通常LN |
| K4 | LNチャンネルのLNを含む通常の7鍵の譜面 | LN設定AUTO LN、FORCE CN | キーが一致し、修正前と同じ値（FORCE CNでは`ForceCn`） |
| K5 | K1〜K3の譜面 | ルールをBeatorajaにする | キー、`source_key_mode`、`source_ln_profile`、`score_save_disabled`が修正前と同じ |

### G: ゲージとBP

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| G1 | KEY1に地雷1000とノート3000。KEY1を900から保持して2000でRelease、3000でPress。主セッション | ゲージが地雷の分だけ減り、BPが1。ノートはPGREAT |
| G2 | G1と同じ配置を2P表示レーン（KEY8）に置く。G-BATTLEの2P表示 | 2P側のBPが1 |
| G3 | G1と同じ譜面。G-BATTLEの相手がリプレイで被弾する | 相手のBPが1 |
| G4 | NORMALゲージ、KEY1にCN 1000〜2000。1000でPress、1899でRelease | 始点のPGREATと終点のBADの増減が、単ノートのPGREATとBADの増減と同じ |

### 回帰

- OpenLR2との比較（`examples/legacy_compare`、`tools/legacy-compare`、Air -GOD-のCSV照合）は、構造見直しの前後で一致件数が変わらないことを条件にします。
- `judge/engine/tests/`の`legacy_cap.rs`、`legacy_ln.rs`、`legacy_mine.rs`、`lr2_score.rs`と、`session/tests/legacy.rs`の、拡張を含まないテストは、期待値を変えずに通ることを条件にします。
- Beatoraja / LR2oraja / DX MODEのテスト（`judgement.rs`、`upstream_compatibility.rs`、`session/tests/`の`kaleid.rs`、`conditional.rs`、`hln.rs`、`bpm_reflection.rs`、`long_end.rs`、`result_settlement`、`replay_speed.rs`）は、期待値を変えずに通ることを条件にします。フィールドの参照先（`judge.core`）の書き換えだけを行っています。

## 設計案からの変更点

設計案は、PR #125の2026-12-09のコメントです。承認時の補足（2026-12-10）と、実装中の検討で次の点を変えました。

| 項目 | 設計案 | 実装 | 理由 |
|---|---|---|---|
| `Progression` | `RuleJudge`と別の列挙型として持つ | `RuleJudge`から導出し、保存しない。ポーリングの関数は`LegacyPoll`からしか呼べない | 判定ルールと進行方式の不整合を、型で作れなくするため |
| 構成 | `JudgeCore`と`RuleJudge` | `JudgeEngine`が`core`と`rule`を持つ。公開の型名と構築関数は保つ | `bmz-player`とテストからの参照の変更を、フィールドの経路の置き換えに留めるため |
| 読み込み | 拡張がなければOpenLR2互換、あれば記述を残す | OpenLR2互換を土台にし、拡張を上に載せる。動的`#CONDITIONAL`だけ暫定でBMZの時計 | 拡張を足しただけで通常ノートの時刻が変わらないようにするため |
| LN種別 | LEGACYは全LNを通常LNにする | 他のルールと同じAUTO / FORCEの種別選択 | 承認時の補足に合わせるため |
| スコアの保存キー | `ForceLn`固定 | 他のルールと同じ`LnScorePolicy` | LN種別がLN設定で決まるため。上流の判断 |
| CN / HCNの終点 | BMZの既存仕様 | LR2oraja方式を、LEGACYのRANK別GOOD幅に適用する。早離しの猶予は0 | 承認時の補足に合わせるため |
| CN / HCNの終点の時刻差 | 記載なし | 整数ms（`legacy_offset`） | 始点と同じ時計で判定するため |
| 通常LNの猶予の求め方 | 終点の窓から求める | 始点の窓から求める | 終点の窓をCN / HCN用に変えても、通常LNの値が変わらないようにするため |
| 分岐の境界 | 境界の前後で分ける | 評価は`advance_scoring`に残す。境界を含むmsは、評価前に前半の入力でポーリングし、後半の入力は`applied_after`の再ポーリングで処理する | 「評価時刻ちょうどの入力は評価後」の既存仕様と、オーディオの引き継ぎ・リプレイの記録を変えずに保つため |
| 分岐の直前のAUTO | 記載なし | 分岐の直前のステップだけ、AUTOも再ポーリングする | 更新の分け方によらず、評価前のノートを旧譜面で判定するため |
| ポーション | レーンのポーリングで通過処理 | 地雷と別のカーソル（`potion_cursor`）で、入力があるレーンでも処理する | 地雷のカーソルがポーションを飛ばして失うのを防ぐため |
| BPM反転の境界 | 境界の前後で分ける | 境界での追加の処理はしない。各ポーリングと入力の時刻を折り返すだけ | LEGACYの見逃しは整数msで決まり、境界の直前のmsは処理済みになるため |
| AUTOの範囲 | 全AUTO | 全AUTOと部分AUTO。`auto_lanes`でレーンごとに決める | 承認時の補足に合わせるため |
| コミット | 4つ | 6つ。時間進行の統一とAUTOの分離、保存キーの変更を分ける | 同上。保存キーは上流の判断を受けて別にした |

## 判断の記録

構造見直しで判断が必要だった点と、その結論です。

### 上流が判断した点

2026-12-10のPR #125の回答によります。

| 番号 | 論点 | 結論 |
|---|---|---|
| 1 | 動的`#CONDITIONAL`の譜面にOpenLR2の時刻計算を掛けるか | 暫定で掛けない。BMZの時計のままにし、時間進行は1msポーリングに統一する。条件は`openlr2.rs`の`keeps_bmz_clock`にまとめた |
| 2 | LEGACYのスコアとリプレイの保存キー | 他のルールと同じ、LN設定に応じた`LnScorePolicy`にする。保存済みの記録は移行しない |
| 7 | 保存済みのLEGACYリプレイ | 互換処理をしない。拡張・CN / HCN・BPM反転を含む譜面のリプレイは、再生結果が変わることがある |

1の背景は次のとおりです。`ConditionalProgram::materialize`は中間表現から分岐後の譜面を作り直します。OpenLR2互換の読み込み（`openlr2_objects::load`）はBMSのテキストを入力にするので、分岐後の譜面に掛ける経路がありません。

### 実装で決めた点

| 番号 | 論点 | 結論 | 理由 |
|---|---|---|---|
| 3 | CN / HCNの終点の時刻差の単位 | 整数ms（`legacy_offset`） | 始点と同じ時計で判定するため |
| 4 | CN / HCNの始点がBADのとき | 保持を始め、終点は終点の窓で判定する。BADは早押しでだけ出る。遅い側はGOOD幅を過ぎると見逃しになる | OpenLR2の通常LNが、BADの始点でも保持を始めるのに合わせた |
| 5 | HCNの保持ゲージと、同じms内の複数レーンの入力 | レーン順のまま処理する。入力の判定の前に、その入力時刻まで保持を積分する | OpenLR2のレーン順を保つため。保持ゲージの境界（200msごと）が同じms内にあり、2つのレーンの入力がそれを挟むときだけ、µs順の処理と1回分ずれることがある |
| 6 | BPM反転の折り返しの時刻 | BMZの`reflected_judge_time`（µsの反転時刻）で折り返し、整数msに切り捨てて比べる | 承認時の補足（µs境界は既存仕様を維持）に合わせた。OpenLR2は、反転を検出したポーリングの整数msで折り返す |
| 8 | AUTO SCRATCHと総ノーツ上限 | BMZの既存の動作。スクラッチのノートを採点対象と総ノーツ数から外す | OpenLR2はAUTOのレーンを採点せずに`note_current`だけを進める。判定数は同じになる |
| 9 | 判定幅を変えるオプション（EXPAND JUDGE、NO GOOD / NO GREAT）と終点の窓 | 終点の3つの幅を同じ値にした後で、倍率と制約を掛ける | 通常LNの猶予は始点の窓から求めるので、影響を受けない |
| 10 | ポーションと地雷が同じレーンにある場合 | カーソルを分け、同じポーリングでは「入力の判定・地雷」の後にポーションを処理する（[ポーション](#ポーション)） | 地雷が早GREAT幅で先に消費されても、ポーションを失わないため |
| 11 | ポーションと同じms内の入力 | そのmsを最初にポーリングした時点のキーの状態で、一度だけ決める | 地雷と同じ扱いにするため。リプレイは`applied_after`で同じ結果を再現する |

### 再レビューで決めた点

PR #125の再レビューの指摘と確認の依頼に対する結論です。

| 番号 | 論点 | 結論 | 理由 |
|---|---|---|---|
| 12 | 動的分岐で実ノートが足されても、空きスロットに入ったレーンが戻らない | 動的な`#CONDITIONAL`を含む譜面では、空きスロットと総ノーツ上限を適用しない（[動的分岐の譜面の空きスロットと総ノーツ上限](#動的分岐の譜面の空きスロットと総ノーツ上限)） | 暫定のDEFAULTではレーンの最後のオブジェクトが決まらない。評価前の実在しないPOORを残さないため、状態を戻す方式は採らない |
| 13 | BPM反転の1µs前の処理と、整数msのポーリング | 追加の処理はしない。`R`より前の最後のmsのポーリングが、1µs前の処理に当たる（[BPM反転の直前の見逃し](#bpm反転の直前の見逃し)） | ポーリングはmsを飛ばさないので、反転前の見逃しを落とさない。期限が最後の1ms未満の区間にあるノートだけ、整数msの時計による差が出る |
| 14 | ポーションと同じms内の押下・離鍵で、非LEGACYと結果が違う | 意図した仕様差とする（[ポーション](#ポーション)） | µsのまま保つのは譜面の側の値。キーの状態は、地雷と同じくポーリングの時点の状態を使う |
| 15 | AUTOが`process_press_once`を通る | `process_press_once`を候補の選択と反映に分け、AUTOはノートIDを指定して反映だけを呼ぶ（[AUTOの直接判定](#autoの直接判定)） | 手動入力のための抑止と候補の選択を、構造としてAUTOに適用しないため。LN・HLN・FREE ZONEの反映は共有のまま残す |

### 追加のレビューで直した点

実装後のレビューで見つかった問題と、その直し方です。

| 番号 | 問題 | 直し方 | 理由 |
|---|---|---|---|
| 16 | 読み直しのテキストに拡張ノートの行（`G1`〜`O9`）が残り、OpenLR2の読み方でBGM・BPM・STOP・小節長・BGAとして働く | 読み直しのテキストから`F1`〜`O9`の行を除く（[読み直すテキストから除く行](#読み直すテキストから除く行)） | 1つの行を、拡張ノートと標準の要素の両方として読まないため |
| 17 | `F1`〜`F9`のポーションが時刻の加算の区切りになり、通常ノートの時刻が1msずれることがある | 同上 | 拡張を足しても通常ノートの時刻を変えないため |
| 18 | 分岐の評価の直後に、AUTOが評価前のmsのノートをもう一度押す | AUTOが入力を出し終えた時刻（`polled_until`）から再開位置を求める（[分岐の評価後のAUTOの再開位置](#分岐の評価後のautoの再開位置)） | LEGACYの`processed_time`は整数msで、分岐の直前にAUTOが押した範囲より手前を指すため |
| 19 | 負の入力オフセットで、採点時刻が負の間に届いた入力が捨てられる | 0msのポーリングまで入力を取り出さず、0msのポーリングで処理する（[開始前の入力](#開始前の入力)） | 取り出した入力を判定せずに捨てる経路をなくすため。OpenLR2の最初のループが、その時点のキーの状態を読むのに合わせた |
| 20 | ポーリングの途中で閉店した後の判定を、主セッションはHLNの譜面でだけ、相手はHCNの譜面でだけ捨てる | LEGACYでは、閉店の確定をポーリングの終わりに行う（[ポーリング途中の閉店](#ポーリング途中の閉店)） | OpenLR2が全レーンの処理後に閉店を確認するのに合わせ、主セッションと相手、譜面の内容で結果を変えないため |

### 追加の修正

検証で見つかった不具合と、その直し方です。

| 番号 | 問題 | 直し方 | 理由 |
|---|---|---|---|
| 21 | 7to9の7KEYSルールのリプレイを、記録のレーン（7鍵）のまま振り分ける | ポーリングの最初に射影し、射影した後のレーンで振り分ける（[リプレイのレーン射影（7to9）](#リプレイのレーン射影7to9)） | レーンの処理順とスクラッチの統合を、記録時と同じにするため。射影はポーリングを始める時点の状態だけを見る |
| 22 | スコアの保存キーが、選曲画面の参照するキーと食い違う | キーを、読み直す前のキーモードとLNの構成から作る。適用したDOUBLEオプションの区分と違う場合は保存しない（[スコアの保存キーに使う値](#スコアの保存キーに使う値)） | 選曲画面はライブラリDBの値でキーを作る。判定に使う譜面は変えない |
| 23 | `#4K` / `#6K` / `#8K`の譜面で、引き継ぐ要素が通常ノートと1レーンずれる | 引き継ぐ要素のレーンをOpenLR2の並びに戻す（[`#4K` / `#6K` / `#8K`の譜面のレーン](#4k--6k--8kの譜面のレーン)） | 標準の要素をOpenLR2と同じにする方針のため、拡張の側を合わせる |
| 24 | `#FP/DSC`の譜面で、拡張オブジェクトの時刻が1小節分早い | 常に`time_ms_at`で求める（[`#FP/DSC`の譜面の拡張オブジェクトの時刻](#fpdscの譜面の拡張オブジェクトの時刻)） | 通常ノートと同じ時計に載せるため |
| 25 | 動的`#CONDITIONAL`の譜面に、LEGACYでだけ開始前の余白がない | `keeps_bmz_clock`の譜面には余白を足す（[動的分岐の譜面の開始前の余白](#動的分岐の譜面の開始前の余白)） | LEGACYでない場合と同じ譜面・時刻で読み込む譜面のため |

### 後続のPRに回す点

| 番号 | 内容 |
|---|---|
| 1 | 動的`#CONDITIONAL`の分岐ごとの譜面に、OpenLR2互換の時刻計算を掛ける。読み込みの作り直しが必要になる。`keeps_bmz_clock`が切り替えの箇所になる |

## 2回目のレビューの修正（2026-12-11）

対象commitは、積み直し前の`410b3fd1`です。実装後の2回目のレビューで見つかった8件について、原因、直し方、テストの条件をまとめます。確定した仕様は[LR2判定エンジン](../../docs/legacy-judge.md)に反映しています。この節を書いた時点で、修正は未実装です。

テストは、特記のない限り[共通の条件](#共通の条件)の3通りの更新で実行します。

### S1: G-BATTLEで相手の表示用ノートが1Pの総ノーツ上限を使う

**原因**

- `LegacyJudge::capped`（`judge/engine/legacy/mod.rs`）は、`note_current`を`scored_note_count(chart)`と比べます。`count_legacy_judgements`は全レーンの判定を数えます。
- `apply_battle_opponent_chart`（`arrange/pipeline.rs`）は2P側に相手の表示用のノートを足しますが、`total_notes`は増やしません。主セッションの判定は表示用レーン（`display_only_lane_mask`）もポーリングし、そのPOORを`note_current`に足します。
- OpenLR2の`note_current`と`totalnotes`はプレイヤーごとです。

**直し方**

- `LegacyJudge`に、2人目のプレイヤーのレーンの印（`[bool; LANE_COUNT]`）を持たせます。`start_legacy_polls`が`display_only_lane_mask`から設定します。相手の判定（`LegacyOpponent`）と、G-BATTLEでないセッションでは、すべて`false`です。
- `note_current`と`scored_cap`を、プレイヤーごとの2要素にします。`capped`と`count_legacy_judgements`は、呼び出しのレーンからプレイヤーを決めます。BADの連鎖と空きスロットは同じレーンの中で起きるので、1回の呼び出しの判定は1人のプレイヤーに属します。
- プレイヤーの上限は、そのプレイヤーのレーンだけの採点ノーツ数です。`score.rs`の`scored_note_count_excluding_lanes`で、相手側のレーンを除いて求めます（`conditional.rs`の`scored_total_notes`と同じ求め方）。印がすべて`false`のときは、変更前と同じ`scored_note_count(chart)`です。
- `skip_before`と`rebind_chart`は、両方のプレイヤーの値を戻します。
- 相手なしのG-BATTLE（2P側がAUTO、`total_notes`が2倍）も、同じ印でプレイヤーを分けます。AUTOのレーンは上限で除外しませんが、`note_current`は2P側の値だけを進めます。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy_replay.rs`、R4と同じ`legacy_battle_host`を使う）

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| S1-1 | KEY1に1000 / 2000 / 3000 / 4000。KEY8に同じ時刻の表示用の複製。`total_notes`は4、2P側が`display_only_lane_mask`。KEY1を各時刻でPress | 主セッションはPGREAT 4、POOR 0。修正前はPGREAT 2で止まる |
| S1-2 | S1-1の1P側の譜面と入力を、表示用レーンのないセッションでも実行する | 1P側の判定の列・スコア・ゲージが、S1-1と同じ |
| S1-3 | S1-1の譜面で、2P側をAUTOにし、`total_notes`を8にする（相手なしのG-BATTLE）。1P側の入力はS1-1と同じ | 1P側はS1-1と同じ。2P側は4ノートともPGREAT |
| S1-4 | S1-3で、1P側がKEY2（ノートのないレーン）を500 / 600 / 700 / 800でPressしてから、KEY1を各時刻でPress | 1P側の結果が、表示用レーンのないセッションで同じ入力をした結果と同じ。2P側は4ノートともPGREAT |
| S1-5 | 14鍵の譜面（G-BATTLEでない）で、既存の総ノーツ上限のテスト | 期待値を変えずに通る |

### S2: 7to9の離しが、押したままのLNのレーンへ行く

**原因**

`project_replay_input_in`（`session/input.rs`）のReleaseは、押されている射影先のレーンのうち、進行中のLNがあるレーンが1つなら、無条件にそのレーンを選びます。KEY8のCN 1000〜2000を押したまま、KEY9を1200でPressし1250でReleaseすると、1250のReleaseがKEY8へ行き、CNの終点がPOORになります。

**直し方**

- LNのレーンを選ぶ条件に、Releaseの時刻を加えます。Releaseの判定時刻（`reflected_judge_time`、整数ms）が、そのLNの終点の判定範囲の始まり以降のときだけ選びます。
- 判定範囲の始まりは、CN / HCNでは「終点 − 終点のBAD幅」（`long_end_window`の値）、通常LNでは「終点 − `legacy_ln_margin_us`」です。
- 条件を満たさないとき、条件を満たすレーンが2つ以上あるときは、`active_playback_scratch_lane`のレーンです。
- LEGACYでない場合の経路（`legacy_held`が`None`）は変えません。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy_seven_to_nine.rs`、射影は交互）

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| S2-1 | KEY8にCN 1000〜2000、KEY9に1200のノート。KEY8を1000でPress、KEY9を1200でPressし1250でRelease、KEY8を2000でRelease | 始点・終点・KEY9のノートがすべてPGREAT、POOR 0。記録時と再生で、判定の列・ゲージ・最終状態が同じ |
| S2-2 | 既存のP2とP3 | 期待値を変えずに通る |
| S2-3 | S2-1のCNを通常LNにする | S2-1と同じ（LNの判定は終点で1回） |

KEY9のReleaseがLNの終点の判定範囲に入る入力（例: S2-1で1250を1850にする）は、記録から行き先を復元できません。この場合の一致は条件にしません。

### S3: 練習モードで、動的`#CONDITIONAL`の譜面に余白が付かない

**原因**

`preload.rs`は、練習モードで`metadata.conditional`を`None`にしてから`transform_chart_for_play`を呼びます。余白の条件が`keeps_bmz_clock(&chart)`なので、この時点では`false`になります。

**直し方**

- `apply_legacy_source_timing`の戻り値を、3つの場合を表す列挙型にします（LEGACYでない、BMZの時計を保った、読み直した）。読み直した場合だけ、保存キーの値（`LegacySourceKeys`）を持ちます。
- `transform_chart_for_play`は、この値で余白の要否を決めます。余白を足さないのは、読み直した場合で、`source_format`が`Bms`のときだけです。`transform_chart_for_play`の中で`keeps_bmz_clock`を呼びません。
- 分岐ごとの譜面の加工（`add_margin`が`false`の呼び出し）は変わりません。

**テスト**（`crates/bmz-player/src/screens/play_session/preload.rs`）

| ID | 手順 | 期待値 |
|---|---|---|
| S3-1 | L16の動的`#CONDITIONAL`のBMSを、練習モードで、LEGACYとBeatorajaで読み込む | `metadata.start_note_margin`が両方で同じ（500ms）。全ノートの時刻が両方で同じ |
| S3-2 | L16、L17 | 期待値を変えずに通る |

### S4: `#RANK`の読み方

**原因**

`openlr2.rs`の`apply`は、`#RANK`を空白区切りで取り、`parse::<i32>`で読める最後の値を使います。OpenLR2（`LR2_bmsload.cpp`の`ParseBmsFile`）は、大文字にした行の先頭6文字が`#RANK `（半角の空白）の行を対象にし、値を`atol`で読み、後の行で上書きします。

**直し方**

- `#TOTAL`と同じ形にします。行の先頭6文字が`#RANK `（大文字と小文字を区別しない）の行について、7文字目以降を`atol`で読みます。対象の行が複数あれば、最後の行の値を使います。読めない値は0です。
- 対象の行がなければ、従来どおり値なし（既定のRANK）です。

**テスト**（`crates/bmz-chart/src/import/openlr2.rs`、`total_is_read_like_lr2_atol`の隣）

| ID | 譜面の行 | 期待値（RANKの値） |
|---|---|---|
| S4-1 | `#RANK 0.5` | 0 |
| S4-2 | `#RANK`、タブ、`3` | 値なし（既定のNORMAL） |
| S4-3 | `#RANK 3`の後に`#RANK x` | 0 |
| S4-4 | `#rank 1` | 1 |
| S4-5 | `#RANK 3abc`、`#RANK  3`（空白2つ） | どちらも3 |
| S4-6 | `#RANK 2`の後に`#RANK 1` | 1 |

### S5: HCNを1ms内で離して押し直すと、離していた区間が保持になる

**原因**

`lane_hcn_timer`の保持の向き（`inclease`）は、ポーリングの終わり（`settle_legacy_poll`の`update_hcn_lane_timers`）でしか更新しません。同じポーリングの2つ目の入力までの積分（`integrate_legacy_edge`）が、1つ目の入力より前のキーの状態を使います。

**直し方**

- 入力ごとに、次の順で処理します。
  1. その入力の時刻まで、入力の直前のキーの状態で保持を積分する。
  2. その入力をキーの状態に反映し、そのレーンのHCNタイマーを入力の時刻で更新する。
  3. 入力を判定する。
- `legacy_poll`は、レーンの入力をまとめて`take_legacy_edge`に通してから判定しています。キーの状態の反映が手順1より先にならないように、反映を入力ごとにするか、積分に渡す状態を入力の直前のものにします。
- 手順5（`settle_legacy_poll`）の更新は残します。入力のないレーンのタイマーはここで更新します。
- 相手（`LegacyOpponent`）も同じ順にします。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy_hold.rs`）

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| S5-1 | KEY1にHCN 1000〜2000。1000でPress、1300.001でRelease、1300.999でPress、2000でRelease | 保持ゲージのイベントの時刻と向き（回復 / ダメージ）の列が、同じ譜面と入力をLR2orajaで実行した列と同じ。離さない場合（1000でPress、2000でRelease）の列とは違う |
| S5-2 | S5-1の入力を、Releaseを1300.001、Pressを1301.999にする（2つのポーリングに分かれる） | 同上（LR2orajaの列と同じ） |
| S5-3 | S5-1を、G-BATTLEの相手のリプレイで実行する | 相手の保持ゲージのイベントの列が、主セッションと同じ |

S5-1は、修正前は離さない場合と同じ列（回復が1402 / 1602 / 1802）になります。

### S6: FREE ZONEの終了がポーリングの途中で確定する

**原因**

`JudgeEngine::process_input_at`（`judge/engine/mod.rs`）が、入力ごとに`settle_free_zones(input.time)`を呼びます。LEGACYの仕様では、FREE ZONEの終了はポーリングの終わり（`settle_legacy_poll`）だけで確定します。

**直し方**

`process_input_at`の`settle_free_zones`を、LEGACYでは呼びません（`is_legacy`で分ける）。`filter_free_zone_outcome`と`mark_free_zone_input`は変えません。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy_progression.rs`）

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| S6-1 | スクラッチにFREE ZONE 500〜1000.2（内側で1回スクラッチ）。KEY1に1000.9のノート。KEY1を1000.9でPress | FREE ZONEの確定のイベントが、KEY1の判定より後にあり、1001のポーリングで出る |
| S6-2 | S6-1でKEY1の入力をなくす | FREE ZONEの確定が1001のポーリングで出る。S6-1と同じ時刻・同じ判定 |

### S7: UTF-8のBOM、UTF-32BE、`#FP/DSC`とPMSの変換

**原因**

- OpenLR2はファイルをバイト列のまま`fgets`で読み、先頭が`#`でない行を捨てます。UTF-8のBOM（`EF BB BF`）があると、1行目を読みません。BMZは復号でBOMを除くので、1行目を読みます。キーモードの判定（`lr2_scan_key_mode`）は元のバイト列を見るので、読み直しと食い違います。
- UTF-32BEのBOM（`00 00 FE FF`）が、「OpenLR2が1行も読めない符号化」の判定（`apply_from_bytes`の`utf16`）から漏れています。
- OpenLR2は、データ行を1行処理するたびに`isPMS = is9key`にします。`is9key`は、拡張子が`.pms`のときと、`#FP/DSC`の行を読んだときに立ちます。BMZの`openlr2_objects::load`は、`pms`を拡張子で固定しています。

**直し方**

- `apply_from_bytes`は、元のバイト列がUTF-8のBOMで始まるとき、読み直しに渡すテキストの1行目を空行にします。`#RANK`と`#TOTAL`の読み取りも、同じテキストを使います。
- 1行も読めない符号化の判定に、UTF-32BEのBOMを加えます。UTF-16とUTF-32LEは、変更前から対象です。
- `load`は、PMSの変換の印を行ごとの状態にします。初期値は拡張子が`.pms`かどうかです。`#FP/DSC`の行で9鍵の印を立て、データ行を処理した後に、PMSの変換の印を9鍵の印に合わせます。`#FP/DSC`の次のデータ行はDSCの変換だけ、その次のデータ行からDSCとPMSの両方の変換になります。
- `channel_convert`は、OpenLR2の`channelConvert`と同じく、DSCとPMSの両方が立っている場合の分岐を持ちます（`16`はDSCが優先で`11`、`17`はPMSで`19`、`22`〜`25`はPMSで`16`〜`19`）。
- レーンを作り直すかどうか（`.pms`と`#FP/DSC`では作り直さない）と、キーモードの扱いは変えません。

**テスト**（`crates/bmz-chart/src/import/openlr2.rs`）

| ID | 入力 | 期待値 |
|---|---|---|
| S7-1 | UTF-8のBOMの後に`#00111:01`、`#BPM 120`、`#00211:01` | 通常ノートは1つ（2小節目）。BOMのない同じ譜面は2つ |
| S7-2 | S7-1のBOMの後の1行目を`#00121:01`にする | 読み直した後のキーモードが、`lr2_scan_key_mode`の値（2P側の行を数えない値）と同じで、2P側にノートがない |
| S7-3 | UTF-32BEのBOMで始まるバイト列 | ノートが0。UTF-16の既存のテスト（`utf16_charts_load_no_notes`）と同じ結果 |
| S7-4 | `.bms`の譜面。`#FP/DSC`、`#00117:01`、`#00217:01`、`#00322:01`の順 | `load`のオブジェクトで、1小節目の`17`はオブジェクトなし、2小節目の`17`は`19`、3小節目の`22`は`16`に変換される |
| S7-5 | `.pms`の譜面と、`#FP/DSC`のない`.bms`の譜面 | 修正の前後で、オブジェクトの列と時刻が同じ |

### S8: `#4K` / `#6K`の不可視ノートのレーン

**原因**

`rebuild`は、BMZから引き継ぐ不可視ノートのレーンを`qwilight_source_lane`（`qwilight_lane`の逆変換）で戻します。`#4K`と`#6K`の並べ替えは、動かないレーンと動くレーンが同じレーンに重なります。`#4K`のチャンネル`33`（KEY3）の不可視ノートは、読み込みでKEY3のままなのに、逆変換でKEY4へ移ります。`#6K`の`34`も同じです。

**直し方**

- 逆変換をやめ、宣言時のレーンを残して使います。`normalize_qwilight_lanes`が、不可視ノートの並べ替え前のレーンを`IntermediateChart`に記録します（例: 並べ替え後のレーンとtickから、並べ替え前のレーンを引く表）。
- `rebuild`は、引き継ぐ不可視ノートのレーンを、この記録から求めます。記録にないノートは、レーンを変えません。
- `qwilight_source_lane`は削除します。`bmz_modes`を順方向の`qwilight_lane`で引く処理は変えません。
- 同じtickで、2つのレーンの不可視ノートが1つのレーンに重なった場合は、`source.objects`の並びで先のものの宣言レーンを使います。

**テスト**（`crates/bmz-chart/src/import/openlr2.rs`、L11〜L13の隣）

| ID | 譜面 | 期待値 |
|---|---|---|
| S8-1 | `#4K`の譜面。チャンネル`33`と`34`の不可視ノートを別の小節に置く | 読み直した後、`33`の不可視ノートはKEY3、`34`はKEY4にある |
| S8-2 | `#6K`の譜面。チャンネル`34`と`35`の不可視ノートを別の小節に置く | `34`はKEY4、`35`はKEY5にある |
| S8-3 | L11〜L13 | 期待値を変えずに通る |

### 体裁の修正

判定の仕様には影響しない修正です。

| 対象 | 修正 | 文書への反映 |
|---|---|---|
| `profile_config/schema.rs`の`set_primary_rule` | 主ルールをLEGACYから切り替えるとき、LEGACYを`additional_rules`へ入れない。読み込んだ設定の`additional_rules`からもLEGACYを除く | [設定](../../docs/settings.md)に、LEGACYが追加のルールにならないことを書いた |
| `ir/backfill.rs` | LEGACYの記録を、不正な記録としてではなく、専用のスキップとして数える | なし |
| `bmz_gameplay::lr2_score` | 製品で使っていないので、比較ツール（`examples/legacy_compare`）の側へ移す | 移すcommitで、`docs/legacy-openlr2-parity.md`と`.en.md`の「送信値は`bmz_gameplay::lr2_score::Lr2ScoreRecorder`が…」の行を直す |
| `tools/legacy-compare` | `scripts/legacy-compare`へ移し、ローカルのパスを除く | 移すcommitで、`docs/legacy-openlr2-parity.md`と`.en.md`のリンクとコマンド（5、26、136、147〜155行付近）を直す |
| `judge/engine/tests/data/air_god_*.csv` | 第三者の譜面と個人のリプレイに由来するので、リポジトリから外す。照合のテストは、環境変数でCSVの場所を指定したときだけ実行する | 環境変数の名前を決めたcommitで、`docs/legacy-openlr2-parity.md`の再現の手順に書く |
| 地雷のダメージ値の36進数の読み方（積み直し前の`c5774d42`） | このPRから外し、別のPRにする | このPRの文書には書いていない |

`set_primary_rule`のテストは`schema.rs`に置きます。主ルールがLEGACY、`additional_rules`がBeatorajaの状態で主ルールをBeatorajaにすると、`additional_rules`にLEGACYが入らないことを確認します。

### 未確認の点

- S1: DOUBLEオプションのBATTLE（1人が両側を演奏する）は、プレイヤーを分けず、変更前と同じ1つの上限のままにしています。OpenLR2のBATTLEは2人のプレイヤーなので、側ごとの上限にする案があります。
- S4: `#RANK`の値が0〜3の範囲にない場合のOpenLR2の扱いは確認していません。値は現行の経路へそのまま渡します。タブ区切りの行が対象にならないことは、レビューの報告によります。
- S5: 期待値をLR2orajaの実行結果との一致で定めています。具体的な時刻は、実装後の実行で確かめます。
- S7: UTF-8のBOMのある譜面で、1行目が`#RANDOM`などの制御行の場合は扱っていません。
- S8: 同じtickで2つのレーンの不可視ノートが重なる譜面で、BMZの読み込みがどちらを残すかは確認していません。

## オーナーの再レビューの修正（2026-12-11）

対象commitは`21b1ec88`（ブランチ`legacy-clean`）です。マージ前の指摘2件について、原因、直し方、テストの条件をまとめます。全体の構成は変えません。この節を書いた時点で、修正は未実装です。期待値はコードの読み取りから求めたもので、実行では確かめていません。

### O1: AUTOが、レーン内の時刻が逆順のノートを取りこぼす

**原因**

- `openlr2_objects.rs`の`rebuild`は、OpenLR2と同じく、整数msに切り捨てた値の`qsort`の順でレーンにノートを置きます。間隔が1ms未満のノートは、格納順が時刻と逆になることがあります。手動の判定はこの順に従うので、格納順は変えません。
- `AutoplayController::poll_until`（`autoplay.rs`）は、格納順に入力を作ります。`process_legacy_timed_inputs`は、入力を`TimedInput::order`（時刻順）に並べ直します。
- `judge_auto_press`（`judge/engine/legacy/auto.rs`）は、レーンの次の未判定のノートと入力の時刻が同じであることを要求します。格納順がB（2001.5）、A（2001.0）のとき、時刻順のAの入力は、次の未判定のノートがBなので判定されず、作り直されません。

**直し方**

- `TimedInput`に、AUTOの対象ノートのID（`auto_note: Option<NoteId>`）を持たせます。`AutoplayController`に、入力とノートのIDの組を返す関数を足し、`poll_until`と同じループを共有します。LEGACYの2か所（`input.rs`の主セッション、`frame.rs`の相手）がこれを使います。LEGACYでない経路は`poll_until`のままです。
- `legacy_poll`は、AUTOレーンの入力を、対象ノートの格納位置（`chart.notes_for_lane(lane)`の添字）の順に処理します。時刻順には並べ直しません。人間とリプレイの入力の順は変えません。
- `judge_auto_note`は、ノートのIDを受け取ります。Pressは、そのIDのノートを`PressCandidate { note_id, judge: PGreat, delta: 0 }`として`apply_press_candidate`に渡します。入力の時刻とノートの時刻の比較はやめます。デバッグビルドでは、対象がレーンの次の未判定のノートであることを`debug_assert!`で確認します。
- ReleaseもIDを持ちますが、判定は`process_release`のままです。LNの始点は終点より先に格納されているので、格納順で始点、終点の順になります。
- `pass_mines_before_auto_note`は格納位置で地雷を通過させているので、変えません。
- 入力を作る側は変えません。`poll_until`は格納順に進み、先頭のノートの時刻が`now`を過ぎるまで、後ろのノートを出しません。逆順の組は、時刻が後のノートのポーリングでまとめて出ます。上の例では、AもBも2002のポーリングで判定します。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy_auto.rs`。O1-1は`crates/bmz-chart/src/import/openlr2.rs`）

譜面`Q`は、`#BPM 120`、`#WAV01 key.wav`、`#00102:0.001`、`#00111:00000101`です。KEY1に2001.0msと2001.5msのノートができます。

| ID | 譜面と条件 | 期待値 |
|---|---|---|
| O1-1 | `Q`をLEGACYで読み込む | KEY1のノートが2つで、格納順の1つ目の時刻が2つ目より後。逆順にならない場合は、このテストを失敗にし、下のテストは格納順を逆にした譜面を直接組み立てて行う |
| O1-2 | `Q`、全AUTO | PGREAT 2、EX 4、BP 0、ゲージ減少なし。2つとも2002のポーリングで判定し、格納順（2001.5、2001.0）に出る |
| O1-3 | `Q`のチャンネルを`16`（スクラッチ）にした譜面を、AUTO SCRATCHにせず、スクラッチだけを`AutoplayController::for_lanes`の対象にする | スクラッチの2ノートがPGREAT |
| O1-4 | `Q`、G-BATTLEの独立AUTOの相手 | 相手がPGREAT 2、EX 4、BP 0 |
| O1-5 | 格納順が終点、次のノートの順で、時刻が逆（CNの終点2001.5、次の単ノート2001.0）の譜面を直接組み立てる。全AUTO | 始点・終点・単ノートがすべてPGREAT |
| O1-6 | 格納順が地雷（2001.5）、ノート（2001.0）、ノート（2003.0）の譜面を直接組み立てる。全AUTO | 被弾なし、2ノートともPGREAT、BP 0 |
| O1-7 | `Q`、Humanで2001.0と2001.5にKEY1をPress | 修正の前後で、判定の列が同じ（手動の判定のレーン順は変えない） |
| O1-8 | A1〜A14、R6、X17〜X19 | 期待値を変えずに通る |

O1-2〜O1-6は、3通りの更新で結果が同じことを確認します。デバッグビルドで`debug_assert!`が発火しないことも条件です。

### O2: 別のレーンの入力で、HCNの保持ゲージが誤って積分される

**原因**

- `legacy_poll`は、入力をレーン順に処理し、各入力の前に`integrate_legacy_edge`で保持を積分します。積分済みの時刻（`last_hcn_gauge_at`）は全レーン共通です。
- KEY1の1200.8の入力を処理するとき、全レーンを1200.8まで積分します。KEY2が1200.0で離したHCNは、その時点ではまだ保持の状態なので、1200.001に回復が出ます。後で処理するKEY2の1200.0の離鍵は、積分済みの時刻より前なので反映されません。相手（`apply_battle_opponent_hcn_gauge`）も同じ方式です。

**直し方**

- 積分済みの時刻を、レーンごとに持ちます（`GameSession`と`BattleOpponentSession`に`[Option<TimeUs>; LANE_COUNT]`。`replay_seek.rs`の保存と復元にも足す）。LEGACYだけが使います。`last_hcn_gauge_at`は、ポーリングの時刻までの積分に使う値として残します。
- `hcn.rs`の`hcn_ticks`に、レーンごとの開始時刻を渡せるようにします。レーンの積分の区間は、`max(全体の開始時刻, そのレーンの積分済みの時刻)`から始めます。
- `integrate_legacy_holds(T)`（手順3）は、全レーンを`T`まで積分します。入力の時刻までの積分で`T`より先へ進んでいるレーンは、何もしません。
- `integrate_legacy_edge`は、入力のレーンだけを、入力の時刻まで積分します。レーンを引数に取る関数（主セッションと相手のそれぞれ）を`hcn.rs`に足し、ほかのレーンのタイマーと積分済みの時刻は変えません。
- `update_legacy_lane_timer`は変えません。タイマーを新しく作るとき（HCNの始点を押した入力）は、そのレーンの積分済みの時刻を入力の時刻にします。
- `settle_legacy_poll`の`last_hcn_gauge_at = max(現在値, T)`は、`T`にします。`T`より先へ進んだ分は、レーンごとの時刻が持ちます。
- LEGACYでない経路（`apply_hcn_gauge`を全レーン共通の時刻で呼ぶ）は変えません。レーンごとの時刻が`None`のとき、`hcn_ticks`の結果は変更前と同じです。

**反映の順**

| 時点 | 反映する保持ゲージのイベント |
|---|---|
| 手順3（各レーンの処理より前） | 全レーンの、`T`までの分。譜面時刻順で、同時刻は`LEGACY_LANE_ORDER`の順 |
| 手順4、レーン`L`の入力（時刻`e`）の判定の直前 | レーン`L`の、`e`までの分だけ |
| 次のポーリングの手順3 | 入力のなかったレーンの、前のポーリングの`T`より後の分 |
| 手順5 | 保持ゲージのイベントは出さない。HCNタイマーの更新と閉店の確認だけ |

- イベントの時刻は、譜面の側で決まるµsの時刻のままです。回数と量は、積分の分け方で変わりません。
- 1msの中では、レーンの処理順での反映になり、レーンをまたいだ時刻順にはなりません。判定と地雷がレーンの処理順でゲージに反映されるのと同じです。
- 保持ゲージで0になっても、そのポーリングは最後まで処理します。閉店の確認は手順5の1回です（`legacy_polling`の印による既存の扱い）。
- 再ポーリングでは、手順3は何も出しません。遅れて届いた入力のレーンだけが、その入力の時刻まで進みます。
- HLNの進行（`advance_hln`）は、手順3で`T`まで進める動作のままです。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy_hold.rs`）

ゲージは、途中で閉店しないもの（NORMAL）にします。HCNは1000〜2000です。保持のカウンターは、200msを超えた時点（200.001ms）で1回分になり、向きが変わっても値を引き継ぎます。

| ID | 譜面と入力 | 期待値（保持ゲージのイベント） |
|---|---|---|
| O2-1 | KEY1に1200のノート、KEY2にHCN。KEY2を1000でPress、1200.0でRelease。KEY1を1200.8でPress | 回復0回。ダメージ2回（1600.001、1800.001）。KEY1のノートはPGREAT。修正前は1200.001に回復が1回出る |
| O2-2 | O2-1のレーンを入れ替える（KEY1にHCN、KEY2に1200のノート） | O2-1と同じ回数と時刻 |
| O2-3 | O2-1で、KEY2のReleaseを1200.5にする | 回復1回（1200.001）。ダメージ3回（1401.001、1601.001、1801.001） |
| O2-4 | O2-1で、KEY1の入力をなくす | O2-1と同じ回数と時刻 |
| O2-5 | KEY1とKEY2の両方にHCN。KEY1を1000でPressし2000でRelease、KEY2を1000でPressし1200.0でRelease、1200.9でPress、2000でRelease | KEY1の回復は1200.001、1400.001、1600.001、1800.001の4回。KEY2のイベントの列は、KEY2だけの譜面で同じ入力をした列と同じ |
| O2-6 | S5-1〜S5-3 | 期待値を変えずに通る |

- O2-1〜O2-5は、手動プレイ、その記録のリプレイ、G-BATTLEの相手のリプレイの3つで実行し、イベントの列（時刻・向き・量）とゲージが一致することを確認します。
- それぞれ3通りの更新で実行し、イベントの回数と時刻、最終のゲージが同じことを確認します。
- CNの終点の判定（早い離しのPOOR）は、どのテストでも修正の前後で変わりません。

### 未確認の点（オーナーの再レビューの修正）

- O1: 譜面`Q`の格納順が実際に逆になるかは、実行で確かめていません。O1-1で確認します。
- O1: 分岐の評価の直前だけは、AUTOを整数msでない時刻まで進めます。逆順の組が評価時刻をまたぐ場合、時刻が前のノートは評価後に持ち越されます。評価後の再開位置（`skip_before`の`partition_point`）は時刻順の並びを前提にしているので、この場合の動作は確認していません。動的`#CONDITIONAL`の譜面は読み直しを行わないので、現状では逆順になりません。
- O2: 期待値の時刻（`.001`の付き方、向きが変わった後のカウンターの引き継ぎ）は、`advance_hcn_counter`と`hcn_timer_for_pair`の読み取りから求めました。実行で確かめてください。
- O2: 同じmsの中で、あるレーンの保持ゲージと別のレーンの判定がゲージの上限や下限に当たる場合、反映の順はレーンの処理順です。一括更新と、入力が再ポーリングで届く分割更新とで、この順が変わることがあります。判定の反映順が持つ既存の性質と同じで、リプレイは`applied_after`で再現します。

## オーナーの再レビューの修正、HLN（2026-12-11）

対象commitは`504ee528`（ブランチ`legacy-clean`）です。O2と同じ問題がHLNに残っているという指摘への対応です。この節を書いた時点で、修正は未実装です。期待値はコードの読み取りから求めたもので、実行では確かめていません。

### O3: 別のレーンの入力で、HLNの保持時間が過剰に積分される

**原因**

- `JudgeEngine::process_input_with_auto_note`（`judge/engine/mod.rs`）は、入力の判定の前に`self.core.advance_hln(chart, input.time)`を呼びます。`update_hln_input`（`hln.rs`）も、入力の反映の後に`advance_hln(chart, input.time)`を呼びます。`advance_hln`は、すべてのHLNを`now`まで進めます。
- KEY1の1200.8の入力を処理するとき、KEY2のHLNも1200.8まで進みます。KEY2の1200.0の離鍵はまだ反映されていないので、1200.001に保持の回復が出ます。後でKEY2の離鍵を処理しても、`body.last`が1200.8まで進んでいるので戻りません。
- `advance_hln`は、保持の積分のほかに、始点の見逃し、早離しの猶予の期限、終点の確定も行います。どれも同じ経路で、別のレーンの入力によって先に進みます。始点の見逃しは、その時点の`hln.held`から保持の向きを決めます。終点の確定は、`pending_release`の有無で判定を決めます。そのレーンの同じms内の入力が未反映だと、結果が変わります。
- `session/hcn.rs`の`next_hold_outcome`も、HCNの保持ゲージのイベントの時刻まで`advance_hln`を全レーンについて呼びます。O2でHCNをレーン別に進めるようにしたので、レーン`L`の入力の時刻までの積分が、ほかのレーンのHLNを`T`より先へ進めます。

**直し方**

- `JudgeCore::advance_hln`に、対象のレーンを指定する形を足します（例: `advance_hln_in(chart, now, lane: Option<Lane>)`。`advance_hln`は`None`で呼ぶ）。`Some(lane)`のときは、`pair.lane`がそのレーンのペアだけを処理します。末尾のレーン代表（`lanes[idx].active_long`）の更新も、そのレーンだけにします。処理の中身は共有し、複製しません。
- `process_input_with_auto_note`の判定の前の呼び出しは、LEGACYでは入力のレーンを指定します（`self.is_legacy().then_some(input.lane)`）。
- `update_hln_input`の末尾の呼び出しも、LEGACYでは入力のレーンを指定します。`JudgeCore`はルールを知らないので、対象のレーンを引数で受け取ります。
- `process_misses_at_filtered`の冒頭の呼び出しは、LEGACYで`lane_filter`があるとき、そのレーンを指定します。時刻は`T`なので、手順3の後では何も起こしませんが、対象を揃えます。
- `next_hold_outcome`に対象のレーンを渡せるようにします。レーン別のHCNの積分（`integrate_legacy_edge`からの呼び出し、主セッションと相手）は入力のレーンを、手順3の積分は全レーンを指定します。
- `integrate_legacy_holds(T)`（手順3）の`advance_hln(chart, T)`は、全レーンのままです。
- 進行済みの時刻は、ペアごとの`body.last`、`body.activated`、`body.ended`が持っています。新しい状態は足しません。
- LEGACYでない経路は、すべて`None`（全レーン）で呼び、動作を変えません。

**ポーリングの中で進む時点**

| 時点 | 進めるレーン | 時刻 | 起きること |
|---|---|---|---|
| 手順3（各レーンの処理より前） | 全レーン | `T` | 期限が`T`以前の、始点の見逃し、早離しの猶予の確定、終点の確定。`T`までの保持の積分。イベントは譜面時刻順で、同時刻はレーン順。HCNの`T`までの分と合わせて反映する |
| 手順4、レーン`L`の入力（時刻`e`）で、HCNの保持を`e`まで積分するとき | レーン`L` | HCNのイベントの時刻 | レーン`L`のHLNの、その時刻までの分 |
| 同じ入力の判定の直前 | レーン`L` | `e` | レーン`L`のHLNの、期限が`e`以前の始点の見逃し・猶予の確定・終点の確定と、`e`までの保持の積分。キーの状態は入力の直前のもの |
| 同じ入力の反映の後（`update_hln_input`の末尾） | レーン`L` | `e` | 入力で始点を捕捉した短いHLNの、終点の確定など |
| 手順4、入力のないレーンの通過処理 | そのレーン | `T` | 手順3で済んでいるので、何も起きない |
| 手順5 | なし | なし | HLNは進めない。閉店の確認だけ |
| 次のポーリングの手順3 | 全レーン | `T + 1ms` | 入力のなかったレーンの、`T`より後の分 |

- 始点の見逃し: 期限は始点 + BAD幅 + 1µsです。そのレーンについて、期限以降の最初の「手順3」または「そのレーン自身の入力の判定の直前」で確定します。見逃しの時点の保持の向き（`body.held`）は、そのレーンの、期限より前に処理した入力で決まります。
- 早離しの猶予: 期限は離した時刻 + 猶予です。同じく、そのレーンについてだけ確定します。LEGACYの既定の窓では猶予が0なので、離した入力の処理の中で確定します。
- 終点の確定: 時刻は終点（猶予の期限が先ならその期限）です。同じく、そのレーンについてだけ確定します。同じms内の、終点より前のそのレーンの離鍵は、確定より先に反映されます。
- 保持ゲージで0になっても、そのポーリングは最後まで処理します。閉店の確認は手順5の1回です。
- 再ポーリングでは、手順3は何も出しません。遅れて届いた入力のレーンだけが、その入力の時刻まで進みます。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy_hold.rs`）

ゲージは、途中で閉店しないもの（NORMAL）にします。HLNは1000〜2000です。保持のカウンターは、200msを超えた時点（200.001ms）で1回分になり、向きが変わっても値を引き継ぎます。

| ID | 譜面と入力 | 期待値（保持ゲージのイベント） |
|---|---|---|
| O3-1 | KEY1に1200のノート、KEY2にHLN。KEY2を1000でPress、1200.0でRelease。KEY1を1200.8でPress | 回復0回。ダメージ2回（1600.001、1800.001）。KEY1のノートはPGREAT。修正前は1200.001に回復が1回出る |
| O3-2 | O3-1のレーンを入れ替える（KEY1にHLN、KEY2に1200のノート） | O3-1と同じ回数と時刻 |
| O3-3 | O3-1で、KEY1の入力をなくす | O3-1と同じ回数・時刻・向き。HLNの判定のイベントも同じ |
| O3-4 | O3-1で、KEY2のReleaseを1200.5にする | 回復1回（1200.001）。ダメージ3回（1401.001、1601.001、1801.001） |
| O3-5 | O3-1で、KEY2を1200.2でRelease、1200.9でPress、2000でRelease（同じms内の離鍵と押し直し） | 回復4回（1200.001、1401.401、1601.401、1801.401）、ダメージ0回。KEY1の入力をなくした場合と同じ列 |
| O3-6 | KEY1に1200のノート、KEY2にHLN、KEY3にHCN（1000〜2000）。KEY2とKEY3を1000でPress。KEY3を1200.0でRelease、KEY2を2000でRelease。KEY1を1200.8でPress | KEY3（HCN）は回復0回、ダメージ2回（1600.001、1800.001）。KEY2（HLN）の回復は1200.001、1400.001、1600.001、1800.001の4回 |
| O3-7 | O3-6で、離すレーンを入れ替える（KEY2のHLNを1200.0でRelease、KEY3のHCNを2000でRelease） | KEY2（HLN）は回復0回、ダメージ2回（1600.001、1800.001）。KEY3（HCN）の回復は1200.001から200msごとに4回 |
| O3-8 | KEY1にHCN 1000〜2000、KEY2にHLN 1000〜2000。両方を1000でPress。KEY2を1200.0でRelease。KEY1を1200.3でRelease、1200.9でPress、2000でRelease | KEY2（HLN）は回復0回。KEY2のイベントの列が、KEY1の入力を「1000でPress、2000でRelease」にした場合と同じ |

次のテストは、別のレーンの入力で、始点の見逃し・猶予・終点の確定が先に進まないことを確認します。期待値は「KEY1の入力をなくした場合と、KEY2のイベントの列（判定、保持ゲージ、保持音、それぞれの時刻）が同じ」です。KEY1には1200のノートを置き、1200.8でPressします。RANKはNORMAL（BAD幅200ms）です。

| ID | KEY2の譜面と入力 | 確認する点 |
|---|---|---|
| O3-9 | HLN 1000〜2000。始点を押さず、1200.0005でPress（見逃しの期限1200.001より前）し、2000でRelease | 始点の見逃しの時点の保持の向き |
| O3-10 | O3-9で、Pressを1200.5（期限より後）にする | 同上 |
| O3-11 | HLN 1000〜1200.5。1000でPress、1200.2でRelease（終点より前） | 終点の確定の判定と時刻、終端音 |
| O3-12 | HLN 1000〜1200.5。1000でPressし、1300でRelease | 終点の確定が、1201のポーリングの最初に出る |
| O3-13 | EXPAND JUDGEなど、HLNの早離しの猶予が0でない設定がある場合だけ。HLN 1000〜2000を1000でPressし、猶予の期限が1200ms台に来る時刻でReleaseし、同じms内でPressし直す | 猶予の取り消しが、KEY1の入力の有無で変わらない |

- O3-1〜O3-12は、手動プレイ、その記録のリプレイ、G-BATTLEの相手のリプレイの3つで実行し、イベントの列（時刻・向き・量）、判定の列、ゲージが一致することを確認します。
- それぞれ3通りの更新で実行し、イベントの回数と時刻、判定数、最終のゲージが同じことを確認します。
- O2-1〜O2-6、S5-1〜S5-3、`session/tests/hln.rs`、`kaleid.rs`のLEGACYでないテストは、期待値を変えずに通ることを条件にします。

### 未確認の点（HLN）

- 期待値の時刻は、`advance_hln`の保持の積分（`INTERVAL_US + 1`で1回分）の読み取りから求めました。HLNの始点を押した時点で`body.last`が入力の時刻になる前提です。実行で確かめてください。
- O3-1〜O3-5のHLNの判定のイベント（1200.0の離鍵の判定の種類）は、期待値に書いていません。別のレーンの入力がない場合（O3-3）と同じであることを条件にしています。
- O3-9: 1200.0005のPressがHLNの始点を捕捉するかどうかは確認していません。捕捉する場合も、KEY1の入力の有無で結果が変わらないことが条件です。
- O3-13: LEGACYでHLNの早離しの猶予が0でなくなる設定があるかは確認していません。なければ、このテストは作りません。
- 同じmsの中で、あるレーンのHLNの保持ゲージと別のレーンの判定がゲージの上限や下限に当たる場合の反映順は、O2と同じくレーンの処理順です。

## オーナーの再レビューの修正（2026-12-12）

対象commitは`a3bb22e8`（ブランチ`legacy-clean`）です。OpenLR2の動作は、ローカルに置いたソース（`LR2/LR2_bmsload.cpp`、`LR2/Scene04_Play.cpp`）で確かめました。この節を書いた時点で、修正は未実装です。BMZの期待値は、ソースとBMZのコードの読み取りから求めたもので、実行では確かめていません。同一レーンへの複数キーの割り当ては、別のPRで扱うので対象外です。

### O4-1: LNが同時刻の地雷を置き換えた譜面で、プレイの準備が総ノーツ数を変える

**OpenLR2の動作**

`ParseBmsFile`のノートの配置は、同じレーンで同時刻の単独のオブジェクトをLNが置き換えるとき、置き換えられたオブジェクトの種類を見ずに総ノーツ数を1減らします。地雷は総ノーツ数に入っていないので、地雷を置き換えると、総ノーツ数は配置されたノートの数より1少なくなります。`openlr2_objects.rs`の`rebuild`は、これを再現しています。

**原因**

`transform_chart_for_play`（`preload.rs`）は、アシストがすべてOFFでも`apply_chart_assists`（`assist.rs`）を呼びます。その末尾の`refresh_total_notes`が、レーンの採点ノートを数え直して`total_notes`に入れます。比較ツール（`examples/legacy_compare.rs`）はこの経路を通らないので、比較では見つかりません。

**直し方**

- `refresh_total_notes`を、差分で更新する形に変えます。処理の前に採点対象のノート（`is_scored_head`で、FREE ZONEの内側でないもの）を数えておき、処理の後の数との差を`total_notes`に足します。差が0なら`total_notes`を変えません。
- 呼び出しは3か所です（`assist.rs`の`apply_chart_assists`と`apply_extra_note_assist`、`assist/auto_scratch.rs`）。どれも「前の数」をその関数の入口で取ります。
- 通常の読み込みの譜面は、`total_notes`が数え直した値と同じなので、結果は変わりません。この前提を、LEGACYでない既存のテストで確認します。
- 総ノーツ上限（`LegacyJudge::capped`）と`scored_note_count`は変えません。どちらも`total_notes`から求めます。

**テスト**

譜面`M`は、`#BPM 120`、`#WAV01 k.wav`、`#00151:00010100`、`#001D1:00020000`、`#00212:01`です。KEY1に2500〜3000msのLN、同じ2500msに地雷、KEY2に4000msのノートです。

| ID | 配置 | 手順 | 期待値 |
|---|---|---|---|
| O4-1a | `crates/bmz-chart/src/import/openlr2.rs` | `M`をLEGACYで読み込む | `total_notes`が1。KEY1のノートはLNの始点と終点だけで、地雷はない |
| O4-1b | `crates/bmz-player/src/screens/play_session/preload.rs` | `M`を、アシストがすべてOFF、LNの設定がAUTO LNで、プレイの準備（`transform_chart_for_play`）に通す | `chart.total_notes`が1、`scored_note_count`が1 |
| O4-1c | 同上 | O4-1bの譜面でセッションを作り、KEY1を2500でPress、3000でRelease、KEY2を4000でPress | LNがPGREAT、KEY2のノートは判定なし。PGREAT 1、EX 2、BP 0。総ノーツ数1 |
| O4-1d | 同上 | `M`をBeatorajaで準備に通す | `total_notes`が修正の前後で同じ（2） |
| O4-1e | `crates/bmz-player/src/assist.rs` | 通常の譜面に、地雷の追加、地雷の除去、ノート追加、AUTO SCRATCHを掛ける | `total_notes`が修正の前後で同じ |
| O4-1f | `preload.rs` | `M`のKEY2のノートをスクラッチ（`#00216:01`）にして、AUTO SCRATCHで準備に通す | `total_notes`が0（1から、外したスクラッチの1を引く） |

O4-1cは3通りの更新で実行します。

### O4-2: 不可視ノートと地雷だけのレーンで、余計なPOORが出る

**OpenLR2の動作**

- `ProcNoteOnTiming`は、レーンのカーソルがオブジェクトの数と同じ（最後のオブジェクトの後ろ）で、レーンのキー音の記録（`noteVal`）が正のとき、何も判定せずに戻ります。`noteVal`が0以下のときは、最後のオブジェクトの後ろ（空きスロット）を判定し、カーソルを進めます。カーソルがオブジェクトの数を超えた後は、この確認に掛かりません。
- `noteVal`は、ノートを判定したときと、`ProcGame`のオブジェクトの処理で不可視ノートを通過したときに入ります。地雷の通過では入りません。0以下に戻す処理はありません。
- `ProcGame`は、時刻がポーリングの時刻より前（`realTiming < t142`）のオブジェクトを処理してから、各レーンの`ProcNoteOnTiming`を呼びます。時刻がポーリングの時刻と同じ不可視ノートは、次のポーリングで通過します。

**原因**

`cap.rs`の`in_free_slots`は、オブジェクトが地雷だけのレーンで、最後の地雷を通過したら、空きスロットへ移行します。不可視ノートを見ていません。

**直し方**

- `in_free_slots`にポーリングの時刻を渡します（`process_free_slot`の呼び出しから）。移行を決めるとき、そのレーンの`NoteKind::Invisible`のノートに、時刻（µs）がポーリングの時刻（整数msのµs）より小さいものがあれば、移行しません。
- 移行しなかった場合、以後のポーリングでも同じ結果になります。通過した不可視ノートは増えるだけなので、追加の状態は要りません。
- 移行した場合は、`free_slots[lane].entered`が立ち、従来どおり続きます。後で不可視ノートを通過しても変わりません。
- `lane_buffer`のオブジェクトの数と`only_mines`は変えません。不可視ノートは数えません。
- `recurse_into_free_slot`（最後のノートのBADからの連鎖）は変えません。OpenLR2では`ProcNoteOnTiming`の確認を通らない経路です。
- AUTOレーンと動的`#CONDITIONAL`の譜面は、従来どおり移行しません。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy.rs`、BMSのテキストから読み込む）

共通の行は`#BPM 120`、`#WAV01 k.wav`、`#WAV02 k.wav`です。1小節は2000msです。入力はKEY2の6000msのPressだけです。

| ID | 譜面 | 期待値 |
|---|---|---|
| O4-2a | `#00131:01`（不可視、2000ms）、`#002D1:02`（地雷、4000ms）、`#00312:01`（KEY2、6000ms） | KEY1に判定なし。KEY2がPGREAT。EX 2、BP 0。総ノーツ数1 |
| O4-2b | O4-2aから不可視ノートを除く | KEY1に、ノートIDのないPOORが4002msに1つ。総ノーツ上限に達し、KEY2は判定なし。EX 0、BP 1（修正の前後で同じ） |
| O4-2c | `#001D1:02`（地雷、2000ms）、`#00231:01`（不可視、4000ms）、`#00312:01` | 不可視ノートはまだ通過していないので移行する。KEY1に、ノートIDのないPOORが2002msに1つ。KEY2は判定なし。EX 0、BP 1 |
| O4-2d | `#002D1:02`と`#00231:01`（地雷と不可視が同じ4000ms）、`#00312:01` | 移行を決めるポーリング（4002ms）で、不可視ノートは通過済み。KEY1に判定なし。KEY2がPGREAT。EX 2、BP 0 |
| O4-2e | O4-2aで、KEY1を3900から4100まで押して地雷に被弾する | 被弾の後もKEY1にPOORなし。KEY2がPGREAT。BPは被弾の1 |
| O4-2f | O4-2aを全AUTOで実行する | KEY2がPGREAT、KEY1に判定なし（従来どおり） |

- 3通りの更新で実行します。
- O4-2bとO4-2cのPOORの時刻は、レビューの報告（地雷4000msに対して4002ms）と同じ間隔を当てはめたものです。実行で確かめます。
- 比較ツールに、O4-2aとO4-2cの形（不可視ノートと地雷だけのレーン）を足せる場合は、オラクルとの一致も確認します。

### O4-3: 負の入力オフセットで、判定表示が打鍵より早く始まる

**原因**

`GameSession::judge_legacy_edge`（`session/legacy_poll.rs`）は、`apply_judge_outcome`を直接呼びます。LEGACYでない経路の`apply_input_outcome`（`session/input.rs`）が行う表示時刻の補正を通りません。

**直し方**

- `judge_legacy_edge`は、`apply_input_outcome(self, input, outcome)`を呼びます。`apply_input_outcome`を`pub(super)`にして共有し、式を複製しません。
- 式は既存のままです。手動の入力（`InputSource::Human`）は`max(入力の時刻, 入力の時刻 − 入力オフセット)`、リプレイとAUTOは補正なし（イベントの時刻）です。
- 入力によらない判定（`poll_legacy_lane`、地雷、ポーション、保持ゲージ）は変えません。
- G-BATTLEの相手（`LegacyOpponent`）は、リプレイかAUTOなので変えません。
- 採点時刻、リプレイの記録、キー音の時刻は変えません。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy.rs`）

KEY1に2000msのノートを置きます。「表示の時刻」は、判定表示のイベントの`display_time`です。

| ID | 条件 | 期待値 |
|---|---|---|
| O4-3a | 入力オフセット−50ms。Humanの入力（採点時刻2000ms、打鍵は2050ms） | PGREAT、判定の時刻2000ms、時刻差0、表示の時刻2050ms |
| O4-3b | 入力オフセット+50ms。Humanの入力（採点時刻2000ms） | 表示の時刻2000ms |
| O4-3c | 入力オフセット0。Humanの入力 | 表示の時刻2000ms |
| O4-3d | O4-3aの記録を、入力オフセット−50msのまま再生する | 表示の時刻2000ms。判定は記録時と同じ |
| O4-3e | 入力オフセット−50ms、全AUTO | 表示の時刻2000ms |
| O4-3f | 入力オフセット−50ms、入力なし | 見逃しのPOORの表示の時刻が、そのイベントの時刻と同じ |
| O4-3g | O4-3a〜O4-3eを、ルールをBeatorajaにして実行する | 表示の時刻がLEGACYと同じ |
| O4-3h | 入力オフセット−50ms。Humanの入力の採点時刻が2000.4ms、次に2000.8msにKEY2（2000msのノート）を押す。0.4msずつの更新 | 再ポーリングで処理した入力も、表示の時刻が打鍵の時刻（2050.8ms） |

### O4-4: 文書

- `docs/legacy-openlr2-parity.md`と`.en.md`の「既知の差と未定義動作」に、「ポーリングの間隔」を足しました。OpenLR2の`POLLGAP`、同じ打鍵でも途中のポーリングの有無で判定が変わる例、比較で確認している範囲を書いています。
- 同じ2文書の保存リプレイの集計を、232件一致・2件対象外（P-ATTACK、`#LNMODE 2`）に直しました。
- `docs/legacy-judge.md`の「意図した差と制限」に、ポーリングの間隔を足しました。

例の根拠は次のとおりです。`ProcGame`は、`GetTimeWrap() < timetick + POLLGAP`の間は何もせずに戻ります。同じレーンに2000msと2200msのノートがあり、2202msにだけ押した場合、2201msにポーリングがあれば、そこで2000msのノートが見逃しになり、2202msの押下は2200msのノートに当たります。2200msの次が2202msなら、2202msの押下は、先頭に残っている2000msのノートの見逃しの処理に使われます。

### 未確認の点（2026-12-12）

- O4-1: 通常の読み込みの譜面で、`total_notes`が採点ノートを数え直した値と常に同じかは、既存のテストでの確認に任せています。違う経路があれば、LEGACYでない場合の結果が変わります。
- O4-1c: KEY2のノートが、総ノーツ上限に達した後に見逃しのPOORにならないこと（BP 0）は、レビューの報告のEX 2と、上限の既存の扱いから書いています。
- O4-2: 配置オプション（MIRROR、RANDOM）を掛けたとき、OpenLR2が不可視ノートのレーンをどう動かすかは確認していません。BMZは、配置の後の不可視ノートのレーンで判定します。
- O4-2: BPM反転の後は、OpenLR2はオブジェクトの処理に折り返す前の時刻を使います。BMZの判定に渡す時刻との対応は確認していません。
- O4-4: 保存リプレイの対象外の2件目が`#LNMODE 2`の譜面であることは、PRの本文の記述によります。

## オーナーの再レビューの修正、不可視ノート（2026-12-12）

対象commitは`bbc6d276`（ブランチ`legacy-clean`、ルール名は`RuleMode::Lr2`）です。OpenLR2の動作は、ローカルに置いたソースで確かめました。この節を書いた時点で、修正は未実装です。BMZの期待値は読み取りから求めたもので、実行では確かめていません。

### OpenLR2の動作

- **配置の対象**: `ParseBmsFile`（`LR2_bmsload.cpp`）のノートの配置のループは、`op`が`CHANNEL_1P_NOTE_SC`（10）以上、`CHANNEL_1P_HIDDEN_SC`（30）未満のオブジェクトだけを、配置の表（`noteRandomTable`）やノート単位の配置で動かします。それ以外は動かしません。
- **地雷**: 読み込みの途中で`op`から120を引き、通常ノートと同じ`op`（10〜29）にして`mine`に値を入れます。配置の対象です。
- **不可視ノート**: `op`は30〜49のままで、配置の対象外です。DPのFLIP（`op`に10を足す・引く処理）も、同じ分岐の中にあるので掛かりません。
- **MIRROR**: 5鍵は`noteRandomTable[p][i] = 6 − i`（`i`は1〜5）、7鍵は`8 − i`です。スクラッチを含める設定では0からの反転です。
- **キー音の記録**: `ProcGame`（`Scene04_Play.cpp`）は、時刻がポーリングの時刻より前のオブジェクトを順に処理し、不可視ノートでは`bmsobj_note[op − 30].noteVal = val`を行います。添字は配置の前のレーンです。
- **レーンの末尾**: `ProcNoteOnTiming`は、`note_count == count`かつ`noteVal > 0`のとき、判定せずに戻ります。確認は呼び出しのたびに行います。`note_count`が`count`を超えた後（空きスロットを1つでも消費した後）は、この確認に掛かりません。
- **空きスロットの消費**: 地雷は、ポーリングの時刻が地雷の時刻を超えた時点で通過し、`note_count`が進みます。空きスロットは、押下が当たるか、期限（`timing − realTiming > judgetime[2]`、200ms）を過ぎてPOORになるまで、`note_count`を進めません。POORは、処理済みのノート数が総ノーツ数より少ないときだけ出ます。
- **地雷の通過と被弾**は`noteVal`を変えません。

### O5-1: MIRRORで不可視ノートまで動き、余計なPOORが出る

**原因**

`apply_lane_permutation`（`arrange/permutation.rs`）が、レーンのノートを種類によらず動かします。`cap.rs`の`in_free_slots`は、動かした後のレーンで不可視ノートを探します。比較ツール（`examples/legacy_compare.rs`の配置の表の適用）も、全ノートを動かしています。

**直し方**

- LR2ルールでは、配置の処理が`NoteKind::Invisible`のノートを動かしません。`apply_lane_permutation`に、不可視ノートを残す指定を足します（引数、または不可視ノートを先に取り分けて後で元のレーンへ戻す形）。レーンの中の並びは、時刻順を保ちます。
- 呼び出し元（`permutation.rs`の5か所、`pipeline.rs`の2か所）は、ルールがLR2のときだけこの指定を付けます。`apply_note_arrange`など、ノート単位の配置とDPのFLIPも、LR2ルールでは不可視ノートを対象から外します。
- LR2以外のルールの配置は変えません。7to9などBMZ独自の鍵数変換、BATTLEの複製、G-BATTLEの表示用の複製は、この修正の対象にしません。
- `in_free_slots`は、譜面のレーンのまま不可視ノートを見ます。追加の対応表は要りません。
- 比較ツールの配置の表の適用も、不可視ノートを動かさないようにします。

**テスト**（`crates/bmz-player/src/screens/play_session/preload.rs`でプレイの準備に通し、セッションを作る。配置だけの確認は`arrange/permutation.rs`）

譜面`V`は、`#PLAYER 1`、`#BPM 120`、`#RANK 2`、`#WAV01 k.wav`、`#WAV02 a.wav`、`#00135:01`（KEY5の不可視、2000ms）、`#002D1:02`（KEY1の地雷、4000ms）、`#00312:01`（KEY2、6000ms）です。5鍵です。

| ID | 条件 | 入力 | 期待値 |
|---|---|---|---|
| O5-1a | `V`、MIRROR、LR2 | 配置だけを確認する | 地雷はKEY5、不可視ノートはKEY5、通常ノートはKEY4 |
| O5-1b | `V`、MIRROR、LR2 | 6000msにKEY4をPress | KEY5に判定なし。KEY4がPGREAT。EX 2、BP 0。修正前は4002msにKEY5のPOORが出て、EX 0、BP 1 |
| O5-1c | `V`、正規、LR2 | 6000msにKEY2をPress | 地雷のKEY1に不可視ノートがないので、4002msにKEY1のPOOR（ノートIDなし）。KEY2は判定なし。EX 0、BP 1 |
| O5-1d | `V`、RANDOM、KEY1がKEY5へ移る配置を指定、LR2 | 6000msに、KEY2の移動先をPress | O5-1bと同じ（POORなし、PGREAT、EX 2、BP 0） |
| O5-1e | `V`、RANDOM、KEY1がKEY3へ移る配置を指定、LR2 | 同上 | 4002msにKEY3のPOOR。押したノートは判定なし。EX 0、BP 1。不可視ノートはKEY5のまま |
| O5-1f | `V`、MIRROR、Beatoraja | 配置だけを確認する | 不可視ノートがKEY1へ移る（修正の前後で同じ） |
| O5-1g | `V`の不可視ノートを`#00131:01`（KEY1）にした譜面、MIRROR、LR2 | 6000msにKEY4をPress | 地雷はKEY5、不可視ノートはKEY1。4002msにKEY5のPOOR。EX 0、BP 1 |

- O5-1b〜O5-1eとO5-1gは、手動プレイ、その記録のリプレイ、G-BATTLEの相手のリプレイで実行し、判定の列・EX・BP・ゲージが一致することを確認します。それぞれ3通りの更新で実行します。
- POORの時刻（4002ms）は、既存のテスト`o4_2b`と同じ間隔です。

### O5-2: 開始直後の地雷の後、最初の空きスロットを消費する前の不可視ノートが効かない

**原因**

`in_free_slots`は、`free_slots[lane].entered`が一度`true`になると、不可視ノートを確認しません。0msの地雷を通過した時点では、125msの不可視ノートがまだ通過していないので`entered`が立ちます。OpenLR2は、最初の空きスロットを消費するまで、呼び出しのたびにキー音の記録を確認します。

**直し方**

- `in_free_slots`の確認の順を、次のようにします。
  1. AUTOレーン、動的`#CONDITIONAL`の譜面、地雷だけでないレーン、未通過の地雷があるレーンは、従来どおり`false`。
  2. 空きスロットを1つも消費していない（`free_slots[lane].used == 0`）間は、そのレーンに、時刻がポーリングの時刻より前の不可視ノートがあれば`false`。`entered`は立てません。
  3. それ以外は`true`。
- `used`が、判定で消費した空きスロットの数（OpenLR2の`note_count − count`）を表していることを、実装で確認します。押下が当たらず、期限も過ぎていない呼び出しでは増えないことが条件です。
- 不可視ノートの確認は、レーンのノートを毎回走査しなくて済むように、レーンごとの最初の不可視ノートの時刻を`lane_buffers`と同じ形で持てます。通過した不可視ノートは増えるだけなので、一度`false`になった後は、ずっと`false`です。
- `recurse_into_free_slot`（最後のノートのBADからの連鎖）は変えません。空きスロットを消費するので、以後は手順3です。
- 空きスロットを消費した後に不可視ノートを通過する場合（`o4_2c`）は、`used`が1以上なので変わりません。

**テスト**（`crates/bmz-gameplay/src/session/tests/legacy.rs`、`o4_2a`〜`o4_2f`の隣）

譜面`W`は、`#PLAYER 1`、`#BPM 120`、`#RANK 2`、`#WAV01 k.wav`、`#WAV02 a.wav`、`#000D1:02`（KEY1の地雷、0ms）、`#00031:00010000000000000000000000000000`（KEY1の不可視、125ms）、`#00112:01`（KEY2、2000ms）です。正規配置です。

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| O5-2a | `W`。2000msにKEY2をPress | KEY1に判定なし。KEY2がPGREAT。EX 2、BP 0。修正前は200msにKEY1のPOORが出て、EX 0、BP 1 |
| O5-2b | `W`から不可視ノートを除く。同じ入力 | 200msにKEY1のPOOR（ノートIDなし）。KEY2は判定なし。EX 0、BP 1（修正の前後で同じ） |
| O5-2c | `W`の不可視ノートを250msにする（`#00031:00000001`、8分割の4つ目）。同じ入力 | 不可視ノートの通過より前に、200msで空きスロットを消費する。200msにKEY1のPOOR。KEY2は判定なし。EX 0、BP 1 |
| O5-2d | `W`。50msにKEY1をPressし60msでRelease、2000msにKEY2をPress | 50msの押下が最初の空きスロットに当たって消費する。以後は不可視ノートが効かない。KEY1の判定の列、EX、BPが、不可視ノートを除いた譜面で同じ入力をした場合と同じ |
| O5-2e | `W`。150msにKEY1をPress（不可視ノートの通過後）し160msでRelease、2000msにKEY2をPress | KEY1の押下は判定なし（空POORも出ない）。KEY2がPGREAT。EX 2、BP 0 |
| O5-2f | `o4_2a`〜`o4_2f` | 期待値を変えずに通る |

- O5-2a〜O5-2eは、手動プレイ、その記録のリプレイ、G-BATTLEの相手のリプレイで、3通りの更新で実行し、判定の列・EX・BP・ゲージが一致することを確認します。
- O5-2cの250msは、8分割（`00000001`の4つ目が3/8）ではずれるので、実装時に位置を合わせます。条件は「不可視ノートの時刻が200msより後」です。

### O5-3: 比較ツールに、不可視ノートの通過によるキー音の記録がない

**原因**

`scripts/legacy-compare/openlr2_oracle.cpp`は、1msごとに`ProcNoteOnTiming`を直接呼びます。`ProcGame`のオブジェクトの処理を通らないので、不可視ノートの通過で`noteVal`が入りません。正規配置の例（`#00131:01`、`#002D1:02`、`#00312:01`）でも、オラクルだけが4002msにPOORを出します。

**直し方（オラクル）**

- 1msのループで、各レーンの`ProcNoteOnTiming`より前に、`ProcGame`と同じ条件で不可視ノートを通過させます。`g->gameplay.bmsobj`のオブジェクトを時刻順に進めるカーソルを持ち、`realTiming`がそのmsより小さい（`realTiming < ms`）オブジェクトのうち、`op`が30〜49のものについて、`bmsobj_note[op − 30].noteVal = val`を行います。
- ほかのオブジェクト（BGM、BGA、BPMなど）の処理は足しません。判定に影響するのは`noteVal`だけです。
- 実装の前に、`ProcGame`のこの分岐に、オートプレイやプレビューの条件が掛かっていないことを、ソースで確認します。

**直し方（BMZのランナー）**

- `examples/legacy_compare.rs`の配置の表の適用で、不可視ノートを動かしません（O5-1と同じ）。
- 判定は`JudgeEngine`を使っているので、O5-2の修正がそのまま効きます。

**回帰テストの置き場所**

| 部分 | 置き場所 | オラクル | 内容 |
|---|---|---|---|
| BMZのセッション | `session/tests/legacy.rs`（O5-2、`o4_2*`）、`preload.rs`（O5-1） | 不要 | 上の表のとおり。`cargo test`で常に走る |
| BMZのランナー | `examples/legacy_compare.rs`のテスト（既存の、配置と入力を並べたテストの隣） | 不要 | 下の3つの例を、ランナーの入力（配置を含む）で実行し、判定の列とEXを確認する。`cargo test -p bmz-gameplay --example legacy_compare`で走る |
| 例の定義 | `scripts/legacy-compare/cases/`に、例ごとに譜面（`.bms`）、オラクルの入力、期待する出力（`J`行と`M`行）をテキストで置く | 不要 | 譜面は3〜8行の合成したもので、第三者の素材を含まない |
| オラクルとの一致 | `scripts/legacy-compare/test_oracle_cases.py`（既存の`test_*.py`と同じ`unittest`） | 要 | 環境変数でオラクルの実行ファイルを指定したときだけ走り、指定がなければスキップする。`cases/`の入力をオラクルとBMZのランナーに与え、両方の出力が期待する出力と同じことを確認する |

- オラクルのビルドは、既存の`scripts/legacy-compare/build_openlr2_oracle.ps1`（`OPENLR2_SOURCE_DIR`にOpenLR2のソースとビルド済みツリー）です。出力先は`.local/openlr2-oracle/openlr2_oracle.exe`です。
- オラクルの実行ファイルを指す環境変数は、`README.md`の表に既存のものがあればそれを使い、なければ足します。名前は実装で決め、`README.md`に書きます。
- `cases/`の期待する出力は、修正したオラクルを一度実行して作り、下の表の値と同じであることを確かめてからコミットします。
- `README.md`と`docs/legacy-openlr2-parity.md`（`.en.md`）の「OpenLR2のオラクル」に、オラクルが不可視ノートの通過を反映することを1行足します。

**例と期待値**（オラクルとBMZのランナーで同じ）

| ID | 譜面と配置 | 入力 | 期待値 |
|---|---|---|---|
| O5-3a | `#BPM 120`、`#WAV01 k.wav`、`#WAV02 k.wav`、`#00131:01`、`#002D1:02`、`#00312:01`。正規 | 6000msにKEY2を押す | 判定は6000msのKEY2のPGREATだけ。4002msのPOORなし。EX 2、BP 0 |
| O5-3b | 譜面`V`、MIRROR | 6000msにKEY4を押す | 判定は6000msのKEY4のPGREATだけ。EX 2、BP 0 |
| O5-3c | 譜面`W`、正規 | 2000msにKEY2を押す | 判定は2000msのKEY2のPGREATだけ。200msのPOORなし。EX 2、BP 0 |
| O5-3d | O5-3aから不可視ノートを除く | 同じ | 4002msにKEY1のPOOR。KEY2は判定なし。EX 0、BP 1（修正の前後で同じ） |

- 修正前のオラクルは、O5-3aで4002msにPOORを出します。O5-3bとO5-3cでも同じ形のPOORを出すはずです。
- 既存の比較（保存リプレイ、合成した譜面）の一致件数が、オラクルの修正の前後で変わらないことを確認します。変わる場合は、不可視ノートと地雷だけのレーンを含むプレイです。件数を`docs/legacy-openlr2-parity.md`に反映します。

### 未確認の点（不可視ノート）

- O5-1: 配置の表の向き（「KEY1がKEY5へ移る」をどの値で指定するか）は、既存の配置のテストに合わせてください。
- O5-1: BATTLEの複製、G-BATTLEの表示用の複製、SP TO DPで、OpenLR2が不可視ノートをどう扱うかは確認していません。比較の対象外の条件です。
- O5-1: 不可視ノートを残すと、押下のキー音と不可視ノーツ表示も、動かす前のレーンになります。OpenLR2のキー音の記録（`noteVal`）と同じ向きですが、押下のキー音の聞こえ方を実機と比べてはいません。
- O5-2: 空きスロットの時刻（−1ms）と期限から、最初のPOORが200msになることは、レビューの報告によります。O5-2dの押下の判定の種類は、期待値に書いていません。
- O5-2: `free_slots[lane].used`が「消費した数」を表すかは、コードの名前からの推定です。
- O5-3: オラクルの出力の書式（レーン番号、判定値）は、`cases/`を作るときに実際の出力から取ります。

## push前のレビューの修正（2026-12-13）

対象commitは`01e14822`（ブランチ`legacy-clean`）です。OpenLR2の動作は、ローカルに置いたソースで確かめました。この節を書いた時点で、修正は未実装です。BMZの期待値は、レビューの報告とコードの読み取りから求めたもので、実行では確かめていません。

| ID | 内容 | 判断 |
|---|---|---|
| O6-A1 | G-BATTLEの画面構成で、1Pの上限と分母が数え直した値になる | 直す |
| O6-A2 | 保持の進行で出たHLNの判定が、処理済みのノート数に入らない | 直す |
| O6-B1 | 練習モードの判定ランクの初期値 | 直す |
| O6-B2 | `#RANDOM` / `#IF`の引数の読み方 | 直さない。差として文書に書く |
| O6-B3 | 先頭がカンマの行 | 直さない。差として文書に書く |
| O6-B4 | OpenLR2のオブジェクトがない位置のイベントの時刻 | 直す |
| O6-C1 | スクラッチを1ms以内に押して離すと押下が消える | 直す |
| O6-C2 | 評価の位置がないリプレイを相手で再生したときの入力 | 直す |
| O6-C3 | 主が閉店した更新での相手の採点 | 直す |

### O6-A1: G-BATTLEの画面構成での総ノーツ上限と分母

**OpenLR2**

- `ghostBattle`のとき、`ProcGame`は2P側のレーン（10〜19）の`ProcNoteOnTiming`を呼びません（`Scene04_Play.cpp`）。
- `player[p].totalnotes`は読み込みの`noteCount`で、LNが同時刻の単独のオブジェクトを置き換えると1減ります（`LR2_bmsload.cpp`）。プレイ中に数え直しません。

**原因**

- `judge/engine/legacy/mod.rs`の`scored_cap_of`は、`second_player_lanes`があると`scored_note_count_excluding_lanes`でレーンのノートを数え直します。
- 分母も、`play_session/build.rs`の`scored_total_notes`（`battle_presentation`の分岐）と`session/conditional.rs`の`scored_note_count_excluding_lanes`で数え直します。
- 数え直しは、O4-1の「読み込みが決めた総ノーツ数」（LNが地雷を置き換えた分の−1）を失います。

**直し方**

- LR2ルールでは、1P側の採点ノーツ数を、2P側の表示用レーンを足す前の譜面の`scored_note_count`（`total_notes`にLN終点の分を足した値）とします。`build.rs`は、表示用の複製を足す前にこの値を取り、`scored_total_notes`に使います。
- `JudgeEngine`には、プレイヤーごとの上限をこの値で渡します（`set_legacy_second_player_lanes`に上限を足す、または上限を設定する関数を別に足す）。`scored_cap_of`は、渡された値があれば数え直しません。2P側も同じ値です。
- 複製の後も`chart.total_notes`が1P側の値のままなら、その値を使えます。`score.rs`のコメントは「構築の経路で関係が変わる」としているので、実装で確かめてください。
- 動的`#CONDITIONAL`の譜面（`conditional.rs`）は、上限を適用せず、OpenLR2の読み方もしないので、変えません。
- LR2以外のルールは変えません。

**テスト**（`play_session/preload.rs`、O4-1の隣。G-BATTLEの画面構成でセッションを作る）

譜面は、`#BPM 120`、`#00151:00010100`、`#001D1:00020000`、`#00212:01`です。KEY1のLNが2500〜3000ms、同じ2500msの地雷をLNが置き換え、KEY2が4000msです。

| ID | 条件 | 入力 | 期待値 |
|---|---|---|---|
| O6-A1a | 単独、LR2 | KEY1を2500で押し3000で離す。KEY2を4000で押す | PGREAT 1、EX 2、分母1。KEY2は判定なし（現状のまま） |
| O6-A1b | 2P側が表示専用（相手はリプレイ）、LR2 | 同じ | O6-A1aと同じ。修正前はKEY2も判定されてEX 4、分母2 |
| O6-A1c | 2P側が表示専用（相手なし、AUTO）、LR2 | 同じ | 1P側はO6-A1aと同じ |
| O6-A1d | O6-A1b、Beatoraja | 同じ | 修正の前後で同じ |
| O6-A1e | 地雷のない譜面（`#00151:00010100`、`#00212:01`）、O6-A1bの構成 | 同じ | PGREAT 2、EX 4、分母2 |

- O6-A1bとO6-A1cは、3通りの更新で実行します。相手のスコアと分母も、単独で同じ入力をした場合と同じことを確認します。

### O6-A2: 保持の進行で出たHLNの判定

**原因**

`session/legacy_poll.rs`の`integrate_legacy_holds`（主と相手）と、`session/hcn.rs`の`next_hold_outcome`は、`advance_hln` / `advance_hln_in`の結果を`count_legacy_judgements`に渡しません。HLNの判定が`note_current`に入らず、総ノーツ上限に達しません。

**直し方**

- `advance_hln_in`の中で、返す結果を`count_legacy_judgements`に通します。呼び出し元ごとに足すと、漏れと二重計上が起きやすいためです。
- 入力の処理の後にそのレーンのHLNを進める経路（O3）など、すでに数えている呼び出し元があれば、そちらを外します。1つの判定を2回数えないことを、テストで確かめます。
- OpenLR2にHLNはありません。「採点に入る判定は、すべて処理済みのノート数に数える」というOpenLR2の規則を、HLNにも当てます。

**テスト**（`session/tests/legacy_hold.rs`または`hln.rs`）

譜面は、`#BPM 120`、`#HLNOBJ ZZ`、`#00151:00010100`、`#001D1:00020000`、`#00212:01`、`#00213:01ZZ`、`#00314:01`です。総ノーツ数は3（KEY1のLN、KEY2、KEY3のHLN、KEY4の4つから、地雷の置き換えで1減る）です。

| ID | 入力 | 期待値 |
|---|---|---|
| O6-A2a | KEY1を2500〜3000。KEY2とKEY3を4000で押す。KEY3を5100で離す。KEY4を6000で押す | KEY4は判定なし（見逃しPOORも出ない）。EX 6、BP 0。修正前はKEY4もPGREATでEX 8 |
| O6-A2b | O6-A2aから、KEY3を押さない（HLNの始点の見逃し） | HLNのPOORで上限に達する。KEY4は判定なし。EX 4 |
| O6-A2c | O6-A2aから、KEY3を4500で離す（早離し、猶予の後に確定） | 確定した判定で上限に達する。KEY4は判定なし |
| O6-A2d | 地雷を除いた譜面（総ノーツ数4）、O6-A2aの入力 | KEY4がPGREAT。EX 8。処理済みのノート数は4で、5にならない |

- 手動、その記録のリプレイ、G-BATTLEの相手のリプレイを、3通りの更新で実行します。
- O6-A2bとO6-A2cのBPとゲージは、修正前の値から「KEY4の判定がなくなる」分だけ変わることを確認します。HLNの判定そのものは変えません。

### O6-B1: 練習モードの判定ランクの初期値

**OpenLR2**

`ParseBmsFile`は、先頭6文字が`#RANK `の行だけからランクを決めます。`#DEFEXRANK`は読みません。

**原因**

- `app/play_flow/practice.rs`の`load_practice_defaults_for_chart_with_bytes`は、通常の読み込みの譜面から初期値を作ります。この譜面の`judge_rank_spec`は、`#DEFEXRANK`を優先します。
- プレイでは、`apply_practice_property`が、読み直した譜面の`#RANK`を練習設定の値で上書きします。

**直し方**

- ルールがLR2で、プレイが譜面を読み直す条件（動的`#CONDITIONAL`でないBMS / BME / BML / PMS）のとき、初期値を作る譜面にも`openlr2::apply_from_bytes`を掛けます。判定ランク、グラフ、`default_end_time_ms`が、プレイと同じ譜面から決まります。
- `apply_practice_property`は変えません。設定画面で変えた値を使う動作は、ほかのルールと同じです。
- 保存済みの練習設定は移行しません。修正前に作られた初期値と、利用者が選んだ値を区別できないためです。

**テスト**（`app/play_flow/practice.rs`または`screens/practice.rs`）

| ID | 譜面 | 期待値 |
|---|---|---|
| O6-B1a | `#RANK 3`、`#DEFEXRANK 100`、`#00111:01`。LR2、保存済みの設定なし | 練習の初期値がEASY（`#RANK 3`）。プレイの判定幅が、練習でないプレイと同じ。修正前はNORMAL |
| O6-B1b | `#DEFEXRANK 67`、`#00111:01`（`#RANK`なし）。LR2 | 初期値が、練習でないプレイと同じ（NORMAL）。修正前はHARD |
| O6-B1c | O6-B1a、Beatoraja | 修正の前後で同じ |
| O6-B1d | O6-B1a、保存済みの設定あり | 保存した値のまま |
| O6-B1e | `#BPM 120`、`#00031:01`、`#00211:01`（原点がずれる譜面）。LR2 | 終了時刻の既定値とグラフが、読み直した譜面の時刻から決まる |

### O6-B2、O6-B3: 分岐の引数と、先頭がカンマの行（直さない）

**OpenLR2**

- `#RANDOM`: 先頭7文字が`#RANDOM`なら、9文字目以降を`atol`で読み、乱数を1回引きます。`#IF`: `#ENDIF`でなく先頭3文字が`#IF`なら、5文字目以降を`atol`で読みます。
- `DealWhiteSpace`（`En_fileutil.cpp`）は、行の長さが3以上の間、行頭のカンマを1文字ずつ外します。その後で、先頭が`#`かどうかを見ます。

**判断**

- どちらも、`bms_rs_adapter`（`lr2_resolver.rs`、`random.rs`）と通常の読み込みの動作で、全ルール共通です。このPRは変えていません。
- LR2の読み直しだけを合わせると、選曲画面の譜面情報（ノーツ数、キーモード）、ほかのルール、保存済みのリプレイの分岐と食い違います。先頭がカンマのヘッダー行（`,#WAV01`など）は通常の読み込みが読まないので、読み直しだけでは音の定義も合いません。
- 全ルールの読み込みを変えるのは、このPRの範囲を超えます。対象は、書式の崩れた行だけです。
- `docs/legacy-judge.md`の「意図した差と制限」に書きました。`docs/legacy-openlr2-parity.md`（`.en.md`）の「既知の差と未定義動作」にも同じ2行を足し、合成した譜面の比較（`fuzz.py`）がこれらの行を作るなら、既知の差として分類します。
- 合わせる場合は、全ルール共通の読み込みを変える別のPRにします。

### O6-B4: OpenLR2のオブジェクトがない位置のイベントの時刻

**原因**

`bmz-chart/src/import/openlr2.rs`の`apply`の`at`は、その位置にOpenLR2のオブジェクトがないと、BMZの時刻（`old`）を返します。原点がずれる譜面や、BPM・STOPの解釈が違う譜面で、イベントだけがBMZの時計に残ります。

**直し方**

- `at`を、`at_ext`と同じく`loaded.time_ms_at(source, tick, 0)`へ落とします。`time_ms_at`が値を返さないときだけ`old`です。
- 対象は、`retime!`の全フィールド（`scroll_events`、`speed_events`、`judge_rank_events`、`bgm_volume_events`、`key_volume_events`、`text_events`、`bga_opacity_events`、`bga_argb_events`、`bga_keybound_events`、`bar_lines`）と、BPM反転のイベントです。
- BPM反転の直前のコメント（BMZの時計を保つ）は、実際の動作に合わせて直します。

**テスト**（`bmz-chart/src/import/openlr2.rs`のテスト）

| ID | 譜面 | 期待値 |
|---|---|---|
| O6-B4a | `#BPM 120`、`#SPEED01 2.0`、`#00031:01`、`#002SP:0001`、`#00211:01`、`#00311:01` | ノートは6000msと8000ms。`#SPEED`のイベントは7000ms。修正前は5000ms |
| O6-B4b | O6-B4aの`#002SP`を、BGAの不透明度（`0B`）、ARGB（`A1`）、キー連動（`A5`）、`#SCROLL`に替える | どれも7000ms |
| O6-B4c | O6-B4aから`#00031:01`を除く（原点がずれない） | 修正の前後で同じ時刻 |
| O6-B4d | BPM反転を含み、原点がずれる譜面 | 反転のイベントの時刻が、同じ位置に置いたノートの時刻と同じ |
| O6-B4e | イベントと同じ位置にノートがある譜面 | ノートと同じ時刻（修正の前後で同じ） |

- O6-B4aの6000ms、7000ms、8000msは、レビューの報告の値です。

### O6-C1: スクラッチを1ms以内に押して離す

**OpenLR2**

- `InputToButton`（`En_input.cpp`）は、ポーリングのたびにキーの状態を読み、ボタンごとに0（離している）、1（押した）、2（押している）、3（離した）を作ります。スクラッチは、上下の2つのボタンを、1、2、3の優先順で1つにまとめます。
- OpenLR2はポーリングの間の入力を見ません。1回のポーリングの間に押して離した入力は、どのキーでも判定されません。BMZは、届いた入力をすべて処理します（鍵盤は、同じmsの押下と解放を順に判定します）。

**原因**

`legacy_scratch_edge`の`last_by_direction`は、方向ごとに最後の入力だけを残します。同じ方向のPressとReleaseが1回のポーリングに届くと、Pressが消えます。更新を分けると、Pressだけのポーリングと、Releaseだけの再ポーリングになり、押下が判定されます。

**仕様**

- 1回のポーリングの入力にPressがあれば、最後のPressを判定します。方向ごとの最後の入力では選びません。
- 押下を判定した後、入力をすべて反映した状態がどちらも押していなければ、最後のReleaseも続けて判定します。更新を分けた場合（押下、再ポーリングで解放）と同じ結果になります。
- Releaseの後に別の方向のPressが届く場合（皿の折り返し）は、今までどおり押下だけです。OpenLR2の優先順（押下が解放に勝つ）と同じです。
- `legacy_scratch_edge`は、判定する入力を0〜2個返す形にします。`docs/rule.md`の記述と関数のコメントは、この規則に合わせます。

**テスト**（`session/tests/legacy.rs`、スクラッチの既存テストの隣）

譜面は、スクラッチの1000msのタップ1つです。

| ID | 入力 | 期待値 |
|---|---|---|
| O6-C1a | Upを1000.2msでPress、1000.6msでRelease | PGREAT 1。一括、1000.4ms / 1000.8msで分けた更新、1000.999msの更新で同じ。修正前は、一括と1000.999msでPOOR |
| O6-C1b | O6-C1aをKEY1のタップとKEY1の入力で行う | PGREAT 1（修正の前後で同じ） |
| O6-C1c | スクラッチのLN（1000〜2000ms）。Upを1000.2でPress、1000.6でRelease | 始点を判定した後、解放を処理する。1000.4 / 1000.8で分けた場合と同じ判定の列 |
| O6-C1d | Downを先に押しておく。Downを1000.2でRelease、Upを1000.6でPress（1回のポーリング） | 押下だけを判定する（修正の前後で同じ） |
| O6-C1e | Downを押したまま、Upを1000.2でPress、1000.6でRelease | 押下を判定し、解放は判定しない |
| O6-C1f | Upを1000.2でPress、1000.4でRelease、1000.6で再びPress | 押下を1回判定し、解放は判定しない |

- O6-C1aとO6-C1cは、手動、その記録のリプレイ、G-BATTLEの相手のリプレイで実行します。
- O6-C1dを2つの更新に分けると、解放、押下の順に判定します。再ポーリングはポーリングごとに規則を使うためで、リプレイは`applied_after`で同じ分け方を再現します。この違いは残ります。

### O6-C2: 評価の位置がないリプレイを、相手で再生する

**原因**

主セッションの`process_timed_inputs`（`session/input.rs`）は、`legacy_poll_through && input_limit == usize::MAX`のとき、`replay_now`を`now`までに抑えます。`session/frame.rs`の`score_legacy_opponent`には、この処理がありません。評価より後の入力を、評価の前の譜面で判定します。

**直し方**

- `score_legacy_opponent`にも同じ条件（相手の`conditional.legacy_poll_through`と`input_limit == usize::MAX`）で`replay_now = replay_now.min(now)`を入れます。
- 条件と処理を、主と相手が共有する関数（`legacy_poll.rs`の`legacy_replay_now`の中、または隣）にまとめ、片方だけ直す形にしません。

**テスト**（`session/tests/legacy_branch_slots.rs`または`conditional.rs`、X6の譜面）

| ID | 条件 | 期待値 |
|---|---|---|
| O6-C2a | X6の譜面（評価1000.5ms、分岐AでKEY1の1001msにノート）。KEY1を1000.2で押し1000.4で離す。1000.7で押し1000.9で離す。`score_position`なし。主セッションで再生 | 判定数が`[1, 0, 0, 0, 0, 0]`（現状のまま） |
| O6-C2b | 同じ記録を、G-BATTLEの相手で再生 | O6-C2aと同じ。修正前は`[0, 0, 0, 0, 1, 0]` |
| O6-C2c | `score_position`のある記録を、相手で再生 | 修正の前後で同じ |

- O6-C2bは、3通りの更新（評価の前後で分ける、一括、1msごと）で実行します。

### O6-C3: 主が閉店した更新での、相手の採点

**OpenLR2**

ゴーストバトルは、両者のゲージが2未満になるまで続きます（`ProcGame`の閉店の条件）。BMZは、主セッションの閉店で終わります。この違いは残し、「意図した差と制限」に書きました。

**原因**

`finish_legacy_poll`は、保持ゲージで閉店したとき（`legacy_hold_closed_at`）だけ`scoring_closed_at`を入れます。判定や地雷で閉店すると空のままで、`advance_battle_opponent`は相手を`audio_now`まで採点します。更新の終わりの時刻で、相手の結果が変わります。

**直し方**

- LR2のポーリングで閉店したときは、原因によらず、閉店したポーリングのmsを`scoring_closed_at`に入れます。`finish_legacy_poll`にポーリングの時刻を渡すか、`legacy_hold_closed_at`と同じ場所に置きます。
- 相手は、そのmsのポーリングまでを採点します。
- 後から届いた入力の再ポーリングで閉店した場合も、再ポーリングしたms（処理済みの最後のms）です。

**テスト**（`session/tests/legacy_closure.rs`）

| ID | 条件 | 期待値 |
|---|---|---|
| O6-C3a | 相手はAUTOで、KEY2の1005msにノート。主はHAZARDで、KEY7の1150.2msのノートを1000.2msに押してBADで閉店。更新を1000.5ms、1010msに分ける | 相手の判定数が`[0, 0, 0, 0, 0, 0]` |
| O6-C3b | O6-C3aを、1010msの一括の更新で行う | O6-C3aと同じ。修正前は`[1, 0, 0, 0, 0, 0]` |
| O6-C3c | O6-C3aの相手のノートを1000msにする | 分けた場合と一括のどちらも、相手は`[1, 0, 0, 0, 0, 0]` |
| O6-C3d | 主が見逃しPOORで閉店する（HARD）。相手のノートが、閉店したmsの5ms後 | 分けた場合と一括で同じ。相手は判定なし |
| O6-C3e | 主が保持ゲージで閉店する（既存のテスト） | 期待値を変えずに通る |

- 相手がリプレイの場合も、O6-C3aとO6-C3bを実行します。
- 既存の`legacy_auto_battle_opponent_scores_the_same_however_the_updates_are_split`に、閉店するポーリングより後の更新時刻を含む分け方を足します。

### 未確定の点の判断

| 点 | 判断 |
|---|---|
| 練習モードが範囲外のノートと地雷を不可視ノートに変え、空きスロットの規則に効く | 直さない。OpenLR2に練習モードはなく、練習のスコアは保存しない。「意図した差と制限」に書いた |
| 5鍵と判定される譜面で、KEY6 / KEY7に地雷だけがある | 未確認。OpenLR2は`is5key`のとき、読み込みの最後にレーンの配列を並べ替える。BMZのキーモードの走査は、地雷のチャンネル（`D8`、`D9`）を数字でないので見ない。この譜面をオラクルの`N`行とBMZの読み込みで比べ、差があれば別の項目にする |
| 手動で中断したリプレイを相手にすると、中断の後も見逃しが進む | 全ルール共通の動作で、このPRでは変えない |
| OpenLR2のゴーストバトルは、両者が閉店するまで続く | 直さない。「意図した差と制限」に書いた |

### 未確認の点（2026-12-13）

- O6-A1: 表示用の複製の後の`chart.total_notes`が何を表すかは、読んでいません。値を取る場所は実装で決めてください。
- O6-A2: HLNの判定のうち、どれが採点に入る判定（`affects_score`）かは読んでいません。O6-A2bのEXと、O6-A2cの判定の種類は、実行で確かめてください。入力の後にHLNを進める経路がすでに数えているかも、未確認です。
- O6-B1: `#RANK`がない譜面のOpenLR2の既定のランクは、プレイの読み直しの値に合わせる前提です。値そのものは確かめていません。
- O6-B1: 練習設定の判定ランクは倍率で持つので、LR2の4段階の幅へ戻すときに、初期値がプレイと同じ幅になるかは実行で確かめてください。
- O6-B4: `time_ms_at`が、小節線など全フィールドの位置で値を返すかは読んでいません。
- O6-C1: BSS（逆方向のPressを30ms抑止する処理）と、押下の後に続けて解放を判定する処理の組み合わせは、読んでいません。
- O6-C3: 主セッションが閉店した後、相手の保持ゲージの積分が閉店のmsで止まるかは、確かめていません。

## オーナーの再レビューの修正（2026-12-12 17:32Z、`f1b4cc52`）

対象commitは`f1b4cc52`（ブランチ`lr2-final`）です。OpenLR2の動作は、ローカルに置いたソースで確かめました。この節を書いた時点で、修正は未実装です。BMZの期待値は、レビューの報告とコードの読み取りから求めたもので、実行では確かめていません。

### O7-1: 相手を指定しないG-BATTLEで、アシストの後の1Pの総ノーツ数がずれる

**OpenLR2**

`player[p].totalnotes`は、読み込みがプレイヤーごとに数えた値です（`noteCount[isBattle]`）。ゴーストバトルは2P側のレーンを判定しないので、1P側の上限は単独プレイと同じです。EXTRA NOTE（`m_addnote`）は読み込みの中でノートを足し、その数を1P側に数えます。

**原因**

`play_session/build.rs`の`first_player_total`は、相手なしのとき`chart.total_notes / 2`です。`transform_chart_for_play`（`preload.rs`）は、`apply_battle_double_option`で2P側へ複製した後に、`apply_extra_note_assist`（`battle_presentation`付き）と`move_auto_scratch_notes_to_background`（1P側のスクラッチだけ）を掛けます。複製の後は左右の数が違うので、半分にした値が合いません。

**直し方**

- `transform_chart_for_play`で、`duplicate_primary_for_battle`の複製の直前に、`chart.total_notes`と、1P側のレーンの採点対象の始点の数（`score.rs`の`scored_heads_in_lane`の合計）を取ります。
- 変換の最後（`move_auto_scratch_notes_to_background`の後）に、1P側のレーンの採点対象の始点をもう一度数え、差を足します。

  `1P側の総ノーツ数 = 複製の直前のtotal_notes + (最後の1P側の始点の数 − 複製の直前の1P側の始点の数)`

- この値を`TransformedPlayChart`に持たせ（`Option<u32>`、相手なしのG-BATTLEのときだけ`Some`）、`build.rs`の`first_player_total`に使います。`/ 2`はやめます。
- 複製の直前の`total_notes`は、読み込みの値にO4-1の差分更新を掛けた値なので、LNが地雷を置き換えた分の−1は残ります。
- 相手を指定したG-BATTLE（2P側が相手の譜面）は、今の`chart.total_notes`のままです。
- `scored_note_count_from_total`でLN終点の分を足す処理と、O6-A1の`set_legacy_scored_cap`（`scored_total_notes`を上限に渡す）は変えません。上限と分母は、同じ`scored_total_notes`から決まります。
- 2P側（表示用、AUTO）は上限で除外されないので、2P側の値は判定に使いません。表示で使う場合は、`chart.total_notes`から1P側の値を引きます。

**テスト**（`play_session/preload.rs`、O6-A1の隣）

譜面Aは、`#PLAYER 1`、`#BPM 120`、`#RANK 2`、`#WAV01 k.wav`、`#WAV02 a.wav`、`#00111:01`、`#00101:0002`、`#00212:01`、`#00313:01`です。譜面Bは、同じヘッダーに`#00116:0101`、`#00211:01`、`#00312:01`です。

| ID | 条件 | 入力 | 期待値 |
|---|---|---|---|
| O7-1a | 譜面A、EXTRA NOTE DEPTH 1、単独、LR2 | 3000msの追加ノートを含む1P側の4ノートを、時刻どおりに押す | PGREAT 4、EX 8、総ノーツ数4（現状のまま） |
| O7-1b | 譜面A、EXTRA NOTE DEPTH 1、相手なしのG-BATTLE、LR2 | 同じ | O7-1aと同じ。修正前はEX 6、総ノーツ数3（6000msのKEY3が採点されない） |
| O7-1c | 譜面B、AUTO SCRATCH、単独、LR2 | KEY1とKEY2を時刻どおりに押す | PGREAT 2、EX 4、総ノーツ数2（現状のまま） |
| O7-1d | 譜面B、AUTO SCRATCH、相手なしのG-BATTLE、LR2 | 同じ | O7-1cと同じ。修正前は総ノーツ数3 |
| O7-1e | O6-A1の譜面（LNが地雷を置き換える）、相手なしのG-BATTLE、アシストなし | O6-A1と同じ | PGREAT 1、EX 2、総ノーツ数1（O6-A1cのまま） |
| O7-1f | O6-A1の譜面に`#00101:0002`と`#00313:01`を足す。EXTRA NOTE DEPTH 1、相手なしのG-BATTLE | 単独で同じ設定のプレイと同じ入力 | 総ノーツ数とEXが、単独のプレイと同じ（地雷の置き換えの−1と、追加ノートの+1の両方が入る） |
| O7-1g | 譜面A、EXTRA NOTE DEPTH 1、相手を指定したG-BATTLE（相手はアシストなしのリプレイ） | 同じ | 1P側はO7-1aと同じ。相手の総ノーツ数は3 |
| O7-1h | O7-1bとO7-1d、Beatoraja | 同じ | 修正の前後で同じ |

- O7-1b、O7-1d、O7-1fは、手動、その記録のリプレイで、3通りの更新で実行します。2P側（AUTO）の判定数も、分け方で変わらないことを確認します。
- リザルトの総ノーツ数とEXの割合（`ex_score_rate`）が、単独のプレイと同じことを確認します。

### O7-2: D-BATTLE / BATTLE ASで、2P側の不可視ノートが欠ける

**OpenLR2**

- `ParseBmsFile`は、データ行を読むときに、DBATTLE（1人で左右を弾くBATTLE）なら、通常ノート（10〜19）、不可視ノート（30〜39）、LN（50〜59）のオブジェクトを`op + 10`で2P側へ複製します。不可視ノートは複製の対象です。
- **地雷のチャンネルは、この条件に入っていません**。OpenLR2のDBATTLEでは、2P側に地雷が複製されません（配置のループの前に`TOFIX : mine on p2`のコメントがあります）。
- 複製した不可視ノートの`op`は40〜49で、配置の対象外です。`noteVal`は`bmsobj_note[op − 30]`（2P側の対応するレーン）に入ります。
- DBATTLEは`isBattle`が0なので、総ノーツ数は左右の合計を1人のプレイヤーとして数えます。

**原因**

`transform_chart_for_play`は、`take_invisible_notes`の後で`apply_double_option`を呼びます。不可視ノートを外した譜面を複製するので、2P側に不可視ノートができません。`apply_battle_double_option`の`next_note_id`も、不可視ノートを外した譜面から決まるので、戻した不可視ノートと複製したノートのIDが重なります。

**直し方**

- `DoubleOption::Battle`と`BattleAutoScratch`のときは、`apply_double_option`を`take_invisible_notes`より前に呼びます。複製は不可視ノートを含み、IDは全ノートの後ろから振られます。
- その後で、左右の全レーンから不可視ノートを外し、`apply_arrange_pair`の後で同じレーンへ戻します。
- `DoubleOption::Flip`は、今の順（不可視ノートを外してから入れ替える）のままです。OpenLR2のFLIPは、不可視ノートを動かしません。
- 相手なしのG-BATTLEの複製（`duplicate_primary_for_battle`の`apply_battle_double_option`）は、`restore_invisible_notes`の後なので、不可視ノートを含みます。IDの重なりがないことだけを確かめます。
- `preload.rs`のもう1か所（1733行付近、`take_invisible_notes`と`apply_double_option`の並び）も、同じ順に直します。
- 変換の最後に、全ノートのIDが重ならないことを確かめるデバッグ用の検査（`debug_assert!`）を足します。

**地雷の複製（決定を取り消し）**

OpenLR2に合わせて2P側へ地雷を複製しない決定は取り消し、BMZの複製に戻しました（2026-12-14、オーナーのコメントによる）。D-BATTLEとBATTLE ASは、OpenLR2との完全互換の対象外です。O7-2のテストのうち、地雷の位置と総ノーツ数に関わる期待値（O7-2a、O7-2d、O7-2e）は、O9-1a〜O9-1dに置き換えました。不可視ノートを外す前に複製する順序は残しています。

**テスト**（`play_session/preload.rs`、O5-1の隣）

譜面は、`#PLAYER 1`、`#BPM 120`、`#RANK 2`、`#WAV01 k.wav`、`#WAV02 a.wav`、`#00131:01`、`#002D1:02`、`#00312:01`です。

| ID | 条件 | 入力 | 期待値 |
|---|---|---|---|
| O7-2a | D-BATTLE、左右とも正規、LR2 | 配置だけを確認する | 不可視ノートがKEY1とKEY8、地雷がKEY1とKEY8、通常ノートがKEY2とKEY9。全ノートのIDが重ならない |
| O7-2b | O7-2aの構成 | 6000msにKEY2とKEY9を押す | 両方PGREAT、EX 4、BP 0、総ノーツ数2。KEY8に判定なし。修正前はKEY8の4002msと4003msにPOORが出て、EX 0、BP 2 |
| O7-2c | BATTLE AS、左右とも正規 | 同じ | O7-2bと同じ |
| O7-2d | D-BATTLE、1P側が正規、2P側がMIRROR（5鍵） | 6000msにKEY2と、KEY9の移動先（KEY11）を押す | 2P側の地雷はKEY12へ移り、不可視ノートはKEY8に残る。KEY12の4002msにPOOR。上限の残りに応じて、後のノートが採点されない。判定の列を、実行した値で固定する |
| O7-2e | D-BATTLE、1P側がMIRROR、2P側が正規 | 6000msにKEY4とKEY9を押す | 1P側の地雷はKEY5、不可視ノートはKEY1。KEY5の4002msにPOOR。2P側のKEY8は判定なし |
| O7-2f | 相手なしのG-BATTLE、正規 | 6000msにKEY2を押す | 1P側はKEY1に判定なし、KEY2がPGREAT。2P側（AUTO）は空きスロットの対象外。全ノートのIDが重ならない |
| O7-2g | O7-2b、Beatoraja | 同じ | 修正の前後で同じ |
| O7-2h | 14鍵の譜面、FLIP、LR2（不可視ノートがKEY1） | 配置だけを確認する | 不可視ノートはKEY1に残る（修正の前後で同じ） |

- O7-2b〜O7-2eは、D-BATTLEとBATTLE ASの両方で、手動、その記録のリプレイ、G-BATTLEの相手のリプレイ（同じD-BATTLEの記録を相手にできる構成があれば）を、3通りの更新で実行します。
- O7-2dとO7-2eのPOORの後の採点は、上限（総ノーツ数2）と処理済みの数で決まります。POORが1つ出ると、後に押した2つのうち1つだけが採点されます。どちらが採点されるかは、レーンの処理順（1P側が先）から、O7-2dはKEY2がPGREATでKEY11が判定なし、O7-2eはKEY4がPGREATでKEY9が判定なしの見込みです。実行で確かめてください。

### O7-3: BPM反転で、通過済みの不可視ノートが未通過の扱いになる

**OpenLR2**

`noteVal`は、不可視ノートを処理した時点で入り、0以下に戻す処理はありません。オブジェクトは、並びの順に1回だけ処理します。時刻が戻って同じ不可視ノートを処理し直すことはありません。

**原因**

`legacy_poll.rs`は、BPM反転の後、折り返した判定時刻を渡します。`cap.rs`の`in_free_slots`は、呼ばれるたびに、その時刻で`note.time < poll_time`を調べます。判定時刻が不可視ノートの時刻以前へ戻ると、通過していない扱いになり、空きスロットの判定が始まります。

**直し方**

- `free_slots[lane]`に、不可視ノートの通過でレーンの末尾の判定が終わったことを表すフラグ（たとえば`silenced: bool`）を足します。
- `in_free_slots`は、`used == 0`のときの不可視ノートの確認で通過を見つけたら、フラグを立てて`false`を返します。フラグが立っていれば、時刻を見ずに`false`を返します。
- フラグは、セッションの開始とシーク（`free_slots`を初期化する場所）でだけ戻します。
- 空きスロットを消費した後（`used > 0`）の動作は変えません。

**テスト**（`session/tests/legacy.rs`または`bpm_reflection.rs`）

譜面は、`#PLAYER 1`、`#BPM 120`、`#RANK 2`、`#WAV01 k.wav`、`#WAV02 a.wav`、`#BPM01 -120`、`#00102:0.0625`、`#00131:01`、`#001D1:02`、`#00112:01`、`#00208:01`です。2000msにKEY1の地雷と不可視ノート、KEY2の通常ノートがあり、2125msでBPMが反転します。

| ID | 譜面と入力 | 期待値 |
|---|---|---|
| O7-3a | 上の譜面。2251msにKEY2を押す | KEY1に判定なし。KEY2がPGREAT。EX 2、BP 0。修正前は2250msにKEY1のPOORが出て、EX 0、BP 1 |
| O7-3b | 地雷の行（`#001D1:02`）を除く。同じ入力 | KEY2がPGREAT、EX 2、BP 0（修正の前後で同じ） |
| O7-3c | 不可視ノートの行（`#00131:01`）を除く。同じ入力 | 修正の前後で同じ判定の列（地雷だけのレーンの空きスロットは、今の動作のまま） |
| O7-3d | O7-3aで、2001msにKEY1を押して2010msに離す | KEY1の押下は判定なし。以後もKEY1に判定なし。KEY2はO7-3aと同じ |
| O7-3e | 反転のない譜面（`o4_2a`〜`o4_2f`、O5-2a〜O5-2e） | 期待値を変えずに通る |
| O7-3f | O7-3aを、2251msより前の位置へシークしてから再生する | シークの後の位置から決まる結果が、最初からその位置まで再生した場合と同じ |

- O7-3aとO7-3dは、手動、その記録のリプレイ、G-BATTLEの相手のリプレイで、3通りの更新で実行します。分ける位置は、反転の前後（2125ms）と、判定時刻が2000msへ戻る前後（2250ms）を含めます。
- 比較ツールの`scripts/legacy-compare/cases/`には足しません。BPM反転の折り返しは、BMZとOpenLR2で時刻の扱いが違い、比較の対象外です。

### 未確認の点（`f1b4cc52`）

- O7-1: `apply_extra_note_assist`と`move_auto_scratch_notes_to_background`が`chart.total_notes`をどう更新するか（O4-1の差分更新が相手なしのG-BATTLEで左右の両方に掛かるか）は、読んでいません。1P側の値は始点の数の差から求めるので、`total_notes`の更新には依存しません。
- O7-1: OpenLR2のEXTRA NOTE（`m_addnote`）がゴーストバトルでどちらの側に数えるかは、読んでいません。期待値は、レビューの「単独と同じ」に合わせています。
- O7-2: OpenLR2のDBATTLEで地雷が複製されないことは、データ行の複製の条件（通常ノート、不可視ノート、LNのチャンネルだけ）から読みました。後の処理で地雷を複製する箇所がないかは、配置のループの範囲でだけ確かめています。
- O7-2: `preload.rs`の1733行付近の経路が、どのプレイ（練習、コースなど）で使われるかは読んでいません。
- O7-2: D-BATTLEの記録をG-BATTLEの相手にできるかは確かめていません。できない場合、相手のリプレイの条件は外します。
- O7-3: シークで`free_slots`を初期化する場所と、シークの後に不可視ノートの通過を求め直す処理があるかは読んでいません。O7-3fで確かめてください。
- O7-3: OpenLR2が負のBPMをどう処理するかは読んでいません。BPM反転はBMZの時刻の扱いで、期待値はレビューの対照（地雷なしでPGREAT）に合わせています。

## O9 修正仕様（#125、`lr2-final`、HEAD `e2023601`）

対象は、オーナーのコメント（2026-12-13、issuecomment-7673499656）の2件と、D-BATTLE / BATTLE ASの互換範囲の整理です。この文書を書いた時点で、修正は未実装です。期待値はコードの読み取りから求めたもので、実行では確かめていません。実装担当は、テストを実行して値を確かめてください。

## 方針

1. D-BATTLE / BATTLE ASは、OpenLR2との完全互換の対象外にします。LR2ルールでも、譜面の複製はBMZの既存の処理で行い、できた譜面をLR2ルールで判定します。
2. FREE ZONE自身の採点を、LR2の読み直しの総ノーツ数に含めます。単独プレイにも効く修正です。

保証する範囲は、採点対象・総ノーツ数・採点上限・ゲージ計算が同じ値から決まることと、手動・リプレイ・独立した相手で同じ結果を再現できることです。

## 1. D-BATTLE / BATTLE AS

### 消すコード

| ファイル | 内容 |
|---|---|
| `crates/bmz-player/src/screens/play_session/arrange/pipeline.rs` | `apply_double_option_with`を消し、`apply_double_option`を`main`と同じ形（`Battle` / `BattleAutoScratch`で`apply_battle_double_option`を呼ぶ）に戻す |
| 同上 | `copy_battle_side(chart, copy_mines)`の`copy_mines`引数、`.filter(|note| copy_mines || note.kind != NoteKind::Mine)`、総ノーツ数の`else`分岐（`total_notes + (all - first_side)`）を消す。総ノーツ数は`chart.total_notes.saturating_mul(2)`だけにする。関数は`apply_battle_double_option`へ戻してよい |
| `crates/bmz-player/src/screens/play_session/preload.rs` | `transform_chart_for_play`の`apply_double_option_with(&mut chart, applied_double_option, false)`を`apply_double_option(&mut chart, applied_double_option)`に替える。「OpenLR2's DBATTLE does not copy the mines」のコメントを消す |
| 同上（テスト） | `p2_1_a_replaced_mine_does_not_take_a_note_off_the_second_side`、`o7_2h_the_mines_are_copied_except_by_lr2_d_battle`を消すか、下の表の期待値に書き換える |

`pipeline.rs`は、この修正の後、`main`との差が`note_ids`の検査など今回と関係のない部分だけになることを`git diff origin/main -- <path>`で確かめます。

### 残すコード

| 内容 | 理由 |
|---|---|
| `preload.rs`の`copy_before_take`（LR2のD-BATTLE / BATTLE ASでは、`take_invisible_notes`より前に複製する順序） | 下の「不可視ノートの複製」 |
| `take_invisible_notes` / `restore_invisible_notes`（配置オプションが不可視ノートを動かさない） | 単独プレイのOpenLR2互換（O5-1）。左右のどちらの側にも同じ規則を使う |
| `note_ids_are_unique`の`debug_assert!` | 複製の後のIDの検査 |
| `ChartMetadata.battle_first_player_total`と、`build.rs`の`first_player_total`、`score.rs`の`scored_head_count_excluding_lanes` | 相手を指定しないG-BATTLE（O7-1）の処理。D-BATTLEとは別の経路（`duplicate_primary_for_battle`）で、今回の方針と関係しない。変えない |
| `cap.rs`の不可視ノートの終了フラグ（O7-3） | 単独プレイの修正 |

`scored_head_count_excluding_lanes`は、`pipeline.rs`から呼ばなくなります。`preload.rs`のG-BATTLEの計算が使い続けるので、残します。

### 不可視ノートの複製

BMZの既存の複製（`apply_battle_double_option`）は、1P側のレーンの`lane_notes`を、種類で選ばずにすべて2P側へ複製します。不可視ノートも地雷も複製の対象です。LR2以外のルールでは、不可視ノートは2P側に複製されています。

LR2ルールで2P側の不可視ノートが欠けたのは、複製の処理ではなく、順序が原因でした。配置オプションから不可視ノートを守るために`take_invisible_notes`で外した後に複製していたので、複製元に不可視ノートがありませんでした。

そこで、次の最小の形を残します。

- LR2のD-BATTLE / BATTLE ASでは、`apply_double_option`を`take_invisible_notes`より前に呼ぶ。複製そのものは、ほかのルールと同じ関数で、同じ結果になる。
- その後、左右の全レーンから不可視ノートを外し、配置オプションの後に戻す。

OpenLR2に合わせるための専用の複製は残りません。残るのは「BMZの複製を、不可視ノートを外す前の譜面に掛ける」という順序だけです。外すと、2P側の地雷だけのレーンで不可視ノートが効かず、2P側だけに空きスロットのPOORが出て、採点上限を使い切ります（O7-2の症状）。

### 総ノーツ数

D-BATTLE / BATTLE ASの総ノーツ数は、複製の前の総ノーツ数の2倍です。LR2以外のルールと同じ式です。

LR2の読み直しが決めた総ノーツ数は、LNが同時刻の地雷を置き換えたときに1減っています。2倍にするので、この減算は2P側にも掛かります。左右のそれぞれが、単独プレイと同じ譜面・同じ数え方になります。採点上限は左右の合計を1人のプレイヤーとして数えます（今のまま）。

### テスト

置き場所は`crates/bmz-player/src/screens/play_session/preload.rs`のテスト（`o7_2*`の隣）です。`BATTLES`（D-BATTLEとBATTLE AS）の両方で実行します。入力のあるテストは、手動、その記録のリプレイを、3通りの更新で実行します。D-BATTLEの記録をG-BATTLEの相手にできる構成があれば、相手のリプレイでも実行します。できなければ、その条件は外し、理由をコミットメッセージに書きます。

譜面の記号は次のとおりです。

- `V`: `v_text("31")`（`#00131:01`、`#002D1:02`、`#00312:01`。KEY1に不可視ノート2000msと地雷4000ms、KEY2に6000ms）
- `M`: `M_TEXT`（`#00151:00010100`、`#001D1:00020000`、`#00212:01`。KEY1のLN 2500〜3000msが同時刻の地雷を置き換える。KEY2に4000ms）
- `C`: オーナーの例（`#BPM 120`、`#WAV01 k.wav`、`#00131:01`、`#00511:00010000`、`#005D1:00020000`、`#00612:01`。KEY1の10500msで通常ノートと地雷が競合する。KEY2に12000ms）
- `Z`: `#BPM 120`、`#WAV01 k.wav`、`#001SF:01`、`#00211:01`、`#00311:01`（2節の例）

| ID | 譜面と条件 | 入力 | 期待値 | 根拠 |
|---|---|---|---|---|
| O9-1a | `V`、左右とも正規、LR2 | 配置だけ | 不可視ノートがKEY1とKEY8、地雷がKEY1とKEY8、通常ノートがKEY2とKEY9。総ノーツ数2。全ノートのIDが重ならない | BMZの複製は全ノートを複製する |
| O9-1b | 同上 | 6000msにKEY2とKEY9を押す | 両方PGREAT、EX 4、BP 0。KEY1とKEY8に判定なし | 左右とも、地雷のレーンに通過済みの不可視ノートがある |
| O9-1c | `V`、1P正規、2P MIRROR、LR2 | 6000msにKEY2とKEY11を押す | 2P側の地雷はKEY12、不可視ノートはKEY8。KEY12の4002msと4003msにPOOR。6000msの2つは判定なし。EX 0、BP 2 | KEY12は不可視ノートのない地雷だけのレーン。POOR 2つで上限2に達する。今の`o7_2e`の左右を入れ替えた形 |
| O9-1d | `V`、1P MIRROR、2P正規、LR2 | 6000msにKEY4とKEY9を押す | 地雷はKEY5とKEY8、不可視ノートはKEY1とKEY8。KEY5の4002msと4003msにPOOR。6000msの2つは判定なし。EX 0、BP 2 | 今の`o7_2e`と同じ判定。地雷の位置だけ変わる |
| O9-1e | `V`、左右とも正規、Beatoraja | 配置だけ | 不可視ノートがKEY1とKEY8、地雷がKEY1とKEY8、通常ノートがKEY2とKEY9。LR2（O9-1a）と同じレーン | 複製が同じ関数であることの確認 |
| O9-2a | `M`、単独、LR2 | 配置だけ | 総ノーツ数1（今のまま） | O4-1 |
| O9-2b | `M`、左右とも正規、LR2 | 配置だけ | 総ノーツ数2。LNがKEY1とKEY8、地雷なし、通常ノートがKEY2とKEY9 | 単独の2倍 |
| O9-2c | 同上 | KEY1とKEY8を2500〜3000ms、KEY2とKEY9を4000msに押す | LNが2本ともPGREAT。KEY2とKEY9は判定なし（見逃しPOORも出ない）。EX 4、BP 0。リザルトの総ノーツ数2 | 2本のLNで処理済みの数が上限2に達する。単独（PGREAT 1、EX 2、総数1）の2倍 |
| O9-3a | `C`、単独、LR2 | 配置だけ | KEY1に不可視ノートと地雷、KEY2に通常ノート。総ノーツ数は実行した値で固定する（オーナーの表から1の見込み） | オーナーの表（OpenLR2の総数3 = 1P側1 + 2P側2） |
| O9-3b | `C`、左右とも正規、LR2 | 配置だけ | KEY8はKEY1の複製（不可視ノートと地雷。10500msに通常ノートはない）。総ノーツ数はO9-3aの2倍。実際の採点対象（`scored_note_count`で数えたKEY2とKEY9）と同じ数 | BMZの複製。OpenLR2の「KEY8に通常ノート、総数3」とは違う |
| O9-3c | 同上 | 12000msにKEY2とKEY9を押す | 両方PGREAT、EX 4、BP 0。KEY1とKEY8に判定なし。最後のノートまで採点される | 採点対象2、上限2 |
| O9-3d | `C`から`#00131:01`を除く、左右とも正規、LR2 | 同じ | 判定の列を実行した値で固定する。KEY1とKEY8の空きスロットのPOORで上限に達し、12000msの2つは判定なしの見込み | 不可視ノートがない対照 |
| O9-4a | `Z`、左右とも正規、LR2（2節の修正の後） | 配置だけ | 総ノーツ数6。FREE ZONEが左右に1つずつ | 単独3の2倍 |
| O9-4b | 同上 | 左右の4つの通常ノートを時刻どおりに押す。FREE ZONEは操作しない | 通常ノート4つがPGREAT、FREE ZONE 2つがPOOR。処理済みの数6。最後の2つ（6000ms）まで採点される | 2節 |

全テストに共通の確認は次のとおりです。

- セッションの`scored_total_notes`、判定エンジンの採点上限、ゲージの計算に渡る総ノーツ数（`gauge_total_for_play`の引数）が同じ値である。
- リザルトの総ノーツ数とEXの最大値（総ノーツ数の2倍）が、実際に出せるEXと合う。`M`では、OpenLR2の数え方で総数が採点対象より少ないので、EXの最大値は総数の2倍（4）で、これに達する。
- 手動のプレイの判定の列・EX・BP・ゲージが、その記録のリプレイと一致する。3通りの更新で変わらない。

### 修正を外すと失敗することの確認

- 専用処理を外したことの確認: `e2023601`の実装でO9-1a（地雷がKEY1だけ）、O9-1c（POORなし）、O9-2b（総数3）が失敗する。
- 順序を残したことの確認: `copy_before_take`を外す（複製を`take_invisible_notes`の後にする）と、O9-1a（不可視ノートがKEY1だけ）とO9-1b（KEY8にPOOR、EX 0）が失敗する。

### G-BATTLE

相手を指定しないG-BATTLEの`battle_first_player_total`は変えません。D-BATTLEとは別の経路で、2P側は表示専用です。`o7_1*`と`o7_2f`が期待値を変えずに通ることを確かめます。2節の修正で、FREE ZONEを含む譜面の1P側の総数も正しくなります（複製の直前の`total_notes`を使うため）。

## 2. FREE ZONE自身の採点

### 原因

`crates/bmz-chart/src/import/openlr2_objects.rs`の`rebuild`の最後は、`chart.total_notes = (note_count - inner_heads).max(0)`です。`note_count`はOpenLR2のオブジェクト（通常ノートとLN）の数で、BMZから残した`FreeZoneEnd`を含みません。FREE ZONEの内側のノートを引くだけで、ゾーン自身の1採点を足していません。

通常の読み込み（`normalize/finalize.rs`）は、`is_scored_head`（`Tap`、`LongStart`、`FreeZoneEnd`）から内側のノートを除いて数えるので、ゾーンを1つと数えます。

### 直し方

- `rebuild`の総ノーツ数を、`note_count - inner_heads + zone_count`にします。`zone_count`は、作り直した後の`lane_notes`にある、ダミーでない`FreeZoneEnd`の数です（`chart.metadata.free_zones`のうち、`note_id`のノートが残っているものの数と同じ）。
- `note_count`の計算（LNが同時刻の単独のオブジェクトを置き換えたときの−1）は変えません。
- `inner_heads`は、ゾーンごとに数えています。1つのノートが2つのゾーンの内側になる場合があるなら、2回引かれます。`finalize.rs`と同じく、内側のノートのIDを集合にしてから数える形にします。同じレーンのゾーンが重ならないなら、結果は変わりません。
- 既存のテスト`rebuild_uses_lr2_channel_mapping`（`openlr2.rs`）は、総ノーツ数2を期待しています。スクラッチのFREE ZONE（内側にノート1つ）、KEY6、KEY7なので、正しい値は3です。期待値を3に直します。

### テスト

**読み込み**（`crates/bmz-chart/src/import/openlr2.rs`のテスト）

| ID | 譜面 | 期待値 | 根拠 |
|---|---|---|---|
| O9-5a | `Z` | 総ノーツ数3。FREE ZONE 1つ（2000〜2500ms、内側のノートなし） | ゾーン1 + 通常ノート2 |
| O9-5b | `#00116:01`、`#00117:01`、`#00118:01`、`#00119:01`（既存のテスト） | 総ノーツ数3 | ゾーン1 + KEY6 + KEY7。内側のスクラッチは数えない |
| O9-5c | FREE ZONEが2つ（別の小節に`SF`を2回）と通常ノート2つ | 総ノーツ数4 | ゾーン2 + 通常ノート2 |
| O9-5d | FREE ZONEの内側に、同じレーンのLN（片方の端だけが内側） | 総ノーツ数は「ゾーン1 + 内側でないノートの数」。LNは数えない | 端が触れたLNは両端とも内側 |
| O9-5e | FREE ZONEの内側に、同じレーンの地雷 | 総ノーツ数は地雷のない場合と同じ | 地雷は採点対象でない |
| O9-5f | `Z`に、`M`のLNと地雷（`#00151:00010100`、`#001D1:00020000`）を足す | 総ノーツ数3（ゾーン1 + 通常ノート2 + LN 1 − 置き換えの1） | OpenLR2の減算は維持する |
| O9-5g | `Z`を通常の読み込み（LR2でない）で読む | 総ノーツ数3。O9-5aと同じ | 2つの読み込みが同じ数え方になる |
| O9-5h | FREE ZONEのない譜面（既存の`openlr2.rs`のテスト全体） | 期待値を変えずに通る | |

O9-5c〜O9-5fは、同じ譜面を通常の読み込みで読んだ総ノーツ数と比べ、差が「LNが地雷を置き換えた数」だけであることも確かめます。FREE ZONEのチャンネルとレーンの対応（`SF`がどのレーンのゾーンになるか）は、読み込んだ`chart.metadata.free_zones[0].lane`で確かめてから、内側に置くノートのレーンを決めてください。

**プレイ準備から判定まで**（`crates/bmz-player/src/screens/play_session/preload.rs`のテスト。LR2、補助なし）

| ID | 譜面と入力 | 期待値 | 根拠 |
|---|---|---|---|
| O9-6a | `Z`。KEY1を4000msと6000msに押す。FREE ZONEは操作しない | プレイ準備の後の総ノーツ数3、`scored_total_notes` 3。FREE ZONEが2500msの付近でPOOR、通常ノート2つがPGREAT。EX 4、BP 1。修正前は総ノーツ数2で、6000msのノートが判定されない（EX 2） | FREE ZONEは、入力がなければ終了時にPOOR（`kaleid.rs`）。処理済みの数は1、2、3と進む |
| O9-6b | `Z`。FREE ZONEのレーンをゾーンの中で操作し、KEY1を4000msと6000msに押す | FREE ZONEがGOOD、通常ノート2つがPGREAT。EX 5、BP 0 | 内側にノートがなく操作があるとGOOD |
| O9-6c | `Z`。全AUTO | 3つともPGREAT。EX 6 | AUTOのFREE ZONEはPGREAT |
| O9-6d | `Z`。相手を指定しないG-BATTLE | 1P側はO9-6aと同じ（総ノーツ数3、6000msまで採点） | `battle_first_player_total`が複製の直前の総数を使う |
| O9-6e | `Z`。D-BATTLEとBATTLE AS | O9-4aとO9-4b | |

O9-6aとO9-6bは、手動、その記録のリプレイ、G-BATTLEの相手のリプレイを、3通りの更新で実行します。FREE ZONEのPOORの時刻は、実行した値で固定します。

### 修正を外すと失敗することの確認

`+ zone_count`を外すと、O9-5a（総数2）、O9-6a（6000msのノートが判定されない）、O9-4a（総数4）が失敗します。

## 3. 文書

### `docs/legacy-judge.md`

「配置オプションと不可視ノート」の、次の2つの箇条書きを消します。

- 「LR2ルールのD-BATTLEとBATTLE ASは、OpenLR2のDBATTLEと同じく、地雷を2P側へ複製しません。…」
- 「LR2ルールのD-BATTLEとBATTLE ASの総ノーツ数は、1P側の読み込み後の総ノーツ数に、2P側のノートの数を足した値です。…」

代わりに、次の内容を書きます（文体は文書に合わせる）。

- D-BATTLEとBATTLE ASは、OpenLR2との完全互換の対象外です。譜面の複製は、ほかのルールと同じBMZの処理で行い、できた譜面をLR2ルールで判定します。
- 複製は、1P側のレーンのノートを、通常ノート、LN、地雷、不可視ノート、BMZ拡張のノートまで、すべて2P側へ複製します。総ノーツ数は、複製の前の2倍です。LNが同時刻の地雷を置き換えたときの減算は、左右の両方に掛かります。
- 複製の後、配置オプションは、左右のどちらの側でも不可視ノートを動かしません。
- 採点上限は、左右の合計を1人のプレイヤーとして数えます（既存の記述のまま）。

「意図した差と制限」の表に、次の行を足します。

| 項目 | 内容 |
|---|---|
| D-BATTLE / BATTLE AS | OpenLR2のDBATTLEは、通常ノート・不可視ノート・LNを読み込みの途中で2P側へ複製し、その後で重複を除く。地雷は複製しない。BMZは、読み込みの後の1P側の譜面をそのまま複製する。2P側の地雷の有無、地雷と競合した通常ノートの有無、総ノーツ数がOpenLR2と違うことがある。OpenLR2はDBATTLEでランプだけを保存し、スコアの保存とIRの送信をしない。比較の対象外 |

「総ノーツ上限と空きスロット」の総ノーツ数の説明に、「BMZ拡張のFREE ZONEは、ゾーン1つを1ノートとして総ノーツ数に含める。内側のノートは含めない」を足します。

### そのほか

- `docs/legacy-openlr2-parity.md`と`.en.md`の「既知の差と未定義動作」（または比較の範囲の節）に、D-BATTLE / BATTLE ASが対象外であることを1行足します。
- `docs/rule.md`にLR2のD-BATTLEの記述があれば、同じ内容に合わせます。
- `notes/2026/2026-12-11-legacy-judge-restructure.md`の「地雷の複製（決定）」を、「OpenLR2に合わせる決定を取り消し、BMZの複製に戻した（2026-12-14、オーナーのコメントによる）」に更新します。O7-2の表のうち、地雷の位置と総ノーツ数に関わる期待値（O7-2a、O7-2d、O7-2eなど）は、この文書のO9-1a〜O9-1dに置き換えたと書きます。末尾にO9の節を足し、この文書の内容を写します。

## 4. オーナーへの返信で確認したい点

1. **不可視ノートの順序を残すこと**: BMZの複製は不可視ノートも複製します。LR2ルールでだけ、不可視ノートを配置オプションから外す処理より前に複製する順序を残します。専用の複製ではなく順序だけです。外すと、2P側だけに空きスロットのPOORが出ます。この形でよいか。
2. **総ノーツ数を2倍にすること**: LNが地雷を置き換えた譜面では、OpenLR2の数え方で総数が採点対象より1少なくなります。D-BATTLEでは2倍にするので、左右とも1ずつ少なくなり、最後に来るノート2つが採点されません（O9-2c）。単独プレイの動作を左右に並べた結果です。「採点対象と総ノーツ数の整合」としてこれでよいか。D-BATTLEでだけ採点対象を数え直す（減算を捨てる）案もあります。
3. **1件目の指摘（通常ノートと地雷の競合）**: 対象外になります。BMZの複製では、KEY8は地雷になり、総ノーツ数は採点対象と同じ2です（O9-3b、O9-3c）。OpenLR2の「KEY8に通常ノート、総数3」には合わせません。
4. **G-BATTLE**: 相手を指定しないG-BATTLEの1P側の総数の処理は、D-BATTLEと別の経路なので変えません。
5. **スコアの保存**: OpenLR2はDBATTLEでランプだけを保存します。BMZは、LR2ルールでも既存のBATTLEの保存先に保存します（IRの送信はLR2ルールでは無効）。保存の動作は変えない前提でよいか。

## 未確認の点

- `C`を単独で読んだときの総ノーツ数（1の見込み）と、地雷と通常ノートのどちらが残るかは、オーナーの表からの推定です。
- LR2以外のルールで、不可視ノートが`lane_notes`にあり、複製されること（O9-1e）は、複製の関数に種類の条件がないことから読みました。今の`o7_2g`のコメントは逆の意味に読めるので、実行で確かめてください。
- O9-1cとO9-1dのPOORの時刻（4002ms、4003ms）は、今の`o7_2e`の値です。
- FREE ZONEのPOORの時刻、`SF`のゾーンのレーン、同じレーンでゾーンが重なる譜面を作れるかは、読んでいません。
- D-BATTLEの記録をG-BATTLEの相手にできるかは、確かめていません。

### O9の実装結果（実行で確かめた値）

- 仕様どおりだった期待値: O9-1a〜O9-1e、O9-2a〜O9-2c、O9-3a（総ノーツ数1。KEY1に残るのは地雷と不可視ノートで、通常ノートは消える）、O9-3c、O9-5a〜O9-5g、O9-6a、O9-6c。
- O9-3d（不可視ノートを除く）: 実行では、KEY1に残るのは通常ノートで、地雷が消える。総ノーツ数は左右で4、KEY1とKEY8の通常ノートが10701msにPOORになり、12000msの2つはPGREAT（EX 4、BP 2）。仕様の見込み（空きスロットのPOORで上限に達する）とは違う。
- O9-6b: FREE ZONEの操作ありはGOOD。GOODはEXに加わらないので、EXは5でなく4（BP 0）。
- O9-4（BATTLE AS）: スクラッチがAUTOになり、ゾーンは採点されない。総ノーツ数は4で、ゾーンのPOORは出ない（EX 8、BP 0）。D-BATTLEは仕様どおり総ノーツ数6、ゾーンのPOORが左右に1つずつ（EX 8、BP 2）。
- 未確認の点: LR2以外のルールで不可視ノートが複製されることは、O9-1eで確かめた。D-BATTLEの記録をG-BATTLEの相手にはできない（相手は5鍵の譜面で、D-BATTLEは10鍵）ので、その条件は外した。重なるゾーンを作る譜面は試していない。

## O10: 追加レーンの毎回のポーリング、IDの再利用、FREE ZONEの`sub_tick`（2026-12-14、オーナーの再レビュー）

仕様は`.local/spec-o10.md`。オーナーの再レビュー（issuecomment 7689143077）の3件のP2を直した。

### O10-1 追加レーンを毎回ポーリングする（bmz-core、bmz-gameplay）

- 原因: `legacy_poll`は、16レーンの後のレーン（24K/48Kの`KEY15`以降とホイール）を、そのポーリングの入力が追加レーンにあるときだけ処理していた。入力のない24Kの`KEY15`のノートは見逃しのPOORにならず、`is_exhausted`が偽のまま、プレイが終わらなかった。
- 修正: `KeyMode::legacy_extra_lanes()`（24Kは`KEY15`〜`KEY24`とホイール2つ、48Kは`KEY15`〜`KEY48`とホイール4つ、そのほかは空）を足し、`LegacyPolling::legacy_key_mode()`（主セッションは譜面のキーモード、相手は相手の譜面のキーモード）から、毎回のポーリングで16レーンの後に処理する。レーン番号の順は従来と同じ。動的な`#CONDITIONAL`は、ポーリングごとにキーモードを読むので追従する。
- キーモードにないレーンの入力（別のモードのリプレイ）は、変換では作られない。リプレイだけで起こるので、そのポーリングに限り従来どおり16レーンの後のすべてを処理する。
- テスト: `session/tests/legacy_extra_lanes.rs`（O10-1a〜h、AUTO、相手のリプレイ、3通りの更新の分け方）、`bmz-core`の`legacy_extra_lanes_are_the_active_lanes_after_the_sixteen_in_index_order`。
- ミューテーション: 入力があるときだけ処理に戻すと、O10-1a〜eが失敗する。

### O10-2 IDの再利用の防止と複製での時刻の引き継ぎ（bmz-player）

- 原因: `legacy_note_ms`は、ノートIDからOpenLR2の時刻への表。NO MINEなどで消したノートのIDを、複製やEXTRA NOTEが再利用すると、新しいノートが消えたノートの時刻で判定された（オーナーの例は、NO MINE + D-BATTLEで、複製したKEY8のノートがIDを再利用し、2201msにPOOR）。
- 修正1: `next_note_id`（`assist.rs`に統合）が、表のIDの最大値の後から付ける。`arrange/pipeline.rs`の複製、`assist.rs`のEXTRA NOTE（`extra_notes.rs`の`add_extra_notes`にも同じ最大値の計算があったので、同じ関数にした）、追加するLNと地雷が使う。
- 修正2: D-BATTLE / BATTLE ASの複製は、元のノートの表の値を新しいIDにも付ける（`copy_legacy_note_times`）。G-BATTLEの相手の譜面からの複製は、相手の譜面の表から付ける。EXTRA NOTEなど、新しく足すノートは表に入れない。
- キー変換（7to9など）とSP TO DPは、IDを付け直さない（本体のコードに`NoteId(`の生成がない）。
- テスト: `preload.rs`のO10-2a〜j。ミューテーション: 修正1と2の両方を外すとO10-2a〜e、h、iが失敗する。修正2だけを外すと、O10-2a、e、h、iが失敗する。修正1だけを外すと、O10-2fgが失敗する（消した地雷が最大のIDになる譜面を使う）。
- 仕様との差: O10-2hは、地雷のあるD-BATTLEでは、2つの地雷の空きスロットのPOOR（2002ms）が総数2を使い切るので、通常ノートは判定されない。両側のPGREATにはならない。この動作は修正の前後で同じ（LR2の数え方による）。そこで、O10-2hは両地雷の時刻（2000ms）と、この判定の並びを確かめる。

### O10-3 FREE ZONEの範囲と時刻の表の`sub_tick`（bmz-chart）

- 原因: 作り直しは、ゾーンの内側のノートを整数のティックだけで選んでいた。時刻の表（`at_ext`）も、整数のティックをキーにして`sub_tick`を無視していた。短い小節（2ms）では、1つのティックに複数の位置があり、ゾーンの終端（3841, 280000）より後のスクラッチ（3841, 920000）が内側になり、総ノーツ数が2になり、ゾーンの終端が2001ms（2000.666msのはず）になった。
- 修正: 範囲は`(tick, sub_tick)`の組で比べる。両端を含む（通常の読み込みの`normalize/kaleid.rs`と同じ）。時刻は、ノート、LNの終点、ゾーンの終端について`(tick, sub_tick)`をキーにした表を使い、なければOpenLR2の時計（`time_ms_at`）から求める。イベントとBPM反転と`start_note_margin`は、位置を持たないので、ティックだけの表のまま。BMZから残したノートを入れる順序は、`(time, tick, sub_tick)`で比べる。
- テスト: `openlr2.rs`のO10-3a〜f、h、i、`preload.rs`のO10-3j〜l。ミューテーション: 範囲を整数のティックだけに戻すとO10-3a、j、k、lが失敗する。`at_ext`をティックだけの表に戻すとO10-3b、hが失敗する。
- 実行で確かめた値: Sは総ノーツ数3、ゾーンの内側は空、終端は(3841, 280000)で2000.666ms、スクラッチは(3841, 920000)で2001.000ms。通常の読み込みも総数3。スクラッチを押すと、2001msのポーリングで、スクラッチのPGREATの後にFREE ZONEのPOORが並ぶ（EX 4、BP 1）。入力がないと、FREE ZONEが2001ms、スクラッチが2202ms、KEY1が2203msにPOORになる（BP 3）。

### 未確認だった点の結果

- キー変換とSP TO DPは、IDを付け直さない。24KのG-BATTLEは、`battle_mode()`が48Kを返すので成り立つが、24K/48KのG-BATTLEの相手のリプレイでの実行は、この作業では試していない。
- G-BATTLEの2P側の表示ノートは、主セッションの判定ではAUTOコピーなら判定される（O10-2dで確認）。相手のリプレイのときは表示専用で、相手のセッションが自分の譜面の表で判定する。表示用のノートの複製の元は、プレイヤー自身の譜面（相手の譜面ではない）。

### O10-3の追補: 小節オブジェクトの`sub_tick`（オーナーの3回目の再レビュー）

- 原因: `Origin::Measure`のオブジェクトが`sub_tick`を常に0にしていたため、精密時刻の表に`(tick, 0)`で入り、同じティックで手前にあるFREE ZONEの終端が、小節境界の時刻（4000.781ms）になった。直し方は、小節の先頭の`start_tick % IMPORT_TICK_SCALE`を`sub_tick`に持たせること。
- 洗い出し: `sub_tick`を0で作るのは、小節（直した）、`SoundOnly`（ティックなし、表に入らない）だけ。BPM・STOPなどの`Data`のオブジェクトは本来の`sub_tick`を持つ。SCROLL・SPEED・BGAなどのイベントは位置を持たず、整数のティックの表を引く（従来どおり）。
- テスト: `openlr2.rs`のO10-3k（終端2000520µs、STOP開始2000585µs、小節2の先頭4000781µs）、`preload.rs`のO10-3m（入力なしは2001msにPOOR、3000msの入力はゾーンの外でGOODにならない）。修正を外すと両方失敗する。

### O10-3の追補2: ティックだけを持つイベントの時刻

- 再現: オーナーの譜面に、STOPの位置（3841, 125000）と小節2の先頭（3841, 500000）のSCROLLを置くと、読み直しの前は2つとも4000781µsだった（通常の読み込みは2000586µsと4000781µs）。STOPの位置のSCROLL・SPEEDが、STOPの長さ（約2秒）だけ遅れる。表示（スクロール、SPEED、BGAの切り替え）の時刻だけで、判定、ゲージ、総ノーツ数には影響しない。
- 修正: 整数ティックの表をやめ、全員が`(tick, sub_tick)`の表を引く。ティックだけを持つイベント（SCROLL、SPEED、判定ランク、BGM/KEY音量、テキスト、BGAの不透明度・ARGB・キー連動）は、ソースの同じ種類のオブジェクトの位置から`sub_tick`を求める（同じティックの中は時刻順）。小節線とBPM反転は、持っている`sub_tick`で引く。LNの種類を引く表も、開始位置の`sub_tick`を含める。
- テスト: `openlr2.rs`のO10-3n（修正を外すと失敗する）。
- 残る点: 原点の移動（先頭の小節の分のティックのずらし）は整数のティックで行う。短い先頭小節（端数のティック）では、ティックの値が端数だけずれるが、時刻はLR2のオブジェクトから求めるので影響しない。
