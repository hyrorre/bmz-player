//! The notes BATTLE copies to the second side keep their IDs in every branch of a dynamic
//! `#CONDITIONAL`, and never have the ID of a first side note (issue #324).

use std::collections::HashMap;

use bmz_core::input::InputKind;
use bmz_core::judge::Judge;
use bmz_core::replay::ReplayEvent;
use bmz_gameplay::replay::ReplayPlayer;
use bmz_gameplay::session::{GameSession, advance_session_frame};

use super::cases_04::{register_temp_bms, replay_opponent};
use super::*;

const HEAD: &str = "#BPM 120\n#WAV01 a.wav\n";

/// The three update intervals (µs).
const STEPS: [i64; 3] = [1_000, 16_667, 33_333];

const RULES: [RuleMode; 2] = [RuleMode::Lr2, RuleMode::Beatoraja];

/// The plays that copy the first side to the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Battle {
    Double,
    AutoScratch,
    /// G-BATTLE without an opponent.
    Ghost,
}

const BATTLES: [Battle; 3] = [Battle::Double, Battle::AutoScratch, Battle::Ghost];

fn battle_options(battle: Battle) -> PlaySessionOptions {
    let mut options = PlaySessionOptions::default();
    match battle {
        Battle::Double => options.double_option = DoubleOption::Battle,
        Battle::AutoScratch => options.double_option = DoubleOption::BattleAutoScratch,
        Battle::Ghost => options.session_mode = SessionMode::GBattle,
    }
    options
}

/// The chart of symptom 4: the branch adds notes to KEY7.
fn branch_chart() -> String {
    format!(
        "{HEAD}#00011:0001010101000000\n#CONDITIONAL 0.75\n#WHEN SCORE>=0\n#00119:01010101\n\
         #DEFAULT\n#ENDCONDITIONAL\n"
    )
}

/// The slots of a measure of `line`.
const SLOTS: usize = 20_000;

/// A channel line of `SLOTS` objects, with the `(slot, value)` objects set.
fn line(bar: u32, channel: &str, objects: &[(usize, &str)]) -> String {
    let mut data = vec!["00"; SLOTS];
    for &(slot, value) in objects {
        data[slot] = value;
    }
    format!("#{bar:03}{channel}:{}", data.concat())
}

/// The slot of a millisecond (2000 ms a measure at 120 BPM).
fn slot_of_ms(ms: f64) -> usize {
    (ms * 10.0).round() as usize
}

/// The chart of symptom 2: a mine on KEY2 before a branch adds notes to KEY7.
fn mine_chart() -> String {
    format!(
        "{HEAD}{}\n{}\n#CONDITIONAL 0.75\n#WHEN SCORE>=0\n#00119:0101\n#DEFAULT\n\
         #ENDCONDITIONAL\n#00213:01\n",
        line(0, "D2", &[(slot_of_ms(1520.0), "0A")]),
        line(0, "11", &[(slot_of_ms(100.0), "01")]),
    )
}

/// A prepared play of a chart; the chart file lives as long as this.
struct Play {
    session: GameSession,
    path: std::path::PathBuf,
}

impl Drop for Play {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn play(text: &str, rule: RuleMode, options: PlaySessionOptions) -> Play {
    let (path, library_db, chart_id) = register_temp_bms(text);
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = rule;
    let prepared =
        load_prepared_play_session_for_chart(&library_db, chart_id, &profile, options).unwrap();
    Play { session: prepared.session, path }
}

fn preload(text: &str, rule: RuleMode, mut options: PlaySessionOptions) -> PreloadedPlaySession {
    let (path, library_db, chart_id) = register_temp_bms(text);
    options.rule_mode = rule;
    let preloaded = preload_play_session_for_chart(&library_db, chart_id, options).unwrap();
    std::fs::remove_file(path).unwrap();
    preloaded
}

#[derive(Default)]
struct Outcome {
    judges: Vec<(Lane, Judge)>,
    mine_lanes: Vec<Lane>,
}

/// Updates the session every `step` µs from 0, and at `until`.
fn run(session: &mut GameSession, until: i64, step: i64) -> Outcome {
    let mut audio = bmz_audio_contract::queue::ScheduledSoundQueue::new();
    let mut outcome = Outcome::default();
    let mut now = 0;
    loop {
        session.audio_clock.pause_at(TimeUs(now));
        let frame = advance_session_frame(session, &mut audio);
        outcome.judges.extend(frame.judgements.iter().map(|event| (event.lane, event.judge)));
        outcome.mine_lanes.extend(frame.mine_hits.iter().map(|hit| hit.lane));
        if now >= until {
            return outcome;
        }
        now = (now + step).min(until);
    }
}

fn evaluation_time(session: &GameSession) -> i64 {
    session.chart.metadata.conditional_evaluation_times[0].0
}

fn lane(chart: &PlayableChart, lane: Lane) -> Vec<(NoteKind, i64)> {
    chart.lane_notes[lane.index()].iter().map(|note| (note.kind, note.time.0)).collect()
}

fn assert_unique_ids(chart: &PlayableChart, context: &str) {
    let mut seen = HashSet::new();
    for note in chart.lane_notes.iter().flatten() {
        assert!(seen.insert(note.id), "{context}: {note:?}");
    }
}

/// The first side lane a second side lane is copied from.
fn source_lane(second: Lane) -> Lane {
    KeyMode::K7
        .active_lanes()
        .iter()
        .copied()
        .find(|&first| KeyMode::K14.flipped_lane(first) == second)
        .unwrap()
}

fn second_side_notes(chart: &PlayableChart) -> impl Iterator<Item = &bmz_chart::model::NoteEvent> {
    chart.lane_notes.iter().flatten().filter(|note| KeyMode::K14.is_second_player(note.lane))
}

fn first_side_notes(chart: &PlayableChart) -> impl Iterator<Item = &bmz_chart::model::NoteEvent> {
    chart.lane_notes.iter().flatten().filter(|note| !KeyMode::K14.is_second_player(note.lane))
}

fn second_side_ids(chart: &PlayableChart) -> Vec<(Lane, NoteKind, TimeUs, NoteId)> {
    second_side_notes(chart).map(|note| (note.lane, note.kind, note.time, note.id)).collect()
}

/// Checks that the second side has exactly one copy of every first side note, on its lane, and
/// returns the source ID of every copy ID.
fn assert_copies(chart: &PlayableChart, context: &str) -> HashMap<NoteId, NoteId> {
    assert_unique_ids(chart, context);
    let mut uncopied: HashSet<NoteId> = first_side_notes(chart).map(|note| note.id).collect();
    let mut sources = HashMap::new();
    for copy in second_side_notes(chart) {
        let mut matching = chart.lane_notes[source_lane(copy.lane).index()]
            .iter()
            .filter(|note| (note.kind, note.time) == (copy.kind, copy.time));
        let source = matching.next().unwrap_or_else(|| panic!("{context}: no source of {copy:?}"));
        assert!(matching.next().is_none(), "{context}: several sources of {copy:?}");
        assert!(uncopied.remove(&source.id), "{context}: several copies of {source:?}");
        sources.insert(copy.id, source.id);
    }
    assert!(uncopied.is_empty(), "{context}: no copy of {uncopied:?}");
    sources
}

#[test]
fn battle_copies_refer_to_the_copies_of_what_their_sources_refer_to() {
    let text = "#PLAYER 1\n#BPM 120\n#RANK 2\n#WAV01 k.wav\n#WAV02 a.wav\n#LNOBJ ZZ\n\
                #001SG:0101\n#00116:00010000\n#00211:01\n#00312:010000ZZ\n#002D3:02\n#00234:01\n#00419:01\n";
    for rule in RULES {
        for battle in BATTLES {
            let context = format!("{rule:?} {battle:?}");
            let preloaded = preload(text, rule, battle_options(battle));
            let chart = &preloaded.chart;
            assert_eq!(chart.layout_key_mode().raw(), KeyMode::K14, "{context}");
            for kind in [
                NoteKind::Tap,
                NoteKind::LongStart,
                NoteKind::LongEnd,
                NoteKind::Mine,
                NoteKind::Invisible,
            ] {
                assert!(
                    second_side_notes(chart).any(|note| note.kind == kind),
                    "{context}: {kind:?}"
                );
            }
            let sources_of = assert_copies(chart, &context);

            let pairs: Vec<_> = chart
                .long_notes
                .iter()
                .filter(|pair| KeyMode::K14.is_second_player(pair.lane))
                .collect();
            assert!(!pairs.is_empty(), "{context}");
            for copy in pairs {
                let source = chart
                    .long_notes
                    .iter()
                    .find(|pair| {
                        pair.lane == source_lane(copy.lane) && pair.start_time == copy.start_time
                    })
                    .unwrap();
                assert_eq!(sources_of[&copy.start_note_id], source.start_note_id, "{context}");
                assert_eq!(sources_of[&copy.end_note_id], source.end_note_id, "{context}");
            }

            let zones = &chart.metadata.free_zones;
            let (copies, sources): (Vec<_>, Vec<_>) =
                zones.iter().partition(|zone| KeyMode::K14.is_second_player(zone.lane));
            assert_eq!(copies.len(), sources.len(), "{context}");
            // BATTLE AS plays the scratch lanes by AUTO and takes their zones away.
            if battle != Battle::AutoScratch {
                assert!(!copies.is_empty(), "{context}");
            }
            for (copy, source) in copies.iter().zip(&sources) {
                assert_eq!(sources_of[&copy.note_id], source.note_id, "{context}");
                assert!(!source.inner_notes.is_empty(), "{context}");
                let inner: Vec<_> = copy.inner_notes.iter().map(|id| sources_of[id]).collect();
                assert_eq!(inner, source.inner_notes, "{context}");
            }

            if rule == RuleMode::Lr2 {
                let times = chart.metadata.legacy_note_ms.as_ref().expect("LR2 note times");
                let mut checked = 0;
                for copy in second_side_notes(chart) {
                    let source = sources_of[&copy.id];
                    assert_eq!(
                        times.get(&copy.id).map(|ms| ms.to_bits()),
                        times.get(&source).map(|ms| ms.to_bits()),
                        "{context}: {copy:?}"
                    );
                    checked += usize::from(times.contains_key(&copy.id));
                }
                assert!(checked > 0, "{context}");
            }
        }
    }
}

#[test]
fn a_branch_keeps_the_first_side_notes_of_a_battle() {
    let text = branch_chart();
    let cases = BATTLES
        .map(|battle| (RuleMode::Lr2, battle))
        .into_iter()
        .chain([(RuleMode::Beatoraja, Battle::Double)]);
    for (rule, battle) in cases {
        for step in STEPS {
            let context = format!("{rule:?} {battle:?} {step}");
            let mut play = play(&text, rule, battle_options(battle));
            let until = evaluation_time(&play.session) + 100_000;
            run(&mut play.session, until, step);
            let session = &play.session;
            assert_eq!(session.conditional.decisions[0].branch, 0, "{context}");
            let chart = &session.chart;
            for key in [Lane::Key1, Lane::Key7, Lane::Key8, Lane::Key14] {
                assert_eq!(lane(chart, key).len(), 4, "{context}: {key:?}");
            }
            assert_eq!(lane(chart, Lane::Key7), lane(chart, Lane::Key14), "{context}");
            if rule == RuleMode::Lr2 {
                let times: Vec<_> = lane(chart, Lane::Key7).iter().map(|note| note.1).collect();
                assert_eq!(times, [2_000_000, 2_500_000, 3_000_000, 3_500_000], "{context}");
            }
            let total = if battle == Battle::Ghost { 8 } else { 16 };
            assert_eq!(session.scored_total_notes, total, "{context}");
        }
    }
}

#[test]
fn a_branch_keeps_a_tap_inside_a_started_long_note_on_the_second_side() {
    let head = "#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n#WAV03 c.wav\n#BPM01 180\n#STOP01 96\n";
    let common = "#00004:00\n#00056:0001\n#00102:0.001\n#00116:00000001\n#00202:0.001\n\
                  #00256:01\n#00216:0001000000000000\n#00418:01\n#00316:01\n";
    let when = "#00512:01\n#00619:0101\n";
    let dynamic = format!(
        "{head}{common}#CONDITIONAL 0.75\n#WHEN SCORE>=0\n{when}#DEFAULT\n#00512:01\n\
         #ENDCONDITIONAL\n"
    );
    let fixed = format!("{head}{common}{when}");
    let mut options = battle_options(Battle::Double);
    options.autoplay = true;

    let mut written = play(&fixed, RuleMode::Lr2, options.clone());
    run(&mut written.session, 2_100_000, 1_000);
    let mut play = play(&dynamic, RuleMode::Lr2, options);
    run(&mut play.session, 2_100_000, 1_000);

    let chart = &play.session.chart;
    assert_eq!(play.session.conditional.decisions[0].branch, 0);
    let first = lane(chart, Lane::Scratch);
    let second = lane(chart, Lane::Scratch2);
    assert_eq!(first, second);
    assert_eq!(second.iter().filter(|&&note| note == (NoteKind::Tap, 2_001_500)).count(), 1);
    assert_eq!(first, lane(&written.session.chart, Lane::Scratch));
}

#[test]
fn a_mine_hit_before_a_branch_is_not_hit_again_on_the_second_side() {
    let text = mine_chart();
    for step in STEPS {
        let mut play = play(&text, RuleMode::Lr2, battle_options(Battle::Double));
        play.session.replay_player =
            Some(ReplayPlayer { events: mine_presses(), ..Default::default() });
        let outcome = run(&mut play.session, 3_500_000, step);
        let hits = |lane| outcome.mine_lanes.iter().filter(|&&hit| hit == lane).count();
        assert_eq!((hits(Lane::Key9), hits(Lane::Key2)), (1, 1), "{step}");
    }
}

/// KEY2 and KEY9 held from before the mine to after the evaluation.
fn mine_presses() -> Vec<ReplayEvent> {
    let edge = |lane, kind, time| ReplayEvent {
        applied_after: None,
        lane,
        kind,
        time: TimeUs(time),
        device_kind: Default::default(),
        scratch_direction: None,
    };
    vec![
        edge(Lane::Key2, InputKind::Press, 1_499_000),
        edge(Lane::Key9, InputKind::Press, 1_499_000),
        edge(Lane::Key2, InputKind::Release, 3_000_000),
        edge(Lane::Key9, InputKind::Release, 3_000_000),
    ]
}

#[test]
fn a_branch_keeps_one_tap_inside_a_started_free_zone_on_the_second_side() {
    let text = format!(
        "{HEAD}#000SG:0001\n#001SG:0001\n#00116:01\n#CONDITIONAL 0.75\n#WHEN SCORE>=0\n\
         #00219:0101\n#DEFAULT\n#ENDCONDITIONAL\n"
    );
    for step in STEPS {
        let mut play = play(&text, RuleMode::Lr2, battle_options(Battle::Double));
        run(&mut play.session, 1_600_000, step);
        assert_eq!(play.session.conditional.decisions[0].branch, 0, "{step}");
        let chart = &play.session.chart;
        for scratch in [Lane::Scratch, Lane::Scratch2] {
            let taps = lane(chart, scratch)
                .iter()
                .filter(|&&note| note == (NoteKind::Tap, 2_000_000))
                .count();
            assert_eq!(taps, 1, "{step}: {scratch:?}");
        }
        assert_eq!(lane(chart, Lane::Scratch), lane(chart, Lane::Scratch2), "{step}");
        let zone =
            chart.metadata.free_zones.iter().find(|zone| zone.lane == Lane::Scratch2).unwrap();
        let tap = chart.lane_notes[Lane::Scratch2.index()]
            .iter()
            .find(|note| note.kind == NoteKind::Tap)
            .unwrap();
        assert_eq!(zone.inner_notes, [tap.id], "{step}");
    }
}

#[test]
fn battle_copy_ids_are_the_same_in_every_branch() {
    // The branch adds notes to a lane after those of the common notes, or before them. The second
    // moves every copy in the order of the lanes.
    let earlier_lane = format!(
        "{HEAD}#00019:0001010101000000\n#CONDITIONAL 0.75\n#WHEN SCORE>=0\n#00111:01010101\n\
         #DEFAULT\n#ENDCONDITIONAL\n"
    );
    for (case, text) in [branch_chart(), earlier_lane].iter().enumerate() {
        for (rule, battle) in RULES.into_iter().flat_map(|rule| BATTLES.map(|b| (rule, b))) {
            let context = format!("{case} {rule:?} {battle:?}");
            let mut play = play(text, rule, battle_options(battle));
            let before = second_side_ids(&play.session.chart);
            assert_eq!(before.len(), 4, "{context}");
            let until = evaluation_time(&play.session) + 100_000;
            run(&mut play.session, until, 1_000);
            let chart = &play.session.chart;
            let after = second_side_ids(chart);
            assert_eq!(after.len(), 8, "{context}");
            for note in &before {
                assert!(after.contains(note), "{context}: {note:?} {after:?}");
            }
            assert_copies(chart, &context);
        }
    }
}

/// The second side of D-BATTLE with a per note arrangement. The IDs of the copies must not change
/// it on a static chart.
#[test]
fn the_second_side_arrangement_of_a_static_chart_is_unchanged() {
    let text = format!(
        "{HEAD}#00111:01000000000001000000000001000000\n\
         #00112:00010000000000010000000000010000\n\
         #00113:00000100000000000100000000000100\n\
         #00114:00000001000000000001000000000001\n\
         #00115:01000000010000000100000001000000\n\
         #00118:00000100000001000000010000000100\n\
         #00119:00010000000100000001000000010000\n\
         #00131:01000000000000000000000001000000\n\
         #00211:0101010101010101\n\
         #00231:0100010001000100\n"
    );
    for (rule, expected) in
        [(RuleMode::Beatoraja, ARRANGED_BEATORAJA), (RuleMode::Lr2, ARRANGED_LR2)]
    {
        let options = PlaySessionOptions {
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::SRandom,
            arrange_seed: Some(1),
            arrange_seed_2p: Some(1),
            ..battle_options(Battle::Double)
        };
        let preloaded = preload(&text, rule, options);
        let actual: Vec<_> = second_side_notes(&preloaded.chart)
            .map(|note| format!("{:?} {:?} {}", note.lane, note.kind, note.time.0))
            .collect();
        assert_eq!(actual.join("\n"), expected.trim(), "{rule:?}");
    }
}

const ARRANGED_BEATORAJA: &str = "\
Key8 Tap 2500000\n\
Key8 Tap 2750000\n\
Key8 Tap 3125000\n\
Key8 Tap 3625000\n\
Key8 Tap 5500000\n\
Key8 Invisible 5500000\n\
Key9 Tap 2125000\n\
Key9 Tap 3750000\n\
Key9 Tap 5250000\n\
Key9 Tap 5750000\n\
Key10 Tap 2250000\n\
Key10 Tap 2750000\n\
Key10 Tap 2875000\n\
Key11 Tap 2625000\n\
Key11 Tap 3000000\n\
Key11 Tap 3250000\n\
Key11 Tap 3625000\n\
Key11 Tap 4250000\n\
Key12 Tap 2000000\n\
Key12 Tap 3000000\n\
Key12 Tap 3125000\n\
Key12 Tap 3500000\n\
Key12 Invisible 3500000\n\
Key12 Tap 4500000\n\
Key12 Invisible 4500000\n\
Key13 Tap 2000000\n\
Key13 Invisible 2000000\n\
Key13 Tap 2125000\n\
Key13 Tap 2250000\n\
Key13 Tap 3875000\n\
Key13 Tap 4000000\n\
Key13 Invisible 4000000\n\
Key13 Tap 4750000\n\
Key13 Tap 5000000\n\
Key13 Invisible 5000000\n\
Key14 Tap 2375000\n\
Key14 Tap 3500000\n\
Key14 Tap 3750000";
const ARRANGED_LR2: &str = "\
Key8 Invisible 2000000\n\
Key8 Tap 2500000\n\
Key8 Tap 2750000\n\
Key8 Tap 3125000\n\
Key8 Invisible 3500000\n\
Key8 Tap 3625000\n\
Key8 Invisible 4000000\n\
Key8 Invisible 4500000\n\
Key8 Invisible 5000000\n\
Key8 Tap 5500000\n\
Key8 Invisible 5500000\n\
Key9 Tap 2125000\n\
Key9 Tap 3750000\n\
Key9 Tap 5250000\n\
Key9 Tap 5750000\n\
Key10 Tap 2250000\n\
Key10 Tap 2750000\n\
Key10 Tap 2875000\n\
Key11 Tap 2625000\n\
Key11 Tap 3000000\n\
Key11 Tap 3250000\n\
Key11 Tap 3625000\n\
Key11 Tap 4250000\n\
Key12 Tap 2000000\n\
Key12 Tap 3000000\n\
Key12 Tap 3125000\n\
Key12 Tap 3500000\n\
Key12 Tap 4500000\n\
Key13 Tap 2000000\n\
Key13 Tap 2125000\n\
Key13 Tap 2250000\n\
Key13 Tap 3875000\n\
Key13 Tap 4000000\n\
Key13 Tap 4750000\n\
Key13 Tap 5000000\n\
Key14 Tap 2375000\n\
Key14 Tap 3500000\n\
Key14 Tap 3750000";

#[test]
fn extra_notes_and_battle_copies_have_different_ids() {
    let text = "#TITLE Extra Note\n#BPM 150\n#WAV01 piano.wav\n#00111:01000100\n\
                #00211:01000100\n#00319:01\n#00101:00010001\n#00201:00010001\n";
    for rule in RULES {
        for battle in [Battle::Ghost, Battle::Double] {
            let context = format!("{rule:?} {battle:?}");
            let without = preload(text, rule, battle_options(battle));
            let mut options = battle_options(battle);
            options.assist.extra_note_depth = 1;
            let with = preload(text, rule, options);
            let first_side = |chart: &PlayableChart| {
                chart
                    .lane_notes
                    .iter()
                    .flatten()
                    .filter(|note| !KeyMode::K14.is_second_player(note.lane))
                    .count()
            };
            assert!(first_side(&with.chart) > first_side(&without.chart), "{context}");
            assert_unique_ids(&with.chart, &context);
            if battle == Battle::Ghost {
                // The copy is made before EXTRA NOTE, which only the player gets.
                assert_eq!(
                    second_side_notes(&with.chart).count(),
                    first_side(&without.chart),
                    "{context}"
                );
            } else {
                // The copy includes the extra notes.
                assert_copies(&with.chart, &context);
                assert_eq!(
                    second_side_notes(&with.chart).count(),
                    first_side(&with.chart),
                    "{context}"
                );
            }
        }
    }
}

#[test]
fn a_branch_keeps_both_sides_beside_an_opponent() {
    let text = branch_chart();
    let options = || PlaySessionOptions {
        session_mode: SessionMode::GBattle,
        battle_opponent: Some(replay_opponent(ReplayPlayer::default())),
        ..Default::default()
    };
    for rule in RULES {
        for step in STEPS {
            let context = format!("{rule:?} {step}");
            let mut play = play(&text, rule, options());
            let before = second_side_ids(&play.session.chart);
            assert_eq!(before.len(), 4, "{context}");
            let until = evaluation_time(&play.session) + 100_000;
            run(&mut play.session, until, step);
            assert_eq!(play.session.conditional.decisions[0].branch, 0, "{context}");
            let chart = &play.session.chart;
            for key in [Lane::Key1, Lane::Key7, Lane::Key8, Lane::Key14] {
                assert_eq!(lane(chart, key).len(), 4, "{context}: {key:?}");
            }
            let after = second_side_ids(chart);
            assert!(before.iter().all(|note| after.contains(note)), "{context}: {after:?}");
            assert_copies(chart, &context);
        }
    }
}

#[test]
fn a_replay_of_a_battle_with_a_branch_gives_the_recorded_result() {
    use crate::storage::replay::{ReplayFile, ReplayInputs};
    use bmz_core::input::{InputDeviceKind, InputEvent, InputSource};

    let (path, library_db, chart_id) = register_temp_bms(&mine_chart());
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    let load = |options| {
        load_prepared_play_session_for_chart(&library_db, chart_id, &profile, options)
            .unwrap()
            .session
    };

    let mut live = load(battle_options(Battle::Double));
    let mut audio = bmz_audio_contract::queue::ScheduledSoundQueue::new();
    let mut recorded = Outcome::default();
    let mut advance = |session: &mut GameSession, time: i64, outcome: &mut Outcome| {
        session.audio_clock.pause_at(TimeUs(time));
        let frame = advance_session_frame(session, &mut audio);
        outcome.judges.extend(frame.judgements.iter().map(|event| (event.lane, event.judge)));
        outcome.mine_lanes.extend(frame.mine_hits.iter().map(|hit| hit.lane));
    };
    advance(&mut live, 0, &mut recorded);
    for event in mine_presses() {
        live.conditional.pending_inputs.push(InputEvent {
            lane: event.lane,
            kind: event.kind,
            time: event.time,
            source: InputSource::Human,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        });
        advance(&mut live, event.time.0 + 500, &mut recorded);
    }
    advance(&mut live, 3_500_000, &mut recorded);
    assert_eq!(recorded.mine_lanes.len(), 2, "{:?}", recorded.mine_lanes);

    let file = ReplayFile::new_with_policy(
        [0; 32],
        crate::ln_policy::LnScorePolicy::ForceLn,
        crate::select_options::DoubleOptionScoreBucket::Battle,
        0,
        None,
        ArrangeOption::Normal,
        ArrangeOption::Normal,
        None,
        None,
        ReplayInputs {
            events: live.replay_recorder.events.clone(),
            ready_holds: Vec::new(),
            kaleid: Some(bmz_chart::kaleid::KaleidPlayEvidence {
                evaluations: live.conditional.evaluations.clone(),
                branches: live.conditional.decisions.clone(),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .with_branch_decisions(Some(live.conditional.decisions.clone()));
    let dir = tempfile::tempdir().unwrap();
    let replay_path = dir.path().join("battle.bmzreplay");
    crate::storage::replay::save_replay(&replay_path, &file).unwrap();
    let loaded = crate::storage::replay::load_replay(&replay_path).unwrap();

    for step in STEPS {
        let mut replay = load(PlaySessionOptions {
            replay_player: Some(loaded.player()),
            double_option: loaded.double_option(),
            ..Default::default()
        });
        let outcome = run(&mut replay, 3_500_000, step);
        assert_eq!(outcome.judges, recorded.judges, "{step}");
        assert_eq!(outcome.mine_lanes.len(), recorded.mine_lanes.len(), "{step}");
        assert_eq!(replay.score.ex_score(), live.score.ex_score(), "{step}");
        assert_eq!(replay.conditional.decisions, live.conditional.decisions, "{step}");
    }
    std::fs::remove_file(path).unwrap();
}

/// The IDs EXTRA NOTE gives are not those of the notes another branch adds.
#[test]
fn a_branch_keeps_its_notes_beside_extra_notes() {
    let text = "#PLAYER 1\n#BPM 120\n#RANK 2\n#TOTAL 200\n#WAV01 a.wav\n#WAV02 b.wav\n\
                #WAV03 c.wav\n#00015:01000000\n#00211:0101\n#00311:01\n#00001:00010203\n\
                #CONDITIONAL 1\n#WHEN SCORE>=0\n#00219:0101\n#DEFAULT\n#ENDCONDITIONAL\n";
    // The lead-in moves the notes by 2 s with LR2 and by 1 s with beatoraja.
    for (rule, times) in
        [(RuleMode::Lr2, [6_000_000, 7_000_000]), (RuleMode::Beatoraja, [5_000_000, 6_000_000])]
    {
        for battle in BATTLES {
            let context = format!("{rule:?} {battle:?}");
            let mut options = battle_options(battle);
            let count = |chart: &PlayableChart| chart.lane_notes.iter().flatten().count();
            let without = count(&preload(text, rule, options.clone()).chart);
            options.assist.extra_note_depth = 3;
            let mut play = play(text, rule, options);
            assert!(count(&play.session.chart) > without, "{context}");
            let until = evaluation_time(&play.session) + 100_000;
            run(&mut play.session, until, 1_000);
            let chart = &play.session.chart;
            assert_eq!(play.session.conditional.decisions[0].branch, 0, "{context}");
            for key in [Lane::Key7, Lane::Key14] {
                for time in times {
                    assert!(
                        lane(chart, key).contains(&(NoteKind::Tap, time)),
                        "{context}: {key:?} {time} in {:?}",
                        lane(chart, key)
                    );
                }
            }
            assert_unique_ids(chart, &context);
        }
    }
}
