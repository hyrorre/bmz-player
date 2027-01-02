//! A measuring play says nothing about a note nobody pressed, also when the
//! input that comes first after its BAD window is what finds it (LR2).
use super::*;

fn engine(ignore_missed_notes: bool) -> (JudgeEngine, i64) {
    let window =
        crate::judge::window::note_judge_window_for_rule_mode(RuleKeyMode::K7, RuleMode::Lr2);
    let mut engine = JudgeEngine::new_with_rule_mode(window, RuleMode::Lr2);
    engine.ignore_missed_notes = ignore_missed_notes;
    // The first whole millisecond after the late end of BAD.
    (engine, 1_000_000 + window.bad_slow_us + 1_000)
}

fn judged(outcome: &JudgeOutcome) -> Vec<Judge> {
    outcome.events.iter().map(|event| event.judge).collect()
}

#[test]
fn a_press_just_after_an_unpressed_note_is_judged_and_says_no_miss() {
    for (ignore, expected) in [(true, Judge::PGreat), (false, Judge::Poor)] {
        let (mut engine, late) = engine(ignore);
        let chart = chart_with_two_taps(TimeUs(1_000_000), TimeUs(late));
        let outcome = engine.process_input(&chart, press_at(TimeUs(late)));
        // In an ordinary play the passed note takes the press, as in OpenLR2.
        assert_eq!(judged(&outcome), [expected], "ignore {ignore}");
        assert_eq!(engine.core.judged_notes.get(&NoteId(1)), Some(&Judge::Poor));
    }
}

#[test]
fn a_release_just_after_an_unpressed_note_says_no_miss() {
    for (ignore, expected) in [(true, &[][..]), (false, &[Judge::Poor][..])] {
        let (mut engine, late) = engine(ignore);
        let chart = chart_with_tap(TimeUs(1_000_000));
        let outcome = engine.process_input(&chart, release_at(TimeUs(late)));
        assert_eq!(judged(&outcome), expected, "ignore {ignore}");
        assert_eq!(engine.core.judged_notes.get(&NoteId(1)), Some(&Judge::Poor));
    }
}
