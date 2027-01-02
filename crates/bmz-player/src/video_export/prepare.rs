use super::*;
use crate::{
    config::{
        load::{load_app_config, load_profile_config},
        profile_config::{ModeJudgeConfig, ProfileConfig},
    },
    paths::ProfilePaths,
    screens::play_session::{
        PlaySessionOptions, PreparedPlayChart, PreparedPlaySession,
        build_prepared_play_session_from_preloaded, preload_prepared_play_chart,
        prepare_play_chart,
    },
    screens::select_model::ReplaySlotSelection,
    storage::{
        import::ImportedChart,
        library_db::LibraryDatabase,
        migration::{LIBRARY_MIGRATIONS, run_migrations},
        replay::ReplayFile,
        score_db::ScoreDatabase,
    },
};
use bmz_chart::model::PlayableChart;
use bmz_gameplay::input::backend::NullInputBackend;
use bmz_render::snapshot::DifficultyTableMemberships;

#[derive(Clone)]
#[cfg_attr(any(windows, test), derive(serde::Serialize, serde::Deserialize))]
pub(super) struct ResultBest {
    pub clear: String,
    pub numeric_score_available: bool,
    pub records: bmz_skin::SkinChartRecords,
}

pub struct Prepared {
    pub(super) result_best: Option<ResultBest>,
    pub table_level: String,
    pub play: PreparedPlaySession,
    pub difficulty_tables: DifficultyTableMemberships,
    pub profile: ProfileConfig,
    pub(super) input_judge: ModeJudgeConfig,
    pub best: Option<u32>,
    pub ghost: Option<Vec<u8>>,
    pub replay: Option<ReplayFile>,
    pub seed: u64,
    pub mode: crate::select_options::SessionMode,
}

impl Prepared {
    pub(super) fn metadata_profile(&self) -> ProfileConfig {
        // Branching or key conversion may change the input layout. Keep
        // the registered scoring options used to select the replay.
        let mut profile = self.profile.clone();
        profile.activate_input_mode(self.play.session.key_modes().input());
        profile
    }
}

pub(super) struct ExportInputs {
    result_best: Option<ResultBest>,
    pub chart_path: PathBuf,
    pub table_level: String,
    difficulty_tables: DifficultyTableMemberships,
    pub prepared_chart: PreparedPlayChart,
    library: LibraryDatabase,
    chart_id: i64,
    #[cfg(any(windows, test))]
    encoding: Option<String>,
    #[cfg(windows)]
    sound_files: Vec<(PathBuf, SoundFileStamp)>,
    play_options: PlaySessionOptions,
    profile: ProfileConfig,
    best: Option<u32>,
    ghost: Option<Vec<u8>>,
    replay: Option<ReplayFile>,
    seed: u64,
}

#[cfg(test)]
pub(super) fn prepare(
    options: &VideoExportOptions,
    paths: &AppPaths,
    profile_id: Option<&str>,
) -> Result<Prepared> {
    load_inputs(options, paths, profile_id)?.start()
}

impl ExportInputs {
    pub fn start(mut self) -> Result<Prepared> {
        let started_at = Instant::now();
        // Both export backends import into a private library. Its first #RANDOM
        // draw can differ from the registered chart used to select the profile.
        // Keep that profile for settings absent from an older replay.
        let registered = self.profile.active_source_mode;
        if self.prepared_chart.chart.profile_key_mode() != registered {
            let chart = std::sync::Arc::make_mut(&mut self.prepared_chart.chart);
            chart.metadata.registered_key_mode =
                (registered != chart.source_key_mode()).then_some(registered);
        }
        if let Some(resources) = &self.prepared_chart.archive_resources {
            crate::archive_resources::load_deferred_chart_assets(
                resources.clone(),
                &self.chart_path,
                &self.prepared_chart.chart,
            )?;
        }
        #[cfg(windows)]
        if self.prepared_chart.archive_resources.is_none() {
            validate_sound_files(&self.prepared_chart.chart, &self.sound_files)?;
        }
        let mut preloaded = preload_prepared_play_chart(
            &self.library,
            self.chart_id,
            self.prepared_chart,
            &self.play_options,
            started_at,
            |_, _| {},
        )?;
        #[cfg(windows)]
        if preloaded.archive_resources.is_none() {
            validate_sound_files(&preloaded.chart, &self.sound_files)?;
        }
        crate::app::apply_preloaded_hs_fix(&self.profile, &mut preloaded, &mut self.play_options);
        let mode = self.play_options.session_mode;
        let mut play = build_prepared_play_session_from_preloaded(
            preloaded,
            &self.profile,
            self.play_options,
            Box::new(NullInputBackend),
        );
        play.skin_attempt.chart_records =
            self.result_best.as_ref().map(|b| b.records).unwrap_or_default();
        play.session.offsets.input_offset_us = 0;
        play.session.input_offset_auto_adjust_enabled = false;
        play.session.input_offset_auto_adjust = None;
        // Resolve FAST/SLOW once for the final layout. Keep the native profile
        // intact for replay options and both export backends.
        let input_judge = self
            .profile
            .play_mode_config(play.session.key_modes().input())
            .judge_settings(&self.profile.judge);
        Ok(Prepared {
            input_judge,
            result_best: self.result_best,
            table_level: self.table_level,
            play,
            difficulty_tables: self.difficulty_tables,
            profile: self.profile,
            best: self.best,
            ghost: self.ghost,
            replay: self.replay,
            seed: self.seed,
            mode,
        })
    }
}

#[cfg(test)]
pub(super) fn load_inputs(
    options: &VideoExportOptions,
    paths: &AppPaths,
    profile_id: Option<&str>,
) -> Result<ExportInputs> {
    load_inputs_with_profile(options, paths, profile_id, None)
}

pub(super) fn load_inputs_with_profile(
    options: &VideoExportOptions,
    paths: &AppPaths,
    profile_id: Option<&str>,
    profile: Option<queued::QueuedExportProfile>,
) -> Result<ExportInputs> {
    let seed = match options.seed {
        Some(seed) => seed,
        None => super::random_id()?.as_u128() as u64,
    };
    load_inputs_with_seed(options, paths, profile_id, profile, seed)
}

/// A CLI export has no Select snapshot. Prefer the registered path when
/// copies were scanned with different branches. Identical bytes can have
/// different layouts in BMS and PMS, including inside song archives.
pub(crate) fn registered_slot_selection(
    paths: &AppPaths,
    chart_path: &Path,
    sha256: [u8; 32],
    profile: &ProfileConfig,
) -> Result<Option<ReplaySlotSelection>> {
    if !paths.library_db.is_file() {
        return Ok(None);
    }
    let db = LibraryDatabase::open_read_only(&paths.library_db)?;
    db.with_export_charts(sha256, |charts| {
        if charts.is_empty() {
            return Ok(None);
        }
        let exact = db.matching_chart_id(chart_path, charts)?;
        let format = bmz_chart::import::chart_source_format(chart_path);
        // The path lookup also tries the canonical symlink target. Its
        // extension may differ from the requested chart's format.
        let preferred = charts.iter().filter(|row| Some(row.chart_id) == exact);
        let others = charts.iter().filter(|row| Some(row.chart_id) != exact);
        let chart = preferred.chain(others).find(|row| {
            row.source_path.as_deref().is_some_and(|path| {
                bmz_chart::import::chart_source_format(Path::new(path)) == format
            })
        });
        let Some(chart) = chart else { return Ok(None) };
        Ok(Some(ReplaySlotSelection::for_chart(
            chart,
            profile,
            crate::app::offline_play_options(profile).double_option,
        )))
    })
}

pub(super) fn load_inputs_with_seed(
    options: &VideoExportOptions,
    paths: &AppPaths,
    profile_id: Option<&str>,
    profile: Option<queued::QueuedExportProfile>,
    seed: u64,
) -> Result<ExportInputs> {
    let app = if paths.config_toml.exists() {
        load_app_config(&paths.config_toml)?
    } else {
        Default::default()
    };
    let profile_id = profile_id.unwrap_or(&app.active_profile);
    let profile_paths: ProfilePaths = crate::paths::resolve_profile_paths(paths, profile_id)?;
    let mut queued = profile;
    let (mut profile, ir_table_source_prefix) = match queued.as_mut() {
        Some(snapshot) => {
            (toml::from_str(&snapshot.profile_toml)?, snapshot.ir_table_source_prefix.take())
        }
        None => {
            let profile = load_profile_config(&profile_paths.profile_toml)
                .with_context(|| format!("cannot read profile {profile_id}"))?;
            let prefix = crate::ir::table::RianTableIdentity::from_ir_config(&profile.ir)
                .map(|identity| identity.source_prefix().to_owned());
            (profile, prefix)
        }
    };
    profile.skin.migrate_lr2_play_offsets(paths);
    // Parse/cache writes are isolated in an ephemeral library; the user's DBs never migrate.
    let mut library = export_library()?;
    let chart_path = crate::chart_asset::export_chart_path(&options.chart)?;
    let imported = crate::storage::import::import_chart_file_with_encoding_source(
        &mut library,
        &chart_path,
        None,
        Some(seed),
        0,
        Some(&paths.library_db),
    )?;
    let sha256 = imported.chart.identity.file_sha256;
    if let Some(snapshot) = &queued {
        snapshot.verify_chart(sha256)?;
    }
    let result_mode = queued.as_ref().and_then(|snapshot| snapshot.result_source_mode);
    let queued_slot = queued.as_ref().and_then(|snapshot| snapshot.slot_selection);
    let result_replay = queued.and_then(|snapshot| snapshot.result_replay);
    #[cfg(any(windows, test))]
    let encoding = library
        .chart_encoding(&imported.chart.identity.file_sha256)?
        .1
        .map(|encoding| encoding.name().to_owned());
    let mut table_level = String::new();
    let mut difficulty_tables = DifficultyTableMemberships::EMPTY;
    let sources: Vec<_> =
        app.tables.sources.iter().filter(|s| s.enabled).map(|s| s.url.clone()).collect();
    if (!sources.is_empty() || ir_table_source_prefix.is_some()) && paths.library_db.is_file() {
        match LibraryDatabase::open_read_only(&paths.library_db) {
            Ok(db) => {
                difficulty_tables = crate::app::load_difficulty_table_memberships(
                    &db,
                    crate::app::ChartTableHashes::from(&imported.chart.identity),
                    &sources,
                    ir_table_source_prefix.as_deref(),
                )
                .unwrap_or_default();
                if !sources.is_empty()
                    && (!options.skip_decide
                        || !options.skip_result
                        || options
                            .output
                            .file_name()
                            .is_some_and(|name| name.to_string_lossy().contains("{table}")))
                    && let Some(chart) = library.list_charts_by_ids(&[imported.chart_id])?.pop()
                {
                    match crate::screens::select_model::difficulty_table_text_for_chart_with_active_sources(
                        &db, &chart, &sources, None, Some(&sources),
                    ) {
                        Ok(table) => table_level = table.table_level,
                        Err(error) => tracing::warn!(%error, "could not read export chart table level"),
                    }
                }
            }
            Err(error) => tracing::warn!(%error, "could not read export chart difficulty tables"),
        }
    }
    let slot_selection = if let Some(slot) = queued_slot {
        ensure!(options.replay_slot.is_some(), "missing queued replay slot");
        Some(slot)
    } else if options.replay_slot.is_some() {
        registered_slot_selection(paths, &chart_path, sha256, &profile)?
    } else {
        None
    };
    let modes = result_mode
        .or_else(|| slot_selection.map(|slot| slot.source_mode))
        .map(bmz_core::key_mode::PlayKeyModes::from_import)
        .unwrap_or(imported.chart.metadata.key_modes);
    profile.activate_chart_modes(modes.source(), modes.input());
    profile.set_cli_play(options.play_overrides.clone());
    let scores = profile_paths
        .score_db
        .exists()
        .then(|| ScoreDatabase::open_read_only(&profile_paths.score_db))
        .transpose()?;
    let replay = if let Some(file) = result_replay {
        ensure!(
            options.replay_slot.is_none() && options.seed.is_none() && !options.battle,
            "conflicting playback options for result replay"
        );
        ensure!(
            file.chart_sha256_bytes()? == imported.chart.identity.file_sha256,
            "result replay chart changed"
        );
        Some(*file)
    } else if let Some(slot) = options.replay_slot {
        // Export options retain the 1-based CLI / chart tools selection,
        // including when serialized for the video worker. DB rows start at 0.
        ensure!((1..=4).contains(&slot), "replay slot must be 1..4");
        let key = if let Some(selection) = slot_selection {
            selection.key
        } else {
            // Unregistered files have only the layout of this import.
            crate::storage::score_db::ScoreKey::with_options(
                sha256,
                crate::ln_policy::score_ln_policy_for_chart(
                    profile.play.ln_mode_policy,
                    &imported.chart,
                ),
                crate::app::offline_play_options(&profile)
                    .double_option
                    .normalize_for_key_mode(crate::play_key_modes::playback_source_mode(
                        &imported.chart,
                        profile.play.rule_mode,
                        Default::default(),
                    ))
                    .score_bucket(),
                profile.play.rule_mode,
            )
        };
        let record = scores
            .as_ref()
            .context("profile has no score database")?
            .replay_slot(key, slot - 1)?
            .context("replay slot is empty")?;
        let replay_path = profile_paths.root_dir.join(&record.replay_path);
        Some(crate::storage::replay::load_replay_slot(&replay_path, &record)?)
    } else {
        None
    };
    // Result exports have already frozen the source slot and copied the played HS-FIX.
    // A new import can select another branch and must not overwrite that slot.
    if result_mode.is_none() {
        activate_dsc_input(&mut profile, &imported.chart, replay.as_ref());
    }
    // The export profile is a private copy. Keep chart loading, judgement
    // and skin queries on the same rule even for an externally opened replay.
    if let Some(file) = &replay {
        if let Some(rule) = file.playback_rule() {
            profile.play.rule_mode = rule;
        }
        if let Some(setting) = file.recorded_ln_setting()? {
            profile.play.ln_mode_policy = setting;
        }
    }
    let (play_options, prepared_chart) =
        prepare_export_chart(options, &profile, &library, &imported, replay.as_ref(), seed)?;
    #[cfg(windows)]
    let sound_files = if prepared_chart.archive_resources.is_none() {
        sound_files(&prepared_chart.chart)?
    } else {
        Vec::new()
    };
    // Play skins read the same saved record even when Result is skipped.
    let saved = if let Some(db) = &scores {
        db.best_scores_for_charts(&[prepared_chart.score_key])?.pop()
    } else {
        None
    };
    let best = saved.as_ref().map(|b| b.ex_score);
    let result_best = saved.map(|b| ResultBest {
        records: b.skin_chart_records(),
        numeric_score_available: b.numeric_score_available,
        clear: b.clear_type,
    });
    let ghost = scores
        .as_ref()
        .map(|db| {
            let chart = &prepared_chart.chart;
            // A later branch can have more notes than DEFAULT. The snapshot
            // reads only the prefix corresponding to the player's progress.
            if chart.metadata.conditional.is_some() {
                return db.best_ghost_events(prepared_chart.score_key);
            }
            let display_only = chart.metadata.key_modes.has_display_only_opponent();
            let mask = bmz_core::lane::Lane::ALL
                .map(|lane| display_only && chart.layout_key_mode().is_second_player(lane));
            let notes = bmz_gameplay::score::scored_note_count_for_play(
                chart,
                play_options.rule_mode,
                &mask,
                prepared_chart.opponent_chart.is_some(),
            );
            db.best_ghost(prepared_chart.score_key, notes)
        })
        .transpose()?
        .flatten();
    Ok(ExportInputs {
        result_best,
        chart_path,
        table_level,
        difficulty_tables,
        prepared_chart,
        library,
        chart_id: imported.chart_id,
        #[cfg(any(windows, test))]
        encoding,
        #[cfg(windows)]
        sound_files,
        play_options,
        profile,
        best,
        ghost,
        replay,
        seed,
    })
}

fn export_library() -> Result<LibraryDatabase> {
    let mut library = LibraryDatabase::open(Path::new(":memory:"))?;
    run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS)?;
    Ok(library)
}

fn activate_dsc_input(
    profile: &mut ProfileConfig,
    chart: &PlayableChart,
    replay: Option<&ReplayFile>,
) {
    let rule = replay.and_then(ReplayFile::playback_rule).unwrap_or(profile.play.rule_mode);
    let version = replay.map(ReplayFile::lr2_read_version).unwrap_or_default();
    if crate::play_key_modes::uses_lr2_dsc_layout(chart, rule, version) {
        profile.activate_input_mode(bmz_core::key_mode::InputKeyMode::K9);
    }
}

pub(crate) fn activate_autoplay_input(
    options: &VideoExportOptions,
    profile: &mut ProfileConfig,
    library: &LibraryDatabase,
    imported: &ImportedChart,
) -> Result<()> {
    activate_dsc_input(profile, &imported.chart, None);
    let (_, prepared) = prepare_export_chart(
        options,
        profile,
        library,
        imported,
        None,
        options.seed.unwrap_or_default(),
    )?;
    profile.activate_input_mode(prepared.chart.metadata.key_modes.input());
    Ok(())
}

fn prepare_export_chart(
    options: &VideoExportOptions,
    profile: &ProfileConfig,
    library: &LibraryDatabase,
    imported: &ImportedChart,
    replay: Option<&ReplayFile>,
    seed: u64,
) -> Result<(PlaySessionOptions, PreparedPlayChart)> {
    let play = play_options(options, profile, &imported.chart, replay, seed)?;
    let prepared = prepare_play_chart(library, imported.chart_id, &play, false)?;
    // LR2 can select a different #RANDOM branch from the first import,
    // including a switch between SP and DP. Check the actual source.
    if options.battle {
        check_battle_source(&prepared.chart)?;
    }
    Ok((play, prepared))
}

fn check_battle_source(chart: &PlayableChart) -> Result<()> {
    ensure!(
        chart.source_key_mode().supports_battle(),
        "--battle for video export requires a 5K, 7K or 24K chart"
    );
    Ok(())
}

fn play_options(
    options: &VideoExportOptions,
    profile: &ProfileConfig,
    chart: &PlayableChart,
    replay: Option<&ReplayFile>,
    seed: u64,
) -> Result<PlaySessionOptions> {
    let mut play_options = crate::app::offline_play_options(profile);
    if options.battle {
        play_options.session_mode = crate::select_options::SessionMode::AutoplayBattle;
    }
    play_options.read_archive_assets = true;
    play_options.bms_random_seed = Some(seed);
    play_options.arrange_seed = Some((seed & 0xff_ffff) as i64);
    play_options.arrange_seed_2p = Some(((seed >> 24) & 0xff_ffff) as i64);
    if let Some(file) = replay {
        play_options.session_mode = crate::select_options::SessionMode::Normal;
        play_options.autoplay = false;
        (play_options.assist, play_options.bmz_modifier_seed) =
            file.playback_assists(profile.play.assist);
        play_options.freq_semitones = file.recorded_freq_semitones();
        play_options.freq_audio_mode = file.freq_audio_mode;
        play_options.playback_rate_percent =
            crate::config::play::freq_playback_rate_percent(play_options.freq_semitones);
        play_options.replay_player = Some(file.player());
        play_options.gauge_override = file.recorded_gauge_type().or(play_options.gauge_override);
        play_options.replay_gauge = file.recorded_gauge_type();
        // Replay v8 and earlier keep the profile's auto-shift settings.
        if let Some(recorded) = file.recorded_gauge_auto_shift() {
            play_options.gauge_auto_shift = recorded.mode;
            play_options.bottom_shiftable_gauge = recorded.bottom_shiftable_gauge;
        }
        play_options.arrange = file.arrange_option();
        play_options.arrange_2p = file.arrange_2p_option();
        play_options.double_option = file.double_option();
        play_options.legacy_arrange_seed = file.uses_legacy_seed_scheme();
        // Keep the old shared #RANDOM seed of zero when a replay has no stored seed.
        let missing_seed =
            if play_options.legacy_arrange_seed { Some(0) } else { play_options.arrange_seed };
        play_options.arrange_seed = file.arrange_seed.or(missing_seed);
        play_options.arrange_seed_2p = file.arrange_seed_2p.or(play_options.arrange_seed_2p);
        play_options.s_random_scheme = file.effective_s_random_scheme()?;
        play_options.s_random_scheme_2p = Some(file.effective_s_random_scheme_2p()?);
        play_options.h_random_threshold_ms = file.h_random_threshold_ms;
        play_options.beatoraja_replay_layout = file.beatoraja_replay_layout();
        if play_options.beatoraja_replay_layout.is_some() {
            play_options.key_mode_conversion =
                crate::config::profile_config::KeyModeConversionConfig::Off;
        }
        if let Some(recorded) = file.seven_to_nine {
            use crate::config::profile_config::{KeyModeConversionConfig, SevenToNineRuleMode};
            play_options.key_mode_conversion = KeyModeConversionConfig::SevenToNine;
            play_options.seven_to_nine_pattern = recorded.pattern;
            play_options.seven_to_nine_type = recorded.scratch;
            play_options.seven_to_nine_rule_mode = SevenToNineRuleMode::Keys9;
        } else if play_options
            .key_mode_conversion
            .score_persistence_disabled(play_options.seven_to_nine_rule_mode)
        {
            // As in live playback, the profile may only project the recorded input lanes
            // through a conversion that supports saving replays.
            play_options.key_mode_conversion =
                crate::config::profile_config::KeyModeConversionConfig::Off;
        }
        play_options.bms_random_seed = None;
        play_options.bms_random_choices = file.bms_random_choices.clone();
        play_options.lr2_seed = file.lr2_seed;
        play_options.lr2_placement = crate::screens::play_session::Lr2PlacementMode::Recorded;
        play_options.bms_switch_choices = file.bms_switch_choices.clone();
        play_options.arrange_pattern = file.lane_shuffle_pattern.clone();
        play_options.lr2_read_version = file.lr2_read_version();
        if chart.metadata.has_bms_random
            && file.bms_random_choices.is_none()
            && !file.uses_legacy_seed_scheme()
        {
            ensure!(
                file.lr2_seed.is_some(),
                "replay lacks the BMS random branch choices required for reproducible export"
            );
            // LR2 can supply both the branch and the lane layout. Do not let the
            // export worker's seed fill gaps in a separate BMZ shuffle.
            play_options.arrange_seed = file.arrange_seed;
            play_options.arrange_seed_2p = file.arrange_seed_2p;
            play_options.require_recorded_arrangement = true;
        }
    }
    let cli_auto_scratch = profile.cli_auto_scratch();
    play_options.assist.auto_scratch |= cli_auto_scratch;
    play_options.score_save_disabled |= cli_auto_scratch;
    // Export fetches no ranking, so IR and rival targets keep the zero-score
    // NO DATA / NO RIVAL comparison that live play shows before one arrives.
    play_options.resolved_target = crate::select_options::ResolvedTarget::ranking_fallback(
        play_options.target,
        crate::screens::select_ir::selectable_rival_ids(profile).len(),
    );
    Ok(play_options)
}

#[cfg(windows)]
#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct SoundFileStamp {
    size: u64,
    modified: u64,
    created: u64,
    changed: Option<i64>,
    identity: Option<(u64, [u8; 16])>,
}

#[cfg(windows)]
fn sound_files(chart: &PlayableChart) -> Result<Vec<(PathBuf, SoundFileStamp)>> {
    use std::collections::BTreeSet;
    use std::os::windows::fs::MetadataExt;

    let requested: BTreeSet<_> = chart.sounds.iter().map(|sound| sound.path.as_path()).collect();
    let resolver = bmz_song_resource::FileResolver::default();
    let paths: BTreeSet<_> = requested
        .into_iter()
        .flat_map(|path| bmz_chart::sound_asset::sound_candidates_with(&resolver, path))
        .collect();
    let mut files = Vec::new();
    for path in paths {
        let metadata = std::fs::metadata(&path)?;
        if !metadata.is_file() {
            continue;
        }
        let (changed, identity) = sound_file_change_and_identity(&path);
        let stamp = SoundFileStamp {
            size: metadata.file_size(),
            modified: metadata.last_write_time(),
            created: metadata.creation_time(),
            changed,
            identity,
        };
        files.push((path, stamp));
    }
    Ok(files)
}

#[cfg(windows)]
fn sound_file_change_and_identity(path: &Path) -> (Option<i64>, Option<(u64, [u8; 16])>) {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FileBasicInfo, FileIdInfo,
        GetFileInformationByHandleEx,
    };

    let Ok(file) = std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).open(path) else {
        return (None, None);
    };
    let mut basic = FILE_BASIC_INFO::default();
    let mut id = FILE_ID_INFO::default();
    // Windows can preserve LastWriteTime during an overwrite. Record the change time and ID too.
    let has_basic = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } != 0;
    let has_id = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } != 0;
    (
        has_basic.then_some(basic.ChangeTime),
        has_id.then_some((id.VolumeSerialNumber, id.FileId.Identifier)),
    )
}

#[cfg(windows)]
fn validate_sound_files(
    chart: &PlayableChart,
    expected: &[(PathBuf, SoundFileStamp)],
) -> Result<()> {
    ensure!(
        sound_files(chart)? == expected,
        "chart sound files changed during video export preparation"
    );
    Ok(())
}

#[cfg(any(windows, test))]
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct DirectInputs {
    result_best: Option<ResultBest>,
    table_level: String,
    chart_path: PathBuf,
    chart_sha256: [u8; 32],
    difficulty_tables: Vec<bmz_render::snapshot::DifficultyTableMembership>,
    archive_generation: Option<String>,
    encoding: Option<String>,
    #[cfg(windows)]
    sound_files: Vec<(PathBuf, SoundFileStamp)>,
    profile_toml: String,
    source_mode: bmz_core::lane::KeyMode,
    input_mode: bmz_core::lane::KeyMode,
    best: Option<u32>,
    ghost: Option<Vec<u8>>,
    replay: Option<ReplayFile>,
    seed: u64,
}

#[cfg(any(windows, test))]
impl ExportInputs {
    pub fn direct_inputs(&self) -> Result<DirectInputs> {
        let mut profile = self.profile.clone();
        profile.clear_cli_play();
        profile.ir = Default::default();
        Ok(DirectInputs {
            result_best: self.result_best.clone(),
            table_level: self.table_level.clone(),
            chart_path: self.chart_path.clone(),
            chart_sha256: self.prepared_chart.chart.identity.file_sha256,
            difficulty_tables: self.difficulty_tables.entries().to_vec(),
            archive_generation: self
                .prepared_chart
                .archive_resources
                .as_ref()
                .map(|r| r.generation().to_owned()),
            encoding: self.encoding.clone(),
            #[cfg(windows)]
            sound_files: self.sound_files.clone(),
            // Use the profile's native format to preserve NaN and infinity.
            profile_toml: toml::to_string(&profile)?,
            source_mode: profile.active_source_mode.raw(),
            input_mode: profile.active_play_mode.raw(),
            best: self.best,
            ghost: self.ghost.clone(),
            replay: self.replay.clone(),
            seed: self.seed,
        })
    }
}

#[cfg(any(windows, test))]
impl DirectInputs {
    pub fn prepare(self, options: &VideoExportOptions) -> Result<ExportInputs> {
        let Self {
            result_best,
            table_level,
            chart_path,
            chart_sha256,
            difficulty_tables,
            archive_generation,
            encoding,
            #[cfg(windows)]
            sound_files,
            profile_toml,
            source_mode,
            input_mode,
            best,
            ghost,
            replay,
            seed,
        } = self;
        let mut profile: ProfileConfig = toml::from_str(&profile_toml)?;
        let mut library = export_library()?;
        if let Some(label) = encoding.as_deref() {
            let encoding = bmz_chart::import::BmsTextEncoding::from_label(label)
                .context("invalid export chart encoding")?;
            library.set_chart_encoding(&chart_sha256, Some(encoding))?;
        }
        let imported = crate::storage::import::import_chart_file(
            &mut library,
            &chart_path,
            None,
            Some(seed),
            0,
        )?;
        if imported.chart.identity.file_sha256 != chart_sha256 {
            return Err(
                encoder::DirectFailure("chart changed before starting DX12 export".into()).into()
            );
        }
        // The active profile mirror is already populated. Its input slot can
        // differ from the source slot, e.g. for an LR2 DSC re-read.
        profile.active_source_mode = bmz_core::key_mode::SourceKeyMode::new(source_mode);
        profile.active_play_mode =
            bmz_core::key_mode::PlayKeyModes::from_import(input_mode).input();
        profile.set_cli_play(options.play_overrides.clone());
        let (play_options, prepared_chart) =
            prepare_export_chart(options, &profile, &library, &imported, replay.as_ref(), seed)?;
        ensure!(
            prepared_chart.archive_resources.as_ref().map(|r| r.generation())
                == archive_generation.as_deref(),
            "song archive changed before starting DX12 export"
        );
        Ok(ExportInputs {
            chart_path,
            result_best,
            table_level,
            difficulty_tables: DifficultyTableMemberships::new(difficulty_tables),
            prepared_chart,
            library,
            chart_id: imported.chart_id,
            encoding,
            #[cfg(windows)]
            sound_files,
            play_options,
            profile,
            best,
            ghost,
            replay,
            seed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::select_options::ArrangeOption;

    fn options() -> VideoExportOptions {
        VideoExportOptions {
            play_overrides: Default::default(),
            print_effective_options: false,
            chart: PathBuf::from("chart.bms"),
            output: PathBuf::from("out.mp4"),
            width: 320,
            height: 180,
            fps: crate::cli::FrameRate::parse("60").unwrap(),
            replay_slot: None,
            overwrite: false,
            metadata: false,
            battle: false,
            skip_decide: false,
            skip_result: false,
            codec: crate::cli::VideoCodec::default(),
            encoder: crate::cli::VideoEncoder::default(),
            bitrate_kbps: None,
            ffmpeg: PathBuf::from("ffmpeg"),
            ffmpeg_video_args: Vec::new(),
            ffmpeg_audio_args: Vec::new(),
            ffmpeg_mux_args: Vec::new(),
            seed: Some(1),
        }
    }

    /// Export without a replay is a new AUTO play: the same OpenLR2 S-RANDOM lanes as AUTO play
    /// with the same seed. Export of a replay keeps the recorded placement.
    #[test]
    fn export_places_s_random_as_auto_play_does_and_keeps_a_replays_scheme() {
        use crate::screens::play_session::{Lr2PlacementMode, SRandomScheme};
        use crate::screens::play_start::{PlayStartOptions, play_session_options_from_start};

        let text = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00212:01\n#00313:01\n#00414:01\n\
            #00515:01\n#00618:01\n#00719:01\n#00811:0101\n#00912:0101\n#01013:01010101\n\
            #01116:01010101\n#01215:0101\n";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export.bms");
        std::fs::write(&path, text).unwrap();
        let mut library = export_library().unwrap();
        let imported =
            crate::storage::import::import_chart_file(&mut library, &path, None, Some(1), 0)
                .unwrap();
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        profile.play.random = crate::config::profile_config::RandomOptionConfig::SRandom;
        let chart_id = imported.chart_id;
        let lanes = |options: &PlaySessionOptions| {
            let prepared = prepare_play_chart(&library, chart_id, options, false).unwrap();
            let lanes: Vec<Vec<_>> = prepared
                .chart
                .lane_notes
                .iter()
                .map(|notes| notes.iter().map(|note| note.time).collect())
                .collect();
            (lanes, prepared.applied_arrange)
        };
        let seed = 1234;
        let export = play_options(&options(), &profile, &imported.chart, None, seed).unwrap();
        assert_eq!(export.arrange, ArrangeOption::SRandom);
        let mut auto = play_session_options_from_start(
            &crate::config::app_config::AppConfig::default(),
            PlayStartOptions {
                session_mode: crate::select_options::SessionMode::Autoplay,
                autoplay: true,
                arrange: ArrangeOption::SRandom,
                arrange_seed: Some(seed as i64),
                arrange_seed_2p: Some(0),
                bms_random_seed: Some(seed),
                lr2_placement: Lr2PlacementMode::Auto,
                ..Default::default()
            },
        );
        auto.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        let (export_lanes, export_applied) = lanes(&export);
        let (auto_lanes, auto_applied) = lanes(&auto);
        assert_eq!(auto_applied.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(export_applied.s_random_scheme, SRandomScheme::OpenLr2V1);
        assert_eq!(export_lanes, auto_lanes);

        // A replay recorded with BMZ's S-RANDOM without a threshold keeps it.
        let replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::SRandom, Some(7), None, vec![])
                .with_seed_scheme(crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1)
                .with_s_random_scheme(SRandomScheme::NoThresholdV1);
        let play =
            play_options(&options(), &profile, &imported.chart, Some(&replay), seed).unwrap();
        assert_eq!(play.lr2_placement, Lr2PlacementMode::Recorded);
        assert_eq!(lanes(&play).1.s_random_scheme, SRandomScheme::NoThresholdV1);
    }

    #[test]
    fn export_of_an_lr2_course_stage_replay_uses_its_course_gauges() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stage.bms");
        std::fs::write(&path, "#BPM 120\n#WAV01 a.wav\n#00111:01\n").unwrap();
        let mut library = export_library().unwrap();
        let imported =
            crate::storage::import::import_chart_file(&mut library, &path, None, Some(1), 0)
                .unwrap();
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        let replay = ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, vec![])
            .with_playback_metadata(
                crate::select_options::DoubleOption::Off,
                bmz_core::clear::GaugeType::Normal,
                None,
            );
        let replay =
            replay.with_lr2_course_gauge(Some(bmz_gameplay::gauge::LegacyCourseType::Other));

        let play_options =
            play_options(&options(), &profile, &imported.chart, Some(&replay), 1).unwrap();
        let prepared =
            prepare_play_chart(&library, imported.chart_id, &play_options, false).unwrap();
        let session = crate::screens::play_session::build_game_session(
            prepared.chart.clone(),
            &profile,
            play_options,
        );

        assert_eq!(session.gauge.legacy_course, Some(bmz_gameplay::gauge::LegacyCourseType::Other));
        assert_eq!(session.gauge.current().legacy_hp, Some(100.0));
    }

    #[test]
    fn replay_export_can_reproduce_branches_and_lanes_from_the_lr2_seed_alone() {
        use crate::screens::play_start::{
            PlayStartOptions, apply_replay, play_session_options_from_start,
        };
        use crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("branches.bms");
        std::fs::write(
            &path,
            "#BPM 120\n#WAV01 a.wav\n#RANDOM 3\n#IF 1\n#00111:01\n#ENDIF\n\
             #IF 2\n#00112:01\n#ENDIF\n#IF 3\n#00113:01\n#ENDIF\n#ENDRANDOM\n#00219:01\n",
        )
        .unwrap();
        let mut library = export_library().unwrap();
        let imported =
            crate::storage::import::import_chart_file(&mut library, &path, None, Some(1), 0)
                .unwrap();
        let profile = ProfileConfig::new_default("test", "Test", 1);
        let mut replay = ReplayFile::new(
            imported.chart.identity.file_sha256,
            0,
            None,
            ArrangeOption::Random,
            None,
            None,
            vec![],
        )
        .with_seed_scheme(SEED_SCHEME_BEATORAJA_24BIT_V1);
        replay.bms_random_choices = None;
        replay.bms_switch_choices = None;
        let export =
            |file: &ReplayFile| play_options(&options(), &profile, &imported.chart, Some(file), 42);
        // The export worker's own seed must not replace a missing replay decision.
        assert!(export(&replay).is_err());

        let prepare = |options: &PlaySessionOptions| {
            let prepared = prepare_play_chart(&library, imported.chart_id, options, false).unwrap();
            let notes: Vec<_> = prepared
                .chart
                .lane_notes
                .iter()
                .flatten()
                .map(|n| (n.lane, n.time, n.kind, n.sound))
                .collect();
            (prepared.applied_arrange, notes)
        };
        for seed in [2179, 0] {
            replay.lr2_seed = Some(seed);
            let mut start = PlayStartOptions::default();
            apply_replay(&mut start, &replay).unwrap();
            let (live, notes) =
                prepare(&play_session_options_from_start(&Default::default(), start));
            assert_eq!(live.lr2_seed, Some(seed));
            assert_eq!(live.bms_random_choices.len(), 1);
            assert!(live.pattern.is_some());
            assert_eq!(notes.len(), 2);

            let (video, video_notes) = prepare(&export(&replay).unwrap());
            assert_eq!(video.lr2_seed, live.lr2_seed);
            assert_eq!(video.bms_random_choices, live.bms_random_choices);
            assert_eq!(video.pattern, live.pattern);
            assert_eq!(video_notes, notes);
        }

        // BMZ's per-note shuffle needs its own seed, even with a fixed lane pattern.
        replay.arrange = ArrangeOption::SRandom.to_persistent_str().into();
        replay.arrange_2p = replay.arrange.clone();
        replay =
            replay.with_s_random_scheme(crate::screens::play_session::SRandomScheme::NoThresholdV1);
        replay.lane_shuffle_pattern = Some((0..16).collect());
        let playback = |file: &ReplayFile| {
            prepare_play_chart(&library, imported.chart_id, &export(file)?, false)
        };
        assert!(playback(&replay).is_err());
        replay.lane_shuffle_pattern = None;
        replay.arrange_seed = Some(0);
        // An SP replay does not use the second side's shuffle.
        assert_eq!(playback(&replay).unwrap().applied_arrange.seed, Some(0));
    }

    #[test]
    fn lr2_branch_export_requires_a_second_shuffle_seed_only_for_bmz_placement() {
        use crate::screens::play_session::SRandomScheme;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dp.bms");
        std::fs::write(
            &path,
            "#PLAYER 3\n#BPM 120\n#WAV01 a.wav\n#00119:01\n#00129:01\n\
             #RANDOM 3\n#IF 1\n#00221:01\n#ENDIF\n#ENDRANDOM\n",
        )
        .unwrap();
        let mut library = export_library().unwrap();
        let imported =
            crate::storage::import::import_chart_file(&mut library, &path, None, Some(1), 0)
                .unwrap();
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = bmz_gameplay::rule::RuleMode::Lr2;
        let mut replay = ReplayFile::new(
            imported.chart.identity.file_sha256,
            0,
            None,
            ArrangeOption::Normal,
            None,
            None,
            vec![],
        )
        .with_seed_scheme(crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1)
        .with_s_random_scheme(SRandomScheme::NoThresholdV1);
        replay.arrange_2p = ArrangeOption::SRandom.to_persistent_str().into();
        replay.lr2_seed = Some(2179);
        replay.bms_random_choices = None;
        replay.bms_switch_choices = None;
        let export = |replay: &ReplayFile| {
            let play = play_options(&options(), &profile, &imported.chart, Some(replay), 42)?;
            prepare_play_chart(&library, imported.chart_id, &play, false)
        };
        assert!(export(&replay).is_err());
        replay.arrange_seed_2p = Some(8);
        assert_eq!(export(&replay).unwrap().applied_arrange.seed_2p, Some(8));
        replay.arrange_seed_2p = None;
        replay = replay.with_s_random_scheme(SRandomScheme::OpenLr2V1);
        assert_eq!(
            export(&replay).unwrap().applied_arrange.s_random_scheme_2p,
            Some(SRandomScheme::OpenLr2V1)
        );
    }

    /// As in live playback: the recorded inputs are 7-key ones, which only 7 to 9 keys under the
    /// 7-key rule can show on other lanes.
    #[test]
    fn an_openlr2_replay_is_exported_without_the_conversions_playback_turns_off() {
        use crate::config::profile_config::{KeyModeConversionConfig, SevenToNineRuleMode};
        let chart = bmz_chart::import::import_chart_bytes_with_assets(
            std::path::Path::new("chart.bms"),
            b"#BPM 120\n#WAV01 a.wav\n#00119:01\n",
            bmz_chart::import::BmsRandomSource::Lr2Seed(1),
            bmz_chart::import::AssetLookup::Declared,
        )
        .unwrap()
        .chart;
        let mut replay =
            ReplayFile::new([1; 32], 1, None, ArrangeOption::SRandom, Some(7), None, vec![])
                .with_seed_scheme(crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1)
                .with_s_random_scheme(crate::screens::play_session::SRandomScheme::OpenLr2V1);
        replay.lr2_seed = Some(7);
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        for (conversion, rule, expected) in [
            (
                KeyModeConversionConfig::SevenToNine,
                SevenToNineRuleMode::Keys7,
                KeyModeConversionConfig::SevenToNine,
            ),
            (
                KeyModeConversionConfig::SevenToNine,
                SevenToNineRuleMode::Keys9,
                KeyModeConversionConfig::Off,
            ),
            (
                KeyModeConversionConfig::SevenToSix,
                SevenToNineRuleMode::Keys7,
                KeyModeConversionConfig::Off,
            ),
            (
                KeyModeConversionConfig::SevenToEight,
                SevenToNineRuleMode::Keys7,
                KeyModeConversionConfig::Off,
            ),
            (
                KeyModeConversionConfig::SpToDp,
                SevenToNineRuleMode::Keys7,
                KeyModeConversionConfig::Off,
            ),
        ] {
            profile.play.key_mode_conversion = conversion;
            profile.play.seven_to_nine_rule_mode = rule;
            let play = play_options(&options(), &profile, &chart, Some(&replay), 1).unwrap();
            assert_eq!(play.key_mode_conversion, expected, "{conversion:?} {rule:?}");
            let auto = play_options(&options(), &profile, &chart, None, 1).unwrap();
            assert_eq!(auto.key_mode_conversion, conversion);
        }
    }

    #[test]
    fn battle_eligibility_follows_the_source_even_when_both_layouts_are_dp() {
        let profile = ProfileConfig::new_default("test", "Test", 1);
        let options = VideoExportOptions { battle: true, ..options() };
        let load = |data: &[u8]| {
            bmz_chart::import::import_chart_bytes_with_assets(
                std::path::Path::new("chart.bms"),
                data,
                bmz_chart::import::BmsRandomSource::Lr2Seed(1),
                bmz_chart::import::AssetLookup::Declared,
            )
            .unwrap()
            .chart
        };
        let mut expanded = load(b"#BPM 120\n#WAV01 a.wav\n#00119:01\n");
        let dp = load(b"#PLAYER 3\n#BPM 120\n#WAV01 a.wav\n#00119:01\n#00129:01\n");
        assert!(crate::screens::play_session::apply_sp_to_dp(&mut expanded));
        assert_eq!(expanded.layout_key_mode(), dp.layout_key_mode());
        let play = play_options(&options, &profile, &expanded, None, 1).unwrap();
        assert_eq!(play.session_mode, crate::select_options::SessionMode::AutoplayBattle);
        assert_eq!(
            play.key_options().resolve(expanded.source_key_mode()).modes().input().raw(),
            expanded.source_key_mode().raw()
        );
        check_battle_source(&expanded).unwrap();
        assert!(check_battle_source(&dp).is_err());
    }

    #[test]
    fn play_options_take_the_conditional_clock_of_the_replay() {
        let profile = ProfileConfig::new_default("test", "Test", 1);
        let chart = bmz_chart::import::import_chart_bytes_with_assets(
            std::path::Path::new("chart.bms"),
            b"#BPM 120\n#WAV01 a.wav\n#00111:01\n",
            bmz_chart::import::BmsRandomSource::Lr2Seed(1),
            bmz_chart::import::AssetLookup::Declared,
        )
        .unwrap()
        .chart;
        let replay = |revision| {
            let mut replay =
                ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, Vec::new());
            replay.judge_revision = revision;
            replay
        };
        use bmz_chart::import::Lr2ReadVersion::{BeforeConditionalClock, BeforeNineKeys, Current};
        for (revision, expected) in [
            (0, BeforeConditionalClock),
            (6, BeforeConditionalClock),
            (7, BeforeConditionalClock),
            (8, BeforeNineKeys),
            (9, BeforeNineKeys),
            (10, Current),
        ] {
            let file = replay(revision);
            let play = play_options(&options(), &profile, &chart, Some(&file), 1).unwrap();
            assert_eq!(play.lr2_read_version, expected, "revision {revision}");
        }
        let play = play_options(&options(), &profile, &chart, None, 1).unwrap();
        assert_eq!(play.lr2_read_version, Current);
    }
}
