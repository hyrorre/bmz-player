use super::*;
use crate::storage::score_db::ScoreDatabase;
use bmz_core::input::InputSource;
use bmz_gameplay::session::{SessionFrame, SkinRuntimeEventKind};
use bmz_render::snapshot::KeyPressCounts;

fn profile_db() -> (tempfile::TempDir, ScoreDatabase) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("score.db");
    crate::storage::migration::migrate_score_db(&path).unwrap();
    let db = ScoreDatabase::open(&path).unwrap();
    (dir, db)
}

#[test]
fn profile_switch_drains_late_key_presses_without_waiting_on_sqlite() {
    let (_dir, db) = profile_db();
    let mut profile = KeyPressProfile::load(&db);
    let mut session = prepared(SharedInputBackend::default());
    session.autoplay = None;
    let frame = frame_with_inputs(&session, &[(Lane::Key1, InputKind::Press, InputSource::Human)]);
    let mut counter = profile.begin();
    // Result saving may still own the write lock while a quick retry retires.
    db.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(!profile.poll_finish());
    counter.advance(&session, &frame, Instant::now());
    assert_eq!(counter.snapshot.total[0][1], 1);
    drop(counter);
    assert!(!profile.poll_finish());
    db.conn().execute_batch("COMMIT").unwrap();
    wait_until(|| profile.poll_finish());
    profile.finish();
    assert_eq!(db.key_press_totals(0).unwrap().total[0][1], 1);
}

#[test]
fn key_press_totals_survive_stalled_rendering_retry_and_manual_practice_exit() {
    let (_dir, mut db) = profile_db();
    let mut previous = KeyPressCounts::default();
    previous[0][1] = 20;
    db.add_key_presses(20200101, &previous).unwrap();
    let profile = KeyPressProfile::load(&db);
    for (attempt, practice) in [false, true].into_iter().enumerate() {
        let before = 20 + 2 * attempt as u64;
        let input = SharedInputBackend::default();
        let session = prepared(input.clone());
        let probe = Arc::new(RuntimeProbe::default());
        let mut config = config(&session, probe.clone());
        config.practice_mode = practice;
        config.score_save_disabled = practice;
        let mut client = GameplayClient::new(session);
        client.track_key_presses(&profile);
        let mut ready = RenderSnapshot::default();
        client.apply_prepared_key_press_totals(&mut ready);
        let ready = ready.key_press_totals.unwrap();
        assert_eq!(ready.total[0][1], before);
        client.start(AudioEngineHandle::new(AudioEngine::new(1_000_000)), config).unwrap();
        // Block publication until after two key presses on one lane, including
        // a release and three other lane presses. The client never polls here.
        let slot = client.worker.as_ref().unwrap().latest.clone();
        let blocked = slot.lock().unwrap();
        for tick in [10_i64, 100, 110, 200, 210] {
            let input = input.clone();
            assert!(client.edit(move |session| {
                session.audio_clock.current_frame.store(tick as u64 * 1_000, Ordering::Release);
                for event in events(tick) {
                    input.push_shared_event(event);
                }
            }));
            wait_until(|| probe.time.load(Ordering::Acquire) >= tick * 1_000);
        }
        drop(blocked);
        wait_until(|| {
            client.poll().unwrap().render_snapshot.key_press_totals.unwrap().total[0][1]
                == before + 2
        });
        for _ in 0..4 {
            let live = client.poll().unwrap().render_snapshot.key_press_totals.unwrap();
            assert_eq!(live.total[0][1], before + 2);
            assert_eq!(live.total[0][2], attempt as u64 + 1);
        }
        assert_eq!(ready.total[0][1], before, "published READY snapshots stay immutable");
        if practice {
            assert!(client.request_play_end(PlayEndRequest::ManualStop));
            wait_until(|| client.poll().unwrap().state == PlayState::Failed);
        }
        // The first attempt has no Result. Starting the next immediately must
        // not depend on how quickly the SQLite writer has committed it.
        client.shutdown();
        client.shutdown();
    }
    profile.finish();
    let saved = db.key_press_totals(20200101).unwrap();
    assert_eq!(saved.total[0][1], 24);
    assert_eq!(saved.today[0][1], 20);
    assert_eq!(saved.total[0][2..=4], [2, 2, 2]);
    assert_eq!(db.player_stats().unwrap().play_count, 0);
}

fn frame_with_inputs(
    session: &GameSession,
    entries: &[(Lane, InputKind, InputSource)],
) -> SessionFrame {
    SessionFrame {
        times: bmz_gameplay::session::compute_frame_times(session),
        judgements: Vec::new(),
        mine_hits: Vec::new(),
        keysound_volumes: Vec::new(),
        state: PlayState::Playing,
        skin_events: entries
            .iter()
            .enumerate()
            .map(|(sequence, &(lane, kind, source))| SkinRuntimeEvent {
                sequence: sequence as u64,
                press_judgement: None,
                kind: SkinRuntimeEventKind::Input(InputEvent {
                    lane,
                    kind,
                    time: TimeUs(100_000),
                    source,
                    device_kind: Default::default(),
                    scratch_direction: None,
                }),
            })
            .collect(),
    }
}

#[test]
fn key_press_totals_follow_keyon_sides_wheels_and_only_human_edges() {
    use InputKind::*;
    use InputSource::*;
    use Lane::*;
    let (_dir, db) = profile_db();
    let profile = KeyPressProfile::load(&db);
    let mut session = prepared(SharedInputBackend::default());
    let mut expected = KeyPressCounts::default();
    for (mode, entries, indices) in [
        (
            KeyMode::K14,
            vec![
                (Key1, Press, Human),
                (Key1, Release, Human),
                (Key1, Press, Human),
                (Scratch2, Press, Human),
                (Key8, Press, Human),
                (Key8, Press, Auto),
                (Key8, Press, Replay),
            ],
            vec![(0, 1), (0, 1), (1, 0), (1, 1)],
        ),
        (KeyMode::K9, vec![(Key8, Press, Human), (Key9, Press, Human)], vec![(0, 8), (0, 9)]),
        (
            KeyMode::K48,
            vec![(WheelUp, Press, Human), (Key48, Press, Human), (WheelDown2, Press, Human)],
            vec![(0, 25), (1, 24), (1, 26)],
        ),
    ] {
        Arc::make_mut(&mut session.chart).metadata.key_modes =
            bmz_core::key_mode::PlayKeyModes::from_import(mode);
        let mut counter = profile.begin();
        counter.advance(&session, &frame_with_inputs(&session, &entries), Instant::now());
        for (side, offset) in indices {
            expected[side][offset] += 1;
        }
        assert_eq!(counter.snapshot.total, expected);
    }
    Arc::make_mut(&mut session.chart).metadata.key_modes =
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14);
    session.autoplay = Some(bmz_gameplay::autoplay::AutoplayController::for_lanes(&[Scratch]));
    session.display_only_lane_mask[Key8.index()] = true;
    let frame = frame_with_inputs(
        &session,
        &[(Scratch, Press, Human), (Key1, Press, Human), (Key8, Press, Human)],
    );
    let mut counter = profile.begin();
    counter.advance(&session, &frame, Instant::now());
    expected[0][1] += 1;
    assert_eq!(counter.snapshot.total, expected);
    drop(counter);
    profile.finish();
    assert_eq!(db.key_press_totals(0).unwrap().total, expected);
}

#[test]
fn local_battle_counts_only_host_presses_in_the_host_profile() {
    let (_dir, db) = profile_db();
    let profile = KeyPressProfile::load(&db);
    let host = crate::config::profile_config::ProfileConfig::new_default("host", "Host", 1);
    let mut expected = KeyPressCounts::default();
    for mode in [KeyMode::K5, KeyMode::K7] {
        let mut source = chart();
        Arc::make_mut(&mut source).metadata.key_modes =
            bmz_core::key_mode::PlayKeyModes::from_import(mode);
        let session = build_game_session_with_input_backend(
            source,
            &host,
            PlaySessionOptions {
                session_mode: crate::select_options::SessionMode::LocalBattle,
                local_battle: Some(Box::new(crate::local_battle::Player2Options::from_profile(
                    &host, true,
                ))),
                score_save_disabled: true,
                ..Default::default()
            },
            Box::new(SharedInputBackend::default()),
        );
        let edges = [Lane::Key1, Lane::Key8, Lane::Scratch, Lane::Scratch2]
            .map(|lane| (lane, InputKind::Press, InputSource::Human));
        let mut counter = profile.begin();
        counter.advance(&session, &frame_with_inputs(&session, &edges), Instant::now());
        expected[0][0] += 1;
        expected[0][1] += 1;
        assert_eq!(counter.snapshot.total, expected);
    }
    profile.finish();
    assert_eq!(db.key_press_totals(0).unwrap().total, expected);
}

#[test]
fn autoplay_and_replay_read_their_own_profile_without_incrementing() {
    let (_dir, mut db) = profile_db();
    let mut saved = KeyPressCounts::default();
    saved[0][1] = 9;
    db.add_key_presses(20200101, &saved).unwrap();
    let profile = KeyPressProfile::load(&db);
    for is_replay in [false, true] {
        let mut session = prepared(SharedInputBackend::default());
        if is_replay {
            session.replay_player = Some(bmz_gameplay::replay::ReplayPlayer::new(Vec::new()));
        } else {
            session.autoplay = Some(Default::default());
        }
        let mut presses = profile.begin();
        let events = [InputSource::Human, InputSource::Auto, InputSource::Replay]
            .map(|source| (Lane::Key1, InputKind::Press, source));
        let frame = frame_with_inputs(&session, &events);
        presses.advance(&session, &frame, Instant::now());
        assert_eq!(presses.snapshot.total, saved);
    }
    profile.finish();
    assert_eq!(db.key_press_totals(0).unwrap().total, saved);
    let (_other_dir, other) = profile_db();
    let other_profile = KeyPressProfile::load(&other);
    assert_eq!(other_profile.begin().snapshot.total, KeyPressCounts::default());
    other_profile.finish();
}
