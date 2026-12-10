use super::*;

fn progress(stage: ApplyStage, done: u64, total: u64) -> Option<Report> {
    Some(Report::Progress(ApplyProgress { stage, done, total }))
}

fn run(reports: Vec<Option<Report>>) -> State {
    let texts = ApplyTexts::default();
    let mut tracker = Tracker::default();
    let now = Instant::now();
    for report in reports {
        tracker.update(report, &texts, now);
    }
    tracker.state().clone()
}

#[test]
fn the_window_follows_the_helper_and_closes_when_the_new_player_is_up() {
    let texts = ApplyTexts::default();
    let mut tracker = Tracker::default();
    let now = Instant::now();
    assert_eq!(tracker.state(), &State::Working(ApplyProgress::at(ApplyStage::Waiting, false)));
    for report in [
        progress(ApplyStage::Waiting, 0, 1),
        progress(ApplyStage::Verifying, 10, 100),
        progress(ApplyStage::Replacing, 3, 7),
        progress(ApplyStage::Checking, 0, 1),
        progress(ApplyStage::Cleaning, 5, 9),
    ] {
        tracker.update(report, &texts, now);
        assert!(matches!(tracker.state(), State::Working(_)));
    }
    tracker.update(Some(Report::Outcome(Outcome::Updated)), &texts, now);
    tracker.update(progress(ApplyStage::Starting, 0, 1), &texts, now);
    assert_eq!(tracker.state(), &State::Working(ApplyProgress::at(ApplyStage::Starting, false)));
    tracker.update(Some(Report::Ready), &texts, now);
    assert_eq!(tracker.state(), &State::Done);
    // The restarted player keeps the pipe until it closes it; nothing changes then.
    tracker.update(None, &texts, now);
    assert_eq!(tracker.state(), &State::Done);
}

#[test]
fn the_end_of_the_output_says_what_the_player_must_do() {
    let texts = ApplyTexts::default();
    // Canceled before the player committed: the helper never reported anything.
    assert_eq!(run(vec![None]), State::Done);
    // The restarted player exited before its window was up.
    let started = vec![
        progress(ApplyStage::Waiting, 0, 1),
        Some(Report::Outcome(Outcome::Updated)),
        progress(ApplyStage::Starting, 0, 1),
        None,
    ];
    assert_eq!(run(started), State::Message(texts.restart_failed.clone()));
    let rolled_back =
        vec![progress(ApplyStage::Replacing, 1, 2), Some(Report::Outcome(Outcome::Failed)), None];
    assert_eq!(run(rolled_back), State::Message(format!("{}\n{}", texts.failed, texts.unchanged)));
    // The helper stopped half way, or said so.
    let stopped = vec![progress(ApplyStage::Replacing, 1, 2), None];
    assert_eq!(run(stopped), State::Message(texts.interrupted.clone()));
    let interrupted = vec![Some(Report::Outcome(Outcome::Interrupted)), None];
    assert_eq!(run(interrupted), State::Message(texts.interrupted.clone()));
    // A message stays until the window is closed.
    let late = vec![Some(Report::Outcome(Outcome::Interrupted)), Some(Report::Ready)];
    assert_eq!(run(late), State::Message(texts.interrupted.clone()));
}

#[test]
fn a_player_that_never_says_it_is_up_closes_the_window_after_a_while() {
    let texts = ApplyTexts::default();
    let mut tracker = Tracker::default();
    let start = Instant::now();
    tracker.update(progress(ApplyStage::Waiting, 0, 1), &texts, start);
    // Only the restart has a deadline: waiting and replacing take as long as they take.
    tracker.expire(start + START_TIMEOUT * 2);
    assert!(matches!(tracker.state(), State::Working(_)));
    tracker.update(progress(ApplyStage::Starting, 0, 1), &texts, start);
    tracker.expire(start + START_TIMEOUT - Duration::from_secs(1));
    assert!(matches!(tracker.state(), State::Working(_)));
    tracker.expire(start + START_TIMEOUT);
    assert_eq!(tracker.state(), &State::Done);
}

#[test]
fn only_the_progress_window_argument_starts_it() {
    assert!(entry(&[]).is_none());
    assert!(entry(&["--profile".into(), ARG.into()]).is_none());
    assert!(entry(&[ARG.into(), "x".into()]).is_none());
}

#[test]
fn stages_without_a_measure_spin_and_the_last_one_is_full() {
    let at = |stage, done, total| bar_fraction(&ApplyProgress { stage, done, total });
    assert_eq!(at(ApplyStage::Waiting, 0, 1), None);
    assert_eq!(at(ApplyStage::Checking, 0, 1), None);
    assert_eq!(at(ApplyStage::Verifying, 25, 100), Some(0.25));
    assert_eq!(at(ApplyStage::Replacing, 9, 4), Some(1.0));
    assert_eq!(at(ApplyStage::Starting, 0, 1), Some(1.0));
}
