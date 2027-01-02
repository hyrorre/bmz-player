use crate::judge::model::HoldGaugeEvent;

use crate::judge::hold::{INTERVAL_US, integrate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldTimerSource {
    Hcn(NoteId),
    Hln(NoteId),
}

/// HCN passing 中レーンの表示タイマー状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HcnLaneTimer {
    pub source: HoldTimerSource,
    /// 押下中 (回復中) なら true、離している (減衰中) なら false。
    pub inclease: bool,
    /// 現在の inclease 状態が始まった時刻。タイマー経過時間の起点。
    pub since: TimeUs,
    /// beatoraja `mpassingcount`: inclease 中は加算、離している間は減算する
    /// 符号付き経過時間 (us)。±200ms を超えるたびにゲージを 1 tick 更新する。
    /// inclease の反転ではリセットせず (相殺される)、passing 終了でリセットする。
    pub passing_count_us: i64,
}

/// beatoraja の TIMER_HCN_ACTIVE / TIMER_HCN_DAMAGE 切り替えと
/// HCN キー音の音量制御に対応する。
/// 「HCN の始端〜終端の区間内 (passing) かつ始端ノート判定済み」のレーンで、
/// inclease（押下中、または終端を PG/GR/GD で判定済み）に応じて
/// active/damage を切り替える。状態が反転したらタイマー起点 (`since`) を
/// リセットする。
/// キー音は beatoraja 同様、終端が BAD 以下で判定済み（早離し）の passing HCN
/// に限り、離している間は音量 0、押し直したら元の音量に戻す。
pub fn update_hcn_lane_timers(session: &mut GameSession, audio_now: TimeUs) {
    update_hcn_lane_timers_in(session, audio_now, None);
}

/// Updates the timer of one lane only, with the key-on time that lane has after an input
/// (LR2 updates it input by input, within a poll).
pub(super) fn update_hcn_lane_timer(
    session: &mut GameSession,
    lane: Lane,
    audio_now: TimeUs,
    keyon: Option<TimeUs>,
) {
    update_hcn_lane_timers_in(session, audio_now, Some((lane, keyon)));
}

fn update_hcn_lane_timers_in(
    session: &mut GameSession,
    audio_now: TimeUs,
    only: Option<(Lane, Option<TimeUs>)>,
) {
    let mut next: [Option<HcnLaneTimer>; LANE_COUNT] = [None; LANE_COUNT];
    let mut next_muted: [Option<bool>; LANE_COUNT] = [None; LANE_COUNT];
    if let Some((lane, _)) = only {
        next = session.lane_hcn_timer;
        next_muted = session.lane_hcn_keysound_muted;
        next[lane.index()] = None;
        next_muted[lane.index()] = None;
    }
    for (index, pair) in session.judge.hold_timer_pairs_at(&session.chart, audio_now) {
        let idx = pair.lane.index();
        if only.is_some_and(|(lane, _)| lane != pair.lane) {
            continue;
        }
        if !accept_timer(next[idx], pair.mode.unwrap_or(session.chart.metadata.long_note_mode)) {
            continue;
        }
        let keyon = only.map_or_else(|| session.scoring_keyon(idx), |(_, keyon)| keyon);
        let Some(timer) = hcn_timer_for_pair(
            &session.chart,
            &session.judge,
            index,
            pair,
            keyon,
            session.lane_hcn_timer[idx],
            audio_now,
        ) else {
            continue;
        };
        let end_judge = session.judge.core.judged_notes.get(&pair.end_note_id).copied();
        let inclease = timer.inclease;
        next[idx] = Some(timer);

        // beatoraja: passing.getPair().getState() > 3 (終端 BAD 以下で判定済み)
        // のときのみキー音音量を制御する。
        if matches!(end_judge, Some(Judge::Bad | Judge::Poor | Judge::EmptyPoor))
            && session
                .judge
                .note_by_id(&session.chart, pair.start_note_id)
                .is_some_and(|note| note.sounds().next().is_some())
        {
            let muted = !inclease;
            // Upstream updates HCN volume before playing newly missed heads.
            // Keep that first playback, then apply the normal passing mute
            // on the next update. Do not mark it as already applied here.
            let just_played_missed_head = muted
                && session.pending_keysounds.iter().any(|event| {
                    event.trigger == KeySoundTrigger::Miss && event.note_id == pair.start_note_id
                });
            if just_played_missed_head {
                next_muted[idx] = None;
                continue;
            }
            if !session.display_only_lane_mask[idx]
                && session.lane_hcn_keysound_muted[idx] != Some(muted)
            {
                let volume = if muted {
                    0.0
                } else {
                    let chart_volume = bmz_chart::volume::chart_channel_volume_factor(
                        bmz_chart::volume::chart_volume_at_time(
                            &session.chart.key_volume_events,
                            pair.start_time,
                        ),
                    );
                    session.audio_mix.key_gain() * chart_volume
                };
                session.pending_keysound_volumes.push((pair.start_note_id, volume));
            }
            next_muted[idx] = Some(muted);
        }
    }
    session.lane_hcn_timer = next;
    session.lane_hcn_keysound_muted = next_muted;
}

// An overlapping HCN needs the lane counter. HLNs keep their own per-pair counters.
fn accept_timer(current: Option<HcnLaneTimer>, mode: LongNoteMode) -> bool {
    current.is_none_or(|timer| {
        matches!(timer.source, HoldTimerSource::Hln(_)) && mode == LongNoteMode::Hcn
    })
}

fn hcn_timer_for_pair(
    chart: &PlayableChart,
    judge: &JudgeEngine,
    index: usize,
    pair: &bmz_chart::model::LongNotePair,
    keyon: Option<TimeUs>,
    previous: Option<HcnLaneTimer>,
    now: TimeUs,
) -> Option<HcnLaneTimer> {
    if chart.is_free_zone_inner(pair.start_note_id) || judge.is_dummy_long(chart, index, pair) {
        return None;
    }
    if pair.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hln {
        let (held, _, since, counter) = judge.hln_body_state(index, now)?;
        return Some(HcnLaneTimer {
            source: HoldTimerSource::Hln(pair.start_note_id),
            inclease: held,
            since,
            passing_count_us: counter,
        });
    }
    if pair.mode.unwrap_or(chart.metadata.long_note_mode) != LongNoteMode::Hcn
        || now < pair.start_time
        || now >= pair.end_time
        || !judge.core.judged_notes.contains_key(&pair.start_note_id)
    {
        return None;
    }
    let source = HoldTimerSource::Hcn(pair.start_note_id);
    let previous = previous.filter(|prev| prev.source == source);
    let inclease = keyon.is_some()
        || matches!(
            judge.core.judged_notes.get(&pair.end_note_id),
            Some(Judge::PGreat | Judge::Great | Judge::Good)
        );
    Some(HcnLaneTimer {
        source,
        inclease,
        since: previous.filter(|prev| prev.inclease == inclease).map_or(now, |prev| prev.since),
        passing_count_us: previous.map_or(0, |prev| prev.passing_count_us),
    })
}

pub(super) fn update_battle_opponent_hcn(opponent: &mut BattleOpponentSession, now: TimeUs) {
    update_battle_opponent_hcn_in(opponent, now, None);
}

/// One lane's timer of the opponent, with its key-on time after an input.
pub(super) fn update_battle_opponent_hcn_lane(
    opponent: &mut BattleOpponentSession,
    lane: Lane,
    now: TimeUs,
    keyon: Option<TimeUs>,
) {
    update_battle_opponent_hcn_in(opponent, now, Some((lane, keyon)));
}

fn update_battle_opponent_hcn_in(
    opponent: &mut BattleOpponentSession,
    now: TimeUs,
    only: Option<(Lane, Option<TimeUs>)>,
) {
    let mut next = [None; LANE_COUNT];
    if let Some((lane, _)) = only {
        next = opponent.lane_hcn_timer;
        next[lane.index()] = None;
    }
    for (index, pair) in opponent.judge.hold_timer_pairs_at(&opponent.chart, now) {
        let idx = pair.lane.index();
        if only.is_some_and(|(lane, _)| lane != pair.lane) {
            continue;
        }
        if !accept_timer(next[idx], pair.mode.unwrap_or(opponent.chart.metadata.long_note_mode)) {
            continue;
        }
        let keyon = only.map_or(opponent.lane_keyon_started_at[idx], |(_, keyon)| keyon);
        if let Some(timer) = hcn_timer_for_pair(
            &opponent.chart,
            &opponent.judge,
            index,
            pair,
            keyon,
            opponent.lane_hcn_timer[idx],
            now,
        ) {
            next[idx] = Some(timer);
        }
    }
    opponent.lane_hcn_timer = next;
    if only.is_none() {
        opponent.last_hcn_gauge_at = next[..opponent.chart.layout_key_mode().pattern_len()]
            .iter()
            .any(Option::is_some)
            .then_some(now);
    }
}

/// Merge each lane's 200ms crossings in chart-time order. Gauge caps and depletion
/// make the order of a recovery and damage on different lanes observable.
///
/// `starts` is the time each lane is integrated from; a lane without one, or whose
/// start is not before `now`, is left as it is. An LR2 poll integrates a lane up to
/// its own edge, so its lanes can start at different times.
fn hcn_ticks(
    chart: &PlayableChart,
    timers: &mut [Option<HcnLaneTimer>; LANE_COUNT],
    starts: &[Option<TimeUs>; LANE_COUNT],
    now: TimeUs,
) -> impl Iterator<Item = HoldGaugeEvent> + use<> {
    use std::cmp::Reverse;
    let mut next = std::collections::BinaryHeap::new();
    for (lane, timer) in timers[..chart.layout_key_mode().pattern_len()].iter_mut().enumerate() {
        let Some(timer) = timer else { continue };
        let Some(previous) = starts[lane].filter(|&start| start < now) else { continue };
        // HLN is integrated by its own body. Its lane timer is a display projection.
        let HoldTimerSource::Hcn(start_note_id) = timer.source else { continue };
        if let Some(first) = integrate(&mut timer.passing_count_us, timer.inclease, previous, now) {
            next.push(Reverse((first, lane, timer.inclease, start_note_id)));
        }
    }
    std::iter::from_fn(move || {
        let Reverse((at, lane, held, start_note_id)) = next.pop()?;
        if let Some(next_at) = at.0.checked_add(INTERVAL_US).map(TimeUs).filter(|&t| t <= now) {
            next.push(Reverse((next_at, lane, held, start_note_id)));
        }
        Some(HoldGaugeEvent { start_note_id, time: at, lane: Lane::ALL[lane], increase: held })
    })
}

/// Include HLN body events up to each HCN crossing. The common outcome handler
/// orders simultaneous ticks by lane and stops on the first fatal effect.
fn next_hold_outcome(
    ticks: &mut std::iter::Peekable<impl Iterator<Item = HoldGaugeEvent>>,
    judge: &mut JudgeEngine,
    chart: &PlayableChart,
    only: Option<Lane>,
) -> Option<JudgeOutcome> {
    let time = ticks.peek()?.time;
    let mut outcome = judge.advance_hln_in(chart, time, only);
    while let Some(tick) = ticks.next_if(|tick| tick.time == time) {
        outcome.hold_ticks.push(tick);
    }
    Some(outcome)
}

pub(super) fn apply_battle_opponent_hcn_gauge(
    opponent: &mut BattleOpponentSession,
    now: TimeUs,
) -> Vec<DisplayJudgementEvent> {
    let mut events = Vec::new();
    if let Some(previous) = opponent.last_hcn_gauge_at
        && now > previous
    {
        opponent.last_hcn_gauge_at = Some(now);
        let starts = [Some(previous); LANE_COUNT];
        let mut ticks =
            hcn_ticks(&opponent.chart, &mut opponent.lane_hcn_timer, &starts, now).peekable();
        // An LR2 poll finishes all its lanes before the gauge closes play.
        while (opponent.conditional.legacy_polling || !opponent.gauge.current_closes_play_on_zero())
            && let Some(outcome) =
                next_hold_outcome(&mut ticks, &mut opponent.judge, &opponent.chart, None)
        {
            events.extend(super::frame::apply_battle_opponent_outcome(opponent, outcome));
        }
    }
    events
}

/// The start of each lane's integration up to `now`, for an LR2 poll: a lane that
/// an edge integrated past the poll's last time starts there, the others at
/// `previous`. `only` limits it to one lane.
fn legacy_hcn_starts(
    timers: &[Option<HcnLaneTimer>; LANE_COUNT],
    integrated: &[Option<TimeUs>; LANE_COUNT],
    previous: TimeUs,
    only: Option<Lane>,
) -> [Option<TimeUs>; LANE_COUNT] {
    std::array::from_fn(|lane| {
        (timers[lane].is_some() && only.is_none_or(|only| only.index() == lane))
            .then(|| integrated[lane].map_or(previous, |at| at.max(previous)))
    })
}

/// LR2, at the start of a poll at `now`: integrates every lane up to `now`.
/// A lane that an earlier edge of its own integrated beyond `now` waits.
pub(super) fn apply_legacy_battle_opponent_hcn_gauge(
    opponent: &mut BattleOpponentSession,
    now: TimeUs,
) -> Vec<DisplayJudgementEvent> {
    legacy_battle_opponent_hcn_gauge(opponent, now, None)
}

/// LR2, before an edge on `lane` at `now` is judged: integrates that lane only.
pub(super) fn apply_legacy_battle_opponent_hcn_gauge_lane(
    opponent: &mut BattleOpponentSession,
    lane: Lane,
    now: TimeUs,
) -> Vec<DisplayJudgementEvent> {
    legacy_battle_opponent_hcn_gauge(opponent, now, Some(lane))
}

fn legacy_battle_opponent_hcn_gauge(
    opponent: &mut BattleOpponentSession,
    now: TimeUs,
    only: Option<Lane>,
) -> Vec<DisplayJudgementEvent> {
    let mut events = Vec::new();
    let Some(previous) = opponent.last_hcn_gauge_at else {
        return events;
    };
    let starts =
        legacy_hcn_starts(&opponent.lane_hcn_timer, &opponent.lane_hcn_gauge_at, previous, only);
    if only.is_none() && now > previous {
        opponent.last_hcn_gauge_at = Some(now);
    }
    note_legacy_integrated(&mut opponent.lane_hcn_gauge_at, &starts, now, only);
    let mut ticks =
        hcn_ticks(&opponent.chart, &mut opponent.lane_hcn_timer, &starts, now).peekable();
    // An LR2 poll finishes all its lanes before the gauge closes play.
    while (opponent.conditional.legacy_polling || !opponent.gauge.current_closes_play_on_zero())
        && let Some(outcome) =
            next_hold_outcome(&mut ticks, &mut opponent.judge, &opponent.chart, only)
    {
        events.extend(super::frame::apply_battle_opponent_outcome(opponent, outcome));
    }
    events
}

/// Records how far each lane was integrated. An edge's lane (`only`) was integrated
/// to `now`, which can be past the poll's time. A whole poll integrates every lane to
/// the poll's time, which needs no record, so it drops the records it reached.
fn note_legacy_integrated(
    integrated: &mut [Option<TimeUs>; LANE_COUNT],
    starts: &[Option<TimeUs>; LANE_COUNT],
    now: TimeUs,
    only: Option<Lane>,
) {
    for (lane, start) in starts.iter().enumerate() {
        let Some(start) = start else { continue };
        if only.is_some() {
            if now > *start {
                integrated[lane] = Some(now);
            }
        } else if integrated[lane].is_some_and(|at| at <= now) {
            integrated[lane] = None;
        }
    }
}

/// beatoraja の HCN ゲージ増減判定 (passing ベース)。
/// `lane_hcn_timer` (HCN 区間内かつ始端判定済みのレーン) を参照し、
/// `mpassingcount` 相当の符号付きカウンタにフレーム経過時間を加減算して、
/// ±200ms を超えるたびに GREAT/BAD × rate 0.5 でゲージを 1 tick 更新する。
/// 始端を見逃しても途中から押し直せば回復する。
pub fn apply_hcn_gauge(session: &mut GameSession, audio_now: TimeUs) -> Vec<JudgementEvent> {
    let mut events = Vec::new();
    if session.lane_hcn_timer[..session.chart.layout_key_mode().pattern_len()]
        .iter()
        .all(Option::is_none)
    {
        session.last_hcn_gauge_at = None;
        return events;
    }

    let previous = session.last_hcn_gauge_at.unwrap_or(audio_now);
    if audio_now.0 <= previous.0 {
        session.last_hcn_gauge_at.get_or_insert(audio_now);
        return events;
    }
    session.last_hcn_gauge_at = Some(audio_now);

    let starts = [Some(previous); LANE_COUNT];
    let mut ticks =
        hcn_ticks(&session.chart, &mut session.lane_hcn_timer, &starts, audio_now).peekable();
    while session.state != PlayState::Failed
        && let Some(outcome) =
            next_hold_outcome(&mut ticks, &mut session.judge, &session.chart, None)
    {
        events.extend(apply_judge_outcome(session, outcome));
    }
    events
}

/// Drops the records of lanes without a timer and of lanes the poll's time `time` reached.
pub(super) fn settle_legacy_lane_integration(
    timers: &[Option<HcnLaneTimer>; LANE_COUNT],
    integrated: &mut [Option<TimeUs>; LANE_COUNT],
    time: TimeUs,
) {
    for (lane, at) in integrated.iter_mut().enumerate() {
        if timers[lane].is_none() || at.is_some_and(|at| at <= time) {
            *at = None;
        }
    }
}

/// Stamps the lane an LR2 edge gave a new HCN timer: it counts from that edge.
pub(super) fn stamp_new_legacy_timer(
    integrated: &mut [Option<TimeUs>; LANE_COUNT],
    lane: Lane,
    had_timer: bool,
    has_timer: bool,
    time: TimeUs,
) {
    if !has_timer {
        integrated[lane.index()] = None;
    } else if !had_timer {
        integrated[lane.index()] = Some(time);
    }
}

/// Preview the non-LR2 gauge clock before granting either player a later hit.
pub(super) fn next_battle_hold_boundary(session: &GameSession, until: TimeUs) -> TimeUs {
    let mut limit = session.judge.core.next_hln_tick(&session.chart, until).unwrap_or(until);
    if let Some(previous) = session.last_hcn_gauge_at {
        for timer in
            session.lane_hcn_timer[..session.chart.layout_key_mode().pattern_len()].iter().flatten()
        {
            let mut count = timer.passing_count_us;
            if matches!(timer.source, HoldTimerSource::Hcn(_))
                && let Some(at) = integrate(&mut count, timer.inclease, previous, limit)
            {
                limit = at;
            }
        }
    }
    limit
}

/// A lane timer represents at most one hold. Consult every HLN body and
/// preview the HCN crossings using the same lane clocks as a normal poll.
pub(super) fn next_legacy_hold_boundary(
    session: &GameSession,
    from: TimeUs,
    until: TimeUs,
) -> TimeUs {
    let limit = session.judge.core.next_hln_tick(&session.chart, until).unwrap_or(until);
    let mut timers = session.lane_hcn_timer;
    let starts = legacy_hcn_starts(&timers, &session.lane_hcn_gauge_at, from, None);
    hcn_ticks(&session.chart, &mut timers, &starts, limit).next().map_or(limit, |tick| tick.time)
}

/// During early exit there may be minutes of constant holds between two
/// chart events. Opposing effects can repeat a cycle even if no individual
/// tick is a no-op. Check all gauges and all signed counters in tick order.
pub(super) fn skip_repeating_holds(session: &mut GameSession, from: TimeUs, to: TimeUs) -> bool {
    if to <= from
        || to.0.abs_diff(from.0) < (2 * INTERVAL_US) as u64
        || session.last_hcn_gauge_at != Some(from)
        || session.lane_hcn_gauge_at.iter().any(Option::is_some)
        || session.display_only_lane_mask.contains(&true)
    {
        return false;
    }

    // At a tie next_hold_outcome emits HLN body ticks before the HCN
    // on the same lane. Preserve this ordering with a stable sort.
    let mut ticks = Vec::new();
    let has_hln = session.judge.has_hln_after(&session.chart, from);
    if has_hln && !session.judge.core.append_hln_cycle(&session.chart, from, to, &mut ticks) {
        return false;
    }
    let mut timers = session.lane_hcn_timer;
    let starts = [Some(from); LANE_COUNT];
    let end = TimeUs(from.0 + INTERVAL_US);
    ticks.extend(hcn_ticks(&session.chart, &mut timers, &starts, end));
    if timers != session.lane_hcn_timer {
        return false;
    }
    ticks.sort_by_key(|tick| (tick.time, tick.lane.index()));
    let mut gauge = session.gauge.clone();
    for tick in ticks {
        if tick.increase {
            gauge.apply_hcn_hold();
        } else {
            gauge.apply_hcn_drain();
        }
        if gauge.current_closes_play_on_zero() {
            return false;
        }
    }
    if gauge != session.gauge {
        return false;
    }
    // Preserve the phase. Score any partial period at the next boundary.
    let remaining = (to.0.abs_diff(from.0) % INTERVAL_US as u64) as i64;
    let skipped = TimeUs(to.0 - remaining);
    if has_hln {
        session.judge.core.skip_hln_cycles(skipped);
    }
    session.last_hcn_gauge_at = Some(skipped);
    true
}

/// LR2, at the start of a poll at `now`: integrates every lane up to `now`.
/// A lane that an earlier edge of its own integrated beyond `now` waits.
pub(super) fn apply_legacy_hcn_gauge(
    session: &mut GameSession,
    now: TimeUs,
) -> Vec<JudgementEvent> {
    legacy_hcn_gauge(session, now, None)
}

/// LR2, before an edge on `lane` at `now` is judged: integrates that lane only.
pub(super) fn apply_legacy_hcn_gauge_lane(
    session: &mut GameSession,
    lane: Lane,
    now: TimeUs,
) -> Vec<JudgementEvent> {
    legacy_hcn_gauge(session, now, Some(lane))
}

fn legacy_hcn_gauge(
    session: &mut GameSession,
    now: TimeUs,
    only: Option<Lane>,
) -> Vec<JudgementEvent> {
    let mut events = Vec::new();
    if session.lane_hcn_timer.iter().all(Option::is_none) {
        session.last_hcn_gauge_at = None;
        session.lane_hcn_gauge_at = [None; LANE_COUNT];
        return events;
    }
    let previous = session.last_hcn_gauge_at.unwrap_or(now);
    let starts =
        legacy_hcn_starts(&session.lane_hcn_timer, &session.lane_hcn_gauge_at, previous, only);
    if only.is_none() {
        session.last_hcn_gauge_at = Some(previous.max(now));
    }
    note_legacy_integrated(&mut session.lane_hcn_gauge_at, &starts, now, only);
    let mut ticks = hcn_ticks(&session.chart, &mut session.lane_hcn_timer, &starts, now).peekable();
    while session.state != PlayState::Failed
        && let Some(outcome) =
            next_hold_outcome(&mut ticks, &mut session.judge, &session.chart, only)
    {
        events.extend(apply_judge_outcome(session, outcome));
    }
    events
}
use super::*;

/// The hold-gauge events a session applied, for the tests: which player, when, on which lane,
/// and whether it recovered.
#[cfg(test)]
pub(super) mod hold_log {
    use bmz_core::lane::Lane;
    use std::cell::RefCell;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(in crate::session) enum Owner {
        Primary,
        Opponent,
    }

    pub(in crate::session) type Entry = (i64, Lane, bool);

    thread_local! {
        static LOG: RefCell<Vec<(Owner, Entry)>> = const { RefCell::new(Vec::new()) };
    }

    pub(in crate::session) fn push(owner: Owner, event: &crate::judge::model::HoldGaugeEvent) {
        LOG.with(|log| log.borrow_mut().push((owner, (event.time.0, event.lane, event.increase))));
    }

    /// Takes the events of `owner` and drops the others.
    pub(in crate::session) fn take(owner: Owner) -> Vec<Entry> {
        LOG.with(|log| {
            std::mem::take(&mut *log.borrow_mut())
                .into_iter()
                .filter(|(who, _)| *who == owner)
                .map(|(_, entry)| entry)
                .collect()
        })
    }
}
