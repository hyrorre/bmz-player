use super::*;
use crate::input::gamepad::{GamepadAxisTickEvent, GamepadButtonEvent, GamepadPollOutput};
use bmz_gameplay::input::backend::monotonic_observation;

enum PlayPadEvent<'a> {
    Button(&'a GamepadButtonEvent),
    Tick(&'a GamepadAxisTickEvent),
}

fn play_pad_events(output: &GamepadPollOutput) -> impl Iterator<Item = PlayPadEvent<'_>> {
    let mut buttons = output.buttons.iter().enumerate().peekable();
    let mut ticks = output.axis_ticks.iter().peekable();
    std::iter::from_fn(move || {
        if let Some((index, _)) = buttons.peek()
            && ticks.peek().is_none_or(|tick| *index < tick.buttons_before)
        {
            return buttons.next().map(|(_, button)| PlayPadEvent::Button(button));
        }
        ticks.next().map(PlayPadEvent::Tick)
    })
}

fn scratch_tick_at(timestamp: DeviceTimestamp, now: (Instant, u128)) -> Instant {
    let (now, now_ns) = now;
    let age_ns = match timestamp {
        DeviceTimestamp::MonotonicNs(captured_ns) => now_ns.saturating_sub(captured_ns),
        _ => 0,
    };
    let age_ns = u64::try_from(age_ns).unwrap_or(u64::MAX);
    now.checked_sub(Duration::from_nanos(age_ns)).unwrap_or(now)
}

fn select_scratch_is_idle(last_tick_at: Option<Instant>, tick_at: Instant) -> bool {
    last_tick_at.is_none_or(|last| {
        tick_at.saturating_duration_since(last)
            > Duration::from_millis(SELECT_ANALOG_SCROLL_TOLERANCE_MS)
    })
}

// The worker reports lane_cover_changing asynchronously. A scratch tick in
// the same input batch as E1/E2 must use the current device holds.
fn analog_option_mode(
    active: Option<&crate::gameplay_runtime::PlaySessionObservation>,
    pending: bool,
    second: bool,
    e1: bool,
    e2: bool,
) -> Option<PlayAnalogOptionMode> {
    if !active.map_or(pending, |session| !second || session.local_player.is_some()) {
        return None;
    }
    match (e1, e2) {
        (true, false) => Some(PlayAnalogOptionMode::LaneCover),
        (false, true) => Some(PlayAnalogOptionMode::GreenNumber),
        _ => None,
    }
}

impl WinitApp {
    pub(super) fn consume_captured_gamepad_events(&mut self) {
        self.midi.configure(&self.boot.app_config.input.midi);
        for event in self.midi.poll() {
            if self.jobs.profile_change.is_none() {
                let control = ControlInputEvent {
                    device: event.device,
                    physical: Some(event.control.clone()),
                    pressed: event.kind == bmz_core::input::InputKind::Press,
                    repeat: false,
                    timestamp: event.timestamp,
                    synthesized_analog_axis: false,
                };
                self.route_captured_control(control, event);
            }
        }
        let should_log_raw_input = self.should_log_gamepad_key_config_raw_input();
        let configs = gamepad_scratch_configs(&self.boot.profile_config.input);
        let slots = crate::input::gamepad::GamepadSlotMap::from_device_ids(
            resolve_gamepad_runtime_slots(&self.boot.app_config.input, self.gamepad.as_ref()),
        );
        self.update_gamepad_slot_assignment(slots);
        // アナログ皿の側ごとの設定も、進行中のプレーは開始時の割り当てで扱う。
        let analog_slots = self.input_slots();
        let Some(gamepad) = &mut self.gamepad else { return };
        gamepad.set_analog_config(configs, analog_slots);
        let backend_name = gamepad.name();
        let output = gamepad.poll();
        if self.jobs.profile_change.is_some() {
            return;
        }
        if self.input.should_discard_gamepad_output(self.ui.focused) {
            for event in output
                .buttons
                .iter()
                .filter(|event| should_route_gamepad_event_while_discarding(event.pressed))
            {
                self.route_gamepad_button_event(event);
            }
            if self.ui.focused
                && let Some(pressed_buttons) = output.pressed_buttons.as_deref()
            {
                self.resync_gamepad_pressed_controls(pressed_buttons);
            }
            self.reset_select_analog_scroll();
            self.reset_play_analog_scroll();
            self.clear_result_ir_scroll_input();
            return;
        }
        if should_log_raw_input {
            for event in &output.raw_events {
                log_gamepad_key_config_raw_event(backend_name, event);
            }
        }
        #[cfg(all(windows, feature = "experimental-gameinput"))]
        if let Some(diagnostics) = gamepad.gameinput_diagnostics()
            && diagnostics.reading_count > 0
        {
            tracing::trace!(
                reading_count = diagnostics.reading_count,
                oldest_reading_age_us = diagnostics.oldest_reading_age_us,
                "GameInput main-thread poll"
            );
        }
        let playing = self.play.active_play.is_some() || self.play.pending_play_start.is_some();
        if playing {
            for event in play_pad_events(&output) {
                match event {
                    PlayPadEvent::Button(button) => self.route_gamepad_button_event(button),
                    PlayPadEvent::Tick(tick) => self.route_gamepad_axis_tick(tick),
                }
            }
        } else {
            for event in &output.buttons {
                self.route_gamepad_button_event(event);
            }
        }
        if self.ui.focused
            && let Some(pressed_buttons) = output.pressed_buttons.as_deref()
        {
            self.resync_gamepad_pressed_controls(pressed_buttons);
        }
        if !playing {
            for tick in &output.axis_ticks {
                self.route_gamepad_axis_tick(tick);
            }
        }
    }

    /// 論理スロットの割り当てが変わったら、押下中の入力を新しい割り当てで解決し直す。
    pub(super) fn update_gamepad_slot_assignment(
        &mut self,
        slots: crate::input::gamepad::GamepadSlotMap,
    ) {
        if self.input.gamepad_slots == slots {
            return;
        }
        self.input.gamepad_slots = slots;
        self.cancel_select_ir_battle_hold();
        // 旧割り当てで始めた長押しは、新しい割り当てへ Release だけを送らないよう破棄する。
        self.clear_select_hold();
        self.reset_select_analog_scroll();
        self.sync_select_holds_from_pressed_controls();
        self.reconcile_select_option_session();
        // 進行中のプレーは開始時の割り当てのまま続ける。プレー側の状態は変えない。
        if self.play_session_gamepad_slots().is_none() {
            self.reset_play_analog_scroll();
        }
    }

    pub(super) fn route_gamepad_button_event(
        &mut self,
        event: &crate::input::gamepad::GamepadButtonEvent,
    ) {
        if self.jobs.profile_change.is_some() {
            return;
        }
        let control_event = ControlInputEvent::gamepad_button(event);
        let mut device_event = crate::input::gamepad::to_device_input_event(event);
        if should_bypass_analog_scratch_bounce(
            event,
            self.play.play_option_input.as_ref().map(|input| &input.binding),
        ) {
            device_event.bounce_policy = InputBouncePolicy::AnalogScratch;
        }
        self.route_captured_control(control_event, device_event);
    }

    fn route_captured_control(
        &mut self,
        control_event: ControlInputEvent,
        device_event: bmz_gameplay::input::backend::DeviceInputEvent,
    ) {
        use bmz_gameplay::input::backend::PhysicalControl;
        let (name, midi) = match &device_event.control {
            PhysicalControl::GamepadButton(name) => (name, false),
            PhysicalControl::Midi(name) => (name, true),
            _ => return,
        };
        let pressed = control_event.pressed;
        let navigation_blocked =
            self.select_navigation_blocks_buffered_input(control_event.timestamp);
        if self.route_select_navigation_control(&control_event, navigation_blocked) {
            return;
        }
        self.input.track_control(&control_event);
        let input = self.resolve_control_event(control_event);
        let released = self.release_select_ir_battle_hold(&input, Some(device_event.clone()));
        // holdは物理状態を正とする。2回押しなどの単発操作はこの後のフィルターを通す。
        self.sync_select_holds_from_pressed_controls();
        self.sync_play_control_holds_from_pressed_controls();
        if released {
            return;
        }
        if self.detail_options_blocks_held_input(&input) {
            return;
        }
        if self.viewer_waiting {
            self.sync_viewer_wait_exit_holds();
            return;
        }
        // キーコンフィグの入力待ちは解決前の生の名前を使い、通常操作へ流さない。
        if self.capture_egui_key_config_button(name, pressed, midi) {
            return;
        }
        if pressed
            && self.select_viewer.is_none()
            && self.select.key_config_edit.is_none()
            && input.scene().has_shortcut(InputActionConfig::OpenRandomTrainer)
            && !self.arena_select_locked()
        {
            if let Some(egui) = self.ui.egui.as_mut() {
                egui.open_random_trainer();
            }
            self.select.select_exit_hold_started_at = None;
            self.update_select_option_panel();
            return;
        }
        if in_settings_stack(&self.select.folder_stack)
            && self.select.key_config_edit.as_ref().is_some_and(|session| session.listening)
        {
            if pressed {
                self.apply_key_config_button(name, midi);
            }
            return;
        }
        if matches!(self.view_state(), AppViewState::Select)
            && self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(false))
        {
            self.reset_detail_options_input();
            return;
        }
        let device_event = self.filter_app_input_bounce(device_event);
        if matches!(self.view_state(), AppViewState::Select) && self.arena_select_locked() {
            if device_event.is_some() {
                self.arena_route_locked_input(&input);
            }
            return;
        }
        if self.route_select_option_session_event(&input, device_event.is_some()) {
            return;
        }
        if device_event.is_none() {
            return;
        }
        if self.route_detail_options_input(&input) {
            return;
        }
        if (self.detail_options_enabled() || self.select.option_session.opened_by_click)
            && self.select.select_option_panel == 1
        {
            if input.pressed() {
                let changed = if let Some(cycle) = target_cycle_from_input(input.scene()) {
                    if input.synthesized_analog_axis() {
                        return;
                    }
                    self.apply_target_option_cycle(cycle);
                    true
                } else {
                    self.apply_play_option_input(input.scene())
                };
                if changed {
                    self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                }
            }
            return;
        }
        // Gameplay input was delivered by InputCapture.
        if self.viewer_waiting {
            return;
        }
        self.route_gamepad_button(&input);
    }

    pub(super) fn resync_gamepad_pressed_controls(
        &mut self,
        pressed_buttons: &[crate::input::gamepad::GamepadPressedButton],
    ) {
        self.input.replace_gamepad_pressed_controls(pressed_buttons);
        if self.select_navigation_pending() {
            self.input.suppress_select_navigation_holds();
        }
        self.sync_select_holds_from_pressed_controls();
        self.reconcile_select_option_session();
        self.sync_play_control_holds_from_pressed_controls();
        self.sync_viewer_wait_exit_holds();
    }

    pub(super) fn should_log_gamepad_key_config_raw_input(&self) -> bool {
        self.select
            .key_config_edit
            .as_ref()
            .is_some_and(|session| session.listening && session.target.slot().is_controller())
            || self
                .ui
                .egui
                .as_ref()
                .is_some_and(crate::ui::EguiLayer::key_config_controller_listening)
    }

    fn route_gamepad_axis_tick(&mut self, event: &GamepadAxisTickEvent) {
        let GamepadAxisTickEvent {
            device_id, name: axis, timestamp, ticks, rotation_counts, ..
        } = event;
        let (device, ticks) = (*device_id, *ticks);
        if self.select_navigation_blocks_buffered_input(*timestamp) {
            if self.resolve_gamepad_axis_tick(device, axis, ticks).scene_scroll.is_some() {
                self.suppress_select_analog_until_idle_at(scratch_tick_at(
                    *timestamp,
                    monotonic_observation(),
                ));
            }
            return;
        }
        // 待ち受け中は合成 Press を待たず、回り続けている軸の tick も直接捕捉する。
        let control = format!("{axis}{}", if ticks > 0 { "+" } else { "-" });
        if self.capture_egui_key_config_axis(&control) {
            return;
        }
        if self.select.key_config_edit.as_ref().is_some_and(|session| session.listening) {
            self.apply_key_config_button(&control, false);
            return;
        }
        if self.viewer_waiting {
            return;
        }
        let practice_config = self
            .play
            .practice_session
            .as_ref()
            .is_some_and(|practice| practice.phase == PracticePhase::Config);
        if practice_config
            && !self.play.play_e1_held
            && !self.play.play_e2_held
            && self.apply_practice_analog_cursor_ticks(device, axis, ticks)
        {
            return;
        }
        let control = PhysicalControl::GamepadButton(control);
        if !practice_config && let Some(play) = &mut self.play.play_option_input {
            accumulate_axis_rotation(
                play,
                self.play.play_ending.is_some(),
                &self.boot.profile_config.input,
                device,
                &control,
                *rotation_counts,
            );
        }
        // tick ごとにデバイスと方向を解決してから合算する。
        let tick = self.resolve_gamepad_axis_tick(device, axis, ticks);
        let second = self
            .play
            .play_option_input
            .as_ref()
            .is_some_and(|input| input.player2(device, &control));
        if self.apply_play_analog_option_ticks(tick.play_scroll, second) {
            return;
        }
        if self.accumulate_result_ir_analog_ticks(tick.scene_scroll) {
            return;
        }
        if let Some(delta) = tick.scene_scroll {
            self.accumulate_select_analog_ticks(
                delta,
                scratch_tick_at(*timestamp, monotonic_observation()),
            );
        }
    }

    pub(super) fn apply_practice_analog_cursor_ticks(
        &mut self,
        device: DeviceId,
        axis: &str,
        ticks: i32,
    ) -> bool {
        let is_config = self
            .play
            .practice_session
            .as_ref()
            .is_some_and(|practice| practice.phase == PracticePhase::Config);
        if !is_config {
            return false;
        }
        if self.play.play_ending.is_some() {
            return true;
        }
        let Some(delta) = crate::app::play_flow_practice::practice_analog_cursor_delta(
            device,
            axis,
            ticks,
            self.play.play_option_input.as_ref(),
        ) else {
            return false;
        };
        let now = Instant::now();
        let idle = self.play.play_analog_last_tick_at.is_none_or(|last| {
            now.duration_since(last) > Duration::from_millis(SELECT_ANALOG_SCROLL_TOLERANCE_MS)
        });
        self.play.play_analog_last_tick_at = Some(now);
        if idle {
            self.play.play_analog_scroll_buffer = 0;
        }
        self.play.play_analog_scroll_buffer += delta;

        let ticks_per_scroll = self.boot.profile_config.input.analog_ticks_per_scroll.max(1) as i32;
        let steps =
            take_analog_scroll_steps(&mut self.play.play_analog_scroll_buffer, ticks_per_scroll);
        if let Some(practice) = &mut self.play.practice_session {
            for _ in 0..steps.abs() {
                crate::screens::practice::move_practice_cursor(
                    &mut practice.cursor,
                    practice.is_double,
                    steps > 0,
                );
            }
        }
        true
    }

    /// プレイ中の E1/E2 + アナログSCR。現在のプレイ用 SCR 設定で解決した寄与を受け取る。
    fn apply_play_analog_option_ticks(&mut self, play_scroll: Option<i32>, second: bool) -> bool {
        let Some(delta) = play_scroll else {
            return false;
        };
        let (e1, e2, buffer, last_tick) = if second {
            let controls = &mut self.play.player2_controls;
            (
                controls.holds.0,
                controls.holds.1,
                &mut controls.analog_buffer,
                &mut controls.analog_at,
            )
        } else {
            (
                self.play.play_e1_held,
                self.play.play_e2_held,
                &mut self.play.play_analog_scroll_buffer,
                &mut self.play.play_analog_last_tick_at,
            )
        };
        let active = self.play.active_play.as_ref().map(|play| &play.running.session);
        let pending = self.play.play_ready_sound_started_at.is_none()
            && self
                .play
                .pending_play_start
                .as_ref()
                .is_some_and(|play| !second || play.local_lane.is_some());
        let Some(mode) = analog_option_mode(active, pending, second, e1, e2)
            .filter(|_| self.play.play_ending.is_none())
        else {
            *buffer = 0;
            *last_tick = None;
            return false;
        };
        let now = Instant::now();
        if last_tick.is_none_or(|t| {
            now.duration_since(t) > Duration::from_millis(SELECT_ANALOG_SCROLL_TOLERANCE_MS)
        }) {
            *buffer = 0;
        }
        *last_tick = Some(now);
        *buffer = buffer.saturating_add(delta);
        let ticks_per_scroll = self.boot.profile_config.input.analog_ticks_per_scroll.max(1) as i32;
        let steps = take_analog_scroll_steps(buffer, ticks_per_scroll);
        let mut apply = |action| {
            if second {
                self.apply_player2_lane_action(action)
            } else {
                self.apply_play_lane_action(action)
            }
        };
        if steps == 0 {
            // 回転量が1段階に届かなくても、スクラッチが反応した時点でFloatingを再計算する。
            if mode == PlayAnalogOptionMode::LaneCover {
                apply(PlayLaneAction::AnalogLaneCoverDelta(0.0));
            }
            return true;
        }

        let change = if steps > 0 { LaneCoverChange::Down } else { LaneCoverChange::Up };
        let action = match mode {
            PlayAnalogOptionMode::LaneCover => PlayLaneAction::AnalogLaneCoverDelta(
                lane_cover_change_step(change) * steps.abs() as f32,
            ),
            PlayAnalogOptionMode::GreenNumber => PlayLaneAction::GreenNumberDelta(
                green_number_change_step(green_number_change_from_analog_steps(steps))
                    * steps.abs(),
            ),
        };
        apply(action);
        true
    }

    /// 選曲画面のアナログスクラッチ tick を蓄積する。回転量比例スクロール用。
    pub(super) fn accumulate_select_analog_ticks(&mut self, delta: i32, tick_at: Instant) {
        if !matches!(self.view_state(), AppViewState::Select)
            || self.play.active_play.is_some()
            || self.play.pending_decide.is_some()
            || self.play.pending_play_start.is_some()
            || self.select.key_config_edit.is_some()
            || (self.select.select_option_panel == 3 && self.select.settings_edit.is_none())
            || self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(false))
            || self.arena_select_locked()
        {
            return;
        }
        // tick が途切れていたら古い端数を捨てる (beatoraja の 200ms tolerance 相当)
        let idle = select_scratch_is_idle(self.select.select_analog_last_tick_at, tick_at);
        self.select.select_analog_last_tick_at =
            self.select.select_analog_last_tick_at.max(Some(tick_at));
        update_analog_scroll_buffer(
            &mut self.select.select_analog_scroll_buffer,
            &mut self.select.select_analog_suppress_until_idle,
            idle,
            delta,
        );
    }

    /// キーコンフィグ確定/キャンセル後、回転中のスクラッチが止まるまで
    /// アナログスクロールを無効化する。
    pub(super) fn suppress_select_analog_until_idle(&mut self) {
        self.suppress_select_analog_until_idle_at(Instant::now());
    }

    fn suppress_select_analog_until_idle_at(&mut self, at: Instant) {
        self.select.select_analog_suppress_until_idle = true;
        self.select.select_analog_scroll_buffer = 0;
        self.select.select_analog_last_tick_at =
            self.select.select_analog_last_tick_at.max(Some(at));
    }

    pub(super) fn reset_select_analog_scroll(&mut self) {
        self.select.select_analog_scroll_buffer = 0;
        self.select.select_analog_last_tick_at = None;
        self.select.select_analog_suppress_until_idle = false;
    }

    pub(super) fn reset_play_analog_scroll(&mut self) {
        self.play.play_analog_scroll_buffer = 0;
        self.play.play_analog_last_tick_at = None;
    }

    pub(super) fn accumulate_result_ir_analog_ticks(&mut self, scene_scroll: Option<i32>) -> bool {
        if !matches!(self.view_state(), AppViewState::Result) {
            return false;
        }
        let Some(delta) = scene_scroll else {
            return false;
        };
        if !self.result_ir_scroll_interactive() {
            self.reset_result_ir_analog_scroll();
            return true;
        }

        let now = Instant::now();
        let scroll = &mut self.result.result_ir_scroll;
        let idle = scroll.analog_last_tick_at.is_none_or(|last| {
            now.duration_since(last) > Duration::from_millis(SELECT_ANALOG_SCROLL_TOLERANCE_MS)
        });
        scroll.analog_last_tick_at = Some(now);
        if idle {
            scroll.analog_buffer = 0;
        }
        scroll.analog_buffer += delta;
        true
    }

    pub(super) fn advance_result_ir_analog_scroll(&mut self) {
        if !self.ui.focused
            || !matches!(self.view_state(), AppViewState::Result)
            || !self.result_ir_scroll_interactive()
        {
            self.reset_result_ir_analog_scroll();
            return;
        }
        let ticks_per_scroll = self.boot.profile_config.input.analog_ticks_per_scroll.max(1) as i32;
        let rows = take_analog_scroll_steps(
            &mut self.result.result_ir_scroll.analog_buffer,
            ticks_per_scroll,
        );
        for _ in 0..rows.abs() {
            self.scroll_result_ir_rows(rows.signum());
        }
    }

    pub(super) fn reset_result_ir_analog_scroll(&mut self) {
        let scroll = &mut self.result.result_ir_scroll;
        scroll.analog_buffer = 0;
        scroll.analog_last_tick_at = None;
    }

    /// 蓄積したアナログ tick を analog_ticks_per_scroll ごとに 1 移動へ変換する。
    /// beatoraja MusicSelectInputProcessor の analogScrollBuffer と同じ仕組み。
    pub(super) fn advance_select_analog_scroll(&mut self) {
        if self.ui.egui.as_ref().is_some_and(|ui| ui.blocks_game_input(false)) {
            self.reset_select_analog_scroll();
            return;
        }
        if !self.ui.focused || self.arena_select_locked() {
            self.reset_select_analog_scroll();
            return;
        }
        if !matches!(self.view_state(), AppViewState::Select) {
            self.reset_select_analog_scroll();
            return;
        }
        if self.select.key_config_edit.is_some() {
            self.reset_select_analog_scroll();
            return;
        }
        let ticks_per_scroll = self.boot.profile_config.input.analog_ticks_per_scroll.max(1) as i32;
        let mov = take_analog_scroll_steps(
            &mut self.select.select_analog_scroll_buffer,
            ticks_per_scroll,
        );
        if mov == 0 {
            return;
        }
        if self.select.settings_edit.is_some() {
            let direction = settings_edit_direction_from_analog_scroll(mov);
            for _ in 0..mov.abs() {
                self.adjust_settings_edit(direction);
            }
            return;
        }
        if self.detail_options_active() {
            self.move_detail_options_with_scroll(mov, select_analog_scroll_duration(mov));
            return;
        }
        if self.select.select_option_panel > 1 {
            self.reset_select_analog_scroll();
            return;
        }
        if self.select.select_option_panel == 1 {
            let cycle = if mov > 0 { TargetCycle::Next } else { TargetCycle::Previous };
            for _ in 0..mov.abs() {
                self.apply_target_option_cycle(cycle);
            }
            self.play_system_sound(crate::system_sound::SoundType::OptionChange);
        } else {
            self.move_selection_with_scroll(
                if mov > 0 { SelectMove::Next } else { SelectMove::Previous },
                mov,
                select_analog_scroll_duration(mov),
            );
        }
    }

    pub(super) fn route_gamepad_button(&mut self, input: &ResolvedInput) {
        let pressed = input.pressed();
        let synthesized_analog_axis = input.synthesized_analog_axis();
        let has_play_control_context =
            self.play.active_play.is_some() || self.play.pending_play_start.is_some();
        let control = *input.scene();
        if pressed
            && self.select.key_config_edit.is_none()
            && control.has_shortcut(InputActionConfig::Screenshot)
        {
            self.request_manual_screenshot();
            return;
        }
        if self.route_practice_lane_control(input) {
            return;
        }
        if should_route_quick_retry_input(pressed, false, self.play.play_ending.is_some())
            && self.handle_quick_retry_control(input)
        {
            return;
        }
        let folder_exit_controls = self.tracks_autoplay_folder_exit_controls();
        let mut play_e1_control = false;
        if folder_exit_controls {
            let update = self.update_play_hold_controls(input);
            if update.stopped {
                return;
            }
            play_e1_control = update.e1;
        }
        if pressed && self.begin_play_fadeout_after_final_notes_control(input) {
            return;
        }
        if self.play.play_ending.is_some() {
            return;
        }
        if has_play_control_context && !folder_exit_controls {
            let update = self.update_play_hold_controls(input);
            if update.stopped {
                return;
            }
            play_e1_control = update.e1;
        }
        let (e1, e2) = self.modifier_holds(input);
        let play_option_control = pressed
            .then(|| {
                play_option_control_for_input(
                    input,
                    e1,
                    e2,
                    self.play.play_option_input.as_ref(),
                    &self.boot.profile_config.input,
                )
            })
            .flatten();
        let play_option_lane_action = play_option_control
            .and_then(|action| lane_action_from_option(action, synthesized_analog_axis));
        if has_play_control_context {
            self.update_lane_cover_key_hold(input, false);
        }
        if pressed {
            let lane_cover_changing = self.play.active_play.is_some() && (e1 || e2);
            if lane_cover_changing && play_option_control.is_some() {
                let Some(action) = play_option_lane_action else {
                    return;
                };
                self.apply_lane_action_from_input(input, action);
                // Gamepad play input was already queued in consume_captured_gamepad_events.
            }
        }
        if !pressed {
            if let Some(source) = input.source() {
                self.clear_select_hold_control(source);
            }
            // E1/E2 の押下状態は入力元ごとの押下集合から集約済み。
            return;
        }

        // プレイ中: Start / E1 の2回連続押しでレーンカバー表示切替。
        // プレイ入力自体は push_shared_event で処理済み。
        if self.play.active_play.is_some() {
            if play_e1_control {
                self.double_press_from_input(input);
            }
            return;
        }

        if self.play.pending_decide.is_some() {
            if self.update_decide_cancel_control_state(input) {
                return;
            }
            if let Some(action) = scene_decide_action(input) {
                self.begin_decide_fadeout(matches!(action, DecideAction::Cancel));
            }
            return;
        }

        if self.play.pending_play_start.is_some() {
            if play_option_control.is_some() {
                if let Some(action) = play_option_lane_action {
                    self.apply_lane_action_from_input(input, action);
                }
                return;
            }
            if play_e1_control {
                self.double_press_from_input(input);
            }
            return;
        }

        // コース曲間の中間リザルト: リトライ無効、次の曲へ進むだけ。
        // retry を持つ単曲リザルト分岐より先に評価する。
        if self.is_course_intermediate_result() {
            if self.request_result_exit_skip_for_control(input) {
                return;
            }
            if self.result.result_exit.is_none() {
                if self.handle_course_intermediate_control(input) {
                    return;
                }
                if self.result_input_ready() && scene_result_action(input).is_some() {
                    self.begin_result_exit(self.course_intermediate_exit_action());
                }
            }
            return;
        }

        // リザルト画面
        if self.result.finished_play.is_some() && self.result.finished_course.is_none() {
            // フェードアウト中でも Key5/Key7 の押下状態は追跡する。
            self.sync_result_lane_holds_from_pressed_controls();
            if self.request_result_exit_skip_for_control(input) {
                return;
            }
            // 終了アニメーション中 (result_exit=Some) は held 追跡のみ行う。
            if self.result.result_exit.is_none() {
                if self.handle_result_control(input) {
                    return;
                }
                if self.result_input_ready()
                    && let Some(action) = scene_result_action(input)
                {
                    self.apply_result_action(action, false);
                }
            }
            return;
        }

        // コース（段位）リザルト: Key5/Key7 はフェードアウト後の hold 状態で
        // retry arrange を決める。コントローラーに固定の操作はなく、鍵盤の割り当てだけで判定する。
        if self.result.finished_course.is_some() {
            self.sync_result_lane_holds_from_pressed_controls();
            if self.request_result_exit_skip_for_control(input) {
                return;
            }
            if self.result.result_exit.is_none() {
                if self.handle_course_result_control(input) {
                    return;
                }
                if self.result_input_ready()
                    && let Some(action) = scene_result_action(input)
                {
                    self.apply_result_action(action, true);
                }
            }
            return;
        }

        if self.select.option_session.opened_by_click
            && self.select.select_option_panel != 1
            && !self.owned_key_filter_active()
        {
            return;
        }
        if in_settings_stack(&self.select.folder_stack) {
            let _ = self.route_settings_control(input);
            return;
        }

        if self.select.select_option_panel == 0
            && control.is_ir_battle_hold()
            && let Some(source) = input.source()
            && self.begin_select_ir_battle_hold(source.clone(), scene_select_action(input))
        {
            return;
        }

        if self.select.select_option_panel == 0
            && self.select_ir_scope_toggle_is_e3()
            && control.is_e3()
            && self.toggle_select_ir_scope()
        {
            return;
        }

        if should_toggle_select_gauge_auto_shift(
            &control,
            self.input.start_held,
            self.input.select_held,
        ) {
            self.toggle_gauge_auto_shift();
            self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            return;
        }

        if should_toggle_select_judge_auto_adjust(
            &control,
            self.input.start_held,
            self.input.select_held,
        ) {
            self.toggle_visual_offset_auto_adjust();
            self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            return;
        }

        if control.is_start() || control.is_e2() {
            // パネルの開閉は押下集合から集約した E1/E2 の状態で決める。
            return;
        }

        if self.select.select_option_panel != 0 {
            // LR2 panels 2..7 are operated with the mouse; ASSIST / DETAIL are in F1 settings.
            if self.select.select_option_panel > 1 && self.lr2_select_active() {
                return;
            }
            if self.select.select_option_panel == 1
                && let Some(cycle) = target_cycle_from_input(&control)
            {
                if synthesized_analog_axis {
                    return;
                }
                self.apply_target_option_cycle(cycle);
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
                return;
            }
            let option_changed = match self.select.select_option_panel {
                1 => self.apply_play_option_input(&control),
                2 => {
                    self.apply_legacy_assist_input(&control);
                    return;
                }
                3 => self.apply_detail_option_control(&control),
                _ => false,
            };
            if option_changed {
                self.play_system_sound(crate::system_sound::SoundType::OptionChange);
            }
            return;
        }

        if matches!(self.view_state(), AppViewState::Select)
            && let Some(action) = scene_select_action(input)
        {
            self.apply_select_action(action, input.source());
        }
    }
}

fn accumulate_axis_rotation(
    play: &mut PlayOptionInput,
    ending: bool,
    input: &crate::config::profile_config::ProfileInputConfig,
    device: DeviceId,
    control: &PhysicalControl,
    rotation_counts: f64,
) {
    if ending {
        return;
    }
    if let Some(binding) = play.binding.resolve_entry(device, control)
        && binding.lane.is_scratch()
    {
        let pad = if play.gamepad_slots().player_for_device(device) == Some(2) {
            &input.gamepad2
        } else {
            &input.gamepad1
        };
        let degrees =
            rotation_counts * (360. / 144.) * f64::from(pad.analog_scratch_rotation_scale);
        let side = usize::from(binding.lane == bmz_core::lane::Lane::Scratch2);
        let (signed, travel) = &mut play.analog_rotation[side];
        *signed += if binding.scratch_direction == Some(bmz_core::input::ScratchDirection::Up) {
            degrees
        } else {
            -degrees
        };
        *travel += degrees;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_core::key_mode::InputKeyMode;

    #[test]
    fn play_scratch_between_press_and_release_uses_the_modifier_at_capture_time() {
        let button = |pressed, time| GamepadButtonEvent {
            device_id: DeviceId(16),
            name: "Start".into(),
            pressed,
            timestamp: DeviceTimestamp::MonotonicNs(time),
            synthesized_analog_axis: false,
        };
        let mut timeout = button(false, 100);
        timeout.synthesized_analog_axis = true;
        let mut output = GamepadPollOutput { buttons: vec![timeout], ..Default::default() };
        output.append_ui_events(&mut GamepadPollOutput {
            buttons: vec![button(true, 2), button(false, 4)],
            axis_ticks: [1, 2, 3, 4, 5]
                .map(|time| GamepadAxisTickEvent {
                    buttons_before: usize::from(time >= 2) + usize::from(time >= 4),
                    device_id: DeviceId(16),
                    name: "Axis2".into(),
                    ticks: 1,
                    rotation_counts: 1.,
                    timestamp: DeviceTimestamp::MonotonicNs(time),
                })
                .into(),
            ..Default::default()
        });
        let mut held = false;
        let mut adjusted = vec![];
        for event in play_pad_events(&output) {
            match event {
                PlayPadEvent::Button(button) => held = button.pressed,
                PlayPadEvent::Tick(tick) if held => adjusted.push(tick.timestamp),
                _ => {}
            }
        }
        assert_eq!(adjusted, [DeviceTimestamp::MonotonicNs(2), DeviceTimestamp::MonotonicNs(3)]);
    }

    #[test]
    fn local_battle_scratch_uses_live_holds_before_the_worker_publishes() {
        use crate::gameplay_runtime::PlaySessionObservation;
        use crate::screens::play_session::{PlaySessionOptions, build_game_session};
        use PlayAnalogOptionMode::{GreenNumber, LaneCover};
        let profile = ProfileConfig::new_default("default", "Default", 1);
        let session = build_game_session(
            std::sync::Arc::new(crate::app::tests::app_test_chart()),
            &profile,
            PlaySessionOptions::default(),
        );
        let mut observation = PlaySessionObservation::from_session(&session);
        assert!(!observation.lane_cover_changing);
        assert_eq!(analog_option_mode(Some(&observation), false, true, true, false), None);
        observation.local_player = Some(Box::new(observation.clone()));
        for second in [false, true] {
            let mode = |e1, e2| analog_option_mode(Some(&observation), false, second, e1, e2);
            assert_eq!(mode(true, false), Some(LaneCover));
            assert_eq!(mode(false, true), Some(GreenNumber));
            assert_eq!(mode(true, true), None);
        }
        observation.lane_cover_changing = true;
        assert_eq!(analog_option_mode(Some(&observation), false, false, false, false), None);
        assert_eq!(analog_option_mode(None, true, true, true, false), Some(LaneCover));
        assert_eq!(analog_option_mode(None, false, false, true, false), None);
    }

    #[test]
    fn ending_keeps_previous_axis_travel_but_ignores_new_ticks() {
        use bmz_gameplay::input::binding::{BindingEntry, LaneBinding};
        let binding = LaneBinding {
            entries: vec![BindingEntry {
                device: None,
                control: PhysicalControl::GamepadButton("Axis2+".into()),
                lane: bmz_core::lane::Lane::Scratch,
                scratch_direction: Some(bmz_core::input::ScratchDirection::Up),
            }],
        };
        let mut play = PlayOptionInput::from_bindings_for_test(
            InputKeyMode::K7,
            binding,
            LaneBinding { entries: vec![] },
        );
        let input = crate::config::play_input::default_profile_input();
        for ending in [false, true] {
            accumulate_axis_rotation(
                &mut play,
                ending,
                &input,
                DeviceId(16),
                &PhysicalControl::GamepadButton("Axis2+".into()),
                36.,
            );
            assert_eq!(play.analog_rotation[0], (90., 90.));
        }
    }

    #[test]
    fn delayed_scratch_ticks_use_the_captured_gap_to_end_suppression() {
        let observation = (Instant::now(), 600_000_000);
        let at = |ns| scratch_tick_at(DeviceTimestamp::MonotonicNs(ns), observation);
        let last_blocked = at(270_000_000);
        let mut suppressed = true;
        let mut scroll = 0;
        update_analog_scroll_buffer(
            &mut scroll,
            &mut suppressed,
            select_scratch_is_idle(Some(last_blocked), at(290_000_000)),
            2,
        );
        assert!(suppressed);
        assert_eq!(scroll, 0);
        update_analog_scroll_buffer(
            &mut scroll,
            &mut suppressed,
            select_scratch_is_idle(Some(at(290_000_000)), at(510_000_000)),
            3,
        );
        assert!(!suppressed);
        assert_eq!(scroll, 3);
    }
}
