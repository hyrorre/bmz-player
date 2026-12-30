use super::*;
use crate::config::profile_config::ProfileConfig;
use std::fs;

#[test]
fn scratchangle_export_counts_each_audio_sample_once_during_ready() {
    use bmz_core::{input::ScratchDirection, lane::Lane, time::TimeUs};
    let fixture = Fixture::new();
    let mut sim = fixture.simulation();
    // READY runs from 200 to 400 ms. Start a hold at -200 ms of chart time.
    sim.advance_to(9_600, |_| Ok(())).unwrap();
    let lane = Lane::Scratch.index();
    let session = &mut sim.prepared.play.session;
    session.lane_keyon_started_at[lane] = Some(TimeUs(-200_000));
    session.lane_key_hold[lane].direction = Some(ScratchDirection::Up);
    for (samples, us) in [(24, 500), (48, 1000), (4800, 100_000)] {
        sim.advance_to(9_600 + samples, |_| Ok(())).unwrap();
        let session = &sim.prepared.play.session;
        assert_eq!(session.scratch_motion.held_us[0], us);
        assert_eq!(session.scratch_motion.signed_us[0], us);
        assert_eq!(session.lane_scratch_angle_delta_ms[lane], 2 * (us / 1000));
    }
    sim.prepared.play.session.lane_keyon_started_at[lane] = None;
    sim.advance_to(14_448, |_| Ok(())).unwrap();
    assert_eq!(sim.prepared.play.session.scratch_motion.held_us[0], 100_000);
}

#[test]
fn invisible_note_override_reaches_autoplay_and_replay_export_sessions() {
    let mut fixture = Fixture::new();
    fixture.save_replay();
    for slot in [None, Some(1)] {
        fixture.options.replay_slot = slot;
        for visible in [true, false] {
            fixture
                .options
                .play_overrides
                .values
                .insert("show-invisible-notes".into(), visible.into());
            let prepared =
                prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
            assert_eq!(prepared.play.session.show_hidden_notes, visible);
        }
    }
}

#[test]
fn display_overrides_reach_autoplay_and_replay_without_enabling_replay_assists() {
    use bmz_gameplay::session::HispeedMode;

    let mut fixture = Fixture::new();
    fixture.save_replay();
    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&path).unwrap();
    profile.play.assist.mark_note = true;
    profile.play.assist.judge_area = false;
    profile.play.show_ln_tail_cap = false;
    profile.play.assist.expand_judge = true;
    crate::config::save::save_profile_config(&path, &profile).unwrap();
    for replay in ["", "--replay-slot 1"] {
        for (flags, mark, area, cap) in [
            ("", true, false, false),
            (
                "--mark-note off --judge-area on --show-ln-tail-cap on --green-number 240",
                false,
                true,
                true,
            ),
            (
                "--mark-note on --judge-area on --show-ln-tail-cap off --green-number 240",
                true,
                true,
                false,
            ),
        ] {
            let args = format!("export video chart.bms -o out.mp4 {replay} {flags}");
            let crate::cli::Command::Export(parsed) =
                crate::cli::parse_command(args.split_whitespace()).unwrap()
            else {
                panic!()
            };
            fixture.options.play_overrides = parsed.play_overrides;
            fixture.options.replay_slot = parsed.replay_slot;
            let prepared =
                prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
            let session = &prepared.play.session;
            assert_eq!(session.assist.mark_note, mark);
            assert_eq!(session.assist.judge_area, area);
            assert_eq!(session.show_ln_tail_cap, cap);
            assert_eq!(
                session.assist.configured_mask & crate::assist::EXPAND_JUDGE_MASK != 0,
                parsed.replay_slot.is_none()
            );
            if !flags.is_empty() {
                assert_eq!(session.hispeed_mode, HispeedMode::Floating);
                assert_eq!(session.target_green_number, 240);
            }
            if parsed.replay_slot.is_some() {
                assert!(session.assist.score_update_enabled());
                assert_eq!(session.assist.effective_mask, 0);
            }
        }
    }
}

#[test]
fn replay_export_uses_the_recorded_gauge_auto_shift() {
    use crate::config::profile_config::{
        BottomShiftableGaugeConfig, GaugeAutoShiftConfig, GaugeTypeConfig,
    };
    use crate::storage::replay::{RecordedGaugeAutoShift, load_replay, save_replay};
    use bmz_core::clear::GaugeType;
    use bmz_gameplay::gauge::GaugeAutoShiftMode;

    let mut fixture = Fixture::new();
    fixture.save_replay();
    // The player changes the gauge settings after recording.
    let profile_path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&profile_path).unwrap();
    profile.play.gauge = GaugeTypeConfig::Hard;
    profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K5);
    profile.play.gauge_auto_shift = GaugeAutoShiftConfig::BestClear;
    profile.play.bottom_shiftable_gauge = BottomShiftableGaugeConfig::Normal;
    crate::config::save::save_profile_config(&profile_path, &profile).unwrap();

    // Replay v8 recorded no auto-shift, so the current setting still applies.
    let prepared = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
    assert_eq!(prepared.play.session.gauge.auto_shift_mode, GaugeAutoShiftMode::BestClear);

    let replay_path = fixture.root.join("profiles/default/replay/fixture.json");
    let recorded = RecordedGaugeAutoShift {
        mode: GaugeAutoShiftMode::HardToGroove,
        bottom_shiftable_gauge: GaugeType::Easy,
    };
    let replay = load_replay(&replay_path)
        .unwrap()
        .with_playback_metadata(crate::select_options::DoubleOption::Off, GaugeType::Easy, None)
        .with_gauge_auto_shift(recorded);
    save_replay(&replay_path, &replay).unwrap();

    let prepared = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
    let gauge = &prepared.play.session.gauge;
    assert_eq!(gauge.original, GaugeType::Easy);
    assert_eq!(gauge.auto_shift_mode, GaugeAutoShiftMode::HardToGroove);
    assert_eq!(gauge.bottom_shiftable_gauge, GaugeType::Easy);
}

#[test]
fn replay_export_uses_recorded_assist_easy_equal_damage() {
    use crate::config::profile_config::GaugeTypeConfig;
    use crate::storage::replay::{load_replay, save_replay};
    use bmz_core::{clear::GaugeType, judge::Judge};
    let mut fixture = Fixture::new();
    fixture.save_replay();
    let profile_path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&profile_path).unwrap();
    profile.play.gauge = GaugeTypeConfig::AssistEasy;
    let replay_path = fixture.root.join("profiles/default/replay/fixture.json");
    let original = load_replay(&replay_path).unwrap();
    for enabled in [false, true] {
        profile.play.assist_easy_equal_damage = !enabled;
        crate::config::save::save_profile_config(&profile_path, &profile).unwrap();
        let replay = original
            .clone()
            .with_playback_metadata(
                crate::select_options::DoubleOption::Off,
                GaugeType::AssistEasy,
                None,
            )
            .with_assist_easy_equal_damage(enabled);
        save_replay(&replay_path, &replay).unwrap();
        let mut prepared =
            prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
        let gauge = &mut prepared.play.session.gauge;
        assert_eq!(gauge.assist_easy_equal_damage, enabled);
        gauge.set_initial_value(64.0);
        gauge.apply_judge(Judge::Poor, 1.0);
        assert_eq!(gauge.current().value, if enabled { 59.5 } else { 61.0 });
    }
}

#[test]
fn archive_export_prepare_resolves_media_and_replay_by_internal_chart_hash() {
    let archive = crate::chart_asset::archive_tests::ArchiveFixture::new();
    let mut fixture = Fixture::new();
    fixture.options.chart = archive.locator.clone();
    let inputs = prepare::load_inputs(&fixture.options, &fixture.paths, Some("default")).unwrap();
    let resources = inputs.prepared_chart.archive_resources.as_ref().unwrap();
    assert!(resources.loaded("song/chart.bms").is_some());
    assert!(resources.loaded("shared/key.wav").is_none());
    assert!(resources.loaded("song/stage.png").is_none());
    assert!(inputs.start().unwrap().play.audio.samples.source_count() > 0);
    fixture.save_replay();
    let prepared = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
    assert!(prepared.replay.is_some());
    assert!(prepared.play.audio.samples.source_count() > 0);
    let chart = &prepared.play.session.chart;
    // Media comes from the archive in memory; nothing is extracted to the cache.
    let in_archive = |path: &Path| {
        matches!(
            bmz_song_resource::SongPath::parse(path),
            bmz_song_resource::SongPath::Archive { .. }
        ) && bmz_song_resource::is_file(path)
    };
    assert!(chart.sounds.iter().all(|asset| in_archive(&asset.path)));
    assert!(chart.bga_assets.iter().all(|asset| in_archive(&asset.path)));
    assert!(prepared.play.archive_resources.is_some());
    assert!(!fixture.paths.cache_dir.join("song-archives").exists());
    assert!(Path::new(&chart.metadata.stage_file).is_absolute());
}

#[test]
fn direct_worker_snapshot_preserves_legacy_replay_layout_and_nonfinite_profile_fields() {
    use crate::config::profile_config::KeyModeConversionConfig;

    let mut fixture = Fixture::new();
    fixture.use_legacy_replay_with_scratch_conversion();
    let inputs = prepare::load_inputs(&fixture.options, &fixture.paths, Some("default")).unwrap();
    let request = serde_json::to_vec(&inputs.direct_inputs().unwrap()).unwrap();
    let snapshot: prepare::DirectInputs = serde_json::from_slice(&request).unwrap();
    let direct = snapshot.prepare(&fixture.options).unwrap().start().unwrap();
    let fallback = inputs.start().unwrap();
    for prepared in [&direct, &fallback] {
        let replay = prepared.replay.as_ref().unwrap();
        assert_eq!(replay.version, 1);
        assert_eq!(replay.arrange_seed, None);
        assert!(prepared.profile.lane.classic_hispeed_step.is_nan());
        assert_eq!(prepared.profile.play.key_mode_conversion, KeyModeConversionConfig::SevenToSix);
        assert_eq!(prepared.play.applied_arrange.key_mode_conversion, KeyModeConversionConfig::Off);
        assert_eq!(
            prepared.play.session.chart.layout_key_mode().raw(),
            bmz_core::lane::KeyMode::K7
        );
        assert_eq!(prepared.play.applied_arrange.seed, Some(0));
        assert_eq!(prepared.play.applied_arrange.bms_random_choices, [1]);
    }
    let layout = |prepared: &prepare::Prepared| {
        prepared
            .play
            .session
            .chart
            .lane_notes
            .iter()
            .flatten()
            .map(|note| (note.lane, note.time, note.sound))
            .collect::<Vec<_>>()
    };
    assert_eq!(layout(&direct), layout(&fallback));
}

#[cfg(windows)]
#[test]
fn deferred_export_rejects_replaced_or_added_sound_files() {
    let fixture = Fixture::new();
    let prepare =
        || prepare::load_inputs(&fixture.options, &fixture.paths, Some("default")).unwrap();
    let wav = fixture.root.join("click.wav");
    let original = fs::metadata(&wav).unwrap();
    let inputs = prepare();
    write_constant_wav(&wav, 2, 2000);
    fs::OpenOptions::new()
        .write(true)
        .open(&wav)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(original.modified().unwrap()))
        .unwrap();
    let replaced = fs::metadata(&wav).unwrap();
    assert_eq!(original.len(), replaced.len());
    assert_eq!(original.modified().unwrap(), replaced.modified().unwrap());
    let error = inputs.start().err().expect("source with the same timestamp was changed");
    assert!(error.to_string().contains("chart sound files changed"));

    for (name, frames) in [("click.wav", 4800), ("click.ogg", 200)] {
        let inputs = prepare();
        write_constant_wav(&fixture.root.join(name), frames, 2000);
        let error = inputs.start().err().expect("source changed after preparing export");
        assert!(error.to_string().contains("chart sound files changed"));
    }
}

#[cfg(windows)]
#[test]
fn deferred_export_keeps_a_valid_sound_when_another_candidate_is_a_directory() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.root.join("click.ogg")).unwrap();
    let prepared = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
    assert!(prepared.play.audio.samples.source_count() > 0);
}

#[test]
fn export_uses_library_chart_encoding_without_writing_to_library() {
    use crate::storage::{library_db::LibraryDatabase, migration::migrate_library_db};
    use bmz_chart::hash::compute_chart_identity;
    use bmz_chart::import::BmsTextEncoding;

    let fixture = Fixture::new();
    let (bytes, _, errors) = encoding_rs::EUC_KR.encode("#TITLE 한글음악\n#BPM 120\n#00011:01\n");
    assert!(!errors);
    fs::write(&fixture.options.chart, &bytes).unwrap();
    let hash = compute_chart_identity(&bytes).file_sha256;
    migrate_library_db(&fixture.paths.library_db).unwrap();
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    db.set_chart_encoding(&hash, Some(BmsTextEncoding::Ms949)).unwrap();

    let prepared = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
    assert_eq!(prepared.play.session.chart.metadata.title, "한글음악");
    assert_eq!(prepared.play.session.chart.identity.file_sha256, hash);
    let imported_count: i64 =
        db.conn().query_row("SELECT COUNT(*) FROM charts", [], |row| row.get(0)).unwrap();
    assert_eq!(imported_count, 0);

    db.set_chart_encoding(&hash, None).unwrap();
    let automatic = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
    assert_ne!(automatic.play.session.chart.metadata.title, "한글음악");
}

#[test]
fn export_play_snapshot_includes_difficulty_table_memberships() {
    use crate::config::app_config::{AppConfig, DifficultyTableSource};
    use crate::difficulty_table::{FetchedDifficultyTable, FetchedTableEntry};
    use crate::storage::{
        common::hash_to_hex, library_db::LibraryDatabase, migration::migrate_library_db,
    };

    let fixture = Fixture::new();
    let source_url = "https://example.com/table";
    let mut config = AppConfig::default();
    config.tables.sources = vec![DifficultyTableSource { url: source_url.into(), enabled: true }];
    crate::config::save::save_app_config(&fixture.paths.config_toml, &config).unwrap();
    migrate_library_db(&fixture.paths.library_db).unwrap();
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    let identity =
        bmz_chart::hash::compute_chart_identity(&fs::read(&fixture.options.chart).unwrap());
    db.upsert_difficulty_table(&FetchedDifficultyTable {
        source_url: source_url.into(),
        head_url: source_url.into(),
        name: "Test table".into(),
        symbol: "sl".into(),
        level_order: Vec::new(),
        entries: vec![FetchedTableEntry {
            level: "07".into(),
            sha256: hash_to_hex(&identity.file_sha256),
            ..Default::default()
        }],
        courses: Vec::new(),
        fetched_at: 1,
    })
    .unwrap();

    let simulation = fixture.simulation();
    assert!(db.delete_difficulty_table(source_url).unwrap());
    let snapshot = simulation.snapshot(0, &Default::default());
    assert_eq!(snapshot.difficulty_tables.joined(), "sl07");
    assert_eq!(snapshot.difficulty_tables.entries()[0].source_url, source_url);
}

struct Fixture {
    root: PathBuf,
    paths: AppPaths,
    options: VideoExportOptions,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("bmz-export-test-{}", random_id().unwrap()));
        fs::create_dir_all(root.join("profiles/default")).unwrap();
        let resources =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data").canonicalize().unwrap();
        let paths =
            AppPaths::from_dirs(resources, root.clone(), root.join("cache"), root.join("logs"));
        let mut profile = ProfileConfig::new_default("default", "Export Test", 0);
        profile.skin = Default::default();
        profile.system_sound.bgm_dir.clear();
        profile.system_sound.se_dir.clear();
        profile.system_sound.default_sound_dir.clear();
        fs::write(root.join("profiles/default/profile.toml"), toml::to_string(&profile).unwrap())
            .unwrap();
        fs::write(root.join("chart.bms"), "#TITLE Offline fixture\n#BPM 240\n#TOTAL 1000\n#WAV01 click.wav\n#STOP01 48\n#BPM01 180\n#00011:00010000\n#00051:00000101\n#00009:00010000\n#00008:00000100\n#00112:0100\n").unwrap();
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend(40_u32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(2_u16.to_le_bytes());
        wav.extend(48000_u32.to_le_bytes());
        wav.extend(192000_u32.to_le_bytes());
        wav.extend(4_u16.to_le_bytes());
        wav.extend(16_u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(4_u32.to_le_bytes());
        wav.extend(16000_i16.to_le_bytes());
        wav.extend(16000_i16.to_le_bytes());
        fs::write(root.join("click.wav"), wav).unwrap();
        let options = VideoExportOptions {
            play_overrides: Default::default(),
            print_effective_options: false,
            chart: root.join("chart.bms"),
            output: root.join("out.mp4"),
            width: 320,
            height: 180,
            fps: crate::cli::FrameRate::parse("60").unwrap(),
            replay_slot: None,
            overwrite: false,
            metadata: true,
            skip_decide: false,
            skip_result: false,
            battle: false,
            codec: crate::cli::VideoCodec::default(),
            encoder: crate::cli::VideoEncoder::default(),
            bitrate_kbps: None,
            ffmpeg: std::env::var_os("BMZ_TEST_FFMPEG")
                .map(PathBuf::from)
                .unwrap_or_else(|| "ffmpeg".into()),
            ffmpeg_video_args: Vec::new(),
            ffmpeg_audio_args: Vec::new(),
            ffmpeg_mux_args: Vec::new(),
            seed: Some(42),
        };
        Self { root, paths, options }
    }
    fn simulation(&self) -> simulation::Simulation {
        self.simulation_with_presentation(0, 0)
    }
    fn simulation_with_presentation(
        &self,
        loading_us: i64,
        ready_us: i64,
    ) -> simulation::Simulation {
        self.simulation_with_completion(loading_us, ready_us, 0)
    }
    fn simulation_with_completion(
        &self,
        loading_us: i64,
        ready_us: i64,
        completion_us: i64,
    ) -> simulation::Simulation {
        let prepared = prepare::prepare(&self.options, &self.paths, Some("default")).unwrap();
        let engine =
            bmz_audio::command::AudioEngineHandle::new(bmz_audio::engine::AudioEngine::new(48000));
        let document =
            serde_json::from_str("{\"type\":0,\"name\":\"test\",\"w\":320,\"h\":180}").unwrap();
        let skin_audio =
            crate::skin_audio::SkinAudioRuntime::install(engine.clone(), &document, Vec::new())
                .decode_inline();
        simulation::Simulation::new(
            prepared,
            simulation::SceneTiming {
                ready_us: 200_000,
                chart_zero_us: 400_000,
                countdown_us: 200_000,
                finishmargin_us: 100_000,
                close_us: 200_000,
                completion_us,
            }
            .with_presentation(loading_us, ready_us),
            300,
            0,
            engine,
            skin_audio,
            &self.paths,
        )
        .unwrap()
    }
    fn save_replay(&mut self) {
        self.save_replay_at_freq(0, bmz_core::freq::FreqAudioMode::Frequency);
    }

    fn use_legacy_replay_with_scratch_conversion(&mut self) {
        use crate::config::{
            load::load_profile_config, profile_config::KeyModeConversionConfig,
            save::save_profile_config,
        };
        fs::write(
            &self.options.chart,
            concat!(
                "#TITLE Old replay\n#BPM 240\n#WAV01 click.wav\n#BMP01 broken.png\n#00104:01\n#00219:01\n",
                "#RANDOM 3\n#IF 1\n#00116:01\n#ENDIF\n#IF 3\n#00114:01\n#ENDIF\n#ENDRANDOM\n",
            ),
        )
        .unwrap();
        fs::write(self.root.join("broken.png"), b"not an image").unwrap();
        self.save_replay();
        let path = self.root.join("profiles/default/replay/fixture.json");
        let replay = crate::storage::replay::load_replay(&path).unwrap();
        let v1 = serde_json::json!({
            "version": 1,
            "chart_sha256": replay.chart_sha256,
            "played_at": replay.played_at,
            "events": replay.events,
        });
        fs::write(path, toml::to_string(&v1).unwrap()).unwrap();
        let path = self.root.join("profiles/default/profile.toml");
        let mut profile = load_profile_config(&path).unwrap();
        profile.play.key_mode_conversion = KeyModeConversionConfig::SevenToSix;
        profile.lane.classic_hispeed_step = f32::NAN;
        save_profile_config(&path, &profile).unwrap();
        self.options.seed = Some(42);
    }

    #[cfg(windows)]
    fn nvenc_command(&self, output: &Path) -> std::process::Command {
        use std::os::windows::process::CommandExt;

        let mut command =
            std::process::Command::new(std::env::var_os("BMZ_TEST_NVENC_WORKER").unwrap());
        command
            .args([
                "export",
                "video",
                "--profile=default",
                "--metadata",
                "--overwrite",
                "--encoder=nvenc",
                "--resolution=320x180",
                "--fps",
                &self.options.fps.ffmpeg(),
            ])
            .arg("--ffmpeg")
            .arg(&self.options.ffmpeg)
            .arg("--output")
            .arg(output)
            .arg(&self.options.chart)
            .env("BMZ_RESOURCE_DIR", &self.paths.resource_dir)
            .env("BMZ_DATA_DIR", &self.paths.data_dir)
            .env("BMZ_CACHE_DIR", &self.paths.cache_dir)
            .env("BMZ_LOGS_DIR", &self.paths.logs_dir)
            .env_remove("BMZ_VIDEO_EXPORT_DISABLE_DX12_NVENC")
            .env_remove("BMZ_TEST_NVENC_FAULT")
            .env_remove("BMZ_TEST_NVENC_TRACE")
            .env_remove("BMZ_TEST_NVENC_RESUME")
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        if let Some(slot) = self.options.replay_slot {
            command.arg(format!("--replay-slot={slot}"));
        } else if let Some(seed) = self.options.seed {
            command.arg(format!("--seed={seed}"));
        }
        command
    }
    fn save_replay_at_freq(&mut self, freq: i8, mode: bmz_core::freq::FreqAudioMode) {
        use crate::storage::{
            migration::{SCORE_MIGRATIONS, run_migrations},
            replay::ReplayFile,
            score_db::{ReplaySlotRecord, ScoreDatabase, ScoreSourceKind},
        };
        use bmz_core::{input::InputKind, replay::ReplayEvent};
        let prepared = prepare::prepare(&self.options, &self.paths, Some("default")).unwrap();
        let key = prepared.play.score_key;
        let chart = &prepared.play.session.chart;
        let mut events = Vec::new();
        for lane in bmz_core::lane::Lane::ALL {
            for note in chart.notes_for_lane(lane) {
                use bmz_chart::model::NoteKind;
                match note.kind {
                    NoteKind::Tap => {
                        events.push(ReplayEvent {
                            applied_after: None,
                            lane,
                            kind: InputKind::Press,
                            time: note.time,
                            device_kind: Default::default(),
                            scratch_direction: None,
                        });
                        events.push(ReplayEvent {
                            applied_after: None,
                            lane,
                            kind: InputKind::Release,
                            time: TimeUs(note.time.0 + 10000),
                            device_kind: Default::default(),
                            scratch_direction: None,
                        });
                    }
                    NoteKind::LongStart | NoteKind::LongEnd => events.push(ReplayEvent {
                        applied_after: None,
                        lane,
                        kind: if note.kind == NoteKind::LongStart {
                            InputKind::Press
                        } else {
                            InputKind::Release
                        },
                        time: note.time,
                        device_kind: Default::default(),
                        scratch_direction: None,
                    }),
                    _ => {}
                }
            }
        }
        let arrange = &prepared.play.applied_arrange;
        let mut file = ReplayFile::new_with_policy(
            chart.identity.file_sha256,
            key.ln_policy,
            key.double_option,
            0,
            None,
            arrange.arrange,
            arrange.arrange_2p,
            arrange.seed,
            arrange.pattern.clone(),
            events,
        )
        .with_randomization(
            arrange.seed_2p,
            arrange.bms_random_choices.clone(),
            arrange.bms_switch_choices.clone(),
        )
        .with_freq_semitones(freq);
        file.freq_audio_mode = mode;
        // A current play result records the rule in both the file and the slot.
        file.rule_mode = Some(key.rule_mode);
        let replay_root = self.root.join("profiles/default/replay");
        fs::create_dir_all(&replay_root).unwrap();
        crate::storage::replay::save_replay(&replay_root.join("fixture.json"), &file).unwrap();
        let mut db = ScoreDatabase::open(&self.root.join("profiles/default/score.db")).unwrap();
        run_migrations(db.conn_mut(), SCORE_MIGRATIONS).unwrap();
        db.upsert_replay_slot(&ReplaySlotRecord {
            chart_sha256: chart.identity.file_sha256,
            ln_policy: key.ln_policy,
            double_option: key.double_option,
            rule_mode: key.rule_mode,
            slot: 0,
            rule: crate::config::profile_config::ReplaySlotRule::Always,
            replay_path: "replay/fixture.json".into(),
            played_at: 0,
            ex_score: None,
            bp: None,
            cb: None,
            max_combo: None,
            clear_rank: None,
            source_kind: ScoreSourceKind::Local,
            source_path: String::new(),
            source_fingerprint: String::new(),
        })
        .unwrap();
        self.options.replay_slot = Some(1);
        self.options.seed = None;
    }
}

#[test]
fn battle_export_keeps_the_sp_skin_slot_and_displays_autoplay_on_both_sides() {
    let mut fixture = Fixture::new();
    fixture.options.battle = true;
    let prepared = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
    let session = &prepared.play.session;
    assert_eq!(prepared.mode, crate::select_options::SessionMode::AutoplayBattle);
    assert!(matches!(
        (session.key_modes().input().raw(), session.chart.layout_key_mode().raw()),
        (bmz_core::lane::KeyMode::K5, bmz_core::lane::KeyMode::K10)
            | (bmz_core::lane::KeyMode::K7, bmz_core::lane::KeyMode::K14)
    ));
    assert!(session.autoplay.is_some());
    assert!(session.opponent.score.is_some());
    assert!(session.display_only_lane_mask.iter().any(|&display_only| display_only));
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn save_perfect_ghost(fixture: &Fixture, notes: u32) {
    use crate::config::profile_config::TargetOptionConfig;
    use crate::storage::migration::{SCORE_MIGRATIONS, run_migrations};
    use crate::storage::score_db::{ScoreDatabase, fixture_score_record};

    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&path).unwrap();
    profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K5);
    profile.play.target = TargetOptionConfig::Max;
    crate::config::save::save_profile_config(&path, &profile).unwrap();
    let key =
        prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap().play.score_key;
    let mut record = fixture_score_record(2 * notes, bmz_core::clear::ClearType::Max);
    record.chart_sha256 = key.chart_sha256;
    record.ln_policy = key.ln_policy;
    record.rule_mode = key.rule_mode.as_str().to_owned();
    let mut db = ScoreDatabase::open(&fixture.root.join("profiles/default/score.db")).unwrap();
    run_migrations(db.conn_mut(), SCORE_MIGRATIONS).unwrap();
    db.insert_score(&record).unwrap();
}

#[test]
fn battle_export_uses_the_primary_total_for_mybest_and_rank_targets() {
    let mut fixture = Fixture::new();
    let notes = 3;
    save_perfect_ghost(&fixture, notes);
    fixture.options.battle = true;
    let battle = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
    assert_eq!(battle.play.session.scored_total_notes, notes);
    assert_eq!(battle.ghost, Some(vec![0; notes as usize]));
    let snapshot = fixture.simulation().snapshot(0, &Default::default());
    assert_eq!(snapshot.target_ex_score, Some(2 * notes));
}

#[test]
fn battle_export_rank_target_follows_the_selected_branch() {
    let mut fixture = Fixture::new();
    fs::write(
        &fixture.options.chart,
        "#BPM 120\n#WAV01 click.wav\n#00011:00000001\n\
         #CONDITIONAL 1\n#WHEN AUTO==1\n#00111:0101\n#DEFAULT\n#00111:01\n#ENDCONDITIONAL\n",
    )
    .unwrap();
    save_perfect_ghost(&fixture, 3);
    fixture.options.battle = true;
    let mut simulation = fixture.simulation();
    for (us, notes) in [(0, 2), (5_300_000, 3)] {
        simulation.advance_to(us * 48_000 / 1_000_000, |_| Ok(())).unwrap();
        let snapshot = simulation.snapshot(us as i64, &Default::default());
        assert_eq!(snapshot.target_ex_score, Some(2 * notes));
        if us > 0 {
            assert_eq!(snapshot.projected_best_ex_score, Some(6));
        }
    }
}

#[test]
fn video_export_graphs_follow_the_selected_branch() {
    let fixture = Fixture::new();
    fs::write(
        &fixture.options.chart,
        "#BPM 120\n#WAV01 click.wav\n#00011:00000001\n\
         #CONDITIONAL 1\n#WHEN AUTO==1\n#00111:0101\n\
         #DEFAULT\n#00111:01\n#00311:01\n#ENDCONDITIONAL\n",
    )
    .unwrap();
    let mut simulation = fixture.simulation();
    let advance_to = |simulation: &mut simulation::Simulation, scene_us: u64| {
        simulation.advance_to(scene_us * 48_000 / 1_000_000, |_| Ok(())).unwrap();
        simulation.snapshot(scene_us as i64, &Default::default()).play_note_graphs
    };
    let before = advance_to(&mut simulation, 2_000_000);
    assert_eq!(before.notes[6].values[5], 1);
    let after = advance_to(&mut simulation, 4_300_000);
    assert_ne!(before.judge_revision, after.judge_revision);
    assert_eq!(after.notes.len(), 4);
    for second in [1, 2, 3] {
        assert_eq!(after.notes[second].values[5], 1);
        assert_eq!(after.judge[second].values, [0, 1, 0, 0, 0, 0]);
        assert_eq!(after.early_late[second].values[1], 1);
    }
}

#[test]
fn ranking_targets_keep_the_live_play_placeholder_in_lua_load_and_frames() {
    use crate::config::profile_config::{RivalEntry, RivalSourceConfig, TargetOptionConfig};

    let fixture = Fixture::new();
    let path = fixture.root.join("profiles/default/profile.toml");
    for (target, has_rival, name) in [
        (TargetOptionConfig::IrTop, false, "NO DATA"),
        (TargetOptionConfig::RivalIndex(1), false, "NO RIVAL"),
        (TargetOptionConfig::RivalIndex(1), true, "NO DATA"),
    ] {
        let mut profile = crate::config::load::load_profile_config(&path).unwrap();
        profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K5);
        profile.play.target = target;
        profile.rival.entries.clear();
        if has_rival {
            profile.rival.entries.push(RivalEntry {
                id: "rival".into(),
                display_name: "Rival".into(),
                source: RivalSourceConfig::LocalProfile,
                profile_id: "rival".into(),
                path: String::new(),
                ir_service: String::new(),
                ir_user_id: String::new(),
            });
        }
        crate::config::save::save_profile_config(&path, &profile).unwrap();

        let prepared = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
        let load = crate::app::offline_skin_load_state(
            &prepared.play,
            &prepared.profile,
            prepared.best,
            prepared.mode,
        );
        assert_eq!(load.text_values[&1], name, "{target:?}");

        let mut simulation = fixture.simulation();
        simulation.advance_to(48_000, |_| Ok(())).unwrap();
        let snapshot = simulation.snapshot(1_000_000, &Default::default());
        assert_eq!(snapshot.effective_target_name.as_deref(), Some(name), "{target:?}");
        assert_eq!(snapshot.target_ex_score, Some(0), "{target:?}");
    }
}

fn checked_autoplay_export(
    options: &VideoExportOptions,
    paths: &AppPaths,
    queued: bool,
) -> prepare::Prepared {
    let snapshot = queued.then(|| queued::QueuedExportProfile {
        chart_sha256: bmz_chart::hash::compute_chart_identity(&fs::read(&options.chart).unwrap())
            .file_sha256,
        profile_toml: fs::read_to_string(
            crate::paths::resolve_profile_paths(paths, "default").unwrap().profile_toml,
        )
        .unwrap(),
        ir_table_source_prefix: None,
        slot_selection: None,
        result_source_mode: None,
        result_replay: None,
    });
    let inspected = crate::cli::effective_options(
        &crate::cli::Command::Export(options.clone()),
        paths,
        Some("default"),
        snapshot.as_ref(),
    )
    .unwrap();
    let inputs =
        prepare::load_inputs_with_profile(options, paths, Some("default"), snapshot).unwrap();
    let check = |prepared: &prepare::Prepared| {
        let metadata = prepared.metadata_profile();
        assert_eq!(inspected["play"]["rule_mode"], serde_json::json!(metadata.play.rule_mode));
        assert_eq!(inspected["play"]["hs_fix"], serde_json::json!(metadata.play.hs_fix));
        assert_eq!(inspected["lane"]["classic_hispeed"], serde_json::json!(metadata.lane.hispeed));
    };
    #[cfg(windows)]
    check(&inputs.direct_inputs().unwrap().prepare(options).unwrap().start().unwrap());
    let prepared = inputs.start().unwrap();
    check(&prepared);
    prepared
}

#[test]
fn converted_autoplay_inspection_matches_direct_and_queued_export_metadata() {
    use crate::config::profile_config::{
        HsFixConfig, KeyModeConversionConfig, SevenToNineRuleMode,
    };
    use bmz_core::key_mode::InputKeyMode;

    let mut fixture = Fixture::new();
    let bytes = b"#TITLE Convert\n#BPM 120\n#WAV01 click.wav\n#00119:01\n";
    fs::write(&fixture.options.chart, bytes).unwrap();
    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&path).unwrap();
    profile.play.key_mode_conversion = KeyModeConversionConfig::SevenToNine;
    profile.play.seven_to_nine_rule_mode = SevenToNineRuleMode::Keys9;
    profile.play.hs_fix = HsFixConfig::Off;
    profile.lane.hispeed = 2.0;
    profile.activate_play_mode(InputKeyMode::K9);
    profile.play.hs_fix = HsFixConfig::MainBpm;
    profile.lane.hispeed = 3.5;
    profile.activate_play_mode(InputKeyMode::K14);
    profile.play.hs_fix = HsFixConfig::MaxBpm;
    profile.lane.hispeed = 4.0;
    crate::config::save::save_profile_config(&path, &profile).unwrap();
    let check = |options: &VideoExportOptions, queued: bool, fix: HsFixConfig, speed: f32| {
        let metadata = checked_autoplay_export(options, &fixture.paths, queued).metadata_profile();
        assert_eq!(metadata.play.hs_fix, fix);
        assert_eq!(metadata.lane.hispeed, speed);
    };
    let options = &mut fixture.options;
    check(options, false, HsFixConfig::MainBpm, 3.5);
    check(options, true, HsFixConfig::MainBpm, 3.5);
    options.play_overrides.values.insert("hs-fix".into(), "MinBpm".into());
    check(options, true, HsFixConfig::MinBpm, 3.5);
    options.play_overrides.values.clear();
    options.battle = true;
    check(options, false, HsFixConfig::Off, 2.0);
    options.battle = false;
    options.play_overrides.values.insert("double-option".into(), "Battle".into());
    check(options, false, HsFixConfig::MaxBpm, 4.0);

    // A replay's applied layout isn't known until the replay itself is loaded.
    options.play_overrides.values.clear();
    options.replay_slot = Some(1);
    options.seed = None;
    let slot = crate::cli::effective_options(
        &crate::cli::Command::Export(options.clone()),
        &fixture.paths,
        Some("default"),
        None,
    )
    .unwrap();
    assert_eq!(slot["play"]["hs_fix"], "Off");
    assert_eq!(slot["lane"]["classic_hispeed"], 2.0);
}

#[test]
fn autoplay_inspection_uses_the_lr2_branch_selected_for_export() {
    use crate::config::profile_config::HsFixConfig;
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};
    use bmz_gameplay::rule::RuleMode;

    let mut fixture = Fixture::new();
    let bytes = b"#TITLE Test\n#BPM 180\n#WAV01 click.wav\n#00111:01\n#RANDOM 2\n#IF 2\n#00219:01\n#ENDIF\n#ENDRANDOM\n";
    fs::write(&fixture.options.chart, bytes).unwrap();
    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&path).unwrap();
    profile.play.rule_mode = RuleMode::Lr2;
    profile.play.hs_fix = HsFixConfig::Off;
    profile.lane.hispeed = 2.0;
    profile.activate_play_mode(InputKeyMode::K5);
    profile.play.rule_mode = RuleMode::Dx;
    profile.play.hs_fix = HsFixConfig::MaxBpm;
    profile.lane.hispeed = 3.0;
    crate::config::save::save_profile_config(&path, &profile).unwrap();

    // With seed 0 the normal import sees #IF 2 (7K), LR2 plays #IF 1 (5K).
    fixture.options.seed = Some(0);
    fixture.options.play_overrides.seed = Some(0);
    for queued in [false, true] {
        let prepared = checked_autoplay_export(&fixture.options, &fixture.paths, queued);
        assert_eq!(prepared.profile.active_source_mode, SourceKeyMode::K7);
        assert_eq!(prepared.play.session.key_modes().input(), InputKeyMode::K5);
        let metadata = prepared.metadata_profile();
        assert_eq!(metadata.play.rule_mode, RuleMode::Lr2);
        assert_eq!(metadata.play.hs_fix, HsFixConfig::MaxBpm);
        assert_eq!(metadata.lane.hispeed, 3.0);
    }
}

#[test]
fn battle_eligibility_uses_the_played_lr2_branch_in_both_directions() {
    use bmz_core::key_mode::InputKeyMode;
    use bmz_gameplay::rule::RuleMode;

    let mut fixture = Fixture::new();
    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&path).unwrap();
    for mode in [InputKeyMode::K5, InputKeyMode::K10] {
        profile.activate_play_mode(mode);
        profile.play.rule_mode = RuleMode::Lr2;
    }
    crate::config::save::save_profile_config(&path, &profile).unwrap();
    fixture.options.battle = true;
    fixture.options.seed = Some(0);
    fixture.options.play_overrides.seed = Some(0);
    for branch in [1, 2] {
        fs::write(&fixture.options.chart, format!(
            "#TITLE Test\n#BPM 180\n#WAV01 click.wav\n#00111:01\n#RANDOM 2\n#IF {branch}\n#00221:01\n#ENDIF\n#ENDRANDOM\n"
        )).unwrap();
        let inspected = crate::cli::effective_options(
            &crate::cli::Command::Export(fixture.options.clone()),
            &fixture.paths,
            Some("default"),
            None,
        );
        let export = prepare::load_inputs(&fixture.options, &fixture.paths, Some("default"));
        if branch == 1 {
            // LR2 plays the 10K branch even though the initial import saw 5K.
            assert!(inspected.unwrap_err().to_string().contains("--battle"));
            assert!(export.err().unwrap().to_string().contains("--battle"));
        } else {
            inspected.unwrap();
            let prepared = export.unwrap().start().unwrap();
            assert!(prepared.play.session.key_modes().has_display_only_opponent());
            assert_eq!(prepared.play.session.key_modes().input(), InputKeyMode::K5);
        }
    }
}

#[test]
fn converted_export_uses_the_input_hs_fix_with_cli_precedence() {
    use crate::config::profile_config::{HsFixConfig, KeyModeConversionConfig};
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};

    let mut fixture = Fixture::new();
    fs::write(&fixture.options.chart, "#TITLE Convert\n#BPM 120\n#WAV01 click.wav\n#00119:01\n")
        .unwrap();
    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&path).unwrap();
    profile.play.key_mode_conversion = KeyModeConversionConfig::SpToDp;
    profile.play.hs_fix = HsFixConfig::StartBpm;
    profile.activate_play_mode(InputKeyMode::K14);
    profile.play.hs_fix = HsFixConfig::MaxBpm;
    crate::config::save::save_profile_config(&path, &profile).unwrap();
    for (override_value, expected) in [(None, 2), (Some("MinBpm"), 4)] {
        if let Some(value) = override_value {
            fixture.options.play_overrides.values.insert("hs-fix".into(), value.into());
        }
        let inputs =
            prepare::load_inputs(&fixture.options, &fixture.paths, Some("default")).unwrap();
        let check = |prepared: prepare::Prepared| {
            assert_eq!(prepared.profile.active_source_mode, SourceKeyMode::K7);
            assert_eq!(prepared.play.session.key_modes().input(), InputKeyMode::K14);
            assert_eq!(prepared.play.session.hsfix_index, expected);
            assert_eq!(prepared.play.skin_attempt.hsfix_index, Some(expected as usize));
        };
        #[cfg(windows)]
        check(inputs.direct_inputs().unwrap().prepare(&fixture.options).unwrap().start().unwrap());
        check(inputs.start().unwrap());
    }
}

#[test]
fn converted_export_keeps_source_scoring_and_uses_input_fast_slow() {
    use crate::config::profile_config::{FastSlowDisplayScope, KeyModeConversionConfig};
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};
    let fixture = Fixture::new();
    fs::write(&fixture.options.chart, "#TITLE Convert\n#BPM 120\n#WAV01 click.wav\n#00119:01\n")
        .unwrap();
    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&path).unwrap();
    profile.play.key_mode_conversion = KeyModeConversionConfig::SevenToNine;
    profile.judge.fast_slow_display_scope = FastSlowDisplayScope::Auto;
    profile.activate_play_mode(InputKeyMode::K9);
    profile.judge.fast_slow_display_scope = FastSlowDisplayScope::ThresholdMs;
    profile.judge.fast_slow_display_threshold_ms = 3;
    crate::config::save::save_profile_config(&path, &profile).unwrap();
    let inputs = prepare::load_inputs(&fixture.options, &fixture.paths, Some("default")).unwrap();
    let check = |prepared: prepare::Prepared| {
        assert_eq!(prepared.profile.active_source_mode, SourceKeyMode::K7);
        assert_eq!(prepared.play.session.key_modes().input(), InputKeyMode::K9);
        assert_eq!(prepared.profile.judge.fast_slow_display_scope, FastSlowDisplayScope::Auto);
        assert_eq!(prepared.input_judge.fast_slow_display_scope, FastSlowDisplayScope::ThresholdMs);
        assert_eq!(prepared.input_judge.fast_slow_display_threshold_ms, 3);
    };
    #[cfg(windows)]
    check(inputs.direct_inputs().unwrap().prepare(&fixture.options).unwrap().start().unwrap());
    check(inputs.start().unwrap());
}

#[test]
fn export_play_snapshot_includes_arrange_and_mode_metadata() {
    use crate::config::profile_config::RandomOptionConfig;
    use bmz_gameplay::rule::RuleMode;

    let fixture = Fixture::new();
    let profile_path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&profile_path).unwrap();
    profile.play.random = RandomOptionConfig::Random;
    profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K5);
    profile.play.rule_mode = RuleMode::Lr2Oraja;
    crate::config::save::save_profile_config(&profile_path, &profile).unwrap();

    let mut simulation = fixture.simulation();
    simulation.advance_to(48_000, |_| Ok(())).unwrap();
    let snapshot = simulation.snapshot(1_000_000, &Default::default());
    let play = &simulation.prepared.play;

    assert_eq!(snapshot.arrange, "RANDOM");
    assert_eq!(snapshot.arrange_2p, play.applied_arrange.arrange_2p.as_str());
    assert_eq!(
        snapshot.lane_shuffle_pattern,
        play.applied_arrange.pattern.clone().unwrap_or_default()
    );
    assert!(!snapshot.lane_shuffle_pattern.is_empty());
    assert_eq!(snapshot.skin_attempt, play.skin_attempt);
    assert_eq!(
        snapshot.rule_mode_index,
        crate::skin_extension::rule_mode_index(RuleMode::Lr2Oraja)
    );
    assert_eq!(
        snapshot.ln_score_policy_index,
        Some(crate::skin_extension::ln_score_policy_index(play.score_key.ln_policy))
    );
    assert_eq!(snapshot.practice_mode, play.practice_mode);
    assert!(!snapshot.score_save_enabled);
}

#[test]
fn fps_and_consumer_stalls_do_not_change_pcm_or_judgements() {
    let simulate = |fps: u64| {
        let fixture = Fixture::new();
        let profile_path = fixture.root.join("profiles/default/profile.toml");
        let profile_before = fs::read(&profile_path).unwrap();
        let mut simulation = fixture.simulation();
        let mut pcm = Vec::new();
        for frame in 0..=fps * 12 {
            simulation
                .advance_to(frame * 48000 / fps, |block| {
                    pcm.extend_from_slice(block);
                    Ok(())
                })
                .unwrap();
            let snapshot =
                simulation.snapshot((frame * 1_000_000 / fps) as i64, &Default::default());
            if frame == 0 {
                assert_eq!(snapshot.ready_elapsed_time, None);
            }
            if frame == fps {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            simulation.acknowledge_frame();
        }
        assert!(pcm.iter().any(|value| value.abs() > 0.1), "fixture must generate audible PCM");
        assert!(!fixture.paths.library_db.exists());
        assert!(!fixture.root.join("profiles/default/score.db").exists());
        assert_eq!(profile_before, fs::read(profile_path).unwrap());
        (pcm, format!("{:?}", simulation.prepared.play.session.score), simulation.exit_us)
    };
    // Keep these simulations off the shared Rayon pool used by the scan tests.
    std::thread::scope(|scope| {
        let rates = [30, 60, 120];
        let workers = rates.map(|fps| scope.spawn(move || simulate(fps)));

        let fixture = Fixture::new();
        let profile_path = fixture.root.join("profiles/default/profile.toml");
        let profile_before = fs::read(&profile_path).unwrap();
        let mut sample_at_a_time = fixture.simulation();
        let mut pcm = Vec::new();
        for sample in 1..=48_000 * 12 {
            sample_at_a_time
                .advance_to(sample, |block| {
                    pcm.extend_from_slice(block);
                    Ok(())
                })
                .unwrap();
            sample_at_a_time.acknowledge_frame();
        }
        let reference = (
            pcm,
            format!("{:?}", sample_at_a_time.prepared.play.session.score),
            sample_at_a_time.exit_us,
        );
        assert!(!fixture.paths.library_db.exists());
        assert!(!fixture.root.join("profiles/default/score.db").exists());
        assert_eq!(profile_before, fs::read(profile_path).unwrap());

        for (fps, worker) in rates.into_iter().zip(workers) {
            let (pcm, score, exit) = worker.join().unwrap();
            assert!(reference.0 == pcm, "{fps} FPS changed the exported PCM");
            assert_eq!(reference.1, score, "{fps} FPS changed the score");
            assert_eq!(reference.2, exit, "{fps} FPS changed the exit time");
        }
    });
}

/// 48 kHz mono 16-bit PCM of a constant sample.
fn write_constant_wav(path: &Path, frames: u32, value: i16) {
    let data_len = frames * 2;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + data_len).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(48000_u32.to_le_bytes());
    wav.extend(96000_u32.to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(data_len.to_le_bytes());
    for _ in 0..frames {
        wav.extend(value.to_le_bytes());
    }
    fs::write(path, wav).unwrap();
}

#[test]
fn play_skin_lua_audio_and_volume_effects_reach_pcm_at_any_fps() {
    use bmz_render::skin::{
        SkinAudioActionDef, SkinAudioActionKind, SkinLuaEffect, SkinVolumeChannel,
    };
    let simulate = |fps: u64| {
        let fixture = Fixture::new();
        let profile_before = fs::read(fixture.root.join("profiles/default/profile.toml")).unwrap();
        let se = fixture.root.join("se.wav");
        // 0.1 s, so the one-shot at 1.2 s ends before the window closes.
        write_constant_wav(&se, 4800, 8192);
        let audio = |action| {
            SkinLuaEffect::Audio(SkinAudioActionDef {
                action,
                path: se.to_string_lossy().into_owned(),
                volume: 1.0,
            })
        };
        // Effects a Lua time condition would emit on the frame drawn at these scene times.
        let effects_at = |scene_ms: u64| match scene_ms {
            0 => vec![
                SkinLuaEffect::SetVolume { channel: SkinVolumeChannel::Key, value: 0.0 },
                SkinLuaEffect::SetVolume { channel: SkinVolumeChannel::Bgm, value: 0.0 },
            ],
            500 => vec![audio(SkinAudioActionKind::Loop)],
            800 => vec![audio(SkinAudioActionKind::Stop)],
            1200 => vec![audio(SkinAudioActionKind::Play)],
            _ => Vec::new(),
        };
        let mut simulation = fixture.simulation();
        let mut pcm = Vec::new();
        for frame in 0..=fps * 3 / 2 {
            simulation
                .advance_to(frame * 48000 / fps, |block| {
                    pcm.extend_from_slice(block);
                    Ok(())
                })
                .unwrap();
            let scene_us = frame * 1_000_000 / fps;
            simulation.acknowledge_frame();
            if scene_us.is_multiple_of(1000) {
                simulation.apply_skin_lua_effects(effects_at(scene_us / 1000));
            }
        }
        assert_eq!(simulation.prepared.profile.audio_mix.key_volume, 0);
        assert_eq!(simulation.prepared.play.session.audio_mix.key_volume, 0.0);
        let window = |from_ms: usize, to_ms: usize| &pcm[from_ms * 96..to_ms * 96];
        let silent = |samples: &[f32]| samples.iter().all(|value| value.abs() < 1e-6);
        let audible = |samples: &[f32]| samples.iter().all(|value| value.abs() > 0.01);
        // The chart's keysounds (0.9 s onward) stay silent after the key volume change.
        assert!(silent(window(0, 500)));
        assert!(audible(window(501, 800)), "audio_loop must sound until audio_stop");
        assert!(silent(window(810, 1200)), "audio_stop and key volume 0 must silence");
        assert!(audible(window(1201, 1300)), "audio_play must sound once");
        assert!(silent(window(1310, 1500)));
        drop(simulation);
        assert_eq!(
            profile_before,
            fs::read(fixture.root.join("profiles/default/profile.toml")).unwrap()
        );
        pcm
    };
    let [at_30, at_60, at_120] = std::thread::scope(|scope| {
        [30, 60, 120]
            .map(|fps| scope.spawn(move || simulate(fps)))
            .map(|worker| worker.join().unwrap())
    });
    assert_eq!(at_30, at_60, "60 fps changed the PCM");
    assert_eq!(at_30, at_120, "120 fps changed the PCM");
}

#[test]
fn scene_timing_includes_entry_and_exit_animation() {
    let fixture = Fixture::new();
    let mut simulation = fixture.simulation();
    simulation.advance_to(4800, |_| Ok(())).unwrap();
    assert!(simulation.snapshot(100000, &Default::default()).ready_elapsed_time.is_none());
    simulation.advance_to(9600, |_| Ok(())).unwrap();
    assert_eq!(
        simulation.snapshot(200000, &Default::default()).ready_elapsed_time,
        Some(TimeUs(0))
    );
    simulation.advance_to(48000 * 12, |_| Ok(())).unwrap();
    let end = simulation.exit_us.expect("must finish");
    let fading = simulation.snapshot(end - 100000, &Default::default());
    assert_eq!(fading.fadeout_elapsed_ms, Some(200));
}

#[test]
fn clear_completion_starts_at_settlement_with_a_short_animation() {
    assert_clear_completion_timing(2000);
}

#[test]
fn clear_completion_starts_at_settlement_with_a_long_animation() {
    assert_clear_completion_timing(8000);
}

fn assert_clear_completion_timing(duration_ms: i64) {
    let fixture = Fixture::new();
    fs::write(
        fixture.options.chart.clone(),
        "#TITLE Clear timing\n#BPM 120\n#TOTAL 1000\n#WAV01 click.wav\n#00111:0101010101010101\n",
    )
    .unwrap();
    let mut simulation = fixture.simulation_with_completion(0, 0, duration_ms * 1000);
    // Miss the first note, then autoplay the rest to obtain a non-FC clear.
    let autoplay = simulation.prepared.play.session.autoplay.take();
    simulation.advance_to(48_000 * 27 / 10, |_| Ok(())).unwrap();
    simulation.prepared.play.session.autoplay = autoplay;
    simulation.advance_to(48_000 * 5, |_| Ok(())).unwrap();
    let snapshot = simulation.snapshot(5_000_000, &Default::default());
    assert!(snapshot.gauge >= snapshot.gauge_border);
    assert_eq!(snapshot.full_combo_elapsed_ms, None);
    assert_eq!(snapshot.music_end_elapsed_ms, None);
    assert!(snapshot.result_settled_elapsed_ms.is_some_and(|elapsed| elapsed > 0));
    let settled = simulation.prepared.play.session.natural_result_settled_at.unwrap();

    simulation.advance_to(48_000 * 10, |_| Ok(())).unwrap();
    let snapshot = simulation.snapshot(10_000_000, &Default::default());
    let music_elapsed = snapshot.music_end_elapsed_ms.unwrap();
    let settled_elapsed = snapshot.result_settled_elapsed_ms.unwrap();
    assert!(settled_elapsed > music_elapsed);
    assert_eq!(simulation.prepared.play.session.natural_result_settled_at, Some(settled));
    let remaining_ms = (duration_ms - i64::from(settled_elapsed - music_elapsed)).max(0);
    let finish_us = 10_000_000 - i64::from(music_elapsed) * 1000;
    let expected_exit_us = finish_us + remaining_ms.max(100) * 1000 + 300_000;
    // Snapshot timer values truncate sub-millisecond audio-frame times.
    assert!((simulation.exit_us.unwrap() - expected_exit_us).abs() < 2000);
}

#[test]
fn presentation_timing_keeps_chart_frozen_until_normal_countdown() {
    let fixture = Fixture::new();
    // Loading: 0..0.3s; READY animation: 0.3..0.8s; countdown: 0.6..0.8s.
    let mut simulation = fixture.simulation_with_presentation(300_000, 500_000);
    for (scene_us, chart_us, ready_us) in [
        (0, -200_000, None),
        (300_000, -200_000, Some(0)),
        (599_000, -200_000, Some(299_000)),
        (700_000, -100_000, Some(400_000)),
        (800_000, 0, Some(500_000)),
    ] {
        simulation.advance_to(scene_us as u64 * 48_000 / 1_000_000, |_| Ok(())).unwrap();
        let snapshot = simulation.snapshot(scene_us, &Default::default());
        assert_eq!(snapshot.time, TimeUs(chart_us));
        assert_eq!(snapshot.ready_elapsed_time, ready_us.map(TimeUs));
        assert_eq!(simulation.prepared.play.session.score.ex_score(), 0);
    }
    simulation.advance_to(48_000 * 12, |_| Ok(())).unwrap();
    let expected =
        bmz_gameplay::score::scored_note_count(&simulation.prepared.play.session.chart) * 2;
    assert_eq!(simulation.prepared.play.session.score.ex_score(), expected);
}

#[test]
fn saved_freq_replay_scales_chart_duration_and_uses_recorded_audio_mode() {
    use bmz_core::freq::FreqAudioMode::{Frequency, Speed, Unprocessed};
    let mut fixture = Fixture::new();
    fs::write(
        &fixture.options.chart,
        "#TITLE FREQ fixture\n#BPM 120\n#WAV01 click.wav\n#00111:01\n",
    )
    .unwrap();
    // A 100ms, 1kHz tone makes rate and pitch observable in the actual mixed PCM.
    let samples: Vec<i16> = (0..4800)
        .map(|frame| ((f64::from(frame) * std::f64::consts::TAU / 48.0).sin() * 16000.0) as i16)
        .collect();
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + samples.len() as u32 * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(48000_u32.to_le_bytes());
    wav.extend(96000_u32.to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((samples.len() as u32 * 2).to_le_bytes());
    for sample in samples {
        wav.extend(sample.to_le_bytes());
    }
    fs::write(fixture.root.join("click.wav"), wav).unwrap();
    let mut durations = Vec::new();
    for (freq, rate, mode, period, tone_frames) in [
        (0, 100, Frequency, 48, 4800),
        (12, 200, Frequency, 24, 2400),
        (12, 200, Speed, 48, 2400),
        (12, 200, Unprocessed, 48, 4800),
    ] {
        // Prepare both from a real saved slot; profile defaults stay at FREQ 0.
        fixture.options.replay_slot = None;
        fixture.options.seed = Some(42);
        fixture.save_replay_at_freq(freq, mode);
        let mut simulation = fixture.simulation();
        assert_eq!(simulation.prepared.play.applied_arrange.freq_semitones, freq);
        assert_eq!(simulation.prepared.play.applied_arrange.freq_audio_mode, mode);
        assert_eq!(simulation.prepared.play.session.audio_clock.playback_rate_percent(), rate);
        assert_eq!(simulation.prepared.play.session.replay_judge_rate_percent, rate);
        let mut pcm = Vec::new();
        simulation
            .advance_to(48_000 * 12, |block| {
                pcm.extend_from_slice(block);
                Ok(())
            })
            .unwrap();
        let start = 19200 + 96000 * 100 / usize::from(rate);
        let tone: Vec<_> = pcm[start * 2..(start + tone_frames + 48) * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|frame| frame[0])
            .collect();
        let crossings: Vec<_> = tone
            .windows(2)
            .enumerate()
            .filter_map(|(i, pair)| (pair[0] <= 0.0 && pair[1] > 0.0).then_some(i))
            .collect();
        assert!(
            crossings.len().abs_diff(tone_frames / period) <= 3,
            "the tone must be present at its rate-scaled start for {mode:?}"
        );
        assert!(
            crossings.windows(2).filter(|pair| (pair[1] - pair[0]).abs_diff(period) > 1).count()
                <= 2
        );
        assert!(tone[tone_frames..].iter().all(|value| value.abs() < 0.0001));
        assert_eq!(simulation.prepared.play.session.score.ex_score(), 2);
        let at_one_second = simulation.snapshot(1_400_000, &Default::default());
        assert_eq!(at_one_second.skin_input.freq_semitones, freq);
        assert_eq!(at_one_second.playback_rate_percent, Some(rate));
        // The snapshot must use the same chart clock as judgement/audio.
        let expected = TimeUs(1_000_000 * i64::from(rate) / 100);
        assert_eq!(at_one_second.time, expected);
        durations.push(simulation.exit_us.unwrap() - 400_000 - 400_000);
    }
    assert!(durations[1..].iter().all(|duration| (durations[0] - duration * 2).abs() <= 1000));
}

fn result_snapshot(fixture: &Fixture) -> queued::QueuedExportProfile {
    let file = crate::storage::replay::load_replay(
        &fixture.root.join("profiles/default/replay/fixture.json"),
    )
    .unwrap();
    let snapshot = queued::QueuedExport {
        profile: queued::QueuedExportProfile {
            chart_sha256: file.chart_sha256_bytes().unwrap(),
            profile_toml: fs::read_to_string(fixture.root.join("profiles/default/profile.toml"))
                .unwrap(),
            ir_table_source_prefix: None,
            slot_selection: None,
            result_source_mode: None,
            result_replay: Some(Box::new(file)),
        },
        workspace: None,
    };
    serde_json::from_slice::<queued::QueuedExport>(&serde_json::to_vec(&snapshot).unwrap())
        .unwrap()
        .profile
}

#[test]
fn result_worker_uses_original_score_slot_and_played_hs_fix() {
    use crate::config::profile_config::{HsFixConfig, KeyModeConversionConfig};
    use crate::ln_policy::LnScorePolicy;
    use crate::ui::chart_tools::VideoExportPanel;
    use bmz_core::key_mode::{KeyTransformation, PlayKeyModes, SourceKeyMode};
    use bmz_gameplay::rule::RuleMode;

    let seven_to_nine = PlayKeyModes::try_new(
        SourceKeyMode::K7,
        KeyTransformation::SevenToNine { keep_seven_key_rules: true },
    )
    .unwrap();
    for (source, played, rule, extra) in [
        (SourceKeyMode::K5, PlayKeyModes::native(SourceKeyMode::K5), RuleMode::Dx, ""),
        (SourceKeyMode::K9, PlayKeyModes::native(SourceKeyMode::K9), RuleMode::Dx, ""),
        (SourceKeyMode::K7, seven_to_nine, RuleMode::Dx, "#00219:01\n"),
        // Only OpenLR2's layout scan treats an empty 2P channel as DP.
        (
            SourceKeyMode::K7,
            PlayKeyModes::native(SourceKeyMode::K14),
            RuleMode::Lr2,
            "#00219:01\n#00221:00\n",
        ),
    ] {
        let mut fixture = Fixture::new();
        if source == SourceKeyMode::K9 {
            fixture.options.chart.set_extension("pms");
        }
        fs::write(
            &fixture.options.chart,
            format!("#TITLE Result\n#BPM 120\n#WAV01 click.wav\n#00151:0101\n{extra}"),
        )
        .unwrap();
        fixture.save_replay();
        fixture.options.replay_slot = None;
        let mut profile = ProfileConfig::new_default("default", "Test", 1);
        profile.play.hs_fix = HsFixConfig::StartBpm;
        profile.activate_input_mode(played.input());
        profile.play.hs_fix = HsFixConfig::MaxBpm;
        let mut play = crate::app::video_export_test_play();
        let saved = result_snapshot(&fixture);
        play.result.chart_sha256 = saved.chart_sha256;
        play.summary.skin_attempt = bmz_render::snapshot::SkinAttemptState::resolved(played);
        play.rule_mode = rule;
        play.ln_policy = LnScorePolicy::ForceCn;
        if played == seven_to_nine {
            play.applied_arrange.key_mode_conversion = KeyModeConversionConfig::SevenToNine;
        }
        let mut queued = VideoExportPanel::result_snapshot(&profile, &play).unwrap();
        let serialized: ProfileConfig = toml::from_str(&queued.profile_toml).unwrap();
        let slot = serialized.source_options[source.raw().play_map_key()];
        assert_eq!(slot.rule_mode, rule);
        assert_eq!(slot.ln_mode_policy, play.ln_policy.as_setting());
        if source != SourceKeyMode::K7 {
            assert_eq!(serialized.play.rule_mode, RuleMode::Beatoraja);
        }
        queued.result_replay = saved.result_replay;
        // Exercise the snapshot fallback for old files without rule or LN overrides.
        let legacy = queued.result_replay.as_mut().unwrap();
        legacy.rule_mode = None;
        legacy.ln_policy.clear();
        let prepared = prepare::load_inputs_with_profile(
            &fixture.options,
            &fixture.paths,
            Some("default"),
            Some(queued),
        )
        .unwrap()
        .start()
        .unwrap();
        assert_eq!(prepared.profile.active_source_mode, source);
        assert_eq!(prepared.play.session.key_modes(), played);
        assert_eq!(prepared.play.score_key.rule_mode, rule);
        assert_eq!(prepared.play.score_key.ln_policy, play.ln_policy);
        assert_eq!(prepared.profile.play.hs_fix, HsFixConfig::MaxBpm);
        assert_eq!(prepared.play.session.hsfix_index, 2); // MAX BPM
    }
}

fn registered_random_slot() -> (Fixture, ProfileConfig, crate::storage::library_db::ChartListItem) {
    random_slot_with_header("")
}

fn random_slot_with_header(
    header: &str,
) -> (Fixture, ProfileConfig, crate::storage::library_db::ChartListItem) {
    use crate::config::{load::load_profile_config, save::save_profile_config};
    use crate::storage::library_db::LibraryDatabase;
    use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};
    use bmz_gameplay::rule::RuleMode;
    let mut fixture = Fixture::new();
    fs::write(
        &fixture.options.chart,
        format!("{header}#BPM 120\n#WAV01 click.wav\n#00111:01\n#RANDOM 2\n#IF 2\n#00219:01\n#ENDIF\n#ENDRANDOM\n"),
    )
    .unwrap();
    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = load_profile_config(&path).unwrap();
    profile.activate_play_mode(InputKeyMode::K5);
    profile.play.rule_mode = RuleMode::Dx;
    profile.activate_play_mode(InputKeyMode::K7);
    profile.play.rule_mode = RuleMode::Beatoraja;
    save_profile_config(&path, &profile).unwrap();
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    run_migrations(db.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
    let imported = crate::storage::import::import_chart_file(
        &mut db,
        &fixture.options.chart,
        None,
        Some(0),
        0,
    )
    .unwrap();
    assert_eq!(imported.chart.source_key_mode(), SourceKeyMode::K7);
    let row = db.list_charts_by_ids(&[imported.chart_id]).unwrap().pop().unwrap();
    drop(db);
    fixture.options.seed = Some(0);
    fixture.save_replay();
    (fixture, profile, row)
}

#[test]
fn replay_slot_uses_the_registered_layout_independent_of_the_import_seed() {
    use bmz_core::key_mode::SourceKeyMode;
    use bmz_gameplay::rule::RuleMode;

    let (fixture, _, _) = registered_random_slot();
    for seed in [0, 4096] {
        let prepared = prepare::load_inputs_with_seed(
            &fixture.options,
            &fixture.paths,
            Some("default"),
            None,
            seed,
        )
        .unwrap()
        .start()
        .unwrap();
        assert_eq!(prepared.profile.active_source_mode, SourceKeyMode::K7);
        assert_eq!(prepared.play.score_key.rule_mode, RuleMode::Beatoraja);
        assert_eq!(prepared.play.applied_arrange.bms_random_choices, [2]);
    }
}

#[test]
fn export_metadata_uses_the_replayed_input_layout_and_registered_scoring() {
    use crate::config::{
        profile_config::{FastSlowDisplayScope, HsFixConfig},
        save::save_profile_config,
    };
    use crate::storage::replay::{load_replay, save_replay};
    use crate::ui::chart_tools::VideoExportPanel;
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};
    use bmz_gameplay::rule::RuleMode;
    let (fixture, mut profile, row) = registered_random_slot();
    let path = fixture.root.join("profiles/default/replay/fixture.json");
    let mut file = load_replay(&path).unwrap();
    file.bms_random_choices = Some(vec![1]);
    save_replay(&path, &file).unwrap();
    profile.activate_play_mode(InputKeyMode::K5);
    profile.lane.hispeed = 3.0;
    profile.play.hs_fix = HsFixConfig::StartBpm;
    profile.judge.fast_slow_display_scope = FastSlowDisplayScope::ThresholdMs;
    profile.judge.fast_slow_display_threshold_ms = 3;
    profile.activate_play_mode(InputKeyMode::K7);
    profile.lane.hispeed = 1.0;
    profile.play.hs_fix = HsFixConfig::MinBpm;
    profile.judge.fast_slow_display_scope = FastSlowDisplayScope::Auto;
    save_profile_config(&fixture.root.join("profiles/default/profile.toml"), &profile).unwrap();
    for queued in [false, true] {
        let snapshot = queued
            .then(|| VideoExportPanel::snapshot(profile.clone(), row.sha256, Some(&row)).unwrap());
        let inputs = prepare::load_inputs_with_seed(
            &fixture.options,
            &fixture.paths,
            Some("default"),
            snapshot,
            0,
        )
        .unwrap();
        let worker = inputs.direct_inputs().unwrap().prepare(&fixture.options).unwrap();
        for prepared in [inputs.start().unwrap(), worker.start().unwrap()] {
            assert_eq!(prepared.play.session.key_modes().input(), InputKeyMode::K5);
            let metadata = prepared.metadata_profile();
            assert_eq!(metadata.active_source_mode, SourceKeyMode::K7);
            assert_eq!(metadata.play.rule_mode, RuleMode::Beatoraja);
            assert_eq!(metadata.lane.hispeed, 3.0);
            assert_eq!(metadata.play.hs_fix, HsFixConfig::StartBpm);
            assert_eq!(metadata.judge.fast_slow_display_scope, FastSlowDisplayScope::ThresholdMs);
            assert_eq!(metadata.judge.fast_slow_display_threshold_ms, 3);
        }
    }
}

#[test]
fn legacy_replay_uses_the_registered_judge_algorithm_in_both_export_paths() {
    use crate::config::{profile_config::JudgeAlgorithmConfig, save::save_profile_config};
    use crate::storage::replay::{load_replay, save_replay};
    use crate::ui::chart_tools::VideoExportPanel;
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};
    use bmz_gameplay::rule::RuleMode;
    let (fixture, mut profile, row) = registered_random_slot();
    let path = fixture.root.join("profiles/default/replay/fixture.json");
    let mut file = load_replay(&path).unwrap();
    file.version = 8;
    file.judge_algorithm = None;
    save_replay(&path, &file).unwrap();
    profile.activate_play_mode(InputKeyMode::K5);
    profile.judge.judge_algorithm = JudgeAlgorithmConfig::Lowest;
    profile.activate_play_mode(InputKeyMode::K7);
    profile.judge.judge_algorithm = JudgeAlgorithmConfig::Duration;
    save_profile_config(&fixture.root.join("profiles/default/profile.toml"), &profile).unwrap();
    for queued in [false, true] {
        for seed in [0, 4096] {
            let snapshot = queued.then(|| {
                VideoExportPanel::snapshot(profile.clone(), row.sha256, Some(&row)).unwrap()
            });
            let inputs = prepare::load_inputs_with_seed(
                &fixture.options,
                &fixture.paths,
                Some("default"),
                snapshot,
                seed,
            )
            .unwrap();
            let request = serde_json::to_vec(&inputs.direct_inputs().unwrap()).unwrap();
            let worker: prepare::DirectInputs = serde_json::from_slice(&request).unwrap();
            for (direct, prepared) in [
                (false, inputs.start().unwrap()),
                (true, worker.prepare(&fixture.options).unwrap().start().unwrap()),
            ] {
                assert_eq!(prepared.profile.active_source_mode, SourceKeyMode::K7);
                assert_eq!(prepared.play.score_key.rule_mode, RuleMode::Beatoraja);
                assert_eq!(prepared.play.applied_arrange.bms_random_choices, [2]);
                assert_eq!(
                    prepared.play.session.judge.core.algorithm,
                    bmz_gameplay::judge::model::JudgeAlgorithm::Duration,
                    "queued={queued}, direct={direct}, seed={seed}"
                );
            }
        }
    }
}

#[test]
fn replay_slot_reads_the_registered_layout_before_the_first_v53_library_migration() {
    use crate::storage::library_db::LibraryDatabase;
    use bmz_core::key_mode::SourceKeyMode;

    let (fixture, profile, row) = registered_random_slot();
    let path = &fixture.paths.library_db;
    let db = LibraryDatabase::open(path).unwrap();
    db.conn()
        .execute_batch("ALTER TABLE charts DROP COLUMN lr2_dsc; PRAGMA user_version=52;")
        .unwrap();
    drop(db);
    let slot = prepare::registered_slot_selection(
        &fixture.paths,
        &fixture.options.chart,
        row.sha256,
        &profile,
    )
    .unwrap()
    .unwrap();
    assert_eq!(slot.source_mode, SourceKeyMode::K7.raw());
    // The fallback import selects the wrong (5K) bucket at this seed.
    let prepared = prepare::load_inputs_with_seed(
        &fixture.options,
        &fixture.paths,
        Some("default"),
        None,
        4096,
    )
    .unwrap()
    .start()
    .unwrap();
    assert_eq!(prepared.play.applied_arrange.bms_random_choices, [2]);
    let db = LibraryDatabase::open_read_only(path).unwrap();
    let version: i64 =
        db.conn().pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
    assert_eq!(version, 52);
    assert!(db.conn().prepare("SELECT lr2_dsc FROM charts").is_err());
}

#[test]
fn replay_slot_keeps_the_registered_input_settings_for_a_random_dsc_chart() {
    use crate::config::{profile_config::HsFixConfig, save::save_profile_config};
    use bmz_core::key_mode::InputKeyMode;
    use bmz_gameplay::rule::RuleMode;

    let (fixture, mut profile, row) = random_slot_with_header("#FP/DSC\n");
    assert!(row.lr2_dsc);
    profile.activate_play_mode(InputKeyMode::K5);
    profile.play.rule_mode = RuleMode::Beatoraja;
    profile.play.hs_fix = HsFixConfig::StartBpm;
    profile.activate_play_mode(InputKeyMode::K7);
    profile.play.hs_fix = HsFixConfig::MaxBpm;
    save_profile_config(&fixture.root.join("profiles/default/profile.toml"), &profile).unwrap();

    for seed in [0, 4096] {
        let inputs = prepare::load_inputs_with_seed(
            &fixture.options,
            &fixture.paths,
            Some("default"),
            None,
            seed,
        )
        .unwrap();
        let check = |prepared: prepare::Prepared| {
            assert_eq!(prepared.play.applied_arrange.bms_random_choices, [2]);
            assert_eq!(prepared.play.session.key_modes().input(), InputKeyMode::K7);
            assert_eq!(prepared.profile.active_play_mode, InputKeyMode::K7);
            assert_eq!(prepared.play.session.hsfix_index, 2);
        };
        let request = serde_json::to_vec(&inputs.direct_inputs().unwrap()).unwrap();
        let worker: prepare::DirectInputs = serde_json::from_slice(&request).unwrap();
        check(worker.prepare(&fixture.options).unwrap().start().unwrap());
        check(inputs.start().unwrap());
    }
}

#[test]
fn direct_worker_restores_the_lr2_dsc_input_slot_separately_from_the_source() {
    use crate::config::{
        load::load_profile_config, profile_config::HsFixConfig, save::save_profile_config,
    };
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};
    use bmz_gameplay::rule::RuleMode;

    let fixture = Fixture::new();
    fs::write(&fixture.options.chart, "#FP/DSC\n#BPM 120\n#WAV01 click.wav\n#00119:01\n").unwrap();
    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = load_profile_config(&path).unwrap();
    profile.activate_play_mode(InputKeyMode::K7);
    profile.play.rule_mode = RuleMode::Lr2;
    profile.play.hs_fix = HsFixConfig::StartBpm;
    profile.activate_input_mode(InputKeyMode::K9);
    profile.play.hs_fix = HsFixConfig::MaxBpm;
    save_profile_config(&path, &profile).unwrap();

    let inputs = prepare::load_inputs(&fixture.options, &fixture.paths, Some("default")).unwrap();
    let request = serde_json::to_vec(&inputs.direct_inputs().unwrap()).unwrap();
    let worker: prepare::DirectInputs = serde_json::from_slice(&request).unwrap();
    for inputs in [worker.prepare(&fixture.options).unwrap(), inputs] {
        let prepared = inputs.start().unwrap();
        assert_eq!(prepared.profile.active_source_mode, SourceKeyMode::K7);
        assert_eq!(prepared.profile.active_play_mode, InputKeyMode::K9);
        assert_eq!(prepared.play.session.key_modes().input(), InputKeyMode::K9);
        assert_eq!(prepared.play.session.hsfix_index, 2);
    }
}

#[test]
fn replay_slot_prefers_the_matching_path_for_identical_chart_files() {
    use crate::storage::{import::import_chart_file, library_db::LibraryDatabase};
    use bmz_gameplay::rule::RuleMode;

    let (fixture, profile, row) = registered_random_slot();
    let copy = fixture.root.join("copy.bms");
    fs::copy(&fixture.options.chart, &copy).unwrap();
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    let other = import_chart_file(&mut db, &copy, None, Some(4096), 1).unwrap();
    assert_ne!(row.chart_id, other.chart_id);
    drop(db);
    for (path, rule) in [(&fixture.options.chart, RuleMode::Beatoraja), (&copy, RuleMode::Dx)] {
        let selection =
            prepare::registered_slot_selection(&fixture.paths, path, row.sha256, &profile)
                .unwrap()
                .unwrap();
        assert_eq!(selection.key.rule_mode, rule);
    }
}

#[test]
fn replay_slot_reads_the_path_and_chart_before_a_rescan_reuses_the_id() {
    use crate::storage::{import::import_chart_file, library_db::LibraryDatabase};
    use bmz_gameplay::rule::RuleMode;

    let (fixture, profile, row) = registered_random_slot();
    let copy = fixture.root.join("copy.bms");
    fs::copy(&fixture.options.chart, &copy).unwrap();
    let mut writer = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    let other = import_chart_file(&mut writer, &copy, None, Some(4096), 1).unwrap();
    let reader = LibraryDatabase::open_read_only(&fixture.paths.library_db).unwrap();
    let id = reader
        .with_export_charts(row.sha256, |charts| {
            // A rescan assigns the ids in reverse order. Both committed versions
            // still map the original path to 7K and the copy to 5K.
            let (a, b) = (row.chart_id, other.chart_id);
            writer.conn().execute_batch(&format!(
                "BEGIN IMMEDIATE;
             PRAGMA defer_foreign_keys=ON;
             UPDATE charts SET id=-id WHERE id IN ({a}, {b});
             UPDATE charts SET id=CASE id WHEN -{a} THEN {b} ELSE {a} END WHERE id IN (-{a}, -{b});
             UPDATE chart_file_links SET chart_id=CASE chart_id WHEN {a} THEN {b} ELSE {a} END
             WHERE chart_id IN ({a}, {b});
             COMMIT;"
            ))?;
            reader.matching_chart_id(&fixture.options.chart, charts)
        })
        .unwrap();
    assert_eq!(id, Some(row.chart_id));
    assert_eq!(
        reader.chart_id_by_chart_file_path(&fixture.options.chart).unwrap(),
        Some(other.chart_id)
    );
    let selection = prepare::registered_slot_selection(
        &fixture.paths,
        &fixture.options.chart,
        row.sha256,
        &profile,
    )
    .unwrap()
    .unwrap();
    assert_eq!(selection.key.rule_mode, RuleMode::Beatoraja);
}

#[test]
fn replay_slot_matches_relative_and_parent_components_in_registered_paths() {
    use crate::storage::{import::import_chart_file, library_db::LibraryDatabase};
    use bmz_gameplay::rule::RuleMode;

    let (fixture, profile, row) = registered_random_slot();
    let songs = tempfile::tempdir_in(".").unwrap();
    let relative = Path::new(".").join(songs.path().file_name().unwrap());
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    for (dir, seed) in [("a", 0), ("z", 4096)] {
        let folder = relative.join(dir);
        fs::create_dir(&folder).unwrap();
        let chart = folder.join("chart.bms");
        fs::copy(&fixture.options.chart, &chart).unwrap();
        import_chart_file(&mut db, &chart, None, Some(seed), 1).unwrap();
    }
    let absolute = fixture.root.join("z");
    fs::create_dir(&absolute).unwrap();
    fs::copy(&fixture.options.chart, absolute.join("chart.bms")).unwrap();
    import_chart_file(&mut db, &absolute.join("../z/chart.bms"), None, Some(4096), 2).unwrap();
    drop(db);
    for chart in [relative.join("z/chart.bms"), absolute.join("chart.bms")] {
        let path = crate::chart_asset::export_chart_path(&chart).unwrap();
        let selection =
            prepare::registered_slot_selection(&fixture.paths, &path, row.sha256, &profile)
                .unwrap()
                .unwrap();
        assert_eq!(selection.key.rule_mode, RuleMode::Dx, "{}", chart.display());
    }
}

#[test]
#[cfg(unix)]
fn replay_slot_resolves_parent_components_without_losing_a_registered_symlink() {
    use crate::storage::{import::import_chart_file, library_db::LibraryDatabase};
    use bmz_gameplay::rule::RuleMode;

    let (fixture, profile, row) = registered_random_slot();
    let folder = fixture.root.join("alias");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(fixture.root.join("other")).unwrap();
    let link = folder.join("copy.bms");
    std::os::unix::fs::symlink(&fixture.options.chart, &link).unwrap();
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    let other = import_chart_file(&mut db, &link, None, Some(4096), 1).unwrap();
    assert_ne!(row.chart_id, other.chart_id);
    drop(db);
    for chart in [link, fixture.root.join("other/../alias/copy.bms")] {
        let path = crate::chart_asset::export_chart_path(&chart).unwrap();
        let selection =
            prepare::registered_slot_selection(&fixture.paths, &path, row.sha256, &profile)
                .unwrap()
                .unwrap();
        assert_eq!(selection.key.rule_mode, RuleMode::Dx, "{}", chart.display());
    }
}

#[test]
#[cfg(unix)]
fn replay_slot_preserves_directory_aliases_on_both_sides_of_parent_components() {
    use crate::storage::{import::import_chart_file, library_db::LibraryDatabase};
    use bmz_gameplay::rule::RuleMode;
    use std::os::unix::fs::symlink;

    let (fixture, profile, row) = registered_random_slot();
    let root = &fixture.root;
    fs::create_dir_all(root.join("real/sub")).unwrap();
    fs::copy(&fixture.options.chart, root.join("real/chart.bms")).unwrap();
    symlink(root.join("real"), root.join("z")).unwrap();
    symlink(root.join("real/sub"), root.join("jump")).unwrap();
    symlink("sub", root.join("real/relative")).unwrap();
    symlink("relative", root.join("real/chain")).unwrap();
    symlink(".", root.join("real/sub/here")).unwrap();
    symlink("sub/../chain", root.join("real/nested")).unwrap();
    symlink(root.join("z/sub"), root.join("real/absolute")).unwrap();
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    let alias = import_chart_file(&mut db, &root.join("z/chart.bms"), None, Some(4096), 1).unwrap();
    assert_ne!(row.chart_id, alias.chart_id);
    let real = import_chart_file(&mut db, &root.join("real/chart.bms"), None, Some(0), 2).unwrap();
    drop(db);
    for chart in [
        root.join("z/chart.bms"),
        root.join("real/../z/chart.bms"),
        root.join("z/sub/../chart.bms"),
        root.join("z/relative/../chart.bms"),
        root.join("z/chain/../chart.bms"),
        root.join("z/sub/here/../chart.bms"),
        root.join("z/nested/../chart.bms"),
        root.join("real/absolute/../chart.bms"),
        #[cfg(target_os = "linux")]
        PathBuf::from(format!("/{}/z/chart.bms", root.display())),
    ] {
        let path = crate::chart_asset::export_chart_path(&chart).unwrap();
        let selection =
            prepare::registered_slot_selection(&fixture.paths, &path, row.sha256, &profile)
                .unwrap()
                .unwrap();
        assert_eq!(selection.key.rule_mode, RuleMode::Dx, "{}", chart.display());
    }
    // Traversing the link itself must follow its target before going up.
    let db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    assert_eq!(
        db.chart_id_by_chart_file_path(&root.join("jump/../chart.bms")).unwrap(),
        Some(real.chart_id)
    );
}

#[test]
#[cfg(unix)]
fn video_export_uses_the_format_and_directory_of_a_chart_symlink() {
    use crate::storage::{import::import_chart_file, library_db::LibraryDatabase};
    use bmz_core::key_mode::SourceKeyMode;

    let (mut fixture, profile, row) = registered_random_slot();
    let folder = fixture.root.join("alias");
    fs::create_dir(&folder).unwrap();
    let linked = folder.join("song.pms");
    std::os::unix::fs::symlink(&fixture.options.chart, &linked).unwrap();
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    let other = import_chart_file(&mut db, &linked, None, Some(0), 1).unwrap();
    assert_eq!(other.chart.source_key_mode(), SourceKeyMode::K9);
    drop(db);
    fixture.options.chart = linked.clone();
    fixture.options.replay_slot = None;
    let inputs =
        prepare::load_inputs_with_seed(&fixture.options, &fixture.paths, Some("default"), None, 0)
            .unwrap();
    assert_eq!(inputs.chart_path, linked);
    let slot = prepare::registered_slot_selection(
        &fixture.paths,
        &inputs.chart_path,
        row.sha256,
        &profile,
    )
    .unwrap()
    .unwrap();
    assert_eq!(slot.source_mode, SourceKeyMode::K9.raw());
    assert_eq!(inputs.start().unwrap().profile.active_source_mode, SourceKeyMode::K9);
}

#[test]
fn replay_slot_does_not_reuse_a_registered_bms_for_identical_pms_bytes() {
    use crate::storage::{import::import_chart_file, library_db::LibraryDatabase};
    use bmz_core::key_mode::SourceKeyMode;

    let (fixture, profile, row) = registered_random_slot();
    let pms = fixture.root.join("copy.pms");
    fs::copy(&fixture.options.chart, &pms).unwrap();
    let selection = |path: &Path| {
        prepare::registered_slot_selection(&fixture.paths, path, row.sha256, &profile).unwrap()
    };
    assert!(selection(&pms).is_none());
    assert!(selection(Path::new("package.zip!/chart.PMS")).is_none());
    assert_eq!(selection(Path::new("copy.bme")).unwrap().source_mode, SourceKeyMode::K7.raw());
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    let other = import_chart_file(&mut db, &pms, None, Some(0), 1).unwrap();
    assert_eq!(other.chart.source_key_mode(), SourceKeyMode::K9);
    drop(db);
    assert_eq!(selection(&pms).unwrap().source_mode, SourceKeyMode::K9.raw());
    assert_eq!(
        selection(Path::new("package.zip!/chart.PMS")).unwrap().source_mode,
        SourceKeyMode::K9.raw()
    );
}

#[test]
fn queued_slot_keeps_the_selected_rule_when_a_rescan_finds_a_different_layout() {
    use crate::storage::{library_db::LibraryDatabase, score_db::ScoreDatabase};
    use crate::ui::chart_tools::VideoExportPanel;
    use bmz_core::key_mode::SourceKeyMode;
    use bmz_gameplay::rule::RuleMode;

    let (mut fixture, profile, row) = registered_random_slot();
    let queued = VideoExportPanel::snapshot(profile, row.sha256, Some(&row)).unwrap();
    let key = queued.slot_selection.unwrap().key;
    let bytes = serde_json::to_vec(&queued).unwrap();
    let root = fixture.root.join("profiles/default");
    let mut scores = ScoreDatabase::open(&root.join("score.db")).unwrap();
    let mut seven = scores.replay_slot(key, 0).unwrap().unwrap();
    fs::rename(root.join(&seven.replay_path), root.join("replay/seven.json")).unwrap();
    seven.replay_path = "replay/seven.json".into();
    scores.upsert_replay_slot(&seven).unwrap();
    drop(scores);
    // The same slot number now also exists for the five-key DX rule.
    fixture.options.replay_slot = None;
    fixture.options.seed = Some(4096);
    fixture.save_replay();
    let mut db = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    let updated = crate::storage::import::import_chart_file(
        &mut db,
        &fixture.options.chart,
        None,
        Some(4096),
        1,
    )
    .unwrap();
    assert_eq!(updated.chart.source_key_mode(), SourceKeyMode::K5);
    drop(db);

    for (snapshot, seed, source, rule, branch) in [
        (None, 0, SourceKeyMode::K5, RuleMode::Dx, 1),
        (
            Some(serde_json::from_slice(&bytes).unwrap()),
            4096,
            SourceKeyMode::K7,
            RuleMode::Beatoraja,
            2,
        ),
    ] {
        let prepared = prepare::load_inputs_with_seed(
            &fixture.options,
            &fixture.paths,
            Some("default"),
            snapshot,
            seed,
        )
        .unwrap()
        .start()
        .unwrap();
        assert_eq!(prepared.profile.active_source_mode, source);
        assert_eq!(prepared.play.score_key.rule_mode, rule);
        assert_eq!(prepared.play.applied_arrange.bms_random_choices, [branch]);
    }

    fs::write(&fixture.options.chart, "#BPM 120\n#00111:01\n").unwrap();
    let err = prepare::load_inputs_with_seed(
        &fixture.options,
        &fixture.paths,
        Some("default"),
        Some(queued),
        0,
    )
    .err()
    .expect("a replacement chart cannot use the queued slot");
    assert!(err.to_string().contains("replay slot chart changed"));
}

#[test]
fn result_worker_keeps_the_selected_rule_across_random_layout_changes() {
    check_result_worker_random_layout("");
    check_result_worker_random_layout("#FP/DSC\n");
}

fn check_result_worker_random_layout(marker: &str) {
    use crate::config::profile_config::HsFixConfig;
    use crate::ui::chart_tools::VideoExportPanel;
    use bmz_core::key_mode::{InputKeyMode, PlayKeyModes, SourceKeyMode};
    use bmz_gameplay::rule::RuleMode;

    let mut fixture = Fixture::new();
    fs::write(
        &fixture.options.chart,
        format!("{marker}#BPM 120\n#WAV01 click.wav\n#00111:01\n#RANDOM 2\n#IF 2\n#00219:01\n#ENDIF\n#ENDRANDOM\n"),
    )
    .unwrap();
    // JavaRandom's first draw for #RANDOM 2 is 1 with seed 4096 and 2 with seed 0.
    let five = 4096;
    let seven = 0;
    for (seed, expected) in [(five, SourceKeyMode::K5), (seven, SourceKeyMode::K7)] {
        let imported =
            bmz_chart::import::import_chart(&fixture.options.chart, Some(seed), false).unwrap();
        assert_eq!(imported.chart.source_key_mode(), expected);
    }
    fixture.options.seed = Some(seven);
    fixture.save_replay();
    fixture.options.replay_slot = None;

    let mut profile = ProfileConfig::new_default("default", "Test", 1);
    profile.activate_play_mode(InputKeyMode::K5);
    profile.play.hs_fix = HsFixConfig::StartBpm;
    profile.activate_play_mode(InputKeyMode::K7);
    profile.play.hs_fix = HsFixConfig::MaxBpm;
    let mut play = crate::app::video_export_test_play();
    let saved = result_snapshot(&fixture);
    play.result.chart_sha256 = saved.chart_sha256;
    let played = PlayKeyModes::native(SourceKeyMode::K7);
    play.summary.skin_attempt = bmz_render::snapshot::SkinAttemptState::resolved(played);
    play.rule_mode = RuleMode::Dx;
    play.applied_arrange.bms_random_choices = vec![2];
    let mut snapshot = VideoExportPanel::result_snapshot(&profile, &play).unwrap();
    snapshot.result_replay = saved.result_replay;
    snapshot.result_replay.as_mut().unwrap().rule_mode = None;
    let bytes = serde_json::to_vec(&snapshot).unwrap();
    let inputs = prepare::load_inputs_with_seed(
        &fixture.options,
        &fixture.paths,
        Some("default"),
        Some(serde_json::from_slice(&bytes).unwrap()),
        five,
    )
    .unwrap();
    let check = |prepared: prepare::Prepared| {
        assert_eq!(prepared.play.applied_arrange.bms_random_choices, [2]);
        assert_eq!(prepared.play.session.key_modes(), played);
        assert_eq!(prepared.profile.active_source_mode, SourceKeyMode::K7);
        assert_eq!(prepared.play.score_key.rule_mode, RuleMode::Dx);
        assert_eq!(prepared.play.session.hsfix_index, 2);
    };
    check(inputs.direct_inputs().unwrap().prepare(&fixture.options).unwrap().start().unwrap());
    check(inputs.start().unwrap());
}

#[test]
fn result_replay_uses_recorded_ln_policy_and_falls_back_for_legacy_files() {
    use crate::ln_policy::{LnPolicySetting, LnScorePolicy};

    let mut fixture = Fixture::new();
    fs::write(
        &fixture.options.chart,
        "#TITLE Replay LN\n#BPM 120\n#WAV01 click.wav\n#00159:0101\n",
    )
    .unwrap();
    fixture.save_replay();
    fixture.options.replay_slot = None;
    for (policy, expected, notes) in [
        ("ForceCn", LnScorePolicy::ForceCn, 2),
        ("AutoHcn", LnScorePolicy::ForceHcn, 2),
        ("", LnScorePolicy::ForceLn, 1),
    ] {
        let mut snapshot = result_snapshot(&fixture);
        let mut profile: ProfileConfig = toml::from_str(&snapshot.profile_toml).unwrap();
        profile.play.ln_mode_policy = LnPolicySetting::AutoLn;
        snapshot.profile_toml = toml::to_string(&profile).unwrap();
        snapshot.result_replay.as_mut().unwrap().ln_policy = policy.into();
        let inputs = prepare::load_inputs_with_profile(
            &fixture.options,
            &fixture.paths,
            Some("default"),
            Some(snapshot),
        )
        .unwrap();
        let play = inputs.start().unwrap().play;
        assert_eq!(play.score_key.ln_policy, expected);
        assert_eq!(play.session.scored_total_notes, notes);
    }
}

#[test]
fn exported_replays_keep_their_recorded_lanes_across_profile_conversions() {
    use crate::config::profile_config::{
        HsFixConfig, KeyModeConversionConfig, SevenToNineRuleMode,
    };
    use crate::storage::replay::{load_replay, save_replay};
    use KeyModeConversionConfig::{Off, SevenToEight, SevenToNine, SevenToSix, SpToDp};
    use SevenToNineRuleMode::{Keys7, Keys9};
    use bmz_core::key_mode::InputKeyMode;
    use bmz_core::lane::Lane;

    let mut fixture = Fixture::new();
    fs::write(&fixture.options.chart, "#BPM 120\n#WAV01 click.wav\n#00119:01\n").unwrap();
    fixture.save_replay();
    let replay_path = fixture.root.join("profiles/default/replay/fixture.json");
    let mut file = load_replay(&replay_path).unwrap();
    assert_eq!(file.events[0].lane, Lane::Key7);

    let path = fixture.root.join("profiles/default/profile.toml");
    let mut profile = crate::config::load::load_profile_config(&path).unwrap();
    profile.play.hs_fix = HsFixConfig::StartBpm;
    profile.activate_input_mode(InputKeyMode::K9);
    profile.play.hs_fix = HsFixConfig::MaxBpm;
    profile.activate_input_mode(InputKeyMode::K7);
    // Native BMZ, imported beatoraja with its rule, and older imported key logs.
    for (recorded, excludes_margin) in [(false, false), (true, true), (false, true)] {
        file.recorded_beatoraja_rule = recorded;
        file.input_excludes_start_margin = excludes_margin;
        save_replay(&replay_path, &file).unwrap();
        for (conversion, rule, expected) in [
            (SevenToSix, Keys7, Off),
            (SevenToEight, Keys7, Off),
            (SpToDp, Keys7, Off),
            (SevenToNine, Keys9, Off),
            (SevenToNine, Keys7, SevenToNine),
        ] {
            profile.play.key_mode_conversion = conversion;
            profile.play.seven_to_nine_rule_mode = rule;
            crate::config::save::save_profile_config(&path, &profile).unwrap();
            let mut simulation = fixture.simulation();
            simulation.advance_to(48_000 * 5, |_| Ok(())).unwrap();
            let play = &simulation.prepared.play;
            let case = (conversion, rule, recorded, excludes_margin);
            assert_eq!(play.session.score.ex_score(), 2, "{case:?}");
            assert_eq!(play.applied_arrange.key_mode_conversion, expected, "{case:?}");
            let (fix, index) = if expected == SevenToNine {
                (HsFixConfig::MaxBpm, 2)
            } else {
                (HsFixConfig::StartBpm, 1)
            };
            assert_eq!(play.session.hsfix_index, index, "{case:?}");
            assert_eq!(simulation.prepared.metadata_profile().play.hs_fix, fix, "{case:?}");
        }
    }
}

#[test]
fn result_video_export_keeps_the_recorded_rule_for_ordinary_layouts() {
    use bmz_gameplay::rule::RuleMode;

    let mut fixture = Fixture::new();
    fixture.save_replay();
    fixture.options.replay_slot = None;
    for (rule_mode, recorded, expected) in [
        (None, false, RuleMode::Dx),
        (Some(RuleMode::Lr2Oraja), false, RuleMode::Lr2Oraja),
        (None, true, RuleMode::Beatoraja),
    ] {
        let mut snapshot = result_snapshot(&fixture);
        let mut profile: ProfileConfig = toml::from_str(&snapshot.profile_toml).unwrap();
        profile.play.rule_mode = RuleMode::Dx;
        snapshot.profile_toml = toml::to_string(&profile).unwrap();
        let file = snapshot.result_replay.as_mut().unwrap();
        file.rule_mode = rule_mode;
        file.recorded_beatoraja_rule = recorded;
        file.input_excludes_start_margin = recorded;
        assert!(file.beatoraja_replay_layout().is_none());
        let inputs = prepare::load_inputs_with_profile(
            &fixture.options,
            &fixture.paths,
            Some("default"),
            Some(snapshot),
        )
        .unwrap();
        let prepared = inputs.start().unwrap();
        assert_eq!(prepared.play.session.rule_mode, expected);
        assert_eq!(prepared.profile.play.rule_mode, expected);
    }
}

#[test]
fn result_video_export_uses_queued_inputs_without_a_slot_or_history_file() {
    let mut fixture = Fixture::new();
    fixture.save_replay_at_freq(7, bmz_core::freq::FreqAudioMode::Frequency);
    let snapshot = result_snapshot(&fixture);
    let mut stale = result_snapshot(&fixture);
    stale.result_replay.as_mut().unwrap().chart_sha256 = "00".repeat(32);
    fixture.options.replay_slot = None;
    let history = fixture.root.join("profiles/default/replay/fixture.json");
    fs::remove_file(&history).unwrap();
    let db = fixture.root.join("profiles/default/score.db");
    let before = fs::read(&db).unwrap();
    let prepare = |snapshot| {
        prepare::load_inputs_with_profile(
            &fixture.options,
            &fixture.paths,
            Some("default"),
            Some(snapshot),
        )
    };
    assert!(prepare(stale).is_err());
    let inputs = prepare(snapshot).unwrap();
    #[cfg(windows)]
    {
        let direct =
            inputs.direct_inputs().unwrap().prepare(&fixture.options).unwrap().start().unwrap();
        assert_eq!(direct.play.applied_arrange.freq_semitones, 7);
        assert!(direct.play.session.replay_player.is_some());
    }
    let prepared = inputs.start().unwrap();
    assert_eq!(prepared.play.applied_arrange.freq_semitones, 7);
    assert!(prepared.play.session.replay_player.is_some());
    assert!(!history.exists());
    assert_eq!(before, fs::read(db).unwrap());
}

#[test]
#[ignore = "requires a working GPU and BMZ_TEST_FFMPEG with libx264/AAC"]
fn result_video_export_matches_slot_video_audio_and_judgements() {
    let mut fixture = Fixture::new();
    fixture.options.encoder = crate::cli::VideoEncoder::Software;
    fixture.options.fps = crate::cli::FrameRate::parse("12").unwrap();
    fixture.save_replay();
    let snapshot = result_snapshot(&fixture);
    let original = fixture.options.output.clone();
    run(fixture.options.clone(), &fixture.paths, Some("default")).unwrap();
    fixture.options.replay_slot = None;
    fixture.options.output = fixture.root.join("result.mp4");
    run_with_snapshot(
        fixture.options.clone(),
        &fixture.paths,
        Some("default"),
        Some(snapshot),
        None,
    )
    .unwrap();
    let read = |path: &Path| {
        let metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(path.with_extension("export.json")).unwrap()).unwrap();
        let hashes = encoder::command(&fixture.options.ffmpeg)
            .arg("-i")
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-map",
                "0:a:0",
                "-c:v",
                "rawvideo",
                "-c:a",
                "pcm_f32le",
                "-f",
                "streamhash",
                "-hash",
                "sha256",
                "-",
            ])
            .output()
            .unwrap();
        assert!(hashes.status.success(), "{}", String::from_utf8_lossy(&hashes.stderr));
        (metadata, hashes.stdout)
    };
    let (slot, baseline) = read(&original);
    let (result, hashes) = read(&fixture.options.output);
    assert_eq!(result["scenes"][0]["scene"], "decide");
    assert_eq!(result["scenes"][1]["scene"], "play");
    assert_eq!(result["scenes"][2]["scene"], "result");
    assert!(result["ex_score"].as_u64().unwrap() > 0);
    for key in ["replay", "frames", "ex_score", "judge_counts"] {
        assert_eq!(slot[key], result[key], "{key}");
    }
    assert_eq!(baseline, hashes);
}

#[test]
fn offline_result_uses_finished_score_and_graph_without_writing_history() {
    let mut fixture = Fixture::new();
    fixture.save_replay();
    let db = fixture.root.join("profiles/default/score.db");
    let before = fs::read(&db).unwrap();
    let mut sim = fixture.simulation();
    sim.collect_result();
    sim.advance_to(12 * 48_000, |_| Ok(())).unwrap();
    let (view, _) = sim.result_scene();
    assert_eq!(view.ex_score, sim.prepared.play.session.score.ex_score());
    assert!(view.ex_score > 0);
    assert!(!view.graph.gauge_points.is_empty());
    assert!(!view.score_save_enabled && !view.replay_saved);
    assert_eq!(fs::read(db).unwrap(), before);
}

#[test]
#[ignore = "requires a working GPU and BMZ_TEST_FFMPEG with libx264/AAC"]
fn video_export_scene_matrix_keeps_play_length_and_sample_clock() {
    let mut fixture = Fixture::new();
    fixture.options.encoder = crate::cli::VideoEncoder::Software;
    fixture.options.fps = crate::cli::FrameRate::parse("30000/1001").unwrap();
    let mut play = None;
    for (decide, result) in [(false, false), (false, true), (true, false), (true, true)] {
        let options = &mut fixture.options;
        options.skip_decide = !decide;
        options.skip_result = !result;
        options.output = fixture.root.join(format!("{decide}-{result}.mp4"));
        run(options.clone(), &fixture.paths, Some("default")).unwrap();
        let meta: serde_json::Value = serde_json::from_slice(
            &fs::read(options.output.with_extension("export.json")).unwrap(),
        )
        .unwrap();
        let scenes = meta["scenes"].as_array().unwrap();
        let mut cursor = 0;
        let expected = [decide.then_some("decide"), Some("play"), result.then_some("result")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        assert_eq!(scenes.len(), expected.len());
        for (scene, name) in scenes.iter().zip(expected) {
            assert_eq!(scene["scene"], name);
            assert_eq!(scene["start_frame"], cursor);
            let count = scene["frames"].as_u64().unwrap();
            match name {
                "decide" => assert_eq!(count, 60),
                "result" => assert_eq!(count, 300),
                _ => {
                    let observation = (count, meta["judge_counts"].clone());
                    assert_eq!(*play.get_or_insert_with(|| observation.clone()), observation);
                }
            }
            cursor += count;
        }
        assert_eq!(meta["frames"], cursor);
        assert_eq!(meta["audio_samples"], options.fps.samples(cursor));
    }
}

#[test]
fn recorded_chart_modifiers_match_live_judgements_in_slots_courses_and_video() {
    use crate::config::profile_config::{
        AssistLongNoteMode, AssistMineMode, AssistOptionConfig, AssistScrollMode, IrConfig,
        IrProviderConfig, IrSendPolicyConfig, ReplaySlotRule,
    };
    use crate::screens::{
        play_finish::{play_result_from_session, store_session_result},
        play_session::{PlaySessionOptions, load_prepared_play_session_for_chart},
        play_start::{
            PlayStartOptions, apply_queued_replay, apply_replay, play_session_options_from_start,
        },
    };
    use crate::storage::{
        import::import_chart_file,
        library_db::LibraryDatabase,
        migration::{migrate_library_db, migrate_network_db, migrate_score_db},
        network_db::NetworkDatabase,
        replay::{QueuedCourseReplay, load_replay_slot},
        score_db::ScoreDatabase,
    };
    use bmz_core::{
        input::{InputDeviceKind, InputEvent, InputKind, InputSource},
        lane::Lane,
    };
    use bmz_gameplay::{
        rule::RuleMode,
        session::{GameSession, PlayState, advance_session_frame},
    };

    let mut fixture = Fixture::new();
    let paths = crate::paths::resolve_profile_paths(&fixture.paths, "default").unwrap();
    fs::create_dir_all(&paths.replay_dir).unwrap();
    crate::config::save::save_app_config(&fixture.paths.config_toml, &Default::default()).unwrap();
    migrate_library_db(&fixture.paths.library_db).unwrap();
    migrate_score_db(&paths.score_db).unwrap();
    migrate_network_db(&paths.network_db).unwrap();
    let mut library = LibraryDatabase::open(&fixture.paths.library_db).unwrap();
    let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
    let mut network = NetworkDatabase::open(&paths.network_db).unwrap();
    let mut profile = crate::config::load::load_profile_config(&paths.profile_toml).unwrap();
    profile.play.rule_mode = RuleMode::Beatoraja;
    profile.replay.auto_save = true;
    profile.replay.slot_rules[0] = ReplaySlotRule::Always;
    fs::write(&fixture.options.chart, "#PLAYER 1\n#TITLE Modifiers\n#BPM 120\n#TOTAL 160\n#WAV01 click.wav\n#00111:01\n#00112:0001\n#00219:01\n#00213:0001\n#00311:01\n").unwrap();
    let chart_id =
        import_chart_file(&mut library, &fixture.options.chart, None, None, 0).unwrap().chart_id;
    let assist = AssistOptionConfig {
        long_note_mode: AssistLongNoteMode::AddLn,
        long_note_rate: 1.0,
        mine_mode: AssistMineMode::AddBlank,
        scroll_mode: AssistScrollMode::Add,
        scroll_section: 1,
        scroll_rate: 1.0,
        ..Default::default()
    };
    let mut live = load_prepared_play_session_for_chart(
        &library,
        chart_id,
        &profile,
        PlaySessionOptions { assist, arrange_seed: Some(0), ..Default::default() },
    )
    .unwrap();
    assert_eq!(live.session.chart.long_notes.len(), 4);
    assert!(!live.score_save_disabled && live.session.assist.score_update_enabled());
    let trace = |s: &mut GameSession, manual: bool| {
        s.state = PlayState::Playing;
        let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
        let mut judgements = Vec::new();
        let mut mines = Vec::new();
        let mut gauge = Vec::new();
        // Hold an added mine at 2 s, release the first added LN 900 ms early.
        let mut edges = [
            (1980, Lane::Key5, InputKind::Press),
            (2000, Lane::Key1, InputKind::Press),
            (2020, Lane::Key5, InputKind::Release),
            (2100, Lane::Key1, InputKind::Release),
            (3000, Lane::Key2, InputKind::Press),
            (4000, Lane::Key2, InputKind::Release),
            (4000, Lane::Key7, InputKind::Press),
            (5000, Lane::Key7, InputKind::Release),
            (5000, Lane::Key3, InputKind::Press),
            (6000, Lane::Key3, InputKind::Release),
            (6000, Lane::Key1, InputKind::Press),
            (6010, Lane::Key1, InputKind::Release),
        ]
        .into_iter()
        .peekable();
        for ms in 0..=12_000 {
            let time = TimeUs(ms * 1000);
            if manual {
                while let Some((_, lane, kind)) = edges.next_if(|(at, _, _)| *at == ms) {
                    s.conditional.pending_inputs.push(InputEvent {
                        lane,
                        kind,
                        time,
                        source: InputSource::Human,
                        device_kind: InputDeviceKind::Keyboard,
                        scratch_direction: None,
                    });
                }
            }
            s.audio_clock.pause_at(time);
            let frame = advance_session_frame(s, &mut audio);
            judgements.extend(frame.judgements);
            mines.extend(frame.mine_hits.iter().map(|m| (m.time, m.lane, m.damage)));
            let value = s.gauge.current().value;
            if gauge.last().is_none_or(|&(_, previous)| previous != value) {
                gauge.push((time, value));
            }
        }
        assert_eq!(s.state, PlayState::Finished);
        let result = play_result_from_session(s);
        assert_eq!(s.rule_mode, RuleMode::Beatoraja);
        assert!(s.score.bp() > 0 && s.score.ex_score() > 0);
        assert_eq!(mines, [(TimeUs(2_000_000), Lane::Key5, 10.0)]);
        (judgements, mines, s.score.ex_score(), s.score.bp(), gauge, result.clear_type)
    };
    let expected = trace(&mut live.session, true);
    let providers =
        [IrProviderConfig::bmz_ir(), IrProviderConfig::rian_ir(), IrProviderConfig::bms_ir()]
            .into_iter()
            .map(|mut provider| {
                provider.provider_key = provider.provider.clone();
                provider.enabled = true;
                provider.account_id = "test".to_owned();
                provider.send_policy = IrSendPolicyConfig::Always;
                provider
            })
            .collect();
    let ir = IrConfig { providers, ..Default::default() };
    let stored = store_session_result(
        &mut scores,
        &mut network,
        &paths,
        &profile.replay,
        &ir,
        &live.session,
        1_700_000_001,
        &live.applied_arrange,
        live.score_key,
        false,
    )
    .unwrap();
    assert!(!stored.replay_path.is_empty());
    let best = scores.best_scores_for_charts(&[live.score_key]).unwrap().pop().unwrap();
    assert_eq!((best.ex_score, best.bp), (expected.2, expected.3));
    let slot = scores.replay_slot(live.score_key, 0).unwrap().unwrap();
    let file = load_replay_slot(&paths.root_dir.join(&slot.replay_path), &slot).unwrap();
    assert_eq!(file.bmz_chart_modifiers.unwrap().seed, 0);
    assert_eq!(file.rule_mode, Some(RuleMode::Beatoraja));
    profile.play.rule_mode = RuleMode::Dx;
    profile.play.assist =
        AssistOptionConfig { mine_mode: AssistMineMode::Remove, ..Default::default() };
    crate::config::save::save_profile_config(&paths.profile_toml, &profile).unwrap();
    let before = fs::read(&paths.profile_toml).unwrap();
    for course in [false, true] {
        let mut start = PlayStartOptions { assist: profile.play.assist, ..Default::default() };
        if course {
            apply_queued_replay(
                &mut start,
                &QueuedCourseReplay {
                    position: 1,
                    chart_id,
                    chart_sha256: slot.chart_sha256,
                    replay: file.clone(),
                },
            )
            .unwrap();
        } else {
            apply_replay(&mut start, &file).unwrap();
        }
        let options = play_session_options_from_start(&Default::default(), start);
        let mut replay =
            load_prepared_play_session_for_chart(&library, chart_id, &profile, options).unwrap();
        assert_eq!(trace(&mut replay.session, false), expected);
    }
    fixture.options.seed = None;
    let snapshot = queued::QueuedExportProfile {
        chart_sha256: file.chart_sha256_bytes().unwrap(),
        profile_toml: toml::to_string(&profile).unwrap(),
        slot_selection: None,
        result_source_mode: None,
        ir_table_source_prefix: None,
        result_replay: Some(Box::new(file)),
    };
    let inputs = prepare::load_inputs_with_profile(
        &fixture.options,
        &fixture.paths,
        Some("default"),
        Some(snapshot),
    )
    .unwrap();
    let mut video = inputs.start().unwrap();
    assert_eq!(trace(&mut video.play.session, false), expected);
    assert_eq!(fs::read(&paths.profile_toml).unwrap(), before);
    assert_eq!(scores.recent_history(10, 0).unwrap().len(), 1);
    assert_eq!(network.pending_ir_score_jobs(1_700_000_010, 10).unwrap().len(), 3);
}

#[test]
fn saved_replay_reproduces_judgements_without_modifying_score_database() {
    let simulate = |fps: u64, show_inputs: bool| {
        let mut fixture = Fixture::new();
        fixture.save_replay();
        if show_inputs {
            let path = fixture.root.join("profiles/default/profile.toml");
            let mut profile = crate::config::load::load_profile_config(&path).unwrap();
            profile.play.show_replay_inputs = true;
            crate::config::save::save_profile_config(&path, &profile).unwrap();
        }
        let score_path = fixture.root.join("profiles/default/score.db");
        let before = fs::read(&score_path).unwrap();
        let mut simulation = fixture.simulation();
        assert!(simulation.prepared.play.session.replay_player.is_some());
        let replay = simulation.prepared.play.session.replay_player.as_ref().unwrap();
        assert!(replay.display_presses.is_some());
        assert_eq!(simulation.prepared.play.session.show_replay_inputs, show_inputs);
        let mut saw_press = false;
        let mut pcm = Vec::new();
        for frame in 0..=fps * 12 {
            simulation
                .advance_to(frame * 48000 / fps, |block| {
                    pcm.extend_from_slice(block);
                    Ok(())
                })
                .unwrap();
            let snapshot =
                simulation.snapshot((frame * 1_000_000 / fps) as i64, &Default::default());
            saw_press |= snapshot.visible_notes.iter().flatten().any(|note| {
                matches!(note.kind, bmz_render::snapshot::NoteVisualKind::ReplayInput(_))
            });
            simulation.acknowledge_frame();
        }
        assert_eq!(saw_press, show_inputs);
        let expected =
            bmz_gameplay::score::scored_note_count(&simulation.prepared.play.session.chart) * 2;
        assert_eq!(simulation.prepared.play.session.score.ex_score(), expected);
        let score = format!("{:?}", simulation.prepared.play.session.score);
        drop(simulation);
        assert_eq!(before, fs::read(score_path).unwrap());
        (pcm, score)
    };
    let [at_30, at_120] = std::thread::scope(|scope| {
        [30, 120]
            .map(|fps| scope.spawn(move || simulate(fps, false)))
            .map(|worker| worker.join().unwrap())
    });
    assert_eq!(at_30, at_120);
    assert_eq!(at_30, simulate(30, true));
}

#[test]
fn video_export_restores_beatoraja_replay_timing_and_judge_algorithm() {
    use std::io::Write;

    use bmz_gameplay::judge::model::JudgeAlgorithm;
    use flate2::{Compression, write::GzEncoder};
    use serde_json::json;

    use crate::storage::{
        import::import_chart_file,
        library_db::LibraryDatabase,
        migration::{LIBRARY_MIGRATIONS, SCORE_MIGRATIONS, run_migrations},
        replay_import::{ImportBeatorajaReplaysRequest, import_beatoraja_replays},
        score_db::ScoreDatabase,
    };

    let mut fixture = Fixture::new();
    fs::write(
        &fixture.options.chart,
        "#TITLE Imported Replay\n#BPM 240\n#TOTAL 300\n#WAV01 click.wav\n#00011:00010000\n#00119:01\n",
    )
    .unwrap();
    let mut library = LibraryDatabase::open(Path::new(":memory:")).unwrap();
    run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
    let chart =
        import_chart_file(&mut library, &fixture.options.chart, None, Some(42), 0).unwrap().chart;
    let sha = crate::storage::common::hash_to_hex(&chart.identity.file_sha256);
    let source = fixture.root.join(format!("{sha}.brd"));
    let mut brd = GzEncoder::new(fs::File::create(&source).unwrap(), Compression::fast());
    write!(
        brd,
        "{}",
        json!({
            "sha256": sha,
            "gauge": 2,
            "randomoptionseed": 42,
            "config": { "judgetype": "Duration" },
            "chartModifiers": {
                "scrollMode": 2, "scrollSection": 1, "scrollRate": 0.5, "seed": 123456789
            },
            "keylog": [
                { "presstime": 250_000, "keycode": 0, "pressed": true },
                { "presstime": 270_000, "keycode": 0, "pressed": false },
                { "presstime": 1_000_000, "keycode": 6, "pressed": true }
            ]
        })
    )
    .unwrap();
    brd.finish().unwrap();
    let profile_paths = crate::paths::resolve_profile_paths(&fixture.paths, "default").unwrap();
    let mut scores = ScoreDatabase::open(&profile_paths.score_db).unwrap();
    run_migrations(scores.conn_mut(), SCORE_MIGRATIONS).unwrap();
    let report = import_beatoraja_replays(
        &library,
        &mut scores,
        &profile_paths,
        &ImportBeatorajaReplaysRequest::new(&source),
    )
    .unwrap();
    assert_eq!(report.imported, 1, "{report:?}");
    // Pattern 6 shifts keys 1/7 to PMS 2/8. The input log already contains
    // those PMS buttons and must not be projected a second time.
    let pms_source = fixture.root.join(format!("{sha}_1.brd"));
    let mut brd = GzEncoder::new(fs::File::create(&pms_source).unwrap(), Compression::fast());
    write!(
        brd,
        "{}",
        json!({
            "sha256": sha,
            "keyModeConvert": 1,
            "sevenToNinePattern": 6,
            "primaryScoringRuleId": "beatoraja",
            "judgeAlgorithm": "Score",
            "config": {"judgetype": "Lowest"},
            "scoringSettings": {"customJudge": true, "keyPerfectGreat": 150, "longnoteMargin": 40},
            "keylog": [
                { "presstime": 250_000, "keycode": 1, "pressed": true },
                { "presstime": 1_000_000, "keycode": 7, "pressed": true }
            ]
        })
    )
    .unwrap();
    brd.finish().unwrap();
    let report = import_beatoraja_replays(
        &library,
        &mut scores,
        &profile_paths,
        &ImportBeatorajaReplaysRequest::new(&pms_source),
    )
    .unwrap();
    assert_eq!(report.imported, 1, "{report:?}");
    for (slot, name) in [(2, "Combo"), (3, "Lowest")] {
        let path = fixture.root.join(format!("{sha}_{slot}.brd"));
        let mut compressed = GzEncoder::new(fs::File::create(&path).unwrap(), Compression::fast());
        serde_json::to_writer(
            &mut compressed,
            &json!({
                "sha256": sha,
                "judgeAlgorithm": name,
                "keylog": [{ "presstime": 250_000, "keycode": 0, "pressed": true }]
            }),
        )
        .unwrap();
        compressed.finish().unwrap();
        let report = import_beatoraja_replays(
            &library,
            &mut scores,
            &profile_paths,
            &ImportBeatorajaReplaysRequest::new(&path),
        )
        .unwrap();
        assert_eq!(report.imported, 1, "{report:?}");
    }
    drop(scores);

    // CLI and chart tools use 1..=4. The imported rows use 0..=3.
    let exported_slot = |number| {
        let args = format!("export video chart.bms -o out.mp4 --replay-slot {number}");
        let crate::cli::Command::Export(options) =
            crate::cli::parse_command(args.split_whitespace()).unwrap()
        else {
            panic!()
        };
        options.replay_slot
    };
    for (number, algorithm) in [(3, JudgeAlgorithm::Combo), (4, JudgeAlgorithm::Lowest)] {
        fixture.options.replay_slot = exported_slot(number);
        let prepared = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
        assert_eq!(prepared.play.session.judge.core.algorithm, algorithm, "slot {number}");
    }
    fixture.options.replay_slot = exported_slot(1);
    let mut simulation = fixture.simulation();
    let session = &simulation.prepared.play.session;
    assert_eq!(session.judge.core.algorithm, JudgeAlgorithm::Duration);
    assert_eq!(session.chart.scroll_events[0].time, TimeUs(750_000));
    assert_eq!(session.chart.scroll_events[0].factor, 0.8019562653423589);
    assert_eq!(session.chart.scroll_events[1].factor, 0.6307510034093498);
    assert_eq!(session.chart.metadata.start_note_margin, TimeUs(750_000));
    assert_eq!(session.replay_player.as_ref().unwrap().events[0].time, TimeUs(1_000_000));
    simulation.advance_to(5 * 48_000, |_| Ok(())).unwrap();
    let session = &simulation.prepared.play.session;
    assert_eq!(session.score.ex_score(), 4);
    assert_eq!(session.score.bp(), 0);

    fixture.options.replay_slot = exported_slot(2);
    let mut simulation = fixture.simulation();
    simulation.advance_to(5 * 48_000, |_| Ok(())).unwrap();
    let session = &simulation.prepared.play.session;
    assert_eq!(session.key_modes().rule().raw(), bmz_core::lane::KeyMode::K9);
    assert!(session.replay_lane_projection.is_none());
    assert_eq!(session.judge.core.algorithm, JudgeAlgorithm::Score);
    assert_eq!(session.judge.core.window_set.note.pgreat_us, 30_000);
    assert_eq!(session.judge.core.window_set.long_note_release_margin_us, 80_000);
    assert_eq!(session.assist.level, bmz_gameplay::session::AssistLevel::Assist);
    assert_eq!((session.score.ex_score(), session.score.bp()), (4, 0));
}

#[cfg(windows)]
#[test]
#[ignore = "requires NVIDIA DX12, NVENC, and BMZ_TEST_FFMPEG with FFprobe"]
fn dx12_nvenc_preserves_fractional_frame_timestamps() {
    let mut fixture = Fixture::new();
    fixture.options.fps = crate::cli::FrameRate::parse("24000/1001").unwrap();
    let probe = fixture.options.ffmpeg.with_file_name("ffprobe.exe");
    for (codec, name, encoder) in [
        (VideoCodec::H264, "h264", VideoEncoder::Auto),
        (VideoCodec::Hevc, "hevc", VideoEncoder::Nvenc),
    ] {
        fixture.options.codec = codec;
        fixture.options.encoder = encoder;
        fixture.options.output = fixture.root.join(format!("{name}.mp4"));
        run_in_process_for_test(fixture.options.clone(), &fixture.paths, Some("default"), true)
            .unwrap();
        let metadata: serde_json::Value = serde_json::from_slice(
            &fs::read(fixture.options.output.with_extension("export.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metadata["video_transport"], "dx12_nvenc", "{name}");
        let frames = metadata["frames"].as_u64().unwrap();
        assert!(frames > 1);
        let output = std::process::Command::new(&probe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,avg_frame_rate,time_base,start_pts,duration_ts,nb_frames",
                "-of",
                "json",
            ])
            .arg(&fixture.options.output)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let video = &data["streams"][0];
        assert_eq!(video["codec_name"], name);
        assert_eq!(video["avg_frame_rate"], "24000/1001");
        assert_eq!(video["time_base"], "1/24000");
        assert_eq!(video["start_pts"], 0);
        assert_eq!(video["duration_ts"], frames * 1001);
        assert_eq!(video["nb_frames"], frames.to_string());
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires NVIDIA DX12, NVENC, BMZ_TEST_FFMPEG with FFprobe, and BMZ_TEST_NVENC_WORKER"]
fn ffmpeg_extra_args_apply_to_direct_readback_and_fallback() {
    let fixture = Fixture::new();
    let audio = encoder::command(&fixture.options.ffmpeg)
        .args(["-y", "-f", "lavfi", "-i", "anoisesrc=sample_rate=48000:duration=4:seed=42"])
        .args(["-ac", "2", "-c:a", "pcm_s16le"])
        .arg(fixture.root.join("click.wav"))
        .output()
        .unwrap();
    assert!(audio.status.success(), "{}", String::from_utf8_lossy(&audio.stderr));
    let read = |output: &Path| -> (serde_json::Value, serde_json::Value) {
        let probe =
            std::process::Command::new(fixture.options.ffmpeg.with_file_name("ffprobe.exe"))
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_type,profile,bit_rate,nb_frames:format_tags=title",
                    "-of",
                    "json",
                ])
                .arg(output)
                .output()
                .unwrap();
        assert!(probe.status.success(), "{}", String::from_utf8_lossy(&probe.stderr));
        let metadata = fs::read(output.with_extension("export.json")).unwrap();
        (serde_json::from_slice(&probe.stdout).unwrap(), serde_json::from_slice(&metadata).unwrap())
    };
    let baseline = fixture.root.join("baseline.mp4");
    let result = fixture.nvenc_command(&baseline).output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let (media, baseline_metadata) = read(&baseline);
    assert_eq!(baseline_metadata["video_transport"], "dx12_nvenc");
    let bitrate = |media: &serde_json::Value| {
        media["streams"][1]["bit_rate"].as_str().unwrap().parse::<u64>().unwrap()
    };
    let baseline_bitrate = bitrate(&media);
    let baseline_frames = media["streams"][0]["nb_frames"].clone();

    for (name, fault, transport) in [
        ("direct", false, "dx12_nvenc"),
        ("fallback", true, "readback"),
        ("video-args", false, "readback"),
    ] {
        let output = fixture.root.join(format!("{name}.mp4"));
        let mut command = fixture.nvenc_command(&output);
        command.args([
            "--ffmpeg-audio-args=-b:a 48k",
            r#"--ffmpeg-mux-args=-metadata title="演奏 1""#,
        ]);
        if fault {
            command.env("BMZ_TEST_NVENC_FAULT", "eos");
        }
        if name == "video-args" {
            command.arg("--ffmpeg-video-args=-preset p1 -profile:v baseline");
        }
        let result = command.output().unwrap();
        assert!(result.status.success(), "{name}: {}", String::from_utf8_lossy(&result.stderr));
        let (media, metadata) = read(&output);
        assert_eq!(metadata["video_transport"], transport);
        assert_eq!(metadata["video_encoder"], "h264_nvenc");
        assert_eq!(metadata["audio_samples"], baseline_metadata["audio_samples"]);
        assert_eq!(media["streams"][0]["nb_frames"], baseline_frames);
        assert_eq!(media["format"]["tags"]["title"], "演奏 1");
        assert!(bitrate(&media) * 2 < baseline_bitrate, "{name}: {media}");
        if name == "video-args" {
            assert!(media["streams"][0]["profile"].as_str().unwrap().contains("Baseline"));
        }
    }

    let sidecar = baseline.with_extension("export.json");
    let old_video = fs::read(&baseline).unwrap();
    let old_sidecar = fs::read(&sidecar).unwrap();
    let result =
        fixture.nvenc_command(&baseline).arg("--ffmpeg-video-args=-crf 16").output().unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains("crf") && error.contains("has not been used for any stream"), "{error}");
    assert_eq!(fs::read(&baseline).unwrap(), old_video);
    assert_eq!(fs::read(&sidecar).unwrap(), old_sidecar);

    for readback in [false, true] {
        let mut command = fixture.nvenc_command(&baseline);
        if readback {
            command.env("BMZ_VIDEO_EXPORT_DISABLE_DX12_NVENC", "1");
        }
        let result = command.arg("--ffmpeg-mux-args=-movflags faststrat").output().unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success(), "{error}");
        assert!(error.contains("FFmpeg MP4 options probe failed"), "{error}");
        assert!(error.contains("faststrat"), "{error}");
        assert!(!error.contains("Video encoder:"), "{error}");
        assert!(!error.contains("using CPU readback"), "{error}");
        assert_eq!(fs::read(&baseline).unwrap(), old_video);
        assert_eq!(fs::read(&sidecar).unwrap(), old_sidecar);
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires NVIDIA DX12, NVENC, BMZ_TEST_FFMPEG and BMZ_TEST_NVENC_WORKER"]
fn isolated_worker_matches_readback_for_a_legacy_replay_and_reports_bga_warnings() {
    let mut fixture = Fixture::new();
    fixture.options.fps = crate::cli::FrameRate::parse("12").unwrap();
    fixture.use_legacy_replay_with_scratch_conversion();
    let direct = fixture.root.join("direct.mp4");
    let readback = fixture.root.join("fallback.mp4");
    let attempt = fixture.nvenc_command(&direct).env("RUST_LOG", "warn").output().unwrap();
    assert!(attempt.status.success(), "{}", String::from_utf8_lossy(&attempt.stderr));
    let fallback =
        fixture.nvenc_command(&readback).env("BMZ_TEST_NVENC_FAULT", "eos").output().unwrap();
    assert!(fallback.status.success(), "{}", String::from_utf8_lossy(&fallback.stderr));
    let metadata = |path: &Path| -> serde_json::Value {
        serde_json::from_slice(&fs::read(path.with_extension("export.json")).unwrap()).unwrap()
    };
    let direct_metadata = metadata(&direct);
    let readback_metadata = metadata(&readback);
    assert_eq!(direct_metadata["video_transport"], "dx12_nvenc");
    assert_eq!(readback_metadata["video_transport"], "readback");
    for key in ["replay", "applied_arrange", "frames", "ex_score", "judge_counts"] {
        assert_eq!(direct_metadata[key], readback_metadata[key], "{key}");
    }
    assert!(String::from_utf8_lossy(&attempt.stderr).contains("BGA image unavailable"));
    assert!(String::from_utf8_lossy(&attempt.stderr).contains("broken.png"));
}

#[cfg(windows)]
fn wait_for_paused_nvenc(mut export: std::process::Child, trace: &Path) -> std::process::Child {
    use std::time::Duration;

    let deadline = Instant::now() + Duration::from_secs(20);
    while !fs::read_to_string(trace).is_ok_and(|trace| trace.contains("awaiting input replacement"))
    {
        if Instant::now() >= deadline || export.try_wait().unwrap().is_some() {
            let _ = export.kill();
            let result = export.wait_with_output().unwrap();
            panic!(
                "direct worker did not reach the injected failure: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    export
}

#[cfg(windows)]
#[test]
#[ignore = "requires NVIDIA DX12, NVENC, BMZ_TEST_FFMPEG and BMZ_TEST_NVENC_WORKER"]
fn terminating_the_export_coordinator_also_stops_its_worker() {
    use std::{io::Read, process::Stdio, sync::mpsc, time::Duration};

    let fixture = Fixture::new();
    let trace = fixture.root.join("nvenc.log");
    let output = &fixture.options.output;
    let export = fixture
        .nvenc_command(output)
        .env("BMZ_TEST_NVENC_FAULT", "eos")
        .env("BMZ_TEST_NVENC_TRACE", &trace)
        .env("BMZ_TEST_NVENC_RESUME", fixture.root.join("never-resume"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut export = wait_for_paused_nvenc(export, &trace);
    let mut stderr = export.stderr.take().unwrap();
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut log = Vec::new();
        let _ = send.send(stderr.read_to_end(&mut log));
    });
    export.kill().unwrap();
    assert!(!export.wait().unwrap().success());
    // The paused worker inherits stderr. EOF requires both processes to close the pipe.
    receive.recv_timeout(Duration::from_secs(5)).expect("DX12 worker still holds stderr").unwrap();
    assert!(!output.exists());
    assert!(!output.with_extension("export.json").exists());
    assert!(!fs::read_to_string(trace).unwrap().contains("frame accepted without advancing"));
}

#[cfg(windows)]
#[test]
#[ignore = "requires NVIDIA DX12, NVENC, BMZ_TEST_FFMPEG and BMZ_TEST_NVENC_WORKER"]
fn dx12_failure_mid_export_restarts_with_the_original_profile_and_replay() {
    use crate::{
        config::{load::load_profile_config, save::save_profile_config},
        storage::replay::{load_replay, save_replay},
    };
    use std::process::Stdio;

    let mut fixture = Fixture::new();
    let profile_path = fixture.root.join("profiles/default/profile.toml");
    let replay_path = fixture.root.join("profiles/default/replay/fixture.json");
    let mut profile = load_profile_config(&profile_path).unwrap();
    profile.audio_mix.key_volume = 73;
    save_profile_config(&profile_path, &profile).unwrap();
    write_constant_wav(&fixture.root.join("click.wav"), 4800, 8192);
    fixture.save_replay();
    fixture.options.encoder = VideoEncoder::Nvenc;
    let mut replacement = load_replay(&replay_path).unwrap().with_freq_semitones(12);
    replacement.events.clear();

    let options_for = |name: &str| VideoExportOptions {
        output: fixture.root.join(format!("{name}.mp4")),
        ..fixture.options.clone()
    };
    let output_details = |options: &VideoExportOptions| {
        let metadata: serde_json::Value = serde_json::from_slice(
            &fs::read(options.output.with_extension("export.json")).unwrap(),
        )
        .unwrap();
        let hashes = encoder::command(&options.ffmpeg)
            .arg("-i")
            .arg(&options.output)
            .args([
                "-map",
                "0:v:0",
                "-map",
                "0:a:0",
                "-c:v",
                "rawvideo",
                "-c:a",
                "pcm_f32le",
                "-f",
                "streamhash",
                "-hash",
                "sha256",
                "-",
            ])
            .output()
            .unwrap();
        assert!(hashes.status.success(), "{}", String::from_utf8_lossy(&hashes.stderr));
        (metadata, hashes.stdout)
    };
    let readback = |name| {
        let options = options_for(name);
        run_in_process_for_test(options.clone(), &fixture.paths, Some("default"), false).unwrap();
        output_details(&options)
    };
    let (baseline, baseline_hashes) = readback("original-readback");
    assert_eq!(baseline["audio_settings"]["key_volume"], 73);
    assert!(baseline["ex_score"].as_u64().unwrap() > 0);

    let options = options_for("fallback");
    let trace = fixture.root.join("nvenc.log");
    let resume = fixture.root.join("resume");
    let export = fixture
        .nvenc_command(&options.output)
        .env("BMZ_TEST_NVENC_FAULT", "eos")
        .env("BMZ_TEST_NVENC_TRACE", &trace)
        .env("BMZ_TEST_NVENC_RESUME", &resume)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let export = wait_for_paused_nvenc(export, &trace);
    profile.audio_mix.key_volume = 0;
    save_profile_config(&profile_path, &profile).unwrap();
    save_replay(&replay_path, &replacement).unwrap();
    fs::write(resume, []).unwrap();
    let result = export.wait_with_output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert!(fs::read_to_string(trace).unwrap().contains("EOS rejected"));
    let (retry, retry_hashes) = output_details(&options);
    assert_eq!(retry["video_transport"], "readback");
    for key in [
        "audio_settings",
        "play_settings",
        "replay",
        "applied_arrange",
        "frames",
        "audio_samples",
        "ex_score",
        "judge_counts",
    ] {
        assert_eq!(retry[key], baseline[key], "{key}");
    }
    assert_eq!(retry_hashes, baseline_hashes);

    let (changed, changed_hashes) = readback("changed-readback");
    assert_eq!(changed["audio_settings"]["key_volume"], 0);
    assert_eq!(changed["ex_score"], 0);
    assert_ne!(changed["replay"], baseline["replay"]);
    assert_ne!(changed_hashes, baseline_hashes);
}

#[test]
#[ignore = "requires a working GPU and BMZ_TEST_FFMPEG with libx264/AAC"]
fn generates_complete_mp4_and_metadata_without_persistence() {
    let mut fixture = Fixture::new();
    fixture.options.encoder = crate::cli::VideoEncoder::Software;
    let crate::cli::Command::Run(overrides) = crate::cli::parse_command([
        "chart.bms",
        "--arrange",
        "mirror",
        "--gauge",
        "hard",
        "--gas",
        "off",
        "--hispeed",
        "3",
    ])
    .unwrap() else {
        panic!()
    };
    fixture.options.play_overrides = overrides.play_overrides;
    // Exercise actual asynchronous BGA decoding, including one movie bound to
    // two layers with different start times.
    let bga = encoder::command(&fixture.options.ffmpeg)
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=64x64:rate=30",
            "-t",
            "0.5",
            "-an",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(fixture.root.join("bga.mp4"))
        .output()
        .unwrap();
    assert!(bga.status.success(), "{}", String::from_utf8_lossy(&bga.stderr));
    use std::io::Write;
    let mut chart_file = fs::OpenOptions::new().append(true).open(&fixture.options.chart).unwrap();
    writeln!(chart_file, "#BMP01 bga.mp4\n#00004:01\n#00007:0001").unwrap();
    drop(chart_file);
    run(fixture.options.clone(), &fixture.paths, Some("default")).unwrap();
    let metadata: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.options.output.with_extension("export.json")).unwrap(),
    )
    .unwrap();
    assert!(metadata["frames"].as_u64().unwrap() > 60);
    assert_eq!(
        metadata["audio_samples"].as_u64().unwrap(),
        metadata["frames"].as_u64().unwrap() * 800
    );
    assert!(!fixture.paths.library_db.exists());
    assert!(!fixture.root.join("profiles/default/score.db").exists());
    let decoded = encoder::command(&fixture.options.ffmpeg)
        .arg("-i")
        .arg(&fixture.options.output)
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    assert!(decoded.status.success(), "{}", String::from_utf8_lossy(&decoded.stderr));
    let probe = fixture.options.ffmpeg.with_file_name(if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    });
    let streams = std::process::Command::new(probe)
        .args(["-v", "error", "-count_frames", "-show_streams", "-of", "json"])
        .arg(&fixture.options.output)
        .output()
        .unwrap();
    assert!(streams.status.success());
    let streams: serde_json::Value = serde_json::from_slice(&streams.stdout).unwrap();
    let video = &streams["streams"][0];
    let audio = &streams["streams"][1];
    assert_eq!(
        video["nb_read_frames"].as_str().unwrap().parse::<u64>().unwrap(),
        metadata["frames"].as_u64().unwrap()
    );
    assert_eq!(video["r_frame_rate"], "60/1");
    assert_eq!(audio["sample_rate"], "48000");
    assert_eq!(video["start_time"], "0.000000");
    assert_eq!(audio["start_time"], "0.000000");
    let decoded_audio = encoder::command(&fixture.options.ffmpeg)
        .arg("-i")
        .arg(&fixture.options.output)
        .args(["-vn", "-f", "f32le", "-acodec", "pcm_f32le", "pipe:1"])
        .output()
        .unwrap();
    assert!(decoded_audio.status.success());
    let pcm = decoded_audio
        .stdout
        .as_chunks::<8>()
        .0
        .iter()
        .map(|sample| f32::from_le_bytes(sample[..4].try_into().unwrap()))
        .collect::<Vec<_>>();
    let prepared = prepare::prepare(&fixture.options, &fixture.paths, Some("default")).unwrap();
    let first_note = prepared
        .play
        .session
        .chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|n| n.sound.is_some())
        .map(|n| n.time.0)
        .min()
        .unwrap();
    let doc: bmz_render::skin::SkinDocument = serde_json::from_str("{}").unwrap();
    let start = simulation::SceneTiming::from_document(&doc).chart_zero_us;
    assert_eq!(metadata["scenes"][1]["scene"], "play");
    let play_start = metadata["scenes"][1]["start_frame"].as_u64().unwrap();
    let expected_sample = (fixture.options.fps.samples(play_start)
        + (first_note + start) as u64 * 48000 / 1_000_000) as usize;
    let peak = pcm
        .iter()
        .enumerate()
        .filter(|(index, _)| index.abs_diff(expected_sample) < 200)
        .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
        .unwrap()
        .0;
    assert!(
        peak.abs_diff(expected_sample) <= 2,
        "AAC must compensate encoder delay: expected {expected_sample}, peak {peak}"
    );
    let before = fs::read(&fixture.options.output).unwrap();
    assert!(run(fixture.options.clone(), &fixture.paths, Some("default")).is_err());
    assert_eq!(before, fs::read(&fixture.options.output).unwrap());
    if let Some(directory) = std::env::var_os("BMZ_TEST_EXPORT_DIR") {
        let directory = PathBuf::from(directory);
        fs::create_dir_all(&directory).unwrap();
        fs::copy(&fixture.options.output, directory.join("sample.mp4")).unwrap();
        fs::copy(
            fixture.options.output.with_extension("export.json"),
            directory.join("sample.export.json"),
        )
        .unwrap();
    }
}
