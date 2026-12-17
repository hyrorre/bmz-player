//! LR2 AUTO: an HLN inside a FREE ZONE is an inner note, so its end adds nothing to the score or
//! to the LR2 processed-note count, both in full playback and after a viewer seek.
use bmz_chart::model::LongNoteMode;
use bmz_core::clear::GaugeType;
use bmz_core::lane::KeyMode;
use bmz_core::time::TimeUs;

use super::legacy::{advance_at, judge_counts};
use super::*;
use crate::judge::window::judge_windows_for_keymode_and_rule_mode;

fn chart_of(mode: LongNoteMode, zone: bool) -> PlayableChart {
    let sg = if zone { "#001SG:01\n#003SG:01\n" } else { "" };
    let text = format!(
        "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n{sg}#00116:00010001\n#00156:00000101\n\
         #00216:00010000\n#00256:00000101\n#00211:01010101\n#00311:01\n#00513:01\n"
    );
    let mut chart = super::legacy_auto::import_lr2_k7("lr2_hln_zone.bms", &text);
    chart.metadata.long_note_mode = mode;
    chart
}

fn lr2_session(chart: PlayableChart) -> GameSession {
    let windows = judge_windows_for_keymode_and_rule_mode(KeyMode::K7, RuleMode::Lr2);
    let mut session = session_with_autoplay(chart);
    session.rule_mode = RuleMode::Lr2;
    session.primary_key_mode = KeyMode::K7;
    session.base_judge_windows = windows;
    session.base_judge_window = windows.note;
    session.judge = JudgeEngine::new_with_window_set(windows, RuleMode::Lr2)
        .with_chart_index(Arc::clone(&session.chart));
    session.autoplay = Some(AutoplayController::default());
    session.gauge = GaugeState::new(GaugeType::Hard, 160.0, session.chart.total_notes);
    session
}

type Outcome = (PlayState, [u32; 6], u32, String, Option<u32>, bool);

fn play(mut session: GameSession, from: i64, step: i64) -> Outcome {
    let mut audio = TestAudio::default();
    let mut now = from;
    while now <= 17_000_000 && session.state != PlayState::Finished {
        advance_at(&mut session, &mut audio, now);
        now += step;
    }
    (
        session.state,
        judge_counts(&session),
        session.score.ex_score(),
        format!("{:.4}", session.gauge.current().value),
        session.judge.legacy_note_current_for_test(),
        session.judge.is_exhausted(&session.chart),
    )
}

#[test]
fn lr2_hln_inside_a_free_zone_is_not_scored_and_a_seek_matches_the_play_from_the_start() {
    let chart = chart_of(LongNoteMode::Hln, true);
    assert_eq!(chart.total_notes, 7);
    for step in [16_667, 1_000] {
        let full = play(lr2_session(chart.clone()), 0, step);
        // The scored notes are the 7 of `total_notes`: the zone, not its inner HLNs.
        assert_eq!(full.1, [7, 0, 0, 0, 0, 0], "step {step}");
        assert_eq!((full.2, full.4, full.5), (14, Some(7), true), "step {step}");
        for seek in [
            1_000_000, 2_000_000, 2_001_000, 2_700_000, 3_000_001, 3_250_000, 3_600_000, 5_250_000,
            6_000_000, 6_001_000, 7_000_000, 9_000_000,
        ] {
            let mut session = lr2_session(chart.clone());
            prepare_viewer_seek(&mut session, TimeUs(seek));
            assert_eq!(play(session, seek, step), full, "step {step} seek {seek}");
        }
    }
}
