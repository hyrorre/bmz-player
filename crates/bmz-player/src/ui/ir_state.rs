/// プロファイル設定パネルの IR ログインフォーム状態。
///
/// ログインはネットワーク I/O なので tokio タスクで実行し、
/// 結果は channel 経由で次フレーム以降に反映する。
#[derive(Default)]
pub(super) struct IrLoginUiState {
    provider_forms: Vec<IrLoginForm>,
    pub(super) pending_logout: Option<(usize, IrProviderUiTarget)>,
    pub(super) busy: bool,
    pub(super) busy_form_index: Option<usize>,
    pub(super) busy_target: Option<IrProviderUiTarget>,
    pub(super) message: Option<IrProviderUiMessage>,
    pub(super) receiver: Option<std::sync::mpsc::Receiver<Result<IrLoginOutcome, String>>>,
}

#[derive(Default)]
pub(super) struct IrLoginForm {
    pub(super) api_key: String,
    pub(super) email: String,
    pub(super) password: String,
    credential_status: Option<IrCredentialStatus>,
}

struct IrCredentialStatus {
    provider_key: String,
    base_url: String,
    store: IrCredentialStoreConfig,
    signed_in: bool,
}

/// `profiles/` のディレクトリ走査と `profile.toml` 読み込みを毎フレーム
/// 繰り返さないための UI 用キャッシュ。
#[derive(Default)]
pub(in crate::ui) struct ProfileSummariesCache {
    profiles_dir: Option<PathBuf>,
    result: Option<Result<Vec<crate::storage::profile::ProfileSummary>, String>>,
    #[cfg(test)]
    load_count: usize,
}

impl ProfileSummariesCache {
    pub(in crate::ui) fn get_or_load(
        &mut self,
        app_paths: &AppPaths,
    ) -> Result<&[crate::storage::profile::ProfileSummary], &str> {
        if self.profiles_dir.as_deref() != Some(app_paths.profiles_dir.as_path())
            || self.result.is_none()
        {
            self.profiles_dir = Some(app_paths.profiles_dir.clone());
            self.result = Some(
                profile_cmd::profile_summaries(app_paths).map_err(|error| format!("{error:#}")),
            );
            #[cfg(test)]
            {
                self.load_count += 1;
            }
        }
        match self.result.as_ref().expect("profile summaries cached") {
            Ok(profiles) => Ok(profiles.as_slice()),
            Err(error) => Err(error.as_str()),
        }
    }

    pub(in crate::ui) fn invalidate(&mut self) {
        self.result = None;
    }

    #[cfg(test)]
    pub(in crate::ui) fn load_count(&self) -> usize {
        self.load_count
    }
}

#[derive(Default)]
pub(super) struct ProfileManagerUiState {
    pub(super) selected_id: String,
    pub(super) available: bool,
    pub(super) busy: bool,
    pub(super) create_id: String,
    pub(super) create_display_name: String,
    pub(super) create_activate: bool,
    pub(super) copy_source_id: String,
    pub(super) copy_target_id: String,
    pub(super) copy_display_name: String,
    pub(super) copy_activate: bool,
    pub(super) message: String,
    pub(super) error: String,
    pub(in crate::ui) summaries: ProfileSummariesCache,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct IrProviderUiTarget {
    pub(super) provider: String,
    pub(super) base_url: String,
}

impl IrProviderUiTarget {
    pub(super) fn new(provider: String, base_url: String) -> Self {
        Self { provider, base_url }
    }

    pub(super) fn matches(&self, provider: &str, base_url: &str) -> bool {
        self.provider == provider && self.base_url == base_url
    }
}

#[derive(Debug, Clone)]
pub(super) struct IrProviderUiMessage {
    pub(super) provider_index: Option<usize>,
    pub(super) target: IrProviderUiTarget,
    pub(super) ok: bool,
    pub(super) text: String,
}

impl IrProviderUiMessage {
    pub(super) fn matches(&self, index: usize, provider: &str, base_url: &str) -> bool {
        self.provider_index == Some(index) && self.target.matches(provider, base_url)
    }
}

/// ログインタスクから UI スレッドへ返す結果。
pub(super) struct IrLoginOutcome {
    target: IrProviderUiTarget,
    profile_root: PathBuf,
    credentials: IrStoredCredentials,
}

/// プロファイル設定パネルの IR device key 操作状態。
#[derive(Default)]
pub(super) struct IrDeviceKeyUiState {
    pub(super) busy_provider: Option<String>,
    pub(super) busy_provider_index: Option<usize>,
    pub(super) busy_target: Option<IrProviderUiTarget>,
    pub(super) message: Option<IrProviderUiMessage>,
    pub(super) receiver: Option<std::sync::mpsc::Receiver<Result<IrDeviceKeyOutcome, String>>>,
}

pub(super) struct IrDeviceKeyOutcome {
    pub(super) provider: String,
    pub(super) base_url: String,
    pub(super) public_key: String,
    pub(super) key_id: String,
}

impl IrDeviceKeyUiState {
    pub(super) fn is_busy_for(
        &self,
        index: usize,
        provider_key: Option<&str>,
        provider: &str,
        base_url: &str,
    ) -> bool {
        self.busy_provider_index == Some(index)
            && self
                .busy_provider
                .as_deref()
                .is_some_and(|busy_provider| Some(busy_provider) == provider_key)
            && self.busy_target.as_ref().is_some_and(|target| target.matches(provider, base_url))
    }

    pub(super) fn poll(&mut self, text: Localizer) {
        let Some(receiver) = &self.receiver else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(error @ std::sync::mpsc::TryRecvError::Disconnected) => {
                self.receiver = None;
                self.busy_provider = None;
                let provider_index = self.busy_provider_index.take();
                self.message = self.busy_target.take().and_then(|target| {
                    provider_index.map(|provider_index| IrProviderUiMessage {
                        provider_index: Some(provider_index),
                        target,
                        ok: false,
                        text: error.to_string(),
                    })
                });
                return;
            }
        };
        self.receiver = None;
        let target = self.busy_target.take();
        self.busy_provider = None;
        let provider_index = self.busy_provider_index.take();
        self.message = match result {
            Ok(outcome) => provider_index.map(|provider_index| IrProviderUiMessage {
                provider_index: Some(provider_index),
                target: IrProviderUiTarget::new(outcome.provider.clone(), outcome.base_url),
                ok: true,
                text: tr!(
                    text,
                    "profile-ir-device-key-rotated",
                    "provider" => outcome.provider,
                    "public_key" => short_public_key(&outcome.public_key),
                    "key_id" => outcome.key_id,
                ),
            }),
            Err(error) => target.and_then(|target| {
                provider_index.map(|provider_index| IrProviderUiMessage {
                    provider_index: Some(provider_index),
                    target,
                    ok: false,
                    text: error,
                })
            }),
        };
    }

    pub(super) fn start_rotate(
        &mut self,
        provider_index: usize,
        profile_root: std::path::PathBuf,
        provider: String,
        provider_key: String,
        base_url: String,
    ) {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.receiver = Some(receiver);
        self.busy_provider = Some(provider_key.clone());
        self.busy_provider_index = Some(provider_index);
        self.busy_target = Some(IrProviderUiTarget::new(provider.clone(), base_url.clone()));
        self.message = None;
        tokio::spawn(async move {
            let outcome = async {
                anyhow::ensure!(
                    !crate::ir::bokutachi::is_provider(&provider)
                        && !crate::ir::bokutachi::is_provider(&provider_key),
                    "{}",
                    crate::ir::bokutachi::unsupported()
                );
                let credentials = crate::ir::sync::ensure_fresh_credentials(
                    &profile_root,
                    &provider_key,
                    &base_url,
                    now_unix_seconds(),
                )
                .await?;
                let client = crate::ir::bmz_official::BmzOfficialIrClient::new(
                    &base_url,
                    credentials.access_token,
                )?;
                let key = crate::ir::device_key::rotate_registered_device_key(
                    &profile_root,
                    &provider_key,
                    &client,
                )
                .await?;
                anyhow::Ok(IrDeviceKeyOutcome {
                    provider,
                    base_url,
                    public_key: key.public_key,
                    key_id: key.key_id.unwrap_or_default(),
                })
            }
            .await
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(outcome);
        });
    }

    pub(super) fn remove_provider(&mut self, index: usize) {
        self.busy_provider_index = shifted_index_after_removal(self.busy_provider_index, index);
        self.message = self.message.take().and_then(|mut message| {
            message.provider_index = shifted_index_after_removal(message.provider_index, index);
            message.provider_index.map(|_| message)
        });
    }
}

impl EguiLayer {
    pub(crate) fn finish_ir_auth(
        &mut self,
        profile: &mut ProfileConfig,
        paths: &ProfilePaths,
        flush: impl FnOnce(),
    ) -> bool {
        let text = Localizer::new(profile.ui.locale());
        self.ir_login.poll(profile, paths, text, flush)
    }
}

impl IrLoginUiState {
    pub(super) fn is_signed_in(
        &mut self,
        index: usize,
        profile_root: &Path,
        provider_key: &str,
        base_url: &str,
        store: IrCredentialStoreConfig,
    ) -> bool {
        let form = self.provider_form_mut(index);
        if let Some(status) = &form.credential_status
            && status.provider_key == provider_key
            && status.base_url == base_url
            && status.store == store
        {
            return status.signed_in;
        }
        let signed_in = match load_credentials(profile_root, provider_key, base_url) {
            Ok(credentials) => credentials.is_some(),
            Err(error) => {
                tracing::warn!(%error, "failed to check IR sign-in status");
                false
            }
        };
        form.credential_status = Some(IrCredentialStatus {
            provider_key: provider_key.to_owned(),
            base_url: base_url.to_owned(),
            store,
            signed_in,
        });
        signed_in
    }

    pub(super) fn invalidate_credential_status(&mut self) {
        for form in &mut self.provider_forms {
            form.credential_status = None;
        }
    }

    pub(super) fn provider_form_mut(&mut self, index: usize) -> &mut IrLoginForm {
        if self.provider_forms.len() <= index {
            self.provider_forms.resize_with(index + 1, IrLoginForm::default);
        }
        &mut self.provider_forms[index]
    }

    pub(super) fn remove_provider_form(&mut self, index: usize) {
        if index < self.provider_forms.len() {
            self.provider_forms.remove(index);
        }
        self.busy_form_index = self.busy_form_index.and_then(|busy_index| {
            if busy_index == index {
                None
            } else if busy_index > index {
                Some(busy_index - 1)
            } else {
                Some(busy_index)
            }
        });
        self.message = self.message.take().and_then(|mut message| {
            message.provider_index = shifted_index_after_removal(message.provider_index, index);
            message.provider_index.map(|_| message)
        });
    }

    fn finish_logout(
        &mut self,
        profile: &mut ProfileConfig,
        paths: &ProfilePaths,
        index: usize,
        target: IrProviderUiTarget,
        text: Localizer,
        flush: impl FnOnce(),
    ) -> bool {
        let Some(previous) = profile
            .ir
            .providers
            .get(index)
            .filter(|entry| target.matches(&entry.provider, &entry.base_url))
        else {
            return false;
        };
        let mut next = profile.clone();
        let entry = &mut next.ir.providers[index];
        entry.enabled = false;
        entry.provider_key.clear();
        entry.account_id.clear();
        entry.account_display_name.clear();
        entry.last_login_at = None;
        if crate::ir::provider_key::configured_provider_key(previous)
            .is_some_and(|key| next.ir.primary_provider == key)
        {
            next.ir.primary_provider.clear();
            sync_ir_provider_roles(&mut next.ir);
        }
        flush();
        let result = commit_logout(paths, &next, previous);
        let ok = result.is_ok();
        let message = match result {
            Ok(_) => {
                *profile = next;
                self.invalidate_credential_status();
                tr!(text, "profile-ir-logout-success")
            }
            Err(error) => format!("{error:#}"),
        };
        self.message =
            Some(IrProviderUiMessage { provider_index: Some(index), target, ok, text: message });
        ok
    }

    /// 先にキューに入った設定保存が認証後の状態を上書きしないよう、
    /// 認証の変更を確定するときだけ書き込み完了を待つ。
    pub(super) fn poll(
        &mut self,
        profile: &mut ProfileConfig,
        paths: &ProfilePaths,
        text: Localizer,
        flush: impl FnOnce(),
    ) -> bool {
        if let Some((index, target)) = self.pending_logout.take() {
            return self.finish_logout(profile, paths, index, target, text, flush);
        }
        let Some(receiver) = &self.receiver else {
            return false;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(error @ std::sync::mpsc::TryRecvError::Disconnected) => Err(error.to_string()),
        };
        self.receiver = None;
        self.busy = false;
        let form_index = self.busy_form_index.take();
        let target = self.busy_target.take();
        let result = result.and_then(|outcome| {
            let Some(index) = form_index.filter(|&index| {
                outcome.profile_root == paths.root_dir
                    && profile.ir.providers.get(index).is_some_and(|entry| {
                        outcome.target.matches(&entry.provider, &entry.base_url)
                    })
            }) else {
                return Err("IR provider settings changed during login".into());
            };
            validate_login_origin(
                &profile.ir,
                Some(index),
                &outcome.credentials.provider,
                &outcome.credentials.origin,
            )
            .map_err(|error| format!("{error:#}"))?;
            let credentials = &outcome.credentials;
            let mut next = profile.clone();
            let entry = &mut next.ir.providers[index];
            let was_primary = entry.role == IrProviderRoleConfig::Primary
                && next.ir.primary_provider == entry.provider_key;
            entry.enabled = true;
            entry.provider_key = credentials.provider.clone();
            entry.account_id = credentials.account_id.clone();
            entry.account_display_name = credentials.display_name.clone();
            entry.last_login_at = Some(now_unix_seconds());
            if !crate::ir::bokutachi::is_config(entry)
                && (next.ir.primary_provider.is_empty() || was_primary)
            {
                next.ir.primary_provider = credentials.provider.clone();
                entry.role = IrProviderRoleConfig::Primary;
            }
            sync_ir_provider_roles(&mut next.ir);
            flush();
            commit_login(paths, &next, credentials).map_err(|error| format!("{error:#}"))?;
            *profile = next;
            Ok((index, outcome))
        });
        match result {
            Ok((index, outcome)) => {
                self.invalidate_credential_status();
                if let Some(form) = self.provider_forms.get_mut(index) {
                    form.password.clear();
                }
                self.message = Some(IrProviderUiMessage {
                    provider_index: Some(index),
                    target: outcome.target,
                    ok: true,
                    text: tr!(
                        text,
                        "profile-ir-login-success",
                        "display_name" => outcome.credentials.display_name,
                    ),
                });
                true
            }
            Err(error) => {
                self.message = target.and_then(|target| {
                    form_index.map(|form_index| IrProviderUiMessage {
                        provider_index: Some(form_index),
                        target,
                        ok: false,
                        text: error,
                    })
                });
                false
            }
        }
    }

    /// ログインタスクを起動する。
    pub(super) fn start_login(
        &mut self,
        form_index: usize,
        profile_root: std::path::PathBuf,
        provider: String,
        base_url: String,
    ) {
        let Some(form) = self.provider_forms.get(form_index) else {
            return;
        };
        let email = form.email.clone();
        let password = form.password.clone();
        let api_key = form.api_key.clone();
        self.provider_forms[form_index].api_key.clear();
        let (sender, receiver) = std::sync::mpsc::channel();
        self.receiver = Some(receiver);
        self.busy = true;
        self.busy_form_index = Some(form_index);
        self.busy_target = Some(IrProviderUiTarget::new(provider.clone(), base_url.clone()));
        self.message = None;
        tokio::spawn(async move {
            let outcome = async {
                let origin = credential_origin(&base_url)?;
                let tokens = if crate::ir::bokutachi::is_provider(&provider) {
                    crate::ir::bokutachi::BokutachiClient::new(&base_url)?
                        .validate_key(&api_key)
                        .await?
                } else if crate::ir::bms_ir::is_bms_ir_provider(&provider) {
                    crate::ir::bms_ir::BmsIrClient::new(&base_url)?.login(&email, &password).await?
                } else if crate::ir::rian_ir::is_rian_ir_provider(&provider) {
                    crate::ir::rian_ir::RianIrClient::new(&base_url)?
                        .login(&email, &password)
                        .await?
                } else {
                    crate::ir::bmz_official::BmzOfficialIrClient::anonymous(&base_url)?
                        .login(&email, &password)
                        .await?
                };
                anyhow::Ok(IrLoginOutcome {
                    target: IrProviderUiTarget::new(provider, base_url),
                    profile_root,
                    credentials: IrStoredCredentials {
                        provider: tokens.provider_key,
                        origin,
                        account_id: tokens.player.id,
                        display_name: tokens.player.display_name.unwrap_or(email),
                        access_token: tokens.access_token,
                        refresh_token: tokens.refresh_token,
                        expires_at: tokens.expires_at,
                    },
                })
            }
            .await
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(outcome);
        });
    }
}

fn shifted_index_after_removal(current: Option<usize>, removed: usize) -> Option<usize> {
    current.and_then(|current| {
        if current == removed {
            None
        } else if current > removed {
            Some(current - 1)
        } else {
            Some(current)
        }
    })
}

pub(super) fn now_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn short_public_key(public_key: &str) -> String {
    if public_key.len() <= 16 {
        return public_key.to_string();
    }
    format!("{}…{}", &public_key[..8], &public_key[public_key.len() - 8..])
}
use super::*;
use std::path::{Path, PathBuf};

use crate::config::profile_config::IrCredentialStoreConfig;
use crate::ir::credentials::{
    IrStoredCredentials, commit_login, commit_logout, credential_origin, load_credentials,
    validate_login_origin,
};
use crate::paths::ProfilePaths;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bootstrap::profile_tests::ProfileTestDir;
    use crate::config::load::load_profile_config;

    fn completed_login(paths: &ProfilePaths, account: &str) -> IrLoginUiState {
        let entry = IrProviderConfig::bmz_ir();
        let target = IrProviderUiTarget::new(entry.provider, entry.base_url);
        let (sender, receiver) = std::sync::mpsc::channel();
        let outcome = IrLoginOutcome {
            profile_root: paths.root_dir.clone(),
            target: target.clone(),
            credentials: IrStoredCredentials {
                provider: "bmz".into(),
                origin: credential_origin(&target.base_url).unwrap(),
                account_id: account.into(),
                display_name: account.into(),
                access_token: "test".into(),
                refresh_token: "refresh".into(),
                expires_at: None,
            },
        };
        sender.send(Ok(outcome)).unwrap();
        IrLoginUiState {
            busy: true,
            busy_form_index: Some(0),
            busy_target: Some(target),
            receiver: Some(receiver),
            ..Default::default()
        }
    }

    #[test]
    fn auth_waits_for_queued_saves_and_only_updates_the_ui_after_commit() {
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let paths = &boot.profile_paths;
        let profile = &mut boot.profile_config;
        let text = Localizer::new(profile.ui.locale());
        let mut state = completed_login(paths, "first");
        let target = state.busy_target.clone().unwrap();
        let mut queued = profile.clone();
        queued.updated_at += 1;
        let mut flushed = false;
        assert!(state.poll(profile, paths, text, || {
            crate::config::save::save_profile_config(&paths.profile_toml, &queued).unwrap();
            flushed = true;
        }));
        assert!(flushed);
        assert_eq!(profile.ir.primary_provider, "bmz");
        assert_eq!(profile.ir.providers[0].account_id, "first");
        assert_eq!(load_profile_config(&paths.profile_toml).unwrap().ir, profile.ir);
        state.pending_logout = Some((0, target.clone()));
        assert!(state.poll(profile, paths, text, || {}));
        assert!(profile.ir.primary_provider.is_empty());
        assert!(!profile.ir.providers[0].enabled);
        assert!(profile.ir.providers[0].account_id.is_empty());
        assert!(load_credentials(&paths.root_dir, "bmz", &target.base_url).unwrap().is_none());
        assert_eq!(load_profile_config(&paths.profile_toml).unwrap().ir, profile.ir);
    }

    #[test]
    fn stale_settings_cannot_replace_or_remove_a_later_login() {
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let paths = &boot.profile_paths;
        let profile = &mut boot.profile_config;
        let text = Localizer::new(profile.ui.locale());
        assert!(completed_login(paths, "first").poll(profile, paths, text, || {}));
        let mut stale = load_profile_config(&paths.profile_toml).unwrap();
        assert!(completed_login(paths, "winner").poll(profile, paths, text, || {}));
        let mut state = completed_login(paths, "late");
        let target = state.busy_target.clone().unwrap();
        assert!(!state.poll(&mut stale, paths, text, || {}));
        assert!(!state.message.take().unwrap().ok);
        state.pending_logout = Some((0, target.clone()));
        assert!(!state.poll(&mut stale, paths, text, || {}));
        assert!(!state.message.take().unwrap().ok);
        assert_eq!(stale.ir.providers[0].account_id, "first");
        let saved = load_credentials(&paths.root_dir, "bmz", &target.base_url).unwrap().unwrap();
        assert_eq!(saved.account_id, "winner");
        assert_eq!(load_profile_config(&paths.profile_toml).unwrap().ir, profile.ir);
    }
}
