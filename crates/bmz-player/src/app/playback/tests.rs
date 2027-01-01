use super::*;
use crate::screens::play_finish::fixture_finished_session;
use serde_json::{Value, json};

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod retry;

fn prepare(events: &mut Publisher, rule: RuleMode) -> oneshot::Sender<Permission> {
    events.cancel();
    let (allow, check) = oneshot::channel();
    events.attempt = Some(Attempt {
        chart: Chart { sha256: [0xab; 32], length_ms: 10_000, rule, start: None },
        phase: Phase::Checking(check),
    });
    allow
}

fn observation(state: PlayState) -> PlaySessionObservation {
    let mut game = fixture_finished_session();
    game.state = state;
    PlaySessionObservation::from_session(&game)
}

fn result(rule: RuleMode, state: PlayState, manually_stopped: bool) -> FinishSessionSnapshot {
    let mut game = fixture_finished_session();
    game.rule_mode = rule;
    game.state = state;
    game.manually_stopped = manually_stopped;
    game.score.judges.fast_pgreat = 2;
    game.score.judges.slow_pgreat = 1;
    game.score.judges.slow_great = 2;
    game.score.max_combo = 5;
    game.scored_total_notes = 5;
    game.score.past_notes = 5;
    FinishSessionSnapshot::from_session(&game, Default::default(), &Default::default())
}

fn read(rx: &mut Receiver) -> Value {
    serde_json::to_value(rx.try_recv().expect("missing event").into_message()).unwrap()
}

#[test]
fn spiral_suppresses_playback_events_even_without_an_assist_mask() {
    use crate::select_options::ArrangeOption;

    let (mut events, rx) = channel();
    let mut game = fixture_finished_session();
    game.state = PlayState::Ready;
    crate::assist::merge_arrange_assist_level(
        &mut game.assist,
        ArrangeOption::Spiral,
        ArrangeOption::Normal,
    );
    assert_eq!(game.assist.effective_mask, 0);
    assert!(events.begin_check(&game, None).is_none());
    assert!(events.attempt.is_none());
    assert!(rx.is_empty());
    assert_eq!(events.last_id, PlayId(0));
}

#[test]
fn expand_judge_only_suppresses_events_when_it_disables_score_updates() {
    use crate::config::profile_config::AssistOptionConfig;

    let session = |rate| {
        let mut game = fixture_finished_session();
        game.state = PlayState::Ready;
        let config = AssistOptionConfig {
            expand_judge: true,
            key_pgreat_rate: rate,
            key_great_rate: rate,
            scratch_pgreat_rate: rate,
            scratch_great_rate: rate,
            ..Default::default()
        };
        game.assist = crate::assist::apply_chart_assists(Arc::make_mut(&mut game.chart), config, 1);
        game
    };
    let (mut events, mut rx) = channel();
    assert!(events.begin_check(&session(400), None).is_none());
    assert!(events.attempt.is_none());
    assert!(rx.is_empty());

    let (_, allow) = events.begin_check(&session(100), None).unwrap();
    allow.send(Ok(())).unwrap();
    events.observe(false, Instant::now(), |_| unreachable!());
    let ready = read(&mut rx);
    assert_eq!(ready["event"], "ready");
    assert_eq!(ready["play_id"], 1);
    assert!(rx.is_empty());
}

#[test]
fn constant_at_ready_only_suppresses_lr2_events() {
    let mut game = fixture_finished_session();
    game.state = PlayState::Ready;
    game.set_constant_enabled(true);
    assert!(game.assist.score_update_enabled());
    for rule in RuleMode::ALL {
        let (mut events, rx) = channel();
        game.rule_mode = rule;
        for start in [None, Some((AttemptId(4), 500))] {
            assert_eq!(events.begin_check(&game, start).is_some(), rule != RuleMode::Lr2);
        }
        assert_eq!(events.last_id, PlayId(0));
        assert!(rx.is_empty());
    }
}

#[test]
fn lr2_constant_during_play_discards_pending_events_or_aborts_once() {
    let frame = RenderSnapshot { ex_score: 2, combo: 1, ..Default::default() };
    for published in [false, true] {
        let (mut events, mut rx) = channel();
        let mut game = fixture_finished_session();
        game.rule_mode = RuleMode::Lr2;
        game.state = PlayState::Ready;
        let (_, allow) = events.begin_check(&game, None).unwrap();
        allow.send(Ok(())).unwrap();
        game.state = PlayState::Playing;
        if published {
            events.publish_frame(
                &PlaySessionObservation::from_session(&game),
                false,
                || false,
                Some(&frame),
                None,
            );
            for event in ["ready", "started", "progress"] {
                assert_eq!(read(&mut rx)["event"], event);
            }
        }
        game.set_constant_enabled(true);
        game.set_constant_enabled(false);
        let session = PlaySessionObservation::from_session(&game);
        assert!(!session.result_assist.score_update_enabled());
        assert_eq!(
            events.publish_frame(&session, false, || false, Some(&frame), None),
            Some(CancelReason::Settings)
        );
        if published {
            assert_eq!(read(&mut rx), json!({"event":"aborted","play_id":1}));
        }
        assert!(events.attempt.is_none());
        assert_eq!(events.last_id, PlayId(u64::from(published)));
        assert!(rx.is_empty());
    }
}

#[test]
fn lr2_auto_scratch_stops_events_when_the_selected_branch_adds_a_scratch_mine() {
    use crate::screens::play_session::{PlaySessionOptions, load_prepared_play_session_for_chart};
    use bmz_core::time::TimeUs;

    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.profile_config.play.rule_mode = RuleMode::Lr2;
    boot.profile_config.play.assist.auto_scratch = true;
    let path = data.paths.data_dir.join("scratch.bmc");
    std::fs::write(
        &path,
        "#BPM 120\n#WAV01 a.wav\n#00219:01\n#CONDITIONAL 0.99\n#WHEN SCORE>=0\n\
         #001D6:01\n#DEFAULT\n#00111:01\n#ENDCONDITIONAL\n",
    )
    .unwrap();
    let id =
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 100)
            .unwrap()
            .chart_id;
    let mut game = load_prepared_play_session_for_chart(
        &boot.library_db,
        id,
        &boot.profile_config,
        PlaySessionOptions { assist: boot.profile_config.play.assist, ..Default::default() },
    )
    .unwrap()
    .session;
    let (mut events, mut rx) = channel();
    let (_, allow) = events.begin_check(&game, None).unwrap();
    allow.send(Ok(())).unwrap();
    events.observe(false, Instant::now(), |_| unreachable!());
    assert_eq!(read(&mut rx)["event"], "ready");

    game.audio_clock.pause_at(TimeUs(2_100_000));
    bmz_gameplay::session::advance_session_frame(
        &mut game,
        &mut bmz_audio::queue::ScheduledSoundQueue::new(),
    );
    assert_ne!(game.chart.metadata.conditional_revision, 0);
    let session = PlaySessionObservation::from_session(&game);
    assert!(!session.result_assist.score_update_enabled());
    events.publish_frame(&session, false, || false, Some(&RenderSnapshot::default()), None);
    assert_eq!(read(&mut rx), json!({"event":"aborted","play_id":1}));
    assert!(events.attempt.is_none());
    assert!(rx.is_empty());
}

#[test]
fn clear_only_result_blocks_publication_even_if_the_last_observation_was_eligible() {
    let (mut events, rx) = channel();
    let mut game = fixture_finished_session();
    game.rule_mode = RuleMode::Lr2;
    let last = PlaySessionObservation::from_session(&game);
    game.set_constant_enabled(true);
    let result =
        FinishSessionSnapshot::from_session(&game, Default::default(), &Default::default());
    prepare(&mut events, game.rule_mode).send(Ok(())).unwrap();
    events.publish_frame(&last, true, || false, Some(&RenderSnapshot::default()), Some(&result));
    events.poll_finished();
    assert!(events.attempt.is_none());
    assert_eq!(events.last_id, PlayId(0));
    assert!(rx.is_empty());
}

#[tokio::test]
async fn held_play_reports_one_ready_only_after_permission_and_can_be_withdrawn() {
    let (mut events, mut rx) = channel();
    let id = AttemptId(42);
    let mut game = fixture_finished_session();
    game.rule_mode = RuleMode::Lr2;
    game.state = PlayState::Ready;
    // A key held again before ready drops just this check, without giving
    // the play an id. An approval for that check must not release a retry.
    let (_, previous) = events.begin_check(&game, Some((id, 1500))).unwrap();
    events.withdraw_start(id);
    assert!(previous.send(Ok(())).is_err());
    assert_eq!(events.ready_for(id), None);
    assert!(rx.is_empty());
    let (_, allow) = events.begin_check(&game, Some((id, 1500))).unwrap();
    assert_eq!(events.ready_for(id), Some(false));
    assert_eq!(events.ready_for(AttemptId(43)), None);
    events.observe(false, Instant::now(), |_| None);
    assert!(rx.try_recv().is_err());
    allow.send(Ok(())).unwrap();
    for _ in 0..3 {
        events.observe(false, Instant::now(), |_| None);
    }
    assert_eq!(events.ready_for(id), Some(true));
    let ready = read(&mut rx);
    assert_eq!(ready["request_id"], 42);
    assert_eq!(ready["lead_ms"], 1500);
    assert_eq!(ready["rule_mode"], "Lr2");
    assert_eq!(ready["play_id"], 1);
    events.withdraw_start(AttemptId(41));
    assert_eq!(events.ready_for(id), Some(true));
    events.cancel_start(id, CancelReason::User);
    assert_eq!(events.ready_for(id), None);
    assert_eq!(read(&mut rx), json!({"event":"aborted","play_id":1}));
    assert_eq!(read(&mut rx), json!({"event":"cancelled","id":42,"reason":"user"}));
    assert!(rx.try_recv().is_err());
}

#[test]
fn cancelling_a_load_leaves_an_unrelated_local_play_alone() {
    let (mut events, mut rx) = channel();
    let allow = prepare(&mut events, RuleMode::Beatoraja);
    events.cancel_start(AttemptId(42), CancelReason::LoadFailed);
    assert_eq!(read(&mut rx), json!({"event":"cancelled","id":42,"reason":"load_failed"}));
    allow.send(Ok(())).unwrap();
    events.observe(false, Instant::now(), |_| None);
    let ready = read(&mut rx);
    assert_eq!(ready["event"], "ready");
    assert!(ready.get("request_id").is_none());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn only_an_explicitly_successful_lookup_grants_permission() {
    let deadline = tokio::time::Instant::now() + PRIVACY_TIMEOUT;
    let (allow, permission) = oneshot::channel();
    let mut replies = [Err(QueryError::Busy), Ok(())].into_iter();
    check_permission(allow, deadline, || std::future::ready(replies.next().unwrap())).await;
    assert_eq!(permission.await.unwrap(), Ok(()));

    let (allow, permission) = oneshot::channel();
    let mut denial = Some(Err(QueryError::Missing));
    check_permission(allow, deadline, || std::future::ready(denial.take().unwrap())).await;
    assert_eq!(permission.await.unwrap(), Err(CancelReason::Unavailable));

    let (allow, permission) = oneshot::channel();
    let soon = tokio::time::Instant::now() + Duration::from_millis(1);
    check_permission(allow, soon, std::future::pending).await;
    assert_eq!(permission.await.unwrap(), Err(CancelReason::Timeout));
}

#[test]
fn a_failed_sharing_check_retains_its_reason_without_publishing_the_chart() {
    for reason in [CancelReason::Unavailable, CancelReason::Timeout] {
        let (mut events, rx) = channel();
        let mut game = fixture_finished_session();
        game.state = PlayState::Ready;
        let id = AttemptId(7);
        let (_, allow) = events.begin_check(&game, Some((id, 100))).unwrap();
        allow.send(Err(reason)).unwrap();
        let rejected = events.publish_frame(
            &PlaySessionObservation::from_session(&game),
            false,
            || false,
            None,
            None,
        );
        assert_eq!(rejected, Some(reason));
        assert_eq!(events.ready_for(id), None);
        assert_eq!(events.last_id, PlayId(0));
        assert!(rx.is_empty());
    }
}

#[tokio::test]
async fn replacing_a_play_cancels_its_pending_check_without_waiting_for_io() {
    let (allow, permission) = oneshot::channel();
    drop(permission);
    tokio::time::timeout(
        Duration::from_secs(1),
        check_permission(
            allow,
            tokio::time::Instant::now() + PRIVACY_TIMEOUT,
            std::future::pending,
        ),
    )
    .await
    .unwrap();
}

fn tick(play_id: PlayId, step: u32) -> Tick {
    Tick {
        play_id,
        time_us: i64::from(step) * 50_000 + 999,
        ex: step * 2,
        combo: step,
        max_combo: step,
        past_notes: step,
        gauge: 50.0,
        keys: u32::MAX,
        gauge_type: Some("internal".into()),
    }
}

#[test]
fn no_events_or_id_gaps_for_denied_or_cancelled_lookups() {
    let (mut events, mut rx) = channel();
    let now = Instant::now();
    let denied = prepare(&mut events, RuleMode::Dx);
    events.observe(true, now, |_| unreachable!());
    drop(denied);
    events.observe(true, now, |_| unreachable!());
    let stale = prepare(&mut events, RuleMode::Lr2);
    let next = prepare(&mut events, RuleMode::Beatoraja);
    assert!(stale.send(Ok(())).is_err());
    next.send(Ok(())).unwrap();
    assert!(rx.is_empty());
    events.observe(false, now, |_| unreachable!());
    assert_eq!(
        read(&mut rx),
        json!({
            "event":"ready","play_id":1,"sha256":"ab".repeat(32),
            "length_ms":10000,"rule_mode":"Beatoraja"
        })
    );
    events.cancel();
    events.cancel();
    assert_eq!(read(&mut rx), json!({"event":"aborted","play_id":1}));
    assert!(rx.is_empty());
}

#[test]
fn settled_results_use_the_actual_rule_and_report_gauge_failure_once() {
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2] {
        for (state, reason) in [(PlayState::Finished, "finished"), (PlayState::Failed, "failed")] {
            let (mut events, mut rx) = channel();
            prepare(&mut events, rule).send(Ok(())).unwrap();
            events.observe(true, Instant::now(), |_| None);
            let snapshot = result(rule, state, false);
            events.finish(state, Some(&snapshot));
            events.finish(state, Some(&snapshot));
            events.cancel();
            let ready = read(&mut rx);
            assert_eq!(ready["rule_mode"], rule.as_str());
            assert_eq!(read(&mut rx), json!({"event":"started","play_id":1}));
            let end = read(&mut rx);
            assert_eq!(end["event"], "finished");
            assert_eq!(end["play_id"], ready["play_id"]);
            assert_eq!(end["rule_mode"], ready["rule_mode"]);
            assert_eq!(end["reason"], reason);
            assert_eq!(end["ex_score"], 8);
            assert_eq!(end["counts"], json!([3, 2, 0, 0, 0, 0]));
            assert_eq!(end["max_combo"], 5);
            assert!(rx.is_empty());
        }
    }
}

#[test]
fn permission_on_the_manual_stop_frame_keeps_the_play_private() {
    let (mut events, rx) = channel();
    let rule = RuleMode::Dx;
    let frame = RenderSnapshot { ex_score: 2, combo: 1, ..Default::default() };
    let snapshot = result(rule, PlayState::Failed, true);
    // Permission arrived during score saving, before the window published this frame.
    prepare(&mut events, rule).send(Ok(())).unwrap();
    events.publish_frame(
        &observation(PlayState::Failed),
        true,
        || true,
        Some(&frame),
        Some(&snapshot),
    );
    events.poll_finished();
    assert!(rx.is_empty());
    assert!(events.attempt.is_none());
    assert_eq!(events.last_id, PlayId(0));
}

#[test]
fn permission_while_waiting_for_manual_stop_does_not_publish_the_last_frame() {
    let (mut events, rx) = channel();
    let rule = RuleMode::Beatoraja;
    let frame = RenderSnapshot { ex_score: 2, combo: 1, ..Default::default() };
    prepare(&mut events, rule).send(Ok(())).unwrap();
    // Esc has requested a stop, but the window still sees the last Playing frame.
    events.publish_frame(&observation(PlayState::Playing), false, || true, Some(&frame), None);
    assert!(rx.is_empty());
    assert_eq!(events.last_id, PlayId(0));
    assert!(matches!(events.attempt, Some(Attempt { phase: Phase::Checking(_), .. })));

    let snapshot = result(rule, PlayState::Failed, true);
    events.publish_frame(
        &observation(PlayState::Failed),
        true,
        || true,
        Some(&frame),
        Some(&snapshot),
    );
    events.poll_finished();
    assert!(rx.is_empty());
    assert_eq!(events.last_id, PlayId(0));
    assert!(events.attempt.is_none());
}

#[test]
fn refused_stop_resumes_with_the_original_permission_and_latest_frame() {
    let (mut events, mut rx) = channel();
    let mut frame = RenderSnapshot { ex_score: 2, combo: 1, ..Default::default() };
    prepare(&mut events, RuleMode::Lr2).send(Ok(())).unwrap();
    events.publish_frame(&observation(PlayState::Playing), false, || true, Some(&frame), None);
    assert!(rx.is_empty());
    assert_eq!(events.last_id, PlayId(0));

    // Scoring had already settled when the gameplay thread checked the request.
    frame.ex_score = 4;
    frame.combo = 2;
    events.publish_frame(&observation(PlayState::Playing), false, || false, Some(&frame), None);
    let ready = read(&mut rx);
    assert_eq!(ready["event"], "ready");
    assert_eq!(ready["play_id"], 1);
    assert_eq!(read(&mut rx), json!({"event":"started","play_id":1}));
    assert_eq!(
        read(&mut rx),
        json!({"event":"progress","play_id":1,"time_ms":0,"ex_score":4,"combo":2})
    );
    assert!(rx.is_empty());
}

#[tokio::test]
async fn refused_stop_does_not_extend_an_expired_permission_check() {
    let (mut events, rx) = channel();
    let allow = prepare(&mut events, RuleMode::Dx);
    let deadline = tokio::time::Instant::now();
    events.publish_frame(&observation(PlayState::Playing), false, || true, None, None);
    assert!(!allow.is_closed());
    check_permission(allow, deadline, || std::future::ready(Ok(()))).await;
    events.publish_frame(&observation(PlayState::Playing), false, || false, None, None);
    assert!(events.attempt.is_none());
    assert!(rx.is_empty());
    assert_eq!(events.last_id, PlayId(0));
}

#[test]
fn permission_on_the_terminal_frame_publishes_only_the_result_sequence() {
    let (mut events, mut rx) = channel();
    let rule = RuleMode::Dx;
    let frame = RenderSnapshot { ex_score: 8, combo: 5, ..Default::default() };
    for (id, state, reason) in
        [(1, PlayState::Failed, "failed"), (2, PlayState::Finished, "finished")]
    {
        let snapshot = result(rule, state, false);
        prepare(&mut events, rule).send(Ok(())).unwrap();
        events.publish_frame(&observation(state), true, || false, Some(&frame), Some(&snapshot));
        events.poll_finished();
        for event in ["ready", "started", "finished"] {
            let message = read(&mut rx);
            assert_eq!(message["event"], event);
            assert_eq!(message["play_id"], id);
            if event == "finished" {
                assert_eq!(message["reason"], reason);
                assert_eq!(message["ex_score"], 8);
            }
        }
        assert!(rx.is_empty());
    }
}

#[test]
fn short_play_keeps_its_result_until_permission_arrives() {
    let (mut events, mut rx) = channel();
    let rule = RuleMode::Lr2Oraja;
    for (id, state, reason) in
        [(1, PlayState::Failed, "failed"), (2, PlayState::Finished, "finished")]
    {
        let allow = prepare(&mut events, rule);
        events.observe(true, Instant::now(), |_| unreachable!());
        events.finish(state, Some(&result(rule, state, false)));
        // No active play or published snapshot is needed on the result screen.
        events.poll_finished();
        assert!(rx.is_empty());
        allow.send(Ok(())).unwrap();
        events.poll_finished();
        events.poll_finished();
        let ready = read(&mut rx);
        assert_eq!(ready["event"], "ready");
        assert_eq!(ready["play_id"], id);
        assert_eq!(ready["rule_mode"], rule.as_str());
        assert_eq!(read(&mut rx), json!({"event":"started","play_id":id}));
        let end = read(&mut rx);
        assert_eq!(end["event"], "finished");
        assert_eq!(end["play_id"], id);
        assert_eq!(end["rule_mode"], ready["rule_mode"]);
        assert_eq!(end["reason"], reason);
        assert_eq!(end["ex_score"], 8);
        assert_eq!(end["counts"], json!([3, 2, 0, 0, 0, 0]));
        assert!(rx.is_empty());
    }
}

#[tokio::test]
async fn denied_or_late_permission_discards_a_short_play_without_consuming_an_id() {
    let (mut events, mut rx) = channel();
    let rule = RuleMode::Dx;
    let snapshot = result(rule, PlayState::Failed, false);
    for (limit, reply) in [(PRIVACY_TIMEOUT, Err(QueryError::Missing)), (Duration::ZERO, Ok(()))] {
        let deadline = tokio::time::Instant::now() + limit;
        let allow = prepare(&mut events, rule);
        events.observe(true, Instant::now(), |_| unreachable!());
        events.finish(PlayState::Failed, Some(&snapshot));
        let mut reply = Some(reply);
        check_permission(allow, deadline, || std::future::ready(reply.take().unwrap())).await;
        events.poll_finished();
        assert!(events.attempt.is_none());
        assert!(rx.is_empty());
    }
    prepare(&mut events, rule).send(Ok(())).unwrap();
    events.observe(false, Instant::now(), |_| unreachable!());
    assert_eq!(read(&mut rx)["play_id"], 1);
}

#[test]
fn manual_stop_policy_change_and_retry_discard_unpublished_results() {
    let (mut events, rx) = channel();
    let rule = RuleMode::Dx;
    let state = PlayState::Failed;
    let stopped = prepare(&mut events, rule);
    events.finish(state, Some(&result(rule, state, true)));
    assert!(stopped.is_closed());
    let approved = prepare(&mut events, rule);
    events.finish(state, Some(&result(rule, state, false)));
    approved.send(Ok(())).unwrap();
    events.cancel();
    events.poll_finished();
    let stale = prepare(&mut events, rule);
    events.finish(state, Some(&result(rule, state, false)));
    let _next = prepare(&mut events, rule);
    assert!(stale.is_closed());
    assert!(rx.is_empty());
}

#[test]
fn a_short_play_needs_space_for_all_three_events() {
    let (mut events, rx) = channel();
    for _ in 0..CAPACITY - 2 {
        events.send(Event::Aborted(PlayId(0)));
    }
    let allow = prepare(&mut events, RuleMode::Dx);
    events.finish(PlayState::Failed, Some(&result(RuleMode::Dx, PlayState::Failed, false)));
    allow.send(Ok(())).unwrap();
    events.poll_finished();
    assert_eq!(rx.len(), CAPACITY - 2);
    assert!(rx.is_closed());
}

#[test]
fn retry_and_manual_stop_cannot_leak_samples_into_a_new_play() {
    let (mut events, mut rx) = channel();
    let rule = RuleMode::Dx;
    prepare(&mut events, rule).send(Ok(())).unwrap();
    events.observe(true, Instant::now(), |id| Some(tick(id, 5)));
    prepare(&mut events, rule).send(Ok(())).unwrap();
    events.observe(true, Instant::now(), |id| Some(tick(id, 1)));
    events.finish(PlayState::Failed, Some(&result(rule, PlayState::Failed, true)));
    for (id, combo) in [(1, 5), (2, 1)] {
        assert_eq!(read(&mut rx)["play_id"], id);
        assert_eq!(read(&mut rx), json!({"event":"started","play_id":id}));
        assert_eq!(read(&mut rx)["combo"], combo);
        assert_eq!(read(&mut rx), json!({"event":"aborted","play_id":id}));
    }
    assert!(rx.is_empty());
}

#[test]
fn failed_result_counts_unplayed_notes_in_bp_but_not_in_judgements() {
    let mut game = fixture_finished_session();
    game.state = PlayState::Failed;
    game.rule_mode = RuleMode::Lr2;
    game.gauge.set_initial_value(0.0);
    game.scored_total_notes = 12;
    game.score.past_notes = 5;
    game.score.judges.fast_pgreat = 1;
    game.score.judges.slow_great = 1;
    game.score.judges.fast_good = 1;
    game.score.judges.slow_bad = 1;
    game.score.judges.fast_poor = 1;
    game.score.judges.fast_empty_poor = 1;
    game.score.judges.slow_empty_poor = 1;
    let snapshot =
        FinishSessionSnapshot::from_session(&game, Default::default(), &Default::default());
    let (mut events, mut rx) = channel();
    prepare(&mut events, game.rule_mode).send(Ok(())).unwrap();
    events.observe(true, Instant::now(), |_| None);
    events.finish(game.state, Some(&snapshot));
    assert_eq!(read(&mut rx)["event"], "ready");
    assert_eq!(read(&mut rx)["event"], "started");
    assert_eq!(
        read(&mut rx),
        json!({
            "event":"finished", "play_id":1, "rule_mode":"Lr2", "reason":"failed",
            "ex_score":3, "max_combo":0, "clear":1, "bp":11, "counts":[1,1,1,1,1,2]
        })
    );
}

#[test]
fn cancellation_before_publishing_an_approved_play_keeps_it_private() {
    let (mut events, mut rx) = channel();
    prepare(&mut events, RuleMode::Beatoraja).send(Ok(())).unwrap();
    // An IR folder edit arrives after the lookup but before the next redraw.
    events.cancel();
    events.observe(true, Instant::now(), |_| unreachable!());
    assert!(rx.is_empty());
    prepare(&mut events, RuleMode::Dx).send(Ok(())).unwrap();
    events.observe(false, Instant::now(), |_| unreachable!());
    assert_eq!(read(&mut rx)["play_id"], 1);
    assert!(rx.is_empty());
}

#[test]
fn slow_peer_gets_one_latest_sample_before_the_final_result_and_no_keys() {
    let (mut events, mut rx) = channel();
    prepare(&mut events, RuleMode::Lr2).send(Ok(())).unwrap();
    let start = Instant::now();
    for step in 0..10_000 {
        let now = start + INTERVAL * step;
        events.observe(true, now, |id| Some(tick(id, step)));
        events.observe(true, now + Duration::from_millis(49), |_| unreachable!());
    }
    let end = result(RuleMode::Lr2, PlayState::Finished, false);
    events.finish(PlayState::Finished, Some(&end));
    assert_eq!(rx.len(), 4);
    assert_eq!(read(&mut rx)["event"], "ready");
    assert_eq!(read(&mut rx)["event"], "started");
    assert_eq!(
        read(&mut rx),
        json!({
            "event":"progress","play_id":1,"time_ms":499950,"ex_score":19998,"combo":9999
        })
    );
    assert_eq!(read(&mut rx)["event"], "finished");
    assert!(rx.is_empty());
}

#[test]
fn a_busy_progress_slot_never_delays_a_terminal_event() {
    let (mut events, mut rx) = channel();
    prepare(&mut events, RuleMode::Dx).send(Ok(())).unwrap();
    let now = Instant::now();
    events.observe(true, now, |id| Some(tick(id, 1)));
    let _ = read(&mut rx);
    let _ = read(&mut rx);
    let Event::Progress(slot) = rx.try_recv().unwrap() else { panic!() };
    let guard = slot.lock().unwrap();
    events.observe(true, now + INTERVAL, |_| unreachable!());
    events.cancel();
    assert_eq!(read(&mut rx)["event"], "aborted");
    drop(guard);
}

#[test]
fn a_full_queue_drops_only_the_current_sample_and_allows_the_next_one() {
    let (mut events, mut rx) = channel();
    let start = Instant::now();
    // Leave exactly enough room for ready and started, but no progress.
    for _ in 0..(CAPACITY - 2) / 2 {
        prepare(&mut events, RuleMode::Dx).send(Ok(())).unwrap();
        events.observe(false, start, |_| unreachable!());
        events.cancel();
    }
    prepare(&mut events, RuleMode::Dx).send(Ok(())).unwrap();
    events.observe(true, start, |id| Some(tick(id, 1)));
    assert_eq!(rx.len(), CAPACITY);
    assert!(events.connected());
    for _ in 0..CAPACITY - 2 {
        rx.try_recv().unwrap();
    }
    let id = read(&mut rx)["play_id"].clone();
    assert_eq!(read(&mut rx), json!({"event":"started","play_id":id}));
    events.observe(true, start + INTERVAL, |id| Some(tick(id, 2)));
    events.cancel();
    assert_eq!(
        read(&mut rx),
        json!({"event":"progress","play_id":id,"time_ms":100,"ex_score":4,"combo":2})
    );
    assert_eq!(read(&mut rx), json!({"event":"aborted","play_id":id}));
    assert!(rx.is_empty());
}

#[test]
fn full_lifecycle_queue_closes_instead_of_delivering_a_partial_next_play() {
    let (mut events, mut rx) = channel();
    for _ in 0..CAPACITY {
        prepare(&mut events, RuleMode::Dx).send(Ok(())).unwrap();
        events.observe(false, Instant::now(), |_| unreachable!());
        events.cancel();
    }
    assert_eq!(rx.len(), CAPACITY);
    assert!(!events.connected());
    while rx.try_recv().is_ok() {}
    assert!(rx.is_closed());
}
