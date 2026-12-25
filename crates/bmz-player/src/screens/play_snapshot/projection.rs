//! Detached playfield data, projected at the consumer's audio-clock time.
//! No judgement engine, input queue, replay recorder or audio commands live here.
use super::*;
use bmz_core::ids::NoteId;
use bmz_gameplay::judge::model::HlnBodyVisualState;
use bmz_gameplay::judge::model::{JudgeWindows, LaneJudgeState};
use bmz_gameplay::replay::ReplayPress;
use bmz_gameplay::session::HcnLaneTimer;
use std::borrow::Cow;
use std::collections::HashSet;
use std::time::Instant;

pub(super) struct PlayfieldJudgeView<'a> {
    pub hln_bodies: Cow<'a, [HlnBodyVisualState]>,
    pub lanes: &'a [LaneJudgeState; LANE_COUNT],
    pub judged_notes: &'a HashMap<NoteId, Judge>,
    pub window_set: JudgeWindows,
}

pub(super) struct PlayfieldView<'a> {
    pub opponent_layout: Option<bmz_core::key_mode::LayoutKeyMode>,
    pub chart: &'a PlayableChart,
    pub timing_map: &'a TimingMap,
    pub judge: PlayfieldJudgeView<'a>,
    pub lane_hcn_timer: &'a [Option<HcnLaneTimer>; LANE_COUNT],
    pub hispeed: f32,
    pub lift: f32,
    pub note_retention: bool,
    pub missed_note_fall: bool,
    pub hide_auto_scratch_notes: bool,
    pub constant_enabled: bool,
    pub constant_fade_ms: i32,
    pub target_green_number: u32,
    /// Practice の区間切り出し前から不可視だったノーツ。`None` ならすべてを表示対象にする。
    pub practice_source_hidden_notes: Option<&'a HashSet<NoteId>>,
    pub replay_presses: &'a [ReplayPress],
}

impl<'a> From<&'a GameSession> for PlayfieldView<'a> {
    fn from(session: &'a GameSession) -> Self {
        Self {
            opponent_layout: None,
            chart: &session.chart,
            timing_map: &session.timing_map,
            judge: PlayfieldJudgeView {
                hln_bodies: Cow::Owned(session.judge.hln_body_visuals().collect()),
                lanes: &session.judge.core.lanes,
                judged_notes: &session.judge.core.judged_notes,
                window_set: session.judge.core.window_set,
            },
            lane_hcn_timer: &session.lane_hcn_timer,
            hispeed: session.hispeed,
            lift: session.lift,
            note_retention: session.note_retention,
            missed_note_fall: session.missed_note_fall,
            hide_auto_scratch_notes: session.hide_auto_scratch_notes,
            constant_enabled: session.constant_enabled,
            constant_fade_ms: session.constant_fade_ms,
            target_green_number: session.target_green_number,
            practice_source_hidden_notes: session.practice_source_hidden_notes.as_deref(),
            replay_presses: session
                .replay_player
                .as_ref()
                .and_then(|player| player.display_presses.as_deref())
                .unwrap_or_default(),
        }
    }
}

/// Three instances are allocated at play start. The producer can update one
/// only when its Arc has no consumers; maps retain their chart-sized capacity.
pub(crate) struct PlayfieldProjection {
    opponent: Option<OpponentProjection>,
    chart: Arc<PlayableChart>,
    timing_map: Arc<TimingMap>,
    cache: PlayRenderSnapshotCache,
    judged_notes: HashMap<NoteId, Judge>,
    hln_bodies: Vec<HlnBodyVisualState>,
    lanes: [LaneJudgeState; LANE_COUNT],
    window_set: JudgeWindows,
    lane_hcn_timer: [Option<HcnLaneTimer>; LANE_COUNT],
    hispeed: f32,
    hispeed_transition: Option<HispeedTransition>,
    lift: f32,
    note_retention: bool,
    missed_note_fall: bool,
    hide_auto_scratch_notes: bool,
    constant_enabled: bool,
    constant_fade_ms: i32,
    target_green_number: u32,
    practice_source_hidden_notes: Option<Arc<HashSet<NoteId>>>,
    replay_presses: Option<Arc<[ReplayPress]>>,
    visual_offset_us: i64,
    published_time: TimeUs,
    duration_lane_cover: f32,
    playback_rate_percent: u16,
    chart_miss_text: ChartMissTextClock,
    lane_scratch_angle_delta_ms: [i64; LANE_COUNT],
    scratch_motion: bmz_gameplay::session::ScratchMotion,
    skin_timers: PlaySkinTimers,
}

impl PlayfieldProjection {
    pub(crate) fn pool(session: &GameSession, cache: &PlayRenderSnapshotCache) -> [Arc<Self>; 3] {
        let refreshed = cache.refreshed_for_branch(&session.chart);
        let cache = refreshed.as_ref().unwrap_or(cache);
        let timing_map = Arc::clone(&session.timing_map);
        let capacity = session.chart.lane_notes.iter().map(Vec::len).sum();
        std::array::from_fn(|_| {
            let mut projection = Self {
                opponent: None,
                chart: session.chart.clone(),
                timing_map: timing_map.clone(),
                cache: cache.clone(),
                judged_notes: HashMap::with_capacity(capacity),
                hln_bodies: Vec::new(),
                lanes: session.judge.core.lanes,
                window_set: session.judge.core.window_set,
                lane_hcn_timer: session.lane_hcn_timer,
                hispeed: session.hispeed,
                hispeed_transition: None,
                lift: session.lift,
                note_retention: session.note_retention,
                missed_note_fall: session.missed_note_fall,
                hide_auto_scratch_notes: session.hide_auto_scratch_notes,
                constant_enabled: session.constant_enabled,
                constant_fade_ms: session.constant_fade_ms,
                target_green_number: session.target_green_number,
                practice_source_hidden_notes: session.practice_source_hidden_notes.clone(),
                replay_presses: None,
                visual_offset_us: session.offsets.visual_offset_us,
                published_time: session.audio_clock.now(),
                duration_lane_cover: 0.0,
                playback_rate_percent: session.audio_clock.playback_rate_percent(),
                chart_miss_text: ChartMissTextClock::from_session(session),
                lane_scratch_angle_delta_ms: session.lane_scratch_angle_delta_ms,
                scratch_motion: session.scratch_motion,
                skin_timers: PlaySkinTimers::from_session(session),
            };
            projection.update(session, projection.published_time);
            Arc::new(projection)
        })
    }

    pub(crate) fn update(&mut self, session: &GameSession, time: TimeUs) {
        if let Some(opponent) = session.opponent.independent.as_ref().filter(|opponent| {
            session.key_modes().has_display_only_opponent()
                && (!opponent.display_uses_primary_arrangement
                    || opponent.chart.metadata.kaleid.source.conditional)
        }) {
            let projection = self.opponent.get_or_insert_with(|| OpponentProjection::new(opponent));
            projection.update(opponent);
        } else {
            self.opponent = None;
        }
        if !Arc::ptr_eq(&self.chart, &session.chart) {
            self.chart = session.chart.clone();
            self.timing_map = Arc::clone(&session.timing_map);
            self.cache = PlayRenderSnapshotCache::from_chart(&session.chart);
        }
        self.hln_bodies.clear();
        self.hln_bodies.extend(session.judge.hln_body_visuals());
        if self.judged_notes.capacity() == session.judge.core.judged_notes.capacity() {
            // Equal-sized tables can copy buckets without rehashing. Retain the
            // preallocated pool capacity while the producer's map is growing.
            self.judged_notes.clone_from(&session.judge.core.judged_notes);
        } else {
            self.judged_notes.clear();
            self.judged_notes
                .extend(session.judge.core.judged_notes.iter().map(|(&id, &judge)| (id, judge)));
        }
        self.lanes = session.judge.core.lanes;
        self.window_set = session.judge.core.window_set;
        self.lane_hcn_timer = session.lane_hcn_timer;
        self.hispeed = session.hispeed;
        self.hispeed_transition = None;
        self.lift = session.lift;
        self.note_retention = session.note_retention;
        self.missed_note_fall = session.missed_note_fall;
        self.hide_auto_scratch_notes = session.hide_auto_scratch_notes;
        self.constant_enabled = session.constant_enabled;
        self.constant_fade_ms = session.constant_fade_ms;
        self.target_green_number = session.target_green_number;
        self.practice_source_hidden_notes.clone_from(&session.practice_source_hidden_notes);
        self.replay_presses =
            session.replay_player.as_ref().and_then(|player| player.display_presses.clone());
        self.visual_offset_us = session.offsets.visual_offset_us;
        self.published_time = time;
        self.duration_lane_cover = if session.lane_cover_visible {
            crate::config::play::clamp_lane_cover_for_lift(session.lane_cover, session.lift)
        } else {
            0.0
        };
        self.playback_rate_percent = session.audio_clock.playback_rate_percent();
        self.chart_miss_text = ChartMissTextClock::from_session(session);
        self.lane_scratch_angle_delta_ms = session.lane_scratch_angle_delta_ms;
        self.scratch_motion = session.scratch_motion;
        self.skin_timers = PlaySkinTimers::from_session(session);
    }

    /// Turntables use the Play scene clock, including the negative chart-time READY countdown.
    /// Keep the producer's input phase; only the idle rotation advances at render time.
    pub(crate) fn apply_play_elapsed_time(
        &self,
        snapshot: &mut RenderSnapshot,
        play_elapsed_time: TimeUs,
    ) {
        snapshot.play_elapsed_time = play_elapsed_time;
        snapshot.scratch_motion = Some((play_elapsed_time, self.scratch_motion));
        self.skin_timers.apply(snapshot);
        set_scratch_angle_offsets(
            &mut snapshot.skin_offsets,
            self.chart.layout_key_mode(),
            play_elapsed_time,
            &self.lane_scratch_angle_delta_ms,
        );
    }

    pub(crate) fn set_hispeed_transition(&mut self, transition: HispeedTransition) {
        self.hispeed_transition = Some(transition);
    }

    pub(crate) fn project(
        &self,
        snapshot: &mut RenderSnapshot,
        now: TimeUs,
        clock: &mut ProjectionClock,
    ) {
        self.project_at(snapshot, now, clock, Instant::now());
    }

    pub(crate) fn project_at(
        &self,
        snapshot: &mut RenderSnapshot,
        now: TimeUs,
        clock: &mut ProjectionClock,
        rendered_at: Instant,
    ) {
        let (chart_now, lane_now) =
            clock.advance(now.max(self.published_time), self.visual_offset_us);
        snapshot.time = chart_now;
        snapshot.play_elapsed_time = TimeUs(chart_now.0.max(0));
        self.skin_timers.apply(snapshot);
        refresh_chart_skin_timers(
            snapshot,
            &self.timing_map,
            &self.chart.bar_lines,
            self.cache.end_of_note_time,
        );
        let view = PlayfieldView {
            opponent_layout: None,
            chart: &self.chart,
            timing_map: &self.timing_map,
            judge: PlayfieldJudgeView {
                hln_bodies: Cow::Borrowed(&self.hln_bodies),
                lanes: &self.lanes,
                judged_notes: &self.judged_notes,
                window_set: self.window_set,
            },
            lane_hcn_timer: &self.lane_hcn_timer,
            hispeed: self
                .hispeed_transition
                .map_or(self.hispeed, |transition| transition.value_at(rendered_at)),
            lift: self.lift,
            note_retention: self.note_retention,
            missed_note_fall: self.missed_note_fall,
            hide_auto_scratch_notes: self.hide_auto_scratch_notes,
            constant_enabled: self.constant_enabled,
            constant_fade_ms: self.constant_fade_ms,
            target_green_number: self.target_green_number,
            practice_source_hidden_notes: self.practice_source_hidden_notes.as_deref(),
            replay_presses: self.replay_presses.as_deref().unwrap_or_default(),
        };
        for notes in snapshot.visible_notes.iter_mut() {
            notes.clear();
        }
        for mines in snapshot.visible_mines.iter_mut() {
            mines.clear();
        }
        for potions in snapshot.visible_potions.iter_mut() {
            potions.clear();
        }
        snapshot.visible_free_zones.clear();
        snapshot.visible_long_notes.clear();
        snapshot.bar_lines.clear();
        snapshot.bpm_lines.clear();
        snapshot.stop_lines.clear();
        snapshot.time_lines.clear();
        apply_chart_text(snapshot, &self.chart, chart_now, self.chart_miss_text);
        snapshot.now_bpm = self.timing_map.bpm_at_time(lane_now);
        snapshot.playback_rate_percent = Some(self.playback_rate_percent);
        snapshot.bpm_change_preview =
            bpm_change_preview(&self.cache.bpm_changes, lane_now, self.playback_rate_percent);
        let position =
            ScrollPosition::new(&self.chart, &self.timing_map, lane_now, self.constant_enabled);
        let multiplier = position.multiplier(&self.cache.scroll_integral);
        snapshot.note_display_duration_ms = display_duration_ms_for_bpm_hispeed(
            effective_bpm_for_playback_rate(snapshot.now_bpm, self.playback_rate_percent) as f32,
            self.hispeed,
            self.duration_lane_cover,
            self.lift,
            multiplier,
        )
        .round()
        .clamp(0.0, i32::MAX as f32) as i32;
        snapshot.adjusted_cover_progress = compute_adjusted_cover_progress(
            snapshot.hidden_enabled,
            snapshot.lane_cover,
            self.lift,
            snapshot.hsfix_index,
            snapshot.now_bpm,
            self.cache.max_bpm,
            self.chart.metadata.initial_bpm,
        );
        snapshot.adjusted_rate = compute_adjusted_rate(
            snapshot.hidden_enabled,
            snapshot.lanecover_enabled,
            snapshot.hsfix_index,
            snapshot.now_bpm,
            self.cache.max_bpm,
            self.chart.metadata.initial_bpm,
        );
        snapshot.adjusted_rate_adot =
            snapshot.adjusted_rate.map(|rate| (rate * 100.0).floor() as i32);
        super::build::visible::populate_visible_playfield(
            snapshot,
            &view,
            chart_now,
            &self.cache,
            position,
        );
        if let Some(opponent) = &self.opponent {
            let mode = self.chart.layout_key_mode();
            for lane in mode.active_lanes().iter().filter(|&&lane| mode.is_second_player(lane)) {
                snapshot.visible_notes[lane.index()].clear();
                snapshot.visible_mines[lane.index()].clear();
                snapshot.visible_potions[lane.index()].clear();
            }
            snapshot.visible_long_notes.retain(|note| !mode.is_second_player(note.lane));
            snapshot.visible_free_zones.retain(|zone| !mode.is_second_player(zone.lane));
            let opponent_view = PlayfieldView {
                opponent_layout: Some(mode),
                hide_auto_scratch_notes: false,
                // 相手の譜面は練習範囲外のノートを除いてあり、自分の ID 集合は使わない。
                practice_source_hidden_notes: None,
                replay_presses: &[],
                chart: &opponent.chart,
                timing_map: &opponent.timing_map,
                judge: PlayfieldJudgeView {
                    hln_bodies: Cow::Borrowed(&opponent.hln_bodies),
                    lanes: &opponent.lanes,
                    judged_notes: &opponent.judged_notes,
                    window_set: opponent.window_set,
                },
                lane_hcn_timer: &opponent.lane_hcn_timer,
                ..view
            };
            super::build::visible::populate_visible_playfield(
                snapshot,
                &opponent_view,
                chart_now,
                &opponent.cache,
                ScrollPosition::new(
                    &opponent.chart,
                    &opponent.timing_map,
                    lane_now,
                    self.constant_enabled,
                ),
            );
        }
    }
}

struct OpponentProjection {
    chart: Arc<PlayableChart>,
    timing_map: TimingMap,
    cache: PlayRenderSnapshotCache,
    judged_notes: HashMap<NoteId, Judge>,
    hln_bodies: Vec<HlnBodyVisualState>,
    lanes: [LaneJudgeState; LANE_COUNT],
    window_set: JudgeWindows,
    lane_hcn_timer: [Option<HcnLaneTimer>; LANE_COUNT],
}

impl OpponentProjection {
    fn new(opponent: &bmz_gameplay::session::BattleOpponentSession) -> Self {
        let chart = opponent.display_chart();
        Self {
            chart: chart.clone(),
            timing_map: TimingMap::from_chart_timing_events(
                chart.metadata.initial_bpm,
                &chart.timing_events,
            ),
            cache: PlayRenderSnapshotCache::from_chart(chart),
            judged_notes: HashMap::new(),
            hln_bodies: Vec::new(),
            lanes: opponent.judge.core.lanes,
            window_set: opponent.judge.core.window_set,
            lane_hcn_timer: opponent.lane_hcn_timer,
        }
    }
    fn update(&mut self, opponent: &bmz_gameplay::session::BattleOpponentSession) {
        let chart = opponent.display_chart();
        if !Arc::ptr_eq(&self.chart, chart) {
            self.chart = chart.clone();
            self.timing_map = TimingMap::from_chart_timing_events(
                chart.metadata.initial_bpm,
                &chart.timing_events,
            );
            self.cache = PlayRenderSnapshotCache::from_chart(chart);
        }
        self.judged_notes.clone_from(&opponent.judge.core.judged_notes);
        self.hln_bodies.clear();
        self.hln_bodies.extend(opponent.judge.hln_body_visuals());
        self.lanes = opponent.judge.core.lanes;
        self.window_set = opponent.judge.core.window_set;
        self.lane_hcn_timer = opponent.lane_hcn_timer;
        if let Some(section) = opponent.practice_section() {
            // The cut chart has different pair indices from the replay judge.
            use bmz_gameplay::session::HoldTimerSource;
            self.hln_bodies.retain_mut(|body| {
                let id = opponent.chart.long_notes[body.pair_index].start_note_id;
                let Some(index) = section.pair_index(id) else { return false };
                body.pair_index = index;
                true
            });
            for &key in chart.layout_key_mode().active_lanes() {
                let lane = &mut self.lanes[key.index()];
                lane.next_note_index = section.lane_cursor(key, lane.next_note_index);
                lane.next_mine_index = section.lane_cursor(key, lane.next_mine_index);
                lane.active_long = lane.active_long.and_then(|mut active| {
                    active.pair_index = section.pair_index(active.start_note_id)?;
                    Some(active)
                });
                let timer = &mut self.lane_hcn_timer[key.index()];
                *timer = timer.filter(|timer| {
                    let (HoldTimerSource::Hcn(id) | HoldTimerSource::Hln(id)) = timer.source;
                    section.pair_index(id).is_some()
                });
            }
        }
    }
}

impl PlayfieldView<'_> {
    pub(super) fn output_lane(&self, lane: Lane) -> Lane {
        self.opponent_layout.map_or(lane, |mode| mode.flipped_lane(lane))
    }
}

/// Consumer-local clock, reset by constructing a new client for seek/retry.
/// Auto adjustment may change the visual offset; clamp only the projection,
/// never the gameplay clock or the saved offset.
#[derive(Default)]
pub(crate) struct ProjectionClock {
    chart: Option<TimeUs>,
    lane: Option<TimeUs>,
}

impl ProjectionClock {
    fn advance(&mut self, now: TimeUs, offset: i64) -> (TimeUs, TimeUs) {
        let chart = self.chart.map_or(now, |previous| previous.max(now));
        let lane = TimeUs(chart.0.saturating_add(offset));
        let lane = self.lane.map_or(lane, |previous| previous.max(lane));
        self.chart = Some(chart);
        self.lane = Some(lane);
        (chart, lane)
    }
}

#[cfg(test)]
mod tests;
