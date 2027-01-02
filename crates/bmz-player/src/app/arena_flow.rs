//! The arena in the application: entering and leaving a room, what is done with the events of
//! the network task every frame, and keeping ordinary play from starting while in a room.
//!
//! `select` and `play` hold what the application does for a battle; `battle` holds its state.

use bmz_arena::ArenaSnapshot;
use bmz_arena_client::{ArenaHandle, RoomTarget};
use bmz_arena_proto::{PickMode, PlayExtras, RoomSettings, SeatLink};
use bmz_core::freq::clamp_freq_semitones;

use super::*;
use crate::screens::play_session::arena_options::{configured_extras, key_conversion};
use crate::screens::play_start::ArenaPlayTag;
use crate::ui::{ArenaJoinedView, ArenaRoomView, ArenaSeatView, ArenaUiAction, ArenaUiView};

pub(super) mod battle;
mod convert;
mod health;
pub(super) mod lines;
mod play;
pub(super) mod select;
pub(super) mod session;
pub(super) mod state;
#[cfg(test)]
pub(in crate::app) mod tests;

use lines::{ArenaLineInput, arena_lines};
use session::{ArenaEffect, ExitPress, PollInput};
use state::{
    ArenaPhase, ArenaRuntime, arena_freq_after, arena_options, leave_block, player_status,
    room_id_from_input,
};

/// What can be done with the battle now, or why a proposal cannot be made.
fn action_hints(snapshot: &ArenaSnapshot) -> Vec<&'static str> {
    let allowed = &snapshot.allowed;
    let mut hints = Vec::new();
    match allowed.propose {
        Ok(()) => hints.push("arena-can-propose"),
        Err(code) if battle::open_attempt(snapshot).is_none() => {
            hints.push(battle::refusal_key(Some(code)));
        }
        Err(_) => {}
    }
    if allowed.ready.is_ok() {
        hints.push("arena-can-ready");
    }
    if allowed.cancel.is_ok() || allowed.unready.is_ok() {
        hints.push("arena-can-cancel");
    }
    hints
}

impl WinitApp {
    /// Whether no play may start other than by the start procedure of the room: while entering,
    /// in the room, and until it is left.
    pub(super) fn arena_blocks_ordinary_play(&self) -> bool {
        self.arena.session.is_some()
    }

    /// The gate of the entries to a play: says why it does not start.
    pub(super) fn arena_refuses_ordinary_play(&mut self) -> bool {
        let blocked = self.arena_blocks_ordinary_play();
        if blocked {
            self.show_arena_toast("toast-arena-play-blocked");
        }
        blocked
    }

    fn show_arena_toast(&mut self, key: &str) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        self.show_left_overlay_toast(text.text(key));
    }

    fn show_arena_freq_toast(&mut self, freq: i8) {
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let mut args = crate::i18n::FluentArgs::new();
        args.set("freq", clamp_freq_semitones(freq).to_string());
        self.show_left_overlay_toast(text.format("arena-error-freq-negative", &args));
    }

    /// In a room FREQ cannot be moved below 0. Called after a UI wrote it, with the value
    /// before. Returns whether the value was held back.
    pub(super) fn arena_limit_freq(&mut self, before: i8) -> bool {
        let requested = self.boot.profile_config.play.freq_semitones;
        let limited = arena_freq_after(before, requested);
        if self.arena.session.is_none() || limited == requested {
            return false;
        }
        self.boot.profile_config.play.freq_semitones = limited;
        if limited == 0 {
            let text = Localizer::new(self.boot.profile_config.ui.locale());
            self.show_left_overlay_toast(text.text("arena-error-freq-below-zero"));
        } else {
            self.show_arena_freq_toast(limited);
        }
        true
    }

    /// The settings the room is told before a chart is decided.
    fn arena_status_extras(&self) -> PlayExtras {
        let play = &self.boot.profile_config.play;
        let mut assist = play.assist;
        assist.auto_scratch |= self.boot.profile_config.cli_auto_scratch();
        configured_extras(
            assist,
            clamp_freq_semitones(play.freq_semitones),
            // Off with BATTLE and against an opponent.
            key_conversion(
                self.selected_key_options().available_conversion(),
                play.seven_to_nine_rule_mode,
            ),
        )
    }

    /// The last check, where a play is loaded or installed: an entry that has no gate of its own
    /// ends up here, as does a play of a start procedure that is gone. The next `poll_arena`
    /// returns to the song select.
    pub(super) fn arena_refuses_at_lowest_level(
        &mut self,
        chart_id: i64,
        tag: Option<ArenaPlayTag>,
    ) -> bool {
        if self.arena_admits_play(tag) {
            return false;
        }
        tracing::error!(chart_id, ?tag, "a play was about to start in an arena room; refusing it");
        self.arena.refused_start = true;
        true
    }

    /// The arena is for the normal application on its song select, with nothing being started.
    fn arena_can_enter(&self) -> bool {
        self.arena_page_available()
            && self.view_state() == AppViewState::Select
            && self.current_scene_kind() == AppSceneKind::Select
            && self.deferred_boot.is_none()
            && !self.jobs.profile_change.as_ref().is_some_and(|change| change.switches_profile())
            && self.play.pending_play_preload.is_none()
            && self.play.practice_session.is_none()
            && self.play.active_course.is_none()
            && self.select.autoplay_folder.is_none()
            && !self.select.select_exit_requested
    }

    fn arena_page_available(&self) -> bool {
        self.arena.relay.is_some() && !self.viewer_mode && !self.viewer_waiting
    }

    fn arena_enter(&mut self, room: RoomTarget, settings: RoomSettings) {
        if self.arena.session.is_some() {
            return;
        }
        let Some(Ok(relay)) = self.arena.relay.as_ref().map(|relay| relay.url.clone()) else {
            return;
        };
        if !self.arena_can_enter() {
            self.arena.notice = Some("arena-end-not-in-select");
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            tracing::error!("no async runtime for the arena task");
            self.arena.notice = Some("arena-end-stopped");
            return;
        }
        self.arena_drop_pending_starts();
        self.arena.notice = None;
        self.arena.last_link_generation += 1;
        let generation = self.arena.last_link_generation;
        let options = arena_options(relay, room, &self.boot.profile_config.display_name, settings);
        let handle = ArenaHandle::spawn(generation, options);
        self.arena.session = Some(ArenaRuntime::new(Box::new(handle), generation));
    }

    /// Drop pending selections and starts before the room takes over.
    pub(super) fn arena_drop_pending_starts(&mut self) {
        self.revoke_pending_selection();
        if let Some(session) = &mut self.integrations.external_folders {
            session.cancel_check();
        }
        self.close_select_ir_battle();
        self.cancel_select_ir_battle_hold();
        if let Some(job) = &mut self.jobs.dropped_replay {
            job.cancelled = true;
        }
    }

    /// Run every frame. Nothing here waits for the network.
    pub(super) fn poll_arena(&mut self) {
        if std::mem::take(&mut self.arena.refused_start) {
            self.arena_return_to_select();
        }
        let busy = self.play.pending_play_preload.is_some()
            || self.play.pending_decide.is_some()
            || self.play.pending_play_start.is_some()
            || self.play.active_play.is_some();
        let input = PollInput {
            now: Instant::now(),
            can_enter: self.arena_can_enter(),
            status: player_status(self.current_scene_kind(), busy, self.arena_status_extras()),
        };
        let exit = ExitPress {
            escape_held: self.input.keyboard_key_held("Escape"),
            requested: &mut self.select.select_exit_requested,
            started_at: &mut self.select.select_exit_hold_started_at,
        };
        let effects = self.arena.poll(input, exit);
        self.apply_arena_effects(effects);
        self.arena_check_start();
        self.arena_check_play_end();
        self.arena_follow_selection();
    }

    fn apply_arena_effects(&mut self, effects: Vec<ArenaEffect>) {
        for effect in effects {
            match effect {
                ArenaEffect::Toast(key) => self.show_arena_toast(key),
                ArenaEffect::Joined => {
                    self.arena_drop_pending_starts();
                    if let Some(egui) = self.ui.egui.as_mut() {
                        egui.close_menu();
                    }
                    self.show_arena_toast("toast-arena-joined");
                }
                ArenaEffect::Event(event) => self.apply_arena_event(*event),
                ArenaEffect::StartLost => self.arena_drop_start(),
            }
        }
    }

    /// Leaves the room, or gives up entering it.
    pub(super) fn arena_request_leave(&mut self) {
        let exit = ExitPress {
            escape_held: self.input.keyboard_key_held("Escape"),
            requested: &mut self.select.select_exit_requested,
            started_at: &mut self.select.select_exit_hold_started_at,
        };
        let effects = self.arena.request_leave(exit);
        self.apply_arena_effects(effects);
    }

    /// Whether the long press at the root of the song select closes the application now. In a
    /// room the same press leaves the room instead.
    pub(super) fn should_exit_app_via_select_hold(&mut self) -> bool {
        self.should_exit_via_select_hold() && !self.arena_takes_exit_request()
    }

    /// Returns whether the exit request was used to leave the room.
    fn arena_takes_exit_request(&mut self) -> bool {
        if !self.arena_blocks_ordinary_play() {
            return false;
        }
        self.arena.escape_guard = true;
        self.select.select_exit_hold_started_at = None;
        self.arena_request_leave();
        true
    }

    /// Back to the song select when a play was refused at the lowest level.
    fn arena_return_to_select(&mut self) {
        self.play.pending_decide = None;
        self.play.practice_session = None;
        self.play.practice_chart_zero_time = None;
        self.play.play_ending = None;
        self.play.active_play = None;
        self.abort_pending_play_start();
        self.show_arena_toast("toast-arena-play-blocked");
    }

    /// The lines of the room at the top left.
    pub(super) fn arena_overlay_lines(&self) -> Vec<String> {
        let Some(session) = &self.arena.session else { return Vec::new() };
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let joined = session.phase == ArenaPhase::Joined;
        let leave_progress = (self.view_state() == AppViewState::Select)
            .then_some(self.select.select_exit_hold_started_at)
            .flatten()
            .map(|started| {
                let hold = self.boot.profile_config.select.exit_hold_ms.max(1);
                started.elapsed().as_secs_f32() * 1_000.0 / hold as f32
            });
        arena_lines(
            text,
            &ArenaLineInput {
                snapshot: session.snapshot.as_deref().filter(|_| joined),
                battle: Some(&session.battle),
                scene: player_status(self.current_scene_kind(), false, PlayExtras::default()).scene,
                own_freq: clamp_freq_semitones(self.boot.profile_config.play.freq_semitones),
                reconnecting: session.is_reconnecting(),
                leaving: session.leaving.is_some(),
                leave_progress,
            },
        )
    }

    /// The page of the BMZ menu; `None` keeps the menu as it is without the arena.
    pub(super) fn arena_ui_view(&mut self) -> Option<ArenaUiView> {
        if !self.arena_page_available() {
            return None;
        }
        let health = self.arena.health.state();
        let options_fixed = self.arena_options_fixed();
        let text = Localizer::new(self.boot.profile_config.ui.locale());
        let can_enter = self.arena_can_enter();
        let in_select = self.view_state() == AppViewState::Select;
        let relay = self.arena.relay.as_ref()?;
        let room = match &self.arena.session {
            None => ArenaRoomView::Idle,
            Some(session) => match (session.phase, session.snapshot.as_deref()) {
                (ArenaPhase::Joined, Some(snapshot)) => {
                    let room = &snapshot.room;
                    // While reconnecting it is never refused: the room may not come back.
                    let leave = if in_select || session.is_reconnecting() {
                        leave_block(Some(snapshot), session.leaving.is_some())
                    } else {
                        Some("arena-leave-select-only")
                    };
                    ArenaRoomView::Joined(Box::new(ArenaJoinedView {
                        room_id: snapshot.room_id.0.clone(),
                        is_host: snapshot.is_host,
                        reconnect_seconds_left: session.reconnect_seconds_left(Instant::now()),
                        seats: room
                            .seats
                            .iter()
                            .map(|seat| ArenaSeatView {
                                name: seat.name.clone(),
                                is_you: seat.seat == snapshot.my_seat,
                                is_host: seat.seat == room.host,
                                is_picker: seat.seat == room.picker,
                                connected: seat.link == SeatLink::Connected,
                                scene: seat.scene,
                                options: lines::seat_options(seat.extras, usize::MAX),
                            })
                            .collect(),
                        round: room.round,
                        rounds: room.settings.rounds,
                        pick: room.settings.pick,
                        leave_blocked: leave,
                        last_result: session
                            .battle
                            .last_round
                            .as_ref()
                            .map(|last| lines::result_lines(text, snapshot, last))
                            .unwrap_or_default(),
                        proposal: battle::open_attempt(snapshot).map(|attempt| {
                            format!("{} {}", attempt.chart.title, attempt.chart.subtitle)
                                .trim_end()
                                .to_string()
                        }),
                        actions: action_hints(snapshot),
                    }))
                }
                _ => ArenaRoomView::Connecting,
            },
        };
        Some(ArenaUiView {
            relay: relay.url.as_ref().map(|_| relay.text.clone()).map_err(|error| *error),
            health,
            can_enter,
            notice: self.arena.notice,
            options_fixed,
            room,
        })
    }

    pub(super) fn apply_arena_ui_action(&mut self, action: ArenaUiAction) {
        match action {
            ArenaUiAction::Create { host_picks, rounds } => {
                let pick = if host_picks { PickMode::Host } else { PickMode::Alternate };
                self.arena_enter(
                    RoomTarget::Create { capacity: lines::ROOM_CAPACITY },
                    RoomSettings { pick, rounds },
                );
            }
            ArenaUiAction::Join { room } => {
                if let Some(room) = room_id_from_input(&room) {
                    self.arena_enter(RoomTarget::Join { room }, RoomSettings::default());
                }
            }
            ArenaUiAction::CancelEntry => {
                if self
                    .arena
                    .session
                    .as_ref()
                    .is_some_and(|session| session.phase == ArenaPhase::Entering)
                {
                    self.arena_request_leave();
                }
            }
            ArenaUiAction::Leave => {
                let reconnecting =
                    self.arena.session.as_ref().is_some_and(|session| session.is_reconnecting());
                if reconnecting || self.view_state() == AppViewState::Select {
                    self.arena_request_leave();
                }
            }
            ArenaUiAction::DismissNotice => self.arena.notice = None,
            ArenaUiAction::CheckHealth => {
                if let Some(relay) = &self.arena.relay
                    && relay.url.is_ok()
                {
                    let address = relay.text.clone();
                    self.arena.health.check(&address);
                }
            }
        }
    }

    /// For the end of the application: waits up to a second for the seat to be given back.
    pub(super) async fn arena_shutdown(&mut self) {
        self.arena.shutdown(Duration::from_secs(1)).await;
    }
}
