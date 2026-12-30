use super::*;

impl EguiLayer {
    pub(crate) fn profile_operations_busy(&self) -> bool {
        self.ir_login.busy || self.ir_device_key.receiver.is_some() || self.course_editor_visible()
    }

    pub(crate) fn set_profile_change_available(&mut self, available: bool) {
        self.profile_manager.available = available && !self.profile_operations_busy();
    }

    /// The active profile cannot be changed; creating and copying still work.
    pub(crate) fn set_profile_switch_locked(&mut self, locked: bool) {
        self.profile_manager.switch_locked = locked;
    }

    pub(crate) fn profile_change_started(&mut self) {
        self.profile_manager.busy = true;
        self.profile_manager.error.clear();
        self.profile_manager.message.clear();
        self.cancel_key_config_listening();
        self.offset_check.close();
    }

    pub(crate) fn reset_for_profile(&mut self, profile: &ProfileConfig) {
        self.ir_login = IrLoginUiState::default();
        self.ir_device_key = IrDeviceKeyUiState::default();
        self.ir_manual.reset();
        self.key_config = EguiKeyConfigUiState::default();
        self.offset_check.close();
        self.skin_ui_path_cache = SkinUiPathCache::default();
        self.profile_manager.selected_id = profile.id.clone();
        self.profile_manager.copy_source_id = profile.id.clone();
        self.profile_manager.summaries.invalidate();
        self.settings_diff.clear();
        self.show_fps = profile.ui.show_fps;
        self.library_settings.clear_import_feedback();
        SettingsFeedback::profile_changed(&self.ctx, &profile.id);
    }

    pub(crate) fn profile_change_finished(
        &mut self,
        action: &ProfileManagerAction,
        result: Result<(), String>,
        locale: crate::i18n::AppLocale,
    ) {
        self.profile_manager.busy = false;
        self.profile_manager.summaries.invalidate();
        let text = Localizer::new(locale);
        match result {
            Ok(()) => {
                self.profile_manager.error.clear();
                self.profile_manager.message = match action {
                    ProfileManagerAction::Switch(id) => {
                        tr!(text, "profile-manager-switched", "id" => id.clone())
                    }
                    ProfileManagerAction::Create { id, activate, .. } => {
                        self.profile_manager.create_id.clear();
                        self.profile_manager.create_display_name.clear();
                        if *activate {
                            tr!(text, "profile-manager-switched", "id" => id.clone())
                        } else {
                            tr!(text, "profile-manager-created", "id" => id.clone())
                        }
                    }
                    ProfileManagerAction::Copy { source_id, id, activate, .. } => {
                        self.profile_manager.copy_target_id.clear();
                        self.profile_manager.copy_display_name.clear();
                        if *activate {
                            tr!(text, "profile-manager-switched", "id" => id.clone())
                        } else {
                            tr!(text, "profile-manager-copied", "source_id" => source_id.clone(), "target_id" => id.clone())
                        }
                    }
                };
            }
            Err(error) => {
                self.profile_manager.message.clear();
                self.profile_manager.error = error;
            }
        }
    }

    /// Drawing stopped, so the switch to the action's profile was cancelled. A
    /// profile it created or copied exists anyway and is reported as done.
    pub(crate) fn profile_switch_cancelled(
        &mut self,
        action: &ProfileManagerAction,
        locale: crate::i18n::AppLocale,
    ) {
        let (target, done) = match action {
            ProfileManagerAction::Switch(id) => (id, None),
            ProfileManagerAction::Create { id, display_name, .. } => (
                id,
                Some(ProfileManagerAction::Create {
                    id: id.clone(),
                    display_name: display_name.clone(),
                    activate: false,
                }),
            ),
            ProfileManagerAction::Copy { source_id, id, display_name, .. } => (
                id,
                Some(ProfileManagerAction::Copy {
                    source_id: source_id.clone(),
                    id: id.clone(),
                    display_name: display_name.clone(),
                    activate: false,
                }),
            ),
        };
        match &done {
            Some(done) => self.profile_change_finished(done, Ok(()), locale),
            None => {
                self.profile_manager.busy = false;
                self.profile_manager.message.clear();
                self.profile_manager.summaries.invalidate();
            }
        }
        let text = Localizer::new(locale);
        self.profile_manager.error =
            tr!(text, "profile-manager-switch-cancelled", "id" => target.clone());
    }

    /// The profile manager's busy flag, message and error.
    #[cfg(all(test, target_os = "windows"))]
    pub(crate) fn profile_manager_feedback(&self) -> (bool, &str, &str) {
        let state = &self.profile_manager;
        (state.busy, &state.message, &state.error)
    }
}
