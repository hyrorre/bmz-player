use super::*;
use crate::config::settings_registry::SettingsAvailability;
use crate::select_detail_options::{CATALOG, DetailContext, DetailEffects, DetailOptionDef};
use bmz_core::key_mode::InputKeyMode;
use bmz_render::scene::detail_options::{
    DETAIL_OPTIONS_CLOSE_MS, DetailOptionsClosingSnapshot, DetailOptionsSnapshot, DetailValueKind,
    detail_options_viewport,
};
use std::cell::RefCell;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct DetailOptionsState {
    pub cursor: usize,
    order: Option<Box<[DetailOptionDef]>>,
    pub last_presented: Option<(Arc<DetailOptionsSnapshot>, f32, TimeUs)>,
    pub value_latched: bool,
    pub blocked_controls: std::collections::HashSet<InputSource>,
    pub dirty: bool,
    /// Last FREQ change from LR2 slider 26 that is not saved yet.
    pub freq_slider_changed_at: Option<Instant>,
    /// Last change and its Lua scene. Panel clicks and drags have no Lua scene.
    pub mixer_changed_at: Option<(Instant, Option<AppSceneKind>)>,
    pub closing: Option<DetailOptionsClosingSnapshot>,
    repeat_value: Option<(InputSource, i32, Instant)>,
    scroll: SelectBarScroll,
    cache: RefCell<Option<(DetailOptionsCacheKey, Arc<DetailOptionsSnapshot>)>>,
}

#[derive(PartialEq, Eq)]
struct DetailOptionsCacheKey {
    values: [i64; CATALOG.len()],
    ir_choices: u64,
    context: DetailContext,
    cursor: usize,
    locale: crate::i18n::AppLocale,
    amounts: [u32; 3],
    active_mode: InputKeyMode,
    source_mode: bmz_core::key_mode::SourceKeyMode,
    nine_key: bool,
    geometry: Option<[usize; 2]>,
    /// 他の設定で変わる編集可否・補足・理由を値と別に持つ。
    availability: [SettingsAvailability; CATALOG.len()],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetailInput {
    Move(i32),
    Section(i32),
    Value(i32),
}

enum DetailValueEdit {
    Step(i32),
    Choice(usize),
    Number(i64),
}

impl DetailOptionsState {
    fn items(&self) -> &[DetailOptionDef] {
        self.order.as_deref().unwrap_or(CATALOG)
    }

    fn selected_item(&self) -> DetailOptionDef {
        self.items()[self.cursor]
    }

    // Treat each contiguous group in the skin's display order as a section.
    fn section_step(&self, direction: i32) -> i32 {
        let items = self.items();
        let is_start = |i: usize| i == 0 || items[i].category != items[i - 1].category;
        let count = items.len() as i32;
        let cursor = self.cursor as i32;
        if direction > 0 {
            let next = (self.cursor + 1..items.len()).find(|&i| is_start(i));
            return next.map_or(count, |i| i as i32) - cursor;
        }
        let current = (0..=self.cursor).rfind(|&i| is_start(i)).unwrap_or(0);
        let end = if current == 0 { items.len() } else { current };
        let previous = (0..end).rfind(|&i| is_start(i)).unwrap_or(0);
        previous as i32 - cursor - if current == 0 { count } else { 0 }
    }

    fn set_order(&mut self, preferred: &[i64]) {
        let item = self.selected_item().id;
        let ids = preferred
            .iter()
            .filter_map(|&id| DetailOptionDef::by_id(id))
            .chain(CATALOG.iter().copied().filter(|item| !preferred.contains(&item.id)));
        self.order = (!preferred.is_empty()).then(|| ids.collect());
        self.cursor = self.items().iter().position(|candidate| candidate.id == item).unwrap_or(0);
        self.scroll.reset();
        self.repeat_value = None;
        self.closing = None;
        self.last_presented = None;
        self.cache.get_mut().take();
    }

    fn repeat_step(&mut self, now: Instant, held: bool) -> Option<i32> {
        if !held {
            self.repeat_value = None;
        }
        let (_, direction, next) = self.repeat_value.as_mut()?;
        if now < *next {
            return None;
        }
        *next = now + Duration::from_millis(60);
        Some(*direction)
    }
    fn scroll_frame(&self, now: Instant) -> (usize, f32) {
        let remaining = self.scroll.remaining_at(now);
        (
            select_scroll_center_index(self.cursor, CATALOG.len(), remaining),
            select_scroll_fraction(remaining) * remaining.signum() as f32,
        )
    }

    fn move_cursor(&mut self, direction: i32, now: Instant, duration: Duration) {
        if direction == 0 {
            return;
        }
        self.repeat_value = None;
        self.cursor =
            (self.cursor as i64 + i64::from(direction)).rem_euclid(CATALOG.len() as i64) as usize;
        self.scroll.move_by(direction, now, duration);
    }

    fn input_edge(
        &mut self,
        action: Option<DetailInput>,
        pressed: bool,
        repeat: bool,
        value_keys_held: bool,
    ) -> Option<DetailInput> {
        if !pressed {
            if !value_keys_held {
                self.value_latched = false;
            }
            return None;
        }
        if repeat {
            return None;
        }
        match action {
            Some(DetailInput::Value(_)) if self.value_latched => None,
            Some(DetailInput::Value(_)) => {
                self.value_latched = true;
                action
            }
            Some(DetailInput::Move(_) | DetailInput::Section(_)) => {
                self.value_latched = value_keys_held;
                action
            }
            None => None,
        }
    }
}

impl WinitApp {
    pub(super) fn sync_detail_menu_order(&mut self) {
        let order = self
            .renderer
            .select_skin_document()
            .and_then(|doc| doc.detail_menu_layout.as_ref())
            .map_or(&[][..], |layout| layout.order.as_slice());
        self.select.detail_options.set_order(order);
    }

    pub(super) fn execute_detail_options_event(&mut self, id: i32, arg: i32) {
        if let (Some(panel), _) = self.detail_options_frame() {
            self.execute_detail_options_panel_event(id, arg, &panel);
        }
    }

    pub(super) fn execute_detail_options_panel_event(
        &mut self,
        id: i32,
        arg: i32,
        panel: &DetailOptionsSnapshot,
    ) {
        use bmz_render::skin::*;
        if !self.detail_options_active() {
            return;
        }
        if let Some((slot, choice, action)) = DetailMenuAction::from_event(id) {
            use DetailMenuAction::*;
            let Some(row) = panel.menu_row(slot) else { return };
            let Some(index) = self.detail_options_item_position(row.item_id) else { return };
            let item = self.select.detail_options.items()[index];
            match action {
                Select => self.select_detail_options_index(index),
                Choose
                    if row.editable
                        && let Some(choice) = choice.and_then(|i| row.choices.get(i)) =>
                {
                    self.select_detail_options_index(index);
                    self.apply_detail_setting(item, DetailValueEdit::Choice(choice.value as usize));
                }
                Decrease | Increase
                    if row.editable && matches!(row.kind, DetailValueKind::Number { .. }) =>
                {
                    self.select_detail_options_index(index);
                    self.adjust_detail_setting(item, if action == Increase { 1 } else { -1 });
                }
                _ => {}
            }
            return;
        }
        if let Some((slot, direction)) = detail_options_numeric_event(id) {
            if let Some(index) =
                panel.row(slot).and_then(|row| self.detail_options_item_position(row.item_id))
                && matches!(
                    self.select.detail_options.items()[index].kind,
                    bmz_render::scene::detail_options::DetailValueKind::Number { .. }
                )
            {
                self.select_detail_options_index(index);
                self.change_detail_options_value(direction);
            }
            return;
        }
        if let Some((slot, choice, field)) = detail_options_choice_slot(id) {
            if field == 0
                && choice < SKIN_DETAIL_OPTIONS_CHOICES
                && let Some(row) = panel.row(slot)
                && row.editable
                && let Some(cell) = row.choices.get(choice)
                && let Some(index) = self.detail_options_item_position(row.item_id)
            {
                let item = self.select.detail_options.items()[index];
                self.select_detail_options_index(index);
                self.apply_detail_setting(item, DetailValueEdit::Choice(cell.value as usize));
            }
            return;
        }
        match id {
            SKIN_EVENT_DETAIL_OPTIONS_PREVIOUS => self.move_detail_options(-1),
            SKIN_EVENT_DETAIL_OPTIONS_NEXT => self.move_detail_options(1),
            SKIN_EVENT_DETAIL_OPTIONS_DECREASE => self.change_detail_options_value(-1),
            SKIN_EVENT_DETAIL_OPTIONS_INCREASE => self.change_detail_options_value(1),
            _ => {
                let position = if id == SKIN_EVENT_DETAIL_OPTIONS_SELECT_ID {
                    self.detail_options_item_position(i64::from(arg))
                } else if (SKIN_EVENT_DETAIL_OPTIONS_ROW_BASE..=SKIN_EVENT_DETAIL_OPTIONS_ROW_LAST)
                    .contains(&id)
                {
                    panel
                        .row((id - SKIN_EVENT_DETAIL_OPTIONS_ROW_BASE) as usize)
                        .and_then(|row| self.detail_options_item_position(row.item_id))
                } else {
                    None
                };
                if let Some(index) = position {
                    self.select_detail_options_index(index);
                }
            }
        }
    }

    fn detail_options_item_position(&self, id: i64) -> Option<usize> {
        self.select.detail_options.items().iter().position(|item| item.id == id)
    }
    pub(super) fn detail_options_active(&self) -> bool {
        self.select.select_option_panel == 2
            && self.detail_options_available()
            && self.detail_options_enabled()
    }

    pub(super) fn detail_options_enabled(&self) -> bool {
        self.boot.app_config.select.experimental_detail_options
            && self
                .renderer
                .select_skin_document()
                .is_some_and(|doc| doc.uses_detail_options() && doc.bmz_detail_options_numbers)
    }

    pub(super) fn detail_options_available(&self) -> bool {
        matches!(self.view_state(), AppViewState::Select)
            && self.ui.focused
            && !in_settings_stack(&self.select.folder_stack)
            && !self.select.search.is_active()
            && !self.select.ir_battle.active
            && self.select.key_config_edit.is_none()
            && !self.viewer_waiting
            && !self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(false))
    }

    pub(super) fn detail_options_closing_snapshot(&self) -> Option<DetailOptionsClosingSnapshot> {
        if self.select.select_option_panel == 2
            || !self.detail_options_available()
            || !self
                .renderer
                .select_skin_document()
                .is_some_and(|doc| doc.uses_detail_options() && doc.bmz_detail_options_close)
            || self.select.option_panel_off_started_at[1]?.elapsed()
                >= Duration::from_millis(DETAIL_OPTIONS_CLOSE_MS as u64)
        {
            return None;
        }
        self.select.detail_options.closing.clone()
    }

    pub(super) fn capture_detail_options_close(&self) -> Option<DetailOptionsClosingSnapshot> {
        if !self
            .renderer
            .select_skin_document()
            .is_some_and(|doc| doc.uses_detail_options() && doc.bmz_detail_options_close)
        {
            return None;
        }
        let (panel, scroll) = self.detail_options_frame();
        Some(DetailOptionsClosingSnapshot { panel: panel?, scroll })
    }

    pub(super) fn detail_options_mode(&self) -> InputKeyMode {
        self.selected_play_config_key_mode().unwrap_or(InputKeyMode::K7)
    }

    fn detail_options_nine_key(&self) -> bool {
        self.boot.profile_config.input.select_input_mode
            == crate::config::profile_config::SelectInputModeConfig::Key9
    }

    pub(super) fn reset_detail_options_input(&mut self) {
        self.select.detail_options.last_presented = None;
        self.select.detail_options.repeat_value = None;
        self.select.detail_options.closing = None;
        self.select.detail_options.scroll.reset();
        self.select.detail_options.value_latched = self.detail_value_keys_held();
        // 開いた時点で押していた入力元は、離すまで詳細パネルへ流さない。
        self.select.detail_options.blocked_controls = self
            .input
            .pressed_sources()
            .filter(|(device, control)| {
                self.resolve_scene_source(*device, control).e_action().is_none()
            })
            .map(|(device, control)| InputSource { device, control: control.clone() })
            .collect();
        self.clear_select_hold();
        self.reset_select_analog_scroll();
        self.select.slider_drag = SkinSliderDrag::Idle;
    }

    pub(super) fn detail_options_blocks_held_input(&mut self, input: &ResolvedInput) -> bool {
        let Some(source) = input.source() else {
            return false;
        };
        if !input.pressed() {
            self.select.detail_options.blocked_controls.remove(source);
            if !self.detail_value_keys_held() {
                self.select.detail_options.value_latched = false;
            }
            false
        } else {
            matches!(self.view_state(), AppViewState::Select)
                && self.select.detail_options.blocked_controls.contains(source)
        }
    }

    fn detail_input(&self, control: &ResolvedControl) -> Option<DetailInput> {
        detail_input_for_control(control, self.select.detail_options.selected_item().kind)
    }

    fn detail_value_keys_held(&self) -> bool {
        self.pressed_scene_controls()
            .any(|control| matches!(self.detail_input(&control), Some(DetailInput::Value(_))))
    }

    /// Physical holds have already been tracked before this route. Consume the
    /// entire E2 input surface, including unbound shortcuts, to isolate the list.
    pub(super) fn route_detail_options_input(&mut self, input: &ResolvedInput) -> bool {
        if !self.detail_options_active() {
            return false;
        }
        let Some(source) = input.source() else {
            return true;
        };
        if input.scene().e_action().is_some() {
            return false;
        }
        let action = self.detail_input(input.scene()).filter(|action| {
            matches!(action, DetailInput::Value(_)) || !input.synthesized_analog_axis()
        });
        let held = self.detail_value_keys_held();
        if !input.pressed()
            && self
                .select
                .detail_options
                .repeat_value
                .as_ref()
                .is_some_and(|(repeat_source, _, _)| repeat_source == source)
        {
            self.select.detail_options.repeat_value = None;
        }
        match self.select.detail_options.input_edge(action, input.pressed(), input.repeat(), held) {
            Some(DetailInput::Move(direction)) => {
                self.move_detail_options(direction);
                self.start_select_hold_move(
                    SelectHoldMove::DetailOption(direction),
                    source.clone(),
                );
            }
            Some(DetailInput::Section(direction)) => {
                self.clear_select_hold();
                self.move_detail_options(self.select.detail_options.section_step(direction));
            }
            Some(DetailInput::Value(direction)) => {
                self.change_detail_options_value(direction);
                if matches!(
                    self.select.detail_options.selected_item().kind,
                    bmz_render::scene::detail_options::DetailValueKind::Number { .. }
                ) {
                    self.select.detail_options.repeat_value = Some((
                        source.clone(),
                        direction,
                        Instant::now() + Duration::from_millis(400),
                    ));
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn advance_detail_value_repeat(&mut self) {
        if !self.detail_options_active() {
            self.select.detail_options.repeat_value = None;
            return;
        }
        let held =
            self.select.detail_options.repeat_value.as_ref().is_some_and(|(source, _, _)| {
                self.input.source_held(source.device, &source.control)
            });
        if let Some(direction) = self.select.detail_options.repeat_step(Instant::now(), held) {
            self.change_detail_options_value(direction);
        }
    }

    pub(super) fn move_detail_options(&mut self, direction: i32) {
        self.move_detail_options_with_scroll(direction, self.select_scroll_duration_low());
    }

    pub(super) fn move_detail_options_with_scroll(&mut self, direction: i32, duration: Duration) {
        if !self.detail_options_active() || direction == 0 {
            return;
        }
        self.select.detail_options.move_cursor(direction, Instant::now(), duration);
        self.select.detail_options.value_latched = self.detail_value_keys_held();
        self.play_system_sound(crate::system_sound::SoundType::Scratch);
    }

    fn select_detail_options_index(&mut self, index: usize) {
        let count = CATALOG.len() as i32;
        let forward = (index as i32 - self.select.detail_options.cursor as i32).rem_euclid(count);
        self.move_detail_options(if forward > count / 2 { forward - count } else { forward });
        self.select.detail_options.value_latched = self.detail_value_keys_held();
    }

    pub(super) fn detail_options_frame(&self) -> (Option<Arc<DetailOptionsSnapshot>>, f32) {
        self.detail_options_frame_at(Instant::now())
    }

    fn detail_options_frame_at(&self, now: Instant) -> (Option<Arc<DetailOptionsSnapshot>>, f32) {
        let (cursor, scroll) = self.select.detail_options.scroll_frame(now);
        let panel = self.detail_options_snapshot(cursor);
        let scroll = if panel.is_some() { scroll } else { 0.0 };
        (panel, scroll)
    }

    pub(super) fn change_detail_options_value(&mut self, direction: i32) {
        if !self.detail_options_active() {
            return;
        }
        let item = self.select.detail_options.selected_item();
        self.adjust_detail_setting(item, direction);
    }

    pub(super) fn adjust_detail_setting(&mut self, item: DetailOptionDef, direction: i32) -> bool {
        self.apply_detail_setting(item, DetailValueEdit::Step(direction))
    }

    /// LR2 slider 26 (`pitch_amount`): sets FREQ to the handle's semitone through the
    /// detail panel's FREQ row, so saving and preload invalidation match it.
    pub(super) fn set_freq_from_lr2_pitch_slider(&mut self, progress: f32) -> bool {
        let item = DetailOptionDef::for_setting(SettingsEntryId::Freq).expect("FREQ catalog entry");
        let semitones = bmz_render::skin::lr2_pitch_slider_semitones(progress);
        let changed =
            self.apply_detail_setting(item, DetailValueEdit::Number(i64::from(semitones)));
        if changed {
            // LR2 select skins have no detail panel close to flush this edit.
            self.select.detail_options.freq_slider_changed_at = Some(Instant::now());
        }
        changed
    }

    /// Saves mixer and FREQ changes once the drag ends or the slider has
    /// been idle for [`SKIN_SLIDER_SAVE_IDLE`], instead of on every drag frame.
    pub(super) fn flush_select_slider_saves(&mut self) {
        let scene = self.current_scene_kind();
        let in_select = scene == AppSceneKind::Select;
        if mixer_save_due(
            self.select.detail_options.mixer_changed_at,
            matches!(self.select.slider_drag, SkinSliderDrag::Select(Some(hit)) if matches!(hit.slider_type, 10..=16 | 20..=25)),
            scene,
            Instant::now(),
        ) {
            self.select.detail_options.mixer_changed_at = None;
            self.queue_profile_config_save("skin mixer");
        }
        if !skin_slider_save_due(
            self.select.detail_options.freq_slider_changed_at,
            matches!(self.select.slider_drag, SkinSliderDrag::Select(Some(hit)) if hit.slider_type == 26),
            in_select,
            Instant::now(),
        ) {
            return;
        }
        if !in_select {
            // The profile already holds the new FREQ. The select-side option save
            // would switch the active play mode, so write the profile as it is.
            self.select.detail_options.freq_slider_changed_at = None;
            self.queue_profile_config_save("lr2 freq slider");
            return;
        }
        if self.detail_options_active() {
            // The open panel keeps its deferred save; closing it saves this edit too.
            return;
        }
        self.save_detail_options_if_dirty();
    }

    fn apply_detail_setting(&mut self, item: DetailOptionDef, edit: DetailValueEdit) -> bool {
        let mode = Some(self.detail_options_mode());
        if item.effects == DetailEffects::GaugeMode {
            self.boot.profile_config.play.gauge_auto_shift = self.select.gauge_auto_shift_option;
        }
        let before = SelectScoreContext::from_profile(&self.boot.profile_config);
        let freq_before = self.boot.profile_config.play.freq_semitones;
        let previous_ir = (item.effects == DetailEffects::PrimaryIr)
            .then(|| crate::app::profile_settings::ir_primary_identity(&self.boot.profile_config));
        let changed = match edit {
            DetailValueEdit::Step(direction) => {
                item.adjust(&mut self.boot.profile_config, mode, direction)
            }
            DetailValueEdit::Choice(index) => {
                item.select_choice(&mut self.boot.profile_config, mode, index)
            }
            DetailValueEdit::Number(value) => {
                item.set_number(&mut self.boot.profile_config, mode, value)
            }
        };
        if !changed {
            return false;
        }
        if self.arena_limit_freq(freq_before)
            && self.boot.profile_config.play.freq_semitones == freq_before
        {
            return false;
        }
        // Only synchronize the setting that changed; E1 options may have newer
        // transient values than the saved profile.
        if item.setting == SettingsEntryId::AssistAutoScratch {
            self.select.double_option = self
                .select
                .double_option
                .with_auto_scratch(self.boot.profile_config.play.assist.auto_scratch);
        }
        if item.effects == DetailEffects::GaugeBottom {
            self.select.bottom_shiftable_gauge_option =
                self.boot.profile_config.play.bottom_shiftable_gauge;
        }
        if item.effects == DetailEffects::GaugeMode {
            self.select.gauge_auto_shift_option = self.boot.profile_config.play.gauge_auto_shift;
        }
        if matches!(item.effects, DetailEffects::Timing | DetailEffects::Lane) {
            self.sync_realtime_profile_settings();
        }
        self.boot.profile_config.updated_at = now_unix_seconds();
        self.select.detail_options.dirty = true;
        if let Some(previous) = previous_ir {
            self.sync_primary_ir_change(previous);
        } else if item.effects == DetailEffects::ScoreContext {
            // LR2 can switch a DSC chart to 9K input. Refresh HS-FIX before
            // another input in this same frame can close and save the panel.
            if item.setting == SettingsEntryId::RuleMode {
                self.sync_selected_play_mode();
            }
            self.sync_changed_select_score_context(before);
        } else {
            self.invalidate_play_preload();
            if item.effects == DetailEffects::Assist {
                self.play.play_media_cache = None;
            }
        }
        self.play_system_sound(crate::system_sound::SoundType::OptionChange);
        true
    }

    pub(super) fn save_detail_options_if_dirty(&mut self) {
        self.select.detail_options.freq_slider_changed_at = None;
        if !self.select.detail_options.dirty {
            return;
        }
        // Existing save merges current E1/GAS state and syncs the active mode.
        // Pass the E2 edit target explicitly even after the panel has closed.
        // The queued write is logged on failure; every later save rewrites it.
        self.save_play_options_for_mode(self.detail_options_mode(), None, "detail options closed");
        self.select.detail_options.dirty = false;
    }

    fn detail_options_snapshot(
        &self,
        displayed_cursor: usize,
    ) -> Option<Arc<DetailOptionsSnapshot>> {
        if !self.detail_options_active() {
            return None;
        }
        let p = &self.boot.profile_config;
        let mode = Some(self.detail_options_mode());
        let course = match self.select.select_items.get(self.select.selected_index) {
            Some(SelectItem::Course(row)) => Some(row.constraints.is_dan()),
            _ => None,
        };
        let context = DetailContext {
            mode,
            gas: self.select.gauge_auto_shift_option,
            practice: self.select.session_mode.is_practice(),
            course,
        };
        let key = DetailOptionsCacheKey {
            values: std::array::from_fn(|index| CATALOG[index].value(p)),
            ir_choices: crate::select_detail_options::ir_choices_signature(&p.ir),
            context,
            cursor: self.select.detail_options.cursor,
            locale: p.ui.locale(),
            amounts: [p.lane.sudden, p.lane.hidden, p.lane.lift],
            active_mode: p.active_play_mode,
            source_mode: p.active_source_mode,
            nine_key: self.detail_options_nine_key(),
            availability: crate::select_detail_options::availability_signature(p),
            geometry: self
                .renderer
                .select_skin_document()
                .and_then(|doc| doc.detail_menu_layout.as_ref())
                .map(|layout| [layout.slots, layout.center]),
        };
        let viewport_start = detail_options_viewport(displayed_cursor, CATALOG.len());
        let mut cache = self.select.detail_options.cache.borrow_mut();
        if let Some((previous, snapshot)) = cache.as_mut()
            && *previous == key
        {
            if snapshot.viewport_start != viewport_start {
                Arc::make_mut(snapshot).viewport_start = viewport_start;
            }
            return Some(snapshot.clone());
        }
        let text = Localizer::new(p.ui.locale());
        let order = self.select.detail_options.items();
        let items: Arc<[_]> = order.iter().map(|item| item.row(p, context, &text)).collect();
        let cursor = self.select.detail_options.cursor;
        let selected = &items[cursor];
        let scope_label = match selected.scope {
            0 => text.text("detail-options-scope-global"),
            -1 => text.text("detail-options-scope-unknown"),
            keys => format!("{keys}K"),
        };
        let snapshot = Arc::new(DetailOptionsSnapshot {
            cursor,
            viewport_start,
            menu_geometry: key.geometry,
            items,
            title: text.text("detail-options-title"),
            scope_label,
            guide: text.text(order[cursor].guide_key(key.nine_key)),
            position: format!("{} / {}", cursor + 1, CATALOG.len()),
        });
        *cache = Some((key, snapshot.clone()));
        Some(snapshot)
    }
}

/// 詳細パネルの操作。E1〜E4 は対象外。
///
/// - 9K: レーンの割り当てを、同じ入力に割り当てた選曲の矢印操作より優先する。
/// - 7K / 14K: 各側の奇数鍵で値を増やし、偶数鍵で減らす。
/// - スクラッチで項目を移動し、キーボード既定の矢印は←→で項目、↑↓で値を変える。
fn detail_input_for_control(
    control: &ResolvedControl,
    kind: DetailValueKind,
) -> Option<DetailInput> {
    if control.e_action().is_some() {
        return None;
    }
    if control.is_nine_key() {
        if let Some(lane) = control.nine_key_lane() {
            return detail_nine_key_input(lane);
        }
    } else if let Some(direction) = control.detail_value_direction() {
        return Some(DetailInput::Value(direction));
    }
    if control.is_scratch_up() {
        return Some(DetailInput::Move(-1));
    }
    if control.is_scratch_down() {
        return Some(DetailInput::Move(1));
    }
    match control.standard()? {
        StandardKey::PageUp => Some(DetailInput::Section(-1)),
        StandardKey::PageDown => Some(DetailInput::Section(1)),
        key => detail_arrow_input(key, kind),
    }
}

fn detail_arrow_input(key: StandardKey, kind: DetailValueKind) -> Option<DetailInput> {
    // Choices follow their vertical layout; numbers increase upwards.
    let up = if matches!(kind, DetailValueKind::Number { .. }) { 1 } else { -1 };
    match key {
        StandardKey::ArrowLeft => Some(DetailInput::Move(-1)),
        StandardKey::ArrowRight => Some(DetailInput::Move(1)),
        StandardKey::ArrowUp => Some(DetailInput::Value(up)),
        StandardKey::ArrowDown => Some(DetailInput::Value(-up)),
        _ => None,
    }
}

/// 9K: KEY1 / KEY9 jump sections, KEY3 / KEY7 move items, KEY4 / KEY6 edit values.
fn detail_nine_key_input(lane: Lane) -> Option<DetailInput> {
    match lane {
        Lane::Key1 => Some(DetailInput::Section(-1)),
        Lane::Key9 => Some(DetailInput::Section(1)),
        Lane::Key3 => Some(DetailInput::Move(-1)),
        Lane::Key7 => Some(DetailInput::Move(1)),
        Lane::Key4 => Some(DetailInput::Value(-1)),
        Lane::Key6 => Some(DetailInput::Value(1)),
        _ => None,
    }
}

/// Idle time after the last LR2 slider 26 change before it is saved while the
/// pointer is still held on the slider.
pub(super) const SKIN_SLIDER_SAVE_IDLE: Duration = Duration::from_millis(500);

/// A Lua callback can change a gain on every frame without a pointer drag.
fn mixer_save_due(
    change: Option<(Instant, Option<AppSceneKind>)>,
    dragging: bool,
    scene: AppSceneKind,
    now: Instant,
) -> bool {
    let Some((at, source)) = change else { return false };
    match source {
        Some(origin) => {
            origin != scene || now.saturating_duration_since(at) >= SKIN_SLIDER_SAVE_IDLE
        }
        None => skin_slider_save_due(Some(at), dragging, scene == AppSceneKind::Select, now),
    }
}

/// Whether a pending LR2 slider 26 FREQ change should be saved now: the drag
/// ended, Select was left, or the slider has been idle long enough.
pub(super) fn skin_slider_save_due(
    changed_at: Option<Instant>,
    dragging_slider: bool,
    in_select: bool,
    now: Instant,
) -> bool {
    let Some(changed_at) = changed_at else {
        return false;
    };
    !dragging_slider
        || !in_select
        || now.saturating_duration_since(changed_at) >= SKIN_SLIDER_SAVE_IDLE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::select_flow_mode_config::edit_mode_for_source;
    use crate::input::gamepad::GamepadSlotMap;
    use bmz_core::key_mode::SourceKeyMode;

    #[test]
    fn detail_sections_follow_visible_groups_and_wrap_in_the_requested_direction() {
        let mut state = DetailOptionsState::default();
        let jump = |state: &mut DetailOptionsState, direction, expected| {
            let step = state.section_step(direction);
            assert_eq!(step.signum(), direction);
            state.move_cursor(step, Instant::now(), Duration::ZERO);
            assert_eq!(state.selected_item().id, expected);
        };
        for id in [801, 509, 601, 401, 201, CATALOG[3].id, 701] {
            jump(&mut state, -1, id);
        }
        state.move_cursor(-1, Instant::now(), Duration::ZERO);
        assert_eq!(state.selected_item().id, 802);
        jump(&mut state, -1, 509);
        jump(&mut state, 1, 801);
        jump(&mut state, 1, 701);
        state.set_order(&[601, 509, 510, 701, 511]);
        jump(&mut state, 1, 511);
        jump(&mut state, -1, 701);
        jump(&mut state, -1, 509);
        jump(&mut state, -1, 601);
    }

    #[test]
    fn detail_page_keys_jump_once_and_require_held_values_to_be_released() {
        let mut profile = ProfileConfig::new_default("test", "Test", 0);
        for nine in [false, true] {
            if nine {
                profile.input.select_input_mode = SelectInputModeConfig::Key9;
            }
            let keys = SceneInputResolver::from_profile(&profile.input);
            for (key, direction) in [("PageUp", -1), ("PageDown", 1)] {
                let action = detail_input_for_control(&kb(&keys, key), DetailValueKind::Bool);
                assert_eq!(action, Some(DetailInput::Section(direction)));
                let mut state = DetailOptionsState::default();
                assert_eq!(state.input_edge(action, true, false, true), action);
                assert_eq!(state.input_edge(action, true, true, true), None);
                assert_eq!(state.input_edge(Some(DetailInput::Value(1)), true, false, true), None);
            }
        }
    }

    #[test]
    fn reordered_detail_input_preserves_selected_id_and_moves_in_display_order() {
        let mut state = DetailOptionsState::default();
        let original = state.selected_item().id;
        let ids = [CATALOG[2].id, CATALOG[1].id];
        state.set_order(&ids);
        assert_eq!(state.cursor, 2);
        assert_eq!(state.selected_item().id, original);
        state.move_cursor(-1, Instant::now(), Duration::from_millis(30));
        assert_eq!(state.selected_item().id, ids[1]);
        state.move_cursor(-1, Instant::now(), Duration::from_millis(30));
        assert_eq!(state.selected_item().id, ids[0]);
        state.set_order(&[]);
        assert_eq!(state.cursor, 2);
        assert_eq!(state.selected_item().id, ids[0]);
    }
    use bmz_gameplay::input::backend::PhysicalControl;

    fn keyboard_source(name: &str) -> InputSource {
        InputSource {
            device: W_KEYBOARD_DEVICE_ID,
            control: PhysicalControl::KeyboardKey(name.into()),
        }
    }

    fn kb(keys: &SceneInputResolver, name: &str) -> ResolvedControl {
        keys.resolve_control(
            W_KEYBOARD_DEVICE_ID,
            &PhysicalControl::KeyboardKey(name.into()),
            GamepadSlotMap::default(),
        )
    }

    fn pad(
        keys: &SceneInputResolver,
        slots: GamepadSlotMap,
        device: DeviceId,
        name: &str,
    ) -> ResolvedControl {
        keys.resolve_control(device, &PhysicalControl::GamepadButton(name.into()), slots)
    }

    fn both_slots() -> GamepadSlotMap {
        GamepadSlotMap::from_slot_ids([Some(0), Some(1)])
    }

    #[test]
    fn play_audio_lua_mixer_saves_on_idle_or_scene_exit() {
        use AppSceneKind::{Play, Result, Select};
        let start = Instant::now();
        for frame in 0..100 {
            let at = start + Duration::from_millis(frame * 16);
            let pending = Some((at, Some(Play)));
            assert!(!mixer_save_due(pending, false, Play, at + Duration::from_millis(16)));
            assert!(mixer_save_due(pending, false, Play, at + SKIN_SLIDER_SAVE_IDLE));
            assert!(mixer_save_due(pending, false, Result, at));
        }
        let panel = Some((start, None));
        assert!(!mixer_save_due(panel, true, Select, start));
        assert!(mixer_save_due(panel, false, Select, start));
    }

    #[test]
    fn lr2_freq_slider_saves_on_drag_end_select_exit_or_idle_but_not_per_drag_frame() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        // Nothing pending: never saves.
        assert!(!skin_slider_save_due(None, false, true, t));
        assert!(!skin_slider_save_due(None, true, false, t + ms(1_000)));
        // Drag frames keep moving the change time, so a continuous drag waits.
        let mut changed_at = t;
        for frame in 1..=30 {
            let now = t + ms(frame * 16);
            assert!(!skin_slider_save_due(Some(changed_at), true, true, now), "{frame}");
            changed_at = now;
        }
        // Releasing the pointer saves on the next update.
        assert!(skin_slider_save_due(Some(changed_at), false, true, changed_at));
        // Holding the handle still saves once the idle interval passes.
        assert!(!skin_slider_save_due(
            Some(changed_at),
            true,
            true,
            changed_at + SKIN_SLIDER_SAVE_IDLE - ms(1),
        ));
        assert!(skin_slider_save_due(
            Some(changed_at),
            true,
            true,
            changed_at + SKIN_SLIDER_SAVE_IDLE,
        ));
        // Leaving Select during the drag saves immediately.
        assert!(skin_slider_save_due(Some(changed_at), true, false, changed_at));
    }

    #[test]
    fn numeric_repeat_has_delay_cadence_no_catchup_and_stops_on_move_or_release() {
        let t = Instant::now();
        let mut state = DetailOptionsState {
            repeat_value: Some((keyboard_source("KeyZ"), 1, t + Duration::from_millis(400))),
            ..Default::default()
        };
        assert_eq!(state.repeat_step(t + Duration::from_millis(399), true), None);
        assert_eq!(state.repeat_step(t + Duration::from_millis(400), true), Some(1));
        assert_eq!(state.repeat_step(t + Duration::from_millis(459), true), None);
        assert_eq!(state.repeat_step(t + Duration::from_secs(2), true), Some(1));
        assert_eq!(state.repeat_step(t + Duration::from_secs(2), true), None);
        state.move_cursor(1, t, Duration::ZERO);
        assert_eq!(state.repeat_step(t + Duration::from_secs(3), true), None);
        state.repeat_value = Some((keyboard_source("KeyZ"), -1, t));
        assert_eq!(state.repeat_step(t, false), None);
        assert_eq!(state.repeat_step(t + Duration::from_secs(3), true), None);
    }

    #[test]
    fn legacy_assist_keyboard_and_gamepad_keep_fixed_seven_key_events() {
        use crate::config::profile_config::LaneConfig;
        let profile = ProfileConfig::new_default("test", "Test", 0);
        let keys = SceneInputResolver::from_profile(&profile.input);
        let bindings =
            crate::config::play_input::resolve_play_bindings(&profile.input, KeyMode::K7).unwrap();
        for (key, event_id) in [
            (LaneConfig::Key1, 301),
            (LaneConfig::Key2, 302),
            (LaneConfig::Key3, 303),
            (LaneConfig::Key4, 304),
            (LaneConfig::Key5, 305),
            (LaneConfig::Key6, 306),
            (LaneConfig::Key7, 307),
        ] {
            let binding =
                bindings.iter().find(|b| b.device == "keyboard" && b.lane == Some(key)).unwrap();
            assert_eq!(kb(&keys, &binding.control).legacy_assist_event(), Some(event_id));
            let mut assist = profile.play.assist;
            assert!(assist.toggle_beatoraja_button(event_id));
            let mut flags = [false; 7];
            flags[(event_id - 301) as usize] = true;
            assert_eq!(assist.flags(), flags);
            assert!(assist.toggle_beatoraja_button(event_id));
            assert_eq!(assist, profile.play.assist);
        }
        // Scratch/arrows never become a detail carousel in the legacy panel.
        for control in ["ScratchUp", "ScratchDown", "ArrowLeft", "ArrowRight"] {
            assert_eq!(kb(&keys, control).legacy_assist_event(), None);
        }
        // 各側の KEY1 は、その側の 14K/7K 設定で解決してから KEY1 として扱う。
        for device in [DeviceId(16), DeviceId(17)] {
            assert_eq!(
                pad(&keys, both_slots(), device, "Button1").legacy_assist_event(),
                Some(301)
            );
        }
        assert_eq!(pad(&keys, both_slots(), DeviceId(16), "Axis1+").legacy_assist_event(), None);
    }

    #[test]
    fn detail_arrows_follow_column_and_choice_axes() {
        for (key, action) in [
            (StandardKey::ArrowLeft, DetailInput::Move(-1)),
            (StandardKey::ArrowRight, DetailInput::Move(1)),
            (StandardKey::ArrowUp, DetailInput::Value(-1)),
            (StandardKey::ArrowDown, DetailInput::Value(1)),
        ] {
            for kind in [DetailValueKind::Bool, DetailValueKind::Enum] {
                assert_eq!(detail_arrow_input(key, kind), Some(action));
            }
        }
        assert_eq!(detail_arrow_input(StandardKey::Enter, DetailValueKind::Enum), None);
    }

    #[test]
    fn detail_numeric_up_and_odd_keys_increase_down_and_even_keys_decrease() {
        let mut profile = ProfileConfig::new_default("test", "Test", 0);
        let bindings = SceneInputResolver::from_profile(&profile.input);
        for item in
            CATALOG.iter().filter(|item| matches!(item.kind, DetailValueKind::Number { .. }))
        {
            for (control, direction) in [(StandardKey::ArrowUp, 1), (StandardKey::ArrowDown, -1)] {
                assert_eq!(
                    detail_arrow_input(control, item.kind),
                    Some(DetailInput::Value(direction))
                );
                let before = item.value(&profile);
                assert!(item.adjust(&mut profile, Some(InputKeyMode::K7), direction));
                assert_eq!(item.value(&profile), before + i64::from(direction));
            }
            for (key, direction) in [("Z", 1), ("S", -1), ("M", 1), ("K", -1)] {
                assert_eq!(
                    detail_input_for_control(&kb(&bindings, key), item.kind),
                    Some(DetailInput::Value(direction)),
                    "{key}"
                );
            }
            assert_eq!(
                detail_arrow_input(StandardKey::ArrowLeft, item.kind),
                Some(DetailInput::Move(-1))
            );
            assert_eq!(
                detail_arrow_input(StandardKey::ArrowRight, item.kind),
                Some(DetailInput::Move(1))
            );
        }
    }

    fn round_trip_profile(profile: &ProfileConfig) -> ProfileConfig {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.toml");
        crate::config::save::save_profile_config(&path, profile).unwrap();
        crate::config::load::load_profile_config(&path).unwrap()
    }

    #[test]
    fn detail_battle_uses_launch_profile_slot_and_preserves_converted_mode_settings() {
        use crate::config::profile_config::KeyModeConversionConfig as Conversion;
        for conversion in [
            Conversion::SevenToNine,
            Conversion::SpToDp,
            Conversion::SevenToSix,
            Conversion::SevenToEight,
        ] {
            for (session, double, target) in [
                (SessionMode::AutoplayBattle, DoubleOption::Off, false),
                (SessionMode::GBattle, DoubleOption::Off, false),
                (SessionMode::Normal, DoubleOption::Battle, false),
                (SessionMode::Normal, DoubleOption::BattleAutoScratch, false),
                (SessionMode::Normal, DoubleOption::Off, true),
            ] {
                let options = crate::play_key_modes::PlayKeyOptions::for_profile(
                    session, target, double, conversion,
                );
                assert_eq!(options.available_conversion(), Conversion::Off);
                let mode = edit_mode_for_source(Some(SourceKeyMode::K7), options);
                assert_eq!(
                    mode,
                    if double.is_battle() { InputKeyMode::K14 } else { InputKeyMode::K7 }
                );
                assert_eq!(mode, options.resolve(SourceKeyMode::K7).modes().input());
                let mut profile = ProfileConfig::new_default("test", "Test", 0);
                let converted_mode = edit_mode_for_source(
                    Some(SourceKeyMode::K7),
                    crate::play_key_modes::PlayKeyOptions::for_profile(
                        SessionMode::Normal,
                        false,
                        DoubleOption::Off,
                        conversion,
                    ),
                );
                profile.activate_play_mode(converted_mode);
                profile.sync_active_play_mode();
                profile.activate_play_mode(mode);
                let original = profile.play_mode_config(converted_mode);
                let original_sp = profile.play_mode_config(InputKeyMode::K7);
                for id in [crate::select_detail_options::LANE_COVER_ID, 304, 702] {
                    let item = CATALOG.iter().find(|item| item.id == id).unwrap();
                    let before = item.value(&profile);
                    assert!(item.adjust(&mut profile, Some(mode), 1));
                    assert_ne!(item.value(&profile), before);
                }
                let loaded = round_trip_profile(&profile);
                assert_eq!(loaded.play_mode_config(mode), profile.play_mode_config(mode));
                if mode != converted_mode {
                    assert_eq!(loaded.play_mode_config(converted_mode), original);
                }
                if mode != InputKeyMode::K7 {
                    assert_eq!(loaded.play_mode_config(InputKeyMode::K7), original_sp);
                }
            }
            assert_eq!(
                crate::play_key_modes::PlayKeyOptions::for_profile(
                    SessionMode::Normal,
                    false,
                    DoubleOption::Off,
                    conversion
                )
                .available_conversion(),
                conversion
            );
        }
    }

    #[test]
    fn detail_unresolved_mode_edits_and_persists_7k_without_converting_the_fallback() {
        use crate::config::profile_config::KeyModeConversionConfig;
        let options = crate::play_key_modes::PlayKeyOptions::for_profile(
            SessionMode::Normal,
            false,
            DoubleOption::Off,
            KeyModeConversionConfig::SevenToNine,
        );
        assert_eq!(edit_mode_for_source(Some(SourceKeyMode::K7), options), InputKeyMode::K9);
        assert_eq!(edit_mode_for_source(Some(SourceKeyMode::K14), options), InputKeyMode::K14);
        let target = edit_mode_for_source(None, options);
        assert_eq!(target, InputKeyMode::K7);
        let battle = crate::play_key_modes::PlayKeyOptions::for_profile(
            SessionMode::Normal,
            false,
            DoubleOption::Battle,
            KeyModeConversionConfig::Off,
        );
        assert_eq!(edit_mode_for_source(None, battle), InputKeyMode::K7);
        let mut p = ProfileConfig::new_default("test", "Test", 0);
        p.activate_play_mode(InputKeyMode::K9);
        let original = toml::to_string(&p.lane).unwrap();
        assert!(
            DetailOptionDef::by_id(crate::select_detail_options::LANE_COVER_ID)
                .unwrap()
                .select_choice(&mut p, Some(target), 1)
        );
        let edited = toml::to_string(&p.lane).unwrap();
        p.activate_play_mode(InputKeyMode::K9);
        assert_eq!(toml::to_string(&p.lane).unwrap(), original);
        let mut loaded = round_trip_profile(&p);
        loaded.activate_play_mode(InputKeyMode::K7);
        assert_eq!(toml::to_string(&loaded.lane).unwrap(), edited);
        let row = DetailOptionDef::by_id(crate::select_detail_options::LANE_COVER_ID).unwrap().row(
            &loaded,
            DetailContext {
                mode: Some(target),
                gas: GaugeAutoShiftConfig::Off,
                practice: false,
                course: Some(true),
            },
            &Localizer::new(crate::i18n::AppLocale::En),
        );
        assert_eq!(row.scope, 7);
        assert!(row.editable);
    }

    #[test]
    fn detail_scroll_eases_wraps_and_resets_without_changing_values() {
        let mut state = DetailOptionsState { cursor: CATALOG.len() - 1, ..Default::default() };
        let now = Instant::now();
        let low = Duration::from_millis(120);
        state.move_cursor(1, now, low);
        assert_eq!(state.cursor, 0);
        assert_eq!(state.scroll_frame(now), (CATALOG.len() - 1, 0.0));
        // The move from rest starts with the Hermite k=1.5 initial velocity.
        let frame_near = |at, center, fraction: f32| {
            let (actual_center, actual_fraction) = state.scroll_frame(at);
            assert_eq!(actual_center, center);
            assert!((actual_fraction - fraction).abs() < 1e-6, "{actual_fraction} != {fraction}");
        };
        frame_near(now + low / 4, 0, 0.632_812_5);
        frame_near(now + low / 2, 0, 0.3125);
        assert_eq!(state.scroll_frame(now + low), (0, 0.0));
        // Reversing mid-animation preserves the visual position instead of
        // snapping a whole column in the opposite direction.
        state.move_cursor(-1, now + low / 2, low);
        assert_eq!(state.cursor, CATALOG.len() - 1);
        let (center, fraction) = state.scroll_frame(now + low / 2);
        assert_eq!(center, CATALOG.len() - 1);
        assert!((fraction + 0.6875).abs() < 1e-6, "{fraction}");
        assert_eq!(state.scroll_frame(now + low / 2 + low), (CATALOG.len() - 1, 0.0));
        state.scroll.reset(); // closing, E1+E2, focus loss
        assert_eq!(state.scroll_frame(now), (CATALOG.len() - 1, 0.0));
        state.move_cursor(1, now, Duration::ZERO);
        assert_eq!(state.cursor, 0);
        assert_eq!(state.scroll_frame(now), (0, 0.0));
        assert!(!state.dirty);
    }

    #[test]
    fn detail_repeated_wheel_and_batched_analog_match_song_bar_motion() {
        let now = Instant::now();
        let mut state = DetailOptionsState { cursor: CATALOG.len() - 1, ..Default::default() };
        let mut bar = SelectBarScroll::default();
        let mut target = state.cursor as f64;
        for (elapsed_ms, direction, duration) in [
            (0, 1, Duration::from_millis(300)),
            (20, 1, Duration::from_millis(300)),
            (40, 1, Duration::from_millis(300)),
            (45, 3, select_analog_scroll_duration(3)),
            (50, -2, select_analog_scroll_duration(-2)),
            (80, -1, select_analog_scroll_duration(-1)),
        ] {
            let moved_at = now + Duration::from_millis(elapsed_ms);
            let before = target - state.scroll.remaining_at(moved_at);
            state.move_cursor(direction, moved_at, duration);
            bar.move_by(direction, moved_at, duration);
            target += f64::from(direction);
            assert!((target - state.scroll.remaining_at(moved_at) - before).abs() < 1e-9);
            for elapsed in [0, 1, 4, 10, 20, 30, 60, 120, 300] {
                let sample_at = moved_at + Duration::from_millis(elapsed);
                let residual = bar.remaining_at(sample_at);
                assert_eq!(state.scroll.remaining_at(sample_at), residual);
                let (center, fraction) = state.scroll_frame(sample_at);
                assert!(fraction.abs() < 1.0);
                let visible =
                    (center as f64 - f64::from(fraction)).rem_euclid(CATALOG.len() as f64);
                let expected = (target - residual).rem_euclid(CATALOG.len() as f64);
                assert!((visible - expected).abs() < 1e-6, "{visible} != {expected}");
            }
        }
        assert!(!state.dirty);
    }

    #[cfg(target_os = "windows")]
    fn detail_options_test_app(
        mut boot: BootstrappedApp,
        event_loop: &EventLoop<AppUserEvent>,
    ) -> Box<WinitApp> {
        boot.app_config.input.gamepad_enabled = false;
        boot.app_config.select.experimental_detail_options = true;
        let (maintenance_tx, _) = tokio::sync::watch::channel(false);
        let mut app = WinitApp::new(
            boot,
            AppOptions { viewer_play: true, ..Default::default() },
            Instant::now(),
            None,
            None,
            Arc::new(AtomicBool::new(false)),
            event_loop.create_proxy(),
            LogBuffer::default(),
            maintenance_tx,
            None,
        )
        .unwrap();
        app.viewer_mode = false;
        crate::skin_loader::set_decoded_skin_context(
            &mut app.renderer,
            crate::skin_loader::SkinKind::Select,
            bmz_render::skin::default_skin_manifest(),
            serde_json::from_value(serde_json::json!({
                "type": 5, "bmzDetailOptions": 1,
                "bmzDetailOptionsNumbers": true, "bmzDetailOptionsClose": true
            }))
            .unwrap(),
            None,
            vec![],
            false,
        );
        app.select.option_session.panel = 2;
        app.update_select_option_panel();
        assert!(app.detail_options_active());
        app
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "creates a Winit event loop; run alone with --ignored"]
    fn detail_escape_closes_both_pinned_panels_and_saves_assist_changes() {
        use bmz_gameplay::input::backend::DeviceTimestamp;
        use winit::platform::windows::EventLoopBuilderExtWindows;

        let event_loop =
            EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut app = detail_options_test_app(data.boot(), &event_loop);
        app.close_select_option_panel();
        app.boot.profile_config.input.keyboard_release_bounce_ms = 0;
        app.boot.profile_config.select.exit_hold_ms = 0;
        let mut ms = 0u128;
        let mut tap = |app: &mut WinitApp, code| {
            for (state, repeat) in [
                (ElementState::Pressed, false),
                (ElementState::Pressed, true),
                (ElementState::Released, false),
            ] {
                ms += 30;
                app.route_keyboard_input(&Stroke {
                    physical_key: PhysicalKey::Code(code),
                    native: false,
                    repeat,
                    state,
                    timestamp: DeviceTimestamp::MonotonicNs(ms * 1_000_000),
                    text: None,
                });
            }
        };
        tap(&mut app, KeyCode::KeyQ);
        assert_eq!(app.select.select_option_panel, 1);
        tap(&mut app, KeyCode::Escape);
        assert_eq!(app.select.select_option_panel, 0);
        assert!(!app.select.select_exit_requested);
        tap(&mut app, KeyCode::KeyQ);
        tap(&mut app, KeyCode::KeyW);
        assert!(app.detail_options_active());
        tap(&mut app, KeyCode::PageUp);
        tap(&mut app, KeyCode::PageUp);
        assert_eq!(app.select.detail_options.selected_item().id, 509);
        assert!(!app.select.detail_options.dirty);
        app.select.double_option = DoubleOption::Battle;
        tap(&mut app, KeyCode::ArrowDown);
        assert_eq!(app.select.double_option, DoubleOption::BattleAutoScratch);
        for id in [510, 511, 512] {
            let item = DetailOptionDef::by_id(id).unwrap();
            assert!(app.adjust_detail_setting(item, 1));
        }
        assert!(app.select.detail_options.dirty);
        tap(&mut app, KeyCode::Escape);
        assert_eq!(app.select.select_option_panel, 0);
        assert!(!app.select.detail_options.dirty);
        assert!(!app.select.select_exit_requested);
        assert!(app.select.select_exit_hold_started_at.is_none());
        let saved = round_trip_profile(&app.boot.profile_config);
        assert_eq!(
            saved.play.double_option,
            double_config_from_option(DoubleOption::BattleAutoScratch)
        );
        assert!(saved.play.assist.auto_scratch && saved.play.hide_auto_scratch_notes);
        assert!(saved.play.show_hidden_notes && saved.play.show_replay_inputs);
        tap(&mut app, KeyCode::KeyQ);
        assert_eq!(app.select.select_option_panel, 1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "creates a Winit event loop; run alone with --ignored"]
    fn detail_cursor_hold_repeats_digital_moves_at_select_scroll_cadence() {
        use winit::platform::windows::EventLoopBuilderExtWindows;

        let event_loop =
            EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut app = detail_options_test_app(data.boot(), &event_loop);
        app.boot.app_config.select.scroll_duration_low_ms = 200;
        app.boot.app_config.select.scroll_duration_high_ms = 80;
        app.select.select_items = (0..3)
            .map(|index| SelectItem::Folder {
                path: format!("folder-{index}"),
                name: format!("Folder {index}"),
                kind: bmz_render::scene::SelectRowKind::Folder,
                summary: None,
            })
            .collect();
        app.select.selected_index = 1;

        let key = |app: &mut WinitApp, key, state, repeat| {
            let event = ControlInputEvent::keyboard_parts(PhysicalKey::Code(key), state, repeat);
            app.input.track_control(&event);
            let input = app.resolve_control_event(event);
            app.sync_select_holds_from_pressed_controls();
            if !app.detail_options_blocks_held_input(&input) {
                assert!(app.route_detail_options_input(&input));
            }
        };
        let ms = Duration::from_millis;
        let count = CATALOG.len();
        key(&mut app, KeyCode::ArrowLeft, ElementState::Pressed, false);
        assert_eq!(app.select.detail_options.cursor, count - 1);
        let start = app.select.select_hold_started_at.unwrap();
        key(&mut app, KeyCode::ArrowLeft, ElementState::Pressed, true);
        assert_eq!(app.select.select_hold_started_at, Some(start));
        for (elapsed, cursor) in
            [(179, count - 1), (180, count - 2), (239, count - 2), (240, count - 3)]
        {
            app.advance_select_hold_move(start + ms(elapsed));
            assert_eq!(app.select.detail_options.cursor, cursor);
        }

        key(&mut app, KeyCode::ArrowRight, ElementState::Pressed, false);
        assert_eq!(app.select.detail_options.cursor, count - 2);
        key(&mut app, KeyCode::ArrowLeft, ElementState::Released, false);
        let reversed_at = app.select.select_hold_started_at.unwrap();
        for (elapsed, cursor) in [(180, count - 1), (240, 0)] {
            app.advance_select_hold_move(reversed_at + ms(elapsed));
            assert_eq!(app.select.detail_options.cursor, cursor);
        }
        key(&mut app, KeyCode::ArrowRight, ElementState::Released, false);
        app.advance_select_hold_move(reversed_at + ms(300));
        assert_eq!(app.select.detail_options.cursor, 0);

        let scratch = |pressed, synthesized_analog_axis, millis: u128| {
            crate::input::gamepad::GamepadButtonEvent {
                name: "Axis1-".into(),
                device_id: DeviceId(16),
                pressed,
                timestamp: bmz_gameplay::input::backend::DeviceTimestamp::MonotonicNs(
                    millis * 1_000_000,
                ),
                synthesized_analog_axis,
            }
        };
        app.boot.profile_config.input.controller_release_bounce_ms = 20;
        app.route_gamepad_button_event(&scratch(true, true, 0));
        assert_eq!(app.select.detail_options.cursor, 0);
        assert!(app.select.select_hold_move.is_none());
        app.route_gamepad_button_event(&scratch(false, true, 100));

        app.route_gamepad_button_event(&scratch(true, false, 200));
        assert_eq!(app.select.detail_options.cursor, 1);
        let start = app.select.select_hold_started_at.unwrap();
        app.advance_select_hold_move(start + ms(180));
        assert_eq!(app.select.detail_options.cursor, 2);
        app.route_gamepad_button_event(&scratch(false, false, 200));
        app.advance_select_hold_move(start + ms(240));
        assert_eq!(app.select.detail_options.cursor, 2);
        assert!(app.select.select_hold_move.is_none());

        app.route_gamepad_button_event(&scratch(true, false, 500));
        let start = app.select.select_hold_started_at.unwrap();
        app.select.option_session.panel = 1;
        app.update_select_option_panel();
        app.advance_select_hold_move(start + ms(180));
        app.select.option_session.panel = 2;
        app.update_select_option_panel();
        app.route_gamepad_button_event(&scratch(true, false, 700));
        app.advance_select_hold_move(start + ms(240));
        assert_eq!(app.select.detail_options.cursor, 3);
        assert!(app.select.select_hold_move.is_none());
        app.route_gamepad_button_event(&scratch(false, false, 800));

        app.boot.profile_config.input.select_input_mode = SelectInputModeConfig::Key9;
        app.select.select_keys = SceneInputResolver::from_profile(&app.boot.profile_config.input);
        key(&mut app, KeyCode::KeyX, ElementState::Pressed, false);
        assert_eq!(app.select.detail_options.cursor, 2);
        let start = app.select.select_hold_started_at.unwrap();
        key(&mut app, KeyCode::KeyX, ElementState::Released, false);
        app.advance_select_hold_move(start + ms(180));
        assert_eq!(app.select.detail_options.cursor, 2);

        key(&mut app, KeyCode::KeyV, ElementState::Pressed, false);
        let start = app.select.select_hold_started_at.unwrap();
        app.advance_select_hold_move(start + ms(180));
        assert_eq!(app.select.detail_options.cursor, 4);
        app.ui.focused = false;
        app.update_select_option_panel();
        app.advance_select_hold_move(start + ms(240));
        assert_eq!(app.select.detail_options.cursor, 4);
        assert!(app.select.select_hold_move.is_none());
        assert_eq!(app.select.selected_index, 1);
        assert!(!app.select.detail_options.dirty);
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "creates a Winit event loop; run alone with --ignored"]
    fn detail_scroll_input_routes_snapshot_cache_and_click_use_the_displayed_window() {
        use winit::platform::windows::EventLoopBuilderExtWindows;

        let event_loop =
            EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut boot = data.boot();
        boot.app_config.select.scroll_duration_low_ms = 1000;
        boot.app_config.select.scroll_duration_high_ms = 10;
        let mut app = detail_options_test_app(boot, &event_loop);

        // Exercise the actual wheel and analog routes, including their durations.
        for rows in [1, -1, 3, -3] {
            app.select.detail_options = DetailOptionsState::default();
            let before = Instant::now();
            let duration = if rows == 1 {
                app.route_mouse_wheel(MouseScrollDelta::LineDelta(0.0, -1.0));
                app.select_scroll_duration_low()
            } else {
                app.select.select_analog_scroll_buffer =
                    rows * app.boot.profile_config.input.analog_ticks_per_scroll.max(1) as i32;
                app.advance_select_analog_scroll();
                select_analog_scroll_duration(rows)
            };
            let after = Instant::now();
            assert_eq!(
                app.select.detail_options.cursor,
                rows.rem_euclid(CATALOG.len() as i32) as usize
            );
            assert_eq!(app.select.select_analog_scroll_buffer, 0);
            let sample = after + duration / 2;
            let bounds = [before, after].map(|start| {
                let mut bar = SelectBarScroll::default();
                bar.move_by(rows, start, duration);
                bar.remaining_at(sample)
            });
            let actual = app.select.detail_options.scroll.remaining_at(sample);
            assert!(actual >= bounds[0].min(bounds[1]) - 1e-9);
            assert!(actual <= bounds[0].max(bounds[1]) + 1e-9);
        }

        // Both the viewport and fractional displacement use one sample. Rebasing
        // the window shares item strings and never mutates an earlier snapshot.
        app.select.detail_options =
            DetailOptionsState { cursor: CATALOG.len() - 1, ..Default::default() };
        let now = Instant::now();
        let duration = Duration::from_millis(300);
        app.select.detail_options.move_cursor(3, now, duration);
        let (first, fraction) = app.detail_options_frame_at(now);
        let first = first.unwrap();
        assert_eq!(fraction, 0.0);
        assert_eq!(first.row_index(3), Some(CATALOG.len() - 1));
        assert_eq!(first.cursor, 2);
        let (settled, fraction) = app.detail_options_frame_at(now + duration);
        let settled = settled.unwrap();
        assert_eq!(fraction, 0.0);
        assert_eq!(settled.row_index(3), Some(2));
        assert!(Arc::ptr_eq(&first.items, &settled.items));
        assert_eq!(first.row_index(3), Some(CATALOG.len() - 1));

        // Even an event delivered after rebasing resolves against its hit snapshot.
        app.execute_detail_options_panel_event(19313, 1, &first);
        assert_eq!(app.select.detail_options.cursor, CATALOG.len() - 1);
        let frozen = app.capture_detail_options_close().unwrap();
        app.reset_detail_options_input();
        assert_eq!(app.select.detail_options.scroll_frame(Instant::now()).1, 0.0);
        assert_eq!(frozen.panel.cursor, CATALOG.len() - 1);
        assert!(!app.select.detail_options.dirty);

        // Choice and numeric events use the displayed item too, rather than the
        // same slot in the target-centered window.
        assert_eq!(first.row_index(4), Some(0));
        let choice = 1 - CATALOG[0].value(&app.boot.profile_config);
        app.execute_detail_options_panel_event(19500 + 4 * 64 + choice as i32 * 4, 1, &first);
        assert_eq!(app.select.detail_options.cursor, 0);
        assert_eq!(CATALOG[0].value(&app.boot.profile_config), choice);
        assert_eq!(first.row_index(5), Some(1));
        let before = CATALOG[1].value(&app.boot.profile_config);
        app.execute_detail_options_panel_event(19320 + 5 * 2 + 1, 1, &first);
        assert_eq!(app.select.detail_options.cursor, 1);
        assert_eq!(CATALOG[1].value(&app.boot.profile_config), before + 1);

        // The exit animation never holds back input; controller scratch and the
        // wheel already move the select bar while the detail panel slides out.
        let closed_at = Instant::now();
        app.select.detail_options.closing = app.capture_detail_options_close();
        assert!(transition_select_option_panel(
            &mut app.select.select_option_panel,
            &mut app.select.option_panel_started_at,
            &mut app.select.option_panel_off_started_at,
            &mut app.select.select_exit_hold_started_at,
            0,
            closed_at,
        ));
        assert!(app.detail_options_closing_snapshot().is_some());
        app.reset_select_analog_scroll();
        let ticks = app.boot.profile_config.input.analog_ticks_per_scroll.max(1) as i32;
        let tick = app.resolve_gamepad_axis_tick(DeviceId(16), "Axis1", -ticks);
        app.accumulate_select_analog_ticks(tick.scene_scroll.unwrap(), Instant::now());
        assert_eq!(app.select.select_analog_scroll_buffer, ticks);
        let cursor = app.select.detail_options.cursor;
        app.route_mouse_wheel(MouseScrollDelta::LineDelta(0.0, -1.0));
        assert_eq!(app.select.detail_options.cursor, cursor, "the exiting panel stays inert");
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "creates a Winit event loop; run alone with --ignored"]
    fn select_mode_filter_restores_source_options_across_skin_edits_and_conversion() {
        use winit::platform::windows::EventLoopBuilderExtWindows;
        let event_loop =
            EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut app = detail_options_test_app(data.boot(), &event_loop);
        app.select.select_items.clear();
        app.select.select_mode_filter = SelectModeFilter::K9;
        app.sync_selected_play_mode();
        let original = app.current_select_play_options();
        let judge = app.boot.profile_config.judge.judge_algorithm;
        app.boot.profile_config.play.rule_mode = bmz_gameplay::rule::RuleMode::Dx;
        app.cycle_select_gauge_auto_shift(1);
        app.cycle_select_bottom_shiftable_gauge(1);
        app.cycle_select_judge_algorithm(1);
        assert_eq!(
            app.boot.profile_config.source_options["9k"].judge_algorithm,
            app.boot.profile_config.judge.judge_algorithm,
        );
        app.apply_target_option_cycle(TargetCycle::Next);
        app.toggle_visual_offset_auto_adjust();
        assert!(app.boot.profile_config.judge.visual_offset_auto_adjust);
        let edited = app.current_select_play_options();
        assert_ne!(edited.gauge_auto_shift, original.gauge_auto_shift);
        assert_ne!(edited.bottom_shiftable_gauge, original.bottom_shiftable_gauge);
        assert_ne!(edited.target, original.target);
        assert_ne!(app.boot.profile_config.judge.judge_algorithm, judge);
        app.boot.profile_config.play.key_mode_conversion =
            crate::config::profile_config::KeyModeConversionConfig::SevenToNine;
        app.select.select_mode_filter = SelectModeFilter::K7;
        app.sync_selected_play_mode();
        assert_eq!(app.boot.profile_config.active_play_mode, InputKeyMode::K9);
        assert_eq!(app.boot.profile_config.play.rule_mode, bmz_gameplay::rule::RuleMode::Beatoraja);
        assert_eq!(app.boot.profile_config.judge.judge_algorithm, judge);
        assert!(app.boot.profile_config.judge.visual_offset_auto_adjust);
        app.select.select_mode_filter = SelectModeFilter::K14;
        app.sync_selected_play_mode();
        assert!(!app.boot.profile_config.judge.visual_offset_auto_adjust);
        app.select.select_mode_filter = SelectModeFilter::K7;
        app.sync_selected_play_mode();
        assert!(app.boot.profile_config.judge.visual_offset_auto_adjust);
        assert_eq!(app.select.target_option, original.target);
        assert_eq!(app.select.gauge_auto_shift_option, original.gauge_auto_shift);
        assert_eq!(app.select.bottom_shiftable_gauge_option, original.bottom_shiftable_gauge);
        app.select.select_mode_filter = SelectModeFilter::K9;
        app.sync_selected_play_mode();
        assert_eq!(app.boot.profile_config.play.rule_mode, bmz_gameplay::rule::RuleMode::Dx);
        assert_eq!(app.select.target_option, edited.target);
        assert_eq!(app.select.gauge_auto_shift_option, edited.gauge_auto_shift);
        assert_eq!(app.select.bottom_shiftable_gauge_option, edited.bottom_shiftable_gauge);
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "creates a Winit event loop; run alone with --ignored"]
    fn primary_detail_clicks_use_presented_ir_values_and_save_dsc_input_on_immediate_close() {
        use crate::config::profile_config::{HsFixConfig, IrProviderConfig};
        use bmz_render::skin::DetailMenuAction;
        use winit::platform::windows::EventLoopBuilderExtWindows;
        let event_loop =
            EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut app = detail_options_test_app(data.boot(), &event_loop);
        let mut row = crate::app::tests::select_chart_row(1);
        let chart = row.chart.as_mut().unwrap();
        chart.mode = "10K".into();
        chart.lr2_dsc = true;
        app.select.select_items = vec![SelectItem::Chart(row)];
        app.select.selected_index = 0;
        app.boot.profile_config.activate_play_mode(InputKeyMode::K9);
        app.boot.profile_config.play.hs_fix = HsFixConfig::MinBpm;
        app.sync_selected_play_mode();
        assert_eq!(app.boot.profile_config.active_play_mode, InputKeyMode::K10);
        app.boot.profile_config.ir.providers = (1..=10)
            .map(|i| {
                let mut p = IrProviderConfig::custom();
                p.provider_key = format!("server-{i}");
                p
            })
            .collect();
        let index = app.detail_options_item_position(802).unwrap();
        app.select.detail_options.cursor = index;
        for menu in [false, true] {
            app.boot.profile_config.ir.primary_provider = "server-10".into();
            let mut panel = (*app.detail_options_snapshot(index).unwrap()).clone();
            assert_eq!(panel.selected().unwrap().choices[0].value, 3);
            let event = if menu {
                panel.menu_geometry = Some([7, 3]);
                DetailMenuAction::Choose.event(3, Some(0))
            } else {
                19500 + 3 * 64
            };
            app.execute_detail_options_panel_event(event, 1, &panel);
            assert_eq!(app.boot.profile_config.ir.primary_provider, "server-3");
        }
        assert!(app.apply_detail_setting(
            DetailOptionDef::by_id(801).unwrap(),
            DetailValueEdit::Choice(3)
        ));
        assert_eq!(app.boot.profile_config.active_play_mode, InputKeyMode::K9);
        app.select.option_session.panel = 0;
        app.update_select_option_panel();
        assert_eq!(app.boot.profile_config.play.hs_fix, HsFixConfig::MinBpm);
        assert_eq!(app.boot.profile_config.play.rule_mode, bmz_gameplay::rule::RuleMode::Lr2);
        assert!(!app.select.detail_options.dirty);
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "creates a Winit event loop; run alone with --ignored"]
    fn judge_algorithm_row_follows_primary_rule_changes_after_reopen() {
        use bmz_gameplay::rule::RuleMode;
        use winit::platform::windows::EventLoopBuilderExtWindows;

        let event_loop =
            EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let mut app = detail_options_test_app(data.boot(), &event_loop);
        let index = CATALOG.iter().position(|item| item.id == 703).unwrap();
        let algo = |app: &WinitApp| app.boot.profile_config.judge.judge_algorithm;
        // Panel snapshot (cached) and the choice-click event id for row 703.
        let frame = |app: &WinitApp| app.detail_options_frame_at(Instant::now()).0.unwrap();
        let click = |app: &mut WinitApp, choice: i32| {
            let panel = frame(app);
            let slot = (0..bmz_render::scene::detail_options::DETAIL_OPTION_ROWS + 2)
                .find(|&slot| panel.row_index(slot) == Some(index))
                .unwrap();
            app.execute_detail_options_panel_event(
                19500 + slot as i32 * 64 + choice * 4,
                1,
                &panel,
            );
        };
        // Choice 1 is DURATION, choice 0 is COMBO.
        app.select.detail_options.cursor = index;
        app.boot.profile_config.judge.judge_algorithm = JudgeAlgorithmConfig::Combo;

        // beatoraja -> LR2 with the panel closed and reopened at the same cursor.
        app.boot.profile_config.play.rule_mode = RuleMode::Beatoraja;
        let row = frame(&app).items[index].clone();
        assert!(row.editable && row.reason.is_empty());
        app.boot.profile_config.play.rule_mode = RuleMode::Lr2;
        let row = frame(&app).items[index].clone();
        assert!(!row.editable);
        assert!(!row.reason.is_empty());
        click(&mut app, 1);
        assert_eq!(algo(&app), JudgeAlgorithmConfig::Combo);

        // LR2 -> beatoraja: the same click now takes effect.
        app.boot.profile_config.play.rule_mode = RuleMode::Beatoraja;
        let row = frame(&app).items[index].clone();
        assert!(row.editable && row.reason.is_empty());
        click(&mut app, 1);
        assert_eq!(algo(&app), JudgeAlgorithmConfig::Duration);
    }

    #[test]
    fn detail_value_chords_repeats_and_opposite_keys_use_first_edge() {
        let mut state = DetailOptionsState::default();
        assert_eq!(
            state.input_edge(Some(DetailInput::Value(1)), true, false, true),
            Some(DetailInput::Value(1))
        );
        for (direction, repeat) in [(1, false), (1, true), (-1, false), (-1, true)] {
            assert_eq!(
                state.input_edge(Some(DetailInput::Value(direction)), true, repeat, true),
                None
            );
        }
        state.input_edge(None, false, false, true); // one key remains down
        assert_eq!(state.input_edge(Some(DetailInput::Value(-1)), true, false, true), None);
        state.input_edge(None, false, false, false);
        assert_eq!(
            state.input_edge(Some(DetailInput::Value(-1)), true, false, true),
            Some(DetailInput::Value(-1))
        );
    }

    #[test]
    fn detail_item_moves_and_panel_transitions_require_repress() {
        let mut state = DetailOptionsState { value_latched: true, ..Default::default() };
        // A key held before E2 opened cannot edit the first row.
        assert_eq!(state.input_edge(Some(DetailInput::Value(1)), true, true, true), None);
        assert_eq!(
            state.input_edge(Some(DetailInput::Move(1)), true, false, true),
            Some(DetailInput::Move(1))
        );
        assert_eq!(state.input_edge(Some(DetailInput::Value(1)), true, false, true), None);
        state.input_edge(None, false, false, false);
        assert_eq!(
            state.input_edge(Some(DetailInput::Value(1)), true, false, true),
            Some(DetailInput::Value(1))
        );
        // Focus loss / all release clears the guard without resetting cursor.
        state.cursor = 12;
        state.input_edge(None, false, false, false);
        assert!(!state.value_latched);
        assert_eq!(state.cursor, 12);
    }

    #[test]
    fn detail_key_parity_is_local_to_each_player_side() {
        let keys =
            SceneInputResolver::from_profile(&ProfileConfig::new_default("test", "Test", 0).input);
        for (button, direction) in [
            ("Button1", 1),
            ("Button2", -1),
            ("Button3", 1),
            ("Button4", -1),
            ("Button5", 1),
            ("Button6", -1),
            ("Button7", 1),
        ] {
            for device in [DeviceId(16), DeviceId(17)] {
                assert_eq!(
                    pad(&keys, both_slots(), device, button).detail_value_direction(),
                    Some(direction),
                    "{device:?} {button}"
                );
            }
        }
        assert_eq!(pad(&keys, both_slots(), DeviceId(16), "Axis1+").detail_value_direction(), None);
    }

    #[test]
    fn detail_keyboard_9k_moves_with_key3_key7_and_edits_with_key4_key6() {
        let mut profile = ProfileConfig::new_default("test", "Test", 0);
        profile.input.select_input_mode =
            crate::config::profile_config::SelectInputModeConfig::Key9;
        let bindings = SceneInputResolver::from_profile(&profile.input);
        for (key, lane, input) in [
            ("Z", Lane::Key1, Some(DetailInput::Section(-1))),
            ("S", Lane::Key2, None),
            ("X", Lane::Key3, Some(DetailInput::Move(-1))),
            ("D", Lane::Key4, Some(DetailInput::Value(-1))),
            ("C", Lane::Key5, None),
            ("F", Lane::Key6, Some(DetailInput::Value(1))),
            ("V", Lane::Key7, Some(DetailInput::Move(1))),
            ("G", Lane::Key8, None),
            ("B", Lane::Key9, Some(DetailInput::Section(1))),
        ] {
            assert_eq!(kb(&bindings, key).nine_key_lane(), Some(lane));
            assert_eq!(detail_nine_key_input(lane), input);
            assert_eq!(
                detail_input_for_control(&kb(&bindings, key), DetailValueKind::Bool),
                input,
                "{key}"
            );
        }
        assert_eq!(kb(&bindings, "ArrowUp").nine_key_lane(), None);
        assert_eq!(detail_nine_key_input(Lane::Scratch), None);
        let keys_7k =
            SceneInputResolver::from_profile(&ProfileConfig::new_default("test", "Test", 0).input);
        assert_eq!(kb(&keys_7k, "Z").nine_key_lane(), None);
    }

    #[test]
    fn detail_guide_follows_value_kind_and_9k_select_input() {
        let number = CATALOG
            .iter()
            .find(|item| matches!(item.kind, DetailValueKind::Number { .. }))
            .unwrap();
        let choice = CATALOG
            .iter()
            .find(|item| !matches!(item.kind, DetailValueKind::Number { .. }))
            .unwrap();
        assert_eq!(number.guide_key(false), "detail-options-guide-number");
        assert_eq!(choice.guide_key(false), "detail-options-guide");
        assert_eq!(number.guide_key(true), "detail-options-guide-number-9k");
        assert_eq!(choice.guide_key(true), "detail-options-guide-9k");
    }

    #[test]
    fn detail_gamepad_accepts_independent_7k_bindings_without_crossing_devices() {
        use crate::config::profile_config::{LaneConfig, PlayModeInputConfig};
        let mut profile = ProfileConfig::new_default("test", "Test", 0);
        for (mode, device, lane) in [
            (KeyMode::K7, "gamepad1", LaneConfig::Key3),
            (KeyMode::K14, "gamepad2", LaneConfig::Key10),
            (KeyMode::K9, "gamepad1", LaneConfig::Key8),
        ] {
            let mut bindings = crate::config::play_input::default_play_bindings(mode);
            bindings.retain(|binding| {
                binding.lane != Some(lane) || !binding.device.starts_with("gamepad")
            });
            bindings.push(crate::config::play_input::gamepad_play_binding_for_device(
                device, "Button13", lane,
            ));
            profile.input.play.insert(
                mode.play_map_key().into(),
                PlayModeInputConfig { bindings, ..Default::default() },
            );
        }
        let slots = both_slots();
        let keys = SceneInputResolver::from_profile(&profile.input);
        for (device, expected) in [(DeviceId(16), Lane::Key3), (DeviceId(17), Lane::Key10)] {
            let control = pad(&keys, slots, device, "Button13");
            assert_eq!(control.select_lane().map(|lane| lane.lane), Some(expected));
            assert_eq!(control.detail_value_direction(), Some(1));
        }
        // 未割り当て機器は他側の番号付き binding を候補にしない。
        assert_eq!(pad(&keys, slots, DeviceId(18), "Button13").select_lane(), None);

        profile.input.select_input_mode =
            crate::config::profile_config::SelectInputModeConfig::Key9;
        let keys = SceneInputResolver::from_profile(&profile.input);
        let control = pad(&keys, slots, DeviceId(16), "Button13");
        assert_eq!(control.nine_key_lane(), Some(Lane::Key8));
        assert_eq!(detail_input_for_control(&control, DetailValueKind::Bool), None);
        // 9K の KEY8/9 は 2P 側ではない。2P 機器には 9K の binding が無い。
        assert_eq!(pad(&keys, slots, DeviceId(17), "Button13").nine_key_lane(), None);
    }

    #[test]
    fn detail_gamepad_slots_preserve_local_parity() {
        let p = ProfileConfig::new_default("test", "Test", 0);
        let keys = SceneInputResolver::from_profile(&p.input);
        for (device, expected) in [(DeviceId(16), Lane::Key1), (DeviceId(17), Lane::Key8)] {
            let control = pad(&keys, both_slots(), device, "Button1");
            assert_eq!(control.option_lane(), Some(expected));
            assert_eq!(control.detail_value_direction(), Some(1));
        }
    }

    #[test]
    fn select_option_gamepad_lane_uses_9k_bindings_in_9k_select_input() {
        use crate::config::profile_config::{LaneConfig, PlayModeInputConfig};
        let mut profile = ProfileConfig::new_default("test", "Test", 0);
        let mut bindings = crate::config::play_input::default_play_bindings(KeyMode::K9);
        bindings.push(crate::config::play_input::gamepad_play_binding_for_device(
            "gamepad1",
            "Button1",
            LaneConfig::Key5,
        ));
        profile.input.play.insert(
            KeyMode::K9.play_map_key().into(),
            PlayModeInputConfig { bindings, ..Default::default() },
        );
        // 7K/14K select input keeps the 14K layout, where Button1 is KEY1.
        let keys = SceneInputResolver::from_profile(&profile.input);
        assert_eq!(
            pad(&keys, both_slots(), DeviceId(16), "Button1").option_lane(),
            Some(Lane::Key1)
        );
        profile.input.select_input_mode =
            crate::config::profile_config::SelectInputModeConfig::Key9;
        let keys = SceneInputResolver::from_profile(&profile.input);
        assert_eq!(
            pad(&keys, both_slots(), DeviceId(16), "Button1").nine_key_lane(),
            Some(Lane::Key5)
        );
    }
}
