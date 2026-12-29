use super::*;

/// A local match has independent FC timers. Other modes keep the skin's
/// longer animation for the single full-combo clock.
pub(crate) fn live_completion_remaining_ms(
    snapshot: &RenderSnapshot,
    [left, right]: [i32; 2],
    clear: i32,
) -> i32 {
    let Some((other, local)) =
        snapshot.opponent.as_ref().and_then(|o| Some((o, o.local.as_deref()?)))
    else {
        return play_completion_remaining_ms(snapshot, left.max(right), clear);
    };
    let settled =
        snapshot.result_settled_elapsed_ms.filter(|_| snapshot.failed_elapsed_ms.is_none());
    let first = effect_remaining_ms(
        snapshot.full_combo_elapsed_ms,
        settled.filter(|_| !local.primary_failed && snapshot.gauge >= snapshot.gauge_border),
        left,
        clear,
    );
    let second = effect_remaining_ms(
        other.full_combo_elapsed_ms,
        settled.filter(|_| !local.failed && other.gauge >= other.gauge_border),
        right,
        clear,
    );
    first.max(second)
}

/// Remaining effect time at the start of a natural exit, shared by live play and video export.
pub(crate) fn play_completion_remaining_ms(
    snapshot: &RenderSnapshot,
    full_combo_duration_ms: i32,
    clear_duration_ms: i32,
) -> i32 {
    effect_remaining_ms(
        snapshot.full_combo_elapsed_ms,
        snapshot.result_settled_elapsed_ms.filter(|_| {
            snapshot.failed_elapsed_ms.is_none() && snapshot.gauge >= snapshot.gauge_border
        }),
        full_combo_duration_ms,
        clear_duration_ms,
    )
}

fn effect_remaining_ms(
    full_combo: Option<i32>,
    clear: Option<i32>,
    full_combo_duration_ms: i32,
    clear_duration_ms: i32,
) -> i32 {
    let (duration, elapsed) = if let Some(elapsed) = full_combo {
        (full_combo_duration_ms, elapsed)
    } else if let Some(elapsed) = clear {
        (clear_duration_ms, elapsed)
    } else {
        return 0;
    };
    duration.saturating_sub(elapsed.max(0)).max(0)
}

/// Detached event origins. Elapsed values are evaluated by the consumer, never advanced in place.
#[derive(Clone, Copy)]
pub(super) struct PlaySkinTimers {
    keyon: [Option<TimeUs>; LANE_COUNT],
    keyoff: [Option<TimeUs>; LANE_COUNT],
    hold: [Option<TimeUs>; LANE_COUNT],
    hcn_active: [Option<TimeUs>; LANE_COUNT],
    hcn_damage: [Option<TimeUs>; LANE_COUNT],
    full_combo: Option<TimeUs>,
    result_settled: Option<TimeUs>,
    playback_rate_percent: u16,
    gauge_increase: Option<TimeUs>,
    gauge_max: Option<TimeUs>,
    opponent: Option<OpponentSkinTimers>,
}

#[derive(Clone, Copy)]
struct OpponentSkinTimers {
    full_combo: Option<TimeUs>,
    allow_future_full_combo: bool,
    gauge_increase: Option<TimeUs>,
    gauge_max: Option<TimeUs>,
}

impl PlaySkinTimers {
    pub(super) fn from_session(session: &GameSession) -> Self {
        let mut timers = Self {
            keyon: session.lane_keyon_started_at,
            keyoff: session.lane_keyoff_started_at,
            hold: bmz_core::lane::Lane::ALL.map(|lane| {
                session.judge.core.representative_long(lane).map(|active| active.started_at)
            }),
            hcn_active: session
                .lane_hcn_timer
                .map(|timer| timer.filter(|timer| timer.inclease).map(|timer| timer.since)),
            hcn_damage: session
                .lane_hcn_timer
                .map(|timer| timer.filter(|timer| !timer.inclease).map(|timer| timer.since)),
            full_combo: session.full_combo_started_at,
            result_settled: session.settled_timer(),
            playback_rate_percent: session.audio_clock.playback_rate_percent(),
            gauge_increase: session.gauge_increase_started_at,
            gauge_max: session.gauge_max_started_at,
            opponent: session.opponent.display_state(session.scored_total_notes).map(|opponent| {
                OpponentSkinTimers {
                    full_combo: session
                        .opponent
                        .independent
                        .as_ref()
                        .map_or(session.opponent.full_combo_started_at, |opponent| {
                            opponent.full_combo_started_at
                        }),
                    allow_future_full_combo: session.opponent.independent.is_some(),
                    gauge_increase: opponent.gauge_increase_started_at,
                    gauge_max: opponent.gauge_max_started_at,
                }
            }),
        };
        if let Some(other) = session.local_player() {
            if session.state == bmz_gameplay::session::PlayState::Failed {
                timers.hold.fill(None);
            }
            let mut second = Self::from_session(other);
            if other.state == bmz_gameplay::session::PlayState::Failed {
                second.hold.fill(None);
            }
            for lane in other.chart.layout_key_mode().active_lanes() {
                let left = lane.index();
                let right = bmz_gameplay::session::second_player_lane(*lane).index();
                timers.keyon[right] = second.keyon[left];
                timers.keyoff[right] = second.keyoff[left];
                timers.hold[right] = second.hold[left];
                timers.hcn_active[right] = second.hcn_active[left];
                timers.hcn_damage[right] = second.hcn_damage[left];
            }
            if let Some(opponent) = &mut timers.opponent {
                opponent.full_combo = other.full_combo_started_at;
            }
        }
        timers
    }

    pub(super) fn apply(&self, snapshot: &mut RenderSnapshot) {
        let now = snapshot.time;
        snapshot.keyon_started_at.0 = self.keyon;
        snapshot.keyoff_started_at.0 = self.keyoff;
        snapshot.keyon_ms.0 =
            self.keyon.map(|start| lane_key_timer_ms(start, now, snapshot.play_elapsed_time));
        snapshot.keyoff_ms.0 =
            self.keyoff.map(|start| lane_key_timer_ms(start, now, snapshot.play_elapsed_time));
        snapshot.hold_ms.0 = self.hold.map(|start| signed_elapsed_ms(now, start));
        snapshot.hcn_active_ms.0 = self.hcn_active.map(|start| signed_elapsed_ms(now, start));
        snapshot.hcn_damage_ms.0 = self.hcn_damage.map(|start| signed_elapsed_ms(now, start));
        snapshot.full_combo_elapsed_ms = full_combo_elapsed_ms(now, self.full_combo, false);
        snapshot.result_settled_elapsed_ms =
            result_settled_elapsed_ms(now, self.result_settled, self.playback_rate_percent);
        snapshot.gauge_increase_elapsed_ms =
            optional_skin_timer_elapsed_ms(now, self.gauge_increase);
        snapshot.gauge_max_elapsed_ms = optional_skin_timer_elapsed_ms(now, self.gauge_max);
        if let Some((snapshot, timers)) = snapshot.opponent.as_mut().zip(self.opponent) {
            snapshot.full_combo_elapsed_ms =
                full_combo_elapsed_ms(now, timers.full_combo, timers.allow_future_full_combo);
            snapshot.gauge_increase_elapsed_ms =
                optional_skin_timer_elapsed_ms(now, timers.gauge_increase);
            snapshot.gauge_max_elapsed_ms = optional_skin_timer_elapsed_ms(now, timers.gauge_max);
        }
    }
}

fn signed_elapsed_ms(now: TimeUs, start: Option<TimeUs>) -> Option<i32> {
    start.map(|start| ((now.0 - start.0) / 1_000).clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

/// Completion FPS uses real time, including when FREQ changes the chart speed.
pub(super) fn result_settled_elapsed_ms(
    now: TimeUs,
    start: Option<TimeUs>,
    playback_rate_percent: u16,
) -> Option<i32> {
    let rate = i64::from(bmz_audio::clock::clamp_playback_rate_percent(playback_rate_percent));
    start.map(|start| {
        (now.0.saturating_sub(start.0).saturating_mul(100) / rate / 1000)
            .clamp(0, i64::from(i32::MAX)) as i32
    })
}

fn full_combo_elapsed_ms(now: TimeUs, start: Option<TimeUs>, allow_future: bool) -> Option<i32> {
    start
        .filter(|start| allow_future || now >= *start)
        .map(|start| skin_timer_elapsed_ms(now, start))
}

pub(super) fn refresh_chart_skin_timers(
    snapshot: &mut RenderSnapshot,
    timing_map: &TimingMap,
    bar_lines: &[BarLine],
    end_of_note_time: TimeUs,
    opponent_end: Option<TimeUs>,
) {
    snapshot.rhythm_timer_elapsed_ms =
        rhythm_timer_elapsed_ms(timing_map, bar_lines, snapshot.time);
    snapshot.quarter_note_elapsed_ms =
        quarter_note_elapsed_ms(timing_map, bar_lines, snapshot.time);
    snapshot.end_of_note_elapsed_ms = end_of_note_elapsed_ms(snapshot.time, end_of_note_time);
    if let Some(opponent) = &mut snapshot.opponent {
        opponent.end_of_note_elapsed_ms = if opponent.local.is_some() {
            opponent_end.and_then(|end| end_of_note_elapsed_ms(snapshot.time, end))
        } else {
            snapshot.end_of_note_elapsed_ms
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_battle_waits_only_for_each_players_active_full_combo() {
        let mut snapshot = RenderSnapshot {
            opponent: Some(OpponentRenderSnapshot::for_local_player(Default::default())),
            ..Default::default()
        };
        let remaining = |s: &RenderSnapshot| live_completion_remaining_ms(s, [3000, 7000], 0);
        snapshot.opponent.as_mut().unwrap().full_combo_elapsed_ms = Some(5000);
        assert_eq!(remaining(&snapshot), 2000);
        snapshot.full_combo_elapsed_ms = Some(2000);
        assert_eq!(remaining(&snapshot), 2000);
        snapshot.opponent.as_mut().unwrap().full_combo_elapsed_ms = None;
        assert_eq!(remaining(&snapshot), 1000);
        snapshot.opponent.as_mut().unwrap().local = None;
        assert_eq!(remaining(&snapshot), 5000);
    }

    #[test]
    fn local_battle_waits_for_the_other_players_clear_after_a_miss_or_a_shorter_fc() {
        let mut other = OpponentRenderSnapshot::for_local_player(Default::default());
        other.gauge_border = 80.0;
        other.gauge = 80.0;
        let mut snapshot = RenderSnapshot {
            gauge_border: 80.0,
            gauge: 78.0,
            opponent: Some(other),
            ..Default::default()
        };
        let remaining = |s: &RenderSnapshot| live_completion_remaining_ms(s, [3000, 7000], 5000);
        assert_eq!(remaining(&snapshot), 0);
        snapshot.result_settled_elapsed_ms = Some(1000);
        assert_eq!(remaining(&snapshot), 4000);
        assert_eq!(live_completion_remaining_ms(&snapshot, [0, 0], 0), 0);
        snapshot.opponent.as_mut().unwrap().local.as_mut().unwrap().failed = true;
        assert_eq!(remaining(&snapshot), 0);
        snapshot.opponent.as_mut().unwrap().local.as_mut().unwrap().failed = false;
        snapshot.gauge = 100.0;
        snapshot.full_combo_elapsed_ms = Some(2000);
        assert_eq!(remaining(&snapshot), 4000);
        snapshot.opponent.as_mut().unwrap().full_combo_elapsed_ms = Some(6500);
        assert_eq!(remaining(&snapshot), 1000);
        snapshot.full_combo_elapsed_ms = None;
        assert_eq!(remaining(&snapshot), 4000);
        snapshot.opponent.as_mut().unwrap().local.as_mut().unwrap().primary_failed = true;
        assert_eq!(remaining(&snapshot), 500);
    }

    #[test]
    fn completion_wait_uses_only_the_remaining_active_effect() {
        let mut snapshot =
            RenderSnapshot { gauge: 100.0, gauge_border: 80.0, ..Default::default() };
        assert_eq!(play_completion_remaining_ms(&snapshot, 5000, 7000), 0);
        snapshot.result_settled_elapsed_ms = Some(4800);
        assert_eq!(play_completion_remaining_ms(&snapshot, 5000, 7000), 2200);
        assert_eq!(play_completion_remaining_ms(&snapshot, 5000, 2000), 0);
        // Skins that do not opt in keep their finishmargin.
        assert_eq!(play_completion_remaining_ms(&snapshot, 5000, 0), 0);
        snapshot.gauge = 79.0;
        assert_eq!(play_completion_remaining_ms(&snapshot, 5000, 7000), 0);
        snapshot.gauge = 100.0;
        snapshot.failed_elapsed_ms = Some(0);
        assert_eq!(play_completion_remaining_ms(&snapshot, 5000, 7000), 0);
        snapshot.failed_elapsed_ms = None;
        snapshot.full_combo_elapsed_ms = Some(4900);
        assert_eq!(play_completion_remaining_ms(&snapshot, 5000, 7000), 100);
        snapshot.full_combo_elapsed_ms = Some(5001);
        assert_eq!(play_completion_remaining_ms(&snapshot, 5000, 7000), 0);
    }
}
