//! A13: `judge_auto_note` を直接呼ぶ（リリースビルド相当の経路）。KEY1 にノート 2000。
//! 時刻 1500 の AUTO の Press は、判定もカーソル（`next_note_index`）も `note_current` も変えない。
//! debug ビルドでは、ノートの時刻と合わない AUTO の辺に `debug_assert!` が発火するので、
//! そちらは `should_panic` で確かめる。
use bmz_core::input::{InputDeviceKind, InputSource};

use super::*;

fn legacy_engine() -> JudgeEngine {
    let window =
        crate::judge::window::note_judge_window_for_rule_mode(RuleKeyMode::K7, RuleMode::Lr2);
    let mut engine = JudgeEngine::new_with_rule_mode(window, RuleMode::Lr2);
    engine.set_legacy_inline_mines(true);
    engine
}

/// KEY1 にノート 2000 だけの譜面。
fn chart_with_one_note() -> PlayableChart {
    let mut chart = chart_with_two_taps(TimeUs(2_000_000), TimeUs(3_000_000));
    chart.lane_notes[Lane::Key1.index()].truncate(1);
    chart.total_notes = 1;
    chart
}

fn auto_press(ms: i64) -> InputEvent {
    InputEvent {
        lane: Lane::Key1,
        kind: InputKind::Press,
        time: TimeUs(ms * 1_000),
        source: InputSource::Auto,
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    }
}

#[cfg(not(debug_assertions))]
#[test]
fn a13_an_auto_press_before_the_note_judges_nothing_and_moves_no_cursor() {
    let chart = chart_with_one_note();
    let mut engine = legacy_engine();
    let cursor = engine.core.lanes[Lane::Key1.index()].next_note_index;
    let note_current = engine.rule.legacy().map(|legacy| legacy.note_current);
    let outcome = engine.judge_auto_note(&chart, auto_press(1_500), TimeUs(1_500_000), None);
    assert!(outcome.events.is_empty(), "{:?}", outcome.events);
    assert_eq!(engine.core.lanes[Lane::Key1.index()].next_note_index, cursor);
    assert_eq!(engine.rule.legacy().map(|legacy| legacy.note_current), note_current);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "AUTO edge at")]
fn a13_an_auto_press_before_the_note_fires_the_debug_assertion() {
    let chart = chart_with_one_note();
    let mut engine = legacy_engine();
    let _ = engine.judge_auto_note(&chart, auto_press(1_500), TimeUs(1_500_000), None);
}
