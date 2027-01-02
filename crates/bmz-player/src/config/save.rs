use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

use super::app_config::{AppConfig, normalize_song_root_paths};
use super::profile_config::ProfileConfig;

#[derive(Debug)]
struct SavedFile {
    path: PathBuf,
    digest: [u8; 32],
}

impl SavedFile {
    fn new(path: &Path, text: &str) -> Self {
        Self { path: path.to_owned(), digest: Sha256::digest(text).into() }
    }
}

/// The ordered snapshots of one loaded config share successful writes. An
/// independent load has its own baseline, even within the same process.
#[derive(Clone, Debug, Default)]
pub struct ConfigRevision(Arc<Mutex<Option<SavedFile>>>);

impl ConfigRevision {
    pub(super) fn loaded(path: &Path, text: &str) -> Self {
        Self(Arc::new(Mutex::new(Some(SavedFile::new(path, text)))))
    }

    fn save(&self, path: &Path, content: &str) -> Result<()> {
        self.save_with(path, content, |_| atomic_write(path, content))
    }

    fn save_with<T>(
        &self,
        path: &Path,
        content: &str,
        write: impl FnOnce(Option<&str>) -> Result<T>,
    ) -> Result<T> {
        let _lock = lock_config(path)?;
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let previous = if let Some(saved) = state.as_ref().filter(|saved| saved.path == path) {
            let current = std::fs::read_to_string(path)
                .with_context(|| format!("failed to check config {}", path.display()))?;
            ensure!(
                <[u8; 32]>::from(Sha256::digest(current.as_bytes())) == saved.digest,
                "{} changed on disk, reload before saving",
                path.display()
            );
            Some(current)
        } else {
            None
        };
        let result = write(previous.as_deref())?;
        *state = Some(SavedFile::new(path, content));
        Ok(result)
    }
}

// Lock a stable sidecar, not the file replaced by atomic_write. Removing the
// sidecar after unlocking would split concurrent waiters across different files.
pub(crate) fn lock_config(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_added_extension("lock"))?;
    file.lock().with_context(|| format!("failed to lock {}", path.display()))?;
    Ok(file)
}

// Startup and profile creation may race with another process on the first run.
fn create_config(path: &Path, text: &str) -> Result<bool> {
    let _lock = lock_config(path)?;
    if path.try_exists()? {
        return Ok(false);
    }
    atomic_write(path, text)?;
    Ok(true)
}

pub(crate) fn create_default_app_config(path: &Path) -> Result<bool> {
    create_config(path, &serialize_app_config(&AppConfig::default())?)
}

pub(crate) fn create_profile_config(path: &Path, profile: &ProfileConfig) -> Result<bool> {
    create_config(path, &serialize_profile_config(profile)?)
}

pub(crate) fn update_app_config(
    path: &Path,
    edit: impl FnOnce(&mut AppConfig) -> Result<()>,
) -> Result<()> {
    let _lock = lock_config(path)?;
    let mut config =
        if path.try_exists()? { super::load::load_app_config(path)? } else { AppConfig::default() };
    edit(&mut config)?;
    atomic_write(path, &serialize_app_config(&config)?)
}

pub fn save_app_config(path: &Path, config: &AppConfig) -> Result<()> {
    config.disk_revision.save(path, &serialize_app_config(config)?)
}

fn serialize_app_config(config: &AppConfig) -> Result<String> {
    let mut config = config.clone();
    if let Some(state) = config.cli_window_baseline.take() {
        if state.0.mode.is_some() {
            config.video.mode = state.1.mode;
        }
        if state.0.size.is_some() {
            config.video.width = state.1.width;
            config.video.height = state.1.height;
        }
        if state.0.monitor.is_some() {
            config.video.monitor_name = state.1.monitor_name;
        }
    }
    normalize_song_root_paths(&mut config.songs.roots);
    // GCController exposes no public persistent hardware identifier. Runtime
    // selections must not silently match a different pad in the next process.
    for slot in &mut config.input.gamepad_slot_device_ids {
        if slot.as_deref().is_some_and(|id| id.starts_with("gc-session:")) {
            *slot = None;
        }
    }
    Ok(toml::to_string_pretty(&config)?)
}

pub fn save_profile_config(path: &Path, profile: &ProfileConfig) -> Result<()> {
    profile.disk_revision.save(path, &serialize_profile_config(profile)?)
}

/// Keep the profile lock from the revision check through a related local write.
/// The callback must not acquire the same lock or wait for a network request.
pub(crate) fn save_profile_config_with<T>(
    path: &Path,
    profile: &ProfileConfig,
    commit: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let content = serialize_profile_config(profile)?;
    profile.disk_revision.save_with(path, &content, |previous| {
        let previous = previous.context("reload the profile before updating credentials")?;
        atomic_write(path, &content)?;
        match commit() {
            Ok(result) => Ok(result),
            Err(error) => {
                atomic_write(path, previous).with_context(|| {
                    format!(
                        "could not restore {} after credential update failed: {error:#}",
                        path.display()
                    )
                })?;
                Err(error)
            }
        }
    })
}

/// Preserve unknown TOML fields when a participant changes a small part of
/// another profile. Use the usual lock and reject a stale read under that lock.
pub(crate) fn save_patched_profile_config(
    path: &Path,
    original: &str,
    patched: &str,
) -> Result<()> {
    ConfigRevision::loaded(path, original).save(path, patched)
}

fn serialize_profile_config(profile: &ProfileConfig) -> Result<String> {
    let mut profile = profile.clone();
    profile.clear_cli_play();
    profile.migrate_legacy_key_mode_conversion();
    profile.sync_active_play_mode();
    profile.normalize_play_mode_configs();
    Ok(toml::to_string_pretty(&profile)?)
}

fn atomic_write(path: &Path, content: &str) -> Result<()> {
    let parent = path.parent().context("missing config directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(content.as_bytes())?;
    #[cfg(unix)]
    if let Ok(existing) = std::fs::metadata(path) {
        temp.as_file().set_permissions(existing.permissions())?;
    }
    temp.as_file().sync_all()?;
    temp.persist(path).with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod profile;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::app_config::PathEntry;
    use crate::config::load::load_profile_config;

    #[test]
    fn saves_leave_unrelated_temporary_files_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let other = path.with_extension("tmp");
        std::fs::write(&other, "another writer").unwrap();
        save_app_config(&path, &AppConfig::default()).unwrap();
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "another writer");
    }

    #[test]
    fn snapshots_share_successful_saves_but_reject_external_profile_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.toml");
        save_profile_config(&path, &ProfileConfig::new_default("one", "First", 1)).unwrap();
        let mut profile = load_profile_config(&path).unwrap();
        profile.display_name = "Second".into();
        save_profile_config(&path, &profile.clone()).unwrap();
        profile.display_name = "Third".into();
        save_profile_config(&path, &profile).unwrap();
        let mut other = load_profile_config(&path).unwrap();
        other.display_name = "External".into();
        save_profile_config(&path, &other).unwrap();
        assert!(save_profile_config(&path, &profile).is_err());
        assert_eq!(load_profile_config(&path).unwrap().display_name, "External");
    }

    #[test]
    fn gamecontroller_runtime_assignment_is_not_persisted_or_confused_with_gilrs() {
        let mut config = AppConfig::default();
        config.input.gamepad_slot_device_ids =
            [Some("gc-session:123:456:1".into()), Some("gilrs:1".into())];
        let text = serialize_app_config(&config).unwrap();
        let saved: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(saved.input.gamepad_slot_device_ids, [None, Some("gilrs:1".into())]);
        assert!(config.input.gamepad_slot_device_ids[0].is_some());
        config.input.gamepad_slot_device_ids = [Some("gc-session:123:456:1".into()), None];
        let saved: AppConfig = toml::from_str(&serialize_app_config(&config).unwrap()).unwrap();
        assert_eq!(saved.input.gamepad_slot_device_ids, [None, None]);
    }

    #[test]
    fn serialize_app_config_normalizes_and_deduplicates_song_roots() {
        let mut config = AppConfig::default();
        config.songs.roots = vec![
            PathEntry {
                disable_ir: false,
                path: "//?/G:/BMS".to_string(),
                enabled: true,
                recursive: true,
            },
            PathEntry {
                disable_ir: false,
                path: "G:/BMS".to_string(),
                enabled: false,
                recursive: false,
            },
        ];

        let text = serialize_app_config(&config).unwrap();
        let saved: AppConfig = toml::from_str(&text).unwrap();

        assert_eq!(saved.songs.roots.len(), 1);
        assert_eq!(saved.songs.roots[0].path, "G:/BMS");
        assert!(saved.songs.roots[0].enabled);
        assert!(saved.songs.roots[0].recursive);
    }
}
