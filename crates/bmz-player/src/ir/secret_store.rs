//! IR の秘密情報 (refresh token / device key) の保存先抽象。
//!
//! docs/ir.md §2 の方針に従い、OS credential store
//! (macOS Keychain / Windows Credential Manager / Linux Secret Service) を
//! サポートする。開発時は再ビルドのたびに Keychain の許可ダイアログが出て
//! 煩わしいため、既定はプロファイル配下のファイル保存 (`File`) とし、
//! `profile.toml` の `[ir] credential_store = "Os"` で OS ストアへ切り替える。
//!
//! `Os` 選択時、既存のファイル保存があれば初回アクセスで OS ストアへ移行し、
//! 元ファイルを削除する。OS ストアが使えない環境ではファイルへフォールバック
//! する (警告ログつき)。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use anyhow::{Context, Result, ensure};

use crate::config::profile_config::IrCredentialStoreConfig;

/// Server-supplied keys become filenames on every supported OS. Validate at
/// the store boundary, including reads/deletes of keys from older profiles.
fn validate_provider_key(provider: &str) -> Result<()> {
    ensure!(
        !provider.is_empty()
            && provider.len() <= 64
            && provider
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "IR provider key must contain 1-64 ASCII letters, digits, hyphens or underscores"
    );
    let upper = provider.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|suffix| matches!(suffix.as_bytes(), [b'1'..=b'9']));
    ensure!(!reserved, "IR provider key is a reserved Windows device name");
    Ok(())
}

/// profile rootごとの保存先。切り替え前の通信も自身のrootに対応する方式を使う。
/// 「現在のprofile」のグローバル値を参照すると、遅れて完了した通信が別profileの
/// 方式でtokenを保存してしまうため、credentials/device keyと同じrootで解決する。
static STORE_MODES: OnceLock<RwLock<HashMap<PathBuf, IrCredentialStoreConfig>>> = OnceLock::new();

fn store_key(profile_root: &Path) -> PathBuf {
    std::fs::canonicalize(profile_root).unwrap_or_else(|_| profile_root.to_path_buf())
}

pub fn set_store_mode(profile_root: &Path, mode: IrCredentialStoreConfig) {
    STORE_MODES
        .get_or_init(Default::default)
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(store_key(profile_root), mode);
}

pub fn store_mode(profile_root: &Path) -> IrCredentialStoreConfig {
    STORE_MODES
        .get_or_init(Default::default)
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&store_key(profile_root))
        .copied()
        .unwrap_or_default()
}

/// keyring の service 名。`kind` は "ir" (token) / "ir-device-key"。
fn keyring_service(kind: &str, provider: &str) -> String {
    format!("bmz.{kind}.{provider}")
}

/// keyring の user 名。同一マシン上の複数プロファイルが衝突しないよう
/// プロファイルディレクトリの絶対パスを使う。
fn keyring_user(profile_root: &Path) -> String {
    std::fs::canonicalize(profile_root)
        .unwrap_or_else(|_| profile_root.to_path_buf())
        .display()
        .to_string()
}

fn keyring_entry(kind: &str, provider: &str, profile_root: &Path) -> Result<keyring::Entry> {
    keyring::Entry::new(&keyring_service(kind, provider), &keyring_user(profile_root))
        .context("failed to open OS credential store entry")
}

/// 秘密情報 1 件分のストア。`kind` ごと (token / device key) に分ける。
pub struct SecretSlot<'a> {
    kind: &'static str,
    provider: &'a str,
    profile_root: &'a Path,
    file_path: PathBuf,
    store: IrCredentialStoreConfig,
}

impl<'a> SecretSlot<'a> {
    pub fn new(
        kind: &'static str,
        provider: &'a str,
        profile_root: &'a Path,
        file_path: PathBuf,
        store: IrCredentialStoreConfig,
    ) -> Self {
        Self { kind, provider, profile_root, file_path, store }
    }

    /// 保存済みの JSON 文字列を読む。`Os` 設定ならファイルからの移行も行う。
    pub fn load(&self) -> Result<Option<String>> {
        self.load_if(|raw| Ok(Some(raw.to_owned())))
    }

    pub(super) fn load_if<T>(
        &self,
        select: impl Fn(&str) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        validate_provider_key(self.provider)?;
        let from_file = || match self.load_file()? {
            Some(secret) => select(&secret),
            None => Ok(None),
        };
        match self.store {
            IrCredentialStoreConfig::File => from_file(),
            IrCredentialStoreConfig::Os => match self.read_os() {
                Ok(Some((_, secret))) => select(&secret),
                Ok(None) => {
                    // ファイル保存からの移行: 読めたら OS ストアへ書いて
                    // 元ファイルを消す。
                    let Some(secret) = self.load_file()? else {
                        return Ok(None);
                    };
                    let Some(value) = select(&secret)? else {
                        return Ok(None);
                    };
                    if self.save_os(&secret).is_ok() {
                        let _ = std::fs::remove_file(&self.file_path);
                        tracing::info!(
                            kind = self.kind,
                            provider = self.provider,
                            "migrated IR secret from file to OS credential store"
                        );
                    }
                    Ok(Some(value))
                }
                Err(error) => {
                    tracing::warn!(%error, "OS credential store unavailable; falling back to file");
                    from_file()
                }
            },
        }
    }

    pub fn save(&self, secret: &str) -> Result<()> {
        validate_provider_key(self.provider)?;
        match self.store {
            IrCredentialStoreConfig::File => self.save_file(secret),
            IrCredentialStoreConfig::Os => self.save_os(secret).or_else(|error| {
                tracing::warn!(%error, "OS credential store unavailable; falling back to file");
                self.save_file(secret)
            }),
        }
    }

    /// 削除する。`Os` 設定時は OS ストアとファイルの両方を消す
    /// (設定切替後の取り残しを防ぐ)。`File` 設定時は OS ストアに触れない
    /// (不要な Keychain アクセスを避ける)。
    pub fn delete(&self) -> Result<bool> {
        validate_provider_key(self.provider)?;
        let mut removed = false;
        if self.store == IrCredentialStoreConfig::Os
            && let Ok(entry) = keyring_entry(self.kind, self.provider, self.profile_root)
        {
            match entry.delete_credential() {
                Ok(()) => removed = true,
                Err(keyring::Error::NoEntry) => {}
                Err(error) => {
                    tracing::warn!(%error, "failed to delete secret from OS credential store");
                }
            }
        }
        if self.file_path.exists() {
            std::fs::remove_file(&self.file_path)?;
            removed = true;
        }
        Ok(removed)
    }

    /// Check both copies before removing either. Unlike load_if, logging out
    /// must not migrate a fallback secret into the OS store just to delete it.
    pub(super) fn take_if<T>(
        &self,
        select: impl Fn(&str) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        validate_provider_key(self.provider)?;
        let os = match self.store {
            IrCredentialStoreConfig::File => Ok(None),
            IrCredentialStoreConfig::Os => self.read_os(),
        };
        self.remove_selected(os, select)
    }

    fn remove_selected<T>(
        &self,
        os: Result<Option<(keyring::Entry, String)>>,
        select: impl Fn(&str) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        let fallback = match self.load_file()? {
            Some(secret) => select(&secret)?.map(|value| (secret, value)),
            None => None,
        };
        let os = match os {
            Ok(Some((entry, secret))) => select(&secret)?.map(|value| (entry, value)),
            Ok(None) => None,
            Err(error) if fallback.is_some() => {
                tracing::warn!(%error, "OS credential store unavailable; removing the fallback file");
                None
            }
            Err(error) => return Err(error),
        };
        if fallback.is_some() {
            std::fs::remove_file(&self.file_path)?;
        }
        if let Some((entry, value)) = os {
            if let Err(error) = entry.delete_credential() {
                if let Some((secret, _)) = fallback {
                    self.save_file(&secret).with_context(|| {
                        format!("could not restore the fallback after OS deletion failed: {error}")
                    })?;
                }
                return Err(error).context("failed to delete secret from OS credential store");
            }
            return Ok(Some(value));
        }
        Ok(fallback.map(|(_, value)| value))
    }

    fn read_os(&self) -> Result<Option<(keyring::Entry, String)>> {
        let entry = keyring_entry(self.kind, self.provider, self.profile_root)?;
        match entry.get_password() {
            Ok(secret) => Ok(Some((entry, secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error).context("OS credential store read"),
        }
    }

    fn load_file(&self) -> Result<Option<String>> {
        match std::fs::read_to_string(&self.file_path) {
            Ok(raw) => Ok(Some(raw)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error)
                .with_context(|| format!("failed to read IR secret: {}", self.file_path.display())),
        }
    }

    fn save_file(&self, secret: &str) -> Result<()> {
        use std::io::Write;

        let parent = self.file_path.parent().context("missing secret directory")?;
        std::fs::create_dir_all(parent)?;
        // A failed write must not truncate the previous login.
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            temp.as_file().set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        temp.write_all(secret.as_bytes())?;
        temp.as_file().sync_all()?;
        crate::atomic_file::persist(temp, &self.file_path).with_context(|| {
            format!("failed to replace IR secret: {}", self.file_path.display())
        })?;
        Ok(())
    }

    fn save_os(&self, secret: &str) -> Result<()> {
        keyring_entry(self.kind, self.provider, self.profile_root)?
            .set_password(secret)
            .context("failed to write secret to OS credential store")
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn locked_secret_survives_failed_replacement_without_leaving_a_temp_file() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.json");
        let slot =
            SecretSlot::new("ir", "test", root.path(), path.clone(), IrCredentialStoreConfig::File);
        slot.save("old").unwrap();
        let reader =
            std::fs::File::options().read(true).share_mode(FILE_SHARE_READ).open(&path).unwrap();
        assert!(slot.save("new").is_err());
        assert_eq!(slot.load().unwrap().as_deref(), Some("old"));
        assert_eq!(root.path().read_dir().unwrap().count(), 1);
        drop(reader);
        slot.save("new").unwrap();
        assert_eq!(slot.load().unwrap().as_deref(), Some("new"));
    }

    #[test]
    fn logout_distinguishes_an_unavailable_store_from_an_empty_one() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.json");
        let slot =
            SecretSlot::new("ir", "test", root.path(), path.clone(), IrCredentialStoreConfig::Os);
        let unavailable = || Err(anyhow::anyhow!("store unavailable"));
        let select = |raw: &str| Ok((raw == "matching").then_some(()));
        assert!(slot.remove_selected(Ok(None), select).unwrap().is_none());
        assert!(slot.remove_selected(unavailable(), select).is_err());
        slot.save_file("other").unwrap();
        assert!(slot.remove_selected(unavailable(), select).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "other");
        slot.save_file("matching").unwrap();
        assert!(slot.remove_selected(unavailable(), select).unwrap().is_some());
        assert!(!path.exists());
    }

    #[test]
    fn failed_os_deletion_restores_the_matching_fallback() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.json");
        let slot =
            SecretSlot::new("ir", "test", root.path(), path.clone(), IrCredentialStoreConfig::Os);
        slot.save_file("original file").unwrap();
        let mock = keyring::mock::MockCredential::default();
        mock.set_error(keyring::Error::Invalid("test".into(), "delete failed".into()));
        let entry = keyring::Entry::new_with_credential(Box::new(mock));
        let os = Ok(Some((entry, "active".into())));
        assert!(slot.remove_selected(os, |_| Ok(Some(()))).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "original file");
    }

    #[test]
    fn provider_keys_are_portable_filename_components() {
        for provider in ["bmz", "bmz-dev", "rian-ir", "bms-ir", "custom_123", "com10"] {
            validate_provider_key(provider).unwrap();
        }
        validate_provider_key(&"a".repeat(64)).unwrap();
        assert!(validate_provider_key(&"a".repeat(65)).is_err());
        for provider in ["a.", " a", "a b", "cOn", "a/b", "a\\b", ".."] {
            assert!(validate_provider_key(provider).is_err());
        }
    }

    #[test]
    fn invalid_keys_are_rejected_before_file_or_os_store_access_for_both_secret_kinds() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        std::fs::create_dir_all(&data.paths.profiles_dir).unwrap();
        let victim = data.paths.profiles_dir.join("victim.json");
        std::fs::write(&victim, "unchanged").unwrap();
        for kind in ["ir", "ir-device-key"] {
            for mode in [IrCredentialStoreConfig::File, IrCredentialStoreConfig::Os] {
                let slot = SecretSlot::new(
                    kind,
                    "../../victim",
                    &data.paths.profiles_dir,
                    victim.clone(),
                    mode,
                );
                assert!(slot.load().is_err());
                assert!(slot.save("replaced").is_err());
                assert!(slot.delete().is_err());
                assert_eq!(std::fs::read_to_string(&victim).unwrap(), "unchanged");
            }
        }
    }

    #[test]
    fn credential_storage_is_scoped_to_profile_even_after_switching() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let a = data.paths.profiles_dir.join("a");
        let b = data.paths.profiles_dir.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        set_store_mode(&a, IrCredentialStoreConfig::File);
        set_store_mode(&b, IrCredentialStoreConfig::Os);
        assert_eq!(store_mode(&a), IrCredentialStoreConfig::File);
        assert_eq!(store_mode(&b), IrCredentialStoreConfig::Os);
        assert_eq!(store_mode(&a.join("../b")), IrCredentialStoreConfig::Os);
        set_store_mode(&b, IrCredentialStoreConfig::File);
        assert_eq!(store_mode(&a), IrCredentialStoreConfig::File);
        assert_eq!(store_mode(&b), IrCredentialStoreConfig::File);
    }
}
