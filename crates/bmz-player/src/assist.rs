//! beatoraja `PatternModifier` / assist button 301..307 compatibility.

use std::collections::{BTreeMap, BTreeSet};

use bmz_chart::model::{
    LongNoteMode, LongNotePair, LongNoteStyle, NoteEvent, NoteKind, PlayableChart, ScrollEvent,
    TimingEventKind,
};
use bmz_chart::timing::TimingMap;
use bmz_core::course::CourseJudgeConstraint;
use bmz_core::ids::NoteId;
use bmz_core::lane::Lane;
use bmz_core::time::{ChartTick, TimeUs};
use bmz_gameplay::judge::window::JudgeWindowRates;
use bmz_gameplay::rule::RuleMode;
use bmz_gameplay::session::{AssistLevel, AssistRuntime};

use crate::config::profile_config::{
    AssistLongNoteMode, AssistMineMode, AssistOptionConfig, AssistScrollMode,
};
use crate::random_option_seed::JavaRandom;
use crate::select_options::ArrangeOption;

mod auto_scratch;
pub(crate) mod beatoraja;
mod extra_notes;

pub use auto_scratch::{has_auto_scratch_notes, move_auto_scratch_notes_to_background};

pub const EXPAND_JUDGE_MASK: u32 = 1 << 0;
pub const CONSTANT_MASK: u32 = 1 << 1;
pub const JUDGE_AREA_MASK: u32 = 1 << 2;
pub const LEGACY_NOTE_MASK: u32 = 1 << 3;
pub const MARK_NOTE_MASK: u32 = 1 << 4;
pub const BPM_GUIDE_MASK: u32 = 1 << 5;
pub const NO_MINE_MASK: u32 = 1 << 6;
pub const EXTRA_NOTE_MASK: u32 = 1 << 7;

pub fn configured_mask(config: AssistOptionConfig) -> u32 {
    config.flags().into_iter().enumerate().fold(
        0,
        |mask, (index, enabled)| {
            if enabled { mask | (1 << index) } else { mask }
        },
    ) | if config.extra_note_depth > 0 { EXTRA_NOTE_MASK } else { 0 }
}

pub fn mask_flags(mask: u32) -> [bool; 7] {
    std::array::from_fn(|index| mask & (1 << index) != 0)
}

/// EXTRA NOTE設定だけでは無効化しない。再送時もOFFと同じ成績として扱う。
pub fn recorded_mask(runtime: AssistRuntime) -> u32 {
    (runtime.configured_mask & !EXTRA_NOTE_MASK) | (runtime.effective_mask & EXTRA_NOTE_MASK)
}

/// beatoraja で Light Assist 扱いになる配置を、実効アシストへ合成する。
///
/// 配置は assist button 301..307 の bit mask には含めず、ランプ・score/replay/IR の
/// 保存可否に使う level だけを更新する。scratch のない mode などで NORMAL へ
/// fallback した場合を除外できるよう、呼び出し側は適用後の配置を渡す。
pub fn merge_arrange_assist_level(
    runtime: &mut AssistRuntime,
    arrange_1p: ArrangeOption,
    arrange_2p: ArrangeOption,
) {
    if [arrange_1p, arrange_2p].into_iter().any(|arrange| {
        matches!(
            arrange,
            ArrangeOption::Spiral
                | ArrangeOption::HRandom
                | ArrangeOption::AllScratch
                | ArrangeOption::RandomEx
                | ArrangeOption::SRandomEx
        )
    }) {
        runtime.level = runtime.level.max(AssistLevel::LightAssist);
    }
}

/// AUTO SCRATCH を実効アシストへ合成する。
///
/// LR2oraja Endless Dream の `AutoplayModifier` と同じく、自動演奏するレーンに
/// 採点対象ノーツが無ければアシスト扱いにしない。LR2ルールは採点対象外でもプレーに
/// 影響する地雷・ポーション・フリーゾーンも数え、不可視ノーツは数えない。
/// 呼び出し側は全譜面オプション適用後、ノーツを表示用に置き換える前の譜面と、
/// プレイヤーが判定されるスクラッチレーンを渡す。自動演奏がプレイヤーの代わりをする
/// 譜面なら`true`。LR2ルールの分岐譜面は、アシスト扱いをプレイ中に決めても`true`。
pub fn merge_auto_scratch_assist_level(
    runtime: &mut AssistRuntime,
    chart: &mut PlayableChart,
    scratch_lanes: &[Lane],
    rule: RuleMode,
) -> bool {
    let takes_from_player = if rule == RuleMode::Lr2 {
        let first = auto_scratch::first_auto_scratch_time(chart, scratch_lanes);
        chart.metadata.lr2_auto_scratch_from = first;
        first.is_some()
    } else {
        scratch_lanes.iter().any(|lane| {
            chart
                .lane_notes
                .get(lane.index())
                .is_some_and(|notes| notes.iter().any(|note| note.kind.is_scored_head()))
        })
    };
    // 未確定の DEFAULT にだけあるノーツを数えないよう、分岐譜面の判定はプレイ中に行う。
    let decided_in_play = rule == RuleMode::Lr2 && chart.metadata.conditional.is_some();
    if takes_from_player && !decided_in_play {
        runtime.level = runtime.level.max(AssistLevel::Assist);
    }
    takes_from_player
}

/// Check all raw rates, including scratch rates that do not directly
/// determine the effective beatoraja grading windows.
pub(crate) fn has_expanded_judge(config: AssistOptionConfig) -> bool {
    config.expand_judge
        && [
            config.key_pgreat_rate,
            config.key_great_rate,
            config.key_good_rate,
            config.scratch_pgreat_rate,
            config.scratch_great_rate,
            config.scratch_good_rate,
            config.long_note_margin_rate,
        ]
        .into_iter()
        .any(|rate| rate > 100)
}

pub(crate) fn mark_expanded_judge(runtime: &mut AssistRuntime) {
    runtime.configured_mask |= EXPAND_JUDGE_MASK;
    mark_effect(runtime, EXPAND_JUDGE_MASK, AssistLevel::Assist);
}

/// EXTRA NOTE以外を、譜面依存の有効性を判定しながら適用する。
///
/// 呼び出し位置は LN policy の後、DOUBLE / lane arrange の前とする。
pub fn apply_chart_assists(
    chart: &mut PlayableChart,
    config: AssistOptionConfig,
    seed: i64,
) -> AssistRuntime {
    let configured_mask = configured_mask(config);
    let variable_bpm = chart.timing_events.iter().any(|event| {
        matches!(event.kind, TimingEventKind::BpmChange { bpm } if (bpm - chart.metadata.initial_bpm).abs() > f64::EPSILON)
    });
    let mut runtime = AssistRuntime {
        configured_mask,
        effective_mask: 0,
        level: AssistLevel::None,
        judge_area: config.judge_area,
        mark_note: config.mark_note,
        bpm_guide: config.bpm_guide,
        extra_note_depth: config.extra_note_depth,
        mine_mode: config.mine_mode as i64,
        scroll_mode: config.scroll_mode as i64,
        long_note_mode: config.long_note_mode as i64,
    };
    let mut rng = JavaRandom::new(seed);
    let scored_before = scored_head_count(chart);

    if has_expanded_judge(config) {
        mark_expanded_judge(&mut runtime);
    }

    match config.scroll_mode {
        AssistScrollMode::Off => {}
        AssistScrollMode::Remove => {
            if remove_scroll_changes(chart) {
                mark_effect(&mut runtime, CONSTANT_MASK, AssistLevel::LightAssist);
            }
        }
        AssistScrollMode::Add => add_scroll_changes(chart, config, &mut rng),
    }

    match config.long_note_mode {
        AssistLongNoteMode::Off => {}
        AssistLongNoteMode::Remove => {
            if remove_long_notes(chart, config.long_note_rate, &mut rng) {
                mark_effect(&mut runtime, LEGACY_NOTE_MASK, AssistLevel::Assist);
            }
        }
        mode => {
            let (_, assist_added) = add_long_notes(chart, mode, config.long_note_rate, &mut rng);
            if assist_added {
                mark_effect(&mut runtime, LEGACY_NOTE_MASK, AssistLevel::Assist);
            }
        }
    }

    match config.mine_mode {
        AssistMineMode::Off => {}
        AssistMineMode::Remove => {
            if remove_mines(chart) {
                mark_effect(&mut runtime, NO_MINE_MASK, AssistLevel::LightAssist);
            }
        }
        mode => add_mines(chart, mode, &mut rng),
    }

    if config.extra_note_depth > 0 {
        remove_kaleid_visual_notes(chart);
    }

    if config.bpm_guide && variable_bpm {
        mark_effect(&mut runtime, BPM_GUIDE_MASK, AssistLevel::LightAssist);
    }

    apply_scored_note_delta(chart, scored_before);
    runtime
}

/// 最終配置へBGMを追加し、実際に追加できた場合だけAssistへ昇格する。
/// 戻り値は追加ID範囲の先頭（表示専用の対戦譜面から除くために使う）。
pub fn apply_extra_note_assist(
    chart: &mut PlayableChart,
    config: AssistOptionConfig,
    runtime: &mut AssistRuntime,
    primary_only: bool,
) -> Option<NoteId> {
    if config.extra_note_depth == 0 || chart.bgm_events.is_empty() {
        return None;
    }
    let first_id = next_note_id(chart);
    let scored_before = scored_head_count(chart);
    if !extra_notes::add_extra_notes(
        chart,
        config.extra_note_depth,
        config.extra_note_scratch,
        primary_only,
    ) {
        return None;
    }
    mark_effect(runtime, EXTRA_NOTE_MASK, AssistLevel::Assist);
    apply_scored_note_delta(chart, scored_before);
    Some(first_id)
}

pub fn judge_window_rates(
    mut config: AssistOptionConfig,
    rule_mode: RuleMode,
    constraint: CourseJudgeConstraint,
) -> JudgeWindowRates {
    config.expand_judge &= rule_mode != RuleMode::Dx;
    configured_judge_window_rates(config, constraint)
}

pub(crate) fn configured_judge_window_rates(
    config: AssistOptionConfig,
    constraint: CourseJudgeConstraint,
) -> JudgeWindowRates {
    let mut rates = JudgeWindowRates::default();
    if config.expand_judge {
        rates.keys = [config.key_pgreat_rate, config.key_great_rate, config.key_good_rate];
        // beatoraja/LR2oraja build the judging window from the key rates only, so
        // scratch notes and long scratch ends follow them as well.
        rates.scratch = rates.keys;
        rates.long_note_margin = config.long_note_margin_rate;
    }
    for bands in [&mut rates.keys, &mut rates.scratch] {
        if constraint == CourseJudgeConstraint::NoGreat {
            bands[1] = 0;
        }
        if constraint != CourseJudgeConstraint::Normal {
            bands[2] = 0;
        }
    }
    rates
}

/// 採点対象のノート数（レーンのノートを数えた値）。
fn scored_head_count(chart: &PlayableChart) -> usize {
    chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|note| note.kind.is_scored_head() && !chart.is_free_zone_inner(note.id))
        .count()
}

/// 譜面オプションでノーツを変えた後に、増減した採点対象ノーツの数だけ`total_notes`を変える。
///
/// 数え直さない。読み込みが決めた総ノーツ数は、レーンのノートを数えた値と違うことがある
/// （LR2は、LNが同時刻の地雷を置き換えたとき、OpenLR2と同じく総ノーツ数を1減らす）。
/// 採点対象が変わらなければ`total_notes`も変わらない。
pub(crate) fn apply_scored_note_delta(chart: &mut PlayableChart, scored_before: usize) {
    let after = scored_head_count(chart) as i64;
    let total = i64::from(chart.total_notes) + after - scored_before as i64;
    chart.total_notes = total.clamp(0, i64::from(u32::MAX)) as u32;
}

fn mark_effect(runtime: &mut AssistRuntime, mask: u32, level: AssistLevel) {
    runtime.effective_mask |= mask;
    runtime.level = runtime.level.max(level);
}

fn remove_scroll_changes(chart: &mut PlayableChart) -> bool {
    let start_scroll = initial_scroll_factor(chart);
    let changed_timing = chart.timing_events.iter().any(|event| match event.kind {
        TimingEventKind::BpmChange { bpm } => {
            (bpm - chart.metadata.initial_bpm).abs() > f64::EPSILON
        }
        TimingEventKind::Stop { duration_us } => duration_us != 0,
        TimingEventKind::BpmReflection => true,
    });
    let changed_scroll =
        chart.scroll_events.iter().any(|event| (event.factor - start_scroll).abs() > f64::EPSILON);
    chart.timing_events.clear();
    chart.scroll_events.clear();
    if (start_scroll - 1.0).abs() > f64::EPSILON {
        chart.scroll_events.push(ScrollEvent {
            tick: ChartTick(0),
            sub_tick: 0,
            time: TimeUs(0),
            factor: start_scroll,
        });
    }
    retime_chart_to_constant_bpm(chart);
    changed_timing || changed_scroll
}

fn add_scroll_changes(chart: &mut PlayableChart, config: AssistOptionConfig, rng: &mut JavaRandom) {
    let section = usize::from(config.scroll_section.max(1));
    let base = initial_scroll_factor(chart);
    let mut events = Vec::new();
    for (index, line) in chart.bar_lines.iter().enumerate() {
        if (index + 1) % section == 0 {
            let unit = f64::from(rng.next_int_bound(1_000_001)) / 1_000_000.0;
            let factor = base * (1.0 + (unit * 2.0 - 1.0) * config.scroll_rate);
            events.push(ScrollEvent {
                tick: line.tick,
                sub_tick: line.sub_tick,
                time: line.time,
                factor,
            });
        }
    }
    if events.is_empty() {
        return;
    }
    chart.scroll_events.clear();
    chart.scroll_events.push(ScrollEvent {
        tick: ChartTick(0),
        sub_tick: 0,
        time: TimeUs(0),
        factor: base,
    });
    chart.scroll_events.extend(events);
}

fn initial_scroll_factor(chart: &PlayableChart) -> f64 {
    chart
        .scroll_events
        .iter()
        .take_while(|event| event.tick.0 == 0 && event.sub_tick == 0)
        .last()
        .map_or(1.0, |event| event.factor)
}

/// beatoraja の CONSTANT は各 timeline の section も開始 BPM と実時刻から
/// 再計算する。公開 chart model では同じ効果になるよう、時刻を持つ全要素の tick を
/// 固定 BPM の TimingMap で張り直す。
fn retime_chart_to_constant_bpm(chart: &mut PlayableChart) {
    chart.metadata.retimed_to_constant_bpm = true;
    let timing = TimingMap::from_chart_timing_events(chart.metadata.initial_bpm, &[]);
    let tick_at = |time| timing.time_to_tick(time);
    let position_at = |time| constant_position(&timing, time);
    for note in chart.lane_notes.iter_mut().flatten() {
        (note.tick, note.sub_tick) = position_at(note.time);
    }
    for pair in &mut chart.long_notes {
        (pair.start_tick, pair.start_sub_tick) = position_at(pair.start_time);
        (pair.end_tick, pair.end_sub_tick) = position_at(pair.end_time);
    }
    for zone in &mut chart.metadata.free_zones {
        (zone.start_tick, zone.start_sub_tick) = position_at(zone.start_time);
        (zone.end_tick, zone.end_sub_tick) = position_at(zone.end_time);
    }
    for event in &mut chart.bgm_events {
        (event.tick, event.sub_tick) = position_at(event.time);
    }
    for event in &mut chart.bga_events {
        event.tick = tick_at(event.time);
    }
    for event in &mut chart.scroll_events {
        (event.tick, event.sub_tick) = position_at(event.time);
    }
    for event in &mut chart.speed_events {
        (event.tick, event.sub_tick) = position_at(event.time);
    }
    for event in &mut chart.judge_rank_events {
        event.tick = tick_at(event.time);
    }
    for event in chart.bgm_volume_events.iter_mut().chain(&mut chart.key_volume_events) {
        event.tick = tick_at(event.time);
    }
    for event in &mut chart.text_events {
        event.tick = tick_at(event.time);
    }
    for event in &mut chart.bga_opacity_events {
        event.tick = tick_at(event.time);
    }
    for event in &mut chart.bga_argb_events {
        event.tick = tick_at(event.time);
    }
    for event in &mut chart.bga_keybound_events {
        event.tick = tick_at(event.time);
    }
    for line in &mut chart.bar_lines {
        (line.tick, line.sub_tick) = position_at(line.time);
    }
}

fn constant_position(timing: &TimingMap, time: TimeUs) -> (ChartTick, u32) {
    let tick = timing.time_to_tick_f64(time);
    (ChartTick(tick as u64), (tick.fract() * bmz_chart::timing::IMPORT_TICK_SCALE as f64) as u32)
}

fn remove_long_notes(chart: &mut PlayableChart, rate: f64, rng: &mut JavaRandom) -> bool {
    let mut removed = BTreeSet::new();
    let mut starts = BTreeSet::new();
    let dummy: BTreeSet<_> = chart
        .long_notes
        .iter()
        .filter(|pair| chart.is_dummy_long(pair))
        .map(|pair| pair.start_note_id)
        .collect();
    let inner: BTreeSet<_> = chart
        .metadata
        .free_zones
        .iter()
        .flat_map(|zone| zone.inner_notes.iter().copied())
        .collect();
    chart.long_notes.retain(|pair| {
        if !inner.contains(&pair.start_note_id) && random_unit(rng) < rate {
            starts.insert(pair.start_note_id);
            removed.insert(pair.end_note_id);
            false
        } else {
            true
        }
    });
    if removed.is_empty() {
        return false;
    }
    for notes in &mut chart.lane_notes {
        notes.retain(|note| !removed.contains(&note.id));
        for note in notes {
            if starts.contains(&note.id) {
                note.kind =
                    if dummy.contains(&note.id) { NoteKind::DummyTap } else { NoteKind::Tap };
            }
        }
    }
    starts.iter().any(|id| !dummy.contains(id))
}

fn add_long_notes(
    chart: &mut PlayableChart,
    mode: AssistLongNoteMode,
    rate: f64,
    rng: &mut JavaRandom,
) -> (bool, bool) {
    let timeline = chart_timeline(chart);
    if timeline.len() < 2 {
        return (false, false);
    }
    let mut next_id = next_note_id(chart);
    let mut additions = Vec::new();
    let mut pairs = Vec::new();
    let mut assist_added = false;
    let inner: BTreeSet<_> = chart
        .metadata
        .free_zones
        .iter()
        .flat_map(|zone| zone.inner_notes.iter().copied())
        .collect();
    for &lane in chart.layout_key_mode().active_lanes() {
        let lane_index = lane.index();
        let occupied: BTreeSet<TimeUs> =
            chart.lane_notes[lane_index].iter().map(|note| note.time).collect();
        for note in &mut chart.lane_notes[lane_index] {
            if note.kind != NoteKind::Tap || inner.contains(&note.id) || random_unit(rng) >= rate {
                continue;
            }
            let Ok(index) = timeline.binary_search_by_key(&note.time, |entry| entry.0) else {
                continue;
            };
            let Some(&(end_time, (end_tick, end_sub_tick))) = timeline.get(index + 1) else {
                continue;
            };
            if occupied.contains(&end_time) {
                continue;
            }
            let pair_mode = match mode {
                AssistLongNoteMode::AddLn => LongNoteMode::Ln,
                AssistLongNoteMode::AddCn => LongNoteMode::Cn,
                AssistLongNoteMode::AddHcn => LongNoteMode::Hcn,
                AssistLongNoteMode::AddAll => match rng.next_int_bound(3) {
                    0 => LongNoteMode::Ln,
                    1 => LongNoteMode::Cn,
                    _ => LongNoteMode::Hcn,
                },
                AssistLongNoteMode::Off | AssistLongNoteMode::Remove => continue,
            };
            assist_added |= pair_mode != LongNoteMode::Ln;
            let end_id = next_id;
            next_id.0 = next_id.0.saturating_add(1);
            let (end, pair) =
                make_long_note(note, pair_mode, end_id, end_time, end_tick, end_sub_tick);
            additions.push(end);
            pairs.push(pair);
        }
        chart.lane_notes[lane_index].append(&mut additions);
        chart.lane_notes[lane_index].sort_by_key(|note| (note.time, note.id));
    }
    let added = !pairs.is_empty();
    chart.long_notes.extend(pairs);
    if added {
        chart.metadata.long_note_mode_defined = true;
    }
    (added, added && assist_added)
}

fn make_long_note(
    note: &mut NoteEvent,
    mode: LongNoteMode,
    end_id: NoteId,
    end_time: TimeUs,
    end_tick: ChartTick,
    end_sub_tick: u32,
) -> (NoteEvent, LongNotePair) {
    note.kind = NoteKind::LongStart;
    let end = NoteEvent {
        id: end_id,
        lane: note.lane,
        kind: NoteKind::LongEnd,
        tick: end_tick,
        sub_tick: end_sub_tick,
        time: end_time,
        sound: None,
        layered_sounds: Vec::new(),
        damage: None,
    };
    let pair = LongNotePair {
        lane: note.lane,
        style: LongNoteStyle::ChannelPair,
        mode: Some(mode),
        start_note_id: note.id,
        end_note_id: end_id,
        start_tick: note.tick,
        start_sub_tick: note.sub_tick,
        end_tick,
        end_sub_tick,
        start_time: note.time,
        end_time,
        sound: note.sound,
    };
    (end, pair)
}

fn remove_mines(chart: &mut PlayableChart) -> bool {
    let mut removed = false;
    for notes in &mut chart.lane_notes {
        removed |= notes.iter().any(|note| note.kind == NoteKind::Mine);
        notes.retain(|note| !matches!(note.kind, NoteKind::Mine | NoteKind::DummyMine));
    }
    removed
}

fn add_mines(chart: &mut PlayableChart, mode: AssistMineMode, rng: &mut JavaRandom) {
    let timeline = chart_timeline(chart);
    let active_lanes = chart.layout_key_mode().active_lanes();
    let mut next_id = next_note_id(chart);
    for &(time, (tick, sub_tick)) in &timeline {
        let blank: Vec<bool> =
            active_lanes.iter().map(|&lane| lane_is_blank_at(chart, lane, time)).collect();
        for (position, &lane) in active_lanes.iter().enumerate() {
            if !blank[position] {
                continue;
            }
            let add = match mode {
                AssistMineMode::AddRandom => rng.next_int_bound(10) == 0,
                AssistMineMode::AddNear => {
                    position.checked_sub(1).is_some_and(|index| !blank[index])
                        || blank.get(position + 1).is_some_and(|blank| !blank)
                }
                AssistMineMode::AddBlank => true,
                AssistMineMode::Off | AssistMineMode::Remove => false,
            };
            if add {
                chart.lane_notes[lane.index()].push(NoteEvent {
                    id: next_id,
                    lane,
                    kind: NoteKind::Mine,
                    tick,
                    sub_tick,
                    time,
                    sound: None,
                    layered_sounds: Vec::new(),
                    damage: Some(10.0),
                });
                next_id.0 = next_id.0.saturating_add(1);
            }
        }
    }
    for notes in &mut chart.lane_notes {
        notes.sort_by_key(|note| (note.time, note.id));
    }
}

fn remove_kaleid_visual_notes(chart: &mut PlayableChart) {
    let dummy: BTreeSet<_> = chart
        .long_notes
        .iter()
        .filter(|pair| chart.is_dummy_long(pair))
        .map(|pair| pair.start_note_id)
        .collect();
    chart.long_notes.retain(|pair| !dummy.contains(&pair.start_note_id));
    for notes in &mut chart.lane_notes {
        notes.retain(|note| !note.kind.is_dummy() && note.kind != NoteKind::Potion);
    }
}

fn chart_timeline(chart: &PlayableChart) -> Vec<(TimeUs, (ChartTick, u32))> {
    let mut rows = chart_object_rows(chart);
    for line in &chart.bar_lines {
        rows.entry(line.time).or_insert((line.tick, line.sub_tick));
    }
    rows.into_iter().collect()
}

fn chart_object_rows(chart: &PlayableChart) -> BTreeMap<TimeUs, (ChartTick, u32)> {
    let mut timeline = BTreeMap::new();
    for note in chart.lane_notes.iter().flatten() {
        timeline.entry(note.time).or_insert((note.tick, note.sub_tick));
    }
    for event in &chart.bgm_events {
        timeline.entry(event.time).or_insert((event.tick, event.sub_tick));
    }
    for event in &chart.timing_events {
        timeline.entry(event.time).or_insert((event.tick, event.sub_tick));
    }
    timeline
}

fn lane_is_blank_at(chart: &PlayableChart, lane: Lane, time: TimeUs) -> bool {
    !chart.lane_notes[lane.index()].iter().any(|note| note.time == time)
        && !chart
            .long_notes
            .iter()
            .any(|pair| pair.lane == lane && pair.start_time <= time && time < pair.end_time)
}

// Conditional branches can add original notes after an assist has already
// produced notes on an earlier branch. Keep these ranges disjoint regardless
// of whether the assist runs before or after the two sides are joined.
//   [0, 2^29)     imported positions
//   [2^29, 2^30)  pre-copy assists, including D-BATTLE EXTRA NOTE
//   [2^30, 2^31)  copies of both ranges above
//   [2^31, ...)   additions after expansion
const CONDITIONAL_ASSIST_BASE: u32 = 1 << 29;
const CONDITIONAL_COPY_BASE: u32 = 2 * CONDITIONAL_ASSIST_BASE;

fn changes_branches(chart: &PlayableChart) -> bool {
    chart.metadata.conditional.is_some() || chart.metadata.conditional_revision != 0
}

pub(crate) fn battle_copy_ids(
    chart: &PlayableChart,
    opponent: Option<&PlayableChart>,
) -> impl FnMut(NoteId) -> NoteId + use<> {
    let mut next = next_note_id(chart);
    let stable = changes_branches(chart)
        && next.0 <= CONDITIONAL_COPY_BASE
        && opponent.is_none_or(|other| highest_note_id(other) < CONDITIONAL_COPY_BASE);
    move |source| {
        if stable {
            NoteId(CONDITIONAL_COPY_BASE + source.0)
        } else {
            let id = next;
            next.0 = next.0.saturating_add(1);
            id
        }
    }
}

/// The first ID no note of the chart has and no entry of its LR2 times (`legacy_note_ms`) keys.
/// A note removed by an earlier step can leave its entry behind; a new note must not take its ID,
/// or it would be judged at the removed note's time.
pub(crate) fn next_note_id(chart: &PlayableChart) -> NoteId {
    NoteId(last_reserved_note_id(chart).saturating_add(1))
}

fn last_reserved_note_id(chart: &PlayableChart) -> u32 {
    let highest = highest_note_id(chart);
    if !changes_branches(chart) {
        return highest;
    }
    use bmz_core::key_mode::KeyTransformation;
    let first_available = match chart.metadata.key_modes.transformation() {
        KeyTransformation::OpponentBattle | KeyTransformation::DoubleBattle { .. } => {
            2 * CONDITIONAL_COPY_BASE
        }
        _ => CONDITIONAL_ASSIST_BASE,
    };
    highest.max(first_available - 1)
}

/// The largest ID of a note of the chart or a key of its LR2 times.
fn highest_note_id(chart: &PlayableChart) -> u32 {
    chart
        .lane_notes
        .iter()
        .flatten()
        .map(|note| note.id.0)
        .chain(chart.long_notes.iter().flat_map(|pair| [pair.start_note_id.0, pair.end_note_id.0]))
        .chain(chart.metadata.legacy_note_ms.iter().flat_map(|table| table.keys().map(|id| id.0)))
        .max()
        .unwrap_or(0)
}

fn random_unit(rng: &mut JavaRandom) -> f64 {
    f64::from(rng.next_int_bound(1_000_000)) / 1_000_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_chart::hash::compute_chart_identity;
    use bmz_chart::model::{BarLine, ChartMetadata, TimingEvent};
    use bmz_core::ids::SoundId;

    pub(super) fn chart() -> PlayableChart {
        let start = NoteEvent {
            id: NoteId(1),
            lane: Lane::Key1,
            kind: NoteKind::LongStart,
            tick: ChartTick(960),
            sub_tick: 0,
            time: TimeUs(1_000_000),
            sound: Some(SoundId(1)),
            layered_sounds: Vec::new(),
            damage: None,
        };
        let end = NoteEvent {
            id: NoteId(2),
            lane: Lane::Key1,
            kind: NoteKind::LongEnd,
            tick: ChartTick(1_920),
            sub_tick: 0,
            time: TimeUs(2_000_000),
            sound: None,
            layered_sounds: Vec::new(),
            damage: None,
        };
        let mine = NoteEvent {
            id: NoteId(3),
            lane: Lane::Key2,
            kind: NoteKind::Mine,
            tick: ChartTick(1_920),
            sub_tick: 0,
            time: TimeUs(2_000_000),
            sound: None,
            layered_sounds: Vec::new(),
            damage: Some(10.0),
        };
        let mut lane_notes = std::array::from_fn(|_| Vec::new());
        lane_notes[Lane::Key1.index()] = vec![start, end];
        lane_notes[Lane::Key2.index()] = vec![mine];
        PlayableChart {
            identity: compute_chart_identity(b"assist"),
            metadata: ChartMetadata {
                key_modes: bmz_core::key_mode::PlayKeyModes::from_import(
                    bmz_core::lane::KeyMode::K7,
                ),
                initial_bpm: 120.0,
                ..Default::default()
            },
            lane_notes,
            long_notes: vec![LongNotePair {
                lane: Lane::Key1,
                style: LongNoteStyle::ChannelPair,
                mode: Some(LongNoteMode::Ln),
                start_note_id: NoteId(1),
                end_note_id: NoteId(2),
                start_tick: ChartTick(960),
                start_sub_tick: 0,
                end_tick: ChartTick(1_920),
                end_sub_tick: 0,
                start_time: TimeUs(1_000_000),
                end_time: TimeUs(2_000_000),
                sound: Some(SoundId(1)),
            }],
            bgm_events: Vec::new(),
            bga_events: Vec::new(),
            timing_events: vec![TimingEvent {
                tick: ChartTick(960),
                sub_tick: 0,
                time: TimeUs(1_000_000),
                kind: TimingEventKind::BpmChange { bpm: 180.0 },
            }],
            scroll_events: vec![
                ScrollEvent { tick: ChartTick(0), sub_tick: 0, time: TimeUs(0), factor: 1.0 },
                ScrollEvent {
                    tick: ChartTick(960),
                    sub_tick: 0,
                    time: TimeUs(1_000_000),
                    factor: 0.5,
                },
            ],
            speed_events: Vec::new(),
            judge_rank_events: Vec::new(),
            bgm_volume_events: Vec::new(),
            key_volume_events: Vec::new(),
            text_events: Vec::new(),
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: Default::default(),
            bar_lines: vec![
                BarLine { measure: 0, tick: ChartTick(0), sub_tick: 0, time: TimeUs(0) },
                BarLine {
                    measure: 1,
                    tick: ChartTick(3_840),
                    sub_tick: 0,
                    time: TimeUs(3_000_000),
                },
            ],
            sounds: Vec::new(),
            bga_assets: Vec::new(),
            total_notes: 1,
            end_time: TimeUs(3_000_000),
        }
    }

    #[test]
    fn visual_only_kaleid_removal_does_not_create_an_assist_or_scored_notes() {
        let imported = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("visual.bmc"),
            b"#BPM 120\n#000H1:01\n#001J2:0101\n#002L3:01\n#003F4:01\n",
            bmz_chart::import::BmsRandomSource::Seed(Some(1)),
            false,
        )
        .unwrap()
        .chart;
        let mut removed = imported.clone();
        let runtime = apply_chart_assists(
            &mut removed,
            AssistOptionConfig {
                long_note_mode: AssistLongNoteMode::Remove,
                mine_mode: AssistMineMode::Remove,
                ..Default::default()
            },
            1,
        );
        assert_eq!(runtime.level, AssistLevel::None);
        assert!(removed.long_notes.is_empty());
        assert!(removed.lane_notes.iter().flatten().all(|note| note.kind != NoteKind::DummyMine));
        assert_eq!(bmz_gameplay::score::scored_note_count(&removed), 0);
        let mut extra = imported;
        let runtime = apply_chart_assists(
            &mut extra,
            AssistOptionConfig { extra_note_depth: 1, ..Default::default() },
            1,
        );
        assert_eq!(runtime.level, AssistLevel::None);
        assert!(extra.lane_notes.iter().all(Vec::is_empty));
        assert!(extra.long_notes.is_empty());
    }

    /// O4-1e: on an ordinary chart (the total is the count of the scored notes of the lanes) every
    /// option that adds or takes off notes leaves the total at that count, as the recount did.
    #[test]
    fn o4_1e_the_delta_update_equals_the_recount_on_an_ordinary_chart() {
        let text = b"#BPM 120\n#WAV01 a.wav\n#00111:01010101\n#00112:0101\n#00116:0101\n#00151:0001\n#001D3:02\n#00001:01010101\n";
        let imported = || {
            bmz_chart::import::import_chart_bytes_with_random_source(
                std::path::Path::new("o4.bms"),
                text,
                bmz_chart::import::BmsRandomSource::Seed(Some(1)),
                false,
            )
            .unwrap()
            .chart
        };
        assert_eq!(imported().total_notes as usize, scored_head_count(&imported()));
        let configs = [
            AssistOptionConfig { mine_mode: AssistMineMode::Remove, ..Default::default() },
            AssistOptionConfig { long_note_mode: AssistLongNoteMode::Remove, ..Default::default() },
            AssistOptionConfig { mine_mode: AssistMineMode::AddRandom, ..Default::default() },
            AssistOptionConfig { extra_note_depth: 1, ..Default::default() },
        ];
        for config in configs {
            let mut chart = imported();
            apply_chart_assists(&mut chart, config, 1);
            assert_eq!(chart.total_notes as usize, scored_head_count(&chart), "{config:?}");
            let mut runtime = AssistRuntime::default();
            apply_extra_note_assist(&mut chart, config, &mut runtime, false);
            assert_eq!(chart.total_notes as usize, scored_head_count(&chart), "{config:?}");
        }
        let mut chart = imported();
        let before = chart.total_notes;
        move_auto_scratch_notes_to_background(&mut chart, &[Lane::Scratch]);
        assert_eq!(chart.total_notes as usize, scored_head_count(&chart));
        assert_eq!(chart.total_notes, before - 2);
    }

    #[test]
    fn mask_maps_beatoraja_buttons_in_order() {
        let config = AssistOptionConfig {
            expand_judge: true,
            scroll_mode: AssistScrollMode::Remove,
            judge_area: true,
            long_note_mode: AssistLongNoteMode::Remove,
            mark_note: true,
            bpm_guide: true,
            mine_mode: AssistMineMode::Remove,
            ..Default::default()
        };
        assert_eq!(configured_mask(config), 0x7f);
        assert_eq!(mask_flags(0x7f), [true; 7]);
    }

    #[test]
    fn custom_judge_expands_nested_windows_but_not_past_bad() {
        use bmz_gameplay::judge::model::{JudgeWindow, JudgeWindows};
        let window = JudgeWindow::symmetric(20_000, 40_000, 100_000, 120_000, 150_000, 150_000);
        let windows = JudgeWindows {
            note: window,
            scratch: window,
            long_note_end: window,
            long_scratch_end: window,
            long_note_end_fast: None,
            long_scratch_end_fast: None,
            long_note_release_margin_us: 50_000,
            long_scratch_release_margin_us: 60_000,
        };
        let scaled = judge_window_rates(
            AssistOptionConfig {
                expand_judge: true,
                key_pgreat_rate: 400,
                key_great_rate: 400,
                key_good_rate: 100,
                long_note_margin_rate: 200,
                ..Default::default()
            },
            RuleMode::Beatoraja,
            CourseJudgeConstraint::Normal,
        )
        .apply(windows);
        assert_eq!(
            (scaled.note.pgreat_us, scaled.note.great_us, scaled.note.good_us),
            (80_000, 120_000, 120_000)
        );
        assert_eq!(scaled.long_note_release_margin_us, 100_000);
        assert_eq!(scaled.long_scratch_release_margin_us, 60_000);
    }

    #[test]
    fn scroll_removal_keeps_only_the_origin_rate_when_positions_share_zero_us() {
        let mut chart = chart();
        chart.scroll_events = [(0, 2.0), (125_000, 3.0)]
            .map(|(sub_tick, factor)| ScrollEvent {
                tick: ChartTick(0),
                sub_tick,
                time: TimeUs(0),
                factor,
            })
            .to_vec();
        assert!(remove_scroll_changes(&mut chart));
        assert_eq!(chart.scroll_events.len(), 1);
        assert_eq!(chart.scroll_events[0].factor, 2.0);
    }

    #[test]
    fn core_chart_assists_apply_and_escalate_to_assist() {
        let mut chart = chart();
        let runtime = apply_chart_assists(
            &mut chart,
            AssistOptionConfig {
                scroll_mode: AssistScrollMode::Remove,
                long_note_mode: AssistLongNoteMode::Remove,
                mine_mode: AssistMineMode::Remove,
                bpm_guide: true,
                ..Default::default()
            },
            1,
        );

        assert_eq!(runtime.level, AssistLevel::Assist);
        assert_eq!(
            runtime.effective_mask,
            CONSTANT_MASK | LEGACY_NOTE_MASK | BPM_GUIDE_MASK | NO_MINE_MASK
        );
        assert!(chart.timing_events.is_empty());
        assert!(chart.scroll_events.is_empty());
        assert!(chart.long_notes.is_empty());
        assert_eq!(chart.lane_notes[Lane::Key1.index()].len(), 1);
        assert_eq!(chart.lane_notes[Lane::Key1.index()][0].kind, NoteKind::Tap);
        assert_eq!(chart.lane_notes[Lane::Key1.index()][0].tick, ChartTick(1_920));
        assert_eq!(chart.bar_lines[1].tick, ChartTick(5_760));
        assert!(chart.lane_notes.iter().flatten().all(|note| note.kind != NoteKind::Mine));
    }

    #[test]
    fn scratch_follows_key_window_rates_like_upstream() {
        let config = AssistOptionConfig {
            expand_judge: true,
            key_pgreat_rate: 150,
            key_great_rate: 120,
            key_good_rate: 110,
            scratch_pgreat_rate: 400,
            scratch_great_rate: 400,
            scratch_good_rate: 100,
            ..Default::default()
        };
        for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja] {
            let rates = judge_window_rates(config, rule, CourseJudgeConstraint::NoGood);
            assert_eq!(rates.keys, [150, 120, 0]);
            assert_eq!(rates.scratch, rates.keys);
        }
    }

    #[test]
    fn dx_ignores_configured_window_rates_but_preserves_upstream_save_eligibility() {
        for rate in [50, 200] {
            let config = AssistOptionConfig {
                expand_judge: true,
                key_pgreat_rate: 100,
                key_great_rate: 100,
                key_good_rate: rate,
                scratch_pgreat_rate: 100,
                scratch_great_rate: 100,
                scratch_good_rate: 100,
                long_note_margin_rate: 100,
                ..Default::default()
            };
            let rates = judge_window_rates(config, RuleMode::Dx, CourseJudgeConstraint::Normal);
            assert_eq!(rates.keys, [100; 3]);
            let runtime = apply_chart_assists(&mut chart(), config, 1);
            assert_eq!(runtime.score_update_enabled(), rate <= 100);
            assert_ne!(runtime.configured_mask & EXPAND_JUDGE_MASK, 0);
        }
    }

    #[test]
    fn visual_assists_do_not_disable_score_on_fixed_bpm_chart() {
        let mut chart = chart();
        chart.timing_events.clear();
        let runtime = apply_chart_assists(
            &mut chart,
            AssistOptionConfig {
                judge_area: true,
                mark_note: true,
                bpm_guide: true,
                ..Default::default()
            },
            1,
        );
        assert_eq!(runtime.level, AssistLevel::None);
        assert!(runtime.score_update_enabled());
        assert!(runtime.judge_area && runtime.mark_note && runtime.bpm_guide);
    }

    #[test]
    fn beatoraja_light_assist_arranges_disable_score_on_either_side() {
        for arrange in [
            ArrangeOption::Spiral,
            ArrangeOption::HRandom,
            ArrangeOption::AllScratch,
            ArrangeOption::RandomEx,
            ArrangeOption::SRandomEx,
        ] {
            let mut p1 = AssistRuntime::default();
            merge_arrange_assist_level(&mut p1, arrange, ArrangeOption::Normal);
            assert_eq!(p1.level, AssistLevel::LightAssist, "1P {arrange:?}");
            assert!(!p1.score_update_enabled(), "1P {arrange:?}");

            let mut p2 = AssistRuntime::default();
            merge_arrange_assist_level(&mut p2, ArrangeOption::Normal, arrange);
            assert_eq!(p2.level, AssistLevel::LightAssist, "2P {arrange:?}");
            assert!(!p2.score_update_enabled(), "2P {arrange:?}");
        }
    }

    #[test]
    fn scoreable_arranges_do_not_raise_assist_level() {
        for arrange in [
            ArrangeOption::Normal,
            ArrangeOption::Mirror,
            ArrangeOption::Random,
            ArrangeOption::RRandom,
            ArrangeOption::SRandom,
            ArrangeOption::FRandom,
            ArrangeOption::MFRandom,
        ] {
            let mut runtime = AssistRuntime::default();
            merge_arrange_assist_level(&mut runtime, arrange, arrange);
            assert_eq!(runtime.level, AssistLevel::None, "{arrange:?}");
            assert!(runtime.score_update_enabled(), "{arrange:?}");
        }
    }

    #[test]
    fn added_ln_and_mines_match_beatoraja_assist_levels() {
        let mut base = chart();
        remove_long_notes(&mut base, 1.0, &mut JavaRandom::new(1));
        base.lane_notes[Lane::Key2.index()].clear();

        let mut ln = base.clone();
        let ln_runtime = apply_chart_assists(
            &mut ln,
            AssistOptionConfig {
                long_note_mode: AssistLongNoteMode::AddLn,
                long_note_rate: 1.0,
                mine_mode: AssistMineMode::AddBlank,
                ..Default::default()
            },
            2,
        );
        assert_eq!(ln_runtime.level, AssistLevel::None);
        assert!(!ln.long_notes.is_empty());
        assert!(ln.lane_notes.iter().flatten().any(|note| note.kind == NoteKind::Mine));

        let mut cn = base;
        let cn_runtime = apply_chart_assists(
            &mut cn,
            AssistOptionConfig {
                long_note_mode: AssistLongNoteMode::AddCn,
                long_note_rate: 1.0,
                ..Default::default()
            },
            2,
        );
        assert_eq!(cn_runtime.level, AssistLevel::Assist);
    }

    #[test]
    fn lr2_auto_scratch_counts_every_kind_that_affects_the_play() {
        let merged = |chart: &mut PlayableChart, rule| {
            let mut runtime = AssistRuntime::default();
            merge_auto_scratch_assist_level(&mut runtime, chart, &[Lane::Scratch], rule);
            runtime.level
        };
        let mut empty = chart();
        empty.lane_notes[Lane::Scratch.index()].clear();
        for rule in RuleMode::ALL {
            assert_eq!(merged(&mut empty, rule), AssistLevel::None, "{rule:?} empty");
        }
        for kind in [
            NoteKind::Tap,
            NoteKind::LongStart,
            NoteKind::LongEnd,
            NoteKind::Mine,
            NoteKind::Potion,
            NoteKind::Invisible,
            NoteKind::DummyTap,
            NoteKind::DummyMine,
        ] {
            let mut chart = empty.clone();
            let mut note = chart.lane_notes[Lane::Key1.index()][0].clone();
            note.lane = Lane::Scratch;
            note.kind = kind;
            chart.lane_notes[Lane::Scratch.index()].push(note);
            for rule in RuleMode::ALL {
                let affects = if rule == RuleMode::Lr2 {
                    !matches!(kind, NoteKind::Invisible | NoteKind::DummyTap | NoteKind::DummyMine)
                } else {
                    kind.is_scored_head()
                };
                let expected = if affects { AssistLevel::Assist } else { AssistLevel::None };
                assert_eq!(merged(&mut chart, rule), expected, "{rule:?} {kind:?}");
            }
        }
        let mut zone = empty;
        zone.metadata.free_zones.push(bmz_chart::model::FreeZone {
            lane: Lane::Scratch,
            note_id: NoteId(9),
            start_tick: ChartTick(0),
            start_sub_tick: 0,
            end_tick: ChartTick(960),
            end_sub_tick: 0,
            start_time: TimeUs(0),
            end_time: TimeUs(1_000_000),
            inner_notes: Vec::new(),
        });
        assert_eq!(merged(&mut zone, RuleMode::Lr2), AssistLevel::Assist);
        assert_eq!(merged(&mut zone, RuleMode::Beatoraja), AssistLevel::None);
    }
}
