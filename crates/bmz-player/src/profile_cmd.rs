use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::cli::ProfileCommand;
use crate::config::app_config::AppConfig;
use crate::config::load::{load_app_config, load_profile_config};
use crate::config::profile_config::ProfileConfig;
use crate::config::save::{create_profile_config, update_app_config};
use crate::paths::{AppPaths, ProfilePaths, resolve_app_paths, resolve_profile_paths};
use crate::storage::migration::{migrate_collection_db, migrate_network_db, migrate_score_db};

pub fn run_profile_command(cmd: ProfileCommand) -> Result<()> {
    let app_paths = resolve_app_paths()?;
    run_profile_command_with_paths(cmd, &app_paths)
}

pub fn run_profile_command_with_paths(cmd: ProfileCommand, app_paths: &AppPaths) -> Result<()> {
    app_paths.ensure_dirs()?;

    match cmd {
        ProfileCommand::List => print_profiles(app_paths),
        ProfileCommand::Current => print_current_profile(app_paths),
        ProfileCommand::Use { id } => {
            activate_profile(app_paths, &id)?;
            println!("Active profile: {id}");
            Ok(())
        }
        ProfileCommand::Create { id, display_name, activate } => {
            create_profile(app_paths, &id, display_name.as_deref(), activate)?;
            println!("Created profile: {id}");
            if activate {
                println!("Active profile: {id}");
            }
            Ok(())
        }
        ProfileCommand::Copy { source_id, target_id, display_name, activate } => {
            copy_profile(app_paths, &source_id, &target_id, display_name.as_deref(), activate)?;
            println!("Copied profile: {source_id} -> {target_id}");
            if activate {
                println!("Active profile: {target_id}");
            }
            Ok(())
        }
    }
}

fn print_profiles(app_paths: &AppPaths) -> Result<()> {
    let app_config = load_or_default_app_config(app_paths)?;
    let profiles = profile_summaries(app_paths)?;

    if profiles.is_empty() {
        println!("No profiles found. Use `profile create <ID>` to add one.");
        return Ok(());
    }

    for profile in profiles {
        let active = if profile.id == app_config.active_profile { "*" } else { " " };
        println!("{active} {} ({})", profile.id, profile.display_name);
    }
    Ok(())
}

fn print_current_profile(app_paths: &AppPaths) -> Result<()> {
    let app_config = load_or_default_app_config(app_paths)?;
    println!("{}", app_config.active_profile);
    Ok(())
}

pub fn activate_profile(app_paths: &AppPaths, id: &str) -> Result<()> {
    let profile_paths = resolve_profile_paths(app_paths, id)?;
    ensure_profile_exists(&profile_paths, id)?;

    set_active_profile(app_paths, id)
}

pub fn create_profile(
    app_paths: &AppPaths,
    id: &str,
    display_name: Option<&str>,
    activate: bool,
) -> Result<()> {
    let profile_paths = resolve_profile_paths(app_paths, id)?;
    ensure_profile_can_be_created(&profile_paths, id)?;

    let now = now_unix_seconds();
    let profile = ProfileConfig::new_default(id, display_name.unwrap_or(id), now);
    profile_paths.ensure_dirs()?;
    if !create_profile_config(&profile_paths.profile_toml, &profile)? {
        bail!("profile already exists: {id}");
    }
    migrate_collection_db(&profile_paths.collection_db)?;
    migrate_score_db(&profile_paths.score_db)?;
    migrate_network_db(&profile_paths.network_db)?;

    if activate {
        set_active_profile(app_paths, id)?;
    }

    Ok(())
}

pub fn copy_profile(
    app_paths: &AppPaths,
    source_id: &str,
    target_id: &str,
    display_name: Option<&str>,
    activate: bool,
) -> Result<()> {
    if source_id == target_id {
        bail!("source and target profile ids must be different");
    }

    let source_paths = resolve_profile_paths(app_paths, source_id)?;
    ensure_profile_exists(&source_paths, source_id)?;

    let target_paths = resolve_profile_paths(app_paths, target_id)?;
    ensure_profile_can_be_created(&target_paths, target_id)?;

    let mut profile = load_profile_config(&source_paths.profile_toml)?;
    let now = now_unix_seconds();
    profile.id = target_id.to_string();
    if let Some(display_name) = display_name {
        profile.display_name = display_name.to_string();
    }
    profile.created_at = now;
    profile.updated_at = now;
    fs::create_dir_all(&target_paths.root_dir)?;
    if !create_profile_config(&target_paths.profile_toml, &profile)? {
        bail!("profile already exists: {target_id}");
    }

    if activate {
        set_active_profile(app_paths, target_id)?;
    }

    Ok(())
}

#[derive(serde::Deserialize)]
struct ProfileSummaryToml {
    id: String,
    display_name: String,
}

fn load_profile_summary(path: &std::path::Path) -> Result<crate::storage::profile::ProfileSummary> {
    let text = fs::read_to_string(path)?;
    let summary: ProfileSummaryToml = toml::from_str(&text)?;
    Ok(crate::storage::profile::ProfileSummary {
        id: summary.id,
        display_name: summary.display_name,
    })
}

pub fn profile_summaries(
    app_paths: &AppPaths,
) -> Result<Vec<crate::storage::profile::ProfileSummary>> {
    read_profile_summaries(app_paths, None)
}

pub(crate) fn read_profile_summaries(
    app_paths: &AppPaths,
    battle_host: Option<&str>,
) -> Result<Vec<crate::storage::profile::ProfileSummary>> {
    let mut profiles = Vec::new();
    if !app_paths.profiles_dir.exists() {
        return Ok(profiles);
    }

    for entry in fs::read_dir(&app_paths.profiles_dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if !file_type.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        if let Some(host) = battle_host {
            if host.eq_ignore_ascii_case(&id) {
                continue;
            }
            // A readable name alone does not make a playable profile.
            // Use the same path and full config checks as on entry.
            match crate::local_battle::load_player(app_paths, host, &id) {
                Ok(player) => profiles.push(crate::storage::profile::ProfileSummary {
                    id,
                    display_name: player.name,
                }),
                Err(error) => tracing::warn!(%error, "ignoring invalid 2P profile"),
            }
            continue;
        }
        let profile_paths = resolve_profile_paths(app_paths, &id)?;
        if !profile_paths.profile_toml.exists() {
            continue;
        }
        let summary = load_profile_summary(&profile_paths.profile_toml).with_context(|| {
            format!("failed to load profile {}", profile_paths.profile_toml.display())
        })?;
        profiles.push(summary);
    }

    profiles.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(profiles)
}

fn ensure_profile_exists(profile_paths: &ProfilePaths, id: &str) -> Result<()> {
    if !profile_paths.profile_toml.exists() {
        bail!("profile not found: {id}");
    }
    Ok(())
}

fn ensure_profile_can_be_created(profile_paths: &ProfilePaths, id: &str) -> Result<()> {
    if profile_paths.root_dir.exists() {
        bail!("profile already exists: {id}");
    }
    Ok(())
}

fn set_active_profile(app_paths: &AppPaths, id: &str) -> Result<()> {
    update_app_config(&app_paths.config_toml, |config| {
        config.active_profile = id.to_string();
        Ok(())
    })
}

fn load_or_default_app_config(app_paths: &AppPaths) -> Result<AppConfig> {
    if app_paths.config_toml.exists() {
        load_app_config(&app_paths.config_toml)
    } else {
        Ok(AppConfig::default())
    }
}

fn now_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The TempDir owns the data root for the whole test and removes it on drop.
    fn test_app_paths(name: &str) -> (tempfile::TempDir, AppPaths) {
        let temp = tempfile::Builder::new()
            .prefix(&format!("bmz-player-profile-cmd-{name}-"))
            .tempdir()
            .unwrap();
        let root = temp.path().to_path_buf();
        let paths = AppPaths::from_dirs(
            root.join("resources"),
            root.clone(),
            root.join("cache"),
            root.join("logs"),
        );
        (temp, paths)
    }

    #[test]
    fn create_profile_writes_profile_config_and_can_activate() {
        let (_temp, app_paths) = test_app_paths("create");
        app_paths.ensure_dirs().unwrap();

        create_profile(&app_paths, "alt", Some("Alt Player"), true).unwrap();

        let profile_paths = resolve_profile_paths(&app_paths, "alt").unwrap();
        let profile = load_profile_config(&profile_paths.profile_toml).unwrap();
        let app_config = load_app_config(&app_paths.config_toml).unwrap();

        assert_eq!(profile.id, "alt");
        assert_eq!(profile.display_name, "Alt Player");
        assert_eq!(app_config.active_profile, "alt");
        assert!(profile_paths.collection_db.exists());
        assert!(profile_paths.score_db.exists());
        assert!(profile_paths.network_db.exists());
        assert!(profile_paths.replay_dir.exists());
    }

    #[test]
    fn copy_profile_copies_only_profile_toml_and_rewrites_identity() {
        let (_temp, app_paths) = test_app_paths("copy");
        app_paths.ensure_dirs().unwrap();
        create_profile(&app_paths, "default", Some("Default"), false).unwrap();

        let source_paths = resolve_profile_paths(&app_paths, "default").unwrap();
        fs::write(source_paths.root_dir.join("note.txt"), "kept").unwrap();
        fs::create_dir_all(source_paths.replay_dir.join("nested")).unwrap();
        fs::write(source_paths.replay_dir.join("nested").join("replay.toml"), "replay").unwrap();

        copy_profile(&app_paths, "default", "alt", Some("Alt"), true).unwrap();

        let target_paths = resolve_profile_paths(&app_paths, "alt").unwrap();
        let profile = load_profile_config(&target_paths.profile_toml).unwrap();
        let app_config = load_app_config(&app_paths.config_toml).unwrap();

        assert_eq!(profile.id, "alt");
        assert_eq!(profile.display_name, "Alt");
        assert_eq!(app_config.active_profile, "alt");
        assert!(!target_paths.root_dir.join("note.txt").exists());
        assert!(!target_paths.replay_dir.exists());
        assert!(!target_paths.collection_db.exists());
        assert!(!target_paths.score_db.exists());
        assert!(!target_paths.network_db.exists());
    }

    #[test]
    fn local_battle_choices_exclude_host_and_incomplete_profiles() {
        let (_temp, paths) = test_app_paths("battle_choices");
        paths.ensure_dirs().unwrap();
        create_profile(&paths, "host", None, false).unwrap();
        create_profile(&paths, "second", None, false).unwrap();
        let dir = paths.profiles_dir.join("partial");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("profile.toml"), "id = \"partial\"\ndisplay_name = \"2P\"\n").unwrap();
        let backup = paths.profiles_dir.join("backup");
        fs::create_dir_all(&backup).unwrap();
        fs::copy(paths.profiles_dir.join("second/profile.toml"), backup.join("profile.toml"))
            .unwrap();
        // The ordinary management / CLI list still reads the identity only.
        assert_eq!(profile_summaries(&paths).unwrap().len(), 4);
        let choices = read_profile_summaries(&paths, Some("host")).unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].id, "second");
    }

    #[test]
    fn profile_summaries_reads_identity_and_rejects_invalid_toml() {
        let (_temp, app_paths) = test_app_paths("summaries");
        app_paths.ensure_dirs().unwrap();
        create_profile(&app_paths, "beta", Some("Beta Player"), false).unwrap();
        create_profile(&app_paths, "alpha", Some("Alpha Player"), false).unwrap();

        let summaries = profile_summaries(&app_paths).unwrap();
        assert_eq!(
            summaries.iter().map(|s| (s.id.as_str(), s.display_name.as_str())).collect::<Vec<_>>(),
            vec![("alpha", "Alpha Player"), ("beta", "Beta Player")]
        );

        let broken_dir = app_paths.profiles_dir.join("broken");
        fs::create_dir_all(&broken_dir).unwrap();
        fs::write(broken_dir.join("profile.toml"), "id = [invalid").unwrap();
        assert!(profile_summaries(&app_paths).is_err());
    }
}
