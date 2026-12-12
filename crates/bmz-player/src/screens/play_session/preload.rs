use super::*;
use std::collections::HashSet;
use std::time::Instant;

#[cfg(test)]
mod conditional_tests {
    use super::*;

    #[test]
    fn conditional_import_storage_transform_and_result_use_selected_notes() {
        let path = std::env::temp_dir().join(format!(
            "bmz-conditional-{}-{}.bmc",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::write(&path,"#BPM 120\n#WAV01 a.wav\n#00019:01\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00311:0101\n#DEFAULT\n#00311:01\n#ENDCONDITIONAL\n").unwrap();
        let import = bmz_chart::import::import_chart(&path, Some(1), false).unwrap();
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::storage::migration::run_migrations(
            &mut conn,
            crate::storage::migration::LIBRARY_MIGRATIONS,
        )
        .unwrap();
        let mut db = LibraryDatabase::from_connection(conn);
        let chart_id = db
            .upsert_chart_import(&crate::storage::library_db::ChartImportRecord {
                root_id: None,
                file_path: &path,
                file_size: 1,
                modified_at: 1,
                scanned_at: 1,
                chart: &import.chart,
            })
            .unwrap();
        let (count, conditional): (u32, bool) = db
            .conn()
            .query_row(
                "SELECT total_notes,json_extract(kaleid_json, '$.source.conditional') FROM charts WHERE id=?1",
                [chart_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((count, conditional), (2, true));
        let options = PlaySessionOptions {
            autoplay: true,
            arrange: ArrangeOption::Mirror,
            ..Default::default()
        };
        let transformed = load_transformed_chart_for_play(&db, chart_id, &options).unwrap();
        let old_cache =
            crate::screens::play_snapshot::PlayRenderSnapshotCache::from_chart(&transformed.chart);
        let profile = ProfileConfig::new_default("default", "Default", 1);
        let mut session = build_game_session(Arc::new(transformed.chart), &profile, options);
        session.audio_clock.running = true;
        session.audio_clock.current_frame.store(9 * 48_000, std::sync::atomic::Ordering::Relaxed);
        bmz_gameplay::session::advance_session_frame(
            &mut session,
            &mut bmz_audio::queue::ScheduledSoundQueue::new(),
        );
        assert_eq!(session.conditional.decisions[0].time, TimeUs(3_000_000));
        assert_eq!(session.chart.lane_notes[Lane::Key7.index()].len(), 2);
        assert_eq!(session.scored_total_notes, 3);
        assert_eq!(session.score.ex_score(), 6);
        let result = crate::screens::play_finish::play_result_from_session(&session);
        assert_eq!(result.total_notes, 3);
        assert_eq!(result.score.ex_score_rate(result.total_notes), 1.0);
        let cached =
            crate::screens::play_snapshot::build_render_snapshot_with_target_and_bga_frames_cached(
                &session,
                TimeUs(7_500_000),
                &[],
                None,
                None,
                None,
                &Default::default(),
                &old_cache,
            );
        let rebuilt =
            crate::screens::play_snapshot::build_render_snapshot_with_target_and_bga_frames(
                &session,
                TimeUs(7_500_000),
                &[],
                None,
                None,
                None,
                &Default::default(),
            );
        assert_eq!(cached.duration, rebuilt.duration);
        assert_eq!(cached.end_of_note_elapsed_ms, rebuilt.end_of_note_elapsed_ms);
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(test)]
mod lr2_tests {
    use super::*;

    /// 7K key `k` has its only note in measure `k`, so the note order names its source key.
    const SEVEN_KEYS: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00313:01\n\
        #00414:01\n#00515:01\n#00618:01\n#00719:01\n";

    fn transform(header: &str, options: &PlaySessionOptions) -> TransformedPlayChart {
        let text = format!("{header}{SEVEN_KEYS}");
        let import = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("lr2.bms"),
            text.as_bytes(),
            bms_random_source_for_chart(options),
            false,
        )
        .unwrap();
        transform_chart_import_with_source(import, LegacySource::NotLegacy, options).unwrap()
    }

    /// `table[source key] = destination key`, as LR2 writes its RANDOM table.
    fn lr2_table(chart: &PlayableChart) -> Vec<usize> {
        let keys =
            [Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5, Lane::Key6, Lane::Key7];
        let mut by_time: Vec<(TimeUs, usize)> = keys
            .iter()
            .enumerate()
            .map(|(destination, &lane)| {
                let notes = chart.notes_for_lane(lane);
                assert_eq!(notes.len(), 1, "{lane:?}");
                (notes[0].time, destination + 1)
            })
            .collect();
        by_time.sort();
        by_time.into_iter().map(|(_, destination)| destination).collect()
    }

    fn opponent_options(arrange: ArrangeOption) -> PlaySessionOptions {
        PlaySessionOptions { arrange, lr2_seed: Some(2179), ..Default::default() }
    }

    #[test]
    fn fresh_legacy_play_uses_the_lr2_branch_rng_and_saves_its_seed() {
        let options = PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            arrange: ArrangeOption::Random,
            bms_random_seed: Some(2179),
            ..Default::default()
        };
        assert_eq!(bms_random_source_for_chart(&options), BmsRandomSource::Lr2Seed(2179));
        let result = transform("", &options);
        assert_eq!(lr2_table(&result.chart), [1, 5, 2, 6, 3, 7, 4]);
        assert_eq!(result.applied_arrange.lr2_seed, Some(2179));
    }

    #[test]
    fn lr2_random_lanes_continue_the_sequence_after_the_chart_random() {
        let options = opponent_options(ArrangeOption::Random);
        assert_eq!(bms_random_source_for_chart(&options), BmsRandomSource::Lr2Seed(2179));

        let plain = transform("", &options);
        assert_eq!(plain.source_key_mode, KeyMode::K7);
        assert_eq!(lr2_table(&plain.chart), [1, 5, 2, 6, 3, 7, 4]);
        // The pattern is the ordinary lane pattern, so replays and retries reuse it.
        assert_eq!(
            plain.applied_arrange.pattern.as_deref(),
            Some(&[0, 1, 3, 5, 7, 2, 4, 6, 8, 9, 10, 11, 12, 13, 14, 15][..])
        );

        let drawn = transform("#RANDOM 3\n#IF 1\n#ENDIF\n#ENDRANDOM\n", &options);
        assert_eq!(drawn.applied_arrange.bms_random_choices, [1]);
        assert_eq!(lr2_table(&drawn.chart), [5, 1, 6, 2, 7, 4, 3]);
        let seed = drawn.applied_arrange.packed_beatoraja_seed(KeyMode::K7).unwrap();
        let seeded = transform(
            "",
            &PlaySessionOptions {
                arrange: ArrangeOption::Random,
                arrange_seed: Some(seed),
                ..Default::default()
            },
        );
        assert_eq!(lr2_table(&seeded.chart), lr2_table(&drawn.chart));
    }

    #[test]
    fn lr2_mirror_keeps_the_branch_and_reproduces_the_reflected_lanes_with_its_seed() {
        let options = opponent_options(ArrangeOption::Random);
        let mirror = PlaySessionOptions { mirror_lr2_arrangement: true, ..options.clone() };
        let mirrored = transform("", &mirror);
        assert_eq!(lr2_table(&mirrored.chart), [7, 3, 6, 2, 5, 1, 4]);
        assert_eq!(mirrored.applied_arrange.packed_beatoraja_seed(KeyMode::K7), Some(6481));

        let header = "#RANDOM 3\n#00811:01\n#IF 1\n#ENDIF\n";
        let original = transform(header, &options);
        let direct = transform(header, &mirror);
        let recorded = transform(
            header,
            &PlaySessionOptions {
                arrange_seed: Some(0),
                arrange_pattern: original.applied_arrange.pattern,
                ..mirror
            },
        );
        let expected: Vec<_> =
            lr2_table(&original.chart).into_iter().map(|lane| 8 - lane).collect();
        assert_eq!(lr2_table(&direct.chart), expected);
        assert_eq!(lr2_table(&recorded.chart), expected);
        assert_eq!(recorded.applied_arrange.lr2_seed, Some(2179));
        assert_eq!(recorded.applied_arrange.bms_random_choices, [1]);
        assert_eq!(recorded.applied_arrange.seed, direct.applied_arrange.seed);

        let replay = transform(
            header,
            &PlaySessionOptions {
                arrange_seed: recorded.applied_arrange.seed,
                arrange_pattern: recorded.applied_arrange.pattern.clone(),
                ..options
            },
        );
        assert_eq!(lr2_table(&replay.chart), expected);
        assert_eq!(replay.applied_arrange.seed, recorded.applied_arrange.seed);
    }

    #[test]
    fn lr2_double_converts_both_sides_after_chart_random() {
        let text = format!(
            "#PLAYER 3\n#RANDOM 3\n#IF 1\n#ENDIF\n{SEVEN_KEYS}#00821:01\n#00922:01\n#01023:01\n#01124:01\n#01225:01\n#01328:01\n#01429:01\n"
        );
        let options = PlaySessionOptions {
            arrange_2p: ArrangeOption::Random,
            double_option: DoubleOption::Flip,
            ..opponent_options(ArrangeOption::Random)
        };
        let load = |options: &PlaySessionOptions| {
            let import = bmz_chart::import::import_chart_bytes_with_random_source(
                std::path::Path::new("lr2-dp.bms"),
                text.as_bytes(),
                bms_random_source_for_chart(options),
                false,
            )
            .unwrap();
            transform_chart_import_with_source(import, LegacySource::NotLegacy, options).unwrap()
        };
        let chart = load(&options);
        assert_eq!(chart.source_key_mode, KeyMode::K14);
        let packed = chart.applied_arrange.packed_beatoraja_seed(KeyMode::K14).unwrap();
        let seeds = RandomOptionSeeds::unpack(packed as u64, true).unwrap();
        let reproduced = load(&PlaySessionOptions {
            lr2_seed: None,
            arrange_seed: Some(i64::from(seeds.p1.value())),
            arrange_seed_2p: seeds.p2.map(|seed| i64::from(seed.value())),
            bms_random_choices: Some(chart.applied_arrange.bms_random_choices.clone()),
            ..options
        });
        assert_eq!(chart.applied_arrange.pattern, reproduced.applied_arrange.pattern);
        for (original, replayed) in chart.chart.lane_notes.iter().zip(&reproduced.chart.lane_notes)
        {
            assert!(
                original.iter().map(|note| note.time).eq(replayed.iter().map(|note| note.time))
            );
        }
    }

    #[test]
    fn lr2_recorded_layout_without_a_matching_seed_keeps_the_pattern() {
        let mut pattern: Vec<_> = (0..LANE_COUNT as u8).collect();
        pattern.swap(Lane::Scratch.index(), Lane::Scratch2.index());
        let chart = transform(
            "",
            &PlaySessionOptions {
                arrange_pattern: Some(pattern.clone()),
                arrange_seed: Some(0),
                ..opponent_options(ArrangeOption::Random)
            },
        );
        assert_eq!(chart.applied_arrange.pattern, Some(pattern));
        assert_eq!(chart.applied_arrange.packed_beatoraja_seed(KeyMode::K7), None);
    }

    #[test]
    fn lr2_seed_keeps_bmz_lanes_for_other_options_and_yields_to_recorded_data() {
        // MIRROR does not draw, and S-RANDOM keeps BMZ's own note arrangement.
        let mirror = transform("", &opponent_options(ArrangeOption::Mirror));
        assert_eq!(lr2_table(&mirror.chart), [7, 6, 5, 4, 3, 2, 1]);
        let s_random = transform("", &opponent_options(ArrangeOption::SRandom));
        assert_eq!(s_random.applied_arrange.pattern, None);

        // A recorded pattern is used as is.
        let mut recorded = opponent_options(ArrangeOption::Random);
        recorded.arrange_pattern = Some((0..LANE_COUNT as u8).collect());
        assert_eq!(lr2_table(&transform("", &recorded).chart), [1, 2, 3, 4, 5, 6, 7]);

        // An LR2 replay keeps the LR2 resolver even when it also records the choices.
        let mut replay = opponent_options(ArrangeOption::Random);
        replay.bms_random_choices = Some(vec![2]);
        replay.legacy_arrange_seed = true;
        assert_eq!(bms_random_source_for_chart(&replay), BmsRandomSource::Lr2Seed(2179));
    }

    #[test]
    fn lr2_replay_resolves_the_same_chart_with_its_recorded_pattern() {
        use crate::screens::play_start::{
            PlayStartOptions, apply_queued_replay, play_session_options_from_start,
        };
        use crate::storage::replay::{QueuedCourseReplay, ReplayFile};

        // LR2 suppresses the extra note after #RANDOM until the first #IF.
        let header = "#RANDOM 3\n#00811:01\n#IF 1\n#ENDIF\n";
        let original = transform(header, &opponent_options(ArrangeOption::Random));
        let applied = &original.applied_arrange;
        let mut replay = ReplayFile::new(
            [0; 32],
            0,
            applied.packed_beatoraja_seed(KeyMode::K7),
            applied.arrange,
            applied.seed,
            applied.pattern.clone(),
            Vec::new(),
        )
        .with_randomization(None, applied.bms_random_choices.clone(), Vec::new());
        replay.lr2_seed = applied.lr2_seed;
        let replay =
            crate::storage::replay::parse_replay(&toml::to_string(&replay).unwrap()).unwrap();
        let queued = QueuedCourseReplay { position: 0, chart_id: 1, chart_sha256: [0; 32], replay };
        let mut start = PlayStartOptions::default();
        apply_queued_replay(&mut start, &queued).unwrap();

        let options = play_session_options_from_start(&Default::default(), start);
        let retraced = transform(header, &options);
        assert_eq!(retraced.applied_arrange.lr2_seed, Some(2179));
        assert_eq!(lr2_table(&retraced.chart), lr2_table(&original.chart));
    }
    #[test]
    fn legacy_keeps_the_random_trainer_layout() {
        let trainer = |rule_mode| PlaySessionOptions {
            rule_mode,
            arrange: ArrangeOption::Random,
            bms_random_seed: Some(2179),
            random_trainer_seed: Some(4321),
            ..Default::default()
        };
        let legacy = transform("", &trainer(RuleMode::Lr2));
        let beatoraja = transform("", &trainer(RuleMode::Beatoraja));
        assert_eq!(lr2_table(&legacy.chart), lr2_table(&beatoraja.chart));
        // The LR2 lane draw would give this table instead.
        assert_ne!(lr2_table(&legacy.chart), [1, 5, 2, 6, 3, 7, 4]);
    }

    /// L4 / L6: LR2 keys its scores and plays its long notes by the LN setting, as
    /// every rule does. A long note the chart gives no kind follows the setting (AUTO LN
    /// is a standard LN, as OpenLR2 plays it); a kind the chart defines is kept.
    #[test]
    fn legacy_keys_scores_and_plays_long_notes_by_the_ln_setting() {
        use crate::ln_policy::LnPolicySetting;
        let options = |setting| PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            ln_policy_setting: setting,
            ..Default::default()
        };
        let mode_of = |result: &TransformedPlayChart| {
            result
                .chart
                .long_notes
                .iter()
                .map(|pair| pair.mode.unwrap_or(result.chart.metadata.long_note_mode))
                .collect::<Vec<_>>()
        };
        let undefined = transform("#00851:0101\n", &options(LnPolicySetting::AutoLn));
        let other = PlaySessionOptions {
            rule_mode: RuleMode::Lr2Oraja,
            ln_policy_setting: LnPolicySetting::AutoLn,
            ..Default::default()
        };
        assert_eq!(
            undefined.score_key.ln_policy,
            transform("#00851:0101\n", &other).score_key.ln_policy
        );
        assert!(!undefined.chart.long_notes.is_empty());
        assert!(mode_of(&undefined).iter().all(|mode| *mode == LongNoteMode::Ln));
        let defined = transform("#LNMODE 2\n#00851:0101\n", &options(LnPolicySetting::AutoLn));
        assert!(!defined.chart.long_notes.is_empty());
        assert!(mode_of(&defined).iter().all(|mode| *mode == LongNoteMode::Cn));
    }

    /// L5: FORCE CN makes a long note that has no kind a CN, counts its start and end
    /// separately, and the select screen's count agrees with the play's.
    #[test]
    fn legacy_force_cn_makes_an_undefined_long_note_a_cn_and_counts_both_ends() {
        use crate::ln_policy::{
            LnPolicySetting, LnScorePolicy, expected_scored_note_count_for_policy,
        };
        let options = |setting| PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            ln_policy_setting: setting,
            ..Default::default()
        };
        let text = "#00851:0101\n";
        let auto = transform(text, &options(LnPolicySetting::AutoLn));
        let forced = transform(text, &options(LnPolicySetting::ForceCn));
        assert_eq!(forced.score_key.ln_policy, LnScorePolicy::ForceCn);
        assert!(!forced.chart.long_notes.is_empty());
        assert!(forced.chart.long_notes.iter().all(|pair| {
            pair.mode.unwrap_or(forced.chart.metadata.long_note_mode) == LongNoteMode::Cn
        }));
        let played = bmz_gameplay::score::scored_note_count(&forced.chart);
        assert_eq!(played, bmz_gameplay::score::scored_note_count(&auto.chart) + 1);
        assert_eq!(
            expected_scored_note_count_for_policy(&forced.chart, LnScorePolicy::ForceCn),
            played
        );
    }
}

/// 音源 preload の入力規模。source は宣言パス単位、region は `SoundId` 単位で数える。
///
/// source candidate の拡張子フォールバックや decode cache の実装には依存しないため、
/// 音源 region API の移行前後で比較できる計測値として使う。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SoundPreloadCounts {
    pub(super) source_count: usize,
    pub(super) region_count: usize,
}

pub(super) fn sound_preload_counts(chart: &PlayableChart) -> SoundPreloadCounts {
    SoundPreloadCounts {
        source_count: chart.sounds.iter().map(|sound| &sound.path).collect::<HashSet<_>>().len(),
        region_count: chart.sounds.len(),
    }
}

pub fn load_game_session_for_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    profile: &ProfileConfig,
    options: PlaySessionOptions,
) -> Result<GameSession> {
    load_game_session_for_chart_with_input_backend(
        library_db,
        chart_id,
        profile,
        options,
        Box::new(NullInputBackend),
    )
}

pub fn load_game_session_for_chart_with_input_backend(
    library_db: &LibraryDatabase,
    chart_id: i64,
    profile: &ProfileConfig,
    options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
) -> Result<GameSession> {
    let (source, mut import) =
        library_db.load_chart_source_bytes(chart_id, bms_random_source_for_chart(&options))?;
    let _ = apply_legacy_source_timing(library_db, &source, &mut import, &options)?;
    Ok(build_game_session_with_input_backend(
        Arc::new(import.chart),
        profile,
        options,
        input_backend,
    ))
}

/// An explicit LR2 seed selects both the PRNG and the LR2 control flow.
pub(super) fn bms_random_source_for_chart(options: &PlaySessionOptions) -> BmsRandomSource {
    if let Some(seed) = options.lr2_seed {
        BmsRandomSource::Lr2Seed(seed)
    } else if options.bms_random_choices.is_some() || options.bms_switch_choices.is_some() {
        BmsRandomSource::Choices {
            random: options.bms_random_choices.clone().unwrap_or_default(),
            switches: options.bms_switch_choices.clone().unwrap_or_default(),
        }
    } else if options.rule_mode == RuleMode::Lr2 && !options.legacy_arrange_seed {
        BmsRandomSource::Lr2Seed(
            (options.bms_random_seed.unwrap_or(0)
                % (u64::from(bmz_chart::lr2_random::LR2_SEED_MAX) + 1)) as u32,
        )
    } else if options.legacy_arrange_seed {
        // Replay v3 and older derived `#RANDOM` from the shared arrange seed.
        BmsRandomSource::Seed(options.arrange_seed.map(|seed| seed as u64))
    } else {
        BmsRandomSource::Seed(options.bms_random_seed)
    }
}

pub fn build_audio_engine_for_chart(
    chart: &PlayableChart,
    sample_rate: u32,
    loader: &mut dyn SampleLoader,
) -> Result<(AudioEngine, Vec<LoadedSampleReport>)> {
    AudioEngine::validate_output_sample_rate(sample_rate)?;
    let mut audio = AudioEngine::new(sample_rate);
    let sample_report = load_chart_samples(&mut audio, chart, loader)?;
    Ok((audio, sample_report))
}

/// Keysound decode threads for play loading. The audio output thread and the window keep a
/// core each; more threads stop paying off as decoding becomes memory bound.
pub(super) fn play_sample_decode_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .saturating_sub(2)
        .clamp(1, MAX_PLAY_SAMPLE_DECODE_THREADS)
}
const MAX_PLAY_SAMPLE_DECODE_THREADS: usize = 8;

fn play_sample_cache() -> &'static Arc<std::sync::Mutex<bmz_audio::sample_cache::SampleCache>> {
    static CACHE: std::sync::OnceLock<Arc<std::sync::Mutex<bmz_audio::sample_cache::SampleCache>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        Arc::new(std::sync::Mutex::new(bmz_audio::sample_cache::SampleCache::new(512 << 20)))
    })
}

/// Decodes the chart's keysounds on [`play_sample_decode_threads`] threads.
pub(super) fn build_audio_engine_for_chart_with_progress(
    chart: &PlayableChart,
    sample_rate: u32,
    on_progress: impl FnMut(usize, usize),
) -> Result<(AudioEngine, Vec<LoadedSampleReport>)> {
    AudioEngine::validate_output_sample_rate(sample_rate)?;
    let mut audio = AudioEngine::new(sample_rate);
    let make_loader = || {
        Box::new(bmz_audio::sample_cache::CachedSampleLoader::new(
            FfmpegSampleLoader::default(),
            play_sample_cache().clone(),
        )) as Box<dyn SampleLoader + Send>
    };
    let before = play_sample_cache().lock().ok().map(|cache| cache.stats());
    let sample_report = load_chart_samples_parallel_with_progress(
        &mut audio,
        chart,
        ParallelSampleDecode { threads: play_sample_decode_threads(), make_loader: &make_loader },
        on_progress,
    )?;
    if let (Some(before), Ok(cache)) = (before, play_sample_cache().lock()) {
        let after = cache.stats();
        tracing::info!(
            cache_hits = after.hits.saturating_sub(before.hits),
            cache_misses = after.misses.saturating_sub(before.misses),
            retained_bytes = after.retained_bytes,
            "play keysound PCM cache"
        );
    }
    Ok((audio, sample_report))
}

pub fn load_prepared_play_session_for_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    profile: &ProfileConfig,
    options: PlaySessionOptions,
) -> Result<PreparedPlaySession> {
    load_prepared_play_session_for_chart_with_input_backend(
        library_db,
        chart_id,
        profile,
        options,
        Box::new(NullInputBackend),
    )
}

pub fn load_prepared_play_session_for_chart_with_input_backend(
    library_db: &LibraryDatabase,
    chart_id: i64,
    profile: &ProfileConfig,
    mut options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
) -> Result<PreparedPlaySession> {
    let cli_auto_scratch = profile.cli_auto_scratch();
    options.assist.auto_scratch |= cli_auto_scratch;
    options.score_save_disabled |= cli_auto_scratch;
    let preloaded = preload_play_session_for_chart(
        library_db,
        chart_id,
        PlaySessionOptions { rule_mode: profile.play.rule_mode, ..options.clone() },
        chart_normalization_output_gain(profile),
    )?;
    Ok(build_prepared_play_session_from_preloaded(preloaded, profile, options, input_backend))
}

pub fn preload_play_session_for_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: PlaySessionOptions,
    normalization_output_gain: f32,
) -> Result<PreloadedPlaySession> {
    preload_play_session_for_chart_with_progress(
        library_db,
        chart_id,
        options,
        normalization_output_gain,
        |_, _| {},
    )
}

pub fn preload_play_session_for_chart_with_progress(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: PlaySessionOptions,
    normalization_output_gain: f32,
    on_progress: impl FnMut(usize, usize),
) -> Result<PreloadedPlaySession> {
    preload_play_session_for_chart_with_callbacks(
        library_db,
        chart_id,
        options,
        normalization_output_gain,
        |_| {},
        on_progress,
    )
}

/// 譜面変換と配置確定が終わった時点で `on_chart` を呼び、その後にWAVをロードする。
///
/// Play画面とBMP loaderはこの通知を使って、重い音源ロードの完了を待たずに
/// 完成済み譜面と実配置を参照できる。
pub fn preload_play_session_for_chart_with_callbacks(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: PlaySessionOptions,
    normalization_output_gain: f32,
    on_chart: impl FnOnce(&PreparedPlayChart),
    on_progress: impl FnMut(usize, usize),
) -> Result<PreloadedPlaySession> {
    let mut preloaded = load_play_session_for_chart_with_callbacks(
        library_db,
        chart_id,
        &options,
        normalization_output_gain,
        on_chart,
        on_progress,
        || false,
    )?;
    prepare_preloaded_play_audio(&mut preloaded, &options, || false)?;
    Ok(preloaded)
}

pub(crate) fn load_play_session_for_chart_with_callbacks(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
    normalization_output_gain: f32,
    on_chart: impl FnOnce(&PreparedPlayChart),
    on_progress: impl FnMut(usize, usize),
    cancelled: impl Fn() -> bool,
) -> Result<PreloadedPlaySession> {
    load_play_session_for_chart_with_verified_bytes_and_callbacks(
        library_db,
        chart_id,
        options,
        normalization_output_gain,
        None,
        on_chart,
        on_progress,
        cancelled,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn load_play_session_for_chart_with_verified_bytes_and_callbacks(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
    normalization_output_gain: f32,
    verified_bytes: Option<&[u8]>,
    on_chart: impl FnOnce(&PreparedPlayChart),
    on_progress: impl FnMut(usize, usize),
    cancelled: impl Fn() -> bool,
) -> Result<PreloadedPlaySession> {
    let preload_started_at = Instant::now();
    let chart = prepare_play_chart_with_verified_bytes(
        library_db,
        chart_id,
        options,
        true,
        verified_bytes,
    )?;
    on_chart(&chart);
    load_prepared_play_chart(
        library_db,
        chart_id,
        chart,
        options,
        normalization_output_gain,
        preload_started_at,
        (on_progress, cancelled),
    )
}

pub(crate) fn prepare_play_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
    prefetch_assets: bool,
) -> Result<PreparedPlayChart> {
    prepare_play_chart_with_verified_bytes(library_db, chart_id, options, prefetch_assets, None)
}

pub(crate) fn prepare_play_chart_with_verified_bytes(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
    prefetch_assets: bool,
    verified_bytes: Option<&[u8]>,
) -> Result<PreparedPlayChart> {
    let chart_length_ms =
        library_db.chart_length_ms_by_id(chart_id)?.unwrap_or_default().max(0) as u64;
    let chart_parse_started_at = Instant::now();
    let imported = load_play_chart_with_verified_bytes(
        library_db,
        chart_id,
        options,
        prefetch_assets,
        verified_bytes,
    )?;
    let opponent_chart = if let Some(opponent) = &options.battle_opponent {
        let mut opponent_options = options.clone();
        opponent_options.session_mode = SessionMode::Normal;
        opponent_options.autoplay = false;
        opponent_options.key_mode_conversion = KeyModeConversionConfig::Off;
        opponent_options.score_save_disabled = true;
        opponent_options.assist = AssistOptionConfig::default();
        opponent_options.assist_runtime = Default::default();
        opponent_options.replay_player = None;
        opponent_options.battle_opponent = None;
        opponent_options.opponent_chart = None;
        opponent_options.arrange = opponent.arrange;
        opponent_options.arrange_2p = opponent.arrange_2p;
        opponent_options.double_option = opponent.double_option;
        opponent_options.arrange_seed = opponent.arrange_seed;
        opponent_options.arrange_seed_2p = opponent.arrange_seed_2p;
        opponent_options.legacy_arrange_seed = opponent.legacy_arrange_seed;
        if let Some(packed) = opponent.packed_seed.and_then(|seed| u64::try_from(seed).ok())
            && let Some(seeds) = RandomOptionSeeds::unpack(
                packed,
                matches!(imported.source_key_mode, KeyMode::K10 | KeyMode::K14),
            )
        {
            opponent_options.arrange_seed = Some(i64::from(seeds.p1.value()));
            opponent_options.arrange_seed_2p = seeds.p2.map(|seed| i64::from(seed.value()));
        }
        opponent_options.lr2_seed = opponent.lr2_seed;
        opponent_options.mirror_lr2_arrangement = false;
        opponent_options.bms_random_choices = opponent.bms_random_choices.clone();
        opponent_options.bms_switch_choices = opponent.bms_switch_choices.clone();
        opponent_options.arrange_pattern = opponent.arrange_pattern.clone();
        opponent_options.reuse_applied_arrangement = false;
        opponent_options.s_random_scheme = opponent.s_random_scheme;
        opponent_options.s_random_scheme_2p = opponent.s_random_scheme_2p;
        opponent_options.h_random_threshold_ms = opponent.h_random_threshold_ms;
        Some(Arc::new(
            load_play_chart_with_verified_bytes(
                library_db,
                chart_id,
                &opponent_options,
                prefetch_assets,
                verified_bytes,
            )?
            .chart,
        ))
    } else {
        None
    };
    let chart_parse_elapsed = chart_parse_started_at.elapsed();
    let skin_attempt = bmz_render::snapshot::SkinAttemptState {
        source_key_mode: Some(imported.source_key_mode),
        effective_key_mode: Some(imported.chart.metadata.key_mode),
        seven_to_six: imported.applied_arrange.seven_to_six(),
        seven_to_eight: imported.applied_arrange.seven_to_eight(),
        seven_to_nine_pattern: if imported.applied_arrange.key_mode_conversion
            == KeyModeConversionConfig::SevenToNine
        {
            imported.applied_arrange.seven_to_nine_pattern.value()
        } else {
            0
        },
        seven_to_nine_type: imported.applied_arrange.seven_to_nine_type.value(),
        source_ln_profile_bits: Some(crate::skin_extension::source_ln_profile_bits(
            imported.source_ln_profile,
        )),
        session_mode_index: Some(crate::skin_extension::session_mode_index(options.session_mode)),
        double_option_index: Some(crate::skin_extension::double_option_index(
            imported.applied_arrange.double_option,
        )),
        hsfix_index: Some(crate::skin_extension::hsfix_index(options.hs_fix)),
        ln_mode_index: Some(crate::skin_extension::long_note_mode_index(
            imported.chart.metadata.long_note_mode,
        )),
        has_bga: Some(imported.chart.metadata.has_bga),
        has_random_sequence: Some(imported.chart.metadata.has_bms_random),
        ..Default::default()
    };
    let mut primary_chart = imported.chart;
    if (options.session_mode.is_battle() || options.battle_opponent.is_some())
        && let Some(opponent) = opponent_chart.as_deref()
    {
        if options.session_mode == SessionMode::GBattle {
            // G-BATTLE presents the same base arrangement on both sides;
            // EXTRA NOTE additions belong only to the player. The opponent remains available below
            // for replay judgement or autoplay fallback.
            let mut primary_display = primary_chart.clone();
            if let Some(first) = imported.extra_note_start_id {
                for notes in &mut primary_display.lane_notes {
                    notes.retain(|note| note.id < first);
                }
            }
            apply_battle_opponent_chart(&mut primary_chart, &primary_display);
        } else {
            apply_battle_opponent_chart(&mut primary_chart, opponent);
        }
    }
    let chart = Arc::new(primary_chart);
    let prepared_chart = PreparedPlayChart {
        render_snapshot_cache: crate::screens::play_snapshot::PlayRenderSnapshotCache::from_chart(
            &chart,
        ),
        chart,
        skin_attempt,
        source_ln_profile: imported.source_ln_profile,
        chart_length_ms,
        applied_arrange: imported.applied_arrange,
        score_key: imported.score_key,
        assist_runtime: imported.assist_runtime,
        score_save_disabled: imported.score_save_disabled,
        opponent_chart,
        archive_resources: imported.archive_resources,
    };
    let sound_counts = sound_preload_counts(&prepared_chart.chart);
    tracing::info!(
        chart_id,
        chart_parse_elapsed_ms = chart_parse_elapsed.as_millis(),
        sound_sources = sound_counts.source_count,
        sound_regions = sound_counts.region_count,
        "play preload parsed and prepared chart"
    );
    Ok(prepared_chart)
}

pub(crate) fn preload_prepared_play_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    prepared_chart: PreparedPlayChart,
    options: &PlaySessionOptions,
    normalization_output_gain: f32,
    preload_started_at: Instant,
    on_progress: impl FnMut(usize, usize),
) -> Result<PreloadedPlaySession> {
    let mut preloaded = load_prepared_play_chart(
        library_db,
        chart_id,
        prepared_chart,
        options,
        normalization_output_gain,
        preload_started_at,
        (on_progress, || false),
    )?;
    prepare_preloaded_play_audio(&mut preloaded, options, || false)?;
    Ok(preloaded)
}

fn load_prepared_play_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    prepared_chart: PreparedPlayChart,
    options: &PlaySessionOptions,
    normalization_output_gain: f32,
    preload_started_at: Instant,
    (on_progress, cancelled): (impl FnMut(usize, usize), impl Fn() -> bool),
) -> Result<PreloadedPlaySession> {
    anyhow::ensure!(!cancelled(), "play preload cancelled");
    let sound_counts = sound_preload_counts(&prepared_chart.chart);
    let audio_load_started_at = Instant::now();
    let (audio, sample_report) = build_audio_engine_for_chart_with_progress(
        &prepared_chart.chart,
        options.sample_rate,
        on_progress,
    )?;
    anyhow::ensure!(!cancelled(), "play preload cancelled");
    let audio_load_elapsed = audio_load_started_at.elapsed();
    tracing::info!(
        chart_id,
        audio_load_elapsed_ms = audio_load_elapsed.as_millis(),
        sound_sources = sound_counts.source_count,
        sound_regions = sound_counts.region_count,
        decoded_sources = audio.samples.source_count(),
        loaded_regions = audio.samples.region_count(),
        "play preload loaded audio"
    );
    let normalization_started_at = Instant::now();
    let chart_normalization_gain = load_or_compute_chart_normalization_gain(
        library_db,
        chart_id,
        &prepared_chart.chart,
        &audio,
        normalization_output_gain,
        (options.session_mode.is_battle() || options.battle_opponent.is_some())
            && matches!(
                (
                    prepared_chart.skin_attempt.source_key_mode,
                    prepared_chart.chart.metadata.key_mode
                ),
                (Some(KeyMode::K5), KeyMode::K10) | (Some(KeyMode::K7), KeyMode::K14)
            ),
        prepared_chart.archive_resources.is_some(),
    )?;
    let normalization_elapsed = normalization_started_at.elapsed();
    tracing::info!(
        chart_id,
        normalization_elapsed_ms = normalization_elapsed.as_millis(),
        raw_preload_elapsed_ms = preload_started_at.elapsed().as_millis(),
        sound_sources = sound_counts.source_count,
        sound_regions = sound_counts.region_count,
        chart_normalization_gain,
        "play preload normalized audio"
    );

    Ok(PreloadedPlaySession {
        chart: prepared_chart.chart,
        skin_attempt: prepared_chart.skin_attempt,
        source_ln_profile: prepared_chart.source_ln_profile,
        chart_length_ms: prepared_chart.chart_length_ms,
        audio,
        sample_report,
        chart_normalization_gain,
        render_snapshot_cache: prepared_chart.render_snapshot_cache,
        applied_arrange: prepared_chart.applied_arrange,
        score_key: prepared_chart.score_key,
        assist_runtime: prepared_chart.assist_runtime,
        score_save_disabled: prepared_chart.score_save_disabled,
        opponent_chart: prepared_chart.opponent_chart,
        archive_resources: prepared_chart.archive_resources,
    })
}

/// Rebuild only the audio side of an already transformed chart.
///
/// Same-arrange quick retry can keep the exact chart/BGA resources, but the
/// sound bank is rebuilt from that chart so every `SoundId` is paired with the
/// asset declared by the retried session.  This intentionally does not carry
/// mixer voices, scheduled sounds, or any other playback state across retries.
pub fn preload_play_session_reloading_audio_with_progress(
    prepared_chart: PreparedPlayChart,
    options: &PlaySessionOptions,
    chart_normalization_gain: f32,
    on_progress: impl FnMut(usize, usize),
) -> Result<PreloadedPlaySession> {
    let mut preloaded = load_play_session_reloading_audio_with_progress(
        prepared_chart,
        options,
        chart_normalization_gain,
        on_progress,
    )?;
    prepare_preloaded_play_audio(&mut preloaded, options, || false)?;
    Ok(preloaded)
}

pub(crate) fn load_play_session_reloading_audio_with_progress(
    prepared_chart: PreparedPlayChart,
    options: &PlaySessionOptions,
    chart_normalization_gain: f32,
    on_progress: impl FnMut(usize, usize),
) -> Result<PreloadedPlaySession> {
    let PreparedPlayChart {
        chart,
        skin_attempt,
        source_ln_profile,
        chart_length_ms,
        render_snapshot_cache,
        applied_arrange,
        score_key,
        assist_runtime,
        score_save_disabled,
        opponent_chart,
        archive_resources,
    } = prepared_chart;
    let sound_counts = sound_preload_counts(&chart);
    let audio_load_started_at = Instant::now();
    let (audio, sample_report) =
        build_audio_engine_for_chart_with_progress(&chart, options.sample_rate, on_progress)?;
    tracing::info!(
        audio_load_elapsed_ms = audio_load_started_at.elapsed().as_millis(),
        sound_sources = sound_counts.source_count,
        sound_regions = sound_counts.region_count,
        decoded_sources = audio.samples.source_count(),
        loaded_regions = audio.samples.region_count(),
        "play quick retry reloaded audio"
    );
    Ok(PreloadedPlaySession {
        chart,
        skin_attempt,
        source_ln_profile,
        chart_length_ms,
        audio,
        sample_report,
        chart_normalization_gain,
        render_snapshot_cache,
        applied_arrange,
        score_key,
        assist_runtime,
        score_save_disabled,
        opponent_chart,
        archive_resources,
    })
}

pub(crate) fn prepare_preloaded_play_audio(
    preloaded: &mut PreloadedPlaySession,
    options: &PlaySessionOptions,
    cancelled: impl Fn() -> bool,
) -> Result<()> {
    anyhow::ensure!(!cancelled(), "play preload cancelled");
    let (mode, rate) = if options.session_mode.is_practice() {
        (bmz_core::freq::FreqAudioMode::Frequency, 100)
    } else {
        (options.freq_audio_mode, options.playback_rate_percent)
    };
    let started = Instant::now();
    preloaded.audio.prepare_chart_audio(&preloaded.chart, mode, rate, cancelled)?;
    tracing::info!(
        audio_prepare_elapsed_ms = started.elapsed().as_millis(),
        "play preload prepared audio"
    );
    Ok(())
}

pub(super) struct TransformedPlayChart {
    pub(super) archive_resources: Option<Arc<bmz_song_resource::SongResourceSet>>,
    pub(super) chart: PlayableChart,
    pub(super) source_ln_profile: ChartLnProfile,
    pub(super) applied_arrange: AppliedArrange,
    pub(super) score_key: ScoreKey,
    pub(super) assist_runtime: bmz_gameplay::session::AssistRuntime,
    pub(super) extra_note_start_id: Option<bmz_core::ids::NoteId>,
    pub(super) score_save_disabled: bool,
    pub(super) source_key_mode: KeyMode,
}

pub fn load_source_chart_for_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    random_seed: Option<u64>,
) -> Result<PlayableChart> {
    load_source_chart_for_chart_with_verified_bytes(library_db, chart_id, random_seed, None)
}

pub(crate) fn load_source_chart_for_chart_with_verified_bytes(
    library_db: &LibraryDatabase,
    chart_id: i64,
    random_seed: Option<u64>,
    verified_bytes: Option<&[u8]>,
) -> Result<PlayableChart> {
    Ok(library_db
        .load_chart_source_bytes_with_verified_bytes(
            chart_id,
            BmsRandomSource::Seed(random_seed),
            verified_bytes,
        )?
        .1
        .chart)
}

/// A chart import for play and, for archive charts, the in-memory entries its assets read.
struct PlayChartImport {
    import: ImportResult,
    legacy_source: LegacySource,
    archive_resources: Option<Arc<bmz_song_resource::SongResourceSet>>,
}

/// The values of a chart before the LR2 re-read, which the score key is made from. The library
/// DB (and so the select screen) keys scores by the chart as the ordinary load reads it.
#[derive(Debug, Clone, Copy)]
pub(super) struct LegacySourceKeys {
    key_mode: KeyMode,
    ln_profile: ChartLnProfile,
}

/// What `apply_legacy_source_timing` did to a chart.
#[derive(Debug, Clone, Copy)]
pub(super) enum LegacySource {
    /// Not LR2: the chart is as the ordinary load reads it.
    NotLegacy,
    /// LR2, but the chart keeps BMZ's clock (a dynamic `#CONDITIONAL`) and was not re-read.
    KeepsBmzClock,
    /// LR2, re-read with OpenLR2's clock, with the values of the chart before the re-read.
    Reread(LegacySourceKeys),
}

/// Re-reads the chart with OpenLR2's clock under LR2. Returns what was done, and the
/// pre-re-read key values when the chart was re-read.
fn apply_legacy_source_timing(
    library_db: &LibraryDatabase,
    source: &crate::storage::library_db::ChartSource,
    import: &mut ImportResult,
    options: &PlaySessionOptions,
) -> Result<LegacySource> {
    if options.rule_mode == RuleMode::Lr2 {
        let keys = (!bmz_chart::import::openlr2::keeps_bmz_clock(&import.chart)).then(|| {
            LegacySourceKeys {
                key_mode: import.chart.metadata.key_mode,
                ln_profile: ChartLnProfile::from_chart(&import.chart),
            }
        });
        let bytes = source.locator()?.read_bytes()?;
        let (_, encoding) = library_db.chart_encoding(&source.chart.sha256)?;
        bmz_chart::import::openlr2::apply_from_bytes(
            &mut import.chart,
            &source.path,
            &bytes,
            &bms_random_source_for_chart(options),
            encoding,
        )?;
        return Ok(keys.map_or(LegacySource::KeepsBmzClock, LegacySource::Reread));
    }
    Ok(LegacySource::NotLegacy)
}

fn load_source_chart_import_for_play(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
    prefetch_assets: bool,
    verified_bytes: Option<&[u8]>,
) -> Result<PlayChartImport> {
    let random = bms_random_source_for_chart(options);
    let mut archive_resources = None;
    let (source, mut import) = if options.read_archive_assets {
        let (source, resolved, mut import) = library_db
            .resolve_chart_source_for_play_with_verified_bytes(
                chart_id,
                random,
                prefetch_assets,
                verified_bytes,
            )?;
        if let Some(resources) = resolved.resources() {
            // Keep DB metadata unchanged, but give this play's metadata assets the virtual
            // paths of the same in-memory archive generation as its sounds and BGA.
            archive_resources = Some(resources.clone());
            for relative in [
                &mut import.chart.metadata.stage_file,
                &mut import.chart.metadata.backbmp_file,
                &mut import.chart.metadata.banner_file,
                &mut import.chart.metadata.preview_file,
            ] {
                if !relative.is_empty() {
                    *relative = resolved.resolve_asset(relative)?.to_string_lossy().into_owned();
                }
            }
        }
        (source, import)
    } else {
        library_db.load_chart_source_with_verified_bytes(chart_id, random, verified_bytes)?
    };
    // The app resolves the copy before preparing skins and starting the worker.
    // If it disappears during preload, abort rather than mix another folder's assets.
    anyhow::ensure!(
        source.chart.chart_id == chart_id,
        "chart source changed during preload; retry to use {}",
        source.path.display()
    );
    let legacy_source = apply_legacy_source_timing(library_db, &source, &mut import, options)?;
    Ok(PlayChartImport { import, legacy_source, archive_resources })
}

#[cfg(test)]
pub(super) fn load_transformed_chart_for_play(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
) -> Result<TransformedPlayChart> {
    load_play_chart_with_verified_bytes(library_db, chart_id, options, true, None)
}

fn load_play_chart_with_verified_bytes(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
    prefetch_assets: bool,
    verified_bytes: Option<&[u8]>,
) -> Result<TransformedPlayChart> {
    let loaded = load_source_chart_import_for_play(
        library_db,
        chart_id,
        options,
        prefetch_assets,
        verified_bytes,
    )?;
    let mut transformed =
        transform_chart_import_with_source(loaded.import, loaded.legacy_source, options)?;
    transformed.archive_resources = loaded.archive_resources;
    Ok(transformed)
}

fn transform_chart_import_with_source(
    import: ImportResult,
    legacy_source: LegacySource,
    options: &PlaySessionOptions,
) -> Result<TransformedPlayChart> {
    let mut import = import;
    let lr2_seed = match bms_random_source_for_chart(options) {
        BmsRandomSource::Lr2Seed(seed) if import.lr2_random_state.is_some() => Some(seed),
        _ => None,
    };
    let lr2_options = resolve_lr2_arrangement(&mut import, options);
    let options = lr2_options.as_ref().unwrap_or(options);
    if import.chart.metadata.conditional.is_some()
        && let Some(replay) = &options.replay_player
    {
        let diagnostic = if replay.branch_decisions.is_none() {
            Some(
                "分岐記録のない旧Replayです。DEFAULTで参考再生しますが、元の結果は検証できません。",
            )
        } else if replay.kaleid.as_ref().is_none_or(|evidence| {
            evidence.provenance.version != bmz_chart::kaleid::INTERPRETATION_VERSION
        }) {
            Some("ReplayのKaleid仕様情報が不足または異なります。記録された枝を参考再生します。")
        } else {
            None
        };
        if let Some(message) = diagnostic {
            import.chart.metadata.kaleid.diagnostics.push(message.into());
            import.warnings.push(bmz_chart::import::error::ImportWarning::ParserDiagnostic {
                code: "UnverifiedConditionalReplay".into(),
                message: message.into(),
            });
        }
    }
    if options.session_mode.is_practice() {
        // Practice uses the initial DEFAULT chart, including a mid-song start.
        import.chart.metadata.conditional = None;
    }
    if let (Some(program), Some(decisions)) = (
        &import.chart.metadata.conditional,
        options.replay_player.as_ref().and_then(|p| p.branch_decisions.as_ref()),
    ) {
        let mut seen = std::collections::HashSet::new();
        for decision in decisions {
            if !seen.insert(decision.block)
                || program
                    .blocks
                    .get(decision.block)
                    .is_none_or(|b| decision.branch > b.conditions.len())
            {
                bail!("リプレイの分岐記録が譜面と一致しません");
            }
        }
        if seen.len() != program.blocks.len() {
            let message = "Replayの分岐記録が一部欠落しています。欠落枝はDEFAULTで参考再生します。";
            import.chart.metadata.kaleid.diagnostics.push(message.into());
            import.warnings.push(bmz_chart::import::error::ImportWarning::ParserDiagnostic {
                code: "UnverifiedConditionalReplay".into(),
                message: message.into(),
            });
        }
    }
    let mut result = transform_chart_for_play(import, options, true, legacy_source);
    result.applied_arrange.lr2_seed = lr2_seed;
    // An explicit LR2-derived pattern that could not be converted overrides all side seeds.
    if lr2_seed.is_some() && options.arrange_pattern.is_some() {
        result.applied_arrange.seed = None;
        result.applied_arrange.seed_2p = None;
    }
    if let Some(program) = result.chart.metadata.conditional.take() {
        let mut program = (*program).clone();
        let mut branch_options = options.clone();
        branch_options.arrange_seed = result.applied_arrange.seed;
        branch_options.arrange_seed_2p = result.applied_arrange.seed_2p;
        program.transform = Some(Arc::new(move |chart| {
            let import = ImportResult {
                chart: chart.clone(),
                warnings: Vec::new(),
                bms_random_choices: Vec::new(),
                bms_switch_choices: Vec::new(),
                lr2_random_state: None,
            };
            *chart =
                transform_chart_for_play(import, &branch_options, false, LegacySource::NotLegacy)
                    .chart;
        }));
        result.chart.metadata.conditional = Some(Arc::new(program));
    }
    Ok(result)
}

/// Resolves the LR2 lanes after the chart's `#RANDOM`, then applies those lanes through the
/// ordinary beatoraja option seeds. The LR2 seed remains available for branch resolution.
fn resolve_lr2_arrangement(
    import: &mut ImportResult,
    options: &PlaySessionOptions,
) -> Option<PlaySessionOptions> {
    if options.reuse_applied_arrangement {
        return None;
    }
    // A layout chosen in the Random Trainer wins over LR2's lane draw, as in
    // the other rule modes. The LR2 seed still decides `#RANDOM`, and the
    // applied layout is saved with the replay.
    if options.random_trainer_seed.is_some() && options.arrange_pattern.is_none() {
        return None;
    }
    let mut rng = import.lr2_random_state.take()?;
    let key_mode = import.chart.metadata.key_mode;
    let battle_option = options.double_option.normalize_for_key_mode(key_mode).is_battle();
    let battle_presentation = (options.session_mode.is_battle()
        || options.battle_opponent.is_some())
        && matches!(key_mode, KeyMode::K5 | KeyMode::K7);
    let converted = !battle_presentation && options.key_mode_conversion.applies_to(key_mode);
    if battle_option || converted {
        return None;
    }

    let mut resolved = options.clone();
    if resolved.arrange_pattern.is_none() {
        resolved.arrange_pattern =
            lr2_random_arrange_pattern(&mut rng, key_mode, options.arrange, options.arrange_2p);
        let draws_lanes = options.arrange == ArrangeOption::Random
            || (matches!(key_mode, KeyMode::K10 | KeyMode::K14)
                && options.arrange_2p == ArrangeOption::Random);
        if resolved.arrange_pattern.is_none() && draws_lanes {
            tracing::warn!(
                ?key_mode,
                "cannot reproduce LR2 RANDOM lanes here; using BMZ arrangement"
            );
        }
    }
    if let Some(pattern) = resolved.arrange_pattern.as_deref() {
        let Some((seed, seed_2p)) = super::arrange_mirror::seeds_for_lane_pattern(
            key_mode,
            resolved.arrange,
            resolved.arrange_2p,
            pattern,
        ) else {
            tracing::warn!(?key_mode, "no compatible seeds for the recorded LR2 lane pattern");
            return Some(resolved);
        };
        resolved.arrange_seed = seed.or(resolved.arrange_seed);
        resolved.arrange_seed_2p = seed_2p.or(resolved.arrange_seed_2p);
        resolved.legacy_arrange_seed = false;
        resolved.random_trainer_seed = None;
        resolved.arrange_pattern = None;
    }
    if resolved.mirror_lr2_arrangement
        && let Some(mirrored) = mirror_copied_arrangement(
            key_mode,
            &CopiedArrangement {
                arrange: resolved.arrange,
                arrange_2p: resolved.arrange_2p,
                double_option: resolved.double_option,
                seed: resolved.arrange_seed,
                seed_2p: resolved.arrange_seed_2p,
                legacy_seed: resolved.legacy_arrange_seed,
                pattern: None,
            },
        )
    {
        resolved.arrange = mirrored.arrange;
        resolved.arrange_2p = mirrored.arrange_2p;
        resolved.arrange_seed = mirrored.seed;
        resolved.arrange_seed_2p = mirrored.seed_2p;
        resolved.legacy_arrange_seed = false;
    }
    Some(resolved)
}

/// Takes the invisible notes off every lane, to keep them where they are written while a placement
/// option moves the other notes.
fn take_invisible_notes(chart: &mut PlayableChart) -> Vec<Vec<NoteEvent>> {
    chart
        .lane_notes
        .iter_mut()
        .map(|notes| {
            let (invisible, kept) = std::mem::take(notes)
                .into_iter()
                .partition(|note| note.kind == NoteKind::Invisible);
            *notes = kept;
            invisible
        })
        .collect()
}

/// Puts the invisible notes of [`take_invisible_notes`] back on their lanes, after the notes of the
/// same lane that are not later than them.
fn restore_invisible_notes(chart: &mut PlayableChart, taken: Vec<Vec<NoteEvent>>) {
    for (notes, invisible) in chart.lane_notes.iter_mut().zip(taken) {
        for note in invisible {
            let at = notes.iter().position(|other| other.time > note.time).unwrap_or(notes.len());
            notes.insert(at, note);
        }
    }
}

fn transform_chart_for_play(
    import: ImportResult,
    options: &PlaySessionOptions,
    add_margin: bool,
    legacy_source: LegacySource,
) -> TransformedPlayChart {
    let mut chart = import.chart;
    // The score key and the LN policy come from the chart before the LR2 re-read.
    let source_ln_profile = match legacy_source {
        LegacySource::Reread(keys) => keys.ln_profile,
        _ => ChartLnProfile::from_chart(&chart),
    };
    // beatoraja BMSModelUtils.setStartNoteTime(model, 1000) 相当。
    // LN / arrange より前に適用し、practice 切出しもシフト後時刻を使う。
    // LR2's re-read of a BMS chart has OpenLR2's clock and no margin.
    if add_margin
        && !(matches!(legacy_source, LegacySource::Reread(_))
            && chart.metadata.source_format == bmz_chart::model::ChartSourceFormat::Bms)
    {
        apply_start_note_margin(&mut chart);
    }
    let conditional_audio = (chart.metadata.conditional.is_some()
        || chart.metadata.conditional_revision != 0)
        .then(|| bmz_chart::conditional::ConditionalAudioKeys::capture(&chart));
    let source_key_mode = chart.metadata.key_mode;
    let battle_presentation = (options.session_mode.is_battle()
        || options.battle_opponent.is_some())
        && matches!(source_key_mode, KeyMode::K5 | KeyMode::K7);
    let battle_option =
        matches!(options.double_option, DoubleOption::Battle | DoubleOption::BattleAutoScratch);
    let requested_conversion = if battle_presentation || battle_option {
        KeyModeConversionConfig::Off
    } else {
        options.key_mode_conversion
    };
    let key_mode_conversion = if requested_conversion.applies_to(source_key_mode) {
        requested_conversion
    } else {
        KeyModeConversionConfig::Off
    };
    let seven_to_six = key_mode_conversion == KeyModeConversionConfig::SevenToSix;
    let seven_to_eight = key_mode_conversion == KeyModeConversionConfig::SevenToEight;
    let seven_to_nine = key_mode_conversion == KeyModeConversionConfig::SevenToNine;
    let sp_to_dp = key_mode_conversion == KeyModeConversionConfig::SpToDp;
    // SessionMode のbattle、または明示したbattle targetは表示用に2P側を作るが、
    // 通常のBATTLE譜面オプションとは異なり、1P側のスコアキーと保存可否を維持する。
    let mut applied_double_option =
        if key_mode_conversion != KeyModeConversionConfig::Off || battle_presentation {
            DoubleOption::Off
        } else {
            options.double_option.normalize_for_key_mode(source_key_mode)
        };
    // AUTO SCRATCH 併用の BATTLE は BATTLE AS として専用 bucket へ保存する
    // (LR2 も D-BATTLE 中の AUTO SCRATCH はイージー扱いにしない)。
    if options.assist.auto_scratch && options.replay_player.is_none() {
        applied_double_option = applied_double_option.with_auto_scratch(true);
    }
    // The key's DOUBLE option is worked out from the key mode before the LR2 re-read, as the select
    // screen does. A result is not saved when the option applied to the chart is in another bucket.
    let key_double_option = match legacy_source {
        LegacySource::Reread(keys) if keys.key_mode != source_key_mode => {
            let mode = keys.key_mode;
            let battle_presentation = (options.session_mode.is_battle()
                || options.battle_opponent.is_some())
                && matches!(mode, KeyMode::K5 | KeyMode::K7);
            let conversion = if !battle_presentation
                && !battle_option
                && options.key_mode_conversion.applies_to(mode)
            {
                options.key_mode_conversion
            } else {
                KeyModeConversionConfig::Off
            };
            let mut double_option =
                if conversion != KeyModeConversionConfig::Off || battle_presentation {
                    DoubleOption::Off
                } else {
                    options.double_option.normalize_for_key_mode(mode)
                };
            if options.assist.auto_scratch && options.replay_player.is_none() {
                double_option = double_option.with_auto_scratch(true);
            }
            double_option
        }
        _ => applied_double_option,
    };
    let key_bucket_differs =
        key_double_option.score_bucket() != applied_double_option.score_bucket();
    let ln_policy = course_score_ln_policy(
        options.ln_policy_setting,
        options.ln_mode_override,
        source_ln_profile,
    );
    let score_key = ScoreKey::with_options(
        chart.identity.file_sha256,
        ln_policy,
        key_double_option.score_bucket(),
        options.rule_mode,
    );
    apply_score_ln_policy_to_chart(ln_policy, &mut chart);
    if applied_double_option == DoubleOption::BattleAutoScratch {
        chart.metadata.source_note_counts = Some(crate::ir::payload::chart_note_counts(&chart));
    }
    let mut assist_runtime = crate::assist::apply_chart_assists(
        &mut chart,
        options.assist,
        options.arrange_seed.unwrap_or(0),
    );
    let arrange = if seven_to_six || seven_to_eight {
        normalize_arrange_for_scratchless_conversion(options.arrange)
    } else {
        options.arrange
    };
    let arrange_seed = effective_arrange_seed(
        source_key_mode,
        arrange,
        options.arrange_seed,
        options.random_trainer_seed,
        options.arrange_pattern.as_deref(),
    )
    .or_else(|| (seven_to_six || seven_to_eight).then(generate_arrange_seed));
    if seven_to_six {
        apply_seven_to_six(
            &mut chart,
            arrange_seed.expect("7K to 6K seed"),
            options.legacy_arrange_seed,
            options.h_random_threshold_ms.unwrap_or(DEFAULT_H_RANDOM_THRESHOLD_MS),
        );
    } else if seven_to_eight {
        apply_seven_to_eight(
            &mut chart,
            arrange_seed.expect("7K to 8K seed"),
            options.legacy_arrange_seed,
            options.h_random_threshold_ms.unwrap_or(DEFAULT_H_RANDOM_THRESHOLD_MS),
        );
    } else if sp_to_dp {
        apply_sp_to_dp(&mut chart);
    }
    // DP BATTLE is one SP chart played twice. Select BGM additions once before
    // cloning, then let the existing independent side arrangements act on both.
    let extra_before_battle = applied_double_option.is_battle();
    let mut extra_note_start_id = if extra_before_battle {
        crate::assist::apply_extra_note_assist(
            &mut chart,
            options.assist,
            &mut assist_runtime,
            false,
        )
    } else {
        None
    };
    // OpenLR2's placement moves only the notes, LNs and mines: an invisible note stays on the lane
    // it is written on, where it sets the lane's last keysound.
    let kept_invisible =
        (options.rule_mode == RuleMode::Lr2).then(|| take_invisible_notes(&mut chart));
    apply_double_option(&mut chart, applied_double_option);
    let duplicate_primary_for_battle = key_mode_conversion == KeyModeConversionConfig::Off
        && battle_presentation
        && options.battle_opponent.is_none();
    let second_arrange = if matches!(
        key_mode_conversion,
        KeyModeConversionConfig::SevenToNine
            | KeyModeConversionConfig::SevenToSix
            | KeyModeConversionConfig::SevenToEight
    ) {
        ArrangeOption::Normal
    } else {
        options.arrange_2p
    };
    let mut applied_arrange = apply_arrange_pair(
        &mut chart,
        arrange,
        second_arrange,
        arrange_seed,
        options.arrange_seed_2p,
        options.legacy_arrange_seed,
        options.s_random_scheme,
        options.s_random_scheme_2p,
        options.h_random_threshold_ms,
        options.arrange_pattern.as_deref(),
    );
    applied_arrange.source_key_mode = Some(source_key_mode);
    if let Some(taken) = kept_invisible {
        restore_invisible_notes(&mut chart, taken);
    }
    if duplicate_primary_for_battle {
        // Arrange the 1P chart first, then clone that resolved placement to
        // 2P. Applying arrange_2p independently made G-BATTLE's opponent fall
        // in NORMAL while the player used RANDOM/MIRROR.
        apply_battle_double_option(&mut chart);
        applied_arrange.arrange_2p = applied_arrange.arrange;
        applied_arrange.seed_2p = applied_arrange.seed;
        applied_arrange.s_random_scheme_2p = Some(applied_arrange.s_random_scheme);
    }
    crate::assist::merge_arrange_assist_level(
        &mut assist_runtime,
        applied_arrange.arrange,
        applied_arrange.arrange_2p,
    );
    if seven_to_nine {
        apply_seven_to_nine(
            &mut chart,
            options.seven_to_nine_pattern,
            options.seven_to_nine_type,
            options.h_random_threshold_ms.unwrap_or(DEFAULT_H_RANDOM_THRESHOLD_MS),
        );
    }
    if !extra_before_battle {
        extra_note_start_id = crate::assist::apply_extra_note_assist(
            &mut chart,
            options.assist,
            &mut assist_runtime,
            battle_presentation,
        );
    }
    // LR2oraja Endless Dream と同じく全譜面オプションの後で判定し、配置で
    // スクラッチへ移ったノーツも自動演奏の対象として数える。
    let auto_scratch_lanes =
        auto_scratch_chart_lanes(options, applied_double_option, battle_presentation);
    if !applied_double_option.is_battle() && !auto_scratch_lanes.is_empty() {
        crate::assist::merge_auto_scratch_assist_level(
            &mut assist_runtime,
            &chart,
            auto_scratch_lanes,
        );
    }
    applied_arrange.double_option = applied_double_option;
    applied_arrange.bms_random_choices = import.bms_random_choices;
    applied_arrange.bms_switch_choices = import.bms_switch_choices;
    applied_arrange.key_mode_conversion = key_mode_conversion;
    applied_arrange.seven_to_nine_pattern = options.seven_to_nine_pattern;
    applied_arrange.seven_to_nine_type = options.seven_to_nine_type;
    applied_arrange.seven_to_nine_rule_mode = options.seven_to_nine_rule_mode;
    applied_arrange.freq_semitones = options.freq_semitones;
    applied_arrange.freq_audio_mode = options.freq_audio_mode;
    let conversion_persistence_disabled = applied_arrange.score_persistence_disabled();
    chart.metadata.kaleid.effective = bmz_chart::kaleid::features_for_chart(&chart);
    // Kaleidの実効機能は譜面の内容で決め、自動演奏用のダミー化を含めない。
    crate::assist::move_auto_scratch_notes_to_background(&mut chart, auto_scratch_lanes);
    if let Some(keys) = conditional_audio {
        keys.apply(&mut chart);
    }

    TransformedPlayChart {
        archive_resources: None,
        chart,
        source_ln_profile,
        applied_arrange,
        score_key,
        assist_runtime,
        extra_note_start_id,
        score_save_disabled: options.score_save_disabled
            || conversion_persistence_disabled
            || key_bucket_differs
            || crate::cli::latency_validation_enabled(),
        source_key_mode,
    }
}

/// 譜面上で自動演奏にするスクラッチレーン。
///
/// BATTLE ASはリプレイ再生でも両側を自動演奏する。単体のAUTO SCRATCHは、リプレイの
/// キーログと食い違うため再生では掛けない。G-BATTLEの2P側は相手の表示用なので含めない。
pub(super) fn auto_scratch_chart_lanes(
    options: &PlaySessionOptions,
    applied_double_option: DoubleOption,
    battle_presentation: bool,
) -> &'static [Lane] {
    if applied_double_option == DoubleOption::BattleAutoScratch {
        &[Lane::Scratch, Lane::Scratch2]
    } else if options.assist.auto_scratch && options.replay_player.is_none() {
        if battle_presentation { &[Lane::Scratch] } else { &[Lane::Scratch, Lane::Scratch2] }
    } else {
        &[]
    }
}

pub(super) fn effective_arrange_seed(
    key_mode: KeyMode,
    arrange: ArrangeOption,
    arrange_seed: Option<i64>,
    random_trainer_seed: Option<i64>,
    recorded_pattern: Option<&[u8]>,
) -> Option<i64> {
    if key_mode == KeyMode::K7 && arrange == ArrangeOption::Random && recorded_pattern.is_none() {
        random_trainer_seed.or(arrange_seed)
    } else {
        arrange_seed
    }
}

pub fn scored_note_count_for_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
) -> Result<u32> {
    Ok(scored_chart_metrics_for_chart(library_db, chart_id, options)?.total_notes)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScoredChartMetrics {
    pub total_notes: u32,
    pub ln_mode: Option<LongNoteMode>,
    pub source_ln_profile: ChartLnProfile,
    pub kaleid: bmz_chart::kaleid::KaleidProvenance,
}

pub fn scored_chart_metrics_from_prepared(prepared: &PreparedPlayChart) -> ScoredChartMetrics {
    ScoredChartMetrics {
        total_notes: scored_note_count(&prepared.chart),
        ln_mode: played_ln_mode(prepared.source_ln_profile, prepared.score_key.ln_policy),
        source_ln_profile: prepared.source_ln_profile,
        kaleid: prepared.chart.metadata.kaleid.clone(),
    }
}

pub fn scored_chart_metrics_for_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
) -> Result<ScoredChartMetrics> {
    let (source, mut import) =
        library_db.load_chart_source_bytes(chart_id, bms_random_source_for_chart(options))?;
    anyhow::ensure!(
        source.chart.chart_id == chart_id,
        "chart source changed during metrics load; retry to use {}",
        source.path.display()
    );
    let legacy_source = apply_legacy_source_timing(library_db, &source, &mut import, options)?;
    let imported = transform_chart_import_with_source(import, legacy_source, options)?;
    Ok(ScoredChartMetrics {
        total_notes: scored_note_count(&imported.chart),
        ln_mode: played_ln_mode(imported.source_ln_profile, imported.score_key.ln_policy),
        source_ln_profile: imported.source_ln_profile,
        kaleid: imported.chart.metadata.kaleid.clone(),
    })
}

pub fn build_practice_prepared_from_preloaded(
    preloaded: PreloadedPlaySession,
    profile: &ProfileConfig,
    property: &PracticeProperty,
    mut options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
) -> PreparedPlaySession {
    let mut chart = (*preloaded.chart).clone();
    apply_practice_property(&mut chart, property);
    let double_option = if property.dp_flip { DoubleOption::Flip } else { DoubleOption::Off };
    let kept_invisible =
        (options.rule_mode == RuleMode::Lr2).then(|| take_invisible_notes(&mut chart));
    apply_double_option(&mut chart, double_option);
    let mut applied_arrange = apply_arrange_pair(
        &mut chart,
        property.arrange,
        property.arrange_2p,
        None,
        None,
        false,
        options.s_random_scheme,
        options.s_random_scheme_2p,
        options.h_random_threshold_ms,
        None,
    );
    if let Some(taken) = kept_invisible {
        restore_invisible_notes(&mut chart, taken);
    }
    applied_arrange.double_option = double_option;
    applied_arrange.key_mode_conversion = preloaded.applied_arrange.key_mode_conversion;
    applied_arrange.seven_to_nine_pattern = preloaded.applied_arrange.seven_to_nine_pattern;
    applied_arrange.seven_to_nine_type = preloaded.applied_arrange.seven_to_nine_type;
    applied_arrange.seven_to_nine_rule_mode = preloaded.applied_arrange.seven_to_nine_rule_mode;
    applied_arrange.freq_audio_mode = options.freq_audio_mode;
    options.session_mode = SessionMode::Practice;
    let mut assist_runtime = preloaded.assist_runtime;
    crate::assist::merge_arrange_assist_level(
        &mut assist_runtime,
        applied_arrange.arrange,
        applied_arrange.arrange_2p,
    );
    options.assist_runtime = assist_runtime;
    options.autoplay = false;
    options.replay_player = None;
    let (practice_gauge, gauge_auto_shift, bottom_shiftable_gauge) =
        practice_gauge_runtime_options(profile, property.gauge, &options);
    options.gauge_override = Some(practice_gauge);
    options.gauge_property = property.gauge_category_override(profile.play.rule_mode);
    options.gauge_auto_shift = gauge_auto_shift;
    options.bottom_shiftable_gauge = bottom_shiftable_gauge;
    options.arrange = property.arrange;
    options.arrange_2p = property.arrange_2p;
    options.double_option = double_option;
    options.playback_rate_percent = property.playback_rate_percent;
    let practice_mode = options.session_mode.is_practice();
    options.score_save_disabled |= preloaded.score_save_disabled;
    let score_save_disabled = options.score_save_disabled;
    let playback_rate_percent = options.playback_rate_percent;
    let mut session =
        build_game_session_with_input_backend(Arc::new(chart), profile, options, input_backend);
    session.audio_mix.chart_normalization_gain = preloaded.chart_normalization_gain;
    // A start value shared with another rule is above some maximums here. Each gauge,
    // including the other GAS members, limits it to its own maximum.
    apply_practice_start_gauge(&mut session.gauge, property.start_gauge);
    let mut render_snapshot_cache =
        crate::screens::play_snapshot::PlayRenderSnapshotCache::from_chart(&session.chart);
    render_snapshot_cache.skin_chart = Arc::clone(&preloaded.render_snapshot_cache.skin_chart);
    session.practice_source_hidden_notes = Some(Arc::new(
        preloaded
            .chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|note| note.kind == NoteKind::Invisible)
            .map(|note| note.id)
            .collect(),
    ));
    let mut skin_attempt = preloaded.skin_attempt;
    skin_attempt.session_mode_index =
        Some(crate::skin_extension::session_mode_index(SessionMode::Practice));
    skin_attempt.effective_key_mode = Some(session.primary_key_mode);
    skin_attempt.double_option_index =
        Some(crate::skin_extension::double_option_index(applied_arrange.double_option));
    skin_attempt.hsfix_index = usize::try_from(session.hsfix_index).ok();
    skin_attempt.gauge_auto_shift_index =
        Some(crate::skin_extension::gauge_auto_shift_index(session.gauge.auto_shift_mode));
    skin_attempt.bottom_shiftable_gauge_index = Some(
        crate::skin_extension::bottom_shiftable_gauge_index(session.gauge.bottom_shiftable_gauge),
    );
    skin_attempt.judge_algorithm_index =
        Some(crate::skin_extension::judge_algorithm_index(session.judge.core.algorithm));
    skin_attempt.ln_mode_index =
        Some(crate::skin_extension::long_note_mode_index(session.chart.metadata.long_note_mode));
    PreparedPlaySession {
        session,
        seek_options: None,
        skin_attempt,
        source_ln_profile: preloaded.source_ln_profile,
        chart_length_ms: preloaded.chart_length_ms,
        audio: preloaded.audio,
        sample_report: preloaded.sample_report,
        render_snapshot_cache,
        applied_arrange,
        score_key: preloaded.score_key,
        target_option: TargetOption::None,
        resolved_target: None,
        practice_mode,
        score_save_disabled,
        playback_rate_percent,
        archive_resources: preloaded.archive_resources,
    }
}

/// beatoraja は Practice のゲージ種類とプロファイルの GAUGE AUTO SHIFT を
/// 独立して扱う。SELECT TO UNDER の上限だけはプロファイル側の選択ゲージになる。
pub(super) fn practice_gauge_runtime_options(
    profile: &ProfileConfig,
    practice_gauge: PracticeGaugeType,
    options: &PlaySessionOptions,
) -> (GaugeType, GaugeAutoShiftMode, GaugeType) {
    let select_gauge =
        options.gauge_override.unwrap_or_else(|| gauge_type_from_config(profile.play.gauge));
    let profile_auto_shift = if options.gauge_override.is_some() {
        options.gauge_auto_shift
    } else {
        gauge_auto_shift_from_config(profile.play.gauge, profile.play.gauge_auto_shift)
    };
    let bottom_shiftable_gauge = if options.gauge_override.is_some() {
        options.bottom_shiftable_gauge
    } else {
        bottom_shiftable_gauge_from_config(profile.play.bottom_shiftable_gauge)
    };
    // 旧BMZのPractice設定にだけ存在する AutoShift は従来通りBEST CLEARへ移行する。
    let auto_shift = if practice_gauge == PracticeGaugeType::AutoShift
        && profile_auto_shift == GaugeAutoShiftMode::Off
    {
        GaugeAutoShiftMode::BestClear
    } else {
        profile_auto_shift
    };
    let selected = if auto_shift == GaugeAutoShiftMode::SelectToUnder {
        select_gauge
    } else {
        practice_gauge.gauge_type()
    };
    (selected, auto_shift, bottom_shiftable_gauge)
}

pub fn build_prepared_play_session_from_preloaded(
    preloaded: PreloadedPlaySession,
    profile: &ProfileConfig,
    mut options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
) -> PreparedPlaySession {
    options.score_save_disabled |= preloaded.score_save_disabled;
    options.double_option = preloaded.applied_arrange.double_option;
    options.assist_runtime = preloaded.assist_runtime;
    let target_option = options.target;
    let resolved_target = options.resolved_target.clone();
    let practice_mode = options.session_mode.is_practice();
    let score_save_disabled = options.score_save_disabled;
    let playback_rate_percent = options.playback_rate_percent;
    // A cached retry chart keeps its arrangement but plays at this start's FREQ.
    let mut applied_arrange = preloaded.applied_arrange;
    applied_arrange.freq_semitones = options.freq_semitones;
    applied_arrange.freq_audio_mode = options.freq_audio_mode;
    options.opponent_chart = preloaded.opponent_chart;
    let replay = options.replay_player.is_some();
    let seek_options = (!options.session_mode.is_practice()
        && ((options.viewer_replay_seek && replay)
            || (profile.play.playback_seek_controls
                && (replay
                    || options.autoplay
                    || profile.play.auto_play
                    || options.session_mode.primary_autoplay()))))
    .then(|| Box::new(options.clone()));
    let session =
        build_game_session_with_input_backend(preloaded.chart, profile, options, input_backend);
    let mut session = session;
    session.audio_mix.chart_normalization_gain = preloaded.chart_normalization_gain;
    let mut skin_attempt = preloaded.skin_attempt;
    skin_attempt.effective_key_mode = Some(session.primary_key_mode);
    skin_attempt.hsfix_index = usize::try_from(session.hsfix_index).ok();
    skin_attempt.gauge_auto_shift_index =
        Some(crate::skin_extension::gauge_auto_shift_index(session.gauge.auto_shift_mode));
    skin_attempt.bottom_shiftable_gauge_index = Some(
        crate::skin_extension::bottom_shiftable_gauge_index(session.gauge.bottom_shiftable_gauge),
    );
    skin_attempt.judge_algorithm_index =
        Some(crate::skin_extension::judge_algorithm_index(session.judge.core.algorithm));
    skin_attempt.ln_mode_index =
        Some(crate::skin_extension::long_note_mode_index(session.chart.metadata.long_note_mode));
    PreparedPlaySession {
        session,
        seek_options,
        skin_attempt,
        source_ln_profile: preloaded.source_ln_profile,
        chart_length_ms: preloaded.chart_length_ms,
        audio: preloaded.audio,
        sample_report: preloaded.sample_report,
        render_snapshot_cache: preloaded.render_snapshot_cache,
        applied_arrange,
        score_key: preloaded.score_key,
        target_option,
        resolved_target,
        practice_mode,
        score_save_disabled,
        playback_rate_percent,
        archive_resources: preloaded.archive_resources,
    }
}

pub(super) fn load_or_compute_chart_normalization_gain(
    library_db: &LibraryDatabase,
    chart_id: i64,
    chart: &PlayableChart,
    audio: &AudioEngine,
    normalization_output_gain: f32,
    battle_presentation: bool,
    archive_source: bool,
) -> Result<f32> {
    // Archive media can change without changing the chart hash. The legacy DB
    // analysis has no resource generation, so only reuse it for native charts.
    if !archive_source
        && let Some(analysis) = library_db.chart_normalization_analysis_by_chart_id(chart_id)?
    {
        return Ok(play_normalization_gain_for_analysis_with_output_gain(
            LoudnessAnalysis {
                loudness_lufs: analysis.loudness_lufs,
                short_term_lufs: analysis.short_term_lufs,
                peak_abs: analysis.sample_peak,
            },
            normalization_output_gain,
        ));
    }

    // Playback mutes display-only opponent lanes. Analyze the same audible
    // chart, while preserving genuine DP/BATTLE option notes and all BGM.
    let mut audible_chart;
    let chart = if battle_presentation {
        audible_chart = chart.clone();
        let excluded = second_player_lane_mask();
        for (index, notes) in audible_chart.lane_notes.iter_mut().enumerate() {
            if excluded[index] {
                notes.clear();
            }
        }
        &audible_chart
    } else {
        chart
    };
    let Some(analysis) = analyze_chart_loudness(chart, &audio.samples, audio.output_sample_rate())
    else {
        tracing::warn!(chart_id, "failed to analyze chart loudness; using unity gain");
        return Ok(1.0);
    };
    let stored = ChartNormalizationAnalysis {
        loudness_lufs: analysis.loudness_lufs,
        short_term_lufs: analysis.short_term_lufs,
        sample_peak: analysis.peak_abs,
    };
    if !archive_source {
        library_db.write_chart_normalization_analysis(chart_id, stored)?;
    }
    let play_gain =
        play_normalization_gain_for_analysis_with_output_gain(analysis, normalization_output_gain);
    tracing::info!(
        chart_id,
        loudness_lufs = stored.loudness_lufs,
        short_term_lufs = stored.short_term_lufs,
        sample_peak = stored.sample_peak,
        chart_normalization_gain = play_gain,
        persisted = !archive_source,
        "computed chart volume normalization analysis"
    );
    Ok(play_gain)
}

#[cfg(test)]
mod legacy_reread_tests {
    //! L16 / L17 and K1〜K5: the chart as the play loader reads it under LR2 (re-read with
    //! OpenLR2's clock) and its score key, against the key the select screen makes from the
    //! library DB (`score_ln_policy` of the chart's pre-re-read LN profile).
    use super::*;
    use crate::ln_policy::{LnPolicySetting, LnScorePolicy, score_ln_policy};
    use crate::select_options::DoubleOptionScoreBucket;
    use crate::storage::library_db::ChartListItem;
    use bmz_core::judge::Judge;

    /// The chart as the play loader reads it. The chart is imported into a library DB and read
    /// back with `load_chart_source_bytes`, then the production `apply_legacy_source_timing`
    /// (LR2 re-read) and `transform_chart_import_with_source` run on it.
    fn read(text: &str, options: &PlaySessionOptions) -> TransformedPlayChart {
        use crate::storage::import::import_chart_file;
        use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.bms");
        std::fs::write(&path, text).unwrap();
        let mut library = LibraryDatabase::open(std::path::Path::new(":memory:")).unwrap();
        run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let chart_id = import_chart_file(&mut library, &path, None, None, 0).unwrap().chart_id;
        let (source, mut import) = library
            .load_chart_source_bytes(chart_id, bms_random_source_for_chart(options))
            .unwrap();
        let legacy_source =
            apply_legacy_source_timing(&library, &source, &mut import, options).unwrap();
        transform_chart_import_with_source(import, legacy_source, options).unwrap()
    }

    /// The library DB row of `text`, as the select screen reads it (`chart.mode`, `chart.ln_profile`).
    fn library_chart(text: &str) -> ChartListItem {
        use crate::storage::import::import_chart_file;
        use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.bms");
        std::fs::write(&path, text).unwrap();
        let mut library = LibraryDatabase::open(std::path::Path::new(":memory:")).unwrap();
        run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let chart_id = import_chart_file(&mut library, &path, None, None, 0).unwrap().chart_id;
        library.list_charts_by_ids(&[chart_id]).unwrap().pop().expect("imported chart row")
    }

    /// The key the select screen makes for the chart row: the LN policy of the row's
    /// `ln_profile`, the selected double option normalized for the row's key mode, and the rule
    /// (the expression of `select_support::snapshot` and `select_flow::navigation`).
    fn select_key(text: &str, options: &PlaySessionOptions) -> ScoreKey {
        let chart = library_chart(text);
        let key_mode = KeyMode::from_str_opt(&chart.mode).unwrap_or_default();
        ScoreKey::with_options(
            chart.sha256,
            score_ln_policy(options.ln_policy_setting, chart.ln_profile),
            options.double_option.normalize_for_key_mode(key_mode).score_bucket(),
            options.rule_mode,
        )
    }

    fn legacy(setting: LnPolicySetting, double_option: DoubleOption) -> PlaySessionOptions {
        PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            ln_policy_setting: setting,
            double_option,
            ..Default::default()
        }
    }

    /// A 7-key chart with a beginning-of-measure note at each key, and a data line with no notes
    /// in channel 21 (LR2 counts it as 14 keys).
    const K1_TEXT: &str =
        "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00115:01\n#00118:01\n#00119:01\n#00121:00\n";

    /// K1: a 7-key chart with `#00121:00` added: the keys match, and under BATTLE the score is not saved.
    #[test]
    fn k1_a_14_key_scan_keeps_the_key_and_disables_battle_scores() {
        let options = legacy(LnPolicySetting::AutoLn, DoubleOption::Battle);
        let read = read(K1_TEXT, &options);
        assert_eq!(read.score_key, select_key(K1_TEXT, &options));
        assert_eq!(read.chart.metadata.key_mode, KeyMode::K14);
        assert!(read.score_save_disabled);
    }

    /// K2: `#8K`, `#6K` and `#4K` charts: the keys match, the division is ordinary, and under
    /// BATTLE the score is not saved.
    #[test]
    fn k2_key_mode_conversions_keep_the_key_and_disable_battle_scores() {
        for header in ["#8K", "#6K", "#4K"] {
            let text = format!("#BPM 120\n{header}\n#WAV01 a.wav\n#00111:01\n#00112:01\n");
            let options = legacy(LnPolicySetting::AutoLn, DoubleOption::Battle);
            let read = read(&text, &options);
            assert_eq!(read.score_key, select_key(&text, &options), "{header}");
            assert!(read.score_save_disabled, "{header}");
            let plain = legacy(LnPolicySetting::AutoLn, DoubleOption::Off);
            assert_eq!(read.score_key.double_option, DoubleOption::Off.score_bucket(), "{header}");
            let off = read_plain_bucket(&text, &plain);
            assert_eq!(off, select_key(&text, &plain).double_option, "{header}");
        }
    }

    fn read_plain_bucket(text: &str, options: &PlaySessionOptions) -> DoubleOptionScoreBucket {
        read(text, options).score_key.double_option
    }

    /// The chart text of K3 and K4: LN objects on channel 51 and `#LNOBJ`/`#CNOBJ` pairs.
    const K4_TEXT: &str = "#BPM 120\n#WAV01 a.wav\n#00151:0101\n#00111:01\n";

    /// K3: a negative STOP that puts the end object 1 ms before the start (`#LNOBJ`): under
    /// AUTO LN, FORCE CN and FORCE HCN the keys match the select screen's (`ForceLn` for AUTO
    /// LN when the LN is undefined), and the LN of the re-read chart is a standard LN.
    #[test]
    fn k3_a_negative_stop_before_an_lnobj_end_keeps_the_key_and_reads_an_ln() {
        let text = "#BPM 120\n#LNOBJ 05\n#STOP01 -1\n#WAV01 a.wav\n#00111:01\n#00112:0105\n#00211:01\n#00212:05\n";
        for setting in
            [LnPolicySetting::AutoLn, LnPolicySetting::ForceCn, LnPolicySetting::ForceHcn]
        {
            let options = legacy(setting, DoubleOption::Off);
            let read = read(text, &options);
            assert_eq!(read.score_key, select_key(text, &options), "{setting:?}");
        }
        let auto = read(text, &legacy(LnPolicySetting::AutoLn, DoubleOption::Off));
        assert_eq!(auto.score_key.ln_policy, LnScorePolicy::ForceLn);
        assert!(
            auto.chart
                .long_notes
                .iter()
                .all(|pair| pair.mode.is_none() || pair.mode == Some(LongNoteMode::Ln))
        );
    }

    /// K4: a 7-key chart with an LN on channel 51: the keys match, and the same as before the fix;
    /// FORCE CN gives `ForceCn`.
    #[test]
    fn k4_an_ln_channel_keeps_the_key_under_auto_ln_and_force_cn() {
        for (setting, expected) in [
            (LnPolicySetting::AutoLn, None),
            (LnPolicySetting::ForceCn, Some(LnScorePolicy::ForceCn)),
        ] {
            let options = legacy(setting, DoubleOption::Off);
            let read = read(K4_TEXT, &options);
            assert_eq!(read.score_key, select_key(K4_TEXT, &options), "{setting:?}");
            if let Some(expected) = expected {
                assert_eq!(read.score_key.ln_policy, expected, "{setting:?}");
            }
        }
    }

    /// K5: K1 to K3 under Beatoraja: the key, `source_key_mode`, `source_ln_profile` and
    /// `score_save_disabled` are the same as before the fix (the LR2 re-read is not run).
    #[test]
    fn k5_beatoraja_keeps_the_key_source_values_and_save_flag_of_k1_to_k3() {
        let k3 = "#BPM 120\n#LNOBJ 05\n#STOP01 -1\n#WAV01 a.wav\n#00111:01\n#00112:0105\n";
        for text in [K1_TEXT, "#BPM 120\n#8K\n#WAV01 a.wav\n#00111:01\n", k3] {
            let options = PlaySessionOptions {
                rule_mode: RuleMode::Beatoraja,
                ln_policy_setting: LnPolicySetting::AutoLn,
                double_option: DoubleOption::Battle,
                ..Default::default()
            };
            let read = read(text, &options);
            let row = library_chart(text);
            assert_eq!(read.score_key, select_key(text, &options), "{text}");
            assert_eq!(read.source_ln_profile, row.ln_profile, "{text}");
            assert_eq!(
                read.source_key_mode,
                KeyMode::from_str_opt(&row.mode).unwrap_or_default(),
                "{text}"
            );
        }
    }

    /// L16: a dynamic `#CONDITIONAL` chart whose first note is at 0.5 s (measure 0, 2 s at 120 BPM), read by LR2 and by
    /// Beatoraja: the start margin is 500 ms in both, and every note time, the margin of the
    /// conditional program and the notes after the branch is chosen are the same.
    #[test]
    fn l16_conditional_chart_has_the_same_start_margin_and_times_in_legacy_and_beatoraja() {
        let text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n\
            #CONDITIONAL 1\n#WHEN AUTO==0\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL\n";
        let legacy_read = read(text, &legacy(LnPolicySetting::AutoLn, DoubleOption::Off));
        let beatoraja = read(
            text,
            &PlaySessionOptions {
                rule_mode: RuleMode::Beatoraja,
                ln_policy_setting: LnPolicySetting::AutoLn,
                ..Default::default()
            },
        );
        assert_eq!(legacy_read.chart.metadata.start_note_margin, TimeUs(500_000));
        assert_eq!(beatoraja.chart.metadata.start_note_margin, TimeUs(500_000));
        let times = |chart: &PlayableChart| {
            let mut t: Vec<i64> = chart.lane_notes.iter().flatten().map(|n| n.time.0).collect();
            t.sort();
            t
        };
        assert_eq!(times(&legacy_read.chart), times(&beatoraja.chart));
        let margin = |chart: &PlayableChart| chart.metadata.conditional.as_ref().map(|p| p.margin);
        assert_eq!(margin(&legacy_read.chart), margin(&beatoraja.chart));
    }

    /// S3-1: the L16 chart in practice mode (which drops the branches before the transform): the
    /// start margin and every note time are the same in LR2 and Beatoraja.
    #[test]
    fn s3_practice_mode_keeps_the_conditional_start_margin_in_legacy() {
        let text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n\
            #CONDITIONAL 1\n#WHEN AUTO==0\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL\n";
        let mut legacy_options = legacy(LnPolicySetting::AutoLn, DoubleOption::Off);
        legacy_options.session_mode = SessionMode::Practice;
        let legacy_read = read(text, &legacy_options);
        let beatoraja = read(
            text,
            &PlaySessionOptions {
                rule_mode: RuleMode::Beatoraja,
                ln_policy_setting: LnPolicySetting::AutoLn,
                session_mode: SessionMode::Practice,
                ..Default::default()
            },
        );
        assert_eq!(legacy_read.chart.metadata.start_note_margin, TimeUs(500_000));
        assert_eq!(beatoraja.chart.metadata.start_note_margin, TimeUs(500_000));
        let times = |chart: &PlayableChart| {
            let mut t: Vec<i64> = chart.lane_notes.iter().flatten().map(|n| n.time.0).collect();
            t.sort();
            t
        };
        assert_eq!(times(&legacy_read.chart), times(&beatoraja.chart));
    }

    /// L17: the L16 chart without `#CONDITIONAL`, read by LR2: the start margin is 0 (as L7).
    #[test]
    fn l17_without_the_conditional_the_legacy_start_margin_is_zero() {
        let text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n";
        let read = read(text, &legacy(LnPolicySetting::AutoLn, DoubleOption::Off));
        assert_eq!(read.chart.metadata.start_note_margin, TimeUs(0));
    }

    /// The chart `M` of O4-1: an LN at 2500 to 3000 ms on KEY1 with a mine at its start, and a note at 4000 ms
    /// on KEY2. OpenLR2 counts the mine the LN replaced as a note taken off the total: 1.
    const M_TEXT: &str = "#BPM 120\n#WAV01 k.wav\n#00151:00010100\n#001D1:00020000\n#00212:01\n";

    fn no_assist_options(rule_mode: RuleMode) -> PlaySessionOptions {
        PlaySessionOptions {
            rule_mode,
            ln_policy_setting: LnPolicySetting::AutoLn,
            ..Default::default()
        }
    }

    /// O4-1b: `M` through the play preparation with every assist OFF: the preparation keeps the total
    /// of the load (1), and so does the score denominator.
    #[test]
    fn o4_1b_the_preparation_keeps_the_load_total_of_an_ln_that_replaced_a_mine() {
        let read = read(M_TEXT, &no_assist_options(RuleMode::Lr2));
        assert_eq!(read.chart.total_notes, 1);
        assert_eq!(bmz_gameplay::score::scored_note_count(&read.chart), 1);
    }

    /// O4-1c: the session built from `M` after the preparation: the LN is a PGREAT and the KEY2 note,
    /// past the total, has no judgement. PGREAT 1, EX 2, BP 0, in three update styles.
    #[test]
    fn o4_1c_a_session_after_the_preparation_stops_at_the_load_total() {
        use bmz_core::input::InputKind;
        use bmz_core::replay::ReplayEvent;
        let read = read(M_TEXT, &no_assist_options(RuleMode::Lr2));
        let mut profile =
            crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = RuleMode::Lr2;
        let chart = Arc::new(read.chart);
        let edge = |lane, kind, time| ReplayEvent {
            applied_after: None,
            lane,
            kind,
            time: TimeUs(time),
            device_kind: Default::default(),
            scratch_direction: None,
        };
        for step in [1_000_i64, 16_667, 33_333] {
            let mut session = build_game_session(
                Arc::clone(&chart),
                &profile,
                PlaySessionOptions { rule_mode: RuleMode::Lr2, ..Default::default() },
            );
            session.replay_player = Some(bmz_gameplay::replay::ReplayPlayer {
                events: vec![
                    edge(Lane::Key1, InputKind::Press, 2_500_000),
                    edge(Lane::Key1, InputKind::Release, 3_000_000),
                    edge(Lane::Key2, InputKind::Press, 4_000_000),
                ],
                ..Default::default()
            });
            let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
            let mut now = 2_000_000;
            while now <= 4_500_000 {
                session.audio_clock.pause_at(TimeUs(now));
                bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
                now += step;
            }
            let judges = &session.score.judges;
            assert_eq!(judges.fast_pgreat + judges.slow_pgreat, 1, "step {step}");
            assert_eq!(session.score.ex_score(), 2, "step {step}");
            assert_eq!(session.score.bp(), 0, "step {step}");
            assert_eq!(session.scored_total_notes, 1, "step {step}");
        }
    }

    /// O4-1d: `M` under Beatoraja: the total is the same after the preparation as the load's count of the lanes (2).
    #[test]
    fn o4_1d_beatoraja_keeps_the_total_of_the_chart_lanes() {
        let read = read(M_TEXT, &no_assist_options(RuleMode::Beatoraja));
        assert_eq!(read.chart.total_notes, 2);
    }

    /// O4-1f: `M` with the KEY2 note on the scratch lane, with AUTO SCRATCH: the scratch note is taken
    /// off the total, and the load's 1 goes to 0.
    #[test]
    fn o4_1f_auto_scratch_takes_the_scratch_note_off_the_load_total() {
        let text = "#BPM 120\n#WAV01 k.wav\n#00151:00010100\n#001D1:00020000\n#00216:01\n";
        let mut options = no_assist_options(RuleMode::Lr2);
        options.assist.auto_scratch = true;
        let read = read(text, &options);
        assert_eq!(read.chart.total_notes, 0);
    }

    /// The chart `V` of O5-1 (5 keys): an invisible note at 2000 ms on `invisible`, a mine on KEY1 at
    /// 4000 ms and a note on KEY2 at 6000 ms.
    fn v_text(invisible: &str) -> String {
        format!(
            "#PLAYER 1\n#BPM 120\n#RANK 2\n#WAV01 k.wav\n#WAV02 a.wav\n#001{invisible}:01\n#002D1:02\n#00312:01\n"
        )
    }

    fn arranged(
        rule_mode: RuleMode,
        arrange: ArrangeOption,
        pattern: Option<Vec<u8>>,
    ) -> PlaySessionOptions {
        PlaySessionOptions {
            arrange,
            arrange_seed: Some(1),
            arrange_pattern: pattern,
            ..no_assist_options(rule_mode)
        }
    }

    /// The lane of the first note of `kind` of the chart.
    fn lane_of(chart: &PlayableChart, kind: NoteKind) -> Vec<Lane> {
        chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|note| note.kind == kind)
            .map(|note| note.lane)
            .collect()
    }

    /// A pattern that swaps the two lanes and leaves the others.
    fn swap_pattern(a: Lane, b: Lane) -> Vec<u8> {
        let mut pattern: Vec<u8> = (0..LANE_COUNT as u8).collect();
        pattern.swap(a.index(), b.index());
        pattern
    }

    /// (lane, judge, has a note id, time) of what a session plays from `chart`: `presses` are
    /// (lane, µs) presses, updated every `step` µs. Returns the judgements, EX and BP.
    fn play_v(
        chart: &PlayableChart,
        presses: &[(Lane, i64)],
        step: i64,
    ) -> (Vec<(Lane, Judge, bool, i64)>, u32, u32) {
        use bmz_core::input::InputKind;
        use bmz_core::replay::ReplayEvent;
        let mut profile =
            crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = RuleMode::Lr2;
        let mut session = build_game_session(
            Arc::new(chart.clone()),
            &profile,
            PlaySessionOptions { rule_mode: RuleMode::Lr2, ..Default::default() },
        );
        session.gauge = bmz_gameplay::gauge::GaugeState::new(
            bmz_core::clear::GaugeType::Normal,
            160.0,
            chart.total_notes,
        );
        session.replay_player = Some(bmz_gameplay::replay::ReplayPlayer {
            events: presses
                .iter()
                .flat_map(|&(lane, time)| {
                    [InputKind::Press, InputKind::Release].into_iter().enumerate().map(
                        move |(index, kind)| ReplayEvent {
                            applied_after: None,
                            lane,
                            kind,
                            time: TimeUs(time + index as i64 * 10_000),
                            device_kind: Default::default(),
                            scratch_direction: None,
                        },
                    )
                })
                .collect(),
            ..Default::default()
        });
        let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
        let mut judgements = Vec::new();
        let mut now = 0;
        while now <= 7_000_000 {
            session.audio_clock.pause_at(TimeUs(now));
            let frame = bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
            judgements.extend(
                frame.judgements.iter().map(|e| (e.lane, e.judge, e.note_id.is_some(), e.time.0)),
            );
            now += step;
        }
        (judgements, session.score.ex_score(), session.score.bp())
    }

    fn play_v_in_three_updates(
        chart: &PlayableChart,
        presses: &[(Lane, i64)],
    ) -> (Vec<(Lane, Judge, bool, i64)>, u32, u32) {
        let first = play_v(chart, presses, 1_000);
        assert_eq!(play_v(chart, presses, 16_667), first);
        assert_eq!(play_v(chart, presses, 400), first);
        first
    }

    /// O5-1a: MIRROR under LR2 moves the mine and the note and leaves the invisible note.
    #[test]
    fn o5_1a_mirror_keeps_the_invisible_note_where_it_is_written() {
        let read = read(&v_text("35"), &arranged(RuleMode::Lr2, ArrangeOption::Mirror, None));
        assert_eq!(lane_of(&read.chart, NoteKind::Mine), vec![Lane::Key5]);
        assert_eq!(lane_of(&read.chart, NoteKind::Invisible), vec![Lane::Key5]);
        assert_eq!(lane_of(&read.chart, NoteKind::Tap), vec![Lane::Key4]);
    }

    /// O5-1b: with it, the mine's lane has an invisible note: no POOR. KEY4 is a PGREAT.
    #[test]
    fn o5_1b_a_mirrored_mine_lane_with_the_invisible_note_has_no_free_slot_poor() {
        let read = read(&v_text("35"), &arranged(RuleMode::Lr2, ArrangeOption::Mirror, None));
        let (judgements, ex, bp) = play_v_in_three_updates(&read.chart, &[(Lane::Key4, 6_000_000)]);
        assert_eq!(
            judgements.iter().map(|j| (j.0, j.1)).collect::<Vec<_>>(),
            vec![(Lane::Key4, Judge::PGreat)]
        );
        assert_eq!((ex, bp), (2, 0));
    }

    /// O5-1c: NORMAL: the mine's lane (KEY1) has no invisible note: a POOR at 4002 ms, KEY2 not judged.
    #[test]
    fn o5_1c_a_normal_placement_has_the_free_slot_poor() {
        let read = read(&v_text("35"), &arranged(RuleMode::Lr2, ArrangeOption::Normal, None));
        let (judgements, ex, bp) = play_v_in_three_updates(&read.chart, &[(Lane::Key2, 6_000_000)]);
        assert_eq!(judgements, vec![(Lane::Key1, Judge::Poor, false, 4_002_000)]);
        assert_eq!((ex, bp), (0, 1));
    }

    /// O5-1d: RANDOM with KEY1 and KEY5 swapped: the mine goes to KEY5, the invisible note stays: no POOR.
    #[test]
    fn o5_1d_a_random_that_moves_the_mine_to_the_invisible_lane_has_no_poor() {
        let pattern = swap_pattern(Lane::Key1, Lane::Key5);
        let read =
            read(&v_text("35"), &arranged(RuleMode::Lr2, ArrangeOption::Random, Some(pattern)));
        assert_eq!(lane_of(&read.chart, NoteKind::Mine), vec![Lane::Key5]);
        let (judgements, ex, bp) = play_v_in_three_updates(&read.chart, &[(Lane::Key2, 6_000_000)]);
        assert_eq!(
            judgements.iter().map(|j| (j.0, j.1)).collect::<Vec<_>>(),
            vec![(Lane::Key2, Judge::PGreat)]
        );
        assert_eq!((ex, bp), (2, 0));
    }

    /// O5-1e: RANDOM with KEY1 and KEY3 swapped: the mine goes to KEY3, which has no invisible note: a POOR at 4002 ms.
    #[test]
    fn o5_1e_a_random_that_moves_the_mine_away_from_the_invisible_lane_has_the_poor() {
        let pattern = swap_pattern(Lane::Key1, Lane::Key3);
        let read =
            read(&v_text("35"), &arranged(RuleMode::Lr2, ArrangeOption::Random, Some(pattern)));
        assert_eq!(lane_of(&read.chart, NoteKind::Mine), vec![Lane::Key3]);
        assert_eq!(lane_of(&read.chart, NoteKind::Invisible), vec![Lane::Key5]);
        let (judgements, ex, bp) = play_v_in_three_updates(&read.chart, &[(Lane::Key2, 6_000_000)]);
        assert_eq!(judgements, vec![(Lane::Key3, Judge::Poor, false, 4_002_000)]);
        assert_eq!((ex, bp), (0, 1));
    }

    /// O5-1f: MIRROR under Beatoraja moves the invisible note too (to KEY1).
    #[test]
    fn o5_1f_other_rules_move_the_invisible_note() {
        let read = read(&v_text("35"), &arranged(RuleMode::Beatoraja, ArrangeOption::Mirror, None));
        assert_eq!(lane_of(&read.chart, NoteKind::Invisible), vec![Lane::Key1]);
    }

    /// O5-1g: the invisible note on KEY1, MIRROR: the mine on KEY5 has none: a POOR at 4002 ms.
    #[test]
    fn o5_1g_an_invisible_note_on_another_lane_leaves_the_mirrored_mine_lane_with_a_poor() {
        let read = read(&v_text("31"), &arranged(RuleMode::Lr2, ArrangeOption::Mirror, None));
        assert_eq!(lane_of(&read.chart, NoteKind::Invisible), vec![Lane::Key1]);
        let (judgements, ex, bp) = play_v_in_three_updates(&read.chart, &[(Lane::Key4, 6_000_000)]);
        assert_eq!(judgements, vec![(Lane::Key5, Judge::Poor, false, 4_002_000)]);
        assert_eq!((ex, bp), (0, 1));
    }

    /// How the second player's lanes of a G-BATTLE screen are made.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Second {
        /// No G-BATTLE: the chart's own lanes.
        Single,
        /// The opponent is a replay: the second player's lanes only show its notes.
        ReplayOpponent,
        /// No opponent: the first player's lanes are copied and AUTO plays them.
        AutoCopy,
    }

    fn battle_opponent_options() -> BattleOpponentOptions {
        BattleOpponentOptions {
            replay_player: Some(bmz_gameplay::replay::ReplayPlayer::default()),
            replay_judge_rate_percent: 100,
            gauge: None,
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            arrange_seed: None,
            arrange_seed_2p: None,
            legacy_arrange_seed: false,
            packed_seed: None,
            lr2_seed: None,
            bms_random_choices: None,
            bms_switch_choices: None,
            arrange_pattern: None,
            s_random_scheme: SRandomScheme::default(),
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
        }
    }

    /// What a session of `text` in the screen `second` gives for the presses (lane, µs), updated
    /// every `step` µs: (PGREAT count, EX, BP, denominator, judgement lanes).
    fn play_screen(
        text: &str,
        rule_mode: RuleMode,
        second: Second,
        presses: &[(Lane, i64, i64)],
        step: i64,
    ) -> (u32, u32, u32, u32, Vec<Lane>) {
        use bmz_core::input::InputKind;
        use bmz_core::replay::ReplayEvent;
        let mut options = no_assist_options(rule_mode);
        match second {
            Second::Single => {}
            Second::ReplayOpponent => {
                options.session_mode = SessionMode::GBattle;
                options.battle_opponent = Some(battle_opponent_options());
                options.play_config_key_mode = Some(KeyMode::K5);
            }
            Second::AutoCopy => {
                options.session_mode = SessionMode::GBattle;
                options.play_config_key_mode = Some(KeyMode::K5);
            }
        }
        let read = read(text, &options);
        let mut chart = read.chart;
        if second == Second::ReplayOpponent {
            let opponent = chart.clone();
            apply_battle_opponent_chart(&mut chart, &opponent);
            options.opponent_chart = Some(Arc::new(opponent));
        }
        let mut profile =
            crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = rule_mode;
        let mut session = build_game_session(Arc::new(chart), &profile, options);
        let edge = |lane, kind, time| ReplayEvent {
            applied_after: None,
            lane,
            kind,
            time: TimeUs(time),
            device_kind: Default::default(),
            scratch_direction: None,
        };
        let mut events = Vec::new();
        for &(lane, press, release) in presses {
            events.push(edge(lane, InputKind::Press, press));
            events.push(edge(lane, InputKind::Release, release));
        }
        session.replay_player =
            Some(bmz_gameplay::replay::ReplayPlayer { events, ..Default::default() });
        let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
        let mut lanes = Vec::new();
        let mut now = 2_000_000;
        while now <= 7_000_000 {
            session.audio_clock.pause_at(TimeUs(now));
            let frame = bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
            lanes.extend(frame.judgements.iter().map(|e| e.lane));
            now += step;
        }
        let judges = &session.score.judges;
        (
            judges.fast_pgreat + judges.slow_pgreat,
            session.score.ex_score(),
            session.score.bp(),
            session.scored_total_notes,
            lanes,
        )
    }

    fn play_screen_in_three_updates(
        text: &str,
        rule_mode: RuleMode,
        second: Second,
        presses: &[(Lane, i64, i64)],
    ) -> (u32, u32, u32, u32, Vec<Lane>) {
        let first = play_screen(text, rule_mode, second, presses, 1_000);
        assert_eq!(play_screen(text, rule_mode, second, presses, 16_667), first, "{second:?}");
        assert_eq!(play_screen(text, rule_mode, second, presses, 33_333), first, "{second:?}");
        first
    }

    const A1_PRESSES: [(Lane, i64, i64); 2] =
        [(Lane::Key1, 2_500_000, 3_000_000), (Lane::Key2, 4_000_000, 4_010_000)];

    /// O6-A1a: `M` alone: the LN is a PGREAT and the note after the load total has no judgement.
    #[test]
    fn o6_a1a_a_single_player_stops_at_the_load_total() {
        let (pgreat, ex, bp, total, lanes) =
            play_screen_in_three_updates(M_TEXT, RuleMode::Lr2, Second::Single, &A1_PRESSES);
        assert_eq!((pgreat, ex, bp, total), (1, 2, 0, 1));
        assert!(lanes.iter().all(|&lane| lane == Lane::Key1), "{lanes:?}");
    }

    /// O6-A1b / c: the second player's lanes only show the opponent (a replay, or AUTO copying the
    /// first player's lanes): the first player's count is the load total, 1, as for a single player.
    #[test]
    fn o6_a1bc_a_display_only_second_player_keeps_the_load_total() {
        for second in [Second::ReplayOpponent, Second::AutoCopy] {
            let (pgreat, ex, bp, total, lanes) =
                play_screen_in_three_updates(M_TEXT, RuleMode::Lr2, second, &A1_PRESSES);
            assert_eq!((pgreat, ex, bp, total), (1, 2, 0, 1), "{second:?}");
            assert!(!lanes.contains(&Lane::Key2), "{second:?} {lanes:?}");
        }
    }

    /// O6-A1d: Beatoraja counts the chart's lanes whatever the screen is.
    #[test]
    fn o6_a1d_beatoraja_counts_the_first_players_lanes() {
        for second in [Second::Single, Second::ReplayOpponent, Second::AutoCopy] {
            let (pgreat, ex, _, total, _) =
                play_screen_in_three_updates(M_TEXT, RuleMode::Beatoraja, second, &A1_PRESSES);
            assert_eq!((pgreat, ex, total), (2, 4, 2), "{second:?}");
        }
    }

    /// O6-A1e: the chart without the mine counts 2 notes in the second player's screen too.
    #[test]
    fn o6_a1e_a_chart_without_a_replaced_mine_counts_both_notes() {
        let text = "#BPM 120\n#WAV01 k.wav\n#00151:00010100\n#00212:01\n";
        for second in [Second::Single, Second::ReplayOpponent, Second::AutoCopy] {
            let (pgreat, ex, bp, total, _) =
                play_screen_in_three_updates(text, RuleMode::Lr2, second, &A1_PRESSES);
            assert_eq!((pgreat, ex, bp, total), (2, 4, 0, 2), "{second:?}");
        }
    }
}
