use super::*;
use crate::input::shared::SharedInputBackend;
use crate::screens::play_session::{PlaySessionOptions, build_game_session_with_input_backend};
use bmz_audio::{clock::AudioClock, engine::AudioEngine};
use bmz_chart::model::*;
use bmz_core::{
    ids::{NoteId, SoundId},
    input::{InputEvent, InputKind},
    lane::{KeyMode, Lane},
    time::ChartTick,
};
use bmz_gameplay::input::{backend::*, binding::*, translator::*};
use std::sync::atomic::AtomicI64;

mod failure_audio;
mod key_presses;
mod result_settlement;
mod rule_comparisons;

#[derive(Default)]
pub struct RuntimeProbe {
    time: AtomicI64,
    fingerprint: Mutex<String>,
    scheduled: AtomicU64,
}

impl RuntimeProbe {
    pub fn record(&self, session: &GameSession, audio: &AudioEngineHandle) {
        let time = session.audio_clock.now().0;
        if time <= self.time.load(Ordering::Acquire) {
            return;
        }
        let mut details = session.result_judgements.iter().collect::<Vec<_>>();
        details.sort_by_key(|(id, _)| id.0);
        *self.fingerprint.lock().unwrap() = format!(
            "{:?}",
            (
                crate::screens::play_finish::play_result_from_session(session),
                &session.replay_recorder.events,
                &session.gauge,
                &session.judge.core.lanes,
                details,
                session.offsets,
                &session.hit_error_ring,
            )
        );
        self.scheduled.store(audio.diagnostics().submitted, Ordering::Release);
        self.time.store(time, Ordering::Release);
    }
}

// The driver supplies a virtual monotonic timestamp and uses the production
// translator with a deterministic clock anchor. OS timestamp conversion itself
// is covered by translator and native/backend tests.
struct VirtualTimestampTranslator(DefaultInputTranslator);
impl InputTranslator for VirtualTimestampTranslator {
    fn translate(
        &mut self,
        event: DeviceInputEvent,
        ctx: &InputTimingContext<'_>,
    ) -> Option<InputEvent> {
        self.0.translate(
            event,
            &InputTimingContext {
                audio_clock: ctx.audio_clock,
                offsets: ctx.offsets,
                timestamp_anchor: Some(InputTimestampAnchor {
                    monotonic_ns: 0,
                    audio_time: TimeUs(0),
                }),
            },
        )
    }
}

fn chart() -> Arc<PlayableChart> {
    let mut chart = PlayableChart {
        identity: bmz_chart::hash::compute_chart_identity(b"runtime-stall-seed-12345"),
        metadata: ChartMetadata {
            initial_bpm: 120.0,
            key_modes: bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
            total: Some(160.0),
            ..Default::default()
        },
        lane_notes: std::array::from_fn(|_| Vec::new()),
        long_notes: Vec::new(),
        bgm_events: Vec::new(),
        bga_events: Vec::new(),
        timing_events: Vec::new(),
        scroll_events: Vec::new(),
        speed_events: Vec::new(),
        judge_rank_events: Vec::new(),
        bgm_volume_events: Vec::new(),
        key_volume_events: Vec::new(),
        text_events: Vec::new(),
        bga_opacity_events: Vec::new(),
        bga_argb_events: Vec::new(),
        swbga_definitions: Vec::new(),
        bga_keybound_events: Vec::new(),
        bga_asset_by_bmp_key: Default::default(),
        bar_lines: Vec::new(),
        sounds: Vec::new(),
        bga_assets: Vec::new(),
        total_notes: 8,
        end_time: TimeUs(1_200_000),
    };
    for (id, lane, kind, time) in [
        (1, Lane::Key1, NoteKind::Tap, 100_000),
        (2, Lane::Key1, NoteKind::Tap, 200_000),
        (3, Lane::Key1, NoteKind::Tap, 300_000), // intentionally missed
        (4, Lane::Key1, NoteKind::Mine, 400_000),
        (5, Lane::Key2, NoteKind::LongStart, 100_000),
        (6, Lane::Key2, NoteKind::LongEnd, 600_000),
        (7, Lane::Key3, NoteKind::LongStart, 100_000),
        (8, Lane::Key3, NoteKind::LongEnd, 600_000),
        (9, Lane::Key4, NoteKind::LongStart, 100_000),
        (10, Lane::Key4, NoteKind::LongEnd, 1_200_000),
    ] {
        chart.lane_notes[lane.index()].push(NoteEvent {
            id: NoteId(id),
            lane,
            kind,
            tick: ChartTick(bmz_chart::timing::us_to_ticks(time, 120.0)),
            sub_tick: 0,
            time: TimeUs(time),
            sound: Some(SoundId(1)),
            layered_sounds: Vec::new(),
            damage: (kind == NoteKind::Mine).then_some(4.0),
        });
    }
    for (lane, start, mode) in [
        (Lane::Key2, 5, LongNoteMode::Ln),
        (Lane::Key3, 7, LongNoteMode::Cn),
        (Lane::Key4, 9, LongNoteMode::Hcn),
    ] {
        chart.long_notes.push(LongNotePair {
            lane,
            style: LongNoteStyle::ChannelPair,
            mode: Some(mode),
            start_note_id: NoteId(start),
            end_note_id: NoteId(start + 1),
            start_tick: ChartTick(192),
            start_sub_tick: 0,
            end_tick: ChartTick(if mode == LongNoteMode::Hcn { 2304 } else { 1152 }),
            end_sub_tick: 0,
            start_time: TimeUs(100_000),
            end_time: TimeUs(if mode == LongNoteMode::Hcn { 1_200_000 } else { 600_000 }),
            sound: Some(SoundId(1)),
        });
    }
    Arc::new(chart)
}

fn events(tick: i64) -> Vec<DeviceInputEvent> {
    let controls: &[(&str, InputKind)] = match tick {
        100 => &[
            ("Z", InputKind::Press),
            ("S", InputKind::Press),
            ("X", InputKind::Press),
            ("D", InputKind::Press),
        ],
        110 => &[("Z", InputKind::Release)],
        200 => &[("Z", InputKind::Press)],
        210 => &[("Z", InputKind::Release)],
        350 => &[("D", InputKind::Release)], // HCN recovery pulse, then damage pulses
        400 => &[("Z", InputKind::Press)],
        410 => &[("Z", InputKind::Release)],
        600 => &[("S", InputKind::Release), ("X", InputKind::Release)],
        950 => &[("D", InputKind::Press)],
        1200 => &[("D", InputKind::Release)],
        _ => &[],
    };
    controls
        .iter()
        .map(|(key, kind)| DeviceInputEvent {
            device: DeviceId(0),
            control: keyboard_control(*key),
            kind: *kind,
            timestamp: DeviceTimestamp::MonotonicNs((tick as u128) * 1_000_000),
            bounce_policy: InputBouncePolicy::Bypass,
        })
        .collect()
}

fn prepared(input: SharedInputBackend) -> GameSession {
    prepared_with_chart(input, chart())
}

fn prepared_with_chart(input: SharedInputBackend, chart: Arc<PlayableChart>) -> GameSession {
    let profile = crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
    prepared_for_rules(input, chart, &profile)
}

fn prepared_for_rules(
    input: SharedInputBackend,
    chart: Arc<PlayableChart>,
    profile: &crate::config::profile_config::ProfileConfig,
) -> GameSession {
    let mut session = build_game_session_with_input_backend(
        chart,
        profile,
        PlaySessionOptions { compare_rules: true, arrange_seed: Some(12345), ..Default::default() },
        Box::new(input),
    );
    session.audio_clock =
        AudioClock::with_position(1_000_000, 0, 0, Arc::new(AtomicU64::new(0)), true);
    session.input_system.translator =
        Box::new(VirtualTimestampTranslator(DefaultInputTranslator {
            binding: LaneBinding {
                entries: [
                    ("Z", Lane::Key1),
                    ("S", Lane::Key2),
                    ("X", Lane::Key3),
                    ("D", Lane::Key4),
                ]
                .into_iter()
                .map(|(key, lane)| BindingEntry {
                    device: None,
                    control: keyboard_control(key),
                    lane,
                    scratch_direction: None,
                })
                .collect(),
            },
        }));
    session
}

fn config(session: &GameSession, probe: Arc<RuntimeProbe>) -> RuntimeRenderConfig {
    RuntimeRenderConfig {
        probe: Some(probe),
        effects: None,
        hispeed_transition_ms: 500,
        best_ex_score: None,
        best_ghost: None,
        effective_target: None,
        target: String::new(),
        applied_arrange: AppliedArrange::default(),
        source_ln_profile: crate::ln_policy::ChartLnProfile::from_chart(&session.chart),
        skin_attempt: Default::default(),
        score_key: crate::storage::score_db::ScoreKey::new(
            session.chart.identity.file_sha256,
            crate::ln_policy::LnScorePolicy::AutoLn,
        ),
        practice_mode: false,
        score_save_disabled: false,
        bga_frames: BgaFrameCatalog::new(),
        cache: PlayRenderSnapshotCache::from_chart(&session.chart),
    }
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "gameplay worker failed to progress");
        thread::sleep(Duration::from_micros(100));
    }
}

#[test]
fn manual_stop_reaches_gameplay_with_a_full_control_queue() {
    let mut session = prepared(SharedInputBackend::default());
    session.state = PlayState::Playing;
    let config = config(&session, Arc::default());
    let mut client = GameplayClient::new(session);
    client.start(AudioEngineHandle::new(AudioEngine::new(48_000)), config).unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    assert!(client.edit(move |session| {
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        session.audio_clock.current_frame.store(500_000, Ordering::Relaxed);
    }));
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    for _ in 0..COMMAND_CAPACITY {
        assert!(client.edit(|_| {}));
    }
    assert!(!client.edit(|_| {}));
    assert!(client.request_play_end(PlayEndRequest::ManualStop));
    release_tx.send(()).unwrap();

    wait_until(|| {
        client.poll();
        client.result.is_some()
    });
    assert_eq!(client.session.state, PlayState::Failed);
    assert!(client.result.as_ref().unwrap().graph.snapshot().timing_points.is_empty());
}

fn run_with_render_stall(stall_ms: u64) -> (String, u64) {
    run_mode_with_render_stall(stall_ms, 0)
}

fn client_with_pending_presses(count: usize) -> GameplayClient {
    let mut session = prepared(SharedInputBackend::default());
    session.pending_skin_events = (0..count as u64)
        .map(|sequence| SkinRuntimeEvent {
            sequence,
            kind: bmz_gameplay::session::SkinRuntimeEventKind::Input(InputEvent {
                lane: Lane::Key1,
                kind: InputKind::Press,
                time: TimeUs(0),
                source: bmz_core::input::InputSource::Replay,
                device_kind: Default::default(),
                scratch_direction: None,
            }),
            press_judgement: None,
        })
        .collect();
    session.next_skin_event_sequence = count as u64;
    let render_config = config(&session, Arc::new(RuntimeProbe::default()));
    let mut client = GameplayClient::new(session);
    client.start(AudioEngineHandle::new(AudioEngine::new(1_000_000)), render_config).unwrap();
    client
}

#[test]
fn projected_skin_events_survive_a_second_poll_before_drawing() {
    // The first poll can be a Viewer seek refresh. The ending may also poll
    // again after the worker publishes a terminal frame, before any draw.
    for count in [PRESENTATION_HISTORY_CAPACITY + 1, 1] {
        let mut client = client_with_pending_presses(count);
        wait_until(|| {
            let frame = client.poll_with_play_elapsed(TimeUs(1000)).unwrap();
            !frame.render_snapshot.skin_events.is_empty()
        });
        let first = client.latest_frame.clone().unwrap();
        let pending = &first.render_snapshot.skin_events;
        assert_eq!(pending.len(), count.min(PRESENTATION_HISTORY_CAPACITY));
        assert_eq!(pending[0].sequence as usize, count - pending.len());
        assert!(client.request_play_end(PlayEndRequest::ManualStop));
        wait_until(|| {
            client.poll_with_play_elapsed(TimeUs(2000)).unwrap().state == PlayState::Failed
        });
        let ending = &client.latest_frame.as_ref().unwrap().render_snapshot.skin_events;
        assert_eq!(ending.len(), pending.len());
        assert_eq!(ending, pending);
        client.acknowledge_skin_events();
        wait_until(|| {
            let frame = client.poll_with_play_elapsed(TimeUs(3000)).unwrap();
            frame.render_snapshot.skin_events.is_empty()
        });
    }
}

#[test]
fn direct_skin_event_poll_consumes_without_a_render_loop() {
    let mut client = client_with_pending_presses(1);
    wait_until(|| !client.poll().unwrap().render_snapshot.skin_events.is_empty());
    wait_until(|| client.poll().unwrap().render_snapshot.skin_events.is_empty());
}

#[test]
fn replay_input_visibility_changes_on_the_running_worker_without_restarting_playback() {
    use bmz_core::replay::ReplayEvent;
    use bmz_gameplay::replay::ReplayPlayer;
    use bmz_render::snapshot::NoteVisualKind;

    let profile = crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
    let hit = ReplayEvent {
        lane: Lane::Key1,
        time: TimeUs(100_000),
        kind: InputKind::Press,
        applied_after: None,
        device_kind: Default::default(),
        scratch_direction: None,
    };
    let mut session = build_game_session_with_input_backend(
        chart(),
        &profile,
        PlaySessionOptions {
            replay_player: Some(ReplayPlayer::new(vec![hit])),
            ..Default::default()
        },
        Box::new(SharedInputBackend::default()),
    );
    session.audio_clock =
        AudioClock::with_position(1_000_000, 0, 0, Arc::new(AtomicU64::new(0)), true);
    session.hispeed = 1.0;
    let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
    let render_config = config(&session, Arc::new(RuntimeProbe::default()));
    let mut client = GameplayClient::new(session);
    client.start(audio, render_config).unwrap();
    let generation = client.generation;
    for visible in [false, true, false, true] {
        assert!(client.edit(move |session| session.show_replay_inputs = visible));
        wait_until(|| {
            let Some(frame) = client.poll() else { return false };
            let notes = &frame.render_snapshot.visible_notes[Lane::Key1.index()];
            notes.iter().any(|n| n.kind == NoteVisualKind::Tap)
                && notes.iter().any(|n| matches!(n.kind, NoteVisualKind::ReplayInput(Some(_))))
                    == visible
        });
        assert_eq!(client.generation, generation);
    }
    client.shutdown();
}

#[test]
fn hispeed_animation_duration_changes_reach_the_running_worker_without_restart() {
    let mut session = prepared(SharedInputBackend::default());
    session.hispeed = 1.0;
    let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
    let render_config = config(&session, Arc::new(RuntimeProbe::default()));
    let mut client = GameplayClient::new(session);
    client.start(audio, render_config).unwrap();
    let generation = client.generation;
    // Sampling before the edits keeps a nonzero-duration transition at its
    // starting position, regardless of wall-clock delays in this test.
    let sampled_at = Instant::now();
    assert!(client.edit(|session| session.hispeed = 2.0));
    wait_until(|| {
        client.poll();
        client.session.hispeed == 2.0
    });
    client.set_hispeed_transition_ms(0);
    wait_until(|| {
        let Some(mut frame) = client.poll() else { return false };
        client.projection.as_ref().unwrap().project_at(
            &mut frame.render_snapshot,
            TimeUs(0),
            &mut ProjectionClock::default(),
            sampled_at,
        );
        (frame.render_snapshot.visible_notes[Lane::Key1.index()][0].y - 0.1).abs() < 1e-6
    });
    // Enabling animation again must also reach this same worker.
    let sampled_at = Instant::now();
    client.set_hispeed_transition_ms(1000);
    assert!(client.edit(|session| session.hispeed = 3.0));
    wait_until(|| {
        client.poll();
        client.session.hispeed == 3.0
    });
    let mut frame = client.latest_frame.as_ref().unwrap().as_ref().clone();
    client.projection.as_ref().unwrap().project_at(
        &mut frame.render_snapshot,
        TimeUs(0),
        &mut ProjectionClock::default(),
        sampled_at,
    );
    assert!((frame.render_snapshot.visible_notes[Lane::Key1.index()][0].y - 0.1).abs() < 1e-6);
    assert_eq!(client.generation, generation);
    client.shutdown();
}

#[test]
fn runtime_publishes_target_id_and_resolved_name_from_the_first_frame() {
    let session = prepared(SharedInputBackend::default());
    let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
    let mut render_config = config(&session, Arc::new(RuntimeProbe::default()));
    render_config.target = "RANK_AAA".to_string();
    render_config.effective_target =
        Some(crate::select_options::ResolvedTarget::new("RANK AAA", 160));
    let mut client = GameplayClient::new(session);
    client.start(audio, render_config).unwrap();

    let initial = &client.latest_frame.as_ref().unwrap().render_snapshot;
    assert_eq!(initial.target, "RANK_AAA");
    assert_eq!(initial.effective_target_name.as_deref(), Some("RANK AAA"));
    assert_eq!(initial.target_ex_score, Some(160));

    let published = client.worker.as_ref().unwrap().latest.clone();
    wait_until(|| published.lock().unwrap().is_some());
    let frame = client.poll().unwrap();
    assert_eq!(frame.render_snapshot.target, "RANK_AAA");
    assert_eq!(frame.render_snapshot.effective_target_name.as_deref(), Some("RANK AAA"));
    assert_eq!(frame.render_snapshot.target_ex_score, Some(160));
    client.shutdown();
}

#[test]
fn runtime_publishes_play_options_and_mode_from_the_first_frame() {
    use bmz_core::lane::KeyMode;
    use bmz_gameplay::rule::RuleMode;
    use bmz_render::snapshot::{SkinAttemptState, SkinBestScoreOptions};

    let mut native_dp = chart();
    Arc::make_mut(&mut native_dp).metadata.key_modes =
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14);
    let session = prepared_with_chart(SharedInputBackend::default(), native_dp);
    let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
    let mut render_config = config(&session, Arc::new(RuntimeProbe::default()));
    let pattern = vec![0, 3, 1, 4, 2, 7, 5, 6];
    let expected_skin_attempt = SkinAttemptState {
        ghost_display: 0,
        display_rule_index: None,
        chart_records: Default::default(),
        best_score_options: Some(SkinBestScoreOptions {
            arrange_1p: 2,
            arrange_2p: 1,
            double_option: 1,
        }),
        keys: bmz_render::snapshot::SkinKeyState::Resolved(bmz_render::snapshot::SkinPlayKeys {
            modes: session.key_modes(),
            flip: true,
            seven_to_nine_pattern: 2,
            seven_to_nine_type: 1,
        }),
        source_ln_profile_bits: Some(0b11),
        session_mode_index: Some(1),
        hsfix_index: Some(3),
        gauge_auto_shift_index: Some(1),
        bottom_shiftable_gauge_index: Some(2),
        judge_algorithm_index: Some(1),
        ln_mode_index: Some(1),
        has_bga: Some(true),
        has_random_sequence: Some(true),
    };
    render_config.applied_arrange = AppliedArrange {
        arrange: crate::select_options::ArrangeOption::Random,
        arrange_2p: crate::select_options::ArrangeOption::Mirror,
        double_option: crate::select_options::DoubleOption::Flip,
        pattern: Some(pattern.clone()),
        ..AppliedArrange::default()
    };
    render_config.skin_attempt = expected_skin_attempt;
    render_config.score_key = crate::storage::score_db::ScoreKey::new(
        session.chart.identity.file_sha256,
        crate::ln_policy::LnScorePolicy::ForceCn,
    )
    .with_rule_mode(RuleMode::Lr2Oraja);
    render_config.practice_mode = true;
    render_config.score_save_disabled = true;

    let mut client = GameplayClient::new(session);
    client.start(audio, render_config).unwrap();

    let assert_options = |snapshot: &RenderSnapshot, phase: &str| {
        assert_eq!(snapshot.arrange, "RANDOM", "{phase}");
        assert_eq!(snapshot.arrange_2p, "MIRROR", "{phase}");
        assert_eq!(snapshot.lane_shuffle_pattern, pattern, "{phase}");
        assert_eq!(snapshot.skin_attempt, expected_skin_attempt, "{phase}");
        assert_eq!(
            snapshot.rule_mode_index,
            crate::skin_extension::rule_mode_index(RuleMode::Lr2Oraja),
            "{phase}"
        );
        assert_eq!(
            snapshot.ln_score_policy_index,
            Some(crate::skin_extension::ln_score_policy_index(
                crate::ln_policy::LnScorePolicy::ForceCn,
            )),
            "{phase}"
        );
        assert!(snapshot.practice_mode, "{phase}");
        assert!(!snapshot.score_save_enabled, "{phase}");
    };

    // 1) start() 直後に保持される initial_frame 自体が欠落していないこと。
    assert_options(&client.latest_frame.as_ref().unwrap().render_snapshot, "initial_frame");

    // 2) worker の初回 publication がまだ届いていない READY 直後の poll でも NORMAL 等に戻らないこと。
    let published = client.worker.as_ref().unwrap().latest.clone();
    let guard = published.lock().unwrap();
    let fallback = client.poll_with_play_elapsed(TimeUs(50_000)).unwrap();
    assert_options(&fallback.render_snapshot, "pre-publication fallback poll");
    drop(guard);

    // 3) worker の初回 publication 到着後も同じ値を維持すること。
    wait_until(|| published.lock().unwrap().is_some());
    let live = client.poll_with_play_elapsed(TimeUs(100_000)).unwrap();
    assert_options(&live.render_snapshot, "worker publication poll");
    client.shutdown();
}

#[test]
fn runtime_rebuilds_play_graphs_when_a_branch_changes_note_times_and_ids() {
    use std::io::Write;

    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(
        file,
        "#BPM 120\n#BPM01 60\n#00011:00010000\n\
         #CONDITIONAL 1\n#WHEN AUTO==1\n#00108:01\n#00111:0101\n\
         #DEFAULT\n#00111:01\n#00311:01\n#ENDCONDITIONAL\n"
    )
    .unwrap();
    let chart = bmz_chart::import::import_chart(file.path(), Some(1), false).unwrap().chart;
    let mut session = prepared_with_chart(SharedInputBackend::default(), Arc::new(chart));
    session.autoplay = Some(Default::default());
    let render_config = config(&session, Arc::new(RuntimeProbe::default()));
    let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
    let mut client = GameplayClient::new(session);
    client.start(audio, render_config).unwrap();
    let initial = &client.latest_frame.as_ref().unwrap().render_snapshot.play_note_graphs;
    assert_eq!(initial.notes[6].values[5], 1);
    let previous_judge_revision = initial.judge_revision;

    assert!(client.edit(|session| {
        session.audio_clock.current_frame.store(4_100_000, Ordering::Release);
    }));
    wait_until(|| {
        client.poll();
        client.session.chart.metadata.conditional_revision > 0
    });
    let snapshot = &client.latest_frame.as_ref().unwrap().render_snapshot;
    let graphs = &snapshot.play_note_graphs;
    assert_ne!(graphs.judge_revision, previous_judge_revision);
    assert_eq!(graphs.notes.len(), 5);
    assert_eq!(snapshot.judge_graph_density.as_ref(), [1, 0, 1, 0, 1]);
    for second in [0, 2, 4] {
        assert_eq!(graphs.notes[second].values[5], 1);
        assert_eq!(graphs.judge[second].values, [0, 1, 0, 0, 0, 0]);
        assert_eq!(graphs.early_late[second].values[1], 1);
    }
    client.shutdown();
}

#[test]
fn final_note_finish_request_reaches_terminal_result_without_prior_render_poll() {
    let session = prepared(SharedInputBackend::default());
    let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
    let config = config(&session, Arc::new(RuntimeProbe::default()));
    let mut client = GameplayClient::new(session);
    client.start(audio, config).unwrap();

    let commands = client.worker.as_ref().unwrap().commands.clone();
    let wake = client.worker.as_ref().unwrap().thread.thread().clone();
    commands
        .send(Box::new(|session| {
            session.audio_clock.current_frame.store(1_300_000, Ordering::Release);
        }))
        .unwrap();
    wake.unpark();

    wait_until(|| client.final_notes_processed());
    assert!(!client.session.exhausted, "detached render observation must not be required");
    assert!(!client.finish_requested());
    assert!(client.request_play_end(PlayEndRequest::Finish));
    wait_until(|| {
        client.poll();
        client.session.state == PlayState::Finished
    });
    assert!(client.result.is_some());
    assert!(client.finish_requested());
    client.shutdown();
    assert!(!client.finish_requested());
}

#[test]
fn replay_reaching_its_recorded_finish_does_not_request_the_exit_fade() {
    let mut session = prepared(SharedInputBackend::default());
    session.replay_player = Some(bmz_gameplay::replay::ReplayPlayer {
        kaleid: Some(bmz_chart::kaleid::KaleidPlayEvidence {
            ended_at: TimeUs(700_000),
            finished_early: true,
            ..Default::default()
        }),
        ..Default::default()
    });
    let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
    let config = config(&session, Arc::new(RuntimeProbe::default()));
    let mut client = GameplayClient::new(session);
    client.start(audio, config).unwrap();
    assert!(client.edit(|session| {
        session.audio_clock.current_frame.store(1_300_000, Ordering::Release);
    }));

    wait_until(|| {
        client.poll();
        client.session.state == PlayState::Finished
    });
    assert!(client.result.is_some());
    // Only E1 / E2 / Escape from the UI start the fade without the ending wait.
    assert!(!client.finish_requested());
    client.shutdown();
}

#[test]
fn local_battle_worker_preserves_both_holds_and_keeps_scoring_during_a_render_stall() {
    use crate::config::profile_config::{GaugeTypeConfig, ProfileConfig};
    use bmz_gameplay::session::SkinRuntimeEventKind;
    use bmz_render::snapshot::LongBodyState;
    let input = SharedInputBackend::default();
    let mut host = ProfileConfig::new_default("host", "Host", 1);
    host.play.gauge = GaugeTypeConfig::Hazard;
    let mut player = crate::local_battle::Player2Options::from_profile(&host, true);
    player.gauge = GaugeTypeConfig::Normal;
    let mut source = chart();
    // Imported charts count only heads. The session adds the CN and HCN ends.
    Arc::make_mut(&mut source).total_notes = 6;
    let mut session = build_game_session_with_input_backend(
        source,
        &host,
        PlaySessionOptions {
            session_mode: crate::select_options::SessionMode::LocalBattle,
            local_battle: Some(Box::new(player)),
            score_save_disabled: true,
            ..Default::default()
        },
        Box::new(input.clone()),
    );
    session.audio_clock =
        AudioClock::with_position(1_000_000, 0, 0, Arc::new(AtomicU64::new(0)), true);
    session.input_system.translator =
        Box::new(VirtualTimestampTranslator(DefaultInputTranslator {
            binding: LaneBinding {
                entries: [
                    ("Z", Lane::Key8),
                    ("S", Lane::Key9),
                    ("X", Lane::Key10),
                    ("D", Lane::Key11),
                    ("M", Lane::Key2),
                ]
                .into_iter()
                .map(|(key, lane)| BindingEntry {
                    device: None,
                    control: keyboard_control(key),
                    lane,
                    scratch_direction: None,
                })
                .collect(),
            },
        }));
    let probe = Arc::new(RuntimeProbe::default());
    let mut config = config(&session, probe.clone());
    config.score_save_disabled = true;
    let mut client = GameplayClient::new(session);
    client.start(AudioEngineHandle::new(AudioEngine::new(1_000_000)), config).unwrap();
    let slot = client.worker.as_ref().unwrap().latest.clone();
    let drive = |client: &mut GameplayClient, from, to| {
        let _stalled = slot.lock().unwrap();
        for tick in (from..=to).step_by(10) {
            let input = input.clone();
            assert!(client.edit(move |session| {
                session.audio_clock.current_frame.store(tick as u64 * 1_000, Ordering::Release);
                for event in events(tick) {
                    // 1P holds the LN like 2P but misses the adjacent tap.
                    if event.control == keyboard_control("S") {
                        input.push_shared_event(DeviceInputEvent {
                            control: keyboard_control("M"),
                            ..event.clone()
                        });
                    }
                    input.push_shared_event(event);
                }
            }));
            wait_until(|| probe.time.load(Ordering::Acquire) >= tick * 1000);
        }
    };
    drive(&mut client, 10, 400);
    let mut middle = None;
    wait_until(|| {
        let snapshot = client.poll().unwrap().render_snapshot;
        let ready = snapshot.opponent.as_ref().is_some_and(|other| {
            other.ex_score > 0
                && other.local.as_ref().is_some_and(|p| p.primary_failed && !p.failed)
        });
        middle = Some(snapshot);
        ready
    });
    let middle = middle.unwrap();
    assert!(client.result.is_none());
    let body = |lane| middle.visible_long_notes.iter().find(|n| n.lane == lane).unwrap().body_state;
    assert_eq!(body(Lane::Key2), LongBodyState::Processing);
    assert_eq!(body(Lane::Key9), LongBodyState::Processing);
    assert!(!middle.skin_events.iter().any(|event| matches!(&event.kind,
        SkinRuntimeEventKind::Input(e) if e.lane == Lane::Key2 && e.kind == InputKind::Release)));
    assert!(middle.skin_events.iter().any(|event| matches!(&event.kind,
        SkinRuntimeEventKind::Input(e) if e.lane == Lane::Key9 && e.kind == InputKind::Press)));
    drive(&mut client, 410, 3_000);
    wait_until(|| {
        client.poll();
        client.result.is_some()
    });
    let end = client.latest_frame.as_ref().unwrap();
    let opponent = end.render_snapshot.opponent.as_ref().unwrap();
    assert!(opponent.local.as_ref().unwrap().primary_failed);
    assert_eq!(end.render_snapshot.past_notes, 8);
    assert!(end.render_snapshot.ex_score > middle.ex_score);
    assert!(opponent.ex_score > middle.opponent.unwrap().ex_score);
    assert_eq!((opponent.past_notes, opponent.total_notes), (8, 8));
    assert!(client.result.as_ref().unwrap().settled_at >= TimeUs(1_200_000));
    assert!(client.session.local_player.as_ref().unwrap().settled);
    client.shutdown();
}

fn run_mode_with_render_stall(stall_ms: u64, mode: u8) -> (String, u64) {
    let input = SharedInputBackend::default();
    let mut session = prepared(input.clone());
    if mode == 1 {
        session.autoplay = Some(Default::default());
    }
    if mode == 2 {
        let ctx_clock = session.audio_clock.clone();
        let replay = (10..=1200)
            .step_by(10)
            .flat_map(events)
            .filter_map(|event| {
                session.input_system.translator.translate(
                    event,
                    &InputTimingContext {
                        audio_clock: &ctx_clock,
                        offsets: session.offsets,
                        timestamp_anchor: None,
                    },
                )
            })
            .map(|event| bmz_core::replay::ReplayEvent {
                applied_after: None,
                lane: event.lane,
                kind: event.kind,
                time: event.time,
                device_kind: event.device_kind,
                scratch_direction: event.scratch_direction,
            })
            .collect();
        session.replay_player = Some(bmz_gameplay::replay::ReplayPlayer::new(replay));
    }
    let probe = Arc::new(RuntimeProbe::default());
    let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
    let config = config(&session, probe.clone());
    let mut client = GameplayClient::new(session);
    let mut processor = audio.processor();
    client.start(audio.clone(), config).unwrap();
    let commands = client.worker.as_ref().unwrap().commands.clone();
    let wake = client.worker.as_ref().unwrap().thread.thread().clone();
    let driver_probe = probe.clone();
    let driver = thread::spawn(move || {
        for tick in (10..=3_000).step_by(10) {
            let input = input.clone();
            commands
                .send(Box::new(move |session| {
                    session.audio_clock.current_frame.store(tick as u64 * 1_000, Ordering::Release);
                    for event in events(tick) {
                        input.push_shared_event(event);
                    }
                }))
                .unwrap();
            wake.unpark();
            wait_until(|| driver_probe.time.load(Ordering::Acquire) >= tick * 1_000);
            let mut output = [0.0; 2];
            assert!(processor.render_stereo(tick as u64 * 1_000, &mut output));
            thread::sleep(Duration::from_millis(1));
        }
    });
    let mut stalled = false;
    let mut last = TimeUs(i64::MIN);
    while !driver.is_finished() {
        if !stalled && probe.time.load(Ordering::Acquire) >= 50_000 {
            let before_time = probe.time.load(Ordering::Acquire);
            let before_audio = probe.scheduled.load(Ordering::Acquire);
            // Hold the exchange mutex as well: even a hostile consumer cannot
            // block gameplay or enqueue while inside acquire/present.
            let slot = client.worker.as_ref().unwrap().latest.clone();
            let guard = slot.lock().unwrap();
            thread::sleep(Duration::from_millis(stall_ms));
            if stall_ms >= 100 {
                // The next keysound can be ten driver round trips away, so how far
                // gameplay gets within the stall depends on OS scheduling. Keep
                // holding the slot and wait for gameplay to schedule audio anyway.
                wait_until(|| {
                    probe.time.load(Ordering::Acquire) > before_time
                        && probe.scheduled.load(Ordering::Acquire) > before_audio
                });
            }
            drop(guard);
            stalled = true;
        }
        if let Some(frame) = client.poll() {
            assert!(frame.render_snapshot.time >= last);
            last = frame.render_snapshot.time;
        }
        thread::sleep(Duration::from_micros(4_167)); // 240fps consumer
    }
    driver.join().unwrap();
    wait_until(|| {
        client.poll();
        client.result.is_some()
    });
    let diagnostics = audio.diagnostics();
    assert_eq!(diagnostics.scheduling_late_frames, 0, "render stall delayed audio commands");
    let answer = (probe.fingerprint.lock().unwrap().clone(), diagnostics.scheduled_sound_count);
    client.shutdown();
    answer
}

#[test]
fn gameplay_results_replay_and_audio_are_invariant_to_render_stalls() {
    let expected = run_with_render_stall(0);
    assert!(expected.1 > 0);
    for stall in [16, 33, 100, 250] {
        assert_eq!(
            run_with_render_stall(stall),
            expected,
            "render stall {stall}ms changed gameplay"
        );
    }
}

#[test]
fn dedicated_runtime_matches_original_session_advance() {
    let input = SharedInputBackend::default();
    let mut session = prepared(input.clone());
    let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
    let mut queue = bmz_audio::queue::ScheduledSoundQueue::new();
    let probe = RuntimeProbe::default();
    for tick in (10..=3_000).step_by(10) {
        session.audio_clock.current_frame.store(tick as u64 * 1_000, Ordering::Release);
        for event in events(tick) {
            input.push_shared_event(event);
        }
        bmz_gameplay::session::advance_session_frame(&mut session, &mut queue);
    }
    probe.record(&session, &audio);
    assert_eq!(run_with_render_stall(100).0, *probe.fingerprint.lock().unwrap());
}
#[test]
fn autoplay_is_invariant_to_render_stalls() {
    assert_mode_is_invariant_to_render_stalls(1);
}

#[test]
fn replay_is_invariant_to_render_stalls() {
    assert_mode_is_invariant_to_render_stalls(2);
}

fn assert_mode_is_invariant_to_render_stalls(mode: u8) {
    let expected = run_mode_with_render_stall(0, mode);
    for stall in [16, 33, 100, 250] {
        assert_eq!(run_mode_with_render_stall(stall, mode), expected, "mode {mode}, stall {stall}");
    }
}

#[test]
fn cached_publication_recomputes_skin_timers_at_the_consumers_chart_time() {
    for rate in [50, 100, 200] {
        let mut session = prepared(SharedInputBackend::default());
        session.audio_clock.set_playback_rate_percent(rate);
        session.lane_keyon_started_at[Lane::Key1.index()] = Some(TimeUs(-1_000_999));
        session.lane_keyoff_started_at[Lane::Key2.index()] = Some(TimeUs(-1_000_999));
        session.full_combo_started_at = Some(TimeUs(-500_999));
        let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
        let config = config(&session, Arc::new(RuntimeProbe::default()));
        let mut client = GameplayClient::new(session);
        client.start(audio, config).unwrap();
        let slot = client.worker.as_ref().unwrap().latest.clone();
        let guard = slot.lock().unwrap();
        for output_us in [0, 4_000, 20_000, 200_000] {
            client.session.audio_clock.current_frame.store(output_us, Ordering::Release);
            let chart_us = output_us as i64 * i64::from(rate) / 100;
            let snapshot = client
                .poll_with_play_elapsed(TimeUs(6_000_000 + output_us as i64))
                .unwrap()
                .render_snapshot;
            assert_eq!(snapshot.time, TimeUs(chart_us));
            assert_eq!(
                snapshot.keyon_ms[Lane::Key1.index()],
                Some(((chart_us + 1_000_999) / 1_000) as i32)
            );
            assert_eq!(
                snapshot.keyoff_ms[Lane::Key2.index()],
                snapshot.keyon_ms[Lane::Key1.index()]
            );
            assert_eq!(snapshot.keyon_started_at[Lane::Key1.index()], Some(TimeUs(-1_000_999)));
            assert_eq!(snapshot.full_combo_elapsed_ms, Some(((chart_us + 500_999) / 1_000) as i32));
            assert_eq!(snapshot.rhythm_timer_elapsed_ms, Some((chart_us * 2 / 1_000) as i32));
            assert_eq!(snapshot.quarter_note_elapsed_ms, Some((chart_us / 1_000) as i32));
        }
        drop(guard);
        client.shutdown();
    }
}

#[test]
fn renderer_turntables_follow_scene_time_through_ready_and_chart_start() {
    use bmz_gameplay::session::PlaySkinOffset;
    use bmz_render::skin_offset::SkinOffsetValue;

    for key_mode in [KeyMode::K7, KeyMode::K14] {
        for rate in [50, 100, 200] {
            let mut session = prepared(SharedInputBackend::default());
            Arc::make_mut(&mut session.chart).metadata.key_modes =
                bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
            session.audio_clock.chart_zero_time_us = -1_000_000;
            session.audio_clock.set_playback_rate_percent(rate);
            session.lane_scratch_angle_delta_ms[Lane::Scratch.index()] = 120;
            session.lane_scratch_angle_delta_ms[Lane::Scratch2.index()] = -60;
            for id in [1, 2, 42] {
                session.skin_offsets.push(PlaySkinOffset {
                    id,
                    x: 1,
                    y: 2,
                    w: 3,
                    h: 4,
                    r: 5,
                    a: -6,
                });
            }
            let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
            let config = config(&session, Arc::new(RuntimeProbe::default()));
            let mut client = GameplayClient::new(session);
            client.start(audio, config).unwrap();
            let slot = client.worker.as_ref().unwrap().latest.clone();
            // Reuse one publication across READY -> chart start, including a
            // stalled exchange. Idle rotation must still advance every render.
            let guard = slot.lock().unwrap();
            let chart_start_us = 1_000_000 * 100 / u64::from(rate);
            for output_us in
                [0, 6_000, chart_start_us - 6_000, chart_start_us, chart_start_us + 6_000]
            {
                client.session.audio_clock.current_frame.store(output_us, Ordering::Release);
                let scene_us = 6_000_000 + output_us as i64;
                let snapshot =
                    client.poll_with_play_elapsed(TimeUs(scene_us)).unwrap().render_snapshot;
                assert_eq!(
                    snapshot.time,
                    TimeUs(-1_000_000 + output_us as i64 * i64::from(rate) / 100)
                );
                assert_eq!(snapshot.play_elapsed_time, TimeUs(scene_us));
                for (id, input_phase_ms) in [(1, 120), (2, -60)] {
                    if id == 2 && key_mode == KeyMode::K7 {
                        assert_eq!(snapshot.skin_offsets.get(id).unwrap().r, 5);
                        continue;
                    }
                    let expected_angle =
                        ((2_160 - scene_us / 1_000 + input_phase_ms).rem_euclid(2_160) / 6) as i32;
                    assert_eq!(
                        snapshot.skin_offsets.get(id),
                        Some(SkinOffsetValue { x: 1, y: 2, w: 3, h: 4, r: expected_angle, a: -6 }),
                        "mode={key_mode:?}, rate={rate}, output_us={output_us}, id={id}"
                    );
                }
                assert_eq!(snapshot.skin_offsets.get(42).unwrap().r, 5);
                // Re-evaluating the same paused scene time must not accumulate rotation.
                let paused =
                    client.poll_with_play_elapsed(TimeUs(scene_us)).unwrap().render_snapshot;
                assert_eq!(paused.skin_offsets, snapshot.skin_offsets);
            }
            drop(guard);
            // New producer state must replace the scratch phase while the
            // scene-time rotation continues from the same frame.
            assert!(client.edit(|session| {
                session.lane_scratch_angle_delta_ms[Lane::Scratch.index()] = 0;
            }));
            let scene_us = 6_000_000 + chart_start_us as i64 + 6_000;
            let idle_angle = ((2_160 - scene_us / 1_000).rem_euclid(2_160) / 6) as i32;
            wait_until(|| {
                let snapshot =
                    client.poll_with_play_elapsed(TimeUs(scene_us)).unwrap().render_snapshot;
                snapshot.skin_offsets.get(1).unwrap().r == idle_angle
            });
            client.shutdown();
        }
    }
}

#[test]
fn renderer_projects_cached_publication_when_exchange_is_unavailable() {
    for fps in [120, 240] {
        let mut session = prepared(SharedInputBackend::default());
        session.hispeed = 1.0;
        session.offsets.visual_offset_us = 0;
        let audio = AudioEngineHandle::new(AudioEngine::new(1_000_000));
        let config = config(&session, Arc::new(RuntimeProbe::default()));
        let mut client = GameplayClient::new(session);
        client.start(audio, config).unwrap();
        let slot = client.worker.as_ref().unwrap().latest.clone();
        // Keep the producer from delivering anything: poll must project its
        // cached logical state even if it never receives another publication.
        let guard = slot.lock().unwrap();
        for frame in 0..=fps / 20 {
            let now = frame as u64 * 1_000_000 / fps as u64;
            client.session.audio_clock.current_frame.store(now, Ordering::Release);
            let rendered = client.poll().unwrap().render_snapshot;
            assert_eq!(rendered.time, TimeUs(now as i64));
            let note = rendered.visible_notes[Lane::Key1.index()]
                .iter()
                .find(|note| note.time == TimeUs(300_000))
                .unwrap();
            assert!((note.y - (300_000 - now) as f32 / 2_000_000.0).abs() < 1e-6);
        }
        for now in [150_000, 300_000] {
            client.session.audio_clock.current_frame.store(now, Ordering::Release);
            assert_eq!(client.poll().unwrap().render_snapshot.time, TimeUs(now as i64));
        }
        drop(guard);
        client.shutdown();
    }
}
