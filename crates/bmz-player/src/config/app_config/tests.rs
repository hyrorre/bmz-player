use super::*;

#[test]
fn oraja_helper_defaults_off_for_existing_configs_and_persists() {
    let mut config = AppConfig::default();
    assert!(!config.oraja_helper_enabled);
    let old = toml::to_string(&config).unwrap().replace("oraja_helper_enabled = false\n", "");
    assert!(!toml::from_str::<AppConfig>(&old).unwrap().oraja_helper_enabled);
    config.oraja_helper_enabled = true;
    assert!(
        toml::from_str::<AppConfig>(&toml::to_string(&config).unwrap())
            .unwrap()
            .oraja_helper_enabled
    );
}

#[test]
fn legacy_audio_schedule_ahead_is_ignored_and_removed_on_save() {
    let serialized = toml::to_string(&AppConfig::default()).unwrap();
    assert!(!serialized.contains("schedule_ahead"));
    let legacy = serialized.replace("[audio]\n", "[audio]\nschedule_ahead = false\n");
    assert_ne!(legacy, serialized);
    let restored: AppConfig = toml::from_str(&legacy).unwrap();
    assert_eq!(toml::to_string(&restored).unwrap(), serialized);
}

#[test]
fn obs_rules_preserve_legacy_empty_and_ordered_settings() {
    let mut old: ObsConfig = toml::from_str(
        "[scenes]\nPLAY = 'Gameplay'\n[actions]\nPLAY = 'StartRecord'\nPLAY_ENDED = 'StopRecord'\n",
    )
    .unwrap();
    assert!(old.rules.is_none());
    assert!(!toml::to_string(&old).unwrap().contains("rules"));
    let migrated = old.effective_rules();
    assert_eq!(migrated.len(), 3);
    assert!(migrated.iter().all(|rule| rule.key_mode.is_none()));
    assert_eq!(migrated[0].trigger, ObsTrigger::PlayStart);
    assert!(matches!(migrated[0].action, ObsRuleAction::SwitchScene { .. }));
    assert_eq!(migrated[1].action, ObsRuleAction::StartRecord);
    old.migrate_rules();
    assert_eq!(old.effective_rules(), migrated);
    let loaded: ObsConfig = toml::from_str(&toml::to_string(&old).unwrap()).unwrap();
    assert_eq!(loaded, old);
    old.migrate_rules().clear();
    let loaded: ObsConfig = toml::from_str(&toml::to_string(&old).unwrap()).unwrap();
    assert_eq!(loaded.rules, Some(vec![]));
    assert!(loaded.effective_rules().is_empty());
    assert!(!loaded.scenes.is_empty());
}

#[test]
fn obs_key_mode_round_trips_display_names_and_defaults_to_all() {
    let raw = "trigger = 'PLAY_START'\naction = 'StartRecord'";
    let mut rule: ObsRule = toml::from_str(raw).unwrap();
    assert_eq!(rule.key_mode, None);
    assert!(!toml::to_string(&rule).unwrap().contains("key_mode"));
    for mode in crate::config::profile_config::PLAY_MODE_CONFIG_MODES {
        rule.key_mode = Some(mode);
        let serialized = toml::to_string(&rule).unwrap();
        assert!(serialized.contains(&format!("key_mode = \"{}\"", mode.as_str())));
        assert_eq!(toml::from_str::<ObsRule>(&serialized).unwrap(), rule);
    }
    assert!(toml::from_str::<ObsRule>(&format!("{raw}\nkey_mode = '17K'")).is_err());
}

#[test]
fn obs_rules_reject_unknown_variants_and_validate_names() {
    assert!(
        toml::from_str::<ObsConfig>("[[rules]]\ntrigger = 'INVALID'\naction = 'StartRecord'")
            .is_err()
    );
    assert!(
        toml::from_str::<ObsConfig>(
            "[[rules]]\ntrigger = 'PLAY_START'\naction = 'ExecuteAnything'"
        )
        .is_err()
    );
    assert!(
        !ObsRuleAction::ShowSource { scene_name: "Scene".into(), source_name: " ".into() }
            .is_valid()
    );
    for trigger in ObsTrigger::ALL {
        let config = ObsConfig {
            rules: Some(vec![ObsRule {
                key_mode: None,
                trigger,
                action: ObsRuleAction::HideSource {
                    scene_name: "Overlay".into(),
                    source_name: "Playing".into(),
                },
            }]),
            ..ObsConfig::default()
        };
        assert_eq!(
            toml::from_str::<ObsConfig>(&toml::to_string(&config).unwrap()).unwrap(),
            config
        );
    }
}

#[test]
fn app_config_ignores_removed_linux_gamepad_poll_setting() {
    let mut config = AppConfig::default();
    config.input.keyboard_enabled = false;
    config.input.gamepad_slot_device_ids = [Some("gilrs:1".into()), None];
    let expected = toml::Value::try_from(&config).unwrap();

    for legacy_enabled in [false, true] {
        let mut old = expected.clone();
        old["input"]
            .as_table_mut()
            .unwrap()
            .insert("linux_gamepad_legacy_poll".into(), toml::Value::Boolean(legacy_enabled));
        let loaded: AppConfig = old.try_into().unwrap();
        // Re-saving removes the obsolete key without resetting the other settings.
        assert_eq!(toml::Value::try_from(&loaded).unwrap(), expected);
    }
}

#[test]
fn experimental_detail_options_defaults_off_and_round_trips() {
    let mut config = AppConfig::default();
    assert!(!config.select.experimental_detail_options);
    let old =
        toml::to_string(&config).unwrap().replace("experimental_detail_options = false\n", "");
    assert!(!toml::from_str::<AppConfig>(&old).unwrap().select.experimental_detail_options);
    config.select.experimental_detail_options = true;
    let reloaded: AppConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
    assert!(reloaded.select.experimental_detail_options);
}

#[test]
fn app_config_loads_missing_logging_section_with_defaults() {
    let serialized = toml::to_string(&AppConfig::default()).unwrap();
    let mut document: toml::Value = toml::from_str(&serialized).unwrap();
    document.as_table_mut().unwrap().remove("logging");

    let config: AppConfig = document.try_into().unwrap();

    assert_eq!(config.logging.level, LogLevel::Info);
    assert!(config.logging.file_logging);
}

#[test]
fn app_config_defaults_screenshot_settings() {
    let config = AppConfig::default();

    assert_eq!(config.screenshot.dir, "screenshots");
    assert!(config.screenshot.copy_to_clipboard);
    assert!(config.screenshot.filename_templates.is_empty());
}

#[test]
fn screenshot_templates_round_trip_with_scene_keys() {
    let mut config = AppConfig::default();
    config.screenshot.filename_templates.insert(ScreenshotScene::Result, "{clear} {rank}".into());
    config.screenshot.filename_templates.insert(ScreenshotScene::CourseResult, "{title}".into());
    let serialized = toml::to_string(&config).unwrap();
    assert!(serialized.contains("[screenshot.filename_templates]"));
    let loaded: AppConfig = toml::from_str(&serialized).unwrap();
    assert_eq!(config.screenshot, loaded.screenshot);
}

#[test]
fn app_config_defaults_scan_symlinks_and_background_frame_limit() {
    let config = AppConfig::default();

    assert!(config.scan.follow_symlinks);
    assert!(!config.scan.use_everything);
    assert!(!config.scan.auto_rescan_on_startup);
    assert_eq!(config.video.vsync_mode, VsyncModeConfig::Vsync);
    assert_eq!(config.video.frame_latency_mode, FrameLatencyModeConfig::Auto);
    assert_eq!(config.video.internal_resolution, InternalResolutionModeConfig::Native);
    assert_eq!(config.video.frame_limit_in_background, 60);
}

#[test]
fn app_config_loads_missing_everything_setting_as_disabled() {
    let toml =
        toml::to_string(&AppConfig::default()).unwrap().replace("use_everything = false\n", "");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert!(!config.scan.use_everything);
}

#[test]
fn app_config_loads_missing_frame_latency_mode_as_auto() {
    let toml = toml::to_string(&AppConfig::default())
        .unwrap()
        .replace("frame_latency_mode = \"Auto\"\n", "");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(config.video.frame_latency_mode, FrameLatencyModeConfig::Auto);
}

#[test]
fn app_config_round_trips_explicit_frame_latency_mode() {
    let mut config = AppConfig::default();
    config.video.frame_latency_mode = FrameLatencyModeConfig::Stable;

    let toml = toml::to_string(&config).unwrap();
    let loaded: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(loaded.video.frame_latency_mode, FrameLatencyModeConfig::Stable);
}

#[test]
fn app_config_defaults_fullscreen_monitor_to_primary() {
    let config = AppConfig::default();

    assert!(config.video.monitor_name.is_empty());
}

#[test]
fn app_config_loads_missing_fullscreen_monitor_as_primary() {
    let toml = toml::to_string(&AppConfig::default()).unwrap().replace("monitor_name = \"\"\n", "");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert!(config.video.monitor_name.is_empty());
}

#[test]
fn app_config_round_trips_unlimited_target_fps() {
    let mut config = AppConfig::default();
    config.video.target_fps = 0;

    let toml = toml::to_string(&config).unwrap();
    let loaded: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(loaded.video.target_fps, 0);
}

#[test]
fn app_config_round_trips_skin_internal_resolution() {
    let mut config = AppConfig::default();
    config.video.internal_resolution = InternalResolutionModeConfig::Skin;

    let toml = toml::to_string(&config).unwrap();
    let loaded: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(loaded.video.internal_resolution, InternalResolutionModeConfig::Skin);
}

#[test]
fn app_config_loads_missing_internal_resolution_as_native() {
    let toml = toml::to_string(&AppConfig::default())
        .unwrap()
        .replace("internal_resolution = \"Native\"\n", "");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(config.video.internal_resolution, InternalResolutionModeConfig::Native);
}

#[test]
fn app_config_defaults_gamepad_backend_to_gilrs() {
    let config = AppConfig::default();

    assert_eq!(config.input.gamepad_backend, GamepadBackendKind::Gilrs);
}

#[test]
fn app_config_round_trips_raw_input_gamepad_backend() {
    let mut config = AppConfig::default();
    config.input.gamepad_backend = GamepadBackendKind::RawInput;

    let toml = toml::to_string(&config).unwrap();
    let loaded: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(loaded.input.gamepad_backend, GamepadBackendKind::RawInput);
}

#[test]
fn app_config_defaults_audio_output_to_standard_shared_mode() {
    let config = AppConfig::default();

    assert_eq!(config.audio.output_mode, AudioOutputMode::Shared);
}

#[test]
fn app_config_loads_missing_audio_output_mode_as_standard_shared() {
    let toml =
        toml::to_string(&AppConfig::default()).unwrap().replace("output_mode = \"Shared\"\n", "");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(config.audio.output_mode, AudioOutputMode::Shared);
}

#[test]
fn app_config_round_trips_low_latency_shared_audio_mode() {
    let mut config = AppConfig::default();
    config.audio.output_mode = AudioOutputMode::SharedLowLatency;

    let toml = toml::to_string(&config).unwrap();
    let loaded: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(loaded.audio.output_mode, AudioOutputMode::SharedLowLatency);
}

#[test]
fn app_config_round_trips_exclusive_audio_mode() {
    let mut config = AppConfig::default();
    config.audio.output_mode = AudioOutputMode::Exclusive;

    let toml = toml::to_string(&config).unwrap();
    let loaded: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(loaded.audio.output_mode, AudioOutputMode::Exclusive);
}

#[test]
fn legacy_exclusive_flag_migrates_to_exclusive_output_mode() {
    let toml = toml::to_string(&AppConfig::default())
        .unwrap()
        .replace("output_mode = \"Shared\"\n", "exclusive_mode = true\n");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(config.audio.output_mode, AudioOutputMode::Exclusive);
    assert!(!toml::to_string(&config).unwrap().contains("exclusive_mode"));
}

#[test]
fn explicit_output_mode_takes_priority_over_legacy_exclusive_flag() {
    let toml = toml::to_string(&AppConfig::default())
        .unwrap()
        .replace("output_mode = \"Shared\"", "output_mode = \"Shared\"\nexclusive_mode = true");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(config.audio.output_mode, AudioOutputMode::Shared);
}

#[test]
fn app_config_loads_missing_gamepad_backend_as_gilrs() {
    let toml = toml::to_string(&AppConfig::default())
        .unwrap()
        .replace("gamepad_backend = \"Gilrs\"\n", "");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(config.input.gamepad_backend, GamepadBackendKind::Gilrs);
}

#[test]
fn app_config_defaults_discord_presence_disabled() {
    let config = AppConfig::default();

    assert!(!config.discord.enabled);
    assert!(config.discord.show_song_details);
}

#[test]
fn app_config_ignores_removed_discord_presence_overrides() {
    // 以前の設定ファイルに残る上書き値は読み飛ばし、保存時にも書き戻さない。
    let config = AppConfig {
        discord: toml::from_str(
            "enabled = true\napplication_id = \"123\"\nlarge_image_key = \"custom\"\nlarge_image_text = \"Custom\"\nshow_song_details = false\n",
        )
        .unwrap(),
        ..AppConfig::default()
    };

    assert!(config.discord.enabled);
    assert!(!config.discord.show_song_details);
    let toml = toml::to_string(&config).unwrap();
    assert!(!toml.contains("application_id"));
    assert!(!toml.contains("large_image"));
}

#[test]
fn app_config_serializes_vsync_mode_without_legacy_keys() {
    let toml = toml::to_string(&AppConfig::default()).unwrap();

    assert!(toml.contains("vsync_mode = \"Vsync\""));
    assert!(!toml.contains("vsync ="));
    assert!(!toml.contains("present_mode"));
}

#[test]
fn app_config_defaults_include_builtin_difficulty_tables() {
    let config = AppConfig::default();

    let default_urls: Vec<_> =
        DEFAULT_DIFFICULTY_TABLE_SOURCES.iter().map(|&(_, url)| url).collect();
    let latest_revision =
        DEFAULT_DIFFICULTY_TABLE_SOURCES.iter().map(|&(revision, _)| revision).max();
    assert_eq!(Some(config.tables.defaults_revision), latest_revision);
    assert!(config.tables.sources.iter().all(|source| source.enabled));
    let stella_tables = [
        "https://stellabms.xyz/st/table.html",
        "https://stellabms.xyz/sl/table.html",
        "https://stellabms.xyz/sn/table.html",
        "https://stellabms.xyz/so/table.html",
        "https://stellabms.xyz/sr/table.html",
    ];
    assert!(default_urls.windows(stella_tables.len()).any(|urls| urls == stella_tables));
    assert_eq!(
        config.tables.sources.iter().map(|source| source.url.as_str()).collect::<Vec<_>>(),
        default_urls,
    );
}

fn table_source(url: &str) -> DifficultyTableSource {
    DifficultyTableSource { url: url.to_owned(), enabled: true }
}

fn migrate_starlight(sources: Vec<DifficultyTableSource>) -> DifficultyTablesConfig {
    let mut tables =
        DifficultyTablesConfig { sources, auto_fetch_on_startup: false, defaults_revision: 2 };
    tables.apply_default_sources(DEFAULT_DIFFICULTY_TABLE_SOURCES);
    assert_eq!(tables.defaults_revision, 3);
    tables
}

#[test]
fn starlight_follows_the_adjacent_pair_in_either_order_and_keeps_disabled_sources() {
    let solar = DifficultyTableSource { enabled: false, ..table_source(SOLAR_TABLE_URL) };
    let supernova = table_source(SUPERNOVA_TABLE_URL);
    let stella = table_source(STELLA_TABLE_URL);
    let pairs = [(solar.clone(), supernova.clone()), (supernova.clone(), solar.clone())];
    for (first, second) in pairs {
        let tables = migrate_starlight(vec![first, second, stella.clone()]);
        assert_eq!(
            tables.sources,
            [supernova.clone(), solar.clone(), table_source(STARLIGHT_TABLE_URL), stella.clone()]
        );
    }
}

#[test]
fn starlight_follows_the_last_related_table_without_moving_separated_tables() {
    let custom = table_source("https://example.com/custom");
    let tail = table_source("https://example.com/tail");
    let starlight = table_source(STARLIGHT_TABLE_URL);
    for (first, last) in [
        (SOLAR_TABLE_URL, SUPERNOVA_TABLE_URL),
        (SUPERNOVA_TABLE_URL, SOLAR_TABLE_URL),
        (SOLAR_TABLE_URL, STELLA_TABLE_URL),
        (STELLA_TABLE_URL, SATELLITE_TABLE_URL),
    ] {
        let saved = vec![table_source(first), custom.clone(), table_source(last), tail.clone()];
        let mut expected = saved.clone();
        expected.insert(3, starlight.clone());
        assert_eq!(migrate_starlight(saved).sources, expected);
    }
    assert_eq!(migrate_starlight(vec![custom.clone()]).sources, [custom, starlight]);
}

#[test]
fn registered_starlight_skips_reordering_and_later_edits_survive_reload() {
    let saved = vec![
        DifficultyTableSource { enabled: false, ..table_source(STARLIGHT_TABLE_URL) },
        table_source(SOLAR_TABLE_URL),
        table_source(SUPERNOVA_TABLE_URL),
    ];
    let mut tables = migrate_starlight(saved.clone());
    assert_eq!(tables.sources, saved);

    tables.sources.remove(0);
    let mut reloaded: DifficultyTablesConfig =
        toml::from_str(&toml::to_string_pretty(&tables).unwrap()).unwrap();
    reloaded.apply_default_sources(DEFAULT_DIFFICULTY_TABLE_SOURCES);
    assert_eq!(reloaded, tables);
}

#[test]
fn released_difficulty_table_default_revisions_keep_their_counts() {
    for (released_revision, count) in [(1, 18), (2, 9), (3, 1)] {
        assert_eq!(
            DEFAULT_DIFFICULTY_TABLE_SOURCES
                .iter()
                .filter(|&&(rev, _)| rev == released_revision)
                .count(),
            count,
            "add new default tables with a new revision",
        );
    }
}

#[test]
fn app_config_defaults_chart_downloads_disabled_without_api_urls() {
    let config = AppConfig::default();

    assert!(!config.downloads.ipfs_enabled);
    assert!(config.downloads.ipfs_api_url.is_empty());
    assert!(!config.downloads.http_enabled);
    assert!(config.downloads.http_api_url.is_empty());
}

#[test]
fn app_config_loads_missing_chart_downloads_section() {
    let mut serialized = toml::to_string(&AppConfig::default()).unwrap();
    let start = serialized.find("[downloads]").unwrap();
    let end = serialized[start + 1..]
        .find("\n[")
        .map(|offset| start + 1 + offset)
        .unwrap_or(serialized.len());
    serialized.replace_range(start..end, "");

    let config: AppConfig = toml::from_str(&serialized).unwrap();

    assert_eq!(config.downloads, ChartDownloadsConfig::default());
}

#[test]
fn app_config_defaults_update_settings() {
    let config = AppConfig::default();

    assert!(config.updates.enabled);
    assert_eq!(config.updates.channel, UpdateChannelConfig::Stable);
    assert_eq!(config.updates.check_on_startup, !cfg!(debug_assertions));
    assert!(config.updates.skipped_version.is_empty());
    // A new config is a first launch, not an update.
    assert_eq!(config.updates.last_run_version, crate::update::current_version());
}

#[test]
fn a_config_from_before_launch_records_reads_as_an_older_version() {
    let updates: UpdatesConfig =
        toml::from_str("enabled = true\nchannel = \"Stable\"\nskipped_version = \"\"\n").unwrap();
    assert!(updates.last_run_version.is_empty());
    assert!(crate::update::updated_since(
        &updates.last_run_version,
        crate::update::current_version()
    ));
}

#[test]
fn app_config_defaults_obs_settings() {
    let config = AppConfig::default();

    assert!(!config.obs.enabled);
    assert_eq!(config.obs.host, "localhost");
    assert_eq!(config.obs.port, 4455);
    assert_eq!(config.obs.record_stop_wait_ms, 5000);
    assert_eq!(config.obs.recording_mode, ObsRecordingMode::KeepAll);
    assert!(config.obs.scenes.is_empty());
    assert!(config.obs.actions.is_empty());
}

#[test]
fn table_defaults_apply_only_new_batches_and_keep_saved_choices() {
    const REMOVED: &str = "https://example.com/removed";
    const DISABLED: &str = "https://example.com/disabled";
    const CUSTOM: &str = "https://example.com/custom";
    const NEW: &str = "https://example.com/new";
    const LATEST: &str = "https://example.com/latest";
    let defaults = [(1, REMOVED), (2, NEW), (2, DISABLED), (3, LATEST)];
    let saved_sources = vec![
        DifficultyTableSource { url: CUSTOM.to_owned(), enabled: true },
        DifficultyTableSource { url: DISABLED.to_owned(), enabled: false },
    ];
    let mut tables = DifficultyTablesConfig {
        sources: saved_sources.clone(),
        auto_fetch_on_startup: false,
        defaults_revision: 1,
    };

    tables.apply_default_sources(&defaults);
    assert_eq!(tables.defaults_revision, 3);
    assert_eq!(&tables.sources[..2], &saved_sources);
    assert_eq!(
        &tables.sources[2..],
        &[
            DifficultyTableSource { url: NEW.to_owned(), enabled: true },
            DifficultyTableSource { url: LATEST.to_owned(), enabled: true },
        ],
    );

    tables.sources.retain(|source| source.url != NEW);
    let mut reloaded: DifficultyTablesConfig =
        toml::from_str(&toml::to_string_pretty(&tables).unwrap()).unwrap();
    reloaded.apply_default_sources(&defaults);
    reloaded.apply_default_sources(&defaults[..3]);
    assert_eq!(reloaded.defaults_revision, tables.defaults_revision);
    assert_eq!(reloaded.sources, tables.sources);
}

#[test]
fn normalize_song_roots_keeps_first_entry_and_is_idempotent() {
    let mut roots = vec![
        PathEntry {
            disable_ir: false,
            path: r"\\?\G:\BMS\songs".to_string(),
            enabled: false,
            recursive: false,
        },
        PathEntry {
            disable_ir: false,
            path: "G:/BMS/songs".to_string(),
            enabled: true,
            recursive: true,
        },
        PathEntry { disable_ir: false, path: "H:/BMS".to_string(), enabled: true, recursive: true },
    ];

    assert!(normalize_song_root_paths(&mut roots));
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[0].path, "G:/BMS/songs");
    assert!(!roots[0].enabled);
    assert!(!roots[0].recursive);
    assert_eq!(roots[1].path, "H:/BMS");
    assert!(!normalize_song_root_paths(&mut roots));
}

#[test]
fn app_config_loads_missing_screenshot_section() {
    let mut toml = toml::to_string(&AppConfig::default()).unwrap();
    let start = toml.find("[screenshot]").unwrap();
    let end = toml[start + 1..].find("\n[").map(|offset| start + 1 + offset).unwrap_or(toml.len());
    toml.replace_range(start..end, "");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(config.screenshot.dir, "screenshots");
    assert!(config.screenshot.copy_to_clipboard);
}

#[test]
fn app_config_loads_missing_updates_section() {
    let mut toml = toml::to_string(&AppConfig::default()).unwrap();
    let start = toml.find("[updates]").unwrap();
    let end = toml[start + 1..].find("\n[").map(|offset| start + 1 + offset).unwrap_or(toml.len());
    toml.replace_range(start..end, "");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert!(config.updates.enabled);
    assert_eq!(config.updates.channel, UpdateChannelConfig::Stable);
}

#[test]
fn app_config_loads_missing_obs_section() {
    let mut toml = toml::to_string(&AppConfig::default()).unwrap();
    let start = toml.find("[obs]").unwrap();
    let end = toml[start + 1..].find("\n[").map(|offset| start + 1 + offset).unwrap_or(toml.len());
    toml.replace_range(start..end, "");

    let config: AppConfig = toml::from_str(&toml).unwrap();

    assert_eq!(config.obs, ObsConfig::default());
}
#[test]
fn macos_keyboard_backend_round_trip_preserves_opt_in() {
    let mut config = AppConfig::default();
    assert_eq!(config.input.backend, InputBackendKind::Auto);
    config.input.backend = InputBackendKind::MacOsHid;
    let loaded: AppConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
    assert_eq!(loaded.input.backend, InputBackendKind::MacOsHid);
    config.input.backend = InputBackendKind::MacOsGameController;
    let loaded: AppConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
    assert_eq!(loaded.input.backend, InputBackendKind::MacOsGameController);
    config.input.gamepad_backend = GamepadBackendKind::GameController;
    let loaded: AppConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
    assert_eq!(loaded.input.gamepad_backend, GamepadBackendKind::GameController);
}
