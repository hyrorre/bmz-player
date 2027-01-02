use std::path::Path;

use anyhow::Result;

use super::app_config::{
    AppConfig, DEFAULT_DIFFICULTY_TABLE_SOURCES, DifficultyTablesConfig, normalize_song_root_paths,
};
use super::play_input::{normalize_profile_input, validate_play_inherit_config};
use super::profile_config::ProfileConfig;

pub fn load_app_config(path: &Path) -> Result<AppConfig> {
    let text = std::fs::read_to_string(path)?;
    let mut config = parse_app_config(&text)?;
    config.disk_revision = super::save::ConfigRevision::loaded(path, &text);
    Ok(config)
}

fn parse_app_config(text: &str) -> Result<AppConfig> {
    let mut config: AppConfig = toml::from_str(text)?;
    normalize_song_root_paths(&mut config.songs.roots);
    migrate_difficulty_table_defaults(&mut config.tables, text)?;
    config.downloads.migrate_legacy_save_dir();
    if config.input.midi.channel > 16 {
        config.input.midi.channel = 0;
    }
    for slot in &mut config.input.gamepad_slot_device_ids {
        if slot.as_deref().is_some_and(|id| id.starts_with("gc-session:")) {
            *slot = None;
        }
    }
    crate::input::availability::BackendAvailability::current().normalize_config(&mut config.input);
    if config.audio.backend == super::app_config::AudioBackend::CoreAudioIoProc
        && !bmz_audio::backend::cpal::is_host_supported(
            bmz_audio::backend::cpal::CpalHostId::CoreAudioIoProc,
        )
    {
        config.audio.backend = super::app_config::AudioBackend::Auto;
    }
    Ok(config)
}

fn migrate_difficulty_table_defaults(
    tables: &mut DifficultyTablesConfig,
    text: &str,
) -> Result<()> {
    if tables.defaults_revision == 0 {
        let saved: toml::Table = toml::from_str(text)?;
        if let Some(saved_tables) = saved.get("tables").and_then(toml::Value::as_table)
            && saved_tables.contains_key("sources")
            && !saved_tables.contains_key("defaults_revision")
        {
            // v0.1.7 started saving [discord] even when Rich Presence was disabled.
            tables.defaults_revision =
                if tables.sources.is_empty() || saved.contains_key("discord") { 2 } else { 1 };
        }
    }
    tables.apply_default_sources(DEFAULT_DIFFICULTY_TABLE_SOURCES);
    Ok(())
}

pub fn load_profile_config(path: &Path) -> Result<ProfileConfig> {
    let text = std::fs::read_to_string(path)?;
    let mut config = parse_profile_config(&text)?;
    config.disk_revision = super::save::ConfigRevision::loaded(path, &text);
    Ok(config)
}

pub(crate) fn load_profile_config_with_skin_paths(
    path: &Path,
    app_paths: &crate::paths::AppPaths,
) -> Result<ProfileConfig> {
    let mut config = load_profile_config(path)?;
    config.skin.migrate_lr2_play_offsets(app_paths);
    Ok(config)
}

pub(crate) fn parse_profile_config(text: &str) -> Result<ProfileConfig> {
    let mut config: ProfileConfig = toml::from_str(text)?;
    config.audio_mix.mixer.normalize();
    config.migrate_legacy_key_mode_conversion();
    config.normalize_play_mode_configs();
    config.migrate_enabled_zero_lift();
    config.skin.migrate_legacy_offsets();
    config.skin.migrate_legacy_ambient_option();
    config.skin.migrate_antique_bga_brightness();
    config.ir.normalize_builtin_providers();
    normalize_profile_input(&mut config.input);
    validate_play_inherit_config(&config.input).map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::app_config::{
        DifficultyTableSource, GamepadBackendKind, InputBackendKind, PathEntry,
    };
    use bmz_core::key_mode::InputKeyMode;

    #[test]
    fn invalid_preferred_roots_do_not_prevent_loading_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        let config = AppConfig::default();
        let mut saved = toml::Value::try_from(&config).unwrap();
        let downloads = saved["downloads"].as_table_mut().unwrap();
        downloads.insert("merge_existing".into(), true.into());
        let foreign = if cfg!(windows) { r"\BMS" } else { r"C:\BMS" };
        downloads.insert(
            "merge_prefer_roots".into(),
            toml::Value::Array(vec![
                first.to_str().unwrap().into(),
                "relative".into(),
                7.into(),
                foreign.into(),
                second.to_str().unwrap().into(),
            ]),
        );
        std::fs::write(&path, toml::to_string(&saved).unwrap()).unwrap();
        let loaded = load_app_config(&path).unwrap();
        assert!(loaded.downloads.merge_existing);
        assert_eq!(loaded.downloads.merge_prefer_roots, [first, second]);

        saved["downloads"]["merge_prefer_roots"] = "relative".into();
        std::fs::write(&path, toml::to_string(&saved).unwrap()).unwrap();
        let loaded = load_app_config(&path).unwrap();
        assert!(loaded.downloads.merge_existing);
        assert!(loaded.downloads.merge_prefer_roots.is_empty());
    }

    #[test]
    fn missing_tables_section_uses_current_defaults() {
        let defaults = AppConfig::default();
        let mut legacy = toml::Value::try_from(&defaults).unwrap();
        legacy.as_table_mut().unwrap().remove("tables");

        let loaded = parse_app_config(&toml::to_string_pretty(&legacy).unwrap()).unwrap();

        assert_eq!(loaded.tables.sources, defaults.tables.sources);
        assert_eq!(loaded.tables.defaults_revision, defaults.tables.defaults_revision);
    }

    fn load_legacy_table_config(
        sources: Option<Vec<DifficultyTableSource>>,
        has_discord_section: bool,
    ) -> DifficultyTablesConfig {
        let mut config = AppConfig::default();
        let sources_were_saved = sources.is_some();
        config.tables.sources = sources.unwrap_or_default();
        config.tables.auto_fetch_on_startup = true;
        let mut saved = toml::Value::try_from(&config).unwrap();
        let sections = saved.as_table_mut().unwrap();
        if !has_discord_section {
            sections.remove("discord");
        }
        let tables = sections.get_mut("tables").unwrap().as_table_mut().unwrap();
        tables.remove("defaults_revision");
        if !sources_were_saved {
            tables.remove("sources");
        }
        parse_app_config(&toml::to_string_pretty(&saved).unwrap()).unwrap().tables
    }

    #[test]
    fn updating_v016_without_stella_tables_appends_starlight_after_the_v017_tables() {
        let mut saved_sources: Vec<_> = DEFAULT_DIFFICULTY_TABLE_SOURCES
            .iter()
            .filter(|&&(revision, _)| revision == 1)
            .map(|&(_, url)| DifficultyTableSource { url: url.to_owned(), enabled: true })
            .collect();
        saved_sources.retain(|source| !source.url.starts_with("https://stellabms.xyz/"));
        saved_sources.reverse();
        saved_sources[0].enabled = false;

        let mut with_dp_already_registered = saved_sources.clone();
        with_dp_already_registered.insert(
            0,
            DifficultyTableSource {
                url: "https://stellabms.xyz/dp/table.html".to_owned(),
                enabled: false,
            },
        );
        for saved_sources in [saved_sources, with_dp_already_registered] {
            let loaded = load_legacy_table_config(Some(saved_sources.clone()), false);

            assert_eq!(&loaded.sources[..saved_sources.len()], &saved_sources);
            let appended = &loaded.sources[saved_sources.len()..];
            let expected = DEFAULT_DIFFICULTY_TABLE_SOURCES
                .iter()
                .filter(|&&(revision, url)| {
                    revision == 2 && !saved_sources.iter().any(|source| source.url == url)
                })
                .map(|&(_, url)| url)
                .chain(["https://stellabms.xyz/sr/table.html"]);
            assert!(appended.iter().all(|source| source.enabled));
            assert!(appended.iter().map(|source| source.url.as_str()).eq(expected));
            assert_eq!(loaded.defaults_revision, AppConfig::default().tables.defaults_revision);
        }
    }

    #[test]
    fn legacy_settings_preserve_deletions_when_v017_is_detected() {
        let saved_sources = vec![DifficultyTableSource {
            url: "https://stellabms.xyz/st/table.html".to_owned(),
            enabled: true,
        }];
        let loaded = load_legacy_table_config(Some(saved_sources.clone()), true);
        assert_eq!(&loaded.sources[..saved_sources.len()], &saved_sources);
        let appended = loaded.sources[saved_sources.len()..].iter();
        let expected = DEFAULT_DIFFICULTY_TABLE_SOURCES
            .iter()
            .filter(|&&(revision, _)| revision > 2)
            .map(|&(_, url)| url);
        assert!(appended.map(|source| source.url.as_str()).eq(expected));
    }

    #[test]
    fn legacy_settings_distinguish_missing_sources_from_an_empty_list() {
        let missing = load_legacy_table_config(None, false);
        let empty = load_legacy_table_config(Some(Vec::new()), false);

        assert_eq!(missing.sources, DifficultyTablesConfig::default().sources);
        let expected = DEFAULT_DIFFICULTY_TABLE_SOURCES
            .iter()
            .filter(|&&(revision, _)| revision > 2)
            .map(|&(_, url)| url);
        assert!(empty.sources.iter().map(|source| source.url.as_str()).eq(expected));
        assert!(missing.auto_fetch_on_startup && empty.auto_fetch_on_startup);
    }

    #[test]
    fn ioproc_config_respects_feature_and_preserves_audio_settings() {
        use crate::config::app_config::{AudioBackend, AudioBufferSizeMode};
        let mut config = AppConfig::default();
        config.audio.backend = AudioBackend::CoreAudioIoProc;
        config.audio.buffer_size_mode = AudioBufferSizeMode::Fixed;
        config.audio.buffer_size = 16;
        let loaded = parse_app_config(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(
            loaded.audio.backend,
            if cfg!(all(target_os = "macos", feature = "experimental-coreaudio-ioproc")) {
                AudioBackend::CoreAudioIoProc
            } else {
                AudioBackend::Auto
            }
        );
        config.audio.backend = loaded.audio.backend.clone();
        assert_eq!(
            toml::to_string(&loaded.audio).unwrap(),
            toml::to_string(&config.audio).unwrap()
        );
    }

    #[test]
    fn loaded_input_choices_are_available_on_the_current_platform() {
        let available = crate::input::availability::BackendAvailability::current();
        for backend in [
            InputBackendKind::RawInput,
            InputBackendKind::MacOsHid,
            InputBackendKind::MacOsGameController,
        ] {
            let mut config = AppConfig::default();
            config.input.backend = backend;
            config.input.gamepad_backend = GamepadBackendKind::GameController;
            let loaded = parse_app_config(&toml::to_string(&config).unwrap()).unwrap();
            assert!(available.keyboards().any(|choice| choice == loaded.input.backend));
            assert!(available.gamepads().any(|choice| choice == loaded.input.gamepad_backend));
        }
    }

    #[test]
    fn app_config_round_trips_midi_device_selection() {
        use crate::config::app_config::{MidiInputConfig, MidiPortChoice};

        let default = AppConfig::default();
        let mut config = default.clone();
        config.input.midi = MidiInputConfig {
            enabled: true,
            port: Some(MidiPortChoice { id: "port-1".into(), name: "Keyboard".into() }),
            channel: 16,
        };
        assert!(!config.persisted_eq(&default));
        assert_eq!(
            parse_app_config(&toml::to_string(&config).unwrap()).unwrap().input.midi,
            config.input.midi
        );

        config.input.midi.channel = 17;
        let loaded = parse_app_config(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(loaded.input.midi.channel, 0);
        assert_eq!(loaded.input.midi.port, config.input.midi.port);
    }

    #[test]
    fn parse_app_config_respects_iohid_feature() {
        let mut config = AppConfig::default();
        config.input.backend = InputBackendKind::MacOsHid;
        let loaded = parse_app_config(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(
            loaded.input.backend,
            if cfg!(all(target_os = "macos", feature = "macos-iohid")) {
                InputBackendKind::MacOsHid
            } else {
                InputBackendKind::Auto
            }
        );
        config.input.backend = loaded.input.backend.clone();
        assert_eq!(
            toml::to_string(&loaded.input).unwrap(),
            toml::to_string(&config.input).unwrap()
        );
    }

    #[test]
    fn parse_profile_config_migrates_lr2_play_all_offset() {
        use crate::config::profile_config::SkinOffsetConfig;

        let lr2 = "data:skins/WMIX_HD/play/HDPLAY_W.lr2skin";
        let legacy = SkinOffsetConfig {
            id: 1,
            name: Some("All offset(%)".into()),
            x: 8,
            y: 6,
            w: 20,
            h: 20,
            ..Default::default()
        };
        let migrated = SkinOffsetConfig { id: 10, ..legacy.clone() };
        let custom = SkinOffsetConfig { name: Some("Custom".into()), ..legacy.clone() };
        let current = SkinOffsetConfig { x: 5, ..migrated.clone() };

        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.skin.play7 = lr2.into();
        profile.skin.play7_offsets = vec![legacy.clone(), custom.clone()];
        profile.skin.battle7 = lr2.into();
        profile.skin.battle7_offsets = vec![legacy.clone(), current.clone()];
        profile.skin.play9 = "play.json".into();
        profile.skin.play9_offsets = vec![legacy.clone()];
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let paths = crate::paths::AppPaths::from_dirs(
            root.join("resource"),
            root.join("data"),
            root.join("cache"),
            root.join("logs"),
        );
        let path = root.join("profile.toml");
        std::fs::write(&path, toml::to_string(&profile).unwrap()).unwrap();
        let loaded = load_profile_config_with_skin_paths(&path, &paths).unwrap();
        assert_eq!(loaded.skin.play7_offsets, vec![migrated.clone(), custom]);
        assert_eq!(loaded.skin.battle7_offsets, vec![current]);
        assert_eq!(loaded.skin.play9_offsets, vec![legacy]);
    }

    #[test]
    fn lr2_notes_offset_migrates_only_the_legacy_named_play_setting() {
        use crate::config::profile_config::SkinOffsetConfig;

        let legacy = SkinOffsetConfig {
            id: 31,
            name: Some("Notes offset".into()),
            h: 8,
            ..Default::default()
        };
        let current = SkinOffsetConfig { id: 30, h: 4, ..legacy.clone() };
        let custom = SkinOffsetConfig { name: Some("Plate".into()), ..legacy.clone() };
        let unnamed = SkinOffsetConfig { name: None, ..legacy.clone() };
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.skin.play7 = "data:skins/play.lr2skin".into();
        profile.skin.play7_offsets = vec![legacy.clone(), custom.clone(), unnamed.clone()];
        profile.skin.battle7 = "data:skins/battle.lr2skin".into();
        profile.skin.battle7_offsets = vec![legacy.clone(), current.clone()];
        profile.skin.play9 = "data:skins/play.json".into();
        profile.skin.play9_offsets = vec![legacy.clone()];
        profile.skin.play5 = "data:skins/custom.lr2skin".into();
        profile.skin.play5_offsets = vec![legacy.clone()];
        profile.skin.play14 = profile.skin.play5.clone();
        profile.skin.play14_offsets = vec![legacy.clone(), current.clone()];
        profile.skin.play10 = "data:skins/unavailable.lr2skin".into();
        profile.skin.play10_offsets = vec![legacy.clone()];
        profile.skin.play6 = "data:skins/unavailable-custom.lr2skin".into();
        profile.skin.play6_offsets = vec![legacy.clone()];
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let paths = crate::paths::AppPaths::from_dirs(
            root.join("resource"),
            root.join("data"),
            root.join("cache"),
            root.join("logs"),
        );
        let skins = paths.data_dir.join("skins");
        std::fs::create_dir_all(&skins).unwrap();
        std::fs::write(skins.join("play.lr2skin"), "#INFORMATION,0,Plain,Test,\n").unwrap();
        std::fs::write(skins.join("battle.lr2skin"), "#INFORMATION,12,Battle,Test,\n").unwrap();
        std::fs::write(
            skins.join("custom.lr2skin"),
            "#INFORMATION,1,Custom,Test,\n#CUSTOMOFFSET,Notes offset,31,0,0,0,1,0,0\n",
        )
        .unwrap();
        let path = root.join("profile.toml");
        std::fs::write(&path, toml::to_string(&profile).unwrap()).unwrap();
        let loaded = load_profile_config_with_skin_paths(&path, &paths).unwrap();
        assert_eq!(
            loaded.skin.play7_offsets,
            vec![SkinOffsetConfig { id: 30, ..legacy.clone() }, custom, unnamed]
        );
        assert_eq!(loaded.skin.battle7_offsets, vec![current.clone()]);
        assert_eq!(
            loaded.skin.play5_offsets,
            vec![SkinOffsetConfig { id: 30, ..legacy.clone() }, legacy.clone()]
        );
        assert_eq!(loaded.skin.play14_offsets, vec![current, legacy.clone()]);
        assert_eq!(loaded.skin.play10_offsets.as_slice(), std::slice::from_ref(&legacy));
        assert_eq!(loaded.skin.play6_offsets.as_slice(), std::slice::from_ref(&legacy));
        assert_eq!(loaded.skin.play9_offsets, vec![legacy]);

        // Once the header is available we can discard only the obsolete binding.
        std::fs::write(&path, toml::to_string(&loaded).unwrap()).unwrap();
        std::fs::write(skins.join("unavailable.lr2skin"), "#INFORMATION,3,Plain,Test,\n").unwrap();
        std::fs::write(
            skins.join("unavailable-custom.lr2skin"),
            "#INFORMATION,0,Custom,Test,\n#CUSTOMOFFSET,Plate,30,1,0,0,0,0,0\n#CUSTOMOFFSET,Notes offset,31,0,0,0,1,0,0\n",
        )
        .unwrap();
        let restored = load_profile_config_with_skin_paths(&path, &paths).unwrap();
        assert_eq!(restored.skin.play10_offsets, &loaded.skin.play5_offsets[..1]);
        assert_eq!(restored.skin.play6_offsets, loaded.skin.play6_offsets);
        assert_eq!(restored.skin.play5_offsets, loaded.skin.play5_offsets);
    }

    #[test]
    fn load_profile_migrates_unnamed_lr2_offset_only_when_the_header_confirms_it() {
        use crate::config::profile_config::SkinOffsetConfig;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let paths = crate::paths::AppPaths::from_dirs(
            root.join("resource"),
            root.join("data"),
            root.join("cache"),
            root.join("logs"),
        );
        let skins = paths.data_dir.join("skins");
        std::fs::create_dir_all(&skins).unwrap();
        std::fs::write(skins.join("plain.lr2skin"), "#INFORMATION,0,Plain,Test,\n").unwrap();
        std::fs::write(
            skins.join("custom.lr2skin"),
            "#INFORMATION,1,Custom,Test,\n#CUSTOMOFFSET,Plate,1,1,0,0,0,0,0\n",
        )
        .unwrap();

        let legacy = SkinOffsetConfig { id: 1, x: 12, ..Default::default() };
        let current = SkinOffsetConfig {
            id: 10,
            name: Some("All offset(%)".into()),
            x: 4,
            ..Default::default()
        };
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.skin.play7 = "data:skins/plain.lr2skin".into();
        profile.skin.play7_offsets = vec![legacy.clone()];
        profile.skin.play5 = "data:skins/custom.lr2skin".into();
        profile.skin.play5_offsets = vec![legacy.clone(), current.clone()];
        profile.skin.battle7 = "data:skins/missing.lr2skin".into();
        profile.skin.battle7_offsets = vec![legacy.clone(), current.clone()];

        let path = root.join("profile.toml");
        std::fs::write(&path, toml::to_string(&profile).unwrap()).unwrap();
        let loaded = load_profile_config_with_skin_paths(&path, &paths).unwrap();

        assert_eq!(loaded.skin.play7_offsets, vec![SkinOffsetConfig { x: 12, ..current.clone() }]);
        assert_eq!(loaded.skin.play5_offsets, vec![legacy.clone(), current.clone()]);
        assert_eq!(loaded.skin.battle7_offsets, vec![legacy, current]);
    }

    #[test]
    fn load_profile_prefers_named_legacy_lr2_all_offset_in_either_order() {
        use crate::config::profile_config::SkinOffsetConfig;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let paths = crate::paths::AppPaths::from_dirs(
            root.join("resource"),
            root.join("data"),
            root.join("cache"),
            root.join("logs"),
        );
        let skins = paths.data_dir.join("skins");
        std::fs::create_dir_all(&skins).unwrap();
        std::fs::write(skins.join("plain.lr2skin"), "#INFORMATION,0,Plain,Test,\n").unwrap();
        let unnamed = SkinOffsetConfig { id: 1, x: 12, ..Default::default() };
        let named = SkinOffsetConfig {
            id: 1,
            name: Some("All offset(%)".into()),
            x: 4,
            ..Default::default()
        };
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.skin.play7 = "data:skins/plain.lr2skin".into();
        let path = root.join("profile.toml");
        for offsets in [vec![unnamed.clone(), named.clone()], vec![named.clone(), unnamed]] {
            profile.skin.play7_offsets = offsets;
            std::fs::write(&path, toml::to_string(&profile).unwrap()).unwrap();
            let loaded = load_profile_config_with_skin_paths(&path, &paths).unwrap();
            assert_eq!(
                loaded.skin.play7_offsets,
                vec![SkinOffsetConfig { id: 10, ..named.clone() }]
            );
        }
    }

    #[test]
    fn parse_profile_config_migrates_only_antique_bga_brightness_and_preserves_new_choice() {
        use crate::config::profile_config::{SkinHistoryEntryConfig, SkinOffsetConfig};
        let antique = "data/skins/mz-select/play/antique/system/play7main.luaskin";
        let old = SkinOffsetConfig {
            id: 54,
            name: Some("BGAの明るさ(-255 ~ 0)".into()),
            a: -128,
            ..Default::default()
        };
        let new = SkinOffsetConfig {
            name: Some("前面BGAの明るさ(-255 ~ 0)".into()),
            a: -64,
            ..old.clone()
        };
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.skin.play7 = antique.replace('/', "\\");
        profile.skin.play7_offsets = vec![old.clone()];
        profile.skin.play5 = antique.into();
        profile.skin.play5_offsets = vec![old.clone(), new.clone()];
        profile.skin.play9 = "other/play.luaskin".into();
        profile.skin.play9_offsets = vec![old.clone()];
        let history_key = format!("play7::{antique}");
        profile.skin.history.insert(
            history_key.clone(),
            SkinHistoryEntryConfig { offsets: vec![old.clone()], ..Default::default() },
        );
        let loaded = parse_profile_config(&toml::to_string(&profile).unwrap()).unwrap();
        assert_eq!(loaded.skin.play7_offsets[0].name, new.name);
        assert_eq!(loaded.skin.play7_offsets[0].a, -128);
        assert_eq!(loaded.skin.play5_offsets, vec![new]);
        assert_eq!(loaded.skin.play9_offsets, vec![old]);
        assert_eq!(loaded.skin.history[&history_key].offsets, loaded.skin.play7_offsets);
        let reloaded = parse_profile_config(&toml::to_string(&loaded).unwrap()).unwrap();
        assert_eq!(
            toml::to_string(&loaded.skin).unwrap(),
            toml::to_string(&reloaded.skin).unwrap()
        );
    }

    #[test]
    fn parse_profile_config_migrates_antique_ambient_and_history_without_overwriting_new_choice() {
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.skin.play7_options.insert("Ambientモード (BMZ)".into(), "ON".into());
        profile.skin.play5_options.insert("Ambientモード (BMZ)".into(), "ON".into());
        profile.skin.play5_options.insert("Ambient".into(), "OFF".into());
        let mut history = crate::config::profile_config::SkinHistoryEntryConfig::default();
        history.options.insert("Ambientモード (BMZ)".into(), "ON".into());
        profile.skin.history.insert("antique".into(), history);
        let loaded = parse_profile_config(&toml::to_string(&profile).unwrap()).unwrap();
        assert_eq!(loaded.skin.play7_options["Ambient"], "ON");
        assert_eq!(loaded.skin.play5_options["Ambient"], "OFF");
        assert_eq!(loaded.skin.history["antique"].options["Ambient"], "ON");
        assert!(!loaded.skin.play7_options.contains_key("Ambientモード (BMZ)"));
        let reloaded = parse_profile_config(&toml::to_string(&loaded).unwrap()).unwrap();
        assert_eq!(
            toml::to_string(&loaded.skin).unwrap(),
            toml::to_string(&reloaded.skin).unwrap()
        );
    }

    #[test]
    fn parse_app_config_normalizes_and_deduplicates_song_roots() {
        let mut config = AppConfig::default();
        config.songs.roots = vec![
            PathEntry {
                path: r"\\?\G:\BMS".to_string(),
                enabled: false,
                recursive: false,
                disable_ir: false,
            },
            PathEntry {
                path: "G:/BMS".to_string(),
                enabled: true,
                recursive: true,
                disable_ir: false,
            },
        ];
        let text = toml::to_string(&config).unwrap();

        let loaded = parse_app_config(&text).unwrap();

        assert_eq!(loaded.songs.roots.len(), 1);
        assert_eq!(loaded.songs.roots[0].path, "G:/BMS");
        assert!(!loaded.songs.roots[0].enabled);
        assert!(!loaded.songs.roots[0].recursive);
    }

    #[test]
    fn parse_app_config_migrates_removed_input_backends_to_auto() {
        for backend in [InputBackendKind::Hid, InputBackendKind::Midi] {
            let mut config = AppConfig::default();
            config.input.backend = backend;

            let loaded = parse_app_config(&toml::to_string(&config).unwrap()).unwrap();

            assert_eq!(loaded.input.backend, InputBackendKind::Auto);
        }
    }

    #[cfg(not(all(windows, feature = "experimental-gameinput")))]
    #[test]
    fn parse_app_config_migrates_disabled_gameinput_to_available_backend() {
        let mut config = AppConfig::default();
        config.input.gamepad_backend = GamepadBackendKind::GameInput;

        let loaded = parse_app_config(&toml::to_string(&config).unwrap()).unwrap();

        assert_eq!(
            loaded.input.gamepad_backend,
            crate::input::availability::BackendAvailability::current()
                .resolve_gamepad(GamepadBackendKind::GameInput)
        );
    }

    #[test]
    fn parse_profile_config_restores_builtin_ir_provider_slots() {
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.ir.providers.clear();
        let text = toml::to_string(&profile).unwrap();

        let loaded = parse_profile_config(&text).unwrap();

        assert_eq!(loaded.ir.providers.len(), 3);
        assert_eq!(
            loaded.ir.providers[0],
            crate::config::profile_config::IrProviderConfig::bmz_ir()
        );
        assert_eq!(
            loaded.ir.providers[1],
            crate::config::profile_config::IrProviderConfig::rian_ir()
        );
        assert_eq!(
            loaded.ir.providers[2],
            crate::config::profile_config::IrProviderConfig::bms_ir()
        );
    }

    #[test]
    fn loading_a_profile_removes_retired_ir_entries_and_preserves_custom_servers() {
        use crate::config::profile_config::IrProviderConfig;

        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        let mut custom = IrProviderConfig::custom();
        custom.provider_key = "custom".into();
        custom.base_url = "https://custom.example/".into();
        custom.enabled = true;
        profile.ir.providers.extend([
            IrProviderConfig { provider: "bokutachi".into(), ..IrProviderConfig::custom() },
            IrProviderConfig { provider_key: "Bokutachi".into(), ..custom.clone() },
            custom.clone(),
        ]);
        profile.ir.primary_provider = "bokutachi".into();

        let mut loaded = parse_profile_config(&toml::to_string(&profile).unwrap()).unwrap();
        assert!(loaded.ir.primary_provider.is_empty());
        assert_eq!(loaded.ir.providers.len(), 4);
        assert_eq!(loaded.ir.providers[3], custom);
        assert!(!loaded.ir.normalize_builtin_providers());
        assert!(!toml::to_string(&loaded).unwrap().to_ascii_lowercase().contains("bokutachi"));
    }

    #[test]
    fn parse_profile_config_migrates_legacy_lane_values_to_all_key_modes() {
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.play_mode.clear();
        profile.lane.target_green_number = 267;
        profile.judge.visual_offset_us = -9_000;

        let loaded = parse_profile_config(&toml::to_string(&profile).unwrap()).unwrap();

        for key_mode in crate::config::profile_config::PLAY_MODE_CONFIG_MODES {
            let config = loaded
                .play_mode_config(bmz_core::key_mode::PlayKeyModes::from_import(key_mode).input());
            assert_eq!(config.target_green_number, 267, "{}", key_mode.as_str());
            assert_eq!(config.visual_offset_us, -9_000, "{}", key_mode.as_str());
        }
        assert_eq!(loaded.active_play_mode, InputKeyMode::K7);
    }

    #[test]
    fn parse_profile_config_preserves_distinct_key_mode_values() {
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.normalize_play_mode_configs();
        profile.activate_play_mode(InputKeyMode::K14);
        profile.lane.target_green_number = 225;
        profile.judge.visual_offset_us = 13_000;
        profile.sync_active_play_mode();

        let loaded = parse_profile_config(&toml::to_string(&profile).unwrap()).unwrap();

        assert_eq!(loaded.play_mode_config(InputKeyMode::K7).target_green_number, 300);
        assert_eq!(loaded.play_mode_config(InputKeyMode::K7).visual_offset_us, 0);
        assert_eq!(loaded.play_mode_config(InputKeyMode::K14).target_green_number, 225);
        assert_eq!(loaded.play_mode_config(InputKeyMode::K14).visual_offset_us, 13_000);
    }

    #[test]
    fn parse_profile_config_disables_legacy_enabled_zero_lift() {
        use crate::config::profile_config::DEFAULT_LANE_COVER_AMOUNT;

        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        // 移行前のprofileは version 1。
        profile.version = 1;
        profile.normalize_play_mode_configs();
        // 旧既定: LIFT有効・量0。
        profile.lane.lift_enabled = true;
        profile.lane.lift = 0;
        profile.sync_active_play_mode();
        profile.activate_play_mode(InputKeyMode::K14);
        profile.lane.lift_enabled = true;
        profile.lane.lift = 200;
        profile.sync_active_play_mode();

        let loaded = parse_profile_config(&toml::to_string(&profile).unwrap()).unwrap();

        let k7 = loaded.play_mode_config(InputKeyMode::K7);
        assert!(!k7.lift_enabled);
        assert_eq!(k7.lift, DEFAULT_LANE_COVER_AMOUNT);
        assert!(!loaded.lane.lift_enabled);
        // 量を設定済みのLIFTは変更しない。
        let k14 = loaded.play_mode_config(InputKeyMode::K14);
        assert!(k14.lift_enabled);
        assert_eq!(k14.lift, 200);

        // 移行後の値は再読込しても変わらない。
        let mut enabled = loaded.clone();
        enabled.lane.lift_enabled = true;
        enabled.sync_active_play_mode();
        let reloaded = parse_profile_config(&toml::to_string(&enabled).unwrap()).unwrap();
        assert!(reloaded.play_mode_config(InputKeyMode::K7).lift_enabled);
        assert_eq!(reloaded.play_mode_config(InputKeyMode::K7).lift, DEFAULT_LANE_COVER_AMOUNT);
        assert_eq!(loaded.version, crate::config::profile_config::PROFILE_CONFIG_VERSION);
    }

    #[test]
    fn parse_profile_config_keeps_enabled_lift_lowered_to_zero_after_migration() {
        // 移行済みのprofileで、プレイ中の調整によりLIFTを0まで下げて保存した状態。
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.normalize_play_mode_configs();
        profile.lane.lift_enabled = true;
        profile.lane.lift = 0;
        profile.sync_active_play_mode();

        let loaded = parse_profile_config(&toml::to_string(&profile).unwrap()).unwrap();

        let k7 = loaded.play_mode_config(InputKeyMode::K7);
        assert!(k7.lift_enabled);
        assert_eq!(k7.lift, 0);
    }
}
