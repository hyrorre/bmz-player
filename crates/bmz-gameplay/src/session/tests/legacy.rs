//! LR2 判定が通常プレイの更新時刻に依存せず、リプレイと同じ結果になることの回帰テスト。
use std::sync::Arc;
use std::sync::Mutex;

use bmz_core::input::{InputKind, ScratchDirection};
use bmz_core::key_mode::RuleKeyMode;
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
pub(super) struct SharedBackend(Arc<Mutex<Vec<DeviceInputEvent>>>);

impl SharedBackend {
    pub(super) fn press(&self) {
        self.push(InputKind::Press);
    }

    pub(super) fn release(&self) {
        self.push(InputKind::Release);
    }

    fn push(&self, kind: InputKind) {
        self.push_key("Z", kind);
    }

    pub(super) fn push_key(&self, key: &str, kind: InputKind) {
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

pub(super) fn advance_at(
    session: &mut GameSession,
    audio: &mut TestAudio,
    now: i64,
) -> SessionFrame {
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
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    chart
}

pub(super) fn legacy_session(chart: PlayableChart) -> GameSession {
    let mut session = session_with_autoplay(chart);
    let windows = judge_windows_for_keymode_and_rule_mode(RuleKeyMode::K7, RuleMode::Lr2);
    session.rule_mode = RuleMode::Lr2;

    session.base_judge_windows = windows;
    session.base_judge_window = windows.note;
    session.judge = JudgeEngine::new_with_window_set(windows, RuleMode::Lr2)
        .with_chart_index(Arc::clone(&session.chart));
    session.autoplay = None;
    session
}

fn legacy_human_session(chart: PlayableChart) -> (GameSession, SharedBackend) {
    legacy_human_session_with(chart, &[("Z", Lane::Key1, None)])
}

/// An LR2 session played from `keys`: (keyboard key, lane, scratch direction).
pub(super) fn legacy_human_session_with(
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
pub(super) fn judge_counts(session: &GameSession) -> [u32; 6] {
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
fn pms_reverse_input_order_scores_all_nine_keys_then_misses_key_nine_on_replay_too() {
    use crate::gauge::GaugeProperty;
    use crate::score::{compute_clear_type_for_rule, lr2_point_score};
    use bmz_chart::import::{
        AssetLookup, BmsRandomSource, Lr2ReadVersion, import_chart_bytes_with_assets,
    };
    use bmz_core::clear::{ClearType, GaugeType};

    let path = std::path::Path::new("nine.pms");
    let text = concat!(
        "#TOTAL 80\n",
        include_str!("../../../../../scripts/legacy-compare/cases/pms_9k/chart.pms"),
        "\n#00225:01\n"
    );
    let source = BmsRandomSource::Lr2Seed(313);
    let mut chart = import_chart_bytes_with_assets(
        path,
        text.as_bytes(),
        source.clone(),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    Lr2ReadVersion::Current
        .read_placed(&mut chart, path, text.as_bytes(), &source, None, None)
        .unwrap();
    assert_eq!(chart.total_notes, 10);
    let bindings = ["A", "S", "D", "F", "G", "H", "J", "K", "L"];
    let keys: Vec<_> = bindings
        .iter()
        .enumerate()
        .map(|(i, &key)| (key, Lane::from_pms_key(i as u8 + 1).unwrap(), None))
        .collect();
    let (mut human, backend) = legacy_human_session_with(chart.clone(), &keys);
    let gauge = || {
        GaugeState::new_with_property_and_rule_mode_and_keymode(
            GaugeType::Normal,
            80.0,
            10,
            GaugeProperty::Pms,
            RuleMode::Lr2,
            RuleKeyMode::K9,
        )
    };
    human.gauge = gauge();
    let mut audio = TestAudio::default();
    advance_at(&mut human, &mut audio, 1_999_000);
    for key in bindings.iter().rev() {
        backend.push_key(key, InputKind::Press);
    }
    let hits = advance_at(&mut human, &mut audio, 2_000_000);
    for key in bindings {
        backend.push_key(key, InputKind::Release);
    }
    advance_at(&mut human, &mut audio, 2_010_000);
    let expected: Vec<_> = keys.iter().map(|&(_, lane, _)| (lane, Judge::PGreat)).collect();
    let order = |frame: &SessionFrame| {
        frame.judgements.iter().map(|e| (e.lane, e.judge)).collect::<Vec<_>>()
    };
    assert_eq!(order(&hits), expected);
    assert_eq!(human.gauge.current().value, 92.0);
    let miss = advance_at(&mut human, &mut audio, 4_201_000);
    assert_eq!(order(&miss), [(Lane::Key9, Judge::Poor)]);
    let events = human.replay_recorder.events.clone();
    let mut replay = legacy_replay_session(chart.clone(), events.clone());
    replay.gauge = gauge();
    let mut host = legacy_battle_host_with(chart, Some(events), gauge());
    assert_eq!(order(&advance_at(&mut replay, &mut audio, 2_010_000)), expected);
    advance_at(&mut host, &mut audio, 2_010_000);
    assert_eq!(replay.gauge.current().value, 92.0);
    assert_eq!(host.opponent.independent.as_ref().unwrap().gauge.current().value, 92.0);
    assert_eq!(order(&advance_at(&mut replay, &mut audio, 4_250_000)), order(&miss));
    advance_at(&mut host, &mut audio, 4_250_000);
    let opponent = host.opponent.independent.as_ref().unwrap();
    for (score, gauge) in [
        (&human.score, &human.gauge),
        (&replay.score, &replay.gauge),
        (&opponent.score, &opponent.gauge),
    ] {
        let counts = score_counts(score);
        assert_eq!(counts, [9, 0, 0, 0, 1, 0]);
        assert_eq!((score.combo, score.max_combo, score.bp(), score.ex_score()), (0, 9, 1, 18));
        assert_eq!(lr2_point_score(counts[0], counts[1], counts[2], 10), 180_000);
        assert_eq!(gauge.current().value, 86.0);
        assert_eq!(
            compute_clear_type_for_rule(RuleMode::Lr2, 10, false, score, gauge),
            ClearType::Normal
        );
    }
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
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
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
    let human_frame = advance_at(&mut human, &mut audio, 1_150_000);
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
    let replay_frame = advance_at(&mut replay, &mut audio, 1_200_000);
    assert_eq!(judge_counts(&replay), judge_counts(&human));
    assert_eq!(replay.score.ex_score(), human.score.ex_score());
    assert_eq!(replay.state, human.state);
    for frame in [human_frame, replay_frame] {
        let presses =
            frame.skin_events.iter().filter_map(|event| event.press_judgement).collect::<Vec<_>>();
        assert_eq!(presses, [(Judge::Bad, bmz_core::judge::TimingSide::Slow)]);
    }
}

fn legacy_hln_chart() -> PlayableChart {
    let mut chart = chart_with_hcn_long_note();
    chart.long_notes[0].mode = Some(LongNoteMode::Hln);
    chart
}

/// HLN 始点は LR2 の汎用見逃し (GOOD 幅) では確定せず、`advance_hln()` の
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
        session.judge.core.window_rates.keys = rates;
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

pub(super) fn replay_event(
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

pub(super) fn legacy_replay_session(chart: PlayableChart, events: Vec<ReplayEvent>) -> GameSession {
    let mut session = legacy_session(chart);
    session.replay_player = Some(ReplayPlayer { events, ..Default::default() });
    session.replay_judge_rate_percent = 100;
    session
}

/// Standard LN at 1000–2000 ms on `lane`.
pub(super) fn legacy_ln_chart(lane: Lane) -> PlayableChart {
    let mut chart = chart_with_hcn_long_note();
    chart.metadata.long_note_mode = LongNoteMode::Ln;
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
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

#[test]
fn skin_press_judgements_exclude_an_expired_poor_consuming_the_lr2_poll() {
    let mut session = legacy_session(taps_chart(&[(Lane::Key1, 0)]));
    let events = process_session_input(&mut session, human_press(TimeUs(800_000)));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].judge, Judge::Poor);
    assert!(session.pending_skin_events[0].press_judgement.is_none());
}

#[test]
fn skin_press_judgements_preserve_scratch_edge_order_across_an_lr2_poll() {
    use InputKind::{Press, Release};
    use ScratchDirection::{Down, Up};
    let lane = Lane::Scratch;
    let edges = [(Press, Up), (Press, Down), (Release, Up)];
    let replay: Vec<_> = edges
        .into_iter()
        .map(|(kind, direction)| replay_event(lane, kind, 1_000, Some(direction)))
        .collect();
    let chart = taps_chart(&[(lane, 1_000_000)]);
    let mut session = legacy_replay_session(chart.clone(), replay.clone());
    let frame = advance_at(&mut session, &mut TestAudio::default(), 1_001_000);
    let inputs: Vec<_> = frame
        .skin_events
        .iter()
        .filter_map(|event| {
            let SkinRuntimeEventKind::Input(input) = event.kind else { return None };
            Some((
                (input.kind, input.scratch_direction.unwrap()),
                event.press_judgement.map(|j| j.0),
            ))
        })
        .collect();
    assert_eq!(session.score.ex_score(), 2);
    assert_eq!(inputs, [(edges[0], None), (edges[1], Some(Judge::PGreat)), (edges[2], None)]);

    let mut comparison = legacy_replay_session(chart, replay);
    comparison.comparison_only = true;
    let frame = advance_at(&mut comparison, &mut TestAudio::default(), 1_001_000);
    assert_eq!(comparison.score.ex_score(), session.score.ex_score());
    assert!(frame.skin_events.is_empty());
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
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    chart
}

/// `ApplyJudgeMine` counts a hit mine in BP without breaking the combo (BMZ keeps it with the
/// empty POORs, as beatoraja's LR2 judge does), and subtracts the damage from the gauge.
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
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 0, 1]);
    assert_eq!(session.score.bp(), 1);
    // OpenLR2 keeps a mine out of the combo breaks (extendedStats.cb).
    assert_eq!(session.score.cb(), 0);
    assert!((before - session.gauge.current().value - 10.0).abs() < 1e-4);

    advance_at(&mut session, &mut audio, 2_100_000);
    assert_eq!(judge_counts(&session), [1, 0, 0, 0, 0, 1]);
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
    assert_eq!(judge_counts(&session), [0, 0, 0, 0, 0, 1]);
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

/// An LR2 replay seeked to a time inside a millisecond judges the notes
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

/// A POTION of a plain BMS survives the LR2 rebuild and recovers the gauge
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

/// A G-BATTLE host whose opponent plays `events` as an LR2 replay. The host
/// itself has no input and a gauge that never closes the play.
fn legacy_battle_host(
    chart: PlayableChart,
    events: Vec<ReplayEvent>,
    gauge: bmz_core::clear::GaugeType,
) -> GameSession {
    let total_notes = chart.total_notes;
    legacy_battle_host_with(chart, Some(events), GaugeState::new(gauge, 160.0, total_notes))
}

/// A G-BATTLE host whose LR2 opponent plays `events`, or AUTO without them.
pub(super) fn legacy_battle_host_with(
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
        scored_total_notes: session.scored_total_notes,
        judge: JudgeEngine::new_with_window_set(windows, RuleMode::Lr2)
            .with_chart_index(Arc::clone(&session.chart)),
        base_judge_windows: windows,
        rule_mode: RuleMode::Lr2,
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
        lane_keyon_started_at: std::array::from_fn(|_| None),
        lane_key_hold: std::array::from_fn(|_| Default::default()),
        lane_hcn_timer: std::array::from_fn(|_| None),
        last_hcn_gauge_at: None,
        lane_hcn_gauge_at: std::array::from_fn(|_| None),
        ghost: None,
    });
    session
}

pub(super) fn score_counts(score: &ScoreState) -> [u32; 6] {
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

/// A G-BATTLE opponent polls an LR2 replay on the same clock as the replay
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
            [1, 0, 0, 0, 0, 1],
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
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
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

/// An LR2 opponent stops after the poll that closes its gauge, as the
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
pub(super) fn taps_chart(taps: &[(Lane, i64)]) -> PlayableChart {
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
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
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

/// An LR2 host whose AUTO opponent plays the same chart, `taps`. With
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

/// Whether every note due by the last millisecond polled at `now` is judged. A host that closed
/// stops its opponent at the closing poll (O6-C3), so `now` is the closing time then.
fn notes_left_before(chart: &PlayableChart, judge: &JudgeEngine, now: i64) -> Vec<i64> {
    let polled = now.div_euclid(1_000) * 1_000;
    Lane::ALL
        .iter()
        .flat_map(|&lane| chart.notes_for_lane(lane))
        .filter(|note| note.time.0 <= polled && !judge.core.judged_notes.contains_key(&note.id))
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
                notes_left_before(
                    &rival.chart,
                    &rival.judge,
                    host.scoring_closed_at.map_or(now, |closed| closed.0.min(now)),
                ),
                Vec::<i64>::new(),
                "notes left after the update at {now}"
            );
        }
        if host.scoring_closed_at.is_none_or(|closed| closed.0 >= now) {
            assert_eq!(
                super::super::frame::next_battle_opponent_time(rival, TimeUs(now)),
                None,
                "the update at {now} left a poll"
            );
        }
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

/// The primary session's LR2 AUTO presses notes the same way: every note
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

/// The primary session's LR2 AUTO holds no key over a mine, as the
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
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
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
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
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
/// head, and AUTO hits no mine: the primary session's LR2 AUTO scores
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

/// A run's judgements (note, judge, delta, time) and its final session.
pub(super) type ThreeUpdateRun = (Vec<(Option<NoteId>, Judge, i64, i64)>, GameSession);

/// The three ways to update to `end` µs: at once, per 16.667 ms frame, and in
/// 0.4 ms steps that repoll a millisecond. Returns each run's judgements
/// (note, judge, delta, time) and its final session.
pub(super) fn run_in_three_updates(
    end: i64,
    make: impl Fn() -> GameSession,
) -> Vec<ThreeUpdateRun> {
    let modes: [Vec<i64>; 3] = [
        vec![end],
        (0..end).step_by(16_667).chain([end]).collect(),
        (0..end).step_by(400).chain([end]).collect(),
    ];
    modes
        .into_iter()
        .map(|updates| {
            let mut session = make();
            let mut audio = TestAudio::default();
            let mut judgements = Vec::new();
            for now in updates {
                let frame = advance_at(&mut session, &mut audio, now);
                judgements.extend(
                    frame.judgements.iter().map(|e| (e.note_id, e.judge, e.delta.0, e.time.0)),
                );
            }
            (judgements, session)
        })
        .collect()
}

pub(super) fn assert_same_in_three_updates(runs: &[ThreeUpdateRun]) {
    for (judgements, session) in &runs[1..] {
        assert_eq!(judgements, &runs[0].0);
        assert_eq!(judge_counts(session), judge_counts(&runs[0].1));
        assert_eq!(session.gauge.current().value, runs[0].1.gauge.current().value);
        assert_eq!(session.state, runs[0].1.state);
    }
}

/// X15: an AUTO note in the millisecond of a branch evaluation, before the
/// evaluation, is judged by the poll of that millisecond however the update
/// is split.
#[test]
fn legacy_auto_note_before_a_branch_evaluation_judges_the_same_in_every_update() {
    let body = "#CONDITIONAL 1\n#WHEN AUTO==1\n#00211:01\n#DEFAULT\n#00211:0101\n#ENDCONDITIONAL";
    let mut chart = super::conditional::imported(body);
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    let at = chart.metadata.conditional.as_ref().unwrap().evaluation_time(0, &chart);
    let poll = (at.0 - 1).div_euclid(1_000) * 1_000;
    assert!(at.0 > poll + 300, "evaluation {at:?}");
    let mut note = chart_with_keysound().lane_notes[Lane::Key1.index()][0].clone();
    note.id = NoteId(9001);
    note.lane = Lane::Key3;
    note.time = TimeUs(poll + 300);
    chart.lane_notes[Lane::Key3.index()].push(note);
    chart.total_notes += 1;
    let runs = run_in_three_updates(at.0 + 3_000_000, || {
        let mut session = legacy_session(chart.clone());
        session.autoplay = Some(AutoplayController::default());
        session
    });
    assert_same_in_three_updates(&runs);
    let judged = runs[0].0.iter().find(|e| e.0 == Some(NoteId(9001))).expect("judged");
    assert_eq!((judged.1, judged.2), (Judge::PGreat, 0));
    assert!(runs[0].1.conditional.decisions.len() == 1);
}

/// A potion of the plain chart at `time` µs and a tap far later.
fn potion_chart(time: i64) -> PlayableChart {
    let mut chart = two_tap_chart(TimeUs(time), TimeUs(5_000_000));
    let potion = &mut chart.lane_notes[Lane::Key1.index()][0];
    potion.kind = NoteKind::Potion;
    potion.damage = Some(10.0);
    chart.total_notes = 1;
    chart
}

/// X9: a potion recovers when the key is held in the potion's millisecond
/// after that poll's inputs. Only the single update sees the press at 1000.7
/// before polling 1000; a split update polls 1000 first, and the potion has
/// passed by then (the potion cursor), so only this update is checked.
#[test]
fn legacy_potion_recovers_by_a_press_after_it_in_its_millisecond() {
    let runs = run_in_three_updates(1_100_000, || {
        let mut session = legacy_session(potion_chart(1_000_500));
        session.gauge.set_initial_value(20.0);
        session.conditional.pending_inputs.extend([human_press(TimeUs(1_000_700))]);
        session
    });
    assert!((runs[0].1.gauge.current().value - 30.0).abs() < 1e-6);
}

/// X10: a release after the potion inside its millisecond recovers nothing.
/// Like X9, only the single update sees the release before polling 1000.
#[test]
fn legacy_potion_does_not_recover_by_a_release_after_it_in_its_millisecond() {
    let runs = run_in_three_updates(1_100_000, || {
        let mut session = legacy_session(potion_chart(1_000_000));
        session.gauge.set_initial_value(20.0);
        session
            .conditional
            .pending_inputs
            .extend([human_press(TimeUs(900_000)), human_release(TimeUs(1_000_300))]);
        session
    });
    assert!((runs[0].1.gauge.current().value - 20.0).abs() < 1e-6);
}

/// A1 (P2): a lane of only mines does not make the AUTO judge walk into the
/// free slots after it, so the processed-note cap is not reached by judgements
/// of notes that do not exist and the real note of another lane is judged.
#[test]
fn legacy_auto_on_a_mine_only_lane_does_not_take_the_note_cap() {
    let mut chart = chart_with_mine(TimeUs(1_000_000), 10.0);
    let mut tap = chart_with_keysound().lane_notes[Lane::Key1.index()][0].clone();
    tap.id = NoteId(9002);
    tap.lane = Lane::Key2;
    tap.time = TimeUs(2_000_000);
    chart.lane_notes[Lane::Key2.index()].push(tap);
    chart.total_notes = 1;
    chart.end_time = TimeUs(2_000_000);
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    let runs = run_in_three_updates(3_000_000, || {
        let mut session = legacy_session(chart.clone());
        session.autoplay = Some(AutoplayController::default());
        session
    });
    assert_same_in_three_updates(&runs);
    let session = &runs[0].1;
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0]);
    assert_eq!((session.score.ex_score(), session.score.bp()), (2, 0));
    let initial = legacy_session(chart.clone()).gauge.current().value;
    assert!(session.gauge.current().value >= initial);
    assert!(runs[0].0.iter().all(|event| event.0.is_some()), "{:?}", runs[0].0);
}

/// The LR2 chart of `body` (BMS lines; `#BPM 120`, `#WAV01 a.wav` and `#WAV02 b.wav` come first),
/// read as the play loader reads it: the importer, then OpenLR2's rebuild. A bar is 2000 ms.
fn o4_chart(body: &str) -> PlayableChart {
    use bmz_chart::import::BmsRandomSource;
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
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    chart
}

/// A NORMAL gauge (it does not close the play) session of `chart`, with `input` pending.
fn o4_play(chart: &PlayableChart, input: &[InputEvent], auto: bool) -> GameSession {
    let mut session = legacy_session(chart.clone());
    session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, chart.total_notes);
    session.conditional.pending_inputs.extend(input.iter().copied());
    if auto {
        session.autoplay = Some(crate::autoplay::AutoplayController::default());
    }
    session
}

fn o4_key(lane: Lane, kind: InputKind, time: i64) -> InputEvent {
    InputEvent { lane, kind, ..human_press(TimeUs(time)) }
}

const O4_END: i64 = 7_000_000;

/// Plays `chart` in the three updates, and checks that the recorded play, replayed by an
/// independent G-BATTLE opponent, scores the same. Returns the runs.
fn o4_runs(chart: &PlayableChart, input: &[InputEvent], auto: bool) -> Vec<ThreeUpdateRun> {
    let runs = run_in_three_updates(O4_END, || o4_play(chart, input, auto));
    assert_same_in_three_updates(&runs);
    if !auto {
        let events = runs[0].1.replay_recorder.events.clone();
        let host = run_in_three_updates(O4_END, || {
            legacy_battle_host_with(
                chart.clone(),
                Some(events.clone()),
                GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, chart.total_notes),
            )
        });
        for (_, host) in &host {
            let rival = host.opponent.independent.as_ref().expect("opponent");
            assert_eq!(score_counts(&rival.score), judge_counts(&runs[0].1));
            assert_eq!(rival.score.ex_score(), runs[0].1.score.ex_score());
            assert_eq!(rival.score.bp(), runs[0].1.score.bp());
        }
    }
    runs
}

/// The KEY2 note at 6000 ms is pressed at 6000 ms.
fn o4_key2_press() -> Vec<InputEvent> {
    vec![o4_key(Lane::Key2, InputKind::Press, 6_000_000)]
}

/// O4-2a: an invisible note (2000 ms) and a mine (4000 ms) on KEY1: the passed invisible note
/// keeps the lane out of the free slots. KEY1 has no judgement, KEY2 is a PGREAT.
#[test]
fn o4_2a_a_passed_invisible_note_keeps_a_mine_only_lane_out_of_the_free_slots() {
    let chart = o4_chart("#00131:01\n#002D1:02\n#00312:01");
    assert_eq!(chart.total_notes, 1);
    let runs = o4_runs(&chart, &o4_key2_press(), false);
    let (judgements, session) = &runs[0];
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0], "{judgements:?}");
    assert_eq!(session.score.ex_score(), 2);
    assert_eq!(session.score.bp(), 0);
    assert!(judgements.iter().all(|j| j.0.is_some()), "{judgements:?}");
}

/// O4-2b: without the invisible note the lane moves to the free slots at the last mine: a POOR with no
/// note ID at 4002 ms. It reaches the total, so KEY2 has no judgement.
#[test]
fn o4_2b_a_mine_only_lane_without_an_invisible_note_has_the_free_slot_poor() {
    let chart = o4_chart("#002D1:02\n#00312:01");
    let runs = o4_runs(&chart, &o4_key2_press(), false);
    let (judgements, session) = &runs[0];
    assert_eq!(judgements.len(), 1, "{judgements:?}");
    assert_eq!((judgements[0].0, judgements[0].1, judgements[0].3), (None, Judge::Poor, 4_002_000));
    assert_eq!(judge_counts(session), [0, 0, 0, 0, 1, 0]);
    assert_eq!(session.score.ex_score(), 0);
    assert_eq!(session.score.bp(), 1);
}

/// O4-2c: the mine is at 2000 ms and the invisible note at 4000 ms: the invisible note is not passed
/// when the lane moves, so it moves: a POOR at 2002 ms.
#[test]
fn o4_2c_an_invisible_note_after_the_move_does_not_stop_the_free_slot() {
    let chart = o4_chart("#001D1:02\n#00231:01\n#00312:01");
    let runs = o4_runs(&chart, &o4_key2_press(), false);
    let (judgements, session) = &runs[0];
    assert_eq!(judgements.len(), 1, "{judgements:?}");
    assert_eq!((judgements[0].0, judgements[0].1, judgements[0].3), (None, Judge::Poor, 2_002_000));
    assert_eq!(judge_counts(session), [0, 0, 0, 0, 1, 0]);
    assert_eq!(session.score.ex_score(), 0);
    assert_eq!(session.score.bp(), 1);
}

/// O4-2d: the mine and the invisible note are both at 4000 ms: the invisible note is passed at the poll
/// that decides the move, so the lane does not move.
#[test]
fn o4_2d_an_invisible_note_at_the_time_of_the_last_mine_keeps_the_lane_out() {
    let chart = o4_chart("#002D1:02\n#00231:01\n#00312:01");
    let runs = o4_runs(&chart, &o4_key2_press(), false);
    let (judgements, session) = &runs[0];
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0], "{judgements:?}");
    assert_eq!(session.score.ex_score(), 2);
    assert_eq!(session.score.bp(), 0);
}

/// O4-2e: O4-2a with KEY1 held over the mine (3900 to 4100 ms): the hit is the only BP and there is no POOR.
#[test]
fn o4_2e_a_mine_hit_in_a_lane_with_an_invisible_note_has_no_free_slot_poor() {
    let chart = o4_chart("#00131:01\n#002D1:02\n#00312:01");
    let mut input = vec![
        o4_key(Lane::Key1, InputKind::Press, 3_900_000),
        o4_key(Lane::Key1, InputKind::Release, 4_100_000),
    ];
    input.extend(o4_key2_press());
    let runs = o4_runs(&chart, &input, false);
    let (judgements, session) = &runs[0];
    assert!(judgements.iter().all(|j| j.0.is_some()), "{judgements:?}");
    assert_eq!(session.score.bp(), 1, "{judgements:?}");
    assert!(
        judgements.iter().any(|j| j.1 == Judge::PGreat && j.0.is_some()),
        "KEY2 is a PGREAT: {judgements:?}"
    );
}

/// O4-2f: O4-2a played by AUTO: KEY2 is a PGREAT and KEY1 has no judgement.
#[test]
fn o4_2f_auto_gets_no_free_slot_judgement_with_an_invisible_note() {
    let chart = o4_chart("#00131:01\n#002D1:02\n#00312:01");
    let runs = o4_runs(&chart, &[], true);
    let (judgements, session) = &runs[0];
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0], "{judgements:?}");
    assert_eq!(session.score.bp(), 0);
}

const O43_END: i64 = 2_400_000;

/// A session with a KEY1 note at 2000 ms (and a KEY2 note at 2000 ms when `two`), the input offset
/// `offset_ms`, and `input` pending. `legacy` selects the rule: LR2 or the default one.
fn o43_session(legacy: bool, offset_ms: i64, two: bool, input: &[InputEvent]) -> GameSession {
    let mut taps = vec![(Lane::Key1, 2_000_000)];
    if two {
        taps.push((Lane::Key2, 2_000_000));
    }
    let chart = taps_chart(&taps);
    let mut session = if legacy {
        legacy_session(chart)
    } else {
        let mut session = session_with_autoplay(chart);
        session.autoplay = None;
        session
    };
    session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, 2);
    session.offsets.input_offset_us = offset_ms * 1_000;
    session.conditional.pending_inputs.extend(input.iter().copied());
    session
}

/// (lane, judge, event time, delta, display time) of the judgement display events of a run.
fn o43_displays(session: &GameSession) -> Vec<(Lane, Judge, i64, i64, i64)> {
    session
        .recent_display_judgements
        .iter()
        .map(|d| {
            (
                d.judgement.lane,
                d.judgement.judge,
                d.judgement.time.0,
                d.judgement.delta.0,
                d.display_time.0,
            )
        })
        .collect()
}

/// The displays of `make` in the three updates; they must be the same in each.
fn o43_runs(end: i64, make: impl Fn() -> GameSession) -> Vec<(Lane, Judge, i64, i64, i64)> {
    let runs = run_in_three_updates(end, make);
    let first = o43_displays(&runs[0].1);
    for (_, session) in &runs[1..] {
        assert_eq!(o43_displays(session), first);
    }
    first
}

/// O4-3a: input offset -50 ms; a Human edge judged at 2000 ms (struck at 2050 ms) is a PGREAT of 2000 ms, delta 0, shown
/// from 2050 ms.
#[test]
fn o4_3a_a_human_judgement_is_shown_from_the_stroke_with_a_negative_offset() {
    let input = [o4_key(Lane::Key1, InputKind::Press, 2_000_000)];
    let displays = o43_runs(O43_END, || o43_session(true, -50, false, &input));
    assert_eq!(displays, vec![(Lane::Key1, Judge::PGreat, 2_000_000, 0, 2_050_000)]);
}

/// O4-3b: offset +50 ms: shown from the judged time.
#[test]
fn o4_3b_a_positive_offset_shows_from_the_judged_time() {
    let input = [o4_key(Lane::Key1, InputKind::Press, 2_000_000)];
    let displays = o43_runs(O43_END, || o43_session(true, 50, false, &input));
    assert_eq!(displays, vec![(Lane::Key1, Judge::PGreat, 2_000_000, 0, 2_000_000)]);
}

/// O4-3c: offset 0.
#[test]
fn o4_3c_no_offset_shows_from_the_judged_time() {
    let input = [o4_key(Lane::Key1, InputKind::Press, 2_000_000)];
    let displays = o43_runs(O43_END, || o43_session(true, 0, false, &input));
    assert_eq!(displays, vec![(Lane::Key1, Judge::PGreat, 2_000_000, 0, 2_000_000)]);
}

/// O4-3d: the recording of O4-3a played again with the offset still -50 ms: shown from 2000 ms, the same judgement.
#[test]
fn o4_3d_a_replay_is_shown_from_the_recorded_time() {
    let input = [o4_key(Lane::Key1, InputKind::Press, 2_000_000)];
    let runs = run_in_three_updates(O43_END, || o43_session(true, -50, false, &input));
    let events = runs[0].1.replay_recorder.events.clone();
    let recorded = o43_displays(&runs[0].1);
    let replayed = o43_runs(O43_END, || {
        let mut session =
            legacy_replay_session(taps_chart(&[(Lane::Key1, 2_000_000)]), events.clone());
        session.offsets.input_offset_us = -50_000;
        session
    });
    assert_eq!(replayed, vec![(Lane::Key1, Judge::PGreat, 2_000_000, 0, 2_000_000)]);
    assert_eq!(
        (recorded[0].1, recorded[0].2, recorded[0].3),
        (replayed[0].1, replayed[0].2, replayed[0].3)
    );
}

/// O4-3e: offset -50 ms, all AUTO: shown from 2000 ms.
#[test]
fn o4_3e_auto_is_shown_from_the_judged_time() {
    let displays = o43_runs(O43_END, || {
        let mut session = o43_session(true, -50, false, &[]);
        session.autoplay = Some(crate::autoplay::AutoplayController::default());
        session
    });
    assert_eq!(displays.len(), 1, "{displays:?}");
    assert_eq!(
        (displays[0].1, displays[0].2, displays[0].4),
        (Judge::PGreat, displays[0].2, displays[0].2)
    );
}

/// O4-3f: offset -50 ms, no input: the miss is shown from its own time.
#[test]
fn o4_3f_a_miss_is_shown_from_its_own_time() {
    let displays = o43_runs(O43_END, || o43_session(true, -50, false, &[]));
    assert_eq!(displays.len(), 1, "{displays:?}");
    assert_eq!(displays[0].1, Judge::Poor);
    assert_eq!(displays[0].4, displays[0].2);
}

/// O4-3g: O4-3a to O4-3e under the default rule: the display times are LR2's.
#[test]
fn o4_3g_the_default_rule_shows_the_same_times() {
    let input = [o4_key(Lane::Key1, InputKind::Press, 2_000_000)];
    for (offset, shown) in [(-50, 2_050_000), (50, 2_000_000), (0, 2_000_000)] {
        let legacy = o43_runs(O43_END, || o43_session(true, offset, false, &input));
        let default = o43_runs(O43_END, || o43_session(false, offset, false, &input));
        assert_eq!(default.len(), 1, "{default:?}");
        assert_eq!((default[0].0, default[0].1, default[0].4), (Lane::Key1, Judge::PGreat, shown));
        assert_eq!(legacy[0].4, default[0].4);
    }
    let runs = run_in_three_updates(O43_END, || o43_session(false, -50, false, &input));
    let events = runs[0].1.replay_recorder.events.clone();
    let replayed = o43_runs(O43_END, || {
        let mut session = o43_session(false, -50, false, &[]);
        session.replay_player = Some(ReplayPlayer { events: events.clone(), ..Default::default() });
        session.replay_judge_rate_percent = 100;
        session
    });
    assert_eq!(replayed[0].4, 2_000_000);
    let auto = o43_runs(O43_END, || {
        let mut session = o43_session(false, -50, false, &[]);
        session.autoplay = Some(crate::autoplay::AutoplayController::default());
        session
    });
    assert_eq!(auto[0].4, auto[0].2);
}

/// O4-3h: offset -50 ms; KEY1 is struck at a judged 2000.4 ms, KEY2 at 2000.8 ms, in 0.4 ms updates (the
/// second edge is polled again at the 2000 ms poll): each is shown from its own stroke, 2050.4 and 2050.8 ms.
#[test]
fn o4_3h_a_repolled_edge_is_shown_from_its_stroke() {
    let input = [
        o4_key(Lane::Key1, InputKind::Press, 2_000_400),
        o4_key(Lane::Key2, InputKind::Press, 2_000_800),
    ];
    let displays = o43_runs(O43_END, || o43_session(true, -50, true, &input));
    let shown = |lane| displays.iter().find(|d| d.0 == lane).map(|d| (d.1, d.4));
    assert_eq!(shown(Lane::Key1), Some((Judge::PGreat, 2_050_400)), "{displays:?}");
    assert_eq!(shown(Lane::Key2), Some((Judge::PGreat, 2_050_800)), "{displays:?}");
}

/// `body` lines of O5's chart `W`: a mine on KEY1 at 0 ms, a KEY2 note at 2000 ms and, when `invisible_slot`
/// is given, an invisible KEY1 note at that slot (1/16 bar = 125 ms) of bar 0.
fn o5_w_chart(invisible_slot: Option<usize>) -> PlayableChart {
    let mut body = String::from("#000D1:02\n#00112:01");
    if let Some(slot) = invisible_slot {
        let pairs: String = (0..16).map(|index| if index == slot { "01" } else { "00" }).collect();
        body.push_str(&format!("\n#00031:{pairs}"));
    }
    o4_chart(&body)
}

fn o5_judged(judgements: &[(Option<NoteId>, Judge, i64, i64)]) -> Vec<(bool, Judge, i64)> {
    judgements.iter().map(|j| (j.0.is_some(), j.1, j.3)).collect()
}

/// O5-2a: the invisible note (125 ms) is passed while the mine-only lane has judged no free slot: the
/// slot is not judged. KEY1 has no judgement, KEY2 is a PGREAT.
#[test]
fn o5_2a_an_invisible_note_passed_before_the_first_free_slot_stops_it() {
    let chart = o5_w_chart(Some(1));
    let runs = o4_runs(&chart, &o4_key2_press_at(2_000_000), false);
    let (judgements, session) = &runs[0];
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0], "{judgements:?}");
    assert_eq!(session.score.ex_score(), 2);
    assert_eq!(session.score.bp(), 0);
}

/// O5-2b: without the invisible note the free slot POOR comes at 200 ms.
#[test]
fn o5_2b_without_an_invisible_note_the_free_slot_poor_comes_at_200ms() {
    let chart = o5_w_chart(None);
    let runs = o4_runs(&chart, &o4_key2_press_at(2_000_000), false);
    let (judgements, session) = &runs[0];
    assert_eq!(o5_judged(judgements), vec![(false, Judge::Poor, 200_000)]);
    assert_eq!(judge_counts(session), [0, 0, 0, 0, 1, 0]);
    assert_eq!(session.score.ex_score(), 0);
    assert_eq!(session.score.bp(), 1);
}

/// O5-2c: the invisible note at 250 ms is after the free slot POOR (200 ms): the slot is judged first, so the note changes nothing.
#[test]
fn o5_2c_an_invisible_note_after_the_first_free_slot_judgement_changes_nothing() {
    let chart = o5_w_chart(Some(2));
    let runs = o4_runs(&chart, &o4_key2_press_at(2_000_000), false);
    let (judgements, session) = &runs[0];
    assert_eq!(o5_judged(judgements), vec![(false, Judge::Poor, 200_000)]);
    assert_eq!(session.score.ex_score(), 0);
    assert_eq!(session.score.bp(), 1);
}

/// O5-2d: KEY1 is pressed at 50 ms (it hits the first free slot) and released at 60 ms: the invisible note
/// at 125 ms then changes nothing. The play is that of the chart without the invisible note.
#[test]
fn o5_2d_a_slot_judged_by_a_press_is_not_stopped_by_a_later_invisible_note() {
    let input = [
        o4_key(Lane::Key1, InputKind::Press, 50_000),
        o4_key(Lane::Key1, InputKind::Release, 60_000),
        o4_key(Lane::Key2, InputKind::Press, 2_000_000),
    ];
    let with = o4_runs(&o5_w_chart(Some(1)), &input, false);
    let without = o4_runs(&o5_w_chart(None), &input, false);
    assert_eq!(o5_judged(&with[0].0), o5_judged(&without[0].0), "{:?}", with[0].0);
    assert_eq!(judge_counts(&with[0].1), judge_counts(&without[0].1));
    assert_eq!(with[0].1.score.ex_score(), without[0].1.score.ex_score());
    assert_eq!(with[0].1.score.bp(), without[0].1.score.bp());
    assert!(!with[0].0.is_empty());
}

/// O5-2e: KEY1 is pressed at 150 ms, after the invisible note: no judgement (no EMPTY POOR either).
#[test]
fn o5_2e_a_press_after_the_invisible_note_has_no_judgement() {
    let input = [
        o4_key(Lane::Key1, InputKind::Press, 150_000),
        o4_key(Lane::Key1, InputKind::Release, 160_000),
        o4_key(Lane::Key2, InputKind::Press, 2_000_000),
    ];
    let runs = o4_runs(&o5_w_chart(Some(1)), &input, false);
    let (judgements, session) = &runs[0];
    assert_eq!(judge_counts(session), [1, 0, 0, 0, 0, 0], "{judgements:?}");
    assert_eq!(session.score.ex_score(), 2);
    assert_eq!(session.score.bp(), 0);
}

/// O7-3's chart: KEY1 has an invisible note and a mine at 2000 ms, KEY2 a note there; bar 1 is 125 ms long
/// and a BPM reflection at 2125 ms takes the judge time back (at 2250 ms it is 2000 ms again).
fn o7_3_chart(mine: bool, invisible: bool) -> PlayableChart {
    let mut body = String::from("#BPM01 -120\n#00102:0.0625\n#00112:01\n#00208:01");
    if invisible {
        body.push_str("\n#00131:01");
    }
    if mine {
        body.push_str("\n#001D1:02");
    }
    o4_chart(&body)
}

/// The judgements of `chart` with `input`, as (has a note, judge, time) of the first run, and EX and BP.
fn o7_3_play(
    chart: &PlayableChart,
    input: &[InputEvent],
) -> (Vec<(Lane, bool, Judge, i64)>, u32, u32) {
    let runs = o4_runs(chart, input, false);
    let (_, session) = &runs[0];
    let mut judgements = Vec::new();
    // The lane of each judgement is not in the run: replay it once to read it.
    let mut replayed = o4_play(chart, input, false);
    let mut audio = TestAudio::default();
    for now in (0..O4_END).step_by(1_000).chain([O4_END]) {
        let frame = advance_at(&mut replayed, &mut audio, now);
        judgements.extend(
            frame.judgements.iter().map(|e| (e.lane, e.note_id.is_some(), e.judge, e.time.0)),
        );
    }
    (judgements, session.score.ex_score(), session.score.bp())
}

/// O7-3a: the invisible note (2000 ms) is passed at the 2000 ms poll, before the BPM reflection takes the
/// judge time back to 1875...2000 ms: the lane stays out of the free slots. KEY1 has no judgement.
#[test]
fn o7_3a_a_reflection_does_not_undo_a_passed_invisible_note() {
    let input = [o4_key(Lane::Key2, InputKind::Press, 2_251_000)];
    let (judgements, ex, bp) = o7_3_play(&o7_3_chart(true, true), &input);
    assert_eq!((ex, bp), (2, 0), "{judgements:?}");
    assert!(judgements.iter().all(|j| j.0 == Lane::Key2), "{judgements:?}");
    assert_eq!(judgements.iter().filter(|j| j.2 == Judge::PGreat).count(), 1, "{judgements:?}");
}

/// O7-3b: without the mine row the lane is the same.
#[test]
fn o7_3b_without_the_mine_the_lane_stays_out_of_the_free_slots() {
    let input = [o4_key(Lane::Key2, InputKind::Press, 2_251_000)];
    let (judgements, ex, bp) = o7_3_play(&o7_3_chart(false, true), &input);
    assert_eq!((ex, bp), (2, 0), "{judgements:?}");
    assert!(judgements.iter().all(|j| j.0 == Lane::Key2), "{judgements:?}");
}

/// O7-3c: without the invisible note the free slot POOR comes (the play of before the change).
#[test]
fn o7_3c_without_the_invisible_note_the_free_slot_poor_comes() {
    let input = [o4_key(Lane::Key2, InputKind::Press, 2_251_000)];
    let (judgements, ex, bp) = o7_3_play(&o7_3_chart(true, false), &input);
    assert!(judgements.iter().any(|j| j.0 == Lane::Key1 && j.2 == Judge::Poor), "{judgements:?}");
    assert_eq!((ex, bp), (0, 1), "{judgements:?}");
}

/// O7-3d: a press on KEY1 at 2001 ms and release at 2010 ms: no judgement on KEY1 (the press hits the mine).
#[test]
fn o7_3d_a_press_on_the_silenced_lane_has_no_judgement() {
    let input = [
        o4_key(Lane::Key1, InputKind::Press, 2_001_000),
        o4_key(Lane::Key1, InputKind::Release, 2_010_000),
        o4_key(Lane::Key2, InputKind::Press, 2_251_000),
    ];
    let (judgements, ex, bp) = o7_3_play(&o7_3_chart(true, true), &input);
    assert!(judgements.iter().all(|j| j.0 == Lane::Key2), "{judgements:?}");
    // The press at 2001 ms is on the mine (a POOR in the score, as in every LR2 mine hit): the BP is 1;
    // it is not a free slot POOR (that one has a judgement event).
    assert_eq!((ex, bp), (2, 1), "{judgements:?}");
}

/// O7-3f: a viewer seek to a time before 2251 ms restarts the lanes: the replay played from there is the
/// replay played from the start.
#[test]
fn o7_3f_a_seek_before_the_reflection_equals_playing_from_the_start() {
    let input = [o4_key(Lane::Key2, InputKind::Press, 2_251_000)];
    let chart = o7_3_chart(true, true);
    let from_start = o7_3_play(&chart, &input);
    let recorded = o4_runs(&chart, &input, false)[0].1.replay_recorder.events.clone();
    for seek in [1_000_000, 2_100_000] {
        let mut session = o4_play(&chart, &[], false);
        session.replay_player =
            Some(ReplayPlayer { events: recorded.clone(), ..Default::default() });
        session.replay_judge_rate_percent = 100;
        prepare_viewer_seek(&mut session, TimeUs(seek));
        let mut audio = TestAudio::default();
        let mut judgements = Vec::new();
        for now in (seek..O4_END).step_by(1_000).chain([O4_END]) {
            let frame = advance_at(&mut session, &mut audio, now);
            judgements.extend(
                frame.judgements.iter().map(|e| (e.lane, e.note_id.is_some(), e.judge, e.time.0)),
            );
        }
        assert_eq!(judgements, from_start.0, "seek {seek}");
        assert_eq!((session.score.ex_score(), session.score.bp()), (from_start.1, from_start.2));
    }
}

fn o4_key2_press_at(time: i64) -> Vec<InputEvent> {
    vec![o4_key(Lane::Key2, InputKind::Press, time)]
}

/// A scratch edge: kind, direction, µs.
type C1Edge = (InputKind, Option<ScratchDirection>, i64);

/// A judgement: note, judge, time difference, event time.
type C1Judgement = (Option<NoteId>, Judge, i64, i64);

const UP: Option<ScratchDirection> = Some(ScratchDirection::Up);
const DOWN: Option<ScratchDirection> = Some(ScratchDirection::Down);

fn c1_input(lane: Lane, edges: &[C1Edge]) -> Vec<InputEvent> {
    edges.iter().map(|&(kind, direction, time)| edge(lane, kind, time, direction)).collect()
}

/// Plays `input` on `chart` as a manual play, as the replay it recorded (main session) and as
/// an independent G-BATTLE opponent's replay, each in the three updates (all at once, every
/// 16.667 ms, every 0.4 ms) and in the update through 1000.999 ms; each has the same judgement
/// counts as the first. Returns that play's counts and judgements.
fn c1_runs(
    chart: &PlayableChart,
    input: &[InputEvent],
    same_in_every_update: bool,
) -> ([u32; 6], Vec<C1Judgement>) {
    const END: i64 = 3_000_000;
    let play = || {
        let mut session = legacy_session(chart.clone());
        session.gauge =
            GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, chart.total_notes);
        session.conditional.pending_inputs.extend(input.iter().copied());
        session
    };
    let updates = |through: bool| -> Vec<Vec<i64>> {
        let mut modes = vec![vec![END]];
        if same_in_every_update {
            modes.push((0..END).step_by(16_667).chain([END]).collect());
            modes.push((0..END).step_by(400).chain([END]).collect());
        }
        if through {
            modes.push(vec![900_000, 1_000_999, END]);
        }
        modes
    };
    let run = |mut session: GameSession, mode: &[i64]| {
        let mut audio = TestAudio::default();
        let mut judgements = Vec::new();
        for &now in mode {
            let frame = advance_at(&mut session, &mut audio, now);
            judgements
                .extend(frame.judgements.iter().map(|e| (e.note_id, e.judge, e.delta.0, e.time.0)));
        }
        (judgements, session)
    };
    let (first, first_session) = run(play(), &[END]);
    let counts = judge_counts(&first_session);
    let events = first_session.replay_recorder.events.clone();
    for mode in updates(true) {
        let (judgements, session) = run(play(), &mode);
        assert_eq!(judge_counts(&session), counts, "manual {mode:?}");
        assert_eq!(judgements, first, "manual {mode:?}");
        let (replayed, session) = run(legacy_replay_session(chart.clone(), events.clone()), &mode);
        assert_eq!(judge_counts(&session), counts, "replay {mode:?}");
        assert_eq!(replayed, first, "replay {mode:?}");
        let (_, host) = run(
            legacy_battle_host_with(
                chart.clone(),
                Some(events.clone()),
                GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, chart.total_notes),
            ),
            &mode,
        );
        let rival = host.opponent.independent.as_ref().expect("opponent");
        assert_eq!(score_counts(&rival.score), counts, "opponent {mode:?}");
    }
    (counts, first)
}

fn c1_tap_chart(lane: Lane) -> PlayableChart {
    taps_chart(&[(lane, 1_000_000)])
}

/// O6-C1a: Up pressed at 1000.2 ms and released at 1000.6 ms: one PGREAT, whether the two edges
/// reach one poll or two. (A press that a later release of its direction removed was lost.)
#[test]
fn o6_c1a_a_scratch_stroke_inside_one_poll_is_a_press() {
    let input = c1_input(
        Lane::Scratch,
        &[(InputKind::Press, UP, 1_000_200), (InputKind::Release, UP, 1_000_600)],
    );
    let (counts, _) = c1_runs(&c1_tap_chart(Lane::Scratch), &input, true);
    assert_eq!(counts, [1, 0, 0, 0, 0, 0]);
}

/// O6-C1b: the same on KEY1 with a KEY1 stroke.
#[test]
fn o6_c1b_a_key_stroke_inside_one_poll_is_a_press() {
    let input = c1_input(
        Lane::Key1,
        &[(InputKind::Press, None, 1_000_200), (InputKind::Release, None, 1_000_600)],
    );
    let (counts, _) = c1_runs(&c1_tap_chart(Lane::Key1), &input, true);
    assert_eq!(counts, [1, 0, 0, 0, 0, 0]);
}

/// O6-C1c: a scratch LN (1000 to 2000 ms) struck at 1000.2 ms and released at 1000.6 ms: the
/// head is judged and the release follows: the same judgements as the press in one poll and the
/// release in the next.
#[test]
fn o6_c1c_a_scratch_ln_stroke_inside_one_poll_judges_the_head_then_the_release() {
    let input = c1_input(
        Lane::Scratch,
        &[(InputKind::Press, UP, 1_000_200), (InputKind::Release, UP, 1_000_600)],
    );
    let (counts, judgements) = c1_runs(&legacy_ln_chart(Lane::Scratch), &input, true);
    assert_eq!(counts.iter().sum::<u32>(), 1, "{judgements:?}");
    assert_ne!(counts[0], 1, "an early release is not a PGREAT: {judgements:?}");
}

/// O6-C1d: Down was held and is released at 1000.2 ms, Up is pressed at 1000.6 ms (one poll): the
/// press only. (Split into two updates it would be the release, then the press.)
#[test]
fn o6_c1d_a_release_and_a_press_of_the_other_direction_in_one_poll_is_the_press() {
    let input = c1_input(
        Lane::Scratch,
        &[
            (InputKind::Press, DOWN, 500_000),
            (InputKind::Release, DOWN, 1_000_200),
            (InputKind::Press, UP, 1_000_600),
        ],
    );
    let (counts, _) = c1_runs(&c1_tap_chart(Lane::Scratch), &input, false);
    // The early press of Down, away from the note, is an EMPTY POOR.
    assert_eq!(counts, [1, 0, 0, 0, 0, 1]);
}

/// O6-C1e: Down stays held; Up is pressed at 1000.2 ms and released at 1000.6 ms: the press is
/// judged and the release is not (the LN is completed by the held Down).
#[test]
fn o6_c1e_a_release_while_the_other_direction_is_held_is_not_judged() {
    let input = c1_input(
        Lane::Scratch,
        &[
            (InputKind::Press, DOWN, 500_000),
            (InputKind::Press, UP, 1_000_200),
            (InputKind::Release, UP, 1_000_600),
            (InputKind::Release, DOWN, 2_100_000),
        ],
    );
    let (counts, judgements) = c1_runs(&legacy_ln_chart(Lane::Scratch), &input, false);
    // The early press of Down, away from the note, is an EMPTY POOR; the LN is completed.
    assert_eq!(counts, [1, 0, 0, 0, 0, 1], "{judgements:?}");
}

/// O6-C1f: Up pressed at 1000.2, released at 1000.4, pressed again at 1000.6 (one poll): one press
/// and no release (the key is down after the poll).
#[test]
fn o6_c1f_a_stroke_and_a_press_again_in_one_poll_is_one_press_and_no_release() {
    let input = c1_input(
        Lane::Scratch,
        &[
            (InputKind::Press, UP, 1_000_200),
            (InputKind::Release, UP, 1_000_400),
            (InputKind::Press, UP, 1_000_600),
            (InputKind::Release, UP, 2_100_000),
        ],
    );
    let (counts, judgements) = c1_runs(&legacy_ln_chart(Lane::Scratch), &input, false);
    assert_eq!(counts, [1, 0, 0, 0, 0, 0], "{judgements:?}");
}

/// The LR2 poll covers every lane of a keyboard mode, not only the sixteen of
/// OpenLR2: a press on KEY15 and on a wheel lane is judged.
#[test]
fn legacy_poll_judges_the_lanes_of_a_keyboard_mode() {
    for lane in [Lane::Key15, Lane::Key30, Lane::WheelUp] {
        let mut chart = taps_chart(&[(lane, 1_000_000)]);
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K48);
        chart.total_notes = 1;
        let mut session = legacy_session(chart);
        session.replay_player = Some(ReplayPlayer {
            events: vec![ReplayEvent {
                applied_after: None,
                lane,
                kind: InputKind::Press,
                time: TimeUs(1_000_000),
                device_kind: Default::default(),
                scratch_direction: None,
            }],
            ..Default::default()
        });
        advance_at(&mut session, &mut TestAudio::default(), 1_100_000);
        assert_eq!(judge_counts(&session), [1, 0, 0, 0, 0, 0], "{lane:?}");
    }
}
