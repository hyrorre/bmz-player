use super::*;
use anyhow::Context as _;
use bmz_core::key_mode::SourceKeyMode;
use std::collections::HashSet;
use std::time::Instant;

/// The options of an arena play, as the room compares them.
pub(crate) mod arena_options;

#[cfg(test)]
mod arena_options_tests;

#[cfg(test)]
mod replay_tests;

#[cfg(test)]
mod conditional_tests {
    use super::*;

    #[test]
    fn lr2_battle_branch_keeps_the_loader_count_when_a_hold_replaces_a_mine() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        boot.profile_config.play.rule_mode = RuleMode::Lr2;
        let path = data.paths.data_dir.join("battle.bmc");
        std::fs::write(
            &path,
            concat!(
                "#BPM 120\n#WAV01 a.wav\n#00019:01\n",
                "#CONDITIONAL 1\n#WHEN AUTO==1\n",
                "#00251:00010100\n#002D1:00020000\n#00312:01\n",
                "#DEFAULT\n#00311:0101\n#ENDCONDITIONAL\n"
            ),
        )
        .unwrap();
        let id =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 100)
                .unwrap()
                .chart_id;
        for (mode, rival) in [
            (SessionMode::Autoplay, false),
            (SessionMode::AutoplayBattle, false),
            (SessionMode::GBattle, true),
        ] {
            let mut session = load_prepared_play_session_for_chart(
                &boot.library_db,
                id,
                &boot.profile_config,
                PlaySessionOptions {
                    autoplay: true,
                    session_mode: mode,
                    battle_opponent: rival
                        .then(super::legacy_reread_tests::battle_opponent_options),
                    ..Default::default()
                },
            )
            .unwrap()
            .session;
            assert_eq!(session.rule_mode, RuleMode::Lr2);
            assert_eq!(session.scored_total_notes, 3);
            session.audio_clock.pause_at(TimeUs(8_000_000));
            bmz_gameplay::session::advance_session_frame(
                &mut session,
                &mut bmz_audio::queue::ScheduledSoundQueue::new(),
            );
            assert_ne!(session.chart.metadata.conditional_revision, 0, "{mode:?}");
            assert_eq!(session.scored_total_notes, 2, "{mode:?}");
        }
    }

    #[test]
    fn lr2_battle_branch_counts_the_preserved_early_hit_on_the_primary_side() {
        use bmz_core::input::{InputDeviceKind, InputEvent, InputKind, InputSource};

        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        boot.profile_config.play.rule_mode = RuleMode::Lr2;
        let path = data.paths.data_dir.join("early.bmc");
        std::fs::write(
            &path,
            "#BPM 120\n#WAV01 a.wav\n#00219:01\n#CONDITIONAL 0.99\n#WHEN SCORE>=0\n\
             #00112:01\n#DEFAULT\n#00111:01\n#ENDCONDITIONAL\n",
        )
        .unwrap();
        let id =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 100)
                .unwrap()
                .chart_id;
        let mut session = load_prepared_play_session_for_chart(
            &boot.library_db,
            id,
            &boot.profile_config,
            PlaySessionOptions { session_mode: SessionMode::GBattle, ..Default::default() },
        )
        .unwrap()
        .session;
        assert_eq!(session.scored_total_notes, 2);
        session.conditional.pending_inputs.push(InputEvent {
            lane: Lane::Key1,
            kind: InputKind::Press,
            time: TimeUs(1_970_000),
            source: InputSource::Human,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        });
        session.audio_clock.pause_at(TimeUs(2_100_000));
        bmz_gameplay::session::advance_session_frame(
            &mut session,
            &mut bmz_audio::queue::ScheduledSoundQueue::new(),
        );
        assert_ne!(session.chart.metadata.conditional_revision, 0);
        assert_eq!(session.score.past_notes, 1);
        assert_eq!(session.chart.metadata.battle_first_player_total, Some(3));
        assert_eq!(session.scored_total_notes, 3);
    }

    #[test]
    fn conditional_battle_keeps_both_sides_and_scoring_when_the_branch_changes() {
        check_battle_branch(0);
    }

    #[test]
    fn conditional_battle_extra_notes_cannot_claim_future_source_or_copy_ids() {
        check_battle_branch(16);
    }

    fn check_battle_branch(extra_note_depth: u8) {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        let path = data.paths.data_dir.join("battle.bmc");
        std::fs::write(
            &path,
            concat!(
                "#BPM 120\n#WAV01 a.wav\n#00019:01\n#00001:00010000\n",
                "#CONDITIONAL 1\n#WHEN AUTO==1\n#00311:0101\n#DEFAULT\n#00311:01\n#ENDCONDITIONAL\n"
            ),
        )
        .unwrap();
        let id =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 100)
                .unwrap()
                .chart_id;
        for (mode, target, double) in [
            (SessionMode::GBattle, true, DoubleOption::Off),
            (SessionMode::Normal, true, DoubleOption::Off),
            (SessionMode::AutoplayBattle, false, DoubleOption::Off),
            (SessionMode::Normal, false, DoubleOption::Battle),
        ] {
            let mut session = load_prepared_play_session_for_chart(
                &boot.library_db,
                id,
                &boot.profile_config,
                PlaySessionOptions {
                    autoplay: true,
                    session_mode: mode,
                    double_option: double,
                    assist: AssistOptionConfig { extra_note_depth, ..Default::default() },
                    battle_opponent: target
                        .then(super::legacy_reread_tests::battle_opponent_options),
                    ..Default::default()
                },
            )
            .unwrap()
            .session;
            let initial = session.chart.metadata.key_modes;
            let original_copy = session.chart.notes_for_lane(Lane::Key14)[0].id;
            let next_extra_note = crate::assist::next_note_id(&session.chart);
            let sides = if double.is_battle() { 2 } else { 1 };
            let added = u32::from(extra_note_depth > 0);
            let before_branch = |chart: &PlayableChart| {
                chart
                    .lane_notes
                    .iter()
                    .flatten()
                    .filter(|n| n.time > TimeUs(1_000_000) && n.time < TimeUs(3_000_000))
                    .map(|n| n.id)
                    .collect::<Vec<_>>()
            };
            let extras = before_branch(&session.chart);
            assert_eq!(extras.len(), (sides * added) as usize, "{mode:?} {double:?}");
            assert_eq!(initial.has_display_only_opponent(), !double.is_battle());
            assert_eq!(initial.source().raw(), KeyMode::K7);
            assert_eq!(initial.layout().raw(), KeyMode::K14);
            assert_eq!(session.chart.metadata.source_note_counts.unwrap().total, 2);
            session.audio_clock.running = true;
            session
                .audio_clock
                .current_frame
                .store(9 * 48_000, std::sync::atomic::Ordering::Relaxed);
            bmz_gameplay::session::advance_session_frame(
                &mut session,
                &mut bmz_audio::queue::ScheduledSoundQueue::new(),
            );
            assert_eq!(session.chart.metadata.key_modes, initial, "{mode:?}");
            assert_eq!(session.chart.metadata.source_note_counts.unwrap().total, 3);
            assert_eq!(before_branch(&session.chart), extras, "{mode:?} {double:?}");
            assert_eq!(
                session.scored_total_notes,
                sides * (3 + added),
                "{mode:?} {double:?} depth={extra_note_depth}"
            );
            let shown = if mode == SessionMode::Normal && target { 1 } else { 2 };
            // Adding notes after either battle expansion must not reuse a future copy's ID.
            assert!(session.chart.lane_notes.iter().flatten().all(|n| n.id < next_extra_note));
            assert_eq!(session.chart.notes_for_lane(Lane::Key14)[0].id, original_copy);
            assert_eq!(
                session
                    .chart
                    .notes_for_lane(Lane::Key8)
                    .iter()
                    .filter(|note| note.time >= TimeUs(3_000_000))
                    .count(),
                shown,
                "{mode:?}"
            );
            assert!(note_ids_are_unique(&session.chart));
        }
    }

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
mod auto_scratch_rule_tests {
    use super::*;
    use bmz_gameplay::session::AssistLevel;

    fn transform(text: &str, options: &PlaySessionOptions) -> TransformedPlayChart {
        let text = format!("#BPM 120\n#WAV01 a.wav\n{text}");
        let import = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("scratch.bms"),
            text.as_bytes(),
            bms_random_source_for_chart(options),
            false,
        )
        .unwrap();
        transform_chart_import_with_source(import, LegacySource::NotLegacy, options).unwrap()
    }

    fn options(rule_mode: RuleMode) -> PlaySessionOptions {
        let mut options = PlaySessionOptions { rule_mode, ..Default::default() };
        options.assist.auto_scratch = true;
        options
    }

    #[test]
    fn only_the_lr2_rule_counts_a_scratch_mine_as_an_assist() {
        use AssistLevel::{Assist, None as Unassisted};
        // (chart, LR2, the other rules)
        for (text, lr2, others) in [
            ("#00111:01\n", Unassisted, Unassisted),
            ("#00116:01\n", Assist, Assist),
            ("#00156:0101\n", Assist, Assist),
            ("#00111:01\n#001D6:01\n", Assist, Unassisted),
            ("#00111:01\n#00136:01\n", Unassisted, Unassisted),
            ("#00111:01\n#001D1:01\n", Unassisted, Unassisted),
        ] {
            for rule in RuleMode::ALL {
                let transformed = transform(text, &options(rule));
                let expected = if rule == RuleMode::Lr2 { lr2 } else { others };
                assert_eq!(transformed.assist_runtime.level, expected, "{rule:?} {text:?}");
                // What an arena room is told the play applied.
                let applied = transformed.applied_arrange.auto_scratch_applied;
                assert_eq!(applied, expected == Assist, "{rule:?} {text:?}");
            }
        }
    }

    #[test]
    fn lr2_auto_scratch_records_the_mine_between_an_invisible_note_and_a_tap() {
        for rule in RuleMode::ALL {
            let play = transform("#00036:01\n#001D6:01\n#00216:01\n", &options(rule));
            let first = (rule == RuleMode::Lr2).then_some(TimeUs(2_000_000));
            assert_eq!(play.chart.metadata.lr2_auto_scratch_from, first, "{rule:?}");
            assert_eq!(play.assist_runtime.level, AssistLevel::Assist, "{rule:?}");
        }
    }

    #[test]
    fn an_arrangement_decides_whether_an_lr2_mine_is_on_the_scratch_lane() {
        for text in ["#001D1:01\n", "#001D6:01\n"] {
            let mut seen = [false; 2];
            for seed in 0..64 {
                let mut options = options(RuleMode::Lr2);
                options.arrange = ArrangeOption::RandomEx;
                options.arrange_seed = Some(seed);
                let transformed = transform(text, &options);
                let on_scratch = !transformed.chart.lane_notes[Lane::Scratch.index()].is_empty();
                seen[usize::from(on_scratch)] = true;
                // RANDOM-EX is a Light Assist by itself.
                let expected =
                    if on_scratch { AssistLevel::Assist } else { AssistLevel::LightAssist };
                assert_eq!(transformed.assist_runtime.level, expected, "{text:?} {seed}");
            }
            assert_eq!(seen, [true; 2], "{text:?}");
        }
    }

    #[test]
    fn a_branch_that_adds_a_scratch_mine_raises_the_lr2_assist_and_its_comparisons() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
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
        for rule in RuleMode::ALL {
            let other = if rule == RuleMode::Lr2 { RuleMode::Beatoraja } else { RuleMode::Lr2 };
            boot.profile_config.play.rule_mode = rule;
            boot.profile_config.play.additional_rules = vec![other];
            boot.profile_config.play.assist.auto_scratch = true;
            let mut session = load_prepared_play_session_for_chart(
                &boot.library_db,
                id,
                &boot.profile_config,
                PlaySessionOptions {
                    assist: boot.profile_config.play.assist,
                    compare_rules: true,
                    ..Default::default()
                },
            )
            .unwrap()
            .session;
            assert_eq!(session.comparisons.len(), 1);
            assert_eq!(session.assist.level, AssistLevel::None);
            session.audio_clock.pause_at(TimeUs(2_100_000));
            bmz_gameplay::session::advance_session_frame(
                &mut session,
                &mut bmz_audio::queue::ScheduledSoundQueue::new(),
            );
            assert_ne!(session.chart.metadata.conditional_revision, 0, "{rule:?}");
            let expected =
                if rule == RuleMode::Lr2 { AssistLevel::Assist } else { AssistLevel::None };
            assert_eq!(session.result_assist().level, expected, "{rule:?}");
            assert_eq!(session.comparisons[0].session.result_assist().level, expected, "{rule:?}");
        }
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
        assert_eq!(plain.chart.source_key_mode().raw(), KeyMode::K7);
        assert_eq!(lr2_table(&plain.chart), [1, 5, 2, 6, 3, 7, 4]);
        // The pattern is the ordinary lane pattern, so replays and retries reuse it.
        assert_eq!(
            plain.applied_arrange.pattern.as_deref(),
            Some(&[0, 1, 3, 5, 7, 2, 4, 6, 8, 9, 10, 11, 12, 13, 14, 15][..])
        );

        let drawn = transform("#RANDOM 3\n#IF 1\n#ENDIF\n#ENDRANDOM\n", &options);
        assert_eq!(drawn.applied_arrange.bms_random_choices, [1]);
        assert_eq!(lr2_table(&drawn.chart), [5, 1, 6, 2, 7, 4, 3]);
        let seed = drawn.applied_arrange.packed_beatoraja_seed(RuleKeyMode::K7).unwrap();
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
    fn lr2_opponent_uses_primary_lane_draw_even_with_double_battle_selected() {
        let header = "#RANDOM 3\n#IF 1\n#ENDIF\n#ENDRANDOM\n";
        for session_mode in [SessionMode::GBattle, SessionMode::Normal] {
            let options = PlaySessionOptions {
                session_mode,
                battle_opponent: (session_mode == SessionMode::Normal)
                    .then(super::legacy_reread_tests::battle_opponent_options),
                double_option: DoubleOption::Battle,
                // A fixed fallback seed makes a skipped LR2 draw observable.
                arrange_seed: Some(0),
                ..opponent_options(ArrangeOption::Random)
            };
            let result = transform(header, &options);
            assert_eq!(result.applied_arrange.bms_random_choices, [1]);
            assert_eq!(result.applied_arrange.double_option, DoubleOption::Off);
            assert_eq!(result.applied_arrange.lr2_seed, Some(2179));
            assert_eq!(lr2_table(&result.chart), [5, 1, 6, 2, 7, 4, 3]);
        }
    }

    #[test]
    fn lr2_mirror_keeps_the_branch_and_reproduces_the_reflected_lanes_with_its_seed() {
        let options = opponent_options(ArrangeOption::Random);
        let mirror = PlaySessionOptions { mirror_lr2_arrangement: true, ..options.clone() };
        let mirrored = transform("", &mirror);
        assert_eq!(lr2_table(&mirrored.chart), [7, 3, 6, 2, 5, 1, 4]);
        assert_eq!(mirrored.applied_arrange.packed_beatoraja_seed(RuleKeyMode::K7), Some(6481));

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
        assert_eq!(chart.chart.source_key_mode().raw(), KeyMode::K14);
        let packed = chart.applied_arrange.packed_beatoraja_seed(RuleKeyMode::K14).unwrap();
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
        let mut pattern: Vec<_> = (0..bmz_core::lane::LEGACY_LANE_COUNT as u8).collect();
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
        assert_eq!(chart.applied_arrange.packed_beatoraja_seed(RuleKeyMode::K7), None);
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
        recorded.arrange_pattern = Some((0..bmz_core::lane::LEGACY_LANE_COUNT as u8).collect());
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
            applied.packed_beatoraja_seed(RuleKeyMode::K7),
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
    fn course_replay_with_only_a_seed_ignores_fresh_play_modifiers() {
        use crate::screens::play_start::{
            PlayStartOptions, apply_queued_replay, play_session_options_from_start,
        };
        use crate::storage::replay::{QueuedCourseReplay, ReplayFile};

        let replay =
            ReplayFile::new([0; 32], 0, None, ArrangeOption::Random, Some(42), None, Vec::new());
        let queued = QueuedCourseReplay { position: 0, chart_id: 1, chart_sha256: [0; 32], replay };
        let mut start = PlayStartOptions {
            random_trainer_seed: Some(4321),
            bms_random_seed: Some(2179),
            ..Default::default()
        };
        start.assist.judge_area = true;
        start.assist.extra_note_depth = 1;
        apply_queued_replay(&mut start, &queued).unwrap();
        let options = play_session_options_from_start(&Default::default(), start);
        let recorded = PlaySessionOptions {
            arrange: ArrangeOption::Random,
            arrange_seed: Some(42),
            ..Default::default()
        };
        let played = transform("", &options);
        assert_eq!(lr2_table(&played.chart), lr2_table(&transform("", &recorded).chart));
        assert_eq!(options.bms_random_seed, None);
        assert!(options.assist.judge_area);
        assert_eq!(options.assist.extra_note_depth, 0);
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
    mut options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
) -> Result<GameSession> {
    apply_load_profile(&mut options, profile);
    let (loaded, opponent) = load_session_charts(&options, |request| {
        let (source, mut import) =
            library_db.load_chart_source_bytes(chart_id, bms_random_source_for_chart(request))?;
        let legacy_source =
            apply_legacy_source_timing(library_db, &source, &mut import, request, None)?;
        Ok(PlayChartImport { source: source.path, import, legacy_source, archive_resources: None })
    })?;
    options.assist_runtime = loaded.assist_runtime;
    options.player2_assist = loaded.player2_assist;
    options.opponent_chart = opponent;
    Ok(build_game_session_with_input_backend(
        Arc::new(loaded.chart),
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
    } else if options.chart_rule() == RuleMode::Lr2 && !options.legacy_arrange_seed {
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
    cancelled: impl Fn() -> bool + Sync,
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
    let sample_report = bmz_audio::loader::load_chart_samples_parallel_cancellable(
        &mut audio,
        chart,
        ParallelSampleDecode { threads: play_sample_decode_threads(), make_loader: &make_loader },
        on_progress,
        cancelled,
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

// Apply these before installing the conditional chart transform. Otherwise an
// option such as --auto-scratch only affects the initially visible branch.
fn apply_load_profile(options: &mut PlaySessionOptions, profile: &ProfileConfig) {
    let cli_auto_scratch = profile.cli_auto_scratch();
    options.assist.auto_scratch |= cli_auto_scratch;
    options.score_save_disabled |= cli_auto_scratch;
    options.rule_mode = profile.play.rule_mode;
}

pub fn load_prepared_play_session_for_chart_with_input_backend(
    library_db: &LibraryDatabase,
    chart_id: i64,
    profile: &ProfileConfig,
    mut options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
) -> Result<PreparedPlaySession> {
    apply_load_profile(&mut options, profile);
    let preloaded = preload_play_session_for_chart(library_db, chart_id, options.clone())?;
    Ok(build_prepared_play_session_from_preloaded(preloaded, profile, options, input_backend))
}

pub fn preload_play_session_for_chart(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: PlaySessionOptions,
) -> Result<PreloadedPlaySession> {
    preload_play_session_for_chart_with_progress(library_db, chart_id, options, |_, _| {})
}

pub fn preload_play_session_for_chart_with_progress(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: PlaySessionOptions,
    on_progress: impl FnMut(usize, usize),
) -> Result<PreloadedPlaySession> {
    preload_play_session_for_chart_with_callbacks(
        library_db,
        chart_id,
        options,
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
    on_chart: impl FnOnce(&PreparedPlayChart),
    on_progress: impl FnMut(usize, usize),
) -> Result<PreloadedPlaySession> {
    let mut preloaded = load_play_session_for_chart_with_verified_bytes_and_callbacks(
        library_db,
        chart_id,
        &options,
        None,
        on_chart,
        on_progress,
        || false,
    )?;
    prepare_preloaded_play_audio(&mut preloaded, &options, || false)?;
    Ok(preloaded)
}

pub(crate) fn load_play_session_for_chart_with_verified_bytes_and_callbacks(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
    verified_bytes: Option<&[u8]>,
    on_chart: impl FnOnce(&PreparedPlayChart),
    on_progress: impl FnMut(usize, usize),
    cancelled: impl Fn() -> bool + Sync,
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

/// The options the opponent's chart is read with: the host's, with the opponent's own arrangement
/// and clock.
fn opponent_play_options(
    options: &PlaySessionOptions,
    opponent: &BattleOpponentOptions,
    source_key_mode: SourceKeyMode,
) -> PlaySessionOptions {
    let mut opponent_options = options.clone();
    opponent_options.session_mode = SessionMode::Normal;
    opponent_options.autoplay = false;
    opponent_options.key_mode_conversion = KeyModeConversionConfig::Off;
    opponent_options.score_save_disabled = true;
    opponent_options.assist = AssistOptionConfig::default();
    opponent_options.beatoraja_replay_layout = None;
    opponent_options.bmz_modifier_seed = opponent.bmz_chart_modifiers.map(|settings| {
        settings.restore(&mut opponent_options.assist);
        settings.seed
    });
    opponent_options.assist_runtime = Default::default();
    opponent_options.replay_player = None;
    opponent_options.battle_opponent = None;
    opponent_options.require_battle_ghost = false;
    opponent_options.opponent_chart = None;
    opponent_options.arrange = opponent.arrange;
    opponent_options.arrange_2p = opponent.arrange_2p;
    opponent_options.double_option = opponent.double_option;
    opponent_options.arrange_seed = opponent.arrange_seed;
    opponent_options.arrange_seed_2p = opponent.arrange_seed_2p;
    opponent_options.legacy_arrange_seed = opponent.legacy_arrange_seed;
    if let Some(packed) = opponent.packed_seed.and_then(|seed| u64::try_from(seed).ok())
        && let Some(seeds) = RandomOptionSeeds::unpack(packed, source_key_mode.is_double())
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
    // The opponent's chart shows what the opponent played: it takes OpenLR2's placement only
    // where the opponent's own record asks for it, from the opponent's seed, and then it must.
    // Lanes of another placement would be silently wrong, so a play that cannot read the record
    // (another rule than LR2) does not start.
    opponent_options.lr2_placement = Lr2PlacementMode::Recorded;
    // A layout chosen in this player's Random Trainer is not the opponent's RANDOM.
    opponent_options.random_trainer_seed = None;
    opponent_options.h_random_threshold_ms = opponent.h_random_threshold_ms;
    opponent_options.lr2_read_version = opponent.lr2_read_version;
    opponent_options
}

/// Direct sessions and preloads use different asset loaders, but the same
/// source, opponent and conditional transformation rules.
fn load_session_charts(
    options: &PlaySessionOptions,
    load: impl Fn(&PlaySessionOptions) -> Result<PlayChartImport>,
) -> Result<(TransformedPlayChart, Option<Arc<PlayableChart>>)> {
    let primary = load(options)?;
    if options.session_mode == SessionMode::LocalBattle {
        let (mut first, second) =
            transform_local_battle(primary.import, primary.legacy_source, options)?;
        first.archive_resources = primary.archive_resources;
        first.player2_assist = Some(second.assist_runtime);
        return Ok((first, Some(Arc::new(second.chart))));
    }
    let Some(opponent) = &options.battle_opponent else {
        return Ok((transform_loaded_chart(primary, options)?, None));
    };
    let opponent_options =
        opponent_play_options(options, opponent, primary.import.chart.source_key_mode());
    let opponent_chart = Arc::new(
        load(&opponent_options)
            .and_then(|loaded| {
                // The opponent's static RANDOM choices can expose a different
                // set of blocks. Its player is intentionally absent from the
                // host's chart options and only attached when building the session.
                if let Some(branches) =
                    opponent.replay_player.as_ref().and_then(|p| p.conditional_branches.as_deref())
                {
                    crate::storage::replay::validate_conditional_branches(
                        branches,
                        &loaded.import.chart,
                    )?;
                }
                transform_loaded_chart(loaded, &opponent_options)
            })
            .context("cannot reproduce the G-BATTLE opponent's chart")?
            .chart,
    );
    if options.require_battle_ghost {
        opponent.ghost.as_ref()
            .and_then(|judges| bmz_gameplay::session::BattleGhost::new(&opponent_chart, Arc::clone(judges)))
            .context("ranking ghost does not match the resolved chart and no arrangement seed is available")?;
    }
    // Supply the opponent to the same transform that materializes later branches.
    let mut with_opponent = options.clone();
    // NONE and RIVALOPTION keep the player's own draw.
    with_opponent.battle_uses_stored_flip_seeds &=
        options.lr2_placement == Lr2PlacementMode::Copied;
    with_opponent.opponent_chart = Some(Arc::clone(&opponent_chart));
    Ok((transform_loaded_chart(primary, &with_opponent)?, Some(opponent_chart)))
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
    let (imported, opponent_chart) = load_session_charts(options, |request| {
        load_source_chart_import_for_play(
            library_db,
            chart_id,
            request,
            prefetch_assets,
            verified_bytes,
        )
    })?;
    let chart_parse_elapsed = chart_parse_started_at.elapsed();
    let skin_attempt = bmz_render::snapshot::SkinAttemptState {
        keys: imported.applied_arrange.skin_keys(
            if options.session_mode == SessionMode::LocalBattle {
                options.key_options().resolve(imported.chart.source_key_mode()).modes()
            } else {
                imported.chart.metadata.key_modes
            },
        ),
        source_ln_profile_bits: Some(crate::skin_extension::source_ln_profile_bits(
            imported.source_ln_profile,
        )),
        session_mode_index: Some(crate::skin_extension::session_mode_index(options.session_mode)),
        hsfix_index: Some(crate::skin_extension::hsfix_index(options.hs_fix)),
        ln_mode_index: Some(crate::skin_extension::long_note_mode_index(
            imported.chart.metadata.long_note_mode,
        )),
        has_bga: Some(imported.chart.metadata.has_bga),
        has_random_sequence: Some(imported.chart.metadata.has_bms_random),
        ..Default::default()
    };
    let chart = Arc::new(imported.chart);
    let prepared_chart = PreparedPlayChart {
        render_snapshot_cache: crate::screens::play_snapshot::PlayRenderSnapshotCache::for_rule(
            &chart,
            options.replay_player.as_ref(),
            options.chart_rule(),
        ),
        chart,
        skin_attempt,
        source_ln_profile: imported.source_ln_profile,
        chart_length_ms,
        applied_arrange: imported.applied_arrange,
        score_key: imported.score_key,
        assist_options: options.assist,
        assist_runtime: imported.assist_runtime,
        score_save_disabled: imported.score_save_disabled,
        opponent_chart,
        player2_assist: imported.player2_assist,
        archive_resources: imported.archive_resources,
        ir_source: imported.ir_source,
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
    preload_started_at: Instant,
    on_progress: impl FnMut(usize, usize),
) -> Result<PreloadedPlaySession> {
    let mut preloaded = load_prepared_play_chart(
        library_db,
        chart_id,
        prepared_chart,
        options,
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
    preload_started_at: Instant,
    (on_progress, cancelled): (impl FnMut(usize, usize), impl Fn() -> bool + Sync),
) -> Result<PreloadedPlaySession> {
    anyhow::ensure!(!cancelled(), "play preload cancelled");
    let sound_counts = sound_preload_counts(&prepared_chart.chart);
    let audio_load_started_at = Instant::now();
    let (audio, sample_report) = build_audio_engine_for_chart_with_progress(
        &prepared_chart.chart,
        options.sample_rate,
        on_progress,
        &cancelled,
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
        prepared_chart.chart.metadata.key_modes.has_display_only_opponent(),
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
        assist_options: prepared_chart.assist_options,
        assist_runtime: prepared_chart.assist_runtime,
        score_save_disabled: prepared_chart.score_save_disabled,
        opponent_chart: prepared_chart.opponent_chart,
        player2_assist: prepared_chart.player2_assist,
        archive_resources: prepared_chart.archive_resources,
        ir_source: prepared_chart.ir_source,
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
        || false,
    )?;
    prepare_preloaded_play_audio(&mut preloaded, options, || false)?;
    Ok(preloaded)
}

pub(crate) fn load_play_session_reloading_audio_with_progress(
    prepared_chart: PreparedPlayChart,
    options: &PlaySessionOptions,
    chart_normalization_gain: f32,
    on_progress: impl FnMut(usize, usize),
    cancelled: impl Fn() -> bool + Sync,
) -> Result<PreloadedPlaySession> {
    let PreparedPlayChart {
        chart,
        skin_attempt,
        source_ln_profile,
        chart_length_ms,
        render_snapshot_cache,
        applied_arrange,
        score_key,
        assist_options,
        assist_runtime,
        score_save_disabled,
        opponent_chart,
        player2_assist,
        archive_resources,
        ir_source,
    } = prepared_chart;
    let sound_counts = sound_preload_counts(&chart);
    let audio_load_started_at = Instant::now();
    let (audio, sample_report) = build_audio_engine_for_chart_with_progress(
        &chart,
        options.sample_rate,
        on_progress,
        cancelled,
    )?;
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
        assist_options,
        assist_runtime,
        score_save_disabled,
        opponent_chart,
        player2_assist,
        archive_resources,
        ir_source,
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
    ir_source: Option<std::path::PathBuf>,
    pub(super) archive_resources: Option<Arc<bmz_song_resource::SongResourceSet>>,
    pub(super) chart: PlayableChart,
    pub(super) source_ln_profile: ChartLnProfile,
    pub(super) applied_arrange: AppliedArrange,
    pub(super) score_key: ScoreKey,
    pub(super) assist_runtime: bmz_gameplay::session::AssistRuntime,
    player2_assist: Option<bmz_gameplay::session::AssistRuntime>,
    pub(super) extra_note_start_id: Option<bmz_core::ids::NoteId>,
    pub(super) score_save_disabled: bool,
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
    source: std::path::PathBuf,
    import: ImportResult,
    legacy_source: LegacySource,
    archive_resources: Option<Arc<bmz_song_resource::SongResourceSet>>,
}

/// The values of a chart before the LR2 re-read, which the score key is made from. The library
/// DB (and so the select screen) keys scores by the chart as the ordinary load reads it.
#[derive(Debug, Clone, Copy)]
pub(super) struct LegacySourceKeys {
    key_mode: SourceKeyMode,
    ln_profile: ChartLnProfile,
    /// The sides whose S-RANDOM OpenLR2's note loop placed while the chart was re-read. BMZ does
    /// not arrange those sides again.
    placed_sides: [bool; 2],
    /// True only if the loader committed a placement that already swapped DP sides.
    dp_flipped: bool,
}

/// What `apply_legacy_source_timing` did to a chart.
#[derive(Debug, Clone, Copy)]
pub(super) enum LegacySource {
    /// Not LR2: the chart is as the ordinary load reads it.
    NotLegacy,
    /// LR2, but the chart keeps BMZ's clock (old PMS replays, or a revision before 8 with a
    /// dynamic `#CONDITIONAL`) and was not re-read.
    KeepsBmzClock,
    /// LR2, re-read with OpenLR2's clock, with the values of the chart before the re-read.
    Reread(LegacySourceKeys),
}

impl LegacySource {
    /// The sides whose S-RANDOM is already in the chart's lanes.
    fn placed_sides(self) -> [bool; 2] {
        match self {
            Self::Reread(keys) => keys.placed_sides,
            _ => [false; 2],
        }
    }
}

/// Resolve #RANDOM/#SWITCH and the archive generation once. Each player
/// receives the same SP source, then applies their own arrangement and AS.
fn transform_local_battle(
    mut import: ImportResult,
    legacy_source: LegacySource,
    options: &PlaySessionOptions,
) -> Result<(TransformedPlayChart, TransformedPlayChart)> {
    anyhow::ensure!(
        import.chart.source_key_mode().supports_local_battle()
            && options.battle_opponent.is_none()
            && options.replay_player.is_none()
            && !options.autoplay,
        "LOCAL BATTLE requires two human players on a 5K or 7K chart",
    );
    let player = options
        .local_battle
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("LOCAL BATTLE requires a second player"))?;
    // A score-dependent branch cannot select two different music timelines.
    // Keep the imported DEFAULT branch for both players, as in Practice.
    import.chart.metadata.conditional = None;
    let mut first = options.clone();
    first.score_save_disabled = true;
    first.double_option = DoubleOption::Off;
    first.key_mode_conversion = KeyModeConversionConfig::Off;
    // Resolve the trainer once. The applied 1P seed is retained for same-
    // arrangement retries and is the common seed for LN/mine/scroll assists.
    let assist_seed = effective_arrange_seed(
        import.chart.source_key_mode(),
        first.arrange,
        first.arrange_seed,
        first.random_trainer_seed,
        first.arrange_pattern.as_deref(),
    )
    .unwrap_or_else(generate_arrange_seed);
    first.arrange_seed = Some(assist_seed);
    first.bmz_modifier_seed.get_or_insert(assist_seed);
    // Each placement is a single play. Never feed the other player's
    // selection into LR2's unused second-side random draws.
    first.arrange_2p = ArrangeOption::Normal;
    first.arrange_seed_2p = None;
    first.s_random_scheme_2p = None;
    let mut primary = transform_chart_import_with_source(import.clone(), legacy_source, &first)?;
    let mut second = first;
    second.arrange = options.arrange_2p;
    second.assist.auto_scratch = player.auto_scratch;
    second.s_random_scheme = options.s_random_scheme_2p.unwrap_or(options.s_random_scheme);
    let same = second.arrange == options.arrange
        && (!matches!(second.arrange, ArrangeOption::SRandom | ArrangeOption::SRandomEx)
            || second.s_random_scheme == options.s_random_scheme);
    second.arrange_seed = if same { primary.applied_arrange.seed } else { options.arrange_seed_2p };
    if !same {
        second.arrange_pattern = None;
        second.random_trainer_seed = None;
    }
    let mut opponent = transform_chart_import_with_source(import, legacy_source, &second)?;
    primary.applied_arrange.arrange_2p = opponent.applied_arrange.arrange;
    primary.applied_arrange.seed_2p = opponent.applied_arrange.seed;
    primary.applied_arrange.s_random_scheme_2p = Some(opponent.applied_arrange.s_random_scheme);
    if let Some(pattern) = &opponent.applied_arrange.pattern {
        use bmz_gameplay::session::second_player_lane;
        let layout = primary.chart.layout_key_mode();
        let mut display = primary
            .applied_arrange
            .pattern
            .clone()
            .filter(|p| p.len() == layout.pattern_len())
            .unwrap_or_else(|| (0..layout.pattern_len() as u8).collect());
        for &lane in layout.active_lanes() {
            if let Some(&source) =
                pattern.get(lane.index()).and_then(|&n| Lane::ALL.get(n as usize))
            {
                display[second_player_lane(lane).index()] =
                    second_player_lane(source).index() as u8;
            }
        }
        primary.applied_arrange.local_display_pattern = Some(display);
    }
    // Only extra scratch sounds moved into BGM by 2P need to play alongside
    // the common track. Compare multiplicities so layered sounds are preserved.
    if player.auto_scratch {
        let mut music = std::collections::HashMap::new();
        for e in &primary.chart.bgm_events {
            *music.entry((e.time, e.sound)).or_insert(0usize) += 1;
        }
        opponent.chart.bgm_events.retain(|e| {
            let count = music.entry((e.time, e.sound)).or_default();
            if *count == 0 {
                true
            } else {
                *count -= 1;
                false
            }
        });
    } else {
        opponent.chart.bgm_events.clear();
    }
    Ok((primary, opponent))
}

/// Why a play cannot take OpenLR2's S-RANDOM placement, or `None` when nothing stops it.
/// The options OpenLR2 does not have, and the plays [`resolve_lr2_arrangement`] leaves to
/// the other rules, are not placed.
///
/// `strict`: the play reproduces a recorded placement.
fn lr2_placement_blocker(
    options: &PlaySessionOptions,
    applied: crate::play_key_modes::ResolvedKeyOptions,
    strict: bool,
) -> Option<&'static str> {
    if options.session_mode.is_practice() {
        return Some("practice");
    }
    let battle_presentation = applied.modes().has_display_only_opponent();
    // The BATTLE option copies the placed side to the other one, and a G-BATTLE without an
    // opponent chart copies it the same way (a copy that would drop a 2P RANDOM draw the
    // placement needs on replay). A G-BATTLE with an opponent chart plays the ordinary
    // single-play chart on its own side: the opponent's side is a separate chart.
    if applied.double_option().is_battle()
        || (battle_presentation && options.battle_opponent.is_none())
    {
        return Some("battle");
    }
    // A battle presentation turns the key mode conversion off for the played chart.
    // 7 to 9 keys moves the notes after they are arranged as 7 keys, so a recorded 7-key placement
    // is reproduced first and shown on 9 keys. A new play with it is not one OpenLR2 has.
    // The other conversions, and 9-key rules, are off for a replay.
    let shown_on_nine_keys = strict
        && applied.conversion() == KeyModeConversionConfig::SevenToNine
        && options.seven_to_nine_rule_mode == SevenToNineRuleMode::Keys7;
    if applied.conversion() != KeyModeConversionConfig::Off && !shown_on_nine_keys {
        return Some("key mode conversion");
    }
    if options.mirror_lr2_arrangement {
        return Some("mirrored copy");
    }
    None
}

/// The S-RANDOM OpenLR2 is asked to place for this play, and what the play needs of it.
struct Lr2PlacementRequest {
    placement: bmz_chart::import::openlr2::Lr2Placement,
    /// The sides OpenLR2 places (the S-RANDOM sides of the chart's key mode).
    sides: [bool; 2],
    /// A recorded `openlr2_v1`: a chart that cannot take the placement is an error, not a
    /// reason to arrange it another way.
    strict: bool,
}

/// Whether this play arranges its own side anew, so that it takes OpenLR2's S-RANDOM without a
/// record asking for it. What copies an arrangement or continues one (a replay, a same-arrange
/// retry, a copied rival chart) does not; a G-BATTLE that only takes the opponent's options, or
/// nothing, does. Whether the chart and options can take the placement is decided afterwards
/// ([`lr2_placement_blocker`]).
///
/// The S-RANDOM correction setting (`s_random_scheme`) is not consulted: OFF, 40MS and LM 120HZ
/// all take OpenLR2's placement. A change that keeps BMZ's S-RANDOM for some of them belongs here.
/// In a DP play with RANDOM on one side and S-RANDOM on the other it then also changes the RANDOM
/// side: the placement gives it LR2's lane table, while beside BMZ's S-RANDOM it is BMZ's RANDOM.
fn new_play_takes_lr2_placement(options: &PlaySessionOptions, key_mode: KeyMode) -> bool {
    options.lr2_placement == Lr2PlacementMode::Auto
        && options.replay_player.is_none()
        && !options.reuse_applied_arrangement
        && !options.mirror_lr2_arrangement
        && !options.legacy_arrange_seed
        && options.arrange_pattern.is_none()
        && options.lr2_seed.is_none()
        // The trainer seed is for 7K. It must not override a native PMS draw.
        && (key_mode == KeyMode::K9 || options.random_trainer_seed.is_none())
}

/// Decides whether OpenLR2's S-RANDOM places this play, from the options and the key mode LR2 reads
/// from the chart file.
fn lr2_placement_request(
    import: &ImportResult,
    options: &PlaySessionOptions,
    key_mode: KeyMode,
) -> Result<Option<Lr2PlacementRequest>> {
    // The local source must still be unshuffled when we split it. Apply
    // each side's S-RANDOM correction after the shared LR2 timing reread.
    if options.session_mode == SessionMode::LocalBattle {
        return Ok(None);
    }
    let double = key_mode.is_double();
    // The 2P option of a single play does not ask for the placement. Beside a placed 1P side it
    // takes draws: a RANDOM table first, S-RANDOM for the 2P notes the chart keeps.
    let second = if key_mode == KeyMode::K9 && options.course_blocks_pms_second {
        ArrangeOption::Normal
    } else {
        options.arrange_2p
    };
    let side_options = [options.arrange, second];
    let side_schemes =
        [options.s_random_scheme, options.s_random_scheme_2p.unwrap_or(options.s_random_scheme)];
    let is_s_random =
        [is_lr2_s_random(side_options[0]), double && is_lr2_s_random(side_options[1])];
    if !is_s_random.contains(&true) {
        return Ok(None);
    }
    let recorded: [bool; 2] = std::array::from_fn(|side| {
        is_s_random[side] && side_schemes[side] == SRandomScheme::OpenLr2V1
    });
    // A copied arrangement (a battle target's) asks for the placement but may do without it.
    let asks_recorded = recorded.contains(&true);
    let strict = asks_recorded && options.lr2_placement != Lr2PlacementMode::Copied;
    // A new play asks for the placement itself; anything that copies an arrangement or
    // continues one asks by its recorded scheme only.
    if !asks_recorded && !new_play_takes_lr2_placement(options, key_mode) {
        return Ok(None);
    }
    let fail = |reason: &str| -> Result<Option<Lr2PlacementRequest>> {
        if strict {
            bail!(
                "the recorded S-RANDOM placement of OpenLR2 (openlr2_v1) cannot be reproduced: {reason}"
            );
        }
        tracing::warn!(reason, "OpenLR2's S-RANDOM placement is not used; using BMZ's S-RANDOM");
        Ok(None)
    };
    // One loop places both sides, and its draws alternate by object: a mix of OpenLR2's placement
    // and another one on the two sides of a DP chart has no OpenLR2 equivalent.
    if asks_recorded && (0..2).any(|side| is_s_random[side] && !recorded[side]) {
        return fail("only one side of the chart records it");
    }
    let applied = options.key_options().resolve(SourceKeyMode::new(key_mode));
    if let Some(reason) = lr2_placement_blocker(options, applied, strict) {
        return fail(reason);
    }
    let Some(rng) = import.lr2_random_state.clone() else {
        return fail("no LR2 random seed");
    };
    let Some(plan) = lr2_arrange_plan(rng, applied, side_options[0], side_options[1]) else {
        return fail("the key mode or option has no OpenLR2 S-RANDOM");
    };
    Ok(Some(Lr2PlacementRequest { placement: plan.placement, sides: is_s_random, strict }))
}

/// A copied arrangement can record `openlr2_v1` for a play OpenLR2's loop did not place (it fell
/// back to BMZ's S-RANDOM). Such a side is arranged by BMZ and must not be recorded as OpenLR2's:
/// a replay or a retry would ask for a placement it cannot get. `None` when nothing changes.
fn without_unplaced_openlr2_scheme(
    options: &PlaySessionOptions,
    placed_sides: [bool; 2],
) -> Option<PlaySessionOptions> {
    let stale = |arrange: ArrangeOption, scheme: Option<SRandomScheme>, placed: bool| {
        is_lr2_s_random(arrange) && !placed && scheme == Some(SRandomScheme::OpenLr2V1)
    };
    let first = stale(options.arrange, Some(options.s_random_scheme), placed_sides[0]);
    let second = stale(options.arrange_2p, options.s_random_scheme_2p, placed_sides[1]);
    if !first && !second {
        return None;
    }
    let mut adjusted = options.clone();
    if first {
        adjusted.s_random_scheme = SRandomScheme::NoThresholdV1;
    }
    if second {
        adjusted.s_random_scheme_2p = Some(SRandomScheme::NoThresholdV1);
    }
    Some(adjusted)
}

/// Re-reads the chart with OpenLR2's clock under LR2. Returns what was done, and the
/// pre-re-read key values when the chart was re-read.
fn apply_legacy_source_timing(
    library_db: &LibraryDatabase,
    source: &crate::storage::library_db::ChartSource,
    import: &mut ImportResult,
    options: &PlaySessionOptions,
    verified_bytes: Option<&[u8]>,
) -> Result<LegacySource> {
    let registered = source.chart.source_key_mode().unwrap_or(import.chart.source_key_mode());
    let legacy = read_legacy_source(library_db, source, import, options, verified_bytes)?;
    // Use the profile tab selected in the library even when the chosen
    // branch or the LR2 reader changed the playable key count.
    import.chart.metadata.registered_key_mode =
        (registered != import.chart.source_key_mode()).then_some(registered);
    Ok(legacy)
}

fn read_legacy_source(
    library_db: &LibraryDatabase,
    source: &crate::storage::library_db::ChartSource,
    import: &mut ImportResult,
    options: &PlaySessionOptions,
    verified_bytes: Option<&[u8]>,
) -> Result<LegacySource> {
    if options.chart_rule() == RuleMode::Lr2 {
        let keys = LegacySourceKeys {
            key_mode: import.chart.source_key_mode(),
            ln_profile: ChartLnProfile::from_chart(&import.chart),
            placed_sides: [false; 2],
            dp_flipped: false,
        };
        if options.lr2_read_version.keeps_original_chart(&import.chart) {
            return Ok(LegacySource::KeepsBmzClock);
        }
        // Use the same revision that passed the first import's identity check.
        let owned_bytes;
        let bytes = if let Some(bytes) = verified_bytes {
            bytes
        } else {
            owned_bytes = source.locator()?.read_bytes()?;
            &owned_bytes
        };
        let (_, encoding) = library_db.chart_encoding(&source.chart.sha256)?;
        let random_source = bms_random_source_for_chart(options);
        // Only an S-RANDOM side asks for the placement; the key mode needs a read of the file.
        let mut request = if is_lr2_s_random(options.arrange) || is_lr2_s_random(options.arrange_2p)
        {
            let key_mode = options.lr2_read_version.play_key_mode(
                &import.chart,
                &source.path,
                bytes,
                &random_source,
                encoding,
            )?;
            lr2_placement_request(import, options, key_mode)?
        } else {
            None
        };
        if import.chart.metadata.conditional.is_some()
            && request.as_ref().is_some_and(|request| request.strict)
        {
            bail!(
                "the recorded S-RANDOM placement of OpenLR2 (openlr2_v1) needs a chart without dynamic branches"
            );
        }
        let outcome = options.lr2_read_version.read_placed(
            &mut import.chart,
            &source.path,
            bytes,
            &random_source,
            encoding,
            request.as_mut().map(|request| &mut request.placement),
        )?;
        let mut keys = keys;
        if let Some(request) = request {
            use bmz_chart::import::openlr2::PlacementOutcome;
            match outcome {
                PlacementOutcome::Placed => {
                    keys.placed_sides = request.sides;
                    keys.dp_flipped = request.placement.dp_flip;
                }
                other if request.strict => bail!(
                    "the recorded S-RANDOM placement of OpenLR2 (openlr2_v1) cannot be reproduced: {other:?}"
                ),
                other => tracing::warn!(
                    ?other,
                    "OpenLR2's S-RANDOM placement is not used; using BMZ's S-RANDOM"
                ),
            }
        }
        if bmz_chart::import::openlr2::keeps_bmz_clock(&import.chart) {
            return Ok(LegacySource::KeepsBmzClock);
        }
        return Ok(LegacySource::Reread(keys));
    }
    // OpenLR2's placement is part of the LR2 rule's chart load: a record of it needs that rule.
    // A copied arrangement (a battle target played under another rule) uses BMZ's own instead.
    let recorded_side = |arrange: ArrangeOption, scheme: Option<SRandomScheme>| {
        is_lr2_s_random(arrange) && scheme == Some(SRandomScheme::OpenLr2V1)
    };
    if recorded_side(options.arrange, Some(options.s_random_scheme))
        || recorded_side(options.arrange_2p, options.s_random_scheme_2p)
    {
        if options.lr2_placement != Lr2PlacementMode::Copied {
            bail!("the recorded S-RANDOM placement of OpenLR2 (openlr2_v1) needs the LR2 rule");
        }
        tracing::warn!("OpenLR2's S-RANDOM placement needs the LR2 rule; using BMZ's S-RANDOM");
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
    // Check the actual import before applying the previous arrangement or
    // publishing anything to the skin. The library ID can survive a rescan.
    if let Some(expected) = options.retry_chart_sha256 {
        anyhow::ensure!(
            import.chart.identity.file_sha256 == expected,
            "chart changed since the previous play; select the chart again"
        );
    }
    let legacy_source =
        apply_legacy_source_timing(library_db, &source, &mut import, options, verified_bytes)?;
    Ok(PlayChartImport { source: source.path, import, legacy_source, archive_resources })
}

#[cfg(test)]
pub(super) fn load_transformed_chart_for_play(
    library_db: &LibraryDatabase,
    chart_id: i64,
    options: &PlaySessionOptions,
) -> Result<TransformedPlayChart> {
    let loaded = load_source_chart_import_for_play(library_db, chart_id, options, true, None)?;
    transform_loaded_chart(loaded, options)
}

fn transform_loaded_chart(
    loaded: PlayChartImport,
    options: &PlaySessionOptions,
) -> Result<TransformedPlayChart> {
    let mut transformed =
        transform_chart_import_with_source(loaded.import, loaded.legacy_source, options)?;
    transformed.archive_resources = loaded.archive_resources;
    transformed.ir_source = Some(loaded.source);
    Ok(transformed)
}

fn transform_chart_import_with_source(
    import: ImportResult,
    legacy_source: LegacySource,
    options: &PlaySessionOptions,
) -> Result<TransformedPlayChart> {
    let mut import = import;
    if let Some(settings) =
        options.beatoraja_replay_layout.and_then(BeatorajaReplayLayout::modifiers)
    {
        settings.validate_chart(&import.chart)?;
    }
    if options.replay_player.is_some()
        && let Some(layout) = options.beatoraja_replay_layout
    {
        let source = import.chart.source_key_mode();
        if options.session_mode.is_battle() || options.battle_opponent.is_some() {
            bail!("converted beatoraja replay cannot be used for a battle session");
        }
        match layout {
            BeatorajaReplayLayout::SevenToNine { .. }
                if source != SourceKeyMode::K7
                    || options.key_mode_conversion != KeyModeConversionConfig::SevenToNine
                    || options.seven_to_nine_rule_mode != SevenToNineRuleMode::Keys9
                    || options.double_option != DoubleOption::Off =>
            {
                bail!("beatoraja 7-to-9 replay requires a 7K source chart and PMS input layout");
            }
            BeatorajaReplayLayout::DoubleMirror { .. }
                if !source.supports_battle() || !options.double_option.is_battle() =>
            {
                bail!("beatoraja DOUBLE MIRROR replay requires a 5K, 7K or 24K source chart");
            }
            _ => {}
        }
    }
    let lr2_seed = match bms_random_source_for_chart(options) {
        BmsRandomSource::Lr2Seed(seed) if import.lr2_random_state.is_some() => Some(seed),
        _ => None,
    };
    let placed_sides = legacy_source.placed_sides();
    let unplaced_options = without_unplaced_openlr2_scheme(options, placed_sides);
    let options = unplaced_options.as_ref().unwrap_or(options);
    // Kept to check the applied lanes against OpenLR2's draws (`lr2_placement_origin`).
    let lr2_rng = import.lr2_random_state.clone();
    let second_side_notes = import.chart.lane_notes.iter().enumerate().any(|(index, notes)| {
        KeyMode::K14.is_second_player(Lane::ALL[index])
            && notes.iter().any(|note| note.kind != NoteKind::Invisible)
    });
    let requested = options;
    let lr2_options = resolve_lr2_arrangement(&mut import, options, placed_sides);
    let options = lr2_options.as_ref().unwrap_or(options);
    if options.require_recorded_arrangement {
        // Only now do we know the layout of the selected branch and which sides
        // OpenLR2 placed. A fixed pattern cannot reproduce a per-note shuffle.
        let modes = options.key_options().resolve(import.chart.source_key_mode()).modes();
        let layout = modes.arrangement_layout();
        let fixed = options
            .arrange_pattern
            .as_deref()
            .and_then(|pattern| checked_lane_pattern(layout.raw(), pattern))
            .is_some();
        let missing = |arrange: ArrangeOption, seed: Option<i64>, placed: bool| {
            arrange.uses_seed() && !placed && seed.is_none() && (arrange.is_per_note() || !fixed)
        };
        if missing(options.arrange, options.arrange_seed, placed_sides[0])
            || (layout.is_double()
                && missing(options.arrange_2p, options.arrange_seed_2p, placed_sides[1]))
        {
            bail!("replay lacks a seed or pattern for its recorded arrangement");
        }
    }
    if let Some(branches) =
        options.replay_player.as_ref().and_then(|p| p.conditional_branches.as_deref())
    {
        crate::storage::replay::validate_conditional_branches(branches, &import.chart)?;
    }
    if import.chart.metadata.conditional.is_some()
        && let Some(replay) = &options.replay_player
    {
        let diagnostic = if replay.conditional_branches.is_some() {
            Some(
                "ED-rianの記録枝を復元します。Kaleidの評価記録がないため、元の結果は検証できません。",
            )
        } else if replay.branch_decisions.is_none() {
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
    // Dynamic branches rebuild the chart while it is played.
    if result.chart.metadata.conditional.is_none() {
        result.applied_arrange.lr2_placement = lr2_placement_origin(
            requested,
            &result.applied_arrange,
            legacy_source,
            lr2_rng,
            second_side_notes,
        );
    }
    // An explicit LR2-derived pattern that could not be converted overrides all side seeds.
    if lr2_seed.is_some() && options.arrange_pattern.is_some() {
        result.applied_arrange.seed = None;
        result.applied_arrange.seed_2p = None;
    }
    if let Some(program) = result.chart.metadata.conditional.take() {
        let mut program = (*program).clone();
        let mut branch_options = options.clone();
        // A lane seed can be drawn after applying the modifiers. Later branches
        // must start the same SCROLL → LN → MINE stream as the initial chart.
        branch_options.bmz_modifier_seed =
            result.applied_arrange.bmz_chart_modifiers.map(|m| m.seed);
        branch_options.arrange_seed = result.applied_arrange.seed;
        branch_options.arrange_seed_2p = result.applied_arrange.seed_2p;
        // The branches are read with OpenLR2's clock when the program took it.
        let branch_source =
            if program.uses_openlr2_clock() { legacy_source } else { LegacySource::NotLegacy };
        program.transform = Some(Arc::new(move |chart| {
            let import = ImportResult {
                chart: chart.clone(),
                warnings: Vec::new(),
                bms_random_choices: Vec::new(),
                bms_switch_choices: Vec::new(),
                lr2_random_state: None,
            };
            *chart = transform_chart_for_play(import, &branch_options, false, branch_source).chart;
        }));
        result.chart.metadata.conditional = Some(Arc::new(program));
    }
    Ok(result)
}

/// Whether the lanes applied to this play are those OpenLR2 draws from the recorded seed.
///
/// `requested` are the options before [`resolve_lr2_arrangement`], `rng` the sequence after the
/// chart's `#RANDOM`. A replay, a same-arrangement retry, a seed fixed from the command line, a
/// mirrored copy and the Random Trainer
/// are not new OpenLR2 plays. A copied rival arrangement is one only if it lands on the same lanes.
fn lr2_placement_origin(
    requested: &PlaySessionOptions,
    applied: &AppliedArrange,
    legacy_source: LegacySource,
    rng: Option<bmz_chart::lr2_random::Lr2Mt19937>,
    second_side_notes: bool,
) -> Lr2PlacementOrigin {
    let (Some(rng), Some(_), LegacySource::Reread(keys), Some(source)) =
        (rng, applied.lr2_seed, legacy_source, applied.source_key_mode)
    else {
        return Lr2PlacementOrigin::Unproven;
    };
    let key_mode = source.raw();
    if !matches!(key_mode, KeyMode::K5 | KeyMode::K7 | KeyMode::K10 | KeyMode::K14) {
        return Lr2PlacementOrigin::Unproven;
    }
    let double = key_mode.is_double();
    // OpenLR2 draws the 1P RANDOM table, then the 2P one, then places S-RANDOM. A 2P RANDOM
    // that a DP left behind therefore moves only a 1P S-RANDOM, which the seed and the sent
    // options (2P "normal") would not reproduce.
    if !double && is_lr2_s_random(applied.arrange) && requested.arrange_2p == ArrangeOption::Random
    {
        return Lr2PlacementOrigin::SingleSecondOption;
    }
    if !double && second_side_notes {
        return Lr2PlacementOrigin::SingleSecondNotes;
    }
    if requested.replay_player.is_some()
        || requested.reuse_applied_arrangement
        || requested.require_recorded_arrangement
        || requested.mirror_lr2_arrangement
        || requested.mirrored_copy
        || requested.seed_fixed
        || requested.battle_uses_stored_flip_seeds
        || requested.random_trainer_seed.is_some()
        || requested.legacy_arrange_seed
        || applied.legacy_seed
        || applied.double_option != DoubleOption::Off
        || applied.key_mode_converted()
    {
        return Lr2PlacementOrigin::Unproven;
    }
    let sides = [
        (ArrangeSide::P1, applied.arrange, Some(applied.s_random_scheme)),
        (ArrangeSide::P2, applied.arrange_2p, applied.s_random_scheme_2p),
    ];
    let sides = &sides[..if double { 2 } else { 1 }];
    let mut s_random = false;
    for (index, &(_, arrange, scheme)) in sides.iter().enumerate() {
        match arrange {
            ArrangeOption::Normal | ArrangeOption::Mirror | ArrangeOption::Random => {}
            ArrangeOption::SRandom
                if keys.placed_sides[index] && scheme == Some(SRandomScheme::OpenLr2V1) =>
            {
                s_random = true;
            }
            _ => return Lr2PlacementOrigin::Unproven,
        }
    }
    let arrange_2p = if double { applied.arrange_2p } else { ArrangeOption::Normal };
    let mut rng = rng;
    let expected = if s_random {
        let resolved = requested.key_options().resolve(source);
        match lr2_arrange_plan(rng, resolved, applied.arrange, arrange_2p) {
            Some(plan) => plan.pattern,
            None => return Lr2PlacementOrigin::Unproven,
        }
    } else if sides.iter().any(|&(_, arrange, _)| arrange == ArrangeOption::Random) {
        match lr2_random_arrange_pattern(&mut rng, key_mode, applied.arrange, arrange_2p) {
            Some(pattern) => Some(pattern),
            None => return Lr2PlacementOrigin::Unproven,
        }
    } else {
        let mut pattern: Vec<usize> = (0..LANE_COUNT).collect();
        for &(side, arrange, _) in sides {
            if arrange == ArrangeOption::Mirror {
                merge_lane_permutation(
                    &mut pattern,
                    &mirror_lane_permutation_for_side(key_mode, side),
                );
            }
        }
        Some(pattern.into_iter().take(key_mode.pattern_len()).map(|lane| lane as u8).collect())
    };
    let lanes = |pattern: Option<&[u8]>| match pattern {
        Some(pattern) => checked_lane_pattern(key_mode, pattern),
        None => Some((0..LANE_COUNT).collect()),
    };
    match (lanes(applied.pattern.as_deref()), lanes(expected.as_deref())) {
        (Some(applied), Some(expected)) if applied == expected => Lr2PlacementOrigin::OpenLr2,
        _ => Lr2PlacementOrigin::Unproven,
    }
}

fn is_lr2_pms(chart: &PlayableChart, options: &PlaySessionOptions) -> bool {
    use bmz_chart::{import::Lr2ReadVersion, model::ChartSourceFormat};
    chart.source_key_mode() == SourceKeyMode::K9
        && matches!(chart.metadata.source_format, ChartSourceFormat::Bms | ChartSourceFormat::Pms)
        && options.chart_rule() == RuleMode::Lr2
        && options.lr2_read_version == Lr2ReadVersion::Current
}

fn uses_pms_table(chart: &PlayableChart, options: &PlaySessionOptions) -> bool {
    is_lr2_pms(chart, options)
        && !options.course_blocks_pms_second
        && pms_shared_table(options.arrange, options.arrange_2p)
}

/// Resolves the LR2 lanes after the chart's `#RANDOM`, then applies those lanes through the
/// ordinary beatoraja option seeds. The LR2 seed remains available for branch resolution.
///
/// A side in `placed_sides` has its S-RANDOM in the chart already (OpenLR2's loop placed it). The
/// lanes of the other side then come from the same OpenLR2 draws that preceded that loop.
fn resolve_lr2_arrangement(
    import: &mut ImportResult,
    options: &PlaySessionOptions,
    placed_sides: [bool; 2],
) -> Option<PlaySessionOptions> {
    if options.reuse_applied_arrangement {
        return None;
    }
    // A layout chosen in the Random Trainer wins over LR2's lane draw, as in
    // the other rule modes. The LR2 seed still decides `#RANDOM`, and the
    // applied layout is saved with the replay.
    if options.random_trainer_seed.is_some()
        && options.arrange_pattern.is_none()
        && !is_lr2_pms(&import.chart, options)
    {
        return None;
    }
    let source = import.chart.source_key_mode();
    let key_mode = source.raw();
    let Some(mut rng) = import.lr2_random_state.take() else {
        // A copied BMZ arrangement can carry explicit branch choices in place
        // of an LR2 seed. Only now are the keys of the selected branch known.
        return options.mirror_lr2_arrangement.then(|| mirror_lr2_copy(key_mode, options.clone()));
    };
    let applied = options.key_options().resolve(source);
    if applied.double_option().is_battle() || applied.conversion() != KeyModeConversionConfig::Off {
        return None;
    }

    // Only current native PMS / DSC plays use the 2P setting on the 1P lanes.
    // A pre-9K replay, a conversion and a BMSON chart keep their former arrangement.
    let shared = uses_pms_table(&import.chart, options);
    let reserved = import.chart.metadata.lr2_pms_scratch
        && matches!(
            options.arrange,
            ArrangeOption::Normal | ArrangeOption::Mirror | ArrangeOption::Random
        );
    let second =
        if key_mode == KeyMode::K9 && !shared { ArrangeOption::Normal } else { options.arrange_2p };
    let mut resolved = options.clone();
    // An old MYBEST's branch uses the current seed. Drawing lanes from that
    // seed too would overwrite the two lane seeds saved by the EX attempt.
    let use_stored_seeds =
        options.battle_uses_stored_flip_seeds && applied.double_option() == DoubleOption::Flip;
    if resolved.arrange_pattern.is_none() && !use_stored_seeds {
        resolved.arrange_pattern = if placed_sides.contains(&true) {
            lr2_arrange_plan(rng.clone(), applied, options.arrange, options.arrange_2p)
                .and_then(|plan| plan.pattern)
        } else {
            lr2_random_arrange_pattern(&mut rng, key_mode, options.arrange, second)
        };
        let draws_lanes = options.arrange == ArrangeOption::Random
            || (key_mode.is_double() && options.arrange_2p == ArrangeOption::Random);
        if resolved.arrange_pattern.is_none() && draws_lanes && !placed_sides.contains(&true) {
            tracing::warn!(
                ?key_mode,
                "cannot reproduce LR2 RANDOM lanes here; using BMZ arrangement"
            );
        }
    }
    if (shared || reserved)
        && let Some(pattern) = resolved.arrange_pattern.as_mut()
        && checked_lane_pattern(key_mode, pattern).is_some()
    {
        if reserved && options.arrange_pattern.is_none() {
            // LR2 swaps its scratch with key 9 after shuffling a branch without DSC.
            // Keep the displaced key playable in the slot freed by that swap.
            let slot = pattern.iter().position(|&lane| lane == 9).expect("checked permutation");
            pattern.swap(9, slot);
        }
        // A pair of options need not be expressible by a single BMZ side seed.
        // Keep the exact lanes, including for a same-arrangement retry.
        if resolved.mirror_lr2_arrangement {
            pattern[1..=9].reverse();
        }
        resolved.random_trainer_seed = None;
        return Some(resolved);
    }
    if let Some(pattern) = resolved.arrange_pattern.as_deref() {
        // A placed side is NORMAL as far as the pattern goes.
        let seed_arrange = |arrange, placed| if placed { ArrangeOption::Normal } else { arrange };
        let arrange_1p = seed_arrange(resolved.arrange, placed_sides[0]);
        let arrange_2p = seed_arrange(resolved.arrange_2p, placed_sides[1]);
        // Found seeds are of the current scheme, which would move a per-note side that a legacy
        // seed placed.
        let keeps_legacy_seed = resolved.legacy_arrange_seed
            && (resolved.arrange.is_per_note()
                || (key_mode.is_double() && resolved.arrange_2p.is_per_note()));
        let found = (!keeps_legacy_seed)
            .then(|| {
                super::arrange_mirror::seeds_for_lane_pattern(
                    key_mode, arrange_1p, arrange_2p, pattern,
                )
            })
            .flatten();
        if let Some((seed, seed_2p)) = found {
            resolved.arrange_seed = seed.or(resolved.arrange_seed);
            resolved.arrange_seed_2p = seed_2p.or(resolved.arrange_seed_2p);
            resolved.legacy_arrange_seed = false;
        } else if !super::arrange_mirror::seeds_reproduce_lane_pattern(
            key_mode,
            arrange_1p,
            arrange_2p,
            resolved.arrange_seed,
            resolved.arrange_seed_2p,
            resolved.legacy_arrange_seed,
            pattern,
        ) {
            tracing::warn!(?key_mode, "no compatible seeds for the recorded LR2 lane pattern");
            return Some(resolved);
        }
        resolved.random_trainer_seed = None;
        resolved.arrange_pattern = None;
    }
    if resolved.mirror_lr2_arrangement {
        resolved = mirror_lr2_copy(key_mode, resolved);
    }
    Some(resolved)
}

fn mirror_lr2_copy(key_mode: KeyMode, mut resolved: PlaySessionOptions) -> PlaySessionOptions {
    if let Some(mirrored) = mirror_copied_arrangement(
        key_mode,
        &CopiedArrangement {
            arrange: resolved.arrange,
            arrange_2p: resolved.arrange_2p,
            double_option: resolved.double_option,
            seed: resolved.arrange_seed,
            seed_2p: resolved.arrange_seed_2p,
            legacy_seed: resolved.legacy_arrange_seed,
            pattern: resolved.arrange_pattern.as_deref(),
        },
    ) {
        resolved.arrange = mirrored.arrange;
        resolved.arrange_2p = mirrored.arrange_2p;
        resolved.arrange_seed = mirrored.seed;
        resolved.arrange_seed_2p = mirrored.seed_2p;
        resolved.arrange_pattern = mirrored.pattern;
        resolved.legacy_arrange_seed = false;
    }
    resolved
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

/// Whether no two notes of the lanes share an id.
fn note_ids_are_unique(chart: &PlayableChart) -> bool {
    let mut seen = std::collections::HashSet::new();
    chart.lane_notes.iter().flatten().all(|note| seen.insert(note.id))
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
            && matches!(
                chart.metadata.source_format,
                bmz_chart::model::ChartSourceFormat::Bms | bmz_chart::model::ChartSourceFormat::Pms
            ))
    {
        apply_start_note_margin(&mut chart);
    }
    let conditional_audio = (chart.metadata.conditional.is_some()
        || chart.metadata.conditional_revision != 0)
        .then(|| bmz_chart::conditional::ConditionalAudioKeys::capture(&chart));
    let source_key_mode = chart.source_key_mode();
    let key_options = options.key_options();
    let applied = key_options.resolve(source_key_mode);
    let battle_presentation = applied.modes().has_display_only_opponent();
    let key_mode_conversion = applied.conversion();
    let applied_double_option = applied.double_option();
    let seven_to_six = key_mode_conversion == KeyModeConversionConfig::SevenToSix;
    let seven_to_eight = key_mode_conversion == KeyModeConversionConfig::SevenToEight;
    let seven_to_nine = key_mode_conversion == KeyModeConversionConfig::SevenToNine;
    let sp_to_dp = key_mode_conversion == KeyModeConversionConfig::SpToDp;
    // Select knows the effective mode of a DSC chart. For other changes on reread, keep
    // the library's DOUBLE bucket and block score saving if the actual option differs.
    let key_double_option = match legacy_source {
        LegacySource::Reread(keys)
            if keys.key_mode != source_key_mode && source_key_mode != SourceKeyMode::K9 =>
        {
            key_options.resolve(keys.key_mode).double_option()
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
        options.chart_rule(),
    );
    apply_score_ln_policy_to_chart(ln_policy, &mut chart);
    // Capture the unmodified chart before an assist, beatoraja replay modifier
    // or change of layout can add or remove notes. Ordinary charts need no extra scan.
    let modifiers = options.beatoraja_replay_layout.and_then(BeatorajaReplayLayout::modifiers);
    if applied.modes().transformation() != KeyTransformation::Native
        || modifiers.is_some()
        || options.assist.auto_scratch
        || options.assist.extra_note_depth > 0
        || options.assist.long_note_mode != crate::config::profile_config::AssistLongNoteMode::Off
        || options.assist.mine_mode != crate::config::profile_config::AssistMineMode::Off
    {
        chart.metadata.source_note_counts = Some(bmz_gameplay::score::chart_note_counts(&chart));
    }
    // The upstream replay modifiers (including EXTRA NOTE) run on the original
    // layout, before DOUBLE MIRROR, FLIP, RANDOM and 7 -> 9.
    let modifier_seed = options.bmz_modifier_seed.or(options.arrange_seed).unwrap_or(0);
    let mut assist_runtime = if let Some(settings) = modifiers {
        settings.apply(&mut chart, options.assist)
    } else {
        crate::assist::apply_chart_assists(&mut chart, options.assist, modifier_seed)
    };
    // A side OpenLR2's loop placed is NORMAL for BMZ's arrangement.
    let placed_sides = legacy_source.placed_sides();
    let arrange = if placed_sides[0] {
        ArrangeOption::Normal
    } else if seven_to_six || seven_to_eight {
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
    // Select the same BGM additions before either side changes the free slots.
    let extra_before_battle =
        applied_double_option.is_battle() || options.session_mode == SessionMode::LocalBattle;
    let mut extra_note_start_id = if extra_before_battle && modifiers.is_none() {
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
    // D-BATTLE and BATTLE AS copy the first side to the second with the ordinary copy, invisible
    // notes included, so the copy comes before the invisible notes are taken off.
    let lr2 = options.chart_rule() == RuleMode::Lr2;
    let copy_before_take = lr2 && applied_double_option.is_battle();
    if copy_before_take {
        apply_double_option(&mut chart, applied_double_option);
    }
    let kept_invisible = lr2.then(|| take_invisible_notes(&mut chart));
    // An unavailable placement returns the unflipped chart. In that case
    // FLIP still runs here, just as it does for old BMZ S-RANDOM replays.
    let flipped_in_loader = matches!(legacy_source, LegacySource::Reread(keys) if keys.dp_flipped);
    if !copy_before_take && !flipped_in_loader {
        apply_double_option(&mut chart, applied_double_option);
    }
    if BeatorajaReplayLayout::auto_scratch_before_random(
        options.beatoraja_replay_layout,
        applied_double_option,
    ) {
        // beatoraja ModeModifier runs AutoplayModifier before side RANDOM.
        // Remove the display dummies too, so per-note shuffles see free lanes.
        let lanes = chart.metadata.key_modes.auto_scratch_lanes();
        crate::assist::move_auto_scratch_notes_to_background(&mut chart, lanes);
        for lane in lanes {
            chart.lane_notes[lane.index()].retain(|note| note.kind == NoteKind::Invisible);
        }
        chart.long_notes.retain(|pair| !lanes.contains(&pair.lane));
    }
    let duplicate_primary_for_battle = key_mode_conversion == KeyModeConversionConfig::Off
        && battle_presentation
        && options.battle_opponent.is_none();
    let second_arrange = if placed_sides[1]
        || matches!(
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
    applied_arrange.requested_keys = Some(RequestedKeyOptions {
        key_mode_conversion: options.key_mode_conversion,
        seven_to_nine_pattern: options.seven_to_nine_pattern,
        seven_to_nine_type: options.seven_to_nine_type,
        seven_to_nine_rule_mode: options.seven_to_nine_rule_mode,
        double_option: options.double_option,
    });
    // The placed sides are recorded as the S-RANDOM they are, with the scheme that tells a
    // replay or a retry to ask OpenLR2's loop for them again.
    if placed_sides[0] {
        applied_arrange.arrange = options.arrange;
        applied_arrange.s_random_scheme = SRandomScheme::OpenLr2V1;
    }
    if placed_sides[1] {
        applied_arrange.arrange_2p = options.arrange_2p;
        applied_arrange.s_random_scheme_2p = Some(SRandomScheme::OpenLr2V1);
    }
    // The pattern of a play with a placed side holds the other side's lanes only.
    if placed_sides.contains(&true) && applied_arrange.pattern.is_some() {
        applied_arrange.pattern_is_partial = true;
    }
    // OpenLR2 draws for the 2P side of a single play too: the RANDOM table before its loop, and
    // S-RANDOM for each 2P object the chart keeps. A replay needs the option to place the same
    // 1P lanes. H-RANDOM has no counterpart in LR2: it counts as NORMAL there, draws nothing and
    // is not recorded, like the 2P options that take no draws.
    // The second PMS option also changes the first side when it replaces the table.
    let shared_table = uses_pms_table(&chart, options) && options.arrange_pattern.is_some();
    let single_second_draws = shared_table
        || (placed_sides[0]
            && !source_key_mode.is_double()
            && if source_key_mode == SourceKeyMode::K9 {
                !options.course_blocks_pms_second
                    && matches!(options.arrange_2p, ArrangeOption::Mirror | ArrangeOption::Random)
            } else {
                options.arrange_2p == ArrangeOption::Random || is_lr2_s_random(options.arrange_2p)
            });
    if single_second_draws {
        applied_arrange.draws_for_2p = true;
        applied_arrange.arrange_2p = options.arrange_2p;
        if is_lr2_s_random(options.arrange_2p) {
            applied_arrange.s_random_scheme_2p = Some(SRandomScheme::OpenLr2V1);
        }
    }
    if let Some(taken) = kept_invisible {
        restore_invisible_notes(&mut chart, taken);
    }
    let mut first_player_before_copy = None;
    if duplicate_primary_for_battle {
        first_player_before_copy = Some((
            chart.total_notes,
            bmz_gameplay::score::scored_head_count_excluding_lanes(
                &chart,
                &second_player_lane_mask(chart.layout_key_mode()),
            ),
        ));
        // Arrange the 1P chart first, then clone that resolved placement to
        // 2P. Applying arrange_2p independently made G-BATTLE's opponent fall
        // in NORMAL while the player used RANDOM/MIRROR.
        debug_assert!(
            !applied_arrange.draws_for_2p,
            "OpenLR2 places no play that copies its own side (`lr2_placement_blocker`)"
        );
        apply_battle_double_option(&mut chart, KeyTransformation::OpponentBattle);
        applied_arrange.arrange_2p = applied_arrange.arrange;
        applied_arrange.seed_2p = applied_arrange.seed;
        applied_arrange.s_random_scheme_2p = Some(applied_arrange.s_random_scheme);
    }
    // No separate 2P assist applies to a shared table or to draws on behalf of 1P.
    let assist_arrange_2p =
        if single_second_draws { ArrangeOption::Normal } else { applied_arrange.arrange_2p };
    crate::assist::merge_arrange_assist_level(
        &mut assist_runtime,
        applied_arrange.arrange,
        assist_arrange_2p,
    );
    if seven_to_nine {
        let timing = match options.beatoraja_replay_layout {
            Some(BeatorajaReplayLayout::SevenToNine { threshold_ms, .. }) => {
                seven_to_nine::ScratchTiming::Beatoraja(threshold_ms)
            }
            _ => seven_to_nine::ScratchTiming::Native(
                options.h_random_threshold_ms.unwrap_or(DEFAULT_H_RANDOM_THRESHOLD_MS),
            ),
        };
        seven_to_nine::convert(
            &mut chart,
            options.seven_to_nine_pattern,
            options.seven_to_nine_type,
            timing,
            options.seven_to_nine_rule_mode,
        );
    }
    if !extra_before_battle && modifiers.is_none() {
        extra_note_start_id = crate::assist::apply_extra_note_assist(
            &mut chart,
            options.assist,
            &mut assist_runtime,
            battle_presentation,
        );
    }
    // LR2oraja Endless Dream と同じく全譜面オプションの後で判定し、配置で
    // スクラッチへ移ったノーツも自動演奏の対象として数える。
    let auto_scratch_lanes = auto_scratch_chart_lanes(options, applied.modes());
    if !applied_double_option.is_battle() && !auto_scratch_lanes.is_empty() {
        let assisted = crate::assist::merge_auto_scratch_assist_level(
            &mut assist_runtime,
            &mut chart,
            auto_scratch_lanes,
            options.chart_rule(),
        );
        applied_arrange.auto_scratch_applied = assisted;
    }
    applied_arrange.double_option = applied_double_option;
    applied_arrange.bms_random_choices = import.bms_random_choices;
    applied_arrange.bmz_chart_modifiers =
        modifiers.is_none().then(|| RecordedBmzModifiers::capture(options.assist, modifier_seed));
    applied_arrange.bms_switch_choices = import.bms_switch_choices;
    applied_arrange.key_mode_conversion = key_mode_conversion;
    applied_arrange.seven_to_nine_pattern = options.seven_to_nine_pattern;
    applied_arrange.seven_to_nine_type = options.seven_to_nine_type;
    applied_arrange.seven_to_nine_rule_mode = options.seven_to_nine_rule_mode;
    if seven_to_nine || applied_double_option.is_battle() || modifiers.is_some() {
        applied_arrange.beatoraja_replay_layout = options.beatoraja_replay_layout;
    }
    applied_arrange.freq_semitones = options.freq_semitones;
    applied_arrange.freq_audio_mode = options.freq_audio_mode;
    let conversion_persistence_disabled = applied_arrange.score_persistence_disabled();
    // Kaleidの実効機能は譜面の内容で決め、自動演奏用のダミー化を含めない。
    chart.metadata.kaleid.effective = bmz_chart::kaleid::features_for_chart(&chart);

    let mut transformed = TransformedPlayChart {
        player2_assist: None,
        ir_source: None,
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
    };
    // Practice must cut and arrange the primary chart before adding display-only lanes.
    if battle_presentation
        && !options.session_mode.is_practice()
        && options.battle_opponent.is_some()
        && let Some(opponent) = options.opponent_chart.as_deref()
    {
        if options.session_mode == SessionMode::GBattle {
            // Copy the player's placement before AUTO SCRATCH removes zones and makes
            // dummies. EXTRA NOTE belongs only to 1P. The opponent judges its own chart.
            let mut display = transformed.chart.clone();
            if let Some(first) = transformed.extra_note_start_id {
                for notes in &mut display.lane_notes {
                    notes.retain(|note| note.id < first);
                }
            }
            apply_battle_opponent_chart(&mut transformed.chart, &display);
        } else {
            apply_battle_opponent_chart(&mut transformed.chart, opponent);
        }
    }
    let chart = &mut transformed.chart;
    crate::assist::move_auto_scratch_notes_to_background(chart, auto_scratch_lanes);
    if let Some((total, heads)) = first_player_before_copy {
        // The copy is not the first player's: its count is the one before the copy plus what the
        // assists added to or took from the first player's lanes.
        let heads_now = bmz_gameplay::score::scored_head_count_excluding_lanes(
            chart,
            &second_player_lane_mask(chart.layout_key_mode()),
        );
        chart.metadata.battle_first_player_total =
            Some((i64::from(total) + i64::from(heads_now) - i64::from(heads)).max(0) as u32);
    }
    debug_assert!(note_ids_are_unique(chart), "a play preparation made two notes with one id");
    if let Some(keys) = conditional_audio {
        keys.apply(chart);
    }
    transformed
}

/// 譜面上で自動演奏にするスクラッチレーン。
///
/// BATTLE ASはリプレイ再生でも両側を自動演奏する。beatorajaのDOUBLE MIRROR AUTOは
/// 配置前に処理済みなので再度掛けない。単体のAUTO SCRATCHは、リプレイの
/// キーログと食い違うため再生では掛けない。G-BATTLEの2P側は相手の表示用なので含めない。
fn auto_scratch_chart_lanes(options: &PlaySessionOptions, modes: PlayKeyModes) -> &'static [Lane] {
    if matches!(options.beatoraja_replay_layout, Some(BeatorajaReplayLayout::DoubleMirror { .. })) {
        &[]
    } else if matches!(
        modes.transformation(),
        KeyTransformation::DoubleBattle { auto_scratch: true }
    ) || (options.assist.auto_scratch && options.replay_player.is_none())
    {
        modes.auto_scratch_lanes()
    } else {
        &[]
    }
}

pub(super) fn effective_arrange_seed(
    key_mode: SourceKeyMode,
    arrange: ArrangeOption,
    arrange_seed: Option<i64>,
    random_trainer_seed: Option<i64>,
    recorded_pattern: Option<&[u8]>,
) -> Option<i64> {
    if key_mode == SourceKeyMode::K7
        && arrange == ArrangeOption::Random
        && recorded_pattern.is_none()
    {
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
    pub identity: bmz_core::chart::ChartIdentity,
    pub total_notes: u32,
    pub ln_mode: Option<LongNoteMode>,
    pub source_ln_profile: ChartLnProfile,
    pub kaleid: bmz_chart::kaleid::KaleidProvenance,
}

pub fn scored_chart_metrics_from_prepared(prepared: &PreparedPlayChart) -> ScoredChartMetrics {
    ScoredChartMetrics {
        identity: prepared.chart.identity.clone(),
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
    let legacy_source =
        apply_legacy_source_timing(library_db, &source, &mut import, options, None)?;
    let imported = transform_chart_import_with_source(import, legacy_source, options)?;
    Ok(ScoredChartMetrics {
        identity: imported.chart.identity.clone(),
        total_notes: scored_note_count(&imported.chart),
        ln_mode: played_ln_mode(imported.source_ln_profile, imported.score_key.ln_policy),
        source_ln_profile: imported.source_ln_profile,
        kaleid: imported.chart.metadata.kaleid.clone(),
    })
}

fn source_hidden_notes(chart: &PlayableChart) -> std::collections::HashSet<NoteId> {
    chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|note| note.kind == NoteKind::Invisible)
        .map(|note| note.id)
        .collect()
}

fn prepare_practice_opponent(
    chart: &mut PlayableChart,
    opponent: &mut BattleOpponentOptions,
    property: &PracticeProperty,
) {
    let ghost = opponent
        .ghost
        .take()
        .and_then(|judges| bmz_gameplay::session::BattleGhost::new(chart, judges));
    let hidden = source_hidden_notes(chart);
    let (start, end) = property.section();
    // Freeze the initial DEFAULT branch like the primary chart. Keep the
    // opponent's original placement, rank and replay input clock.
    chart.metadata.conditional = None;
    bmz_chart::practice::apply_practice_section(chart, start, end);
    // The opponent projection does not have the primary chart's hidden-note mask.
    for notes in &mut chart.lane_notes {
        notes.retain(|note| note.kind != NoteKind::Invisible || hidden.contains(&note.id));
    }
    opponent.ghost = ghost.map(|ghost| ghost.judges_for_section(chart));
}

pub fn build_practice_prepared_from_preloaded(
    mut preloaded: PreloadedPlaySession,
    profile: &ProfileConfig,
    property: &PracticeProperty,
    mut options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
) -> PreparedPlaySession {
    let mut chart = (*preloaded.chart).clone();
    apply_practice_property(&mut chart, property);
    let double_option = if property.dp_flip && chart.layout_key_mode().is_double() {
        DoubleOption::Flip
    } else {
        DoubleOption::Off
    };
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
    if let (Some(other), Some(opponent)) =
        (&mut preloaded.opponent_chart, &mut options.battle_opponent)
    {
        let mut section = other.clone();
        prepare_practice_opponent(Arc::make_mut(&mut section), opponent, property);
        apply_battle_opponent_chart(&mut chart, &section);
        if let Some(player) = &mut opponent.replay_player {
            // Keep the source placements for the replay judge. Practice uses
            // the same frozen branch for the judge and the visible section.
            if other.metadata.conditional.is_some() {
                Arc::make_mut(other).metadata.conditional = None;
            }
            let (start, end) = property.section();
            player.set_practice_section(other, section, start..end);
        } else {
            *other = section;
        }
    }
    preloaded.apply_loaded_chart(&mut options);
    applied_arrange.double_option = double_option;
    applied_arrange.key_mode_conversion = preloaded.applied_arrange.key_mode_conversion;
    applied_arrange.seven_to_nine_pattern = preloaded.applied_arrange.seven_to_nine_pattern;
    applied_arrange.seven_to_nine_type = preloaded.applied_arrange.seven_to_nine_type;
    applied_arrange.seven_to_nine_rule_mode = preloaded.applied_arrange.seven_to_nine_rule_mode;
    applied_arrange.beatoraja_replay_layout = preloaded.applied_arrange.beatoraja_replay_layout;
    applied_arrange.bmz_chart_modifiers = preloaded.applied_arrange.bmz_chart_modifiers;
    applied_arrange.freq_audio_mode = options.freq_audio_mode;
    options.session_mode = SessionMode::Practice;
    crate::assist::merge_arrange_assist_level(
        &mut options.assist_runtime,
        applied_arrange.arrange,
        applied_arrange.arrange_2p,
    );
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
    let score_save_disabled = options.score_save_disabled;
    let playback_rate_percent = options.playback_rate_percent;
    let mut session =
        build_game_session_with_input_backend(Arc::new(chart), profile, options, input_backend);
    install_chart_normalization(
        &mut session,
        &mut preloaded.audio,
        preloaded.chart_normalization_gain,
    );
    // A start value shared with another rule is above some maximums here. Each gauge,
    // including the other GAS members, limits it to its own maximum.
    apply_practice_start_gauge(&mut session.gauge, property.start_gauge);
    let mut render_snapshot_cache =
        crate::screens::play_snapshot::PlayRenderSnapshotCache::from_chart(&session.chart);
    render_snapshot_cache.skin_chart = Arc::clone(&preloaded.render_snapshot_cache.skin_chart);
    session.practice_source_hidden_notes = Some(Arc::new(source_hidden_notes(&preloaded.chart)));
    let mut skin_attempt = preloaded.skin_attempt;
    skin_attempt.ghost_display = profile.play.ghost_display.min(3);
    skin_attempt.session_mode_index =
        Some(crate::skin_extension::session_mode_index(SessionMode::Practice));
    skin_attempt.keys = applied_arrange.skin_keys(session.key_modes());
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
        assist_options: preloaded.assist_options,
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
        ir_source: preloaded.ir_source,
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

fn install_chart_normalization(session: &mut GameSession, audio: &mut AudioEngine, gain: f32) {
    session.audio_mix.chart_normalization_gain = gain;
    audio.set_chart_limiter_enabled(session.audio_mix.normalize_chart_volume);
}

impl PreloadedPlaySession {
    fn apply_loaded_chart(&self, options: &mut PlaySessionOptions) {
        options.score_save_disabled |= self.score_save_disabled;
        options.double_option = self.applied_arrange.double_option;
        options.assist_runtime = self.assist_runtime;
        options.player2_assist = self.player2_assist;
        options.opponent_chart.clone_from(&self.opponent_chart);
    }

    pub(crate) fn prepare_replay_presses(
        &self,
        profile: &ProfileConfig,
        options: &mut PlaySessionOptions,
        cancelled: impl Fn() -> bool,
    ) -> Result<()> {
        let mut preview = options.clone();
        self.apply_loaded_chart(&mut preview);
        let presses = super::build::replay_press_preview(
            Arc::clone(&self.chart),
            profile,
            preview,
            cancelled,
        )
        .ok_or_else(|| anyhow::anyhow!("replay input preview cancelled"))?;
        options.replay_player.as_mut().unwrap().display_presses = Some(presses);
        Ok(())
    }
}

pub fn build_prepared_play_session_from_preloaded(
    mut preloaded: PreloadedPlaySession,
    profile: &ProfileConfig,
    mut options: PlaySessionOptions,
    input_backend: Box<dyn InputBackend>,
) -> PreparedPlaySession {
    preloaded.apply_loaded_chart(&mut options);
    let target_option = options.target;
    let resolved_target = options.resolved_target.clone();
    let practice_mode = options.session_mode.is_practice();
    let score_save_disabled = options.score_save_disabled;
    let playback_rate_percent = options.playback_rate_percent;
    // A cached retry chart keeps its arrangement but plays at this start's FREQ.
    let mut applied_arrange = preloaded.applied_arrange;
    applied_arrange.freq_semitones = options.freq_semitones;
    applied_arrange.freq_audio_mode = options.freq_audio_mode;
    let replay = options.replay_player.is_some();
    let mut seek_options = (!options.session_mode.is_practice()
        && ((options.viewer_replay_seek && replay)
            || (profile.play.playback_seek_controls
                && (replay || options.autoplay || options.session_mode.primary_autoplay()))))
    .then(|| Box::new(options.clone()));
    let session =
        build_game_session_with_input_backend(preloaded.chart, profile, options, input_backend);
    if let Some(replay) = seek_options.as_mut().and_then(|options| options.replay_player.as_mut())
        && let Some(player) = &session.replay_player
    {
        replay.display_presses.clone_from(&player.display_presses);
    }
    let mut session = session;
    install_chart_normalization(
        &mut session,
        &mut preloaded.audio,
        preloaded.chart_normalization_gain,
    );
    let mut skin_attempt = preloaded.skin_attempt;
    skin_attempt.ghost_display = profile.play.ghost_display.min(3);
    skin_attempt.keys = applied_arrange.skin_keys(session.key_modes());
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
        assist_options: preloaded.assist_options,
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
        ir_source: preloaded.ir_source,
    }
}

pub(super) fn load_or_compute_chart_normalization_gain(
    library_db: &LibraryDatabase,
    chart_id: i64,
    chart: &PlayableChart,
    audio: &AudioEngine,
    battle_presentation: bool,
    archive_source: bool,
) -> Result<f32> {
    let output_rate = audio.output_sample_rate();
    let mut rates = chart.sounds.iter().filter_map(|sound| {
        let sample = audio.samples.get(sound.id)?;
        (sample.frame_count() != 0).then(|| sample.sample_rate())
    });
    let first_rate = rates.next().unwrap_or(output_rate);
    let mut mixed_rates = false;
    let mut at_output_rate = first_rate == output_rate;
    for rate in rates {
        mixed_rates |= rate != first_rate;
        at_output_rate &= rate == output_rate;
    }
    // A uniform source-rate bank need not be analyzed at an upsampled output
    // rate. Keep a 44.1 kHz floor when the output allows it for K weighting.
    // Mixed banks still use the output grid and rate-aware voices.
    let analysis_rate =
        if mixed_rates { output_rate } else { first_rate.max(44_100).min(output_rate) };

    // Archive media can change without changing the chart hash. The legacy DB
    // analysis has no resource generation, so only reuse it for native charts.
    if !archive_source
        && let Some(analysis) =
            library_db.chart_normalization_analysis_with_legacy(chart_id, at_output_rate)?
    {
        return Ok(play_normalization_gain_for_analysis(LoudnessAnalysis {
            loudness_lufs: analysis.loudness_lufs,
            short_term_lufs: analysis.short_term_lufs,
            peak_abs: analysis.sample_peak,
        }));
    }

    // Playback mutes display-only opponent lanes. Analyze the same audible
    // chart, while preserving genuine DP/BATTLE option notes and all BGM.
    let mut audible_chart;
    let chart = if battle_presentation {
        audible_chart = chart.clone();
        let excluded = second_player_lane_mask(chart.layout_key_mode());
        for (index, notes) in audible_chart.lane_notes.iter_mut().enumerate() {
            if excluded[index] {
                notes.clear();
            }
        }
        &audible_chart
    } else {
        chart
    };
    let Some(analysis) = analyze_chart_loudness(chart, &audio.samples, analysis_rate) else {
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
    let chart_normalization_gain = play_normalization_gain_for_analysis(analysis);
    tracing::info!(
        chart_id,
        loudness_lufs = stored.loudness_lufs,
        short_term_lufs = stored.short_term_lufs,
        sample_peak = stored.sample_peak,
        chart_normalization_gain,
        analysis_rate,
        persisted = !archive_source,
        "computed chart volume normalization analysis"
    );
    Ok(chart_normalization_gain)
}

#[cfg(test)]
mod lr2_placement_tests {
    //! OpenLR2's S-RANDOM placement as the play loader asks for it: a fresh play records
    //! `openlr2_v1`, a replay or a retry asks for the same placement again, and what OpenLR2 does
    //! not place keeps BMZ's own S-RANDOM.
    use super::*;

    mod dp_flip;

    /// A 7-key chart with notes on all keys and the scratch at distinct measures, and one chord.
    const TEXT: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00313:01\n#00414:01\n\
        #00515:01\n#00618:01\n#00719:01\n#00811:0101\n#00912:0101\n#01013:01010101\n\
        #01116:01010101\n#01215:0101\n";
    const DP_TEXT: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00112:01\n#00121:01\n#00122:01\n\
        #00211:0101\n#00221:0101\n#00313:01\n#00323:01\n";

    fn registered_bms(text: &str) -> (tempfile::TempDir, LibraryDatabase, i64) {
        use crate::storage::import::import_chart_file;
        use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("placement.bms");
        std::fs::write(&path, text).unwrap();
        let mut library = LibraryDatabase::open(std::path::Path::new(":memory:")).unwrap();
        run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let chart_id = import_chart_file(&mut library, &path, None, None, 0).unwrap().chart_id;
        (dir, library, chart_id)
    }

    fn read(text: &str, options: &PlaySessionOptions) -> Result<TransformedPlayChart> {
        let (_dir, library, chart_id) = registered_bms(text);
        let (source, mut import) =
            library.load_chart_source_bytes(chart_id, bms_random_source_for_chart(options))?;
        let legacy_source =
            apply_legacy_source_timing(&library, &source, &mut import, options, None)?;
        transform_chart_import_with_source(import, legacy_source, options)
    }

    fn fresh(arrange: ArrangeOption) -> PlaySessionOptions {
        PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            arrange,
            lr2_placement: Lr2PlacementMode::Auto,
            bms_random_seed: Some(1234),
            ..Default::default()
        }
    }

    /// `(lane, time)` of every note, in lane order.
    fn lanes(chart: &PlayableChart) -> Vec<(usize, TimeUs)> {
        chart
            .lane_notes
            .iter()
            .enumerate()
            .flat_map(|(lane, notes)| notes.iter().map(move |note| (lane, note.time)))
            .collect()
    }

    fn recorded_from(applied: &AppliedArrange) -> PlaySessionOptions {
        PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            arrange: applied.arrange,
            arrange_2p: applied.arrange_2p,
            s_random_scheme: applied.s_random_scheme,
            s_random_scheme_2p: applied.s_random_scheme_2p,
            lr2_seed: applied.lr2_seed,
            ..Default::default()
        }
    }

    /// What a submission may trust: only lanes OpenLR2 itself would draw from the recorded seed.
    #[test]
    fn only_a_placement_openlr2_draws_from_the_seed_is_marked_openlr2() {
        let origin = |text: &str, options: &PlaySessionOptions| {
            read(text, options).unwrap().applied_arrange.lr2_placement
        };
        for arrange in [
            ArrangeOption::Normal,
            ArrangeOption::Mirror,
            ArrangeOption::Random,
            ArrangeOption::SRandom,
        ] {
            assert_eq!(origin(TEXT, &fresh(arrange)), Lr2PlacementOrigin::OpenLr2, "{arrange:?}");
            let double = PlaySessionOptions { arrange_2p: arrange, ..fresh(arrange) };
            assert_eq!(origin(DP_TEXT, &double), Lr2PlacementOrigin::OpenLr2, "DP {arrange:?}");
        }

        let random = fresh(ArrangeOption::Random);
        let applied = read(TEXT, &random).unwrap().applied_arrange;
        // A copy that lands on the same lanes is OpenLR2's; a mirrored one is not.
        for (options, expected) in [
            (
                PlaySessionOptions { mirrored_copy: true, ..random.clone() },
                Lr2PlacementOrigin::Unproven,
            ),
            (
                PlaySessionOptions { seed_fixed: true, ..random.clone() },
                Lr2PlacementOrigin::Unproven,
            ),
            (
                PlaySessionOptions { reuse_applied_arrangement: true, ..random.clone() },
                Lr2PlacementOrigin::Unproven,
            ),
            (
                PlaySessionOptions { random_trainer_seed: Some(1), ..random.clone() },
                Lr2PlacementOrigin::Unproven,
            ),
            (
                PlaySessionOptions { arrange_pattern: applied.pattern.clone(), ..random.clone() },
                Lr2PlacementOrigin::OpenLr2,
            ),
            (
                PlaySessionOptions { arrange_2p: ArrangeOption::Mirror, ..random.clone() },
                Lr2PlacementOrigin::OpenLr2,
            ),
            // The 2P RANDOM table is drawn before S-RANDOM places the notes.
            (
                PlaySessionOptions {
                    arrange_2p: ArrangeOption::Random,
                    ..fresh(ArrangeOption::SRandom)
                },
                Lr2PlacementOrigin::SingleSecondOption,
            ),
            (
                PlaySessionOptions {
                    arrange_2p: ArrangeOption::Mirror,
                    ..fresh(ArrangeOption::SRandom)
                },
                Lr2PlacementOrigin::OpenLr2,
            ),
        ] {
            assert_eq!(origin(TEXT, &options), expected);
        }
        let second_side = format!("{TEXT}#00221:01\n#00321:01\n");
        let marked = read(&second_side, &random).unwrap();
        if marked.applied_arrange.source_key_mode.map(SourceKeyMode::raw) == Some(KeyMode::K7) {
            assert_eq!(marked.applied_arrange.lr2_placement, Lr2PlacementOrigin::SingleSecondNotes);
        }
        let beatoraja = PlaySessionOptions { rule_mode: RuleMode::Beatoraja, ..random };
        assert_eq!(origin(TEXT, &beatoraja), Lr2PlacementOrigin::Unproven);
    }

    /// OpenLR2 draws the 1P table before the 2P one, so the 2P option a DP left behind does not
    /// change what a single play gets on 1P.
    #[test]
    fn the_2p_option_does_not_change_the_1p_lanes_of_a_single_play() {
        for arrange in [ArrangeOption::Normal, ArrangeOption::Mirror, ArrangeOption::Random] {
            for seed in [1, 1234, 32_767] {
                let options = |arrange_2p| PlaySessionOptions {
                    arrange_2p,
                    bms_random_seed: Some(seed),
                    ..fresh(arrange)
                };
                let base = read(TEXT, &options(ArrangeOption::Normal)).unwrap();
                for second in [
                    ArrangeOption::Mirror,
                    ArrangeOption::Random,
                    ArrangeOption::SRandom,
                    ArrangeOption::RandomEx,
                ] {
                    let played = read(TEXT, &options(second)).unwrap();
                    let case = format!("{arrange:?} {second:?} {seed}");
                    assert_eq!(lanes(&played.chart), lanes(&base.chart), "{case}");
                    assert_eq!(
                        played.applied_arrange.lr2_placement,
                        Lr2PlacementOrigin::OpenLr2,
                        "{case}"
                    );
                }
            }
        }
    }

    /// `--seed` chooses the placement, as a same-layout retry does.
    #[test]
    fn a_seed_fixed_from_the_command_line_is_not_a_new_openlr2_play() {
        use crate::config::app_config::AppConfig;
        use crate::screens::play_start::{PlayStartOptions, play_session_options_from_start};

        let mut start = PlayStartOptions {
            arrange: ArrangeOption::Random,
            lr2_placement: Lr2PlacementMode::Auto,
            ..Default::default()
        };
        start.fix_seed(42);
        let options = PlaySessionOptions {
            rule_mode: RuleMode::Lr2,
            ..play_session_options_from_start(&AppConfig::default(), start)
        };
        let applied = read(TEXT, &options).unwrap().applied_arrange;
        assert_eq!(applied.lr2_seed, Some(42));
        assert_eq!(applied.lr2_placement, Lr2PlacementOrigin::Unproven);
    }

    #[test]
    fn a_fresh_lr2_s_random_play_records_openlr2_v1_and_places_the_notes() {
        let placed = read(TEXT, &fresh(ArrangeOption::SRandom)).unwrap();
        let normal = read(TEXT, &fresh(ArrangeOption::Normal)).unwrap();
        assert_eq!(placed.applied_arrange.arrange, ArrangeOption::SRandom);
        assert_eq!(placed.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(placed.applied_arrange.lr2_seed, Some(1234));
        assert_eq!(placed.chart.lane_notes.iter().map(Vec::len).sum::<usize>(), 21);
        assert_ne!(lanes(&placed.chart), lanes(&normal.chart));
        // The scratch is not touched by S-RANDOM; the note count per time is unchanged.
        let scratch_times = |chart: &PlayableChart| {
            chart.lane_notes[Lane::Scratch.index()].iter().map(|note| note.time).collect::<Vec<_>>()
        };
        assert_eq!(scratch_times(&placed.chart), scratch_times(&normal.chart));
    }

    /// A chart whose `#CONDITIONAL` program the import dropped: the 7-key note of the unselected
    /// `#IF 1` is in the program, so the play is 5K while the scan of the whole file says 7K. The
    /// 2P RANDOM table drawn before the placement takes its draws by key mode, so the loader must
    /// prepare the placement with the key mode of the play.
    #[test]
    fn a_dropped_program_is_prepared_with_the_key_mode_it_is_played_in() {
        let notes: String = (1..=12).map(|m| format!("#{m:03}11:01\n#{m:03}12:0001\n")).collect();
        let with = |branch: &str| {
            format!("#BPM 120\n#WAV01 a.wav\n{notes}#RANDOM 2\n#IF 1\n{branch}#ENDIF\n#ENDRANDOM\n")
        };
        let fixed = with("");
        let dropped = with("#CONDITIONAL 1.9\n#WHEN SCORE>=0\n#02018:01\n#ENDCONDITIONAL\n");
        for seed in 1..40 {
            let options = PlaySessionOptions {
                arrange_2p: ArrangeOption::Random,
                bms_random_seed: Some(seed),
                ..fresh(ArrangeOption::SRandom)
            };
            let expected = read(&fixed, &options).unwrap();
            let played = read(&dropped, &options).unwrap();
            assert_eq!(played.chart.layout_key_mode().raw(), KeyMode::K5, "seed {seed}");
            assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
            assert_eq!(lanes(&played.chart), lanes(&expected.chart), "seed {seed}");
        }
    }

    /// The S-RANDOM correction does not change a new LR2 play: OFF, 40MS and LM 120HZ all take
    /// OpenLR2's placement.
    #[test]
    fn every_s_random_correction_takes_the_openlr2_placement_in_a_new_play() {
        use crate::config::profile_config::SRandomCorrectionConfig;
        let base = read(TEXT, &fresh(ArrangeOption::SRandom)).unwrap();
        for correction in [
            SRandomCorrectionConfig::Lr2,
            SRandomCorrectionConfig::Beatoraja,
            SRandomCorrectionConfig::Lm120Hz,
        ] {
            let options = PlaySessionOptions {
                s_random_scheme: SRandomScheme::from_correction(correction),
                ..fresh(ArrangeOption::SRandom)
            };
            let played = read(TEXT, &options).unwrap();
            assert_eq!(
                played.applied_arrange.s_random_scheme,
                SRandomScheme::OpenLr2V1,
                "{correction:?}"
            );
            assert_eq!(lanes(&played.chart), lanes(&base.chart), "{correction:?}");
        }
    }

    /// A replay recorded with the correction OFF before OpenLR2's placement (BMZ's own
    /// S-RANDOM without a threshold) is played with that scheme.
    #[test]
    fn a_replay_recorded_with_the_correction_off_keeps_its_bmz_scheme() {
        let recorded = read(
            TEXT,
            &PlaySessionOptions {
                s_random_scheme: SRandomScheme::NoThresholdV1,
                arrange_seed: Some(7),
                lr2_placement: Lr2PlacementMode::Recorded,
                ..fresh(ArrangeOption::SRandom)
            },
        )
        .unwrap();
        let applied = &recorded.applied_arrange;
        assert_eq!(applied.s_random_scheme, SRandomScheme::NoThresholdV1);
        let mut replay = crate::storage::replay::ReplayFile::new(
            [0; 32],
            0,
            None,
            applied.arrange,
            applied.seed,
            applied.pattern.clone(),
            Vec::new(),
        )
        .with_seed_scheme(crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1)
        .with_s_random_schemes(applied.s_random_scheme, applied.s_random_scheme_2p);
        replay.lr2_seed = applied.lr2_seed;
        let mut start = crate::screens::play_start::PlayStartOptions {
            lr2_placement: Lr2PlacementMode::Auto,
            ..Default::default()
        };
        crate::screens::play_start::apply_replay(&mut start, &replay).unwrap();
        let mut options = crate::screens::play_start::play_session_options_from_start(
            &crate::config::app_config::AppConfig::default(),
            start,
        );
        options.rule_mode = RuleMode::Lr2;
        let replayed = read(TEXT, &options).unwrap();
        assert_eq!(replayed.applied_arrange.s_random_scheme, SRandomScheme::NoThresholdV1);
        assert_eq!(lanes(&replayed.chart), lanes(&recorded.chart));
        let new_play = read(TEXT, &fresh(ArrangeOption::SRandom)).unwrap();
        assert_ne!(lanes(&replayed.chart), lanes(&new_play.chart));
    }

    #[test]
    fn a_replay_asks_for_the_recorded_placement_and_gets_the_same_lanes() {
        let placed = read(TEXT, &fresh(ArrangeOption::SRandom)).unwrap();
        let replayed = read(TEXT, &recorded_from(&placed.applied_arrange)).unwrap();
        assert_eq!(lanes(&replayed.chart), lanes(&placed.chart));
        assert_eq!(replayed.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
    }

    #[test]
    fn s_random_ex_places_the_scratch_with_the_same_loop() {
        let placed = read(TEXT, &fresh(ArrangeOption::SRandomEx)).unwrap();
        assert_eq!(placed.applied_arrange.arrange, ArrangeOption::SRandomEx);
        assert_eq!(placed.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        let replayed = read(TEXT, &recorded_from(&placed.applied_arrange)).unwrap();
        assert_eq!(lanes(&replayed.chart), lanes(&placed.chart));
    }

    /// OpenLR2 draws the RANDOM table of the 2P side of a single play too, before its S-RANDOM
    /// loop (`LR2_bmsload.cpp`, the `keymode == 7 || 14` branch for each player), so a 2P RANDOM
    /// moves the draws the loop takes; every other 2P option draws nothing.
    #[test]
    fn a_single_play_random_second_side_draws_its_table_before_the_placement() {
        let base = read(TEXT, &fresh(ArrangeOption::SRandom)).unwrap();
        let random_2p = PlaySessionOptions {
            arrange_2p: ArrangeOption::Random,
            ..fresh(ArrangeOption::SRandom)
        };
        let drawn = read(TEXT, &random_2p).unwrap();
        assert_ne!(lanes(&drawn.chart), lanes(&base.chart));
        assert_eq!(drawn.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        // The replay records the 2P option, and places the same lanes from it.
        assert_eq!(drawn.applied_arrange.arrange_2p, ArrangeOption::Random);
        let replayed = read(TEXT, &recorded_from(&drawn.applied_arrange)).unwrap();
        assert_eq!(lanes(&replayed.chart), lanes(&drawn.chart));
        // Without the 2P option a replay would place the other lanes: it is what is recorded.
        let without = PlaySessionOptions {
            arrange_2p: ArrangeOption::Normal,
            ..recorded_from(&drawn.applied_arrange)
        };
        assert_eq!(lanes(&read(TEXT, &without).unwrap().chart), lanes(&base.chart));
        // The other options of the 2P side draw nothing on a chart without 2P notes and are not
        // recorded (S-RANDOM is: it draws for the 2P notes a chart keeps).
        for other in [ArrangeOption::Normal, ArrangeOption::Mirror, ArrangeOption::RRandom] {
            let read = read(
                TEXT,
                &PlaySessionOptions { arrange_2p: other, ..fresh(ArrangeOption::SRandom) },
            )
            .unwrap();
            assert_eq!(lanes(&read.chart), lanes(&base.chart), "{other:?}");
            assert_eq!(read.applied_arrange.arrange_2p, ArrangeOption::Normal, "{other:?}");
        }
    }

    /// The shared oracle cases `srandom_{7k,5k}_p2_random` (`scripts/legacy-compare/cases`): a
    /// single-play S-RANDOM with a RANDOM 2P side. Their `expected.csv` is OpenLR2's own output
    /// with every lane pressed at every note, so its judgements list where each note landed. The
    /// player's lane plan (`lr2_arrange_plan`) must put the notes on the same lanes, and the
    /// legacy_compare example (which runs the same cases) agrees with the same file.
    #[test]
    fn the_player_places_the_shared_single_play_random_second_side_cases_as_openlr2_does() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/legacy-compare/cases");
        for (name, key_mode) in
            [("srandom_7k_p2_random", KeyMode::K7), ("srandom_5k_p2_random", KeyMode::K5)]
        {
            let dir = root.join(name);
            let text = std::fs::read_to_string(dir.join("chart.bms")).unwrap();
            let case: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(dir.join("case.json")).unwrap())
                    .unwrap();
            assert_eq!(case["arrange"], 3, "{name}");
            assert_eq!(case["arrange_2p"], 2, "{name}");
            let options = |arrange_2p| PlaySessionOptions {
                arrange_2p,
                bms_random_seed: Some(case["seed"].as_u64().unwrap()),
                ..fresh(ArrangeOption::SRandom)
            };
            let mut expected: Vec<(usize, i64)> = std::fs::read_to_string(dir.join("expected.csv"))
                .unwrap()
                .lines()
                .filter_map(|line| {
                    let field: Vec<&str> = line.split(',').collect();
                    (field[0] == "J")
                        .then(|| (field[2].parse().unwrap(), field[1].parse().unwrap()))
                })
                .collect();
            expected.sort();
            let placed = |arrange_2p| {
                let read = read(&text, &options(arrange_2p)).unwrap();
                assert_eq!(read.chart.layout_key_mode().raw(), key_mode, "{name}");
                assert_eq!(
                    read.applied_arrange.s_random_scheme,
                    SRandomScheme::OpenLr2V1,
                    "{name}"
                );
                let mut lanes: Vec<(usize, i64)> = lanes(&read.chart)
                    .into_iter()
                    .map(|(lane, time)| (lane, time.0 / 1000))
                    .collect();
                lanes.sort();
                lanes
            };
            assert_eq!(placed(ArrangeOption::Random), expected, "{name}");
            // The 2P draw is what the case is about: without it the lanes are others.
            assert_ne!(placed(ArrangeOption::Normal), expected, "{name}");
        }
    }

    /// A 2P note under a `#RANDOM` branch stays in the chart LR2 plays as 7 keys.
    const SECOND_SIDE_TEXT: &str = "#BPM 120\n#WAV01 a.wav\n#RANDOM 2\n#IF 2\n#00121:01\n\
        #ENDIF\n#ENDRANDOM\n#00219:01\n#00311:01\n";

    fn both(first: ArrangeOption, second: ArrangeOption, seed: u64) -> PlaySessionOptions {
        PlaySessionOptions { arrange_2p: second, bms_random_seed: Some(seed), ..fresh(first) }
    }

    fn placed_at(chart: &PlayableChart) -> Vec<(Lane, i64)> {
        let mut notes: Vec<_> =
            lanes(chart).into_iter().map(|(lane, time)| (Lane::ALL[lane], time.0)).collect();
        notes.sort_by_key(|&(_, time)| time);
        notes
    }

    /// The replay of `applied`, and a same-arrange retry of it, play the lanes of `chart`.
    fn check_replay_and_retry(text: &str, played: &TransformedPlayChart) {
        let applied = &played.applied_arrange;
        let replayed = read(text, &recorded_from(applied)).unwrap();
        assert_eq!(lanes(&replayed.chart), lanes(&played.chart), "replay");
        assert_eq!(replayed.applied_arrange.arrange_2p, applied.arrange_2p);
        let retry =
            PlaySessionOptions { reuse_applied_arrangement: true, ..recorded_from(applied) };
        let retried = read(text, &retry).unwrap();
        assert_eq!(lanes(&retried.chart), lanes(&played.chart), "retry");
        assert_eq!(retried.applied_arrange.arrange_2p, applied.arrange_2p);
    }

    /// OpenLR2's note loop does not look at the key mode: a 2P S-RANDOM of a single play draws
    /// for the 2P notes the chart keeps, before the later 1P notes. Seed 1 draws 6, 0, 0.
    #[test]
    fn a_single_play_s_random_second_side_draws_for_the_notes_it_keeps() {
        let options = both(ArrangeOption::SRandom, ArrangeOption::SRandom, 1);
        let played = read(SECOND_SIDE_TEXT, &options).unwrap();
        assert_eq!(played.chart.layout_key_mode().raw(), KeyMode::K7);
        assert_eq!(
            placed_at(&played.chart),
            [(Lane::Key14, 2_000_000), (Lane::Key1, 4_000_000), (Lane::Key1, 6_000_000)]
        );
        assert_eq!(played.applied_arrange.arrange_2p, ArrangeOption::SRandom);
        assert_eq!(played.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        let normal =
            read(SECOND_SIDE_TEXT, &both(ArrangeOption::SRandom, ArrangeOption::Normal, 1))
                .unwrap();
        assert_eq!(
            placed_at(&normal.chart),
            [(Lane::Key8, 2_000_000), (Lane::Key7, 4_000_000), (Lane::Key1, 6_000_000)]
        );
    }

    #[test]
    fn a_single_play_s_random_second_side_is_replayed_and_retried_the_same() {
        let options = both(ArrangeOption::SRandom, ArrangeOption::SRandom, 1);
        let played = read(SECOND_SIDE_TEXT, &options).unwrap();
        assert_eq!(placed_at(&played.chart)[1], (Lane::Key1, 4_000_000));
        check_replay_and_retry(SECOND_SIDE_TEXT, &played);
        // The record is needed: without the 2P option the 1P notes move.
        let without = PlaySessionOptions {
            arrange_2p: ArrangeOption::Normal,
            ..recorded_from(&played.applied_arrange)
        };
        let without = read(SECOND_SIDE_TEXT, &without).unwrap();
        assert_eq!(placed_at(&without.chart)[1], (Lane::Key7, 4_000_000));
    }

    /// S-RANDOM-EX on either side. A 2P S-RANDOM-EX of a single play does not change how the
    /// played side is placed, so it is not an assist.
    #[test]
    fn a_single_play_s_random_ex_second_side_draws_with_the_scratch() {
        // The 1P note of 4,000ms goes on the scratch when the 1P side is S-RANDOM-EX.
        for (first, second, at_4000) in [
            (ArrangeOption::SRandom, ArrangeOption::SRandomEx, Lane::Key1),
            (ArrangeOption::SRandomEx, ArrangeOption::SRandom, Lane::Scratch),
            (ArrangeOption::SRandomEx, ArrangeOption::SRandomEx, Lane::Scratch),
        ] {
            let played = read(SECOND_SIDE_TEXT, &both(first, second, 1)).unwrap();
            assert_eq!(
                placed_at(&played.chart),
                [(Lane::Key14, 2_000_000), (at_4000, 4_000_000), (Lane::Key1, 6_000_000)],
                "{first:?} {second:?}"
            );
            assert_eq!(played.applied_arrange.arrange_2p, second, "{first:?} {second:?}");
            check_replay_and_retry(SECOND_SIDE_TEXT, &played);
            let normal = read(SECOND_SIDE_TEXT, &both(first, ArrangeOption::Normal, 1)).unwrap();
            assert_eq!(
                played.assist_runtime.level, normal.assist_runtime.level,
                "{first:?} {second:?}"
            );
        }
    }

    #[test]
    fn a_five_key_single_play_s_random_second_side_draws_for_its_notes() {
        let text = SECOND_SIDE_TEXT.replace("#00219:01", "#00215:01");
        let seed = (1..100)
            .find(|&seed| {
                let drawn = both(ArrangeOption::SRandom, ArrangeOption::SRandom, seed);
                let normal = both(ArrangeOption::SRandom, ArrangeOption::Normal, seed);
                let drawn = placed_at(&read(&text, &drawn).unwrap().chart);
                let normal = placed_at(&read(&text, &normal).unwrap().chart);
                drawn.len() == 3 && drawn[1..] != normal[1..]
            })
            .expect("a seed whose 1P lanes the 2P draw moves");
        let played =
            read(&text, &both(ArrangeOption::SRandom, ArrangeOption::SRandom, seed)).unwrap();
        assert_eq!(played.chart.layout_key_mode().raw(), KeyMode::K5);
        assert_eq!(played.applied_arrange.arrange_2p, ArrangeOption::SRandom);
        assert_eq!(seed, 1);
        assert_eq!(
            placed_at(&played.chart),
            [(Lane::Key12, 2_000_000), (Lane::Key1, 4_000_000), (Lane::Key1, 6_000_000)]
        );
        check_replay_and_retry(&text, &played);
    }

    #[test]
    fn a_single_play_s_random_second_side_changes_nothing_without_second_side_notes() {
        let base = read(TEXT, &fresh(ArrangeOption::SRandom)).unwrap();
        for second in [ArrangeOption::SRandom, ArrangeOption::SRandomEx] {
            let options =
                PlaySessionOptions { arrange_2p: second, ..fresh(ArrangeOption::SRandom) };
            let played = read(TEXT, &options).unwrap();
            assert_eq!(lanes(&played.chart), lanes(&base.chart), "{second:?}");
            assert_eq!(played.applied_arrange.arrange_2p, second);
        }
    }

    /// Without S-RANDOM on the played side the 2P S-RANDOM is not reproduced (a known
    /// difference: it does not change the 1P lanes).
    #[test]
    fn a_single_play_second_side_s_random_alone_is_not_placed() {
        for first in [ArrangeOption::Normal, ArrangeOption::Mirror, ArrangeOption::Random] {
            let played = read(SECOND_SIDE_TEXT, &both(first, ArrangeOption::SRandom, 1)).unwrap();
            assert_ne!(
                played.applied_arrange.s_random_scheme,
                SRandomScheme::OpenLr2V1,
                "{first:?}"
            );
            assert_eq!(played.applied_arrange.arrange_2p, ArrangeOption::Normal, "{first:?}");
            assert_eq!(placed_at(&played.chart)[0], (Lane::Key8, 2_000_000), "{first:?}");
        }
    }

    /// A side OpenLR2 placed beside a fixed side: the recorded pattern is the fixed side's only.
    #[test]
    fn a_placed_side_beside_a_fixed_side_records_a_partial_pattern() {
        for (first, second) in [
            (ArrangeOption::SRandom, ArrangeOption::Random),
            (ArrangeOption::Random, ArrangeOption::SRandom),
        ] {
            let played = read(DP_TEXT, &both(first, second, 1234)).unwrap();
            let applied = &played.applied_arrange;
            assert!(applied.pattern.is_some(), "{first:?} {second:?}");
            assert!(applied.pattern_is_partial, "{first:?} {second:?}");
        }
        let both_placed =
            read(DP_TEXT, &both(ArrangeOption::SRandom, ArrangeOption::SRandom, 1234)).unwrap();
        assert!(both_placed.applied_arrange.pattern.is_none());
    }

    /// A RANDOM-EX 2P side of a single play is not reproduced: BMZ's own S-RANDOM places it.
    #[test]
    fn a_single_play_random_ex_second_side_falls_back_to_the_bmz_s_random() {
        let read = read(
            TEXT,
            &PlaySessionOptions {
                arrange_2p: ArrangeOption::RandomEx,
                arrange_seed: Some(7),
                ..fresh(ArrangeOption::SRandom)
            },
        )
        .unwrap();
        assert_ne!(read.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(read.applied_arrange.arrange, ArrangeOption::SRandom);
    }

    /// The 2P side of a 5-key chart draws its table as well.
    #[test]
    fn a_five_key_play_random_second_side_draws_its_table_too() {
        let text = "#BPM 120\n#WAV01 a.wav\n#PLAYER 1\n#00111:01\n#00212:01\n#00313:01\n\
            #00414:01\n#00515:01\n#00611:0101\n#00712:0101\n#00813:01010101\n#00914:0101\n\
            #01015:01010101\n#01111:01\n#01212:01\n";
        let base = read(text, &fresh(ArrangeOption::SRandom)).unwrap();
        let drawn = read(
            text,
            &PlaySessionOptions {
                arrange_2p: ArrangeOption::Random,
                ..fresh(ArrangeOption::SRandom)
            },
        )
        .unwrap();
        assert_eq!(base.chart.layout_key_mode().raw(), KeyMode::K5);
        assert_eq!(drawn.applied_arrange.arrange_2p, ArrangeOption::Random);
        let replayed = read(text, &recorded_from(&drawn.applied_arrange)).unwrap();
        assert_eq!(lanes(&replayed.chart), lanes(&drawn.chart));
    }

    /// The arrangement seed of a copied rival (KEY7 RIVALCHART) does not decide an LR2 S-RANDOM
    /// play: OpenLR2's placement comes from this play's LR2 seed, as the LR2 RANDOM lanes do.
    #[test]
    fn a_rival_chart_s_random_seed_does_not_decide_the_openlr2_placement() {
        let own = read(TEXT, &fresh(ArrangeOption::SRandom)).unwrap();
        for rival_seed in [1, 99, 123_456] {
            let copied = read(
                TEXT,
                &PlaySessionOptions {
                    arrange_seed: Some(rival_seed),
                    ..fresh(ArrangeOption::SRandom)
                },
            )
            .unwrap();
            assert_eq!(lanes(&copied.chart), lanes(&own.chart), "{rival_seed}");
            assert_eq!(copied.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        }
    }

    /// A copied arrangement (a battle target's) that asks for OpenLR2's placement where this play
    /// cannot take it falls back to BMZ's S-RANDOM, and is not recorded as OpenLR2's.
    #[test]
    fn a_copied_placement_that_cannot_be_reproduced_falls_back_to_the_bmz_s_random() {
        let placed = read(TEXT, &fresh(ArrangeOption::SRandom)).unwrap();
        let copied = || PlaySessionOptions {
            lr2_placement: Lr2PlacementMode::Copied,
            arrange_seed: Some(7),
            ..recorded_from(&placed.applied_arrange)
        };
        // The same options place the chart as OpenLR2 does when nothing stops them.
        let same = read(TEXT, &copied()).unwrap();
        assert_eq!(lanes(&same.chart), lanes(&placed.chart));
        assert_eq!(same.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        let bmz = |options: &PlaySessionOptions| {
            let read = read(
                TEXT,
                &PlaySessionOptions {
                    lr2_placement: Lr2PlacementMode::Recorded,
                    s_random_scheme: SRandomScheme::NoThresholdV1,
                    ..options.clone()
                },
            )
            .unwrap();
            lanes(&read.chart)
        };
        for options in [
            PlaySessionOptions { mirror_lr2_arrangement: true, ..copied() },
            PlaySessionOptions {
                key_mode_conversion: KeyModeConversionConfig::SevenToNine,
                ..copied()
            },
            PlaySessionOptions { rule_mode: RuleMode::Beatoraja, ..copied() },
        ] {
            let read = read(TEXT, &options).unwrap();
            assert_ne!(read.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
            assert_eq!(read.applied_arrange.arrange, ArrangeOption::SRandom);
            if !options.key_mode_conversion.applies_to(SourceKeyMode::K7) {
                assert_eq!(lanes(&read.chart), bmz(&options));
            }
        }
        // The same requests are errors for a recorded (not copied) arrangement.
        assert!(
            read(
                TEXT,
                &PlaySessionOptions {
                    mirror_lr2_arrangement: true,
                    ..recorded_from(&placed.applied_arrange)
                }
            )
            .is_err()
        );
    }

    #[test]
    fn dp_places_both_sides_with_one_loop_and_replays_it() {
        let options = PlaySessionOptions {
            arrange_2p: ArrangeOption::SRandom,
            ..fresh(ArrangeOption::SRandom)
        };
        let placed = read(DP_TEXT, &options).unwrap();
        assert_eq!(placed.chart.layout_key_mode().raw(), KeyMode::K10);
        assert_eq!(placed.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(placed.applied_arrange.s_random_scheme_2p, Some(SRandomScheme::OpenLr2V1));
        let replayed = read(DP_TEXT, &recorded_from(&placed.applied_arrange)).unwrap();
        assert_eq!(lanes(&replayed.chart), lanes(&placed.chart));
    }

    #[test]
    fn out_of_scope_plays_keep_the_bmz_s_random_and_do_not_record_openlr2_v1() {
        let beatoraja =
            PlaySessionOptions { rule_mode: RuleMode::Beatoraja, ..fresh(ArrangeOption::SRandom) };
        let read_beatoraja = read(TEXT, &beatoraja).unwrap();
        assert_ne!(read_beatoraja.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        let old = PlaySessionOptions {
            lr2_placement: Lr2PlacementMode::Recorded,
            s_random_scheme: SRandomScheme::Lm120HzV1,
            lr2_seed: Some(5),
            ..fresh(ArrangeOption::SRandom)
        };
        let old_read = read(TEXT, &old).unwrap();
        assert_eq!(old_read.applied_arrange.s_random_scheme, SRandomScheme::Lm120HzV1);
    }

    #[test]
    fn pms_blocked_draw_discards_the_partial_result_and_rejects_a_strict_replay() {
        let mut text = String::from("#BPM 120\n#WAV01 a.wav\n#FP/DSC\n");
        for channel in [56, 51, 52, 53, 54, 55, 58, 59, 66] {
            text.push_str(&format!("#001{channel}:01000001\n"));
        }
        text.push_str("#00111:00000100\n");
        let options = PlaySessionOptions { arrange_seed: Some(7), ..fresh(ArrangeOption::SRandom) };
        let blocked = read(&text, &options).unwrap();
        assert_eq!(blocked.chart.source_key_mode(), SourceKeyMode::K9);
        assert_eq!(blocked.chart.long_notes.len(), 9);
        let bmz = read(
            &text,
            &PlaySessionOptions { lr2_placement: Lr2PlacementMode::Recorded, ..options.clone() },
        )
        .unwrap();
        assert_ne!(blocked.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(blocked.applied_arrange.seed, bmz.applied_arrange.seed);
        assert_eq!(lanes(&blocked.chart), lanes(&bmz.chart));
        let strict = PlaySessionOptions {
            lr2_seed: Some(1234),
            lr2_placement: Lr2PlacementMode::Recorded,
            s_random_scheme: SRandomScheme::OpenLr2V1,
            ..options
        };
        let err = read(&text, &strict).err().expect("unavailable recorded placement");
        assert!(err.to_string().contains("WouldNotTerminate"), "{err:#}");
    }

    #[test]
    fn a_recorded_placement_that_cannot_be_reproduced_is_an_error() {
        let placed = read(TEXT, &fresh(ArrangeOption::SRandom)).unwrap();
        for (conversion, rule, reproduced) in [
            // The 7-key placement is reproduced, then shown on 9 keys.
            (KeyModeConversionConfig::SevenToNine, SevenToNineRuleMode::Keys7, true),
            (KeyModeConversionConfig::SevenToNine, SevenToNineRuleMode::Keys9, false),
            (KeyModeConversionConfig::SevenToSix, SevenToNineRuleMode::Keys7, false),
            (KeyModeConversionConfig::SevenToEight, SevenToNineRuleMode::Keys7, false),
            (KeyModeConversionConfig::SpToDp, SevenToNineRuleMode::Keys7, false),
        ] {
            let mut options = recorded_from(&placed.applied_arrange);
            options.key_mode_conversion = conversion;
            options.seven_to_nine_rule_mode = rule;
            assert_eq!(read(TEXT, &options).is_ok(), reproduced, "{conversion:?} {rule:?}");
        }
        // Without the LR2 rule the chart is not re-read, so the placement cannot be asked for.
        let mut other_rule = recorded_from(&placed.applied_arrange);
        other_rule.rule_mode = RuleMode::Beatoraja;
        assert!(read(TEXT, &other_rule).is_err());
    }

    /// A 5-key chart whose five lanes hold long notes while a tap comes: OpenLR2 finds no lane
    /// for the tap and redraws without end, so BMZ places the chart with its own S-RANDOM.
    #[test]
    fn a_chart_openlr2_cannot_place_falls_back_to_the_bmz_s_random() {
        let text = "#BPM 120\n#WAV01 a.wav\n#PLAYER 1\n#00151:01000001\n#00152:01000001\n\
            #00153:01000001\n#00154:01000001\n#00155:01000001\n#00111:00000100\n";
        let own = PlaySessionOptions { arrange_seed: Some(7), ..fresh(ArrangeOption::SRandom) };
        let result = read(text, &own).unwrap();
        assert_ne!(result.applied_arrange.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(result.applied_arrange.arrange, ArrangeOption::SRandom);
        // The lanes are BMZ's own S-RANDOM of the same options, not OpenLR2's partial result.
        let bmz =
            read(text, &PlaySessionOptions { lr2_placement: Lr2PlacementMode::Recorded, ..own })
                .unwrap();
        assert_eq!(lanes(&result.chart), lanes(&bmz.chart));
        assert_eq!(result.applied_arrange.seed, bmz.applied_arrange.seed);
        assert_eq!(result.applied_arrange.s_random_scheme, bmz.applied_arrange.s_random_scheme);
        // A replay that recorded the placement cannot be reproduced on it.
        let recorded = PlaySessionOptions {
            s_random_scheme: SRandomScheme::OpenLr2V1,
            lr2_seed: Some(1234),
            ..fresh(ArrangeOption::SRandom)
        };
        assert!(
            read(
                text,
                &PlaySessionOptions { lr2_placement: Lr2PlacementMode::Recorded, ..recorded }
            )
            .is_err()
        );
    }

    #[test]
    fn the_preview_does_not_give_a_fixed_pattern_for_s_random() {
        let arrangement = crate::screens::play_start::BattleTargetArrangement {
            chart: None,
            arrange: ArrangeOption::SRandom,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            arrange_seed: None,
            arrange_seed_2p: None,
            packed_seed: None,
            lr2_seed: Some(1234),
            arrange_pattern: None,
            legacy_arrange_seed: false,
            s_random_scheme: SRandomScheme::OpenLr2V1,
            s_random_scheme_2p: None,
            h_random_threshold_ms: None,
        };
        assert!(preview_arrange_pattern(SourceKeyMode::K7, &arrangement).is_none());
    }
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

    mod pms;

    #[test]
    fn lr2_reread_uses_verified_bytes_if_the_file_changes_during_preload() {
        use crate::storage::import::import_chart_file;
        use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("refresh.bms");
        let verified = b"#BPM 120\n#WAV01 a.wav\n#00119:01\n";
        std::fs::write(&path, verified).unwrap();
        let mut db = LibraryDatabase::open(std::path::Path::new(":memory:")).unwrap();
        run_migrations(db.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let id = import_chart_file(&mut db, &path, None, None, 0).unwrap().chart_id;
        std::fs::write(&path, "#BPM 180\n#WAV01 b.wav\n#00111:010101\n").unwrap();
        for read_archive_assets in [false, true] {
            let options = PlaySessionOptions {
                rule_mode: RuleMode::Lr2,
                read_archive_assets,
                ..Default::default()
            };
            let loaded =
                load_source_chart_import_for_play(&db, id, &options, false, Some(verified))
                    .unwrap();
            assert!(matches!(loaded.legacy_source, LegacySource::Reread(_)));
            assert_eq!(loaded.import.chart.total_notes, 1);
            assert_eq!(loaded.import.chart.notes_for_lane(Lane::Key7).len(), 1);
            assert!(load_source_chart_import_for_play(&db, id, &options, false, None).is_err());
        }
    }

    /// The chart as the play loader reads it. The chart is imported into a library DB and read
    /// back with `load_chart_source_bytes`, then the production `apply_legacy_source_timing`
    /// (LR2 re-read) and `transform_chart_import_with_source` run on it.
    fn read(text: &str, options: &PlaySessionOptions) -> TransformedPlayChart {
        read_as("legacy.bms", text, options)
    }

    fn read_as(name: &str, text: &str, options: &PlaySessionOptions) -> TransformedPlayChart {
        use crate::storage::import::import_chart_file;
        use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        let mut library = LibraryDatabase::open(std::path::Path::new(":memory:")).unwrap();
        run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let chart_id = import_chart_file(&mut library, &path, None, None, 0).unwrap().chart_id;
        let (source, mut import) = library
            .load_chart_source_bytes(chart_id, bms_random_source_for_chart(options))
            .unwrap();
        let legacy_source =
            apply_legacy_source_timing(&library, &source, &mut import, options, None).unwrap();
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

    #[test]
    fn bms_ir_battle_requires_a_matching_ghost_when_the_seed_is_missing() {
        use crate::screens::play_start::{
            BattleTarget, BattleTargetPlayback, PlayStartOptions, SeedScheme,
            play_session_options_from_start,
        };
        use crate::storage::import::import_chart_file;
        use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

        let dir = tempfile::tempdir().unwrap();
        let mut library = LibraryDatabase::open(std::path::Path::new(":memory:")).unwrap();
        run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
        let text = "#BPM 120\n#WAV01 a.wav\n#00119:01\n";
        let branch =
            format!("{text}#CONDITIONAL 2\n#WHEN AUTO==0\n#00211:01\n#DEFAULT\n#ENDCONDITIONAL\n");
        let mut register = |file: &str, bms: &str| {
            let path = dir.path().join(file);
            std::fs::write(&path, bms).unwrap();
            import_chart_file(&mut library, &path, None, None, 0).unwrap().chart_id
        };
        let single = register("one.bms", text);
        let dynamic = register("dynamic.bms", &branch);
        let prepare = |id, provider: &str, packed_seed, judges| {
            let playback = BattleTargetPlayback::Seed {
                arrange: ArrangeOption::Random,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                packed_seed,
                seed_scheme: SeedScheme::Beatoraja24,
            }
            .with_ghost(judges, 1)
            .unwrap();
            let options = play_session_options_from_start(
                &Default::default(),
                PlayStartOptions {
                    session_mode: SessionMode::GBattle,
                    battle_target: Some(BattleTarget {
                        provider: provider.into(),
                        score_id: "1".into(),
                        player_id: "2".into(),
                        player_name: "Rival".into(),
                        rank: 1,
                        ex_score: 1,
                        gauge: None,
                        playback,
                    }),
                    ..Default::default()
                },
            );
            prepare_play_chart(&library, id, &options, false)
        };
        assert!(prepare(single, "bms-ir", None, vec![Judge::Great, Judge::EmptyPoor]).is_ok());
        for (id, judges) in
            [(single, vec![Judge::Great, Judge::Poor]), (dynamic, vec![Judge::Great])]
        {
            let error = prepare(id, "bms-ir", None, judges.clone()).err().unwrap();
            assert!(error.to_string().contains("ranking ghost"), "{error:#}");
            assert!(prepare(id, "bms-ir", Some(0), judges.clone()).is_ok());
            assert!(prepare(id, "local", None, judges).is_ok());
        }
    }

    #[test]
    fn ranking_total_notes_follow_the_resolved_chart_and_effective_assists() {
        use crate::ir::ranking::{library_total_notes, play_total_notes};
        use crate::screens::play_snapshot::PlayRenderSnapshotCache;

        let text = "#BPM 120\n#WAV01 a.wav\n#00119:01\n#00116:01\n";
        let library = library_chart(text);
        let ranking_count = |prepared: &TransformedPlayChart| {
            let cache = PlayRenderSnapshotCache::from_chart(&prepared.chart);
            let scored = bmz_gameplay::score::scored_note_count(&prepared.chart);
            assert_eq!(cache.player_note_count, scored);
            play_total_notes(
                &prepared.assist_runtime,
                prepared.applied_arrange.key_mode_conversion,
                cache.player_note_count,
            )
        };
        let resolved =
            |text: &str, options: &PlaySessionOptions| ranking_count(&read(text, options));
        for (double_option, selected, played) in [
            (DoubleOption::Off, Some(2), Some(2)),
            (DoubleOption::Battle, Some(4), Some(4)),
            (DoubleOption::BattleAutoScratch, None, Some(2)),
        ] {
            let options =
                PlaySessionOptions { double_option, ..no_assist_options(RuleMode::Beatoraja) };
            let key = select_key(text, &options);
            assert_eq!(
                library_total_notes(
                    &library,
                    key.ln_policy,
                    key.double_option,
                    KeyModeConversionConfig::Off
                ),
                selected
            );
            assert_eq!(resolved(text, &options), played, "{double_option:?}");
        }
        let branch = format!("{text}#RANDOM 1\n#IF 1\n#00211:01\n#ENDIF\n#ENDRANDOM\n");
        let mut options = no_assist_options(RuleMode::Beatoraja);
        let key = select_key(&branch, &options);
        assert_eq!(
            library_total_notes(
                &library_chart(&branch),
                key.ln_policy,
                key.double_option,
                KeyModeConversionConfig::Off
            ),
            None
        );
        assert_eq!(resolved(&branch, &options), Some(3));
        // Two eight-note chords 100 ms apart. The second scratch cannot fit on a free lane.
        let mut dense = String::from("#BPM 300\n#WAV01 a.wav\n");
        for channel in [11, 12, 13, 14, 15, 16, 18, 19] {
            dense.push_str(&format!("#001{channel}:0101000000000000\n"));
        }
        let dense_chart = library_chart(&dense);
        assert_eq!(dense_chart.scored_total_notes(key.ln_policy), 16);
        for (conversion, played, expected) in [
            (KeyModeConversionConfig::SevenToSix, 12, None),
            (KeyModeConversionConfig::SevenToEight, 15, None),
            (KeyModeConversionConfig::SevenToNine, 16, Some(16)),
            (KeyModeConversionConfig::SpToDp, 16, Some(16)),
        ] {
            let converted =
                PlaySessionOptions { key_mode_conversion: conversion, ..options.clone() };
            assert_eq!(
                library_total_notes(&dense_chart, key.ln_policy, key.double_option, conversion),
                expected,
                "{conversion:?}"
            );
            let prepared = read(&dense, &converted);
            assert_eq!(prepared.applied_arrange.key_mode_conversion, conversion);
            assert_eq!(bmz_gameplay::score::scored_note_count(&prepared.chart), played);
            assert_eq!(ranking_count(&prepared), expected, "{conversion:?}");
        }
        options.assist.auto_scratch = true;
        assert_eq!(resolved(text, &options), None);
        assert_eq!(resolved("#BPM 120\n#WAV01 a.wav\n#00119:01\n", &options), Some(1));
        options.double_option = DoubleOption::Battle;
        assert_eq!(resolved(text, &options), Some(2));
        options.session_mode = SessionMode::GBattle;
        options.assist.auto_scratch = false;
        let prepared = read(text, &options);
        let cache = PlayRenderSnapshotCache::from_chart(&prepared.chart);
        assert_eq!(cache.player_note_count, 2);
        assert_eq!(prepared.score_key.double_option, DoubleOptionScoreBucket::Off);
    }

    /// The key the select screen makes for the chart row: the LN policy of the row's
    /// `ln_profile`, the selected double option normalized for the row's key mode, and the rule
    /// (the expression of `select_support::snapshot` and `select_flow::navigation`).
    fn select_key(text: &str, options: &PlaySessionOptions) -> ScoreKey {
        let chart = library_chart(text);
        let key_mode = chart.mode_for_rule(options.chart_rule()).unwrap_or(SourceKeyMode::K7);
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
        assert_eq!(read.chart.layout_key_mode().raw(), KeyMode::K14);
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
                read.chart.source_key_mode().raw(),
                KeyMode::from_str_opt(&row.mode).unwrap_or_default(),
                "{text}"
            );
        }
    }

    /// The owner's chart of the second review of #335: a dropped `#CONDITIONAL` whose `#WHEN`
    /// branch (a 2P note) is wrapped in `#SWITCH` / `#CASE` / `#ENDSW` in the `#IF 1` block.
    const SWITCH_WRAPPED: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#RANDOM 2\n#IF 1\n\
        #CONDITIONAL 1.9\n#WHEN SCORE>=0\n#SWITCH 1\n#CASE 1\n#00121:01\n#ENDSW\n#DEFAULT\n\
        #00212:01\n#ENDCONDITIONAL\n#ENDIF\n#IF 2\n#CONDITIONAL 1.9\n#WHEN SCORE>=0\n\
        #00111:01\n#DEFAULT\n#00212:01\n#ENDCONDITIONAL\n#ENDIF\n#ENDRANDOM\n#00318:01\n";
    const SWITCH_WRAPPED_STATIC: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00318:01\n";

    /// P1: through the library DB and the play loader, the owner's chart is the 7K chart of three
    /// notes (the static chart's) for both choices of `#RANDOM`, each line ending and BOM, under
    /// LR2: BATTLE doubles it to 14K with six notes and the score can be saved, and 7K to 9K gives
    /// 9K.
    #[test]
    fn p1_a_switch_wrapped_dropped_branch_plays_as_the_static_7k_chart() {
        let plain = |text: &str, seed| {
            let options = PlaySessionOptions {
                bms_random_seed: Some(seed),
                ..legacy(LnPolicySetting::AutoLn, DoubleOption::Off)
            };
            (options.clone(), read(text, &options))
        };
        for (what, text) in [
            ("lf", SWITCH_WRAPPED.to_string()),
            ("crlf", SWITCH_WRAPPED.replace('\n', "\r\n")),
            ("bom", format!("\u{feff}{SWITCH_WRAPPED}")),
        ] {
            for seed in [0u64, 1] {
                let what = format!("{what} seed {seed}");
                let (options, normal) = plain(&text, seed);
                let (_, fixed) = plain(SWITCH_WRAPPED_STATIC, seed);
                assert_eq!(normal.chart.layout_key_mode().raw(), KeyMode::K7, "{what}");
                assert_eq!(normal.chart.source_key_mode().raw(), KeyMode::K7, "{what}");
                assert_eq!(normal.chart.total_notes, 3, "{what}");
                assert_eq!(normal.chart.total_notes, fixed.chart.total_notes, "{what}");
                assert!(!normal.score_save_disabled, "{what}");
                assert_eq!(normal.score_key, select_key(&text, &options), "{what}");

                let battle = PlaySessionOptions {
                    bms_random_seed: Some(seed),
                    ..legacy(LnPolicySetting::AutoLn, DoubleOption::Battle)
                };
                let doubled = read(&text, &battle);
                assert_eq!(doubled.chart.layout_key_mode().raw(), KeyMode::K14, "{what}");
                assert_eq!(doubled.chart.total_notes, 6, "{what}");
                assert!(!doubled.score_save_disabled, "{what}");
                assert_eq!(doubled.score_key, select_key(&text, &battle), "{what}");

                let nine = PlaySessionOptions {
                    bms_random_seed: Some(seed),
                    key_mode_conversion: KeyModeConversionConfig::SevenToNine,
                    ..legacy(LnPolicySetting::AutoLn, DoubleOption::Off)
                };
                let nine_read = read(&text, &nine);
                assert_eq!(nine_read.chart.layout_key_mode().raw(), KeyMode::K9, "{what}");
                assert_eq!(nine_read.chart.source_key_mode().raw(), KeyMode::K7, "{what}");
            }
        }
    }

    /// L16: a dynamic `#CONDITIONAL` chart whose first note is at 0.5 s (measure 0, 2 s at 120 BPM). Beatoraja
    /// adds the 500 ms start margin; LR2 reads the chart with OpenLR2's clock, so there is no
    /// margin and the notes are the ones of the static chart of the DEFAULT branch.
    #[test]
    fn l16_conditional_chart_has_the_beatoraja_margin_and_the_lr2_clock_without_one() {
        let text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n\
            #CONDITIONAL 1\n#WHEN AUTO==0\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL\n";
        let default_text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n";
        let legacy_read = read(text, &legacy(LnPolicySetting::AutoLn, DoubleOption::Off));
        let legacy_static = read(default_text, &legacy(LnPolicySetting::AutoLn, DoubleOption::Off));
        let beatoraja = read(
            text,
            &PlaySessionOptions {
                rule_mode: RuleMode::Beatoraja,
                ln_policy_setting: LnPolicySetting::AutoLn,
                ..Default::default()
            },
        );
        assert_eq!(legacy_read.chart.metadata.start_note_margin, TimeUs(0));
        assert_eq!(beatoraja.chart.metadata.start_note_margin, TimeUs(500_000));
        let times = |chart: &PlayableChart| {
            let mut t: Vec<i64> = chart.lane_notes.iter().flatten().map(|n| n.time.0).collect();
            t.sort();
            t
        };
        assert_eq!(times(&legacy_read.chart), times(&legacy_static.chart));
        let margin = |chart: &PlayableChart| chart.metadata.conditional.as_ref().map(|p| p.margin);
        assert_eq!(margin(&legacy_read.chart), Some(TimeUs(0)));
        assert_eq!(margin(&beatoraja.chart), Some(TimeUs(500_000)));
    }

    /// S3-1: the L16 chart in practice mode (which drops the branches before the transform): LR2
    /// has no margin and the DEFAULT static chart's times, Beatoraja keeps its margin.
    #[test]
    fn s3_practice_mode_has_the_lr2_clock_and_no_margin_in_legacy() {
        let text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n\
            #CONDITIONAL 1\n#WHEN AUTO==0\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL\n";
        let default_text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n";
        let mut legacy_options = legacy(LnPolicySetting::AutoLn, DoubleOption::Off);
        legacy_options.session_mode = SessionMode::Practice;
        let legacy_read = read(text, &legacy_options);
        let legacy_static = read(default_text, &legacy_options);
        let beatoraja = read(
            text,
            &PlaySessionOptions {
                rule_mode: RuleMode::Beatoraja,
                ln_policy_setting: LnPolicySetting::AutoLn,
                session_mode: SessionMode::Practice,
                ..Default::default()
            },
        );
        assert_eq!(legacy_read.chart.metadata.start_note_margin, TimeUs(0));
        assert_eq!(beatoraja.chart.metadata.start_note_margin, TimeUs(500_000));
        let times = |chart: &PlayableChart| {
            let mut t: Vec<i64> = chart.lane_notes.iter().flatten().map(|n| n.time.0).collect();
            t.sort();
            t
        };
        assert_eq!(times(&legacy_read.chart), times(&legacy_static.chart));
    }

    /// D5: a replay of judge revision 7 or older plays the dynamic chart on BMZ's clock under LR2
    /// (the 500 ms margin and BMZ's times), as it was recorded.
    #[test]
    fn d5_an_old_replay_keeps_the_bmz_clock_of_a_conditional_chart() {
        let text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n\
            #CONDITIONAL 1\n#WHEN AUTO==0\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL\n";
        let mut old = legacy(LnPolicySetting::AutoLn, DoubleOption::Off);
        old.lr2_read_version = bmz_chart::import::Lr2ReadVersion::BeforeConditionalClock;
        let old_read = read(text, &old);
        let beatoraja = read(
            text,
            &PlaySessionOptions {
                rule_mode: RuleMode::Beatoraja,
                ln_policy_setting: LnPolicySetting::AutoLn,
                ..Default::default()
            },
        );
        assert_eq!(old_read.chart.metadata.start_note_margin, TimeUs(500_000));
        let times = |chart: &PlayableChart| {
            let mut t: Vec<i64> = chart.lane_notes.iter().flatten().map(|n| n.time.0).collect();
            t.sort();
            t
        };
        assert_eq!(times(&old_read.chart), times(&beatoraja.chart));
        assert!(old_read.chart.metadata.legacy_note_ms.is_none());
    }

    /// The D5 chart read with the options a queued course replay of `revision` makes.
    fn course_replay_read(revision: u32) -> TransformedPlayChart {
        use crate::screens::play_start::{
            PlayStartOptions, apply_queued_replay, play_session_options_from_start,
        };
        use crate::storage::replay::{QueuedCourseReplay, ReplayFile};

        let text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n\
            #CONDITIONAL 1\n#WHEN AUTO==0\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL\n";
        let mut replay =
            ReplayFile::new([0; 32], 0, None, ArrangeOption::Normal, None, None, Vec::new());
        replay.judge_revision = revision;
        let replay =
            crate::storage::replay::parse_replay(&toml::to_string(&replay).unwrap()).unwrap();
        assert_eq!(replay.judge_revision, revision);
        let queued = QueuedCourseReplay { position: 0, chart_id: 1, chart_sha256: [0; 32], replay };
        let mut start = PlayStartOptions::default();
        apply_queued_replay(&mut start, &queued).unwrap();
        let mut options = play_session_options_from_start(&Default::default(), start);
        options.rule_mode = RuleMode::Lr2;
        options.ln_policy_setting = LnPolicySetting::AutoLn;
        read(text, &options)
    }

    /// D5b: a queued course replay of revision 7 reads the dynamic chart with BMZ's clock, and one
    /// of revision 8 with OpenLR2's (the course path, from `apply_queued_replay`).
    #[test]
    fn d5b_a_queued_course_replay_of_revision_7_keeps_the_bmz_clock() {
        let old = course_replay_read(7);
        assert_eq!(old.chart.metadata.start_note_margin, TimeUs(500_000));
        assert_eq!(old.chart.lane_notes.iter().flatten().map(|n| n.time.0).min(), Some(1_000_000));
        assert_eq!(old.chart.metadata.conditional_evaluation_times[0], TimeUs(2_500_000));
        assert!(old.chart.metadata.legacy_note_ms.is_none());

        let current = course_replay_read(8);
        assert_eq!(current.chart.metadata.start_note_margin, TimeUs(0));
        assert_eq!(
            current.chart.lane_notes.iter().flatten().map(|n| n.time.0).min(),
            Some(500_000)
        );
        assert_eq!(current.chart.metadata.conditional_evaluation_times[0], TimeUs(2_000_000));
    }

    /// D5c: a G-BATTLE reads each chart with its own clock: the host's from the host's options,
    /// the opponent's from its own replay.
    #[test]
    fn d5c_a_g_battle_reads_each_chart_with_its_own_clock() {
        let text = "#BPM 120\n#WAV01 a.wav\n#00011:00010000\n\
            #CONDITIONAL 1\n#WHEN AUTO==0\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL\n";
        let version = |keeps| {
            if keeps {
                bmz_chart::import::Lr2ReadVersion::BeforeConditionalClock
            } else {
                bmz_chart::import::Lr2ReadVersion::Current
            }
        };
        for (host_keeps, opponent_keeps) in [(false, true), (true, false)] {
            let mut host = legacy(LnPolicySetting::AutoLn, DoubleOption::Off);
            host.lr2_read_version = version(host_keeps);
            let opponent = BattleOpponentOptions {
                replay_player: None,
                lr2_read_version: version(opponent_keeps),
                ..battle_opponent_options()
            };
            let opponent_options =
                opponent_play_options(&host, &opponent, SourceKeyMode::new(KeyMode::K7));
            let margin = |keeps| TimeUs(if keeps { 500_000 } else { 0 });
            let host_read = read(text, &host);
            let opponent_read = read(text, &opponent_options);
            assert_eq!(host_read.chart.metadata.start_note_margin, margin(host_keeps));
            assert_eq!(opponent_read.chart.metadata.start_note_margin, margin(opponent_keeps));
            assert_eq!(opponent_read.chart.metadata.legacy_note_ms.is_none(), opponent_keeps);
            assert_eq!(host_read.chart.metadata.legacy_note_ms.is_none(), host_keeps);
        }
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
        let mut pattern: Vec<u8> = (0..bmz_core::lane::LEGACY_LANE_COUNT as u8).collect();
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
        let edges: Vec<_> =
            presses.iter().map(|&(lane, time)| (lane, time, time + 10_000)).collect();
        play_edges(chart, &edges, step)
    }

    /// `play_v` with the (lane, press, release) of each stroke.
    fn play_edges(
        chart: &PlayableChart,
        edges: &[(Lane, i64, i64)],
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
            events: {
                let mut events: Vec<_> = edges
                    .iter()
                    .flat_map(|&(lane, press, release)| {
                        [(InputKind::Press, press), (InputKind::Release, release)].into_iter().map(
                            move |(kind, time)| ReplayEvent {
                                applied_after: None,
                                lane,
                                kind,
                                time: TimeUs(time),
                                device_kind: Default::default(),
                                scratch_direction: None,
                            },
                        )
                    })
                    .collect();
                events.sort_by_key(|event| event.time);
                events
            },
            ..Default::default()
        });
        let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
        let mut judgements = Vec::new();
        let mut now = 0;
        while now <= 14_000_000 {
            session.audio_clock.pause_at(TimeUs(now));
            let frame = bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
            judgements.extend(
                frame.judgements.iter().map(|e| (e.lane, e.judge, e.note_id.is_some(), e.time.0)),
            );
            now += step;
        }
        assert_eq!(session.scored_total_notes, chart.total_notes);
        (judgements, session.score.ex_score(), session.score.bp())
    }

    fn play_edges_in_three_updates(
        chart: &PlayableChart,
        edges: &[(Lane, i64, i64)],
    ) -> (Vec<(Lane, Judge, bool, i64)>, u32, u32) {
        let first = play_edges(chart, edges, 1_000);
        assert_eq!(play_edges(chart, edges, 16_667), first);
        assert_eq!(play_edges(chart, edges, 400), first);
        first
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

    /// The ids of all lane notes are distinct.
    fn assert_unique_note_ids(chart: &PlayableChart) {
        let mut ids: Vec<_> = chart.lane_notes.iter().flatten().map(|note| note.id).collect();
        let count = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count, "two notes share an id");
    }

    fn double_options(
        rule_mode: RuleMode,
        double_option: DoubleOption,
        arrange: ArrangeOption,
        arrange_2p: ArrangeOption,
    ) -> PlaySessionOptions {
        PlaySessionOptions {
            double_option,
            arrange,
            arrange_2p,
            arrange_seed: Some(1),
            arrange_seed_2p: Some(1),
            ..no_assist_options(rule_mode)
        }
    }

    const BATTLES: [DoubleOption; 2] = [DoubleOption::Battle, DoubleOption::BattleAutoScratch];

    /// O9-1a: D-BATTLE and BATTLE AS copy the first side to the second with the ordinary copy: the
    /// notes, the mine and the invisible note. Every note has its own id.
    #[test]
    fn o9_1a_the_battle_copy_has_every_kind_of_note_and_distinct_ids() {
        for double in BATTLES {
            let options =
                double_options(RuleMode::Lr2, double, ArrangeOption::Normal, ArrangeOption::Normal);
            let read = read(&v_text("31"), &options);
            assert_eq!(read.chart.total_notes, 2, "{double:?}");
            assert_eq!(
                lane_of(&read.chart, NoteKind::Invisible),
                vec![Lane::Key1, Lane::Key8],
                "{double:?}"
            );
            assert_eq!(lane_of(&read.chart, NoteKind::Mine), vec![Lane::Key1, Lane::Key8]);
            assert_eq!(lane_of(&read.chart, NoteKind::Tap), vec![Lane::Key2, Lane::Key9]);
            assert_unique_note_ids(&read.chart);
        }
    }

    /// O9-1b: both sides have an invisible note on their mine lane: no free slot POOR on either.
    #[test]
    fn o9_1b_the_second_side_has_no_free_slot_poor_either() {
        for double in BATTLES {
            let options =
                double_options(RuleMode::Lr2, double, ArrangeOption::Normal, ArrangeOption::Normal);
            let read = read(&v_text("31"), &options);
            let (judgements, ex, bp) = play_v_in_three_updates(
                &read.chart,
                &[(Lane::Key2, 6_000_000), (Lane::Key9, 6_000_000)],
            );
            let lanes: Vec<_> = judgements.iter().map(|j| (j.0, j.1)).collect();
            assert!(lanes.contains(&(Lane::Key2, Judge::PGreat)), "{double:?} {lanes:?}");
            assert!(lanes.contains(&(Lane::Key9, Judge::PGreat)), "{double:?} {lanes:?}");
            assert!(judgements.iter().all(|j| j.0 != Lane::Key8), "{double:?} {lanes:?}");
            assert_eq!((ex, bp), (4, 0), "{double:?} {lanes:?}");
        }
    }

    /// O9-1c: 1P NORMAL, 2P MIRROR: the second side's mine moves to KEY12, off its invisible note's lane;
    /// the lane has the free slot POORs (4002 and 4003 ms), which fill the total of 2.
    #[test]
    fn o9_1c_a_mirrored_second_side_moves_its_mine_off_the_invisible_note() {
        for double in BATTLES {
            let options =
                double_options(RuleMode::Lr2, double, ArrangeOption::Normal, ArrangeOption::Mirror);
            let read = read(&v_text("31"), &options);
            assert_eq!(
                lane_of(&read.chart, NoteKind::Invisible),
                vec![Lane::Key1, Lane::Key8],
                "{double:?}"
            );
            assert_eq!(lane_of(&read.chart, NoteKind::Mine), vec![Lane::Key1, Lane::Key12]);
            assert_unique_note_ids(&read.chart);
            let (judgements, ex, bp) = play_v_in_three_updates(
                &read.chart,
                &[(Lane::Key2, 6_000_000), (Lane::Key11, 6_000_000)],
            );
            let poors = vec![
                (Lane::Key12, Judge::Poor, false, 4_002_000),
                (Lane::Key12, Judge::Poor, false, 4_003_000),
            ];
            assert_eq!(judgements, poors, "{double:?}");
            assert_eq!((ex, bp), (0, 2), "{double:?}");
        }
    }

    /// O9-1d: 1P MIRROR, 2P NORMAL: the first side's mine moves to KEY5, off its invisible note's lane.
    #[test]
    fn o9_1d_a_mirrored_first_side_moves_its_mine_off_the_invisible_note() {
        for double in BATTLES {
            let options =
                double_options(RuleMode::Lr2, double, ArrangeOption::Mirror, ArrangeOption::Normal);
            let read = read(&v_text("31"), &options);
            assert_eq!(
                lane_of(&read.chart, NoteKind::Invisible),
                vec![Lane::Key1, Lane::Key8],
                "{double:?}"
            );
            assert_eq!(lane_of(&read.chart, NoteKind::Mine), vec![Lane::Key5, Lane::Key8]);
            assert_unique_note_ids(&read.chart);
            let (judgements, ex, bp) = play_v_in_three_updates(
                &read.chart,
                &[(Lane::Key4, 6_000_000), (Lane::Key9, 6_000_000)],
            );
            let poors = vec![
                (Lane::Key5, Judge::Poor, false, 4_002_000),
                (Lane::Key5, Judge::Poor, false, 4_003_000),
            ];
            assert_eq!(judgements, poors, "{double:?}");
            assert_eq!((ex, bp), (0, 2), "{double:?}");
        }
    }

    /// O9-1e: the other rules make the same lanes: the copy is one function.
    #[test]
    fn o9_1e_beatoraja_makes_the_same_lanes() {
        for double in BATTLES {
            let options = double_options(
                RuleMode::Beatoraja,
                double,
                ArrangeOption::Normal,
                ArrangeOption::Normal,
            );
            let read = read(&v_text("31"), &options);
            assert_eq!(lane_of(&read.chart, NoteKind::Invisible), vec![Lane::Key1, Lane::Key8]);
            assert_eq!(lane_of(&read.chart, NoteKind::Mine), vec![Lane::Key1, Lane::Key8]);
            assert_eq!(lane_of(&read.chart, NoteKind::Tap), vec![Lane::Key2, Lane::Key9]);
            assert_unique_note_ids(&read.chart);
        }
    }

    /// O9-2a: a single play of `M` has the load total, 1.
    #[test]
    fn o9_2a_a_single_play_of_a_replaced_mine_has_the_load_total() {
        let read = read(M_TEXT, &no_assist_options(RuleMode::Lr2));
        assert_eq!(read.chart.total_notes, 1);
    }

    /// O9-2b / c: in D-BATTLE and BATTLE AS the total is twice the load total, so the subtraction the
    /// replaced mine made applies to both sides: the last note of each side is past the cap.
    #[test]
    fn o9_2bc_the_load_total_is_doubled_with_the_long_notes_subtraction() {
        let edges = [
            (Lane::Key1, 2_500_000, 3_000_000),
            (Lane::Key8, 2_500_000, 3_000_000),
            (Lane::Key2, 4_000_000, 4_010_000),
            (Lane::Key9, 4_000_000, 4_010_000),
        ];
        for double in BATTLES {
            let options =
                double_options(RuleMode::Lr2, double, ArrangeOption::Normal, ArrangeOption::Normal);
            let read = read(M_TEXT, &options);
            assert_eq!(read.chart.total_notes, 2, "{double:?}");
            assert_eq!(lane_of(&read.chart, NoteKind::LongStart), vec![Lane::Key1, Lane::Key8]);
            assert!(lane_of(&read.chart, NoteKind::Mine).is_empty(), "{double:?}");
            assert_eq!(lane_of(&read.chart, NoteKind::Tap), vec![Lane::Key2, Lane::Key9]);
            let (judgements, ex, bp) = play_edges_in_three_updates(&read.chart, &edges);
            let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1)).collect();
            assert_eq!(
                judged,
                vec![
                    (Lane::Key1, Judge::PGreat),
                    (Lane::Key8, Judge::PGreat),
                    (Lane::Key1, Judge::PGreat),
                    (Lane::Key8, Judge::PGreat),
                ],
                "{double:?}"
            );
            assert_eq!((ex, bp), (4, 0), "{double:?}");
        }
    }

    /// `#BPM 120`, a FREE ZONE on the scratch lane (2000..2500 ms) and KEY1 notes at 4000 and 6000 ms.
    const Z_TEXT: &str =
        "#PLAYER 1\n#BPM 120\n#RANK 2\n#WAV01 k.wav\n#001SF:01\n#00211:01\n#00311:01\n";

    const Z_FIRST: [(Lane, i64, i64); 2] =
        [(Lane::Key1, 4_000_000, 4_010_000), (Lane::Key1, 6_000_000, 6_010_000)];
    const Z_OPERATED: [(Lane, i64, i64); 3] = [
        (Lane::Scratch, 2_200_000, 2_300_000),
        (Lane::Key1, 4_000_000, 4_010_000),
        (Lane::Key1, 6_000_000, 6_010_000),
    ];

    /// O9-6a: the FREE ZONE is a scored note: the total is 3, the zone is a POOR when it is not operated
    /// (at its end, 2500 ms), and the notes at 4000 and 6000 ms are both judged.
    #[test]
    fn o9_6a_an_unoperated_free_zone_is_a_poor_and_the_last_note_is_judged() {
        let read = read(Z_TEXT, &no_assist_options(RuleMode::Lr2));
        assert_eq!(read.chart.total_notes, 3);
        let (judgements, ex, bp) = play_edges_in_three_updates(&read.chart, &Z_FIRST);
        let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1, j.3)).collect();
        assert_eq!(
            judged,
            vec![
                (Lane::Scratch, Judge::Poor, 2_500_000),
                (Lane::Key1, Judge::PGreat, 4_000_000),
                (Lane::Key1, Judge::PGreat, 6_000_000),
            ]
        );
        assert_eq!((ex, bp), (4, 1));
        // Every screen scores it the same: single, an opponent's replay, and the copy for AUTO.
        for second in [Second::Single, Second::ReplayOpponent, Second::AutoCopy] {
            let (pgreat, ex, bp, total, _) =
                play_screen_in_three_updates(Z_TEXT, RuleMode::Lr2, second, &Z_FIRST);
            assert_eq!((pgreat, ex, bp, total), (2, 4, 1, 3), "{second:?}");
        }
    }

    /// O9-6b: the zone is operated: a GOOD (it adds nothing to EX, and is not a BP).
    #[test]
    fn o9_6b_an_operated_free_zone_is_a_good() {
        let read = read(Z_TEXT, &no_assist_options(RuleMode::Lr2));
        let (judgements, ex, bp) = play_edges_in_three_updates(&read.chart, &Z_OPERATED);
        let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1, j.3)).collect();
        assert_eq!(
            judged,
            vec![
                (Lane::Scratch, Judge::Good, 2_500_000),
                (Lane::Key1, Judge::PGreat, 4_000_000),
                (Lane::Key1, Judge::PGreat, 6_000_000),
            ]
        );
        assert_eq!((ex, bp), (4, 0));
        for second in [Second::Single, Second::ReplayOpponent, Second::AutoCopy] {
            let (pgreat, ex, bp, total, _) =
                play_screen_in_three_updates(Z_TEXT, RuleMode::Lr2, second, &Z_OPERATED);
            assert_eq!((pgreat, ex, bp, total), (2, 4, 0, 3), "{second:?}");
        }
    }

    /// O9-6c: with AUTO the zone is a PGREAT too: 3 PGREAT, EX 6.
    #[test]
    fn o9_6c_an_auto_play_judges_the_free_zone_as_a_pgreat() {
        let chart = read(Z_TEXT, &no_assist_options(RuleMode::Lr2)).chart;
        let mut profile =
            crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = RuleMode::Lr2;
        let mut session = build_game_session(
            Arc::new(chart),
            &profile,
            PlaySessionOptions { rule_mode: RuleMode::Lr2, ..Default::default() },
        );
        session.autoplay = Some(bmz_gameplay::autoplay::AutoplayController::default());
        let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
        let mut now = 0;
        while now <= 7_000_000 {
            session.audio_clock.pause_at(TimeUs(now));
            bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
            now += 1_000;
        }
        let judges = &session.score.judges;
        assert_eq!(judges.fast_pgreat + judges.slow_pgreat, 3);
        assert_eq!((session.score.ex_score(), session.score.bp()), (6, 0));
    }

    /// O9-4: D-BATTLE and BATTLE AS copy the zone: the total is 6, and the last notes of both sides
    /// are judged.
    #[test]
    fn o9_4_the_battle_copy_has_a_zone_on_each_side() {
        let edges = [
            (Lane::Key1, 4_000_000, 4_010_000),
            (Lane::Key8, 4_000_000, 4_010_000),
            (Lane::Key1, 6_000_000, 6_010_000),
            (Lane::Key8, 6_000_000, 6_010_000),
        ];
        for double in BATTLES {
            let options =
                double_options(RuleMode::Lr2, double, ArrangeOption::Normal, ArrangeOption::Normal);
            let read = read(Z_TEXT, &options);
            // BATTLE AS plays both scratch lanes by AUTO: the zones are not scored (total 4), and
            // there is no POOR for them.
            let auto_scratch = double == DoubleOption::BattleAutoScratch;
            assert_eq!(read.chart.total_notes, if auto_scratch { 4 } else { 6 }, "{double:?}");
            assert_unique_note_ids(&read.chart);
            let (judgements, ex, bp) = play_edges_in_three_updates(&read.chart, &edges);
            let mut judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1, j.3)).collect();
            judged.sort_by_key(|j| (j.2, j.0.index()));
            let mut expected = vec![
                (Lane::Key1, Judge::PGreat, 4_000_000),
                (Lane::Key8, Judge::PGreat, 4_000_000),
                (Lane::Key1, Judge::PGreat, 6_000_000),
                (Lane::Key8, Judge::PGreat, 6_000_000),
            ];
            if !auto_scratch {
                assert_eq!(read.chart.metadata.free_zones.len(), 2, "{double:?}");
                expected.splice(
                    0..0,
                    [
                        (Lane::Scratch, Judge::Poor, 2_500_000),
                        (Lane::Scratch2, Judge::Poor, 2_500_000),
                    ],
                );
            }
            assert_eq!(judged, expected, "{double:?}");
            assert_eq!((ex, bp), (8, if auto_scratch { 0 } else { 2 }), "{double:?}");
        }
    }

    /// The owner's example: KEY1 has an invisible note, and a note and a mine at 10500 ms; KEY2 has a
    /// note at 12000 ms.
    fn c_text(invisible: bool) -> String {
        let invisible = if invisible { "#00131:01\n" } else { "" };
        format!(
            "#PLAYER 1\n#BPM 120\n#RANK 2\n#WAV01 k.wav\n{invisible}#00511:00010000\n#005D1:00020000\n#00612:01\n"
        )
    }

    fn battle_options(double: DoubleOption) -> PlaySessionOptions {
        double_options(RuleMode::Lr2, double, ArrangeOption::Normal, ArrangeOption::Normal)
    }

    /// O9-3a / b: a note and a mine at one time on KEY1 (the owner's example). OpenLR2's rebuild keeps
    /// the mine and the invisible note there: the single play has the total 1 (KEY2). The battle copy is
    /// the ordinary copy of that chart: KEY8 is the copy of KEY1 (a mine and an invisible note), and
    /// the total, 2, is the number of scored notes (KEY2 and KEY9).
    #[test]
    fn o9_3ab_the_copy_of_a_conflicting_note_and_mine_is_the_copy_of_the_rebuilt_lane() {
        let single = read(&c_text(true), &no_assist_options(RuleMode::Lr2));
        assert_eq!(single.chart.total_notes, 1);
        assert_eq!(lane_of(&single.chart, NoteKind::Tap), vec![Lane::Key2]);
        assert_eq!(lane_of(&single.chart, NoteKind::Mine), vec![Lane::Key1]);
        assert_eq!(lane_of(&single.chart, NoteKind::Invisible), vec![Lane::Key1]);
        for double in BATTLES {
            let read = read(&c_text(true), &battle_options(double));
            assert_eq!(read.chart.total_notes, 2, "{double:?}");
            assert_eq!(bmz_gameplay::score::scored_note_count(&read.chart), 2, "{double:?}");
            assert_eq!(lane_of(&read.chart, NoteKind::Tap), vec![Lane::Key2, Lane::Key9]);
            assert_eq!(lane_of(&read.chart, NoteKind::Mine), vec![Lane::Key1, Lane::Key8]);
            assert_eq!(lane_of(&read.chart, NoteKind::Invisible), vec![Lane::Key1, Lane::Key8]);
            assert_unique_note_ids(&read.chart);
        }
    }

    /// O9-3c: both notes at 12000 ms are PGREAT, the last notes are scored; no judgement on KEY1 and KEY8.
    #[test]
    fn o9_3c_the_last_notes_of_both_sides_are_scored() {
        for double in BATTLES {
            let read = read(&c_text(true), &battle_options(double));
            let (judgements, ex, bp) = play_edges_in_three_updates(
                &read.chart,
                &[(Lane::Key2, 12_000_000, 12_010_000), (Lane::Key9, 12_000_000, 12_010_000)],
            );
            let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1)).collect();
            assert_eq!(
                judged,
                vec![(Lane::Key2, Judge::PGreat), (Lane::Key9, Judge::PGreat)],
                "{double:?}"
            );
            assert_eq!((ex, bp), (4, 0), "{double:?}");
        }
    }

    /// O9-3d: without the invisible note the rebuild keeps the note (not the mine) on KEY1: the total
    /// is 2 per side and each KEY1 note is missed (POOR) at 10701 ms; the notes at 12000 ms are judged.
    #[test]
    fn o9_3d_without_the_invisible_note_the_note_is_kept_and_missed() {
        for double in BATTLES {
            let read = read(&c_text(false), &battle_options(double));
            assert_eq!(read.chart.total_notes, 4, "{double:?}");
            let (judgements, ex, bp) = play_edges_in_three_updates(
                &read.chart,
                &[(Lane::Key2, 12_000_000, 12_010_000), (Lane::Key9, 12_000_000, 12_010_000)],
            );
            let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1, j.3)).collect();
            assert_eq!(
                judged,
                vec![
                    (Lane::Key1, Judge::Poor, 10_701_000),
                    (Lane::Key8, Judge::Poor, 10_701_000),
                    (Lane::Key2, Judge::PGreat, 12_000_000),
                    (Lane::Key9, Judge::PGreat, 12_000_000),
                ],
                "{double:?}"
            );
            assert_eq!((ex, bp), (4, 2), "{double:?}");
        }
    }

    /// O7-2f: the opponent-less G-BATTLE copy is made after the invisible notes come back: ids are
    /// distinct and the first player's lanes judge as a single play.
    #[test]
    fn o7_2f_the_g_battle_copy_has_distinct_ids() {
        let mut options = no_assist_options(RuleMode::Lr2);
        options.session_mode = SessionMode::GBattle;
        let read = read(&v_text("31"), &options);
        assert_unique_note_ids(&read.chart);
        assert_eq!(lane_of(&read.chart, NoteKind::Invisible), vec![Lane::Key1, Lane::Key8]);
        let (pgreat, ex, bp, total, lanes) = play_screen_in_three_updates(
            &v_text("31"),
            RuleMode::Lr2,
            Second::AutoCopy,
            &[(Lane::Key2, 6_000_000, 6_010_000)],
        );
        assert_eq!((pgreat, ex, bp, total), (1, 2, 0, 1), "{lanes:?}");
        // The second side's AUTO plays its copy of the note (it is not scored).
        assert!(lanes.contains(&Lane::Key2), "{lanes:?}");
        assert!(lanes.iter().all(|lane| !matches!(lane, Lane::Key1 | Lane::Key8)), "{lanes:?}");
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

    pub(super) fn battle_opponent_options() -> BattleOpponentOptions {
        BattleOpponentOptions {
            replay_player: Some(bmz_gameplay::replay::ReplayPlayer::default()),
            replay_judge_rate_percent: 100,
            ghost: None,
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
            lr2_read_version: Default::default(),
            bmz_chart_modifiers: None,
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
        let (pgreat, ex, bp, total, lanes, _, _) =
            play_screen_with(text, no_assist_options(rule_mode), second, presses, step);
        (pgreat, ex, bp, total, lanes)
    }

    /// The play of `play_screen` with the options `options` (the screen of `second` is set on them);
    /// the last value is the EX rate of the result over the session's denominator.
    fn play_screen_with(
        text: &str,
        mut options: PlaySessionOptions,
        second: Second,
        presses: &[(Lane, i64, i64)],
        step: i64,
    ) -> (u32, u32, u32, u32, Vec<Lane>, f32, Option<u32>) {
        use bmz_core::input::InputKind;
        use bmz_core::replay::ReplayEvent;
        let rule_mode = options.rule_mode;
        match second {
            Second::Single => {}
            Second::ReplayOpponent => {
                options.session_mode = SessionMode::GBattle;
                options.battle_opponent = Some(battle_opponent_options());
            }
            Second::AutoCopy => {
                options.session_mode = SessionMode::GBattle;
            }
        }
        let mut chart = read(text, &options).chart;
        if second == Second::ReplayOpponent {
            // The opponent's chart is loaded on its own, without the first player's assists.
            let mut opponent_options = options.clone();
            opponent_options.assist = Default::default();
            let opponent = read(text, &opponent_options).chart;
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
        let mut now = 1_000_000;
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
            session.score.ex_score_rate(session.scored_total_notes),
            session.opponent.independent.as_ref().map(|rival| rival.scored_total_notes),
        )
    }

    /// Plays every note the first player's lanes score (a press at its time) and returns the result
    /// in the three updates (and checks that the second side's AUTO changes nothing between them).
    fn play_all_in_three_updates(
        text: &str,
        options: &PlaySessionOptions,
        second: Second,
    ) -> (u32, u32, u32, u32, f32, Option<u32>) {
        let mut probe = options.clone();
        if second != Second::Single {
            probe.session_mode = SessionMode::GBattle;
        }
        let chart = read(text, &probe).chart;
        let second_side = second_player_lane_mask(chart.layout_key_mode());
        let mut presses: Vec<(Lane, i64, i64)> = chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|note| matches!(note.kind, NoteKind::Tap | NoteKind::LongStart))
            .filter(|note| second == Second::Single || !second_side[note.lane.index()])
            .map(|note| {
                let end = chart
                    .long_notes
                    .iter()
                    .find(|pair| pair.start_note_id == note.id)
                    .map_or(note.time.0 + 10_000, |pair| pair.end_time.0);
                (note.lane, note.time.0, end)
            })
            .collect();
        presses.sort_by_key(|&(_, press, _)| press);
        let first = play_screen_with(text, options.clone(), second, &presses, 1_000);
        for step in [16_667, 33_333] {
            assert_eq!(
                play_screen_with(text, options.clone(), second, &presses, step),
                first,
                "{second:?} {step}"
            );
        }
        (first.0, first.1, first.2, first.3, first.5, first.6)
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

    /// Chart A: three notes and a BGM key sound at 3000 ms (an EXTRA NOTE becomes a fourth note).
    const O7_A: &str = "#PLAYER 1\n#BPM 120\n#RANK 2\n#WAV01 k.wav\n#WAV02 a.wav\n#00111:01\n#00101:0002\n#00212:01\n#00313:01\n";
    /// Chart B: two scratch notes (2000 and 3000 ms) and two key notes.
    const O7_B: &str = "#PLAYER 1\n#BPM 120\n#RANK 2\n#WAV01 k.wav\n#WAV02 a.wav\n#00116:0101\n#00211:01\n#00312:01\n";

    fn extra_note() -> PlaySessionOptions {
        let mut options = no_assist_options(RuleMode::Lr2);
        options.assist.extra_note_depth = 1;
        options
    }

    fn auto_scratch() -> PlaySessionOptions {
        let mut options = no_assist_options(RuleMode::Lr2);
        options.assist.auto_scratch = true;
        options
    }

    /// O7-1a: single play of chart A with EXTRA NOTE: 4 notes, all PGREAT.
    #[test]
    fn o7_1a_a_single_play_counts_the_extra_note() {
        let (pgreat, ex, bp, total, rate, _) =
            play_all_in_three_updates(O7_A, &extra_note(), Second::Single);
        assert_eq!((pgreat, ex, bp, total, rate), (4, 8, 0, 4, 1.0));
    }

    /// O7-1b: the opponent-less G-BATTLE scores the same: the copy does not halve the extra note away.
    #[test]
    fn o7_1b_a_g_battle_without_an_opponent_counts_the_extra_note() {
        let (pgreat, ex, bp, total, rate, _) =
            play_all_in_three_updates(O7_A, &extra_note(), Second::AutoCopy);
        assert_eq!((pgreat, ex, bp, total, rate), (4, 8, 0, 4, 1.0));
    }

    /// O7-1c / d: AUTO SCRATCH on chart B: the scratch notes are not scored, in either screen.
    #[test]
    fn o7_1cd_auto_scratch_takes_its_notes_off_the_total_in_both_screens() {
        for second in [Second::Single, Second::AutoCopy] {
            let (pgreat, ex, bp, total, rate, _) =
                play_all_in_three_updates(O7_B, &auto_scratch(), second);
            assert_eq!((pgreat, ex, bp, total, rate), (2, 4, 0, 2, 1.0), "{second:?}");
        }
    }

    /// O7-1e: the chart whose LN replaces a mine, in the opponent-less G-BATTLE: the load total, 1.
    #[test]
    fn o7_1e_a_replaced_mine_keeps_the_load_total_in_a_g_battle() {
        let options = no_assist_options(RuleMode::Lr2);
        let (pgreat, ex, _, total, rate, _) =
            play_all_in_three_updates(M_TEXT, &options, Second::AutoCopy);
        assert_eq!((pgreat, ex, total, rate), (1, 2, 1, 1.0));
    }

    /// O7-1f: the same chart with an EXTRA NOTE and one more note: the G-BATTLE scores as a single play.
    #[test]
    fn o7_1f_a_replaced_mine_and_an_extra_note_score_as_a_single_play() {
        let text = format!("{M_TEXT}#00101:0002\n#00313:01\n");
        let single = play_all_in_three_updates(&text, &extra_note(), Second::Single);
        let battle = play_all_in_three_updates(&text, &extra_note(), Second::AutoCopy);
        assert_eq!(battle, single);
        assert!(single.3 > 1, "{single:?}");
    }

    /// O7-1g: with an opponent the first player scores as in O7-1a; the opponent's chart has no extra note.
    #[test]
    fn o7_1g_an_opponent_chart_keeps_its_own_total() {
        let (pgreat, ex, bp, total, rate, opponent) =
            play_all_in_three_updates(O7_A, &extra_note(), Second::ReplayOpponent);
        assert_eq!((pgreat, ex, bp, total, rate), (4, 8, 0, 4, 1.0));
        assert_eq!(opponent, Some(3));
    }

    /// O7-1h: Beatoraja is unchanged: O7-1b and O7-1d score as the single play.
    #[test]
    fn o7_1h_beatoraja_scores_a_g_battle_as_a_single_play() {
        for (text, mut options) in [(O7_A, extra_note()), (O7_B, auto_scratch())] {
            options.rule_mode = RuleMode::Beatoraja;
            let single = play_all_in_three_updates(text, &options, Second::Single);
            let battle = play_all_in_three_updates(text, &options, Second::AutoCopy);
            assert_eq!(battle, single);
        }
    }

    /// O18: an AUTOPLAY BATTLE whose two sides read different `#RANDOM` branches (CHART
    /// REPLICATION NONE): the first side has notes at 2 s and 8 s, the second at 2 s and 3 s. A
    /// seek to 4 s must leave the first side's note at 8 s unprocessed, as the play from the start
    /// does: the notes the seek fills in for the second side are not the first player's.
    #[test]
    fn o18_a_seek_keeps_the_first_players_unprocessed_notes_with_different_random_branches() {
        use bmz_gameplay::session::{advance_session_frame, prepare_viewer_seek};
        let text = "#PLAYER 1\n#BPM 120\n#WAV01 key.wav\n#00111:01\n#RANDOM 2\n#IF 1\n\
                    #00411:01\n#ENDIF\n#IF 2\n#00111:0001\n#ENDIF\n#ENDRANDOM\n";
        let mut options = no_assist_options(RuleMode::Lr2);
        options.session_mode = SessionMode::AutoplayBattle;
        options.autoplay = true;
        options.lr2_seed = Some(0);
        let mut opponent_options = options.clone();
        opponent_options.lr2_seed = Some(1);
        opponent_options.session_mode = SessionMode::Normal;
        opponent_options.autoplay = false;
        options.battle_opponent =
            Some(BattleOpponentOptions { replay_player: None, ..battle_opponent_options() });
        let mut chart = read(text, &options).chart;
        let opponent = read(text, &opponent_options).chart;
        apply_battle_opponent_chart(&mut chart, &opponent);
        options.opponent_chart = Some(Arc::new(opponent));
        let mut profile =
            crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = RuleMode::Lr2;
        let chart = Arc::new(chart);
        let build = || build_game_session(chart.clone(), &profile, options.clone());
        let state_at_4010 = |mut session: bmz_gameplay::session::GameSession, from: i64| {
            let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
            let mut now = from;
            while now <= 4_010_000 {
                session.audio_clock.pause_at(TimeUs(now));
                advance_session_frame(&mut session, &mut audio);
                now += 16_667;
            }
            let rival_past = session.opponent.independent.as_ref().unwrap().score.past_notes;
            let exhausted = session.judge.is_exhausted(&session.chart);
            (
                exhausted,
                session.request_manual_stop(),
                session.score.past_notes,
                rival_past,
                session.opponent.score.as_ref().map(|score| score.past_notes),
            )
        };
        let full = state_at_4010(build(), 0);
        assert_eq!((full.0, full.1), (false, true), "{full:?}");
        for seek in [4_000_000, 3_500_000] {
            let mut session = build();
            prepare_viewer_seek(&mut session, TimeUs(seek));
            assert_eq!(state_at_4010(session, seek), full, "seek {seek}");
        }
    }

    /// O10-2: the chart `N`: a mine on KEY2 at 2000 ms, a note on KEY1 at 6000 ms.
    const N_TEXT: &str = "#BPM 120\n#RANK 2\n#WAV01 k.wav\n#00311:01\n#001D2:01\n";

    fn no_mine(options: PlaySessionOptions) -> PlaySessionOptions {
        let mut options = options;
        options.assist.mine_mode = crate::config::profile_config::AssistMineMode::Remove;
        options
    }

    fn battle_no_mine(double: DoubleOption) -> PlaySessionOptions {
        no_mine(double_options(RuleMode::Lr2, double, ArrangeOption::Normal, ArrangeOption::Normal))
    }

    /// OpenLR2's time of the note, as the judge reads it.
    fn exact_of(chart: &PlayableChart, note: &NoteEvent) -> Option<f64> {
        chart.metadata.legacy_note_ms.as_ref()?.get(&note.id).copied()
    }

    /// The notes of `kind` on `lane`.
    fn notes_on(chart: &PlayableChart, lane: Lane, kind: NoteKind) -> Vec<NoteEvent> {
        chart.lane_notes[lane.index()].iter().filter(|n| n.kind == kind).cloned().collect()
    }

    /// Every note that has an OpenLR2 time has the time the table says (to the microsecond).
    fn assert_table_matches_times(chart: &PlayableChart) {
        for note in chart.lane_notes.iter().flatten() {
            if let Some(ms) = exact_of(chart, note) {
                assert_eq!((ms * 1_000.0) as i64, note.time.0, "{note:?}");
            }
        }
    }

    /// Every note that has an OpenLR2 time is a note of `baseline` (the chart without the
    /// assist), with the same time: no new note took the ID of a removed one.
    fn assert_table_belongs_to_the_original_notes(chart: &PlayableChart, baseline: &PlayableChart) {
        for note in chart.lane_notes.iter().flatten() {
            if exact_of(chart, note).is_some() {
                let original = baseline.lane_notes.iter().flatten().find(|n| n.id == note.id);
                assert_eq!(original.map(|n| n.time), Some(note.time), "{note:?}");
            }
        }
    }

    const N_BOTH: [(Lane, i64, i64); 2] =
        [(Lane::Key1, 6_000_000, 6_010_000), (Lane::Key8, 6_000_000, 6_010_000)];

    /// O10-2a: NO MINE then D-BATTLE: the copy on KEY8 has the OpenLR2 time of the note on KEY1.
    #[test]
    fn o10_2a_the_battle_copy_keeps_the_time_of_its_source_after_no_mine() {
        for double in BATTLES {
            let chart = read(N_TEXT, &battle_no_mine(double)).chart;
            assert_eq!(chart.total_notes, 2, "{double:?}");
            assert!(lane_of(&chart, NoteKind::Mine).is_empty());
            assert_eq!(lane_of(&chart, NoteKind::Tap), vec![Lane::Key1, Lane::Key8]);
            assert_unique_note_ids(&chart);
            let left = &notes_on(&chart, Lane::Key1, NoteKind::Tap)[0];
            let right = &notes_on(&chart, Lane::Key8, NoteKind::Tap)[0];
            assert_eq!(exact_of(&chart, left), Some(6_000.0), "{double:?}");
            assert_eq!(exact_of(&chart, right), Some(6_000.0), "{double:?}");
            assert_table_matches_times(&chart);
        }
    }

    /// O10-2b / c: both sides are PGREAT at 6000 ms, and nothing is judged at 2201 ms.
    #[test]
    fn o10_2bc_both_sides_of_the_battle_are_judged_at_the_time_of_the_note() {
        for double in BATTLES {
            let chart = read(N_TEXT, &battle_no_mine(double)).chart;
            let (judgements, ex, bp) = play_edges_in_three_updates(&chart, &N_BOTH);
            assert_eq!(judgements.len(), 2, "{double:?} {judgements:?}");
            assert!(
                judgements.iter().all(|j| j.1 == Judge::PGreat && j.3 == 6_000_000),
                "{double:?} {judgements:?}"
            );
            assert_eq!((ex, bp), (4, 0), "{double:?}");
        }
    }

    /// O10-2d: a G-BATTLE without an opponent: the first side is the chart's, and AUTO plays the
    /// copy at its time.
    #[test]
    fn o10_2d_a_g_battle_without_an_opponent_plays_the_copy_at_its_time() {
        let options = no_mine(no_assist_options(RuleMode::Lr2));
        let (pgreat, ex, bp, total, lanes) = {
            let first = play_screen_with(
                N_TEXT,
                options.clone(),
                Second::AutoCopy,
                &[(Lane::Key1, 6_000_000, 6_010_000)],
                1_000,
            );
            for step in [16_667, 33_333] {
                let again = play_screen_with(
                    N_TEXT,
                    options.clone(),
                    Second::AutoCopy,
                    &[(Lane::Key1, 6_000_000, 6_010_000)],
                    step,
                );
                assert_eq!(again, first, "{step}");
            }
            (first.0, first.1, first.2, first.3, first.4)
        };
        assert_eq!((pgreat, ex, bp, total), (1, 2, 0, 1), "{lanes:?}");
        assert_eq!(lanes, vec![Lane::Key1, Lane::Key8]);
    }

    /// O10-2e: with an opponent chart the 2P display notes have the times of the opponent chart.
    /// (The opponent is loaded as a single play, without the first player's assists.)
    #[test]
    fn o10_2e_the_display_notes_of_the_opponent_have_its_times() {
        let mut chart = read(N_TEXT, &no_mine(no_assist_options(RuleMode::Lr2))).chart;
        let opponent = read(N_TEXT, &no_assist_options(RuleMode::Lr2)).chart;
        apply_battle_opponent_chart(&mut chart, &opponent);
        assert_unique_note_ids(&chart);
        let own = &notes_on(&chart, Lane::Key1, NoteKind::Tap)[0];
        assert_eq!(exact_of(&chart, own), Some(6_000.0));
        let theirs = &notes_on(&chart, Lane::Key8, NoteKind::Tap)[0];
        assert_eq!(exact_of(&chart, theirs), Some(6_000.0));
        let mine = &notes_on(&chart, Lane::Key9, NoteKind::Mine)[0];
        assert_eq!(exact_of(&chart, mine), Some(2_000.0));
        assert!(notes_on(&chart, Lane::Key2, NoteKind::Mine).is_empty());
        assert_table_matches_times(&chart);
    }

    /// O10-2f / g: the notes the assists add have no OpenLR2 time, and no ID of the table.
    #[test]
    fn o10_2fg_a_note_the_assists_add_does_not_take_a_removed_notes_time() {
        // Notes before and after the key sound make room for an extra note; the mine on the last
        // lane has the largest ID, so NO MINE leaves its time behind.
        let text = "#BPM 120\n#RANK 2\n#WAV01 k.wav\n#WAV02 a.wav\n#00311:01\n#00112:01\n#00212:01\n#001D5:01\n#00101:0002\n".to_string();
        let baseline = read(&text, &no_assist_options(RuleMode::Lr2)).chart;
        let mut extra = no_mine(no_assist_options(RuleMode::Lr2));
        extra.assist.extra_note_depth = 1;
        let mut adds = no_assist_options(RuleMode::Lr2);
        adds.assist.mine_mode = crate::config::profile_config::AssistMineMode::AddBlank;
        adds.assist.long_note_mode = crate::config::profile_config::AssistLongNoteMode::AddLn;
        let mut removes = no_assist_options(RuleMode::Lr2);
        removes.assist.long_note_mode = crate::config::profile_config::AssistLongNoteMode::Remove;
        for (index, options) in [extra, adds, removes].into_iter().enumerate() {
            let chart = read(&text, &options).chart;
            if index == 0 {
                // NO MINE took one note off and EXTRA NOTE added one.
                assert_eq!(chart.lane_notes.iter().flatten().count(), 4);
            }
            assert_unique_note_ids(&chart);
            assert_table_belongs_to_the_original_notes(&chart, &baseline);
            assert_table_matches_times(&chart);
            let table = chart.metadata.legacy_note_ms.as_ref().unwrap();
            for note in chart.lane_notes.iter().flatten() {
                let original = baseline.lane_notes.iter().flatten().any(|n| n.id == note.id);
                assert_eq!(table.contains_key(&note.id), original, "{note:?}");
            }
        }
    }

    /// O10-2h: without NO MINE both mines keep their time.
    #[test]
    fn o10_2h_the_battle_with_a_mine_keeps_both_mines_times() {
        for double in BATTLES {
            let options =
                double_options(RuleMode::Lr2, double, ArrangeOption::Normal, ArrangeOption::Normal);
            let chart = read(N_TEXT, &options).chart;
            for lane in [Lane::Key2, Lane::Key9] {
                let mine = &notes_on(&chart, lane, NoteKind::Mine)[0];
                assert_eq!(exact_of(&chart, mine), Some(2_000.0), "{double:?} {lane:?}");
            }
            // The mines' free slots are POORs at 2002 ms and use up the total (2) of LR2's count: the
            // notes after them are not judged, whatever the time of the copy is.
            let (judgements, ex, bp) = play_edges_in_three_updates(&chart, &N_BOTH);
            let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1, j.3)).collect();
            assert_eq!(
                judged,
                vec![(Lane::Key2, Judge::Poor, 2_002_000), (Lane::Key9, Judge::Poor, 2_002_000)],
                "{double:?}"
            );
            assert_eq!((ex, bp), (0, 2), "{double:?}");
        }
    }

    /// O10-2i: a time that is not a whole number of microseconds is the same on both sides, bit for bit.
    #[test]
    fn o10_2i_the_copy_has_the_same_bits_of_time() {
        let text = "#BPM 131\n#RANK 2\n#WAV01 k.wav\n#00311:01\n";
        for double in BATTLES {
            let chart = read(text, &battle_no_mine(double)).chart;
            let left = &notes_on(&chart, Lane::Key1, NoteKind::Tap)[0];
            let right = &notes_on(&chart, Lane::Key8, NoteKind::Tap)[0];
            let (l, r) = (exact_of(&chart, left).unwrap(), exact_of(&chart, right).unwrap());
            assert_eq!(l.to_bits(), r.to_bits(), "{double:?}");
            assert_ne!(l, l.trunc(), "the time is not a whole millisecond");
        }
    }

    /// O10-2j: under Beatoraja there is no OpenLR2 time and both notes are PGREAT.
    #[test]
    fn o10_2j_beatoraja_has_no_openlr2_times() {
        let mut options = battle_no_mine(DoubleOption::Battle);
        options.rule_mode = RuleMode::Beatoraja;
        let chart = read(N_TEXT, &options).chart;
        assert!(chart.metadata.legacy_note_ms.is_none());
        let (pgreat, ex, bp, total, _, _, _) =
            play_screen_with(N_TEXT, options, Second::Single, &N_BOTH, 1_000);
        assert_eq!((pgreat, ex, bp, total), (2, 4, 0, 2));
    }

    /// O10-3: the chart `S`: bar 1 is 2 ms long (2000 to 2002 ms) with a FREE ZONE on the scratch lane
    /// from its head to 1/3 (2000.666 ms), a scratch note at 1/2 (2001 ms) and KEY1 at the head of
    /// bar 2 (2002 ms).
    const S_TEXT: &str =
        "#BPM 120\n#RANK 2\n#WAV01 k.wav\n#00102:0.001\n#001SG:010100\n#00116:0001\n#00211:01\n";

    const S_BOTH: [(Lane, i64, i64); 2] =
        [(Lane::Scratch, 2_001_000, 2_001_500), (Lane::Key1, 2_002_000, 2_002_500)];

    /// O10-3j: the scratch note after the zone is scored on its own, and so is KEY1; the zone
    /// is a POOR.
    #[test]
    fn o10_3j_the_scratch_note_after_the_zone_is_scored_on_its_own() {
        let chart = read(S_TEXT, &no_assist_options(RuleMode::Lr2)).chart;
        assert_eq!(chart.total_notes, 3);
        let (judgements, ex, bp) = play_edges_in_three_updates(&chart, &S_BOTH);
        let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1, j.3)).collect();
        // The zone ends at 2000.666 ms and is settled by the poll of 2001 ms, after that poll's
        // judgement of the scratch note.
        assert_eq!(
            judged,
            vec![
                (Lane::Scratch, Judge::PGreat, 2_001_000),
                (Lane::Scratch, Judge::Poor, 2_001_000),
                (Lane::Key1, Judge::PGreat, 2_002_000),
            ]
        );
        assert_eq!((ex, bp), (4, 1));
        for second in [Second::Single, Second::ReplayOpponent, Second::AutoCopy] {
            let (pgreat, ex, bp, total, _) =
                play_screen_in_three_updates(S_TEXT, RuleMode::Lr2, second, &S_BOTH);
            assert_eq!((pgreat, ex, bp, total), (2, 4, 1, 3), "{second:?}");
        }
    }

    /// O10-3k: nothing is operated: the zone, the scratch note and KEY1 are POOR (BP 3).
    #[test]
    fn o10_3k_without_input_all_three_are_poor() {
        let chart = read(S_TEXT, &no_assist_options(RuleMode::Lr2)).chart;
        let (judgements, ex, bp) = play_edges_in_three_updates(&chart, &[]);
        let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1, j.3)).collect();
        assert_eq!(
            judged,
            vec![
                (Lane::Scratch, Judge::Poor, 2_001_000),
                (Lane::Scratch, Judge::Poor, 2_202_000),
                (Lane::Key1, Judge::Poor, 2_203_000),
            ]
        );
        assert_eq!((ex, bp), (0, 3));
        for second in [Second::Single, Second::ReplayOpponent, Second::AutoCopy] {
            let (pgreat, ex, bp, total, _) =
                play_screen_in_three_updates(S_TEXT, RuleMode::Lr2, second, &[]);
            assert_eq!((pgreat, ex, bp, total), (0, 0, 3, 3), "{second:?}");
        }
    }

    /// O10-3l: full AUTO: three PGREAT, EX 6.
    #[test]
    fn o10_3l_an_auto_play_judges_all_three_as_pgreat() {
        let chart = read(S_TEXT, &no_assist_options(RuleMode::Lr2)).chart;
        for step in [1_000, 16_667, 400] {
            let mut profile =
                crate::config::profile_config::ProfileConfig::new_default("test", "Test", 1);
            profile.play.rule_mode = RuleMode::Lr2;
            let mut session = build_game_session(
                Arc::new(chart.clone()),
                &profile,
                PlaySessionOptions { rule_mode: RuleMode::Lr2, ..Default::default() },
            );
            session.autoplay = Some(bmz_gameplay::autoplay::AutoplayController::default());
            let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
            let mut now = 0;
            while now <= 4_000_000 {
                session.audio_clock.pause_at(TimeUs(now));
                bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
                now += step;
            }
            let judges = &session.score.judges;
            assert_eq!(judges.fast_pgreat + judges.slow_pgreat, 3, "step {step}");
            assert_eq!((session.score.ex_score(), session.score.bp()), (6, 0), "step {step}");
        }
    }

    /// O10-3m: the owner's chart with a STOP: bar 1 is inside one tick, the zone ends at 2000.52 ms,
    /// before the STOP and bar 2 (4000.781 ms). Nothing pressed: the zone is a POOR at the poll of
    /// 2001 ms; a press at 3000 ms is outside the zone (not a GOOD of it).
    const ST_TEXT: &str = "#BPM 120\n#RANK 2\n#WAV01 k.wav\n#STOP01 192\n#00102:0.000390625\n#001SG:010001\n#00109:00000001\n#00211:01\n";

    #[test]
    fn o10_3m_the_zone_before_a_stop_ends_at_its_own_time() {
        let chart = read(ST_TEXT, &no_assist_options(RuleMode::Lr2)).chart;
        assert_eq!(chart.total_notes, 2);
        assert_eq!(chart.metadata.free_zones[0].end_time.0, 2_000_520);
        let (judgements, ex, bp) = play_edges_in_three_updates(&chart, &[]);
        let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1, j.3)).collect();
        let expected =
            vec![(Lane::Scratch, Judge::Poor, 2_001_000), (Lane::Key1, Judge::Poor, 4_201_000)];
        assert_eq!(judged, expected);
        assert_eq!((ex, bp), (0, 2));
        let (judgements, ex, bp) =
            play_edges_in_three_updates(&chart, &[(Lane::Scratch, 3_000_000, 3_010_000)]);
        let judged: Vec<_> = judgements.iter().map(|j| (j.0, j.1, j.3)).collect();
        // The zone is already a POOR when the press comes: no GOOD of the zone.
        assert_eq!(judged, expected);
        assert_eq!((ex, bp), (0, 2));
    }

    /// O12: one note on KEY1 at 2000 ms, `#TOTAL 1`, and a data line of channel 18 for 7 keys.
    const FC_TEXT: &str = "#BPM 120\n#RANK 2\n#TOTAL 1\n#WAV01 k.wav\n#00111:01\n#00118:00\n";

    /// A session of `text` under `rule_mode` played from `presses` (lane, press, release in µs)
    /// until the end of the song.
    fn play_to_the_end(
        text: &str,
        rule_mode: RuleMode,
        presses: &[(Lane, i64, i64)],
        step: i64,
    ) -> bmz_gameplay::session::GameSession {
        use bmz_core::input::InputKind;
        use bmz_core::replay::ReplayEvent;
        let options = no_assist_options(rule_mode);
        let chart = read(text, &options).chart;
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
        let mut now = 0;
        while now <= 8_000_000 {
            session.audio_clock.pause_at(TimeUs(now));
            bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
            now += step;
        }
        session
    }

    /// O12-1k: a play of one note with `#TOTAL 1` ends at 21% of the gauge, below the border. Under
    /// LR2 it is a FULL COMBO all the same, with nothing counted as missed; the saved lamp
    /// is not FAILED either.
    #[test]
    fn o12_1k_a_full_combo_below_the_border_is_full_combo_under_lr2() {
        for step in [1_000, 16_667, 400] {
            let session = play_to_the_end(
                FC_TEXT,
                RuleMode::Lr2,
                &[(Lane::Key1, 2_000_000, 2_010_000)],
                step,
            );
            assert_eq!(session.state, bmz_gameplay::session::PlayState::Finished);
            let result = crate::screens::play_finish::play_result_from_session(&session);
            assert_eq!(result.clear_type, bmz_core::clear::ClearType::FullCombo, "step {step}");
            assert_eq!(result.gauge_value, 21.0);
            assert_eq!((result.record_bp(), result.record_cb()), (0, 0));
        }
    }

    /// O14-1: KEY2 is pressed before the LN of KEY1 and the note count drops by one (the LN
    /// replaces the note it overlaps): two notes are processed of a total of one, the max combo is
    /// two and the gauge is full, yet OpenLR2's `CheckClear` (and the comparison tool) say FAILED.
    #[test]
    fn o14_1_an_lr2_play_with_more_notes_processed_than_the_total_is_failed() {
        const TEXT: &str =
            "#BPM 120\n#WAV01 k.wav\n#00151:00010100\n#001D1:00020000\n#00112:01\n#00118:00\n";
        for step in [1_000, 16_667, 400] {
            let session = play_to_the_end(
                TEXT,
                RuleMode::Lr2,
                &[(Lane::Key2, 2_000_000, 2_100_000), (Lane::Key1, 2_500_000, 3_000_000)],
                step,
            );
            let result = crate::screens::play_finish::play_result_from_session(&session);
            assert_eq!(
                (
                    session.scored_total_notes,
                    session.score.past_notes,
                    session.score.max_combo,
                    session.score.ex_score(),
                    result.gauge_value
                ),
                (1, 2, 2, 4, 100.0)
            );
            assert_eq!(result.clear_type, bmz_core::clear::ClearType::Failed, "step {step}");
        }
    }

    /// O12-1l / m: Beatoraja keeps FAILED below the border, and so does an LR2 play with no input.
    #[test]
    fn o12_1lm_the_other_plays_stay_failed() {
        let session = play_to_the_end(
            FC_TEXT,
            RuleMode::Beatoraja,
            &[(Lane::Key1, 2_000_000, 2_010_000)],
            1_000,
        );
        let result = crate::screens::play_finish::play_result_from_session(&session);
        assert_eq!(result.clear_type, bmz_core::clear::ClearType::Failed);
        let session = play_to_the_end(FC_TEXT, RuleMode::Lr2, &[], 1_000);
        let result = crate::screens::play_finish::play_result_from_session(&session);
        assert_eq!(result.clear_type, bmz_core::clear::ClearType::Failed);
        assert_eq!((result.record_bp(), result.record_cb()), (1, 1));
    }

    /// The skin state of the finished play, with what the snapshot of the play gives it.
    fn skin_point_score_of(session: &bmz_gameplay::session::GameSession, result: bool) -> i64 {
        let snapshot = crate::screens::play_snapshot::build_render_snapshot(
            session,
            TimeUs(8_000_000),
            &[],
            None,
        );
        let state = bmz_render::skin::SkinDrawState {
            skin_attempt: snapshot.skin_attempt,
            rule_mode_index: crate::skin_extension::rule_mode_index(session.rule_mode),
            max_combo: snapshot.max_combo,
            total_notes: snapshot.total_notes,
            judge_counts: snapshot.judge_counts,
            result_failed: result.then_some(false),
            ..Default::default()
        };
        bmz_render::skin::lua_main_state_number(100, &state)
    }

    /// O12-2p / q / r: one GREAT of one note shows 100,000 under LR2 (on the play and the result
    /// screen), and the key mode's points under Beatoraja.
    #[test]
    fn o12_2pqr_the_normal_score_of_a_play_follows_the_rule() {
        assert_eq!(
            crate::skin_extension::rule_mode_index(RuleMode::Lr2),
            bmz_render::snapshot::LR2_RULE_MODE_INDEX
        );
        // 30 ms late is a GREAT under LR2 (PGREAT 18 ms, GREAT 40 ms at RANK 2).
        let press = [(Lane::Key1, 2_030_000, 2_040_000)];
        let session = play_to_the_end(FC_TEXT, RuleMode::Lr2, &press, 1_000);
        assert_eq!(session.score.ex_score(), 1);
        for result in [false, true] {
            assert_eq!(skin_point_score_of(&session, result), 100_000, "result {result}");
        }
        // O14-2: 5 keys under LR2 show the points halved: a PGREAT of one note is 100,000.
        let five_keys = FC_TEXT.replace("#00118:00\n", "");
        let session = play_to_the_end(
            &five_keys,
            RuleMode::Lr2,
            &[(Lane::Key1, 2_000_000, 2_010_000)],
            1_000,
        );
        assert_eq!(session.chart.layout_key_mode().raw(), KeyMode::K5);
        assert_eq!(skin_point_score_of(&session, false), 100_000);
        let session = play_to_the_end(FC_TEXT, RuleMode::Beatoraja, &press, 1_000);
        assert_eq!(session.chart.layout_key_mode().raw(), KeyMode::K5);
        // Beatoraja's 5 keys: 100,000 for a GREAT of one note, as before.
        assert_eq!(skin_point_score_of(&session, false), 100_000);
    }

    /// O12-B: a mine hit under LR2 is a BP and an early empty POOR: not a CB, not a POOR, not a
    /// late POOR (the SLOW total of the skin). Beatoraja has no hit mine in the score.
    #[test]
    fn o12_b_a_hit_mine_is_a_bp_and_an_empty_poor_not_a_late_poor() {
        let session = play_to_the_end(
            &format!("{N_TEXT}#00132:01\n"),
            RuleMode::Lr2,
            &[(Lane::Key2, 1_000_000, 2_500_000), (Lane::Key1, 6_000_000, 6_010_000)],
            1_000,
        );
        let judges = &session.score.judges;
        assert_eq!((judges.fast_poor, judges.slow_poor), (0, 0));
        assert_eq!((judges.fast_empty_poor, judges.slow_empty_poor), (1, 0));
        assert_eq!((session.score.bp(), session.score.cb()), (1, 0));
        let snapshot = crate::screens::play_snapshot::build_render_snapshot(
            &session,
            TimeUs(8_000_000),
            &[],
            None,
        );
        assert_eq!((snapshot.judge_counts.pgreat, snapshot.judge_counts.poor), (1, 0));
        assert_eq!(snapshot.judge_counts.empty_poor, 1);
        let result = crate::screens::play_finish::play_result_from_session(&session);
        assert_eq!((result.record_bp(), result.record_cb()), (1, 0));
    }
}
