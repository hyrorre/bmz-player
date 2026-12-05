//! LEGACY 判定が通常プレイの更新時刻に依存せず、リプレイと同じ結果になることの回帰テスト。
use std::sync::Arc;
use std::sync::Mutex;

use bmz_core::input::{InputKind, ScratchDirection};
use bmz_core::lane::{KeyMode, Lane};
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;

use super::*;
use crate::input::backend::{
    DeviceId, DeviceInputEvent, DeviceTimestamp, InputBackend, PhysicalControl,
};
use crate::input::binding::{BindingEntry, LaneBinding};
use crate::judge::window::judge_windows_for_keymode_and_rule_mode;

/// テストから後で入力を足せる backend。取得時刻は更新した譜面時刻になる。
#[derive(Clone, Default)]
struct SharedBackend(Arc<Mutex<Vec<DeviceInputEvent>>>);

impl SharedBackend {
    fn press(&self) {
        self.push(InputKind::Press);
    }

    fn release(&self) {
        self.push(InputKind::Release);
    }

    fn push(&self, kind: InputKind) {
        self.push_key("Z", kind);
    }

    fn push_key(&self, key: &str, kind: InputKind) {
        self.0.lock().unwrap().push(DeviceInputEvent {
            device: DeviceId(1),
            control: PhysicalControl::KeyboardKey(key.to_string()),
            kind,
            timestamp: DeviceTimestamp::Unknown,
            bounce_policy: Default::default(),
        });
    }
}

impl InputBackend for SharedBackend {
    fn drain_events(&mut self) -> Vec<DeviceInputEvent> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

fn advance_at(session: &mut GameSession, audio: &mut TestAudio, now: i64) -> SessionFrame {
    session.audio_clock.pause_at(TimeUs(now));
    advance_session_frame(session, audio)
}

/// Key1 に 2 つのタップを持つ 7KEY 譜面。
fn two_tap_chart(first: TimeUs, second: TimeUs) -> PlayableChart {
    let mut chart = chart_with_keysound();
    let lane = Lane::Key1.index();
    chart.lane_notes[lane][0].time = first;
    let mut next = chart.lane_notes[lane][0].clone();
    next.id = NoteId(2);
    next.time = second;
    next.sound = Some(SoundId(8));
    chart.lane_notes[lane].push(next);
    chart.total_notes = 2;
    chart.end_time = second;
    chart.metadata.key_mode = KeyMode::K7;
    chart
}

fn legacy_session(chart: PlayableChart) -> GameSession {
    let mut session = session_with_autoplay(chart);
    let windows = judge_windows_for_keymode_and_rule_mode(KeyMode::K7, RuleMode::Legacy);
    session.rule_mode = RuleMode::Legacy;
    session.primary_key_mode = KeyMode::K7;
    session.base_judge_windows = windows;
    session.base_judge_window = windows.note;
    session.judge = JudgeEngine::new_with_window_set(windows, RuleMode::Legacy)
        .with_chart_index(Arc::clone(&session.chart));
    session.autoplay = None;
    session
}

fn legacy_human_session(chart: PlayableChart) -> (GameSession, SharedBackend) {
    legacy_human_session_with(chart, &[("Z", Lane::Key1, None)])
}

/// A LEGACY session played from `keys`: (keyboard key, lane, scratch direction).
fn legacy_human_session_with(
    chart: PlayableChart,
    keys: &[(&str, Lane, Option<ScratchDirection>)],
) -> (GameSession, SharedBackend) {
    let mut session = legacy_session(chart);
    let backend = SharedBackend::default();
    session.input_system = InputSystem {
        backend: Box::new(backend.clone()),
        translator: Box::new(DefaultInputTranslator {
            binding: LaneBinding {
                entries: keys
                    .iter()
                    .map(|&(key, lane, scratch_direction)| BindingEntry {
                        device: None,
                        control: PhysicalControl::KeyboardKey(key.to_string()),
                        lane,
                        scratch_direction,
                    })
                    .collect(),
            },
        }),
        bounce_filter: Default::default(),
    };
    (session, backend)
}

/// (PGREAT, GREAT, GOOD, BAD, POOR, 空POOR)。
fn judge_counts(session: &GameSession) -> [u32; 6] {
    let judges = &session.score.judges;
    [
        judges.fast_pgreat + judges.slow_pgreat,
        judges.fast_great + judges.slow_great,
        judges.fast_good + judges.slow_good,
        judges.fast_bad + judges.slow_bad,
        judges.fast_poor + judges.slow_poor,
        judges.fast_empty_poor + judges.slow_empty_poor,
    ]
}

#[test]
fn legacy_frame_polls_lower_lane_miss_before_higher_lane_hit() {
    let mut chart = two_tap_chart(TimeUs(1_000_000), TimeUs(1_201_100));
    let mut second = chart.lane_notes[Lane::Key1.index()].pop().unwrap();
    second.lane = Lane::Key2;
    chart.lane_notes[Lane::Key2.index()].push(second);
    let mut session = legacy_session(chart);
    session.replay_player = Some(ReplayPlayer {
        events: vec![ReplayEvent {
            applied_after: None,
            lane: Lane::Key2,
            kind: InputKind::Press,
            time: TimeUs(1_201_500),
            device_kind: Default::default(),
            scratch_direction: None,
        }],
        ..Default::default()
    });
    let frame = advance_at(&mut session, &mut TestAudio::default(), 1_202_000);
    assert_eq!(
        frame.judgements.iter().map(|e| e.judge).collect::<Vec<_>>(),
        vec![Judge::Poor, Judge::PGreat]
    );
    assert_eq!(session.score.ex_score(), 2);
}

#[test]
fn legacy_new_input_after_a_poll_in_the_same_millisecond_is_not_lost() {
    let (mut human, keys) =
        legacy_human_session(two_tap_chart(TimeUs(1_000_000), TimeUs(1_201_100)));
    let mut audio = TestAudio::default();
    advance_at(&mut human, &mut audio, 1_201_100);
    assert_eq!(judge_counts(&human), [0, 0, 0, 0, 1, 0]);
    keys.press();
    advance_at(&mut human, &mut audio, 1_201_500);
    assert_eq!(judge_counts(&human), [1, 0, 0, 0, 1, 0]);
}

/// LR2 polls integer-ms ticks. An expired head consumes the lane's press;
/// it cannot also hit the next note during that invocation.
#[test]
fn legacy_human_press_after_the_head_expired_matches_the_replay() {
    // A=1000ms は BAD 窓 200ms を過ぎた 1201.5ms で見逃し。
    // B=1201.1ms は同じ押下で PGREAT (±18ms 以内)。
    let first = TimeUs(1_000_000);
    let second = TimeUs(1_201_100);
    let press = 1_201_500;
    let release = press + 1_000;

    let (mut human, keys) = legacy_human_session(two_tap_chart(first, second));
    let mut audio = TestAudio::default();
    // 直前の更新では A はまだ期限切れではない (1000ms + 200ms = 1200ms)。
    advance_at(&mut human, &mut audio, 1_200_000);
    keys.press();
    advance_at(&mut human, &mut audio, press);
    keys.release();
    advance_at(&mut human, &mut audio, release);

    assert_eq!(judge_counts(&human), [0, 0, 0, 0, 1, 0]);

    let mut replay = legacy_session(two_tap_chart(first, second));
    replay.replay_player = Some(ReplayPlayer {
        events: vec![
            ReplayEvent {
                applied_after: None,
                lane: Lane::Key1,
                kind: InputKind::Press,
                time: TimeUs(press),
                device_kind: Default::default(),
                scratch_direction: None,
            },
            ReplayEvent {
                applied_after: None,
                lane: Lane::Key1,
                kind: InputKind::Release,
                time: TimeUs(release),
                device_kind: Default::default(),
                scratch_direction: None,
            },
        ],
        ..Default::default()
    });
    replay.replay_judge_rate_percent = 100;
    advance_at(&mut replay, &mut audio, release);

    assert_eq!(judge_counts(&replay), judge_counts(&human));
}

/// Key2 に押されないノート、Key1 に押すノートを持つ 7KEY 譜面。
fn missed_and_pressed_chart(missed: TimeUs, pressed: TimeUs) -> PlayableChart {
    let mut chart = chart_with_keysound();
    let base = chart.lane_notes[Lane::Key1.index()][0].clone();
    chart.lane_notes = std::array::from_fn(|_| Vec::new());
    chart.lane_notes[Lane::Key2.index()].push(NoteEvent {
        lane: Lane::Key2,
        time: missed,
        ..base.clone()
    });
    chart.lane_notes[Lane::Key1.index()].push(NoteEvent {
        id: NoteId(2),
        lane: Lane::Key1,
        time: pressed,
        sound: Some(SoundId(8)),
        ..base
    });
    chart.total_notes = 2;
    chart.end_time = pressed;
    chart.metadata.key_mode = KeyMode::K7;
    chart
}

/// LR2 polls every lane before checking failure. A Key1 hit and a Key2
/// miss in the same integer-ms poll are both scored before HAZARD closes.
#[test]
fn legacy_hazard_checks_failure_after_the_lane_poll_in_live_play_and_replay() {
    let missed = TimeUs(1_000_000);
    let pressed = TimeUs(1_201_100);
    let press = 1_201_500;
    let release = press + 1_000;

    let (mut human, keys) = legacy_human_session(missed_and_pressed_chart(missed, pressed));
    let total_notes = human.chart.total_notes;
    human.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hazard, 160.0, total_notes);
    let mut audio = TestAudio::default();
    // 直前の更新では Key2 のノートはまだ期限切れではない (1000ms + 200ms)。
    advance_at(&mut human, &mut audio, 1_200_000);
    keys.press();
    advance_at(&mut human, &mut audio, press);
    assert_eq!(judge_counts(&human), [1, 0, 0, 0, 1, 0]);
    assert_eq!(human.score.ex_score(), 2);
    assert_eq!(human.state, PlayState::Failed);

    let mut replay = legacy_session(missed_and_pressed_chart(missed, pressed));
    let total_notes = replay.chart.total_notes;
    replay.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hazard, 160.0, total_notes);
    replay.replay_player = Some(ReplayPlayer {
        events: vec![
            ReplayEvent {
                applied_after: None,
                lane: Lane::Key1,
                kind: InputKind::Press,
                time: TimeUs(press),
                device_kind: Default::default(),
                scratch_direction: None,
            },
            ReplayEvent {
                applied_after: None,
                lane: Lane::Key1,
                kind: InputKind::Release,
                time: TimeUs(release),
                device_kind: Default::default(),
                scratch_direction: None,
            },
        ],
        ..Default::default()
    });
    replay.replay_judge_rate_percent = 100;
    advance_at(&mut replay, &mut audio, release);

    assert_eq!(judge_counts(&replay), judge_counts(&human));
    assert_eq!(replay.state, human.state);
}

#[test]
fn legacy_hazard_keeps_the_same_press_bad_chain_in_live_play_and_replay() {
    let chart = two_tap_chart(TimeUs(1_000_000), TimeUs(1_150_000));
    let (mut human, keys) = legacy_human_session(chart.clone());
    human.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hazard, 160.0, 2);
    let mut audio = TestAudio::default();
    advance_at(&mut human, &mut audio, 1_000_000);
    keys.press();
    advance_at(&mut human, &mut audio, 1_150_000);
    assert_eq!(judge_counts(&human), [1, 0, 0, 1, 0, 0]);
    assert_eq!(human.score.ex_score(), 2);
    assert_eq!(human.state, PlayState::Failed);

    let mut replay = legacy_session(chart);
    replay.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hazard, 160.0, 2);
    replay.replay_player = Some(ReplayPlayer {
        events: vec![ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(1_150_000),
            device_kind: Default::default(),
            scratch_direction: None,
        }],
        ..Default::default()
    });
    replay.replay_judge_rate_percent = 100;
    advance_at(&mut replay, &mut audio, 1_200_000);
    assert_eq!(judge_counts(&replay), judge_counts(&human));
    assert_eq!(replay.score.ex_score(), human.score.ex_score());
    assert_eq!(replay.state, human.state);
}

fn legacy_hln_chart() -> PlayableChart {
    let mut chart = chart_with_hcn_long_note();
    chart.long_notes[0].mode = Some(LongNoteMode::Hln);
    chart
}

/// HLN 始点は LEGACY の汎用見逃し (GOOD 幅) では確定せず、`advance_hln()` の
/// `bad_slow_us + 1µs` での保持状態初期化に任せる。
#[test]
fn legacy_hln_head_is_settled_by_advance_hln_at_bad_slow_plus_one() {
    let mut session = legacy_session(legacy_hln_chart());
    session.state = PlayState::Playing;
    session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, 2);

    // GOOD 幅 (100ms) を過ぎただけでは汎用見逃しは始点を確定しない。
    process_misses(&mut session, TimeUs(101_000));
    assert_eq!(judge_counts(&session)[4], 0);

    // bad_slow_us + 1µs = 200.001ms で advance_hln() が始点を POOR にする。
    process_misses(&mut session, TimeUs(200_001));
    assert_eq!(judge_counts(&session)[4], 1);
}

/// NO GOOD / NO GREAT はタップの GOOD / GREAT 帯を潰すが、LN の始点見逃し
/// 期限と終端早離し許容は残っている帯の最大幅を使う。
#[test]
fn legacy_no_good_and_no_great_keep_the_long_note_margin() {
    fn run(rates: [u16; 3], head: i64) -> [u32; 6] {
        let (mut session, keys) =
            legacy_human_session(ln_chart_with_start_sound_and_end_sound(None));
        session.judge.window_rates.keys = rates;
        let mut audio = TestAudio::default();
        advance_at(&mut session, &mut audio, 0);
        keys.press();
        advance_at(&mut session, &mut audio, head);
        keys.release();
        advance_at(&mut session, &mut audio, 990_000);
        judge_counts(&session)
    }

    // NO GOOD: GREAT 幅 40ms が残るので、+30ms の始点と -10ms の終端は GREAT。
    assert_eq!(run([100, 100, 0], 30_000), [0, 1, 0, 0, 0, 0]);
    // NO GREAT: PGREAT 幅 18ms が残るので、+10ms / -10ms は PGREAT。
    assert_eq!(run([100, 0, 0], 10_000), [1, 0, 0, 0, 0, 0]);
}

fn replay_event(
    lane: Lane,
    kind: InputKind,
    ms: i64,
    direction: Option<ScratchDirection>,
) -> ReplayEvent {
    ReplayEvent {
        applied_after: None,
        lane,
        kind,
        time: TimeUs(ms * 1_000),
        device_kind: Default::default(),
        scratch_direction: direction,
    }
}

fn legacy_replay_session(chart: PlayableChart, events: Vec<ReplayEvent>) -> GameSession {
    let mut session = legacy_session(chart);
    session.replay_player = Some(ReplayPlayer { events, ..Default::default() });
    session.replay_judge_rate_percent = 100;
    session
}

/// Standard LN at 1000–2000 ms on `lane`.
fn legacy_ln_chart(lane: Lane) -> PlayableChart {
    let mut chart = chart_with_hcn_long_note();
    chart.metadata.long_note_mode = LongNoteMode::Ln;
    chart.metadata.key_mode = KeyMode::K7;
    let mut notes = std::mem::take(&mut chart.lane_notes[Lane::Key1.index()]);
    for note in &mut notes {
        note.lane = lane;
        note.time = TimeUs(note.time.0 + 1_000_000);
    }
    chart.lane_notes[lane.index()] = notes;
    let pair = &mut chart.long_notes[0];
    pair.mode = Some(LongNoteMode::Ln);
    pair.lane = lane;
    pair.start_time = TimeUs(1_000_000);
    pair.end_time = TimeUs(2_000_000);
    chart.total_notes = 1;
    chart.end_time = TimeUs(2_000_000);
    chart
}

/// OpenLR2 merges both scratch directions into one key: releasing the first
/// direction while the second is held keeps the LN alive.
#[test]
fn legacy_scratch_release_while_the_other_direction_is_held_keeps_the_ln() {
    let up = Some(ScratchDirection::Up);
    let down = Some(ScratchDirection::Down);
    let mut session = legacy_replay_session(
        legacy_ln_chart(Lane::Scratch),
        vec![
            replay_event(Lane::Scratch, InputKind::Press, 1_000, up),
            replay_event(Lane::Scratch, InputKind::Press, 1_010, down),
            replay_event(Lane::Scratch, InputKind::Release, 1_100, up),
            replay_event(Lane::Scratch, InputKind::Release, 2_100, down),
        ],
    );
    advance_at(&mut session, &mut TestAudio::default(), 2_200_000);
    assert_eq!(judge_counts(&session), [1, 0, 0, 0, 0, 0]);
}

#[test]
fn legacy_scratch_release_of_the_last_direction_is_still_an_early_release() {
    let up = Some(ScratchDirection::Up);
    let mut session = legacy_replay_session(
        legacy_ln_chart(Lane::Scratch),
        vec![
            replay_event(Lane::Scratch, InputKind::Press, 1_000, up),
            replay_event(Lane::Scratch, InputKind::Release, 1_100, up),
        ],
    );
    advance_at(&mut session, &mut TestAudio::default(), 2_200_000);
    assert_eq!(judge_counts(&session), [0, 0, 0, 1, 0, 0]);
}

/// Mine at 1000 ms (damage 10) and a tap at 2000 ms on Key1.
fn legacy_mine_chart() -> PlayableChart {
    let mut chart = chart_with_mine(TimeUs(1_000_000), 10.0);
    let mut tap = chart_with_keysound().lane_notes[Lane::Key1.index()][0].clone();
    tap.time = TimeUs(2_000_000);
    chart.lane_notes[Lane::Key1.index()].push(tap);
    chart.total_notes = 1;
    chart.end_time = TimeUs(2_000_000);
    chart.metadata.key_mode = KeyMode::K7;
    chart
}

/// `ApplyJudgeMine` counts a hit mine as POOR (BP) without breaking the
/// combo, and subtracts the damage from the gauge.
#[test]
fn legacy_mine_hit_counts_as_poor_and_takes_the_gauge_damage() {
    let mut session = legacy_replay_session(
        legacy_mine_chart(),
        vec![
            replay_event(Lane::Key1, InputKind::Press, 990, None),
            replay_event(Lane::Key1, InputKind::Release, 995, None),
            replay_event(Lane::Key1, InputKind::Press, 2_000, None),
            replay_event(Lane::Key1, InputKind::Release, 2_010, None),
        ],
    );
    session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, 1);
    let before = session.gauge.current().value;
    let mut audio = TestAudio::default();
    advance_at(&mut session, &mut audio, 1_500_000);
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 1, 0]);
    assert_eq!(session.score.bp(), 1);
    // OpenLR2 keeps a mine out of the combo breaks (extendedStats.cb).
    assert_eq!(session.score.cb(), 0);
    assert!((before - session.gauge.current().value - 10.0).abs() < 1e-4);

    advance_at(&mut session, &mut audio, 2_100_000);
    assert_eq!(judge_counts(&session), [1, 0, 0, 0, 1, 0]);
    assert_eq!(session.score.combo, 1, "the mine did not break the combo");
    assert_eq!(session.score.past_notes, 1);
}

#[test]
fn legacy_key_held_across_a_mine_is_hit_once() {
    let mut session = legacy_replay_session(
        legacy_mine_chart(),
        vec![
            replay_event(Lane::Key1, InputKind::Press, 500, None),
            replay_event(Lane::Key1, InputKind::Release, 1_500, None),
        ],
    );
    session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, 1);
    advance_at(&mut session, &mut TestAudio::default(), 1_600_000);
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 1, 0]);
    assert!((session.gauge.current().value - 90.0).abs() < 1e-4);
}

/// A press after the poll of its own millisecond is polled again at that
/// millisecond. The replay records the boundary, so it judges the same way.
#[test]
fn legacy_same_millisecond_input_after_a_poll_replays_the_same_judgements() {
    let chart = two_tap_chart(TimeUs(1_000_000), TimeUs(1_201_100));
    let (mut human, keys) = legacy_human_session(chart.clone());
    let mut audio = TestAudio::default();
    advance_at(&mut human, &mut audio, 1_201_100);
    keys.press();
    advance_at(&mut human, &mut audio, 1_201_500);
    keys.release();
    advance_at(&mut human, &mut audio, 1_210_000);
    assert_eq!(judge_counts(&human), [1, 0, 0, 0, 1, 0]);
    let recorded = human.replay_recorder.events.clone();
    assert!(recorded[0].applied_after.is_some(), "{recorded:?}");

    let mut replay = legacy_replay_session(chart, recorded);
    advance_at(&mut replay, &mut TestAudio::default(), 1_210_000);
    assert_eq!(judge_counts(&replay), judge_counts(&human));
}

/// Releasing the direction that started a scratch LN while the other is held,
/// then the other: the merged key is released at the second one, early.
#[test]
fn legacy_scratch_release_of_the_other_direction_ends_the_ln_early() {
    let up = Some(ScratchDirection::Up);
    let down = Some(ScratchDirection::Down);
    let mut session = legacy_replay_session(
        legacy_ln_chart(Lane::Scratch),
        vec![
            replay_event(Lane::Scratch, InputKind::Press, 1_000, up),
            replay_event(Lane::Scratch, InputKind::Press, 1_010, down),
            replay_event(Lane::Scratch, InputKind::Release, 1_100, up),
            replay_event(Lane::Scratch, InputKind::Release, 1_500, down),
        ],
    );
    advance_at(&mut session, &mut TestAudio::default(), 2_200_000);
    assert_eq!(judge_counts(&session), [0, 0, 0, 1, 0, 0]);
}

/// In one poll a new press of either direction wins over a release, so
/// switching directions in the same millisecond keeps the LN. The press
/// re-evaluates the held head as OpenLR2's `ProcLongnote` does; 500 ms after
/// it, that is an EMPTY POOR, and the LN is scored at its end.
#[test]
fn legacy_scratch_release_and_press_in_one_poll_is_a_press() {
    let up = Some(ScratchDirection::Up);
    let down = Some(ScratchDirection::Down);
    let mut session = legacy_replay_session(
        legacy_ln_chart(Lane::Scratch),
        vec![
            replay_event(Lane::Scratch, InputKind::Press, 1_000, up),
            replay_event(Lane::Scratch, InputKind::Release, 1_500, up),
            replay_event(Lane::Scratch, InputKind::Press, 1_500, down),
            replay_event(Lane::Scratch, InputKind::Release, 2_100, down),
        ],
    );
    advance_at(&mut session, &mut TestAudio::default(), 2_200_000);
    assert_eq!(judge_counts(&session), [1, 0, 0, 0, 0, 1]);
}

/// A lane of only mines judges its free slots, which can reach LR2's note
/// count. The later single note is never judged then, and the song still ends.
#[test]
fn legacy_session_ends_when_the_note_count_leaves_a_note_unjudged() {
    let mut chart = two_tap_chart(TimeUs(2_000_000), TimeUs(4_000_000));
    let notes = &mut chart.lane_notes[Lane::Key1.index()];
    let mut tap = notes.pop().unwrap();
    notes[0].kind = NoteKind::Mine;
    notes[0].damage = Some(10.0);
    tap.lane = Lane::Key2;
    chart.lane_notes[Lane::Key2.index()].push(tap);
    chart.total_notes = 1;
    let mut session = legacy_replay_session(chart, Vec::new());
    let mut audio = TestAudio::default();
    for ms in (0..=12_000).step_by(100) {
        advance_at(&mut session, &mut audio, ms * 1_000);
    }
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 1, 0]);
    assert_eq!(session.state, PlayState::Finished);
}

/// Replays `recorded` with an update at each of `updates` (µs).
fn replay_counts_with_updates(
    chart: PlayableChart,
    recorded: Vec<ReplayEvent>,
    updates: &[i64],
) -> [u32; 6] {
    let mut replay = legacy_replay_session(chart, recorded);
    let mut audio = TestAudio::default();
    for &now in updates {
        advance_at(&mut replay, &mut audio, now);
    }
    judge_counts(&replay)
}

/// The replay polls a millisecond only once all its recorded edges are due,
/// so an update inside the millisecond of a recorded press changes nothing.
#[test]
fn legacy_replay_split_inside_the_millisecond_of_a_press_judges_the_same() {
    let chart = two_tap_chart(TimeUs(1_000_000), TimeUs(1_201_100));
    let (mut human, keys) = legacy_human_session(chart.clone());
    let mut audio = TestAudio::default();
    advance_at(&mut human, &mut audio, 1_200_000);
    keys.press();
    advance_at(&mut human, &mut audio, 1_201_500);
    keys.release();
    advance_at(&mut human, &mut audio, 1_500_000);
    // The press at 1201 ms consumes the passed first note; the second passes.
    assert_eq!(judge_counts(&human), [0, 0, 0, 0, 2, 0]);
    let recorded = human.replay_recorder.events.clone();
    assert_eq!(recorded[0].applied_after, None, "{recorded:?}");

    for updates in [
        &[1_500_000][..],
        &[1_201_100, 1_201_600, 1_500_000],
        &[1_200_000, 1_201_000, 1_201_499, 1_201_500, 1_201_999, 1_202_000, 1_500_000],
    ] {
        assert_eq!(
            replay_counts_with_updates(chart.clone(), recorded.clone(), updates),
            judge_counts(&human),
            "{updates:?}"
        );
    }
}

/// Two updates after the poll of one millisecond are two more polls of it.
/// The replay keeps them apart, so a release and a press of the other
/// scratch direction are not merged into one poll.
#[test]
fn legacy_replay_keeps_each_repoll_of_a_millisecond_apart() {
    let chart = legacy_ln_chart(Lane::Scratch);
    let (mut human, keys) = legacy_human_session_with(
        chart.clone(),
        &[
            ("A", Lane::Scratch, Some(ScratchDirection::Up)),
            ("S", Lane::Scratch, Some(ScratchDirection::Down)),
        ],
    );
    let mut audio = TestAudio::default();
    advance_at(&mut human, &mut audio, 999_000);
    keys.push_key("A", InputKind::Press);
    advance_at(&mut human, &mut audio, 1_000_000);
    advance_at(&mut human, &mut audio, 1_500_000);
    keys.push_key("A", InputKind::Release);
    advance_at(&mut human, &mut audio, 1_500_100);
    keys.push_key("S", InputKind::Press);
    advance_at(&mut human, &mut audio, 1_500_500);
    keys.push_key("S", InputKind::Release);
    advance_at(&mut human, &mut audio, 2_200_000);
    // The release is a poll of its own: an early release, BAD.
    assert_eq!(judge_counts(&human), [0, 0, 0, 1, 0, 0]);
    let recorded = human.replay_recorder.events.clone();
    assert_ne!(recorded[1].applied_after, recorded[2].applied_after, "{recorded:?}");

    for updates in [&[2_200_000][..], &[1_500_000, 1_500_300, 1_500_999, 2_200_000]] {
        assert_eq!(
            replay_counts_with_updates(chart.clone(), recorded.clone(), updates),
            judge_counts(&human),
            "{updates:?}"
        );
    }
}

/// A manually stopped replay records the last millisecond it scored. The
/// replay polls that millisecond at the recorded end, though its end is not due.
#[test]
fn legacy_stopped_replay_polls_the_last_scored_millisecond() {
    let chart = two_tap_chart(TimeUs(1_000_000), TimeUs(3_000_000));
    let (mut human, keys) = legacy_human_session(chart.clone());
    let mut audio = TestAudio::default();
    advance_at(&mut human, &mut audio, 999_000);
    keys.press();
    advance_at(&mut human, &mut audio, 1_000_000);
    advance_at(&mut human, &mut audio, 1_000_500);
    assert!(human.request_manual_stop());
    advance_at(&mut human, &mut audio, 1_000_500);
    assert_eq!(judge_counts(&human), [1, 0, 0, 0, 0, 0]);
    let scored_through = human.replay_stop_scored_through();
    assert_eq!(scored_through, Some(TimeUs(1_000_000)));

    for updates in [&[5_000_000][..], &[1_000_000, 1_000_500, 5_000_000]] {
        let mut replay = legacy_replay_session(chart.clone(), human.replay_recorder.events.clone());
        if let Some(player) = &mut replay.replay_player {
            player.kaleid = Some(bmz_chart::kaleid::KaleidPlayEvidence {
                reference_total: 2,
                actual_total: 2,
                scored_through,
                ended_at: TimeUs(1_000_500),
                manually_stopped: true,
                ..Default::default()
            });
        }
        let mut audio = TestAudio::default();
        for &now in updates {
            advance_at(&mut replay, &mut audio, now);
        }
        assert_eq!(judge_counts(&replay), judge_counts(&human), "{updates:?}");
        assert_eq!(replay.state, PlayState::Failed, "{updates:?}");
    }
}

/// A negative input offset holds the scoring time at the last processed
/// millisecond over several updates. Each of them is still a poll of its own.
#[test]
fn legacy_repolls_at_a_held_scoring_time_keep_their_own_boundaries() {
    let mut chart = legacy_ln_chart(Lane::Scratch);
    let mut tap = two_tap_chart(TimeUs(1_500_000), TimeUs(9_000_000)).lane_notes
        [Lane::Key1.index()]
    .remove(0);
    tap.id = NoteId(100);
    chart.lane_notes[Lane::Key1.index()].push(tap);
    chart.total_notes = 2;
    let (mut human, keys) = legacy_human_session_with(
        chart.clone(),
        &[
            ("Z", Lane::Key1, None),
            ("A", Lane::Scratch, Some(ScratchDirection::Up)),
            ("S", Lane::Scratch, Some(ScratchDirection::Down)),
        ],
    );
    human.offsets.input_offset_us = -50_000;
    let mut audio = TestAudio::default();
    advance_at(&mut human, &mut audio, 1_049_000);
    keys.push_key("A", InputKind::Press);
    advance_at(&mut human, &mut audio, 1_050_000);
    advance_at(&mut human, &mut audio, 1_549_000);
    keys.push_key("Z", InputKind::Press);
    advance_at(&mut human, &mut audio, 1_550_000);
    // The next two updates score at the held 1500 ms.
    keys.push_key("A", InputKind::Release);
    advance_at(&mut human, &mut audio, 1_550_000);
    keys.push_key("S", InputKind::Press);
    advance_at(&mut human, &mut audio, 1_550_000);
    keys.push_key("S", InputKind::Release);
    keys.push_key("Z", InputKind::Release);
    advance_at(&mut human, &mut audio, 2_300_000);
    // Key1 PGREAT; the release is an early release, BAD.
    assert_eq!(judge_counts(&human), [1, 0, 0, 1, 0, 0]);
    let recorded = human.replay_recorder.events.clone();
    let after = |lane, kind, direction| {
        recorded
            .iter()
            .find(|e| e.lane == lane && e.kind == kind && e.scratch_direction == direction)
            .and_then(|e| e.applied_after)
    };
    let release = after(Lane::Scratch, InputKind::Release, Some(ScratchDirection::Up));
    let press = after(Lane::Scratch, InputKind::Press, Some(ScratchDirection::Down));
    assert!(release.is_some() && press.is_some(), "{recorded:?}");
    assert_ne!(release, press, "{recorded:?}");

    for updates in [&[2_300_000][..], &[1_500_000, 1_500_999, 1_501_000, 2_300_000]] {
        assert_eq!(
            replay_counts_with_updates(chart.clone(), recorded.clone(), updates),
            judge_counts(&human),
            "{updates:?}"
        );
    }
}

/// An update that records its boundary at the end of the millisecond is still
/// apart from the next update that repolls it, which gets a boundary of its own.
#[test]
fn legacy_repoll_after_a_boundary_at_the_millisecond_end_keeps_its_own_boundary() {
    let mut chart = legacy_ln_chart(Lane::Scratch);
    let mut tap = two_tap_chart(TimeUs(1_500_000), TimeUs(9_000_000)).lane_notes
        [Lane::Key1.index()]
    .remove(0);
    tap.id = NoteId(100);
    chart.lane_notes[Lane::Key1.index()].push(tap);
    chart.total_notes = 2;
    let (mut human, _keys) = legacy_human_session_with(chart.clone(), &[]);
    human.offsets.input_offset_us = -50_000;
    let scratch = |kind, time, direction| InputEvent {
        lane: Lane::Scratch,
        scratch_direction: Some(direction),
        ..InputEvent { kind, ..human_press(TimeUs(time)) }
    };
    let mut audio = TestAudio::default();
    human.conditional.pending_inputs.extend([
        scratch(InputKind::Press, 1_000_000, ScratchDirection::Up),
        human_press(TimeUs(1_500_000)),
    ]);
    advance_at(&mut human, &mut audio, 1_550_000);
    assert_eq!(human.conditional.processed_time, Some(TimeUs(1_500_000)));
    // Update A scores at 1500.999 ms; update B is held in that millisecond.
    human.conditional.pending_inputs.extend([
        scratch(InputKind::Release, 1_499_000, ScratchDirection::Up),
        human_release(TimeUs(1_500_999)),
    ]);
    advance_at(&mut human, &mut audio, 1_550_999);
    human.conditional.pending_inputs.extend([scratch(
        InputKind::Press,
        1_499_500,
        ScratchDirection::Down,
    )]);
    advance_at(&mut human, &mut audio, 1_551_500);
    human.conditional.pending_inputs.extend([scratch(
        InputKind::Release,
        2_100_000,
        ScratchDirection::Down,
    )]);
    advance_at(&mut human, &mut audio, 2_300_000);
    // Key1 PGREAT; the release in update A is an early release, BAD.
    assert_eq!(judge_counts(&human), [1, 0, 0, 1, 0, 0]);
    let recorded = human.replay_recorder.events.clone();
    let after = |kind, direction| {
        recorded
            .iter()
            .find(|e| e.lane == Lane::Scratch && e.kind == kind && e.scratch_direction == direction)
            .and_then(|e| e.applied_after)
    };
    let release = after(InputKind::Release, Some(ScratchDirection::Up));
    let press = after(InputKind::Press, Some(ScratchDirection::Down));
    assert!(release.is_some() && press.is_some(), "{recorded:?}");
    assert_ne!(release, press, "{recorded:?}");

    for updates in [&[2_300_000][..], &[1_500_000, 1_500_999, 1_501_000, 2_300_000]] {
        assert_eq!(
            replay_counts_with_updates(chart.clone(), recorded.clone(), updates),
            judge_counts(&human),
            "{updates:?}"
        );
    }
}

/// A viewer seek leaves the processed time just before the seek position.
/// The polls stay on integer milliseconds, so an AUTO input taken up to the
/// update's time is polled in that update and the later note is not missed.
#[test]
fn legacy_auto_after_a_viewer_seek_polls_on_integer_milliseconds() {
    let chart = two_tap_chart(TimeUs(1_000_000), TimeUs(2_000_000));
    let mut session = legacy_session(chart);
    session.autoplay = Some(AutoplayController::default());
    prepare_viewer_seek(&mut session, TimeUs(1_000_000));
    let mut audio = TestAudio::default();
    advance_at(&mut session, &mut audio, 1_001_000);
    assert_eq!(session.conditional.processed_time, Some(TimeUs(1_001_000)));
    advance_at(&mut session, &mut audio, 2_000_500);
    advance_at(&mut session, &mut audio, 2_500_000);
    assert_eq!(judge_counts(&session), [2, 0, 0, 0, 0, 0]);
}

/// A human edge on `lane` at `time` µs.
fn edge(lane: Lane, kind: InputKind, time: i64, direction: Option<ScratchDirection>) -> InputEvent {
    InputEvent { lane, kind, scratch_direction: direction, ..human_press(TimeUs(time)) }
}

/// The scratch LN chart with a Key1 tap at 1500 ms.
fn legacy_ln_and_tap_chart() -> PlayableChart {
    let mut chart = legacy_ln_chart(Lane::Scratch);
    let mut tap = two_tap_chart(TimeUs(1_500_000), TimeUs(9_000_000)).lane_notes
        [Lane::Key1.index()]
    .remove(0);
    tap.id = NoteId(100);
    chart.lane_notes[Lane::Key1.index()].push(tap);
    chart.total_notes = 2;
    chart
}

/// Plays `steps` (audio time µs, edges delivered in that update) with a
/// −50 ms input offset and checks that replays split in several ways judge
/// the same. Returns the session and its recorded edges.
fn held_offset_play(steps: &[(i64, Vec<InputEvent>)]) -> (GameSession, Vec<ReplayEvent>) {
    let chart = legacy_ln_and_tap_chart();
    let (mut human, _keys) = legacy_human_session_with(chart.clone(), &[]);
    human.offsets.input_offset_us = -50_000;
    let mut audio = TestAudio::default();
    for (now, edges) in steps {
        human.conditional.pending_inputs.extend(edges.iter().copied());
        advance_at(&mut human, &mut audio, *now);
    }
    let recorded = human.replay_recorder.events.clone();
    let end = steps.last().unwrap().0;
    let mut splits = vec![vec![end], (1_490_000..=1_510_000).step_by(250).chain([end]).collect()];
    splits.push((1_499_000..=1_502_000).step_by(1).chain([end]).collect());
    for updates in splits {
        assert_eq!(
            replay_counts_with_updates(chart.clone(), recorded.clone(), &updates),
            judge_counts(&human),
            "{} updates, {recorded:?}",
            updates.len()
        );
    }
    (human, recorded)
}

/// Three updates that repoll one millisecond are three polls, in their order,
/// and a repoll of the next millisecond counts its boundaries from its start.
#[test]
fn legacy_many_repolls_of_one_millisecond_stay_apart_and_in_order() {
    let up = Some(ScratchDirection::Up);
    let down = Some(ScratchDirection::Down);
    let (human, recorded) = held_offset_play(&[
        (
            1_550_000,
            vec![
                edge(Lane::Scratch, InputKind::Press, 1_000_000, up),
                edge(Lane::Key1, InputKind::Press, 1_500_000, None),
            ],
        ),
        // Each update scores in the held 1500 ms, the first one at its end.
        (1_550_999, vec![edge(Lane::Scratch, InputKind::Press, 1_499_100, down)]),
        (1_551_200, vec![edge(Lane::Scratch, InputKind::Release, 1_499_200, up)]),
        (1_551_400, vec![edge(Lane::Scratch, InputKind::Release, 1_499_300, down)]),
        (1_551_999, vec![edge(Lane::Key1, InputKind::Release, 1_500_999, None)]),
        // The next millisecond is polled, then repolled by a later update.
        (1_552_000, vec![]),
        (1_552_500, vec![edge(Lane::Key1, InputKind::Press, 1_501_100, None)]),
        (1_552_600, vec![edge(Lane::Key1, InputKind::Release, 1_501_200, None)]),
        (2_300_000, vec![]),
    ]);
    let boundaries: Vec<_> = recorded.iter().filter_map(|e| e.applied_after).collect();
    let mut expected = vec![1_500_000, 1_500_001, 1_500_002, 1_500_003];
    // Whether the last two edges are repolls depends on the held scoring time;
    // a repoll of 1501 ms starts over at 1501.000.
    for b in &boundaries[expected.len().min(boundaries.len())..] {
        assert!(b.0 >= 1_501_000 && b.0 < 1_502_000, "{boundaries:?}");
    }
    expected.truncate(boundaries.len());
    assert_eq!(boundaries[..expected.len()].iter().map(|b| b.0).collect::<Vec<_>>(), expected);
    // Up and Down held over each other keep the LN until the last release.
    assert!(judge_counts(&human)[0] >= 1, "{:?}", judge_counts(&human));
}

/// An update that repolls the millisecond holds an edge from an earlier
/// millisecond and one from that millisecond: one poll with one boundary,
/// kept by the replay though it is before the later edge's time.
#[test]
fn legacy_repoll_with_edges_of_two_milliseconds_is_one_poll() {
    let up = Some(ScratchDirection::Up);
    let (_human, recorded) = held_offset_play(&[
        (
            1_550_000,
            vec![
                edge(Lane::Scratch, InputKind::Press, 1_000_000, up),
                edge(Lane::Key1, InputKind::Press, 1_500_000, None),
            ],
        ),
        (
            1_550_999,
            vec![
                edge(Lane::Scratch, InputKind::Release, 1_498_000, up),
                edge(Lane::Key1, InputKind::Release, 1_500_700, None),
            ],
        ),
        (2_300_000, vec![]),
    ]);
    let late: Vec<_> = recorded.iter().filter(|e| e.kind == InputKind::Release).collect();
    assert_eq!(late.len(), 2, "{recorded:?}");
    assert_eq!(late[0].applied_after, late[1].applied_after, "{recorded:?}");
    assert_eq!(late[0].applied_after, Some(TimeUs(1_500_000)), "{recorded:?}");
}

/// AUTO after a seek to the start and to a position inside a millisecond.
#[test]
fn legacy_auto_after_a_seek_to_zero_or_inside_a_millisecond_judges_every_later_note() {
    for seek in [0, 999_999, 1_000_500] {
        let chart = two_tap_chart(TimeUs(1_000_000), TimeUs(2_000_000));
        let mut session = legacy_session(chart);
        session.autoplay = Some(AutoplayController::default());
        prepare_viewer_seek(&mut session, TimeUs(seek));
        let mut audio = TestAudio::default();
        for now in [seek + 300, 1_000_700, 1_999_999, 2_000_001, 2_000_500, 3_000_000] {
            if now >= seek {
                advance_at(&mut session, &mut audio, now);
                if let Some(at) = session.conditional.processed_time {
                    assert_eq!(at.0 % 1_000, 0, "seek {seek}, update {now}");
                }
            }
        }
        // A note before the seek is restored as a PGREAT by the seek prefix.
        assert_eq!(judge_counts(&session), [2, 0, 0, 0, 0, 0], "seek {seek}");
    }
}

/// A human press in the millisecond of the seek position is polled, not lost.
#[test]
fn legacy_human_press_in_the_seek_millisecond_is_polled() {
    let chart = two_tap_chart(TimeUs(1_000_000), TimeUs(3_000_000));
    let mut session = legacy_session(chart);
    prepare_viewer_seek(&mut session, TimeUs(1_000_000));
    session.conditional.pending_inputs.extend([
        edge(Lane::Key1, InputKind::Press, 1_000_400, None),
        edge(Lane::Key1, InputKind::Release, 1_050_000, None),
    ]);
    let mut audio = TestAudio::default();
    advance_at(&mut session, &mut audio, 1_000_600);
    advance_at(&mut session, &mut audio, 1_200_000);
    assert_eq!(judge_counts(&session)[..5], [1, 0, 0, 0, 0]);
}

/// A LEGACY replay seeked to a time inside a millisecond judges the notes
/// after it as the whole replay does.
#[test]
fn legacy_replay_seek_inside_a_millisecond_judges_as_the_whole_replay() {
    let chart = two_tap_chart(TimeUs(1_000_000), TimeUs(2_000_000));
    let (mut human, keys) = legacy_human_session(chart.clone());
    let mut audio = TestAudio::default();
    for (at, press) in
        [(1_000_000, true), (1_100_000, false), (2_010_000, true), (2_100_000, false)]
    {
        if press {
            keys.press();
        } else {
            keys.release();
        }
        advance_at(&mut human, &mut audio, at);
    }
    advance_at(&mut human, &mut audio, 3_000_000);
    let recorded = human.replay_recorder.events.clone();
    let whole = replay_counts_with_updates(chart.clone(), recorded.clone(), &[3_000_000]);
    assert_eq!(whole, judge_counts(&human));
    for seek in [1_500_500, 2_010_000, 2_009_999] {
        let mut replay = legacy_replay_session(chart.clone(), recorded.clone());
        prepare_viewer_seek(&mut replay, TimeUs(seek));
        let mut audio = TestAudio::default();
        for now in [seek + 1, 2_010_400, 2_011_000, 3_000_000] {
            advance_at(&mut replay, &mut audio, now.max(seek));
        }
        assert_eq!(judge_counts(&replay), whole, "seek {seek}");
    }
}

/// A POTION of a plain BMS survives the LEGACY rebuild and recovers the gauge
/// when the key is held across it.
#[test]
fn legacy_potion_of_a_plain_bms_recovers_the_gauge() {
    use bmz_chart::import::BmsRandomSource;
    let body = "#001F1:0A\n#00211:01";
    let mut chart = super::conditional::imported(body);
    let bytes = format!("#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n{body}\n");
    bmz_chart::import::openlr2::apply_from_bytes(
        &mut chart,
        std::path::Path::new("legacy.bms"),
        bytes.as_bytes(),
        &BmsRandomSource::Lr2Seed(1),
        None,
    )
    .unwrap();
    let kinds: Vec<_> = chart.lane_notes[Lane::Key1.index()].iter().map(|n| n.kind).collect();
    assert_eq!(kinds, [NoteKind::Potion, NoteKind::Tap]);
    let mut session = legacy_session(chart);
    session.gauge.set_initial_value(20.0);
    session
        .conditional
        .pending_inputs
        .extend([human_press(TimeUs(1_900_000)), human_release(TimeUs(2_100_000))]);
    let mut audio = TestAudio::default();
    for ms in (0..=3_000).step_by(50) {
        advance_at(&mut session, &mut audio, ms * 1_000);
    }
    assert!(
        (session.gauge.current().value - 30.0).abs() < 1e-6,
        "{}",
        session.gauge.current().value
    );
}

/// A G-BATTLE host whose opponent plays `events` as a LEGACY replay. The host
/// itself has no input and a gauge that never closes the play.
fn legacy_battle_host(
    chart: PlayableChart,
    events: Vec<ReplayEvent>,
    gauge: bmz_core::clear::GaugeType,
) -> GameSession {
    let total_notes = chart.total_notes;
    legacy_battle_host_with(chart, Some(events), GaugeState::new(gauge, 160.0, total_notes))
}

/// A G-BATTLE host whose LEGACY opponent plays `events`, or AUTO without them.
fn legacy_battle_host_with(
    chart: PlayableChart,
    events: Option<Vec<ReplayEvent>>,
    gauge: GaugeState,
) -> GameSession {
    let mut session = legacy_session(chart);
    let windows = session.base_judge_windows;
    let autoplay = events.is_none().then(crate::autoplay::AutoplayController::default);
    session.opponent.independent = Some(BattleOpponentSession {
        conditional: Default::default(),
        chart: Arc::clone(&session.chart),
        key_mode: KeyMode::K7,
        scored_total_notes: session.scored_total_notes,
        judge: JudgeEngine::new_with_window_set(windows, RuleMode::Legacy)
            .with_chart_index(Arc::clone(&session.chart)),
        base_judge_windows: windows,
        rule_mode: RuleMode::Legacy,
        score: ScoreState::default(),
        gauge,
        replay_player: events.map(|events| ReplayPlayer { events, ..Default::default() }),
        replay_judge_rate_percent: 100,
        autoplay,
        display_uses_primary_arrangement: false,
        publish_display_judgements: true,
        gauge_increase_started_at: None,
        gauge_max_started_at: None,
        full_combo_started_at: None,
        lane_keyon_started_at: Default::default(),
        lane_key_hold: Default::default(),
        lane_hcn_timer: Default::default(),
        last_hcn_gauge_at: None,
    });
    session
}

fn score_counts(score: &ScoreState) -> [u32; 6] {
    let judges = &score.judges;
    [
        judges.fast_pgreat + judges.slow_pgreat,
        judges.fast_great + judges.slow_great,
        judges.fast_good + judges.slow_good,
        judges.fast_bad + judges.slow_bad,
        judges.fast_poor + judges.slow_poor,
        judges.fast_empty_poor + judges.slow_empty_poor,
    ]
}

/// A G-BATTLE opponent polls a LEGACY replay on the same clock as the replay
/// itself: the scratch directions merge per poll, lanes are polled in order,
/// a mine counts in BP, and the gauge closes after the poll. Each case gives
/// the same judgements, EX score, BP and gauge however the frames are split.
#[test]
fn legacy_battle_opponent_judges_a_replay_as_the_replay_itself() {
    use bmz_core::clear::GaugeType;
    let up = Some(ScratchDirection::Up);
    let down = Some(ScratchDirection::Down);
    let mut lanes_chart = two_tap_chart(TimeUs(1_000_000), TimeUs(1_201_100));
    let mut second = lanes_chart.lane_notes[Lane::Key1.index()].pop().unwrap();
    second.lane = Lane::Key2;
    lanes_chart.lane_notes[Lane::Key2.index()].push(second);
    let cases: Vec<(&str, PlayableChart, Vec<ReplayEvent>, GaugeType, [u32; 6])> = vec![
        (
            "scratch release and press in one poll",
            legacy_ln_chart(Lane::Scratch),
            vec![
                replay_event(Lane::Scratch, InputKind::Press, 1_000, up),
                replay_event(Lane::Scratch, InputKind::Release, 1_500, up),
                replay_event(Lane::Scratch, InputKind::Press, 1_500, down),
                replay_event(Lane::Scratch, InputKind::Release, 2_100, down),
            ],
            GaugeType::Normal,
            [1, 0, 0, 0, 0, 1],
        ),
        (
            "lower lane miss before higher lane hit",
            lanes_chart,
            vec![
                replay_event(Lane::Key2, InputKind::Press, 1_202, None),
                replay_event(Lane::Key2, InputKind::Release, 1_210, None),
            ],
            GaugeType::Normal,
            [1, 0, 0, 0, 1, 0],
        ),
        (
            "mine hit",
            legacy_mine_chart(),
            vec![
                replay_event(Lane::Key1, InputKind::Press, 990, None),
                replay_event(Lane::Key1, InputKind::Release, 995, None),
                replay_event(Lane::Key1, InputKind::Press, 2_000, None),
                replay_event(Lane::Key1, InputKind::Release, 2_010, None),
            ],
            GaugeType::Hard,
            [1, 0, 0, 0, 1, 0],
        ),
        (
            "HAZARD BAD chain",
            two_tap_chart(TimeUs(1_000_000), TimeUs(1_150_000)),
            vec![replay_event(Lane::Key1, InputKind::Press, 1_150, None)],
            GaugeType::Hazard,
            [1, 0, 0, 1, 0, 0],
        ),
    ];
    for (name, chart, events, gauge, expected) in cases {
        let mut replay = legacy_replay_session(chart.clone(), events.clone());
        let total_notes = replay.chart.total_notes;
        replay.gauge = GaugeState::new(gauge, 160.0, total_notes);
        advance_at(&mut replay, &mut TestAudio::default(), 3_000_000);
        assert_eq!(judge_counts(&replay), expected, "{name}: replay");

        for step in [3_000_000, 1_000, 7_300] {
            let mut host = legacy_battle_host(chart.clone(), events.clone(), gauge);
            let mut audio = TestAudio::default();
            let mut now = 0;
            while now < 3_000_000 {
                now = (now + step).min(3_000_000);
                advance_at(&mut host, &mut audio, now);
            }
            let rival = host.opponent.independent.as_ref().unwrap();
            assert_eq!(score_counts(&rival.score), expected, "{name}: opponent, step {step}");
            assert_eq!(rival.score.ex_score(), replay.score.ex_score(), "{name}: step {step}");
            assert_eq!(rival.score.bp(), replay.score.bp(), "{name}: step {step}");
            assert_eq!(
                rival.gauge.current().value,
                replay.gauge.current().value,
                "{name}: step {step}"
            );
        }
    }
}

/// Key1: notes at 1000 and 3000 ms and a mine at 2000 ms between them.
fn tap_mine_tap_chart() -> PlayableChart {
    let mut chart = chart_with_mine(TimeUs(2_000_000), 10.0);
    let tap = chart_with_keysound().lane_notes[Lane::Key1.index()][0].clone();
    let notes = &mut chart.lane_notes[Lane::Key1.index()];
    for (id, ms) in [(1, 1_000), (2, 3_000)] {
        notes.push(NoteEvent { id: NoteId(id), time: TimeUs(ms * 1_000), ..tap.clone() });
    }
    notes.sort_by_key(|note| note.time);
    chart.total_notes = 2;
    chart.end_time = TimeUs(3_000_000);
    chart.metadata.key_mode = KeyMode::K7;
    chart
}

/// An AUTO opponent polls every whole millisecond of an update at once, so
/// an update that does not end on a whole millisecond still ends. AUTO
/// presses a note without releasing it, and its lane holds no key over the
/// mine that passes later.
#[test]
fn legacy_auto_battle_opponent_ends_each_update_and_holds_no_key_over_a_mine() {
    for step in [3_500_000, 1_000, 7_300, 333] {
        let chart = tap_mine_tap_chart();
        let gauge = GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, 2);
        let mut host = legacy_battle_host_with(chart, None, gauge);
        let mut audio = TestAudio::default();
        let mut now = 0;
        while now < 3_500_000 {
            now = (now + step).min(3_500_000);
            advance_at(&mut host, &mut audio, now);
            let rival = host.opponent.independent.as_ref().unwrap();
            assert_eq!(
                super::super::frame::next_battle_opponent_time(rival, TimeUs(now)),
                None,
                "step {step}: the update at {now} left a poll"
            );
        }
        let rival = host.opponent.independent.as_ref().unwrap();
        assert_eq!(score_counts(&rival.score), [2, 0, 0, 0, 0, 0], "step {step}");
        assert_eq!(rival.score.bp(), 0, "step {step}: the mine was hit");
        assert_eq!(rival.conditional.processed_time, Some(TimeUs(3_500_000)), "step {step}");
    }
}

/// A LEGACY opponent stops after the poll that closes its gauge, as the
/// replay itself does, and a gauge that GAS continues scores the replay to
/// its end. Both are scored as far as the replay: the 1000 ms note is missed
/// and the 2000 ms note is a PGREAT.
#[test]
fn legacy_battle_opponent_stops_where_the_replay_stops_with_and_without_gas() {
    use crate::gauge::GaugeAutoShiftMode;
    use bmz_core::clear::GaugeType;
    let events = vec![
        replay_event(Lane::Key1, InputKind::Press, 2_000, None),
        replay_event(Lane::Key1, InputKind::Release, 2_010, None),
    ];
    for (mode, expected) in [
        (GaugeAutoShiftMode::Off, [0, 0, 0, 0, 1, 0]),
        (GaugeAutoShiftMode::Continue, [1, 0, 0, 0, 1, 0]),
    ] {
        let gauge = || match mode {
            GaugeAutoShiftMode::Off => GaugeState::new(GaugeType::Hazard, 160.0, 2),
            mode => GaugeState::new_with_auto_shift(GaugeType::Hazard, mode, 160.0, 2),
        };
        let chart = two_tap_chart(TimeUs(1_000_000), TimeUs(2_000_000));
        let mut replay = legacy_replay_session(chart.clone(), events.clone());
        replay.gauge = gauge();
        advance_at(&mut replay, &mut TestAudio::default(), 3_000_000);
        assert_eq!(judge_counts(&replay), expected, "{mode:?}: replay");

        for step in [3_000_000, 1_000, 7_300] {
            let mut host = legacy_battle_host_with(chart.clone(), Some(events.clone()), gauge());
            let mut audio = TestAudio::default();
            let mut now = 0;
            while now < 3_000_000 {
                now = (now + step).min(3_000_000);
                advance_at(&mut host, &mut audio, now);
            }
            let rival = host.opponent.independent.as_ref().unwrap();
            assert_eq!(score_counts(&rival.score), expected, "{mode:?}: step {step}");
            assert_eq!(rival.score.ex_score(), replay.score.ex_score(), "{mode:?}: step {step}");
        }
    }
}

/// A 7KEY chart with one tap per `(lane, time in µs)`, in any order.
fn taps_chart(taps: &[(Lane, i64)]) -> PlayableChart {
    let mut chart = chart_with_keysound();
    let tap = chart.lane_notes[Lane::Key1.index()].pop().unwrap();
    for (index, &(lane, time)) in taps.iter().enumerate() {
        chart.lane_notes[lane.index()].push(NoteEvent {
            id: NoteId(index as u32 + 1),
            lane,
            time: TimeUs(time),
            ..tap.clone()
        });
    }
    for notes in &mut chart.lane_notes {
        notes.sort_by_key(|note| note.time);
    }
    chart.total_notes = taps.len() as u32;
    chart.end_time = TimeUs(taps.iter().map(|&(_, time)| time).max().unwrap_or(0));
    chart.metadata.key_mode = KeyMode::K7;
    chart
}

/// Notes on and between whole milliseconds: two scratch notes and two Key5
/// notes in one millisecond each, and notes just before, on and just after
/// a whole millisecond.
const SPLIT_TAPS: &[(Lane, i64)] = &[
    (Lane::Scratch, 999_999),
    (Lane::Scratch, 1_000_250),
    (Lane::Scratch, 1_000_750),
    (Lane::Key1, 1_000_000),
    (Lane::Key2, 1_000_001),
    (Lane::Key3, 1_000_250),
    (Lane::Key4, 1_000_999),
    (Lane::Key5, 1_001_250),
    (Lane::Key5, 1_001_750),
    (Lane::Key1, 1_100_500),
    (Lane::Scratch, 1_500_250),
    (Lane::Key6, 1_500_250),
    (Lane::Key3, 1_500_750),
    (Lane::Key4, 1_600_000),
];

/// A LEGACY host whose AUTO opponent plays the same chart, `taps`. With
/// `press`, the chart also has a Key7 note 150 ms after it, the host plays
/// HAZARD and presses Key7 then, so its early BAD closes the play; without,
/// the host plays a gauge that does not close.
fn host_with_auto_opponent(taps: &[(Lane, i64)], press: Option<i64>) -> GameSession {
    use bmz_core::clear::GaugeType;
    let mut taps = taps.to_vec();
    taps.extend(press.map(|press| (Lane::Key7, press + 150_000)));
    let chart = taps_chart(&taps);
    let total = chart.total_notes;
    let mut host =
        legacy_battle_host_with(chart, None, GaugeState::new(GaugeType::Normal, 160.0, total));
    if let Some(press) = press {
        host.gauge = GaugeState::new(GaugeType::Hazard, 160.0, total);
        let mut input = human_press(TimeUs(press));
        input.lane = Lane::Key7;
        host.conditional.pending_inputs.push(input);
    }
    host
}

/// Whether every note due by the last millisecond polled at `now` is judged.
fn notes_left_before(chart: &PlayableChart, judge: &JudgeEngine, now: i64) -> Vec<i64> {
    let polled = now.div_euclid(1_000) * 1_000;
    Lane::ALL
        .iter()
        .flat_map(|&lane| chart.notes_for_lane(lane))
        .filter(|note| note.time.0 <= polled && !judge.judged_notes.contains_key(&note.id))
        .map(|note| note.time.0)
        .collect()
}

/// Updates `host` at `first`, then every `step` up to `end`, until its play
/// is over. After each update the opponent has judged every note due by the
/// last millisecond it polled and has nothing left to poll. Returns the time
/// of the last update.
fn run_auto_opponent(host: &mut GameSession, first: i64, step: i64, end: i64) -> i64 {
    let mut audio = TestAudio::default();
    let mut now = first;
    loop {
        advance_at(host, &mut audio, now);
        let rival = host.opponent.independent.as_ref().unwrap();
        if !rival.gauge.current_closes_play_on_zero() {
            assert_eq!(
                notes_left_before(&rival.chart, &rival.judge, now),
                Vec::<i64>::new(),
                "notes left after the update at {now}"
            );
        }
        assert_eq!(
            super::super::frame::next_battle_opponent_time(rival, TimeUs(now)),
            None,
            "the update at {now} left a poll"
        );
        if host.state != super::super::PlayState::Playing || now >= end {
            return now;
        }
        now = (now + step).min(end);
    }
}

/// AUTO presses a note at the first poll at or after it, and each AUTO press
/// of a poll is judged (the scratch merge is the turntable's). So an
/// opponent's result does not depend on how the updates are split, even
/// when the host's play closes inside the millisecond after a note (the
/// cases in review: two scratch notes at 1000.25 and 1000.75 ms, and Key1 at
/// 1000.25 ms).
#[test]
fn legacy_auto_battle_opponent_presses_notes_between_whole_milliseconds_the_same_way() {
    /// The chart's taps, the host's press, the update splits and the
    /// opponent's judgements.
    type Case<'a> = (&'a [(Lane, i64)], i64, &'a [&'a [i64]], [u32; 6]);
    let scratch = [(Lane::Scratch, 1_000_250), (Lane::Scratch, 1_000_750)];
    let key = [(Lane::Key1, 1_000_250)];
    let cases: [Case; 4] = [
        // The host closes in the 1000 ms poll: no AUTO note is due yet.
        (&scratch, 1_000_900, &[&[1_000_900], &[1_000_300, 1_000_900]], [0; 6]),
        (
            &key,
            1_000_500,
            &[&[1_000_500], &[1_000_000, 1_000_500], &[1_000_200, 1_000_500]],
            [0; 6],
        ),
        // The host closes after the 1001 ms poll: both scratch notes are PGREAT.
        (
            &scratch,
            1_001_900,
            &[&[1_001_900], &[1_000_300, 1_001_900], &[1_001_000, 1_001_900]],
            [2, 0, 0, 0, 0, 0],
        ),
        (&key, 1_001_500, &[&[1_001_500], &[1_000_500, 1_001_500]], [1, 0, 0, 0, 0, 0]),
    ];
    for (taps, press, splits, expected) in cases {
        for updates in splits {
            let mut host = host_with_auto_opponent(taps, Some(press));
            let mut audio = TestAudio::default();
            for &now in *updates {
                advance_at(&mut host, &mut audio, now);
            }
            let name = format!("{taps:?}, press {press}, updates {updates:?}");
            assert_eq!(host.state, super::super::PlayState::Failed, "{name}");
            assert_eq!(judge_counts(&host), [0, 0, 0, 1, 0, 0], "{name}: the host's BAD");
            let rival = host.opponent.independent.as_ref().unwrap();
            assert_eq!(score_counts(&rival.score), expected, "{name}");
            assert_eq!(rival.score.ex_score(), expected[0] * 2, "{name}");
        }
    }
}

/// However the updates are split, an AUTO opponent scores the same as one
/// update through the time the last update reached, whether the host's play
/// closes there (on its early BAD) or runs to the end.
#[test]
fn legacy_auto_battle_opponent_scores_the_same_however_the_updates_are_split() {
    const END: i64 = 1_700_000;
    let presses =
        [None, Some(1_000_260), Some(1_000_500), Some(1_000_900), Some(1_001_100), Some(1_001_900)];
    for press in presses {
        for step in [37, 250, 333, 500, 999, 1_000, 1_001, 7_300, 16_667, END] {
            for first in [1, 250, 999] {
                let name = format!("press {press:?}, step {step} from {first}");
                let mut host = host_with_auto_opponent(SPLIT_TAPS, press);
                let end = run_auto_opponent(&mut host, first, step, END);
                if let Some(press) = press {
                    // The host fails on its BAD, in the first update that reaches it.
                    assert_eq!(host.state, super::super::PlayState::Failed, "{name}");
                    assert_eq!(judge_counts(&host), [0, 0, 0, 1, 0, 0], "{name}");
                    assert!(end >= press && end - step.min(end - first) < press, "{name}");
                }
                let mut once = host_with_auto_opponent(SPLIT_TAPS, press);
                advance_at(&mut once, &mut TestAudio::default(), end);
                assert_eq!(once.state, host.state, "{name}");
                assert_eq!(judge_counts(&once), judge_counts(&host), "{name}");
                let split = host.opponent.independent.as_ref().unwrap();
                let whole = once.opponent.independent.as_ref().unwrap();
                assert_eq!(score_counts(&split.score), score_counts(&whole.score), "{name}");
                assert_eq!(split.score.ex_score(), whole.score.ex_score(), "{name}");
                assert_eq!(split.score.bp(), whole.score.bp(), "{name}");
                if press.is_none() {
                    let total = SPLIT_TAPS.len() as u32;
                    assert_eq!(score_counts(&split.score), [total, 0, 0, 0, 0, 0], "{name}");
                }
            }
        }
    }
}

/// AUTO's LN press and release both fall between whole milliseconds
/// (1000.25 ms and 2000.25 ms). However the updates are split, the opponent
/// completes the LN, and each update leaves nothing to poll.
#[test]
fn legacy_auto_battle_opponent_completes_an_ln_between_whole_milliseconds() {
    let mut chart = legacy_ln_chart(Lane::Key1);
    for note in &mut chart.lane_notes[Lane::Key1.index()] {
        note.time = TimeUs(note.time.0 + 250);
    }
    chart.long_notes[0].start_time = TimeUs(1_000_250);
    chart.long_notes[0].end_time = TimeUs(2_000_250);
    chart.end_time = TimeUs(2_000_250);
    for step in [37, 250, 1_000, 7_300, 2_500_000] {
        for first in [1, 200, 999] {
            let total = chart.total_notes;
            let gauge = GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, total);
            let mut host = legacy_battle_host_with(chart.clone(), None, gauge);
            let mut audio = TestAudio::default();
            let mut now = first;
            loop {
                advance_at(&mut host, &mut audio, now);
                let rival = host.opponent.independent.as_ref().unwrap();
                assert_eq!(
                    super::super::frame::next_battle_opponent_time(rival, TimeUs(now)),
                    None,
                    "step {step} from {first}: the update at {now} left a poll"
                );
                if now >= 2_500_000 {
                    break;
                }
                now = (now + step).min(2_500_000);
            }
            let rival = host.opponent.independent.as_ref().unwrap();
            assert_eq!(score_counts(&rival.score), [1, 0, 0, 0, 0, 0], "step {step} from {first}");
            assert_eq!(rival.score.ex_score(), 2, "step {step} from {first}");
        }
    }
}

/// The primary session's LEGACY AUTO presses notes the same way: every note
/// is a PGREAT, two scratch notes in one millisecond included, and after
/// each frame every note due by the last polled millisecond is judged.
#[test]
fn legacy_auto_play_presses_every_note_however_the_frames_are_split() {
    for step in [37, 250, 333, 1_000, 1_001, 7_300, 16_667, 1_700_000] {
        for first in [1, 250, 999] {
            let mut session = legacy_session(taps_chart(SPLIT_TAPS));
            session.autoplay = Some(crate::autoplay::AutoplayController::default());
            let mut audio = TestAudio::default();
            let mut now = first;
            loop {
                advance_at(&mut session, &mut audio, now);
                assert_eq!(
                    notes_left_before(&session.chart, &session.judge, now),
                    Vec::<i64>::new(),
                    "step {step} from {first}: notes left after the frame at {now}"
                );
                if now >= 1_700_000 {
                    break;
                }
                now = (now + step).min(1_700_000);
            }
            let total = SPLIT_TAPS.len() as u32;
            assert_eq!(judge_counts(&session), [total, 0, 0, 0, 0, 0], "step {step} from {first}");
        }
    }
}

/// The primary session's LEGACY AUTO holds no key over a mine, as the
/// opponent's does: its key beam's 80 ms hold is display, released at the
/// end of a frame, so a mine 90 ms after a note would otherwise be hit or
/// passed depending on where the frames are split.
#[test]
fn legacy_auto_play_holds_no_key_over_a_mine_however_the_frames_are_split() {
    use bmz_core::clear::GaugeType;
    let mut chart = chart_with_mine(TimeUs(1_090_000), 10.0);
    let tap = chart_with_keysound().lane_notes[Lane::Key1.index()][0].clone();
    let notes = &mut chart.lane_notes[Lane::Key1.index()];
    for (id, ms) in [(1, 1_000), (2, 2_000)] {
        notes.push(NoteEvent { id: NoteId(id), time: TimeUs(ms * 1_000), ..tap.clone() });
    }
    notes.sort_by_key(|note| note.time);
    chart.total_notes = 2;
    chart.end_time = TimeUs(2_000_000);
    chart.metadata.key_mode = KeyMode::K7;
    let splits: [&[i64]; 5] = [
        &[2_500_000],
        &[1_050_000, 2_500_000],
        &[1_080_000, 2_500_000],
        &[1_089_999, 1_090_000, 2_500_000],
        &[1_000_000, 1_090_500, 2_500_000],
    ];
    for updates in splits {
        let mut session = legacy_session(chart.clone());
        session.autoplay = Some(crate::autoplay::AutoplayController::default());
        session.gauge = GaugeState::new(GaugeType::Hard, 160.0, 2);
        let mut audio = TestAudio::default();
        for &now in updates {
            advance_at(&mut session, &mut audio, now);
        }
        assert_eq!(judge_counts(&session), [2, 0, 0, 0, 0, 0], "{updates:?}");
        assert_eq!(session.score.bp(), 0, "{updates:?}: the mine was hit");
        assert_eq!(session.gauge.current().value, 100.0, "{updates:?}");
    }
}

/// Key1 mines (damage 10) at `mines` and Key1 taps at `taps`, in µs. A mine
/// and a tap at the same time keep the mine first, as in a chart that lists
/// the mine first. With `ln`, Key1 also has an LN from 1000 to 2000 ms.
fn mines_and_notes_chart(mines: &[i64], taps: &[i64], ln: bool) -> PlayableChart {
    let mut chart = if ln { legacy_ln_chart(Lane::Key1) } else { chart_with_keysound() };
    let tap = chart_with_keysound().lane_notes[Lane::Key1.index()][0].clone();
    let mine = chart_with_mine(TimeUs(0), 10.0).lane_notes[Lane::Key1.index()][0].clone();
    let mut notes: Vec<_> =
        if ln { std::mem::take(&mut chart.lane_notes[Lane::Key1.index()]) } else { Vec::new() };
    chart.lane_notes = std::array::from_fn(|_| Vec::new());
    for (index, &time) in mines.iter().enumerate() {
        notes.push(NoteEvent {
            id: NoteId(100 + index as u32),
            time: TimeUs(time),
            ..mine.clone()
        });
    }
    for (index, &time) in taps.iter().enumerate() {
        notes.push(NoteEvent { id: NoteId(200 + index as u32), time: TimeUs(time), ..tap.clone() });
    }
    notes.sort_by_key(|note| note.time);
    chart.end_time = notes.iter().map(|note| note.time).max().unwrap();
    chart.lane_notes[Lane::Key1.index()] = notes;
    chart.total_notes = taps.len() as u32 + u32::from(ln);
    chart.metadata.key_mode = KeyMode::K7;
    chart
}

/// Mines placed ahead of an AUTO note: the case in review (a mine at
/// 1000 ms, a note at 1001 ms), a mine in the note's millisecond listed
/// before it, two mines, a mine left within the GREAT width after a note
/// before the next one, and mines before and inside an LN.
fn mine_layouts() -> Vec<(&'static str, PlayableChart)> {
    vec![
        ("mine 1000, note 1001", mines_and_notes_chart(&[1_000_000], &[1_001_000], false)),
        ("mine and note at 1001", mines_and_notes_chart(&[1_001_000], &[1_001_000], false)),
        (
            "mines 999.5 and 1000.5, note 1001",
            mines_and_notes_chart(&[999_500, 1_000_500], &[1_001_000], false),
        ),
        (
            "note 1000, mine 1010, note 1020",
            mines_and_notes_chart(&[1_010_000], &[1_000_000, 1_020_000], false),
        ),
        (
            "mine 999, LN 1000-2000, mine 1500",
            mines_and_notes_chart(&[999_000, 1_500_000], &[], true),
        ),
    ]
}

const MINE_LAYOUT_SPLITS: [&[i64]; 7] = [
    &[2_500_000],
    &[1_000_000, 2_500_000],
    &[1_000_500, 2_500_000],
    &[1_000_000, 1_001_000, 2_500_000],
    &[1_001_000, 2_500_000],
    &[999_999, 1_000_999, 1_001_001, 2_500_000],
    &[1_010_000, 1_500_000, 1_500_500, 2_500_000],
];

/// OpenLR2's AUTO passes the mines before the note it presses and judges the
/// note itself, so AUTO's press is never taken by a mine still at the lane
/// head, and AUTO hits no mine: the primary session's LEGACY AUTO scores
/// every note PGREAT with no BP, however the frames are split.
#[test]
fn legacy_auto_play_presses_the_notes_after_mines() {
    use bmz_core::clear::GaugeType;
    for (name, chart) in mine_layouts() {
        let total = chart.total_notes;
        for updates in MINE_LAYOUT_SPLITS {
            let mut session = legacy_session(chart.clone());
            session.autoplay = Some(crate::autoplay::AutoplayController::default());
            session.gauge = GaugeState::new(GaugeType::Hard, 160.0, total);
            let mut audio = TestAudio::default();
            for &now in updates {
                advance_at(&mut session, &mut audio, now);
            }
            let case = format!("{name}, updates {updates:?}");
            assert_eq!(judge_counts(&session), [total, 0, 0, 0, 0, 0], "{case}");
            assert_eq!(session.score.ex_score(), total * 2, "{case}");
            assert_eq!(session.score.bp(), 0, "{case}: a BP");
            assert_eq!(session.gauge.current().value, 100.0, "{case}: a mine was hit");
        }
    }
}

/// The same for an AUTO battle opponent.
#[test]
fn legacy_auto_battle_opponent_presses_the_notes_after_mines() {
    use bmz_core::clear::GaugeType;
    for (name, chart) in mine_layouts() {
        let total = chart.total_notes;
        for updates in MINE_LAYOUT_SPLITS {
            let mut host = legacy_battle_host_with(
                chart.clone(),
                None,
                GaugeState::new(GaugeType::Normal, 160.0, total),
            );
            host.opponent.independent.as_mut().unwrap().gauge =
                GaugeState::new(GaugeType::Hard, 160.0, total);
            let mut audio = TestAudio::default();
            for &now in updates {
                advance_at(&mut host, &mut audio, now);
            }
            let case = format!("{name}, updates {updates:?}");
            let rival = host.opponent.independent.as_ref().unwrap();
            assert_eq!(score_counts(&rival.score), [total, 0, 0, 0, 0, 0], "{case}");
            assert_eq!(rival.score.ex_score(), total * 2, "{case}");
            assert_eq!(rival.score.bp(), 0, "{case}: a BP");
            assert_eq!(rival.gauge.current().value, 100.0, "{case}: a mine was hit");
        }
    }
}
