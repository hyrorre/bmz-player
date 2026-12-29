use super::*;
use crate::storage::replay::{ReplayFile, ReplayTomlTooLarge};
use bmz_core::key_mode::SourceKeyMode;

pub(super) struct DroppedReplay {
    pub(super) rx: Receiver<Result<ReplayFile>>,
    pub(super) cancelled: bool,
}

fn replay_error_message(error: &anyhow::Error) -> &'static str {
    use std::io::ErrorKind;
    match error.downcast_ref::<std::io::Error>().map(std::io::Error::kind) {
        Some(ErrorKind::FileTooLarge) => "toast-replay-too-large",
        Some(ErrorKind::NotFound | ErrorKind::PermissionDenied | ErrorKind::IsADirectory) => {
            "toast-replay-open-error"
        }
        _ if error.is::<ReplayTomlTooLarge>() => "toast-replay-too-large",
        _ if error.is::<crate::screens::play_session::UnsupportedSRandomScheme>() => {
            "toast-replay-unsupported"
        }
        _ => "toast-replay-invalid",
    }
}

#[test]
fn external_replay_errors_distinguish_io_corruption_and_size() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("broken.bmzreplay");
    let error_key =
        || replay_error_message(&crate::storage::replay::load_replay(&file).unwrap_err());
    assert_eq!(error_key(), "toast-replay-open-error");
    std::fs::write(&file, [0x1f, 0x8b, 8]).unwrap();
    assert_eq!(error_key(), "toast-replay-invalid");
    let error = crate::storage::replay::decode_replay(b"abc", 2).unwrap_err();
    assert_eq!(replay_error_message(&error), "toast-replay-too-large");
}

#[test]
fn external_replay_reports_unsupported_scheme_on_either_side() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.bmzreplay");
    for second_side in [false, true] {
        let mut file = ReplayFile::new([1; 32], 1, None, ArrangeOption::Normal, None, None, vec![]);
        if second_side {
            file.s_random_scheme_2p = "future".into();
        } else {
            file.s_random_scheme = "future".into();
        }
        crate::storage::replay::save_replay(&path, &file).unwrap();
        let error = crate::storage::replay::load_replay(&path).unwrap_err();
        assert_eq!(replay_error_message(&error), "toast-replay-unsupported");
    }
}

impl WinitApp {
    pub(super) fn reset_selected_replay_slot(&mut self) {
        self.select.selected_replay_slot = normalize_replay_slot(self.display_replay_slots(), None);
    }

    pub(super) fn normalize_selected_replay_slot(&mut self) {
        // A refresh may not include the active Battle bucket. Keep the user's
        // selection until the matching slots are known (display and actions normalize it).
        if let Some(key) = self.selected_replay_key()
            && key.double_option != crate::select_options::DoubleOptionScoreBucket::Off
            && self.select.replay_slot_cache.borrow().as_ref().is_none_or(|c| c.0 != key)
        {
            return;
        }
        let slots = self.display_replay_slots();
        self.select.selected_replay_slot =
            normalize_replay_slot(slots, self.select.selected_replay_slot);
    }

    pub(super) fn selected_replay_slot_for_selected(&self) -> Option<u8> {
        normalize_replay_slot(self.selected_item_replay_slots(), self.select.selected_replay_slot)
    }

    pub(super) fn cycle_selected_replay_slot(&mut self, direction: i32) -> bool {
        let slots = self.selected_item_replay_slots();
        let current = normalize_replay_slot(slots, self.select.selected_replay_slot);
        let next = cycle_replay_slot(slots, current, direction);
        self.select.selected_replay_slot = next;
        if next == current {
            return false;
        }
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        if let Some(slot) = next {
            let mut args = FluentArgs::new();
            args.set("slot", i64::from(slot) + 1);
            self.show_left_overlay_toast(text.format("toast-select-replay-slot", &args));
            self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            tracing::info!(slot, "selected replay slot changed");
            true
        } else {
            self.show_left_overlay_toast(text.text("toast-select-replay-unavailable"));
            false
        }
    }

    pub(super) fn start_selected_replay_slot(&mut self) -> bool {
        let Some(slot) = self.selected_replay_slot_for_selected() else {
            self.show_left_overlay_toast(
                Localizer::new(self.boot.profile_config.ui.locale())
                    .text("toast-select-replay-unavailable"),
            );
            return false;
        };
        self.select.selected_replay_slot = Some(slot);
        self.start_replay_for_selected(slot)
    }

    fn selected_item_replay_slots(&self) -> [bool; 4] {
        match self.select.select_items.get(self.select.selected_index) {
            Some(SelectItem::Chart(_)) => self.selected_chart_replay_slots(),
            Some(item) => replay_slots_for_item(item),
            None => [false; 4],
        }
    }

    pub(super) fn display_replay_slots(&self) -> [bool; 4] {
        let Some(item) = self.select.select_items.get(self.select.selected_index) else {
            return [false; 4];
        };
        let SelectItem::Chart(row) = item else { return replay_slots_for_item(item) };
        let Some(key) = self.selected_replay_key() else { return [false; 4] };
        if let Some((cached, slots)) = *self.select.replay_slot_cache.borrow()
            && cached == key
        {
            return slots;
        }
        if row.score_key(
            self.boot.profile_config.play.ln_mode_policy,
            self.boot.profile_config.score_modes(),
        ) == Some(key)
        {
            row.replay_slots
        } else {
            [false; 4]
        }
    }

    pub(super) fn selected_replay_key(&self) -> Option<ScoreKey> {
        let chart = self.selected_chart_row()?.chart.as_ref()?;
        let key_mode = chart.source_key_mode().unwrap_or(SourceKeyMode::K7);
        let settings = self.boot.profile_config.source_options_for(key_mode);
        let key_mode = chart.mode_for_rule(settings.rule_mode).unwrap_or(key_mode);
        Some(ScoreKey::with_options(
            chart.sha256,
            crate::ln_policy::score_ln_policy(settings.ln_mode_policy, chart.ln_profile),
            self.select.double_option.normalize_for_key_mode(key_mode).score_bucket(),
            settings.rule_mode,
        ))
    }

    pub(super) fn selected_chart_replay_slots(&self) -> [bool; 4] {
        let Some(key) = self.selected_replay_key() else { return [false; 4] };
        if let Some((cached_key, slots)) = *self.select.replay_slot_cache.borrow()
            && cached_key == key
        {
            return slots;
        }
        let slots = match self.boot.score_db.replay_slots_for_chart(key) {
            Ok(slots) => slots.map(|slot| slot.is_some()),
            Err(error) => {
                tracing::warn!(%error,"failed to load replay slots for selected score bucket");
                return [false; 4];
            }
        };
        self.select.replay_slot_cache.replace(Some((key, slots)));
        slots
    }

    pub(super) fn open_external_replay(&mut self, path: &std::path::Path) {
        if self.jobs.dropped_replay.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let path = path.to_owned();
        match std::thread::Builder::new().name("replay-load".into()).spawn(move || {
            let _ = tx.send(crate::storage::replay::load_replay(&path));
        }) {
            Ok(_) => self.jobs.dropped_replay = Some(DroppedReplay { rx, cancelled: false }),
            Err(error) => self.start_external_replay(Err(error.into())),
        }
    }

    pub(super) fn poll_dropped_replay(&mut self) {
        let Some(mut job) = self.jobs.dropped_replay.take() else { return };
        // Keep the single loader occupied until decoding finishes, even after leaving Select.
        job.cancelled |= !self.can_open_select_drop();
        let result = match job.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                self.jobs.dropped_replay = Some(job);
                return;
            }
            Err(error) => Err(error.into()),
        };
        if job.cancelled {
            return;
        }
        self.start_external_replay(result);
    }

    pub(super) fn start_external_replay(&mut self, result: Result<ReplayFile>) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let replay_file = match result {
            Ok(file) => file,
            Err(error) => {
                tracing::warn!(%error, "replay file load failed");
                self.show_left_overlay_toast(text.text(replay_error_message(&error)));
                return;
            }
        };
        if !replay_file.supported_version() {
            self.show_left_overlay_toast(text.text("toast-replay-unsupported"));
            return;
        }
        let Ok(sha) = crate::storage::common::hex_to_hash::<32>(&replay_file.chart_sha256) else {
            tracing::warn!(sha = %replay_file.chart_sha256, "replay file has invalid chart sha256");
            self.show_left_overlay_toast(text.text("toast-replay-invalid"));
            return;
        };
        let chart_id = match self.boot.library_db.available_chart_id_by_sha256(sha) {
            Ok(Some(id)) => id,
            Ok(None) => {
                self.show_left_overlay_toast(text.text("toast-replay-missing-chart"));
                return;
            }
            Err(error) => {
                tracing::warn!(%error, "replay chart lookup failed");
                self.show_left_overlay_toast(text.text("toast-replay-open-error"));
                return;
            }
        };
        let options = match self.chart_replay_options(chart_id, &replay_file) {
            Ok(options) => options,
            Err(error) => {
                tracing::warn!(?error, "unsupported replay arrangement");
                self.show_left_overlay_toast(text.text("toast-replay-unsupported"));
                return;
            }
        };
        self.start_chart_with_options(chart_id, options);
        if self.select.search.is_active() && self.view_state() == AppViewState::Play {
            self.set_search_mode(false);
        }
    }

    fn chart_replay_options(
        &mut self,
        chart_id: i64,
        replay: &ReplayFile,
    ) -> Result<PlayStartOptions> {
        let play = &self.boot.profile_config.play;
        let mut options = PlayStartOptions {
            local_battle: None,
            read_archive_assets: true,
            session_mode: SessionMode::Normal,
            key_mode_conversion: play.key_mode_conversion,
            seven_to_nine_pattern: play.seven_to_nine_pattern,
            seven_to_nine_type: play.seven_to_nine_type,
            seven_to_nine_rule_mode: play.seven_to_nine_rule_mode,
            assist: play.assist,
            gauge: Some(self.select.gauge_option),
            gauge_auto_shift: self.select.gauge_auto_shift_option,
            bottom_shiftable_gauge: self.select.bottom_shiftable_gauge_option,
            hs_fix: self.select.hs_fix_option,
            target: self.select.target_option,
            ..Default::default()
        };
        let source = self.key_mode_for_chart(chart_id);
        if source != self.boot.profile_config.active_source_mode {
            let settings = self.boot.profile_config.source_options_for(source);
            options.gauge_auto_shift = settings.gauge_auto_shift;
            options.bottom_shiftable_gauge = settings.bottom_shiftable_gauge;
            options.target = target_option_from_profile(settings.target);
        }
        crate::screens::play_start::apply_replay(&mut options, replay)?;
        // A dropped replay can be for a different mode than the current row.
        // The input preview worker clones the profile before entering Play.
        self.activate_chart_profile(source, self.play_skin_key_mode_for_chart(chart_id, &options));
        Ok(options)
    }

    pub(super) fn start_replay_chart_with_options(
        &mut self,
        chart_id: i64,
        options: PlayStartOptions,
        show_decide: bool,
    ) {
        if self.arena_refuses_ordinary_play() {
            return;
        }
        if show_decide {
            self.begin_decide_for_chart(chart_id, options);
        } else {
            self.start_chart_with_options(chart_id, options);
        }
    }

    pub(super) fn try_start_replay_for_chart(
        &mut self,
        chart_id: i64,
        slot: u8,
        show_decide: bool,
    ) -> bool {
        if self.arena_refuses_ordinary_play() {
            return false;
        }
        let chart = match crate::screens::play_session::load_source_chart_for_chart(
            &self.boot.library_db,
            chart_id,
            None,
        ) {
            Ok(chart) => chart,
            Err(error) => {
                tracing::warn!(chart_id, %error, "replay start failed: source chart load failed");
                return false;
            }
        };
        let sha = chart.identity.file_sha256;
        let key_mode = chart.source_key_mode();
        let settings = self.boot.profile_config.source_options_for(key_mode);
        let key_mode = crate::play_key_modes::playback_source_mode(
            &chart,
            settings.rule_mode,
            Default::default(),
        );
        let key = crate::storage::score_db::ScoreKey::with_options(
            sha,
            crate::ln_policy::score_ln_policy_for_chart(settings.ln_mode_policy, &chart),
            self.select.double_option.normalize_for_key_mode(key_mode).score_bucket(),
            settings.rule_mode,
        );
        let Some(slot_record) = self.boot.score_db.replay_slot(key, slot).ok().flatten() else {
            tracing::info!(slot, "no replay saved for slot");
            return false;
        };
        let abs_path = self.boot.profile_paths.root_dir.join(&slot_record.replay_path);
        let replay_file = match crate::storage::replay::load_replay_slot(&abs_path, &slot_record) {
            Ok(file) => file,
            Err(error) => {
                tracing::warn!(%error, path = %abs_path.display(), "replay load failed");
                return false;
            }
        };
        let options = match self.chart_replay_options(chart_id, &replay_file) {
            Ok(options) => options,
            Err(error) => {
                tracing::warn!(?error, path = %abs_path.display(), "unsupported replay arrangement");
                return false;
            }
        };
        self.start_replay_chart_with_options(chart_id, options, show_decide);
        true
    }

    pub(super) fn start_replay_for_selected(&mut self, slot: u8) -> bool {
        if self.arena_refuses_ordinary_play() {
            return false;
        }
        if self.select.session_mode == SessionMode::LocalBattle {
            self.show_local_battle_unavailable();
            return false;
        }
        if self.select.course_builder.is_some() {
            self.show_select_course_builder_chart_required();
            return false;
        }
        if let Some(chart_id) = self.currently_selected_chart_id() {
            return self.try_start_replay_for_chart(chart_id, slot, true);
        }
        if let Some(course_id) = self.currently_selected_course_id() {
            return self.try_start_course_replay_for_slot(course_id, slot);
        }
        false
    }

    pub(super) fn currently_selected_chart_id(&self) -> Option<i64> {
        match self.select.select_items.get(self.select.selected_index)? {
            SelectItem::Chart(row) => row.chart.as_ref().map(|chart| chart.chart_id),
            SelectItem::Folder { .. }
            | SelectItem::Course(_)
            | SelectItem::Executable(_)
            | SelectItem::Config(_)
            | SelectItem::AppConfig(_)
            | SelectItem::KeyBinding(_)
            | SelectItem::SettingsHeader(_)
            | SelectItem::SettingsBack
            | SelectItem::SettingsClose
            | SelectItem::AdvancedSettings
            | SelectItem::ApplyAudioSettings => None,
        }
    }

    pub(super) fn currently_selected_course_id(&self) -> Option<i64> {
        match self.select.select_items.get(self.select.selected_index)? {
            SelectItem::Course(row) => Some(row.course_id),
            SelectItem::Chart(_)
            | SelectItem::Folder { .. }
            | SelectItem::Executable(_)
            | SelectItem::Config(_)
            | SelectItem::AppConfig(_)
            | SelectItem::KeyBinding(_)
            | SelectItem::SettingsHeader(_)
            | SelectItem::SettingsBack
            | SelectItem::SettingsClose
            | SelectItem::AdvancedSettings
            | SelectItem::ApplyAudioSettings => None,
        }
    }

    pub(super) fn try_start_course_replay_for_slot(&mut self, course_id: i64, slot: u8) -> bool {
        let Some((stored, identity)) = self.course_identity_with_stored(course_id) else {
            tracing::warn!(course_id, slot, "course identity unavailable for replay slot");
            return false;
        };
        let settings = self
            .boot
            .profile_config
            .source_options_for(self.course_config_mode(&stored.definition));
        let ln_policy =
            match crate::screens::select_model::normalized_course_ln_policy_for_definition(
                &self.boot.library_db,
                &stored.definition,
                settings.ln_mode_policy,
            ) {
                Ok(policy) => policy,
                Err(error) => {
                    tracing::warn!(%error, course_id, slot, "course LN policy unavailable for replay slot");
                    return false;
                }
            };
        let rule_mode = settings.rule_mode;
        match self.boot.score_db.course_replay_slot(
            &identity.course_hash,
            ln_policy,
            rule_mode,
            slot,
        ) {
            Ok(Some(record)) => {
                tracing::info!(
                    course_id,
                    course_hash = %identity.course_hash,
                    rule_mode = rule_mode.as_str(),
                    course_score_id = record.course_score_id,
                    slot,
                    "starting course replay from select"
                );
                self.start_course_replay(course_id, record.course_score_id);
                true
            }
            Ok(None) => {
                tracing::info!(
                    course_id,
                    course_hash = %identity.course_hash,
                    rule_mode = rule_mode.as_str(),
                    slot,
                    "no saved course attempt in this replay slot"
                );
                false
            }
            Err(error) => {
                tracing::error!(
                    %error,
                    course_id,
                    course_hash = %identity.course_hash,
                    rule_mode = rule_mode.as_str(),
                    slot,
                    "failed to look up course_replay_slot"
                );
                false
            }
        }
    }
}

pub(super) fn first_replay_slot_for_item(item: &SelectItem) -> Option<u8> {
    normalize_replay_slot(replay_slots_for_item(item), None)
}

fn replay_slots_for_item(item: &SelectItem) -> [bool; 4] {
    match item {
        SelectItem::Chart(row) => row.replay_slots,
        SelectItem::Course(row) => row.replay_slots,
        _ => [false; 4],
    }
}

pub(super) fn normalize_replay_slot(slots: [bool; 4], selected: Option<u8>) -> Option<u8> {
    selected
        .filter(|slot| slots.get(usize::from(*slot)).copied().unwrap_or(false))
        .or_else(|| slots.iter().position(|exists| *exists).map(|slot| slot as u8))
}

pub(super) fn cycle_replay_slot(
    slots: [bool; 4],
    selected: Option<u8>,
    direction: i32,
) -> Option<u8> {
    if !selected.is_some_and(|slot| slots.get(usize::from(slot)).copied().unwrap_or(false)) {
        return if direction >= 0 {
            slots.iter().position(|exists| *exists).map(|slot| slot as u8)
        } else {
            slots.iter().rposition(|exists| *exists).map(|slot| slot as u8)
        };
    }
    let current = usize::from(selected.unwrap());
    for distance in 1..4 {
        let slot =
            if direction >= 0 { (current + distance) % 4 } else { (current + 4 - distance) % 4 };
        if slots[slot] {
            return Some(slot as u8);
        }
    }
    selected
}
