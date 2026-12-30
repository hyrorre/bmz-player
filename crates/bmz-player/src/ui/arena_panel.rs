//! The arena page of the BMZ menu. It only shows what the app gives it and reports what was
//! asked for.

use bmz_arena_client::RelayUrlError;
use bmz_arena_proto::{PickMode, Scene};

use super::widgets;
use crate::i18n::{FluentArgs, Localizer};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ArenaHealth {
    #[default]
    Unknown,
    Checking,
    Ok,
    Failed,
}

#[derive(Debug, Clone)]
pub struct ArenaUiView {
    /// The address of the development relay, or why it is not used.
    pub relay: Result<String, RelayUrlError>,
    pub health: ArenaHealth,
    /// A room can be made or joined: the app is on the song select.
    pub can_enter: bool,
    /// The i18n key of why the last entry or room ended.
    pub notice: Option<&'static str>,
    /// Something is decided or a battle runs: the decided options cannot be changed.
    pub options_fixed: bool,
    pub room: ArenaRoomView,
}

#[derive(Debug, Clone)]
pub enum ArenaRoomView {
    Idle,
    Connecting,
    Joined(Box<ArenaJoinedView>),
}

#[derive(Debug, Clone)]
pub struct ArenaJoinedView {
    pub room_id: String,
    pub is_host: bool,
    /// `Some` while the connection is lost.
    pub reconnect_seconds_left: Option<u64>,
    pub seats: Vec<ArenaSeatView>,
    pub round: u32,
    pub rounds: u32,
    pub pick: PickMode,
    /// The i18n key of why the room cannot be left now.
    pub leave_blocked: Option<&'static str>,
    /// The lines of the last round; empty before the first one.
    pub last_result: Vec<String>,
    /// The title of the proposed chart.
    pub proposal: Option<String>,
    /// The i18n keys of what can be done now.
    pub actions: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub struct ArenaSeatView {
    pub name: String,
    pub is_you: bool,
    pub is_host: bool,
    pub is_picker: bool,
    pub connected: bool,
    pub scene: Scene,
    /// FREQ, key mode conversion and assists in full; empty without any.
    pub options: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArenaUiAction {
    Create { host_picks: bool, rounds: u32 },
    Join { room: String },
    CancelEntry,
    Leave,
    DismissNotice,
    CheckHealth,
}

/// What the page keeps between frames.
pub struct ArenaPanelState {
    pub(super) room_input: String,
    pub(super) host_picks: bool,
    pub(super) rounds: u32,
    pub(super) confirm_leave: bool,
}

impl Default for ArenaPanelState {
    fn default() -> Self {
        Self { room_input: String::new(), host_picks: false, rounds: 3, confirm_leave: false }
    }
}

/// Where the other pages of the menu read whether the decided options may change.
pub(super) fn options_fixed_id() -> egui::Id {
    egui::Id::new("arena_options_fixed")
}

pub(super) fn build_arena_page(
    ui: &mut egui::Ui,
    state: &mut ArenaPanelState,
    view: &ArenaUiView,
    text: Localizer,
    actions: &mut Vec<ArenaUiAction>,
) {
    if !matches!(view.room, ArenaRoomView::Joined(_)) {
        state.confirm_leave = false;
    }
    if let Some(notice) = view.notice {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(egui::Color32::YELLOW, text.text(notice));
            if ui.button(text.text("arena-close")).clicked() {
                actions.push(ArenaUiAction::DismissNotice);
            }
        });
        ui.separator();
    }
    let address = match &view.relay {
        Ok(address) => address,
        Err(RelayUrlError::NotLoopback) => {
            ui.label(text.text("arena-relay-not-local"));
            return;
        }
        Err(RelayUrlError::Invalid) => {
            ui.label(text.text("arena-relay-invalid"));
            return;
        }
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(text.text("arena-relay-label"));
        ui.monospace(address);
    });
    match &view.room {
        ArenaRoomView::Idle => build_entry(ui, state, view, text, actions),
        ArenaRoomView::Connecting => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(text.text("arena-connecting"));
                if ui.button(text.text("arena-cancel-entry")).clicked() {
                    actions.push(ArenaUiAction::CancelEntry);
                }
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        ArenaRoomView::Joined(room) => build_room(ui, state, room, text, actions),
    }
}

fn build_entry(
    ui: &mut egui::Ui,
    state: &mut ArenaPanelState,
    view: &ArenaUiView,
    text: Localizer,
    actions: &mut Vec<ArenaUiAction>,
) {
    if view.health == ArenaHealth::Unknown {
        actions.push(ArenaUiAction::CheckHealth);
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(text.text(match view.health {
            ArenaHealth::Unknown | ArenaHealth::Checking => "arena-health-checking",
            ArenaHealth::Ok => "arena-health-ok",
            ArenaHealth::Failed => "arena-health-failed",
        }));
        if view.health != ArenaHealth::Checking
            && ui.button(text.text("arena-health-recheck")).clicked()
        {
            actions.push(ArenaUiAction::CheckHealth);
        }
    });
    if !view.can_enter {
        ui.label(text.text("arena-select-only"));
    }
    ui.add_enabled_ui(view.can_enter, |ui| {
        ui.separator();
        ui.strong(text.text("arena-create-heading"));
        ui.horizontal_wrapped(|ui| {
            ui.label(text.text("arena-pick-label"));
            ui.selectable_value(&mut state.host_picks, false, text.text("arena-pick-alternate"));
            ui.selectable_value(&mut state.host_picks, true, text.text("arena-pick-host"));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(text.text("arena-rounds-label"));
            ui.add(egui::DragValue::new(&mut state.rounds).range(0..=99));
            ui.weak(text.text("arena-rounds-help"));
        });
        if ui.button(text.text("arena-create-button")).clicked() {
            actions
                .push(ArenaUiAction::Create { host_picks: state.host_picks, rounds: state.rounds });
        }
        ui.separator();
        ui.strong(text.text("arena-join-heading"));
        ui.horizontal_wrapped(|ui| {
            ui.label(text.text("arena-room-id"));
            let input = ui.add(
                egui::TextEdit::singleline(&mut state.room_input)
                    .char_limit(64)
                    .desired_width(240.0),
            );
            let entered =
                input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let filled = !state.room_input.trim().is_empty();
            let clicked =
                ui.add_enabled(filled, egui::Button::new(text.text("arena-join-button"))).clicked();
            if filled && (entered || clicked) {
                actions.push(ArenaUiAction::Join { room: state.room_input.trim().to_string() });
            }
        });
    });
}

fn build_room(
    ui: &mut egui::Ui,
    state: &mut ArenaPanelState,
    room: &ArenaJoinedView,
    text: Localizer,
    actions: &mut Vec<ArenaUiAction>,
) {
    if let Some(seconds) = room.reconnect_seconds_left {
        let mut args = FluentArgs::new();
        args.set("seconds", seconds as i64);
        ui.colored_label(egui::Color32::YELLOW, text.format("arena-reconnecting", &args));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(text.text("arena-room-id"));
        ui.monospace(&room.room_id);
        if ui.button(text.text("arena-copy")).clicked() {
            ui.ctx().copy_text(room.room_id.clone());
        }
    });
    let mut args = FluentArgs::new();
    args.set("round", i64::from(room.round));
    args.set("total", i64::from(room.rounds));
    ui.label(
        text.format(if room.rounds == 0 { "arena-round-unlimited" } else { "arena-round" }, &args),
    );
    ui.label(text.text(if room.pick == PickMode::Host {
        "arena-pick-host"
    } else {
        "arena-pick-alternate"
    }));
    ui.separator();
    ui.strong(text.text("arena-seats-heading"));
    if room.seats.is_empty() {
        ui.label(text.text("arena-line-waiting-state"));
    }
    for seat in &room.seats {
        ui.horizontal_wrapped(|ui| {
            ui.label(&seat.name);
            if seat.is_you {
                ui.weak(text.text("arena-seat-you"));
            }
            if seat.is_host {
                ui.weak(text.text("arena-seat-host"));
            }
            if seat.is_picker {
                ui.weak(text.text("arena-seat-picker"));
            }
            ui.weak(text.text(if seat.connected {
                "arena-seat-connected"
            } else {
                "arena-seat-disconnected"
            }));
            ui.weak(text.text(match seat.scene {
                Scene::Select => "arena-scene-select",
                Scene::Decide => "arena-scene-decide",
                Scene::Play => "arena-scene-play",
                Scene::Result => "arena-scene-result",
                Scene::Other => "arena-scene-other",
            }));
            if !seat.options.is_empty() {
                ui.weak(&seat.options);
            }
        });
    }
    ui.separator();
    if let Some(title) = &room.proposal {
        let mut args = FluentArgs::new();
        args.set("title", title.clone());
        ui.label(text.format("arena-line-proposal", &args));
    }
    for key in &room.actions {
        ui.label(text.text(key));
    }
    if !room.last_result.is_empty() {
        ui.strong(text.text("arena-last-result-heading"));
        for line in &room.last_result {
            ui.label(line);
        }
    }
    ui.separator();
    if let Some(reason) = room.leave_blocked {
        state.confirm_leave = false;
        ui.add_enabled(false, egui::Button::new(text.text("arena-leave")));
        ui.weak(text.text(reason));
    } else if state.confirm_leave {
        ui.label(text.text(if room.is_host {
            "arena-leave-confirm-host"
        } else {
            "arena-leave-confirm-guest"
        }));
        ui.horizontal(|ui| {
            let label = text.text("arena-leave-confirm-yes");
            if ui.add(widgets::danger_button(ui, &label)).clicked() {
                state.confirm_leave = false;
                actions.push(ArenaUiAction::Leave);
            }
            if ui.button(text.text("arena-leave-confirm-no")).clicked() {
                state.confirm_leave = false;
            }
        });
    } else if ui.button(text.text("arena-leave")).clicked() {
        state.confirm_leave = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::AppLocale;

    fn joined(leave_blocked: Option<&'static str>) -> ArenaUiView {
        ArenaUiView {
            relay: Ok("http://127.0.0.1:8787".into()),
            health: ArenaHealth::Ok,
            can_enter: false,
            notice: None,
            options_fixed: false,
            room: ArenaRoomView::Joined(Box::new(ArenaJoinedView {
                room_id: "ABCD2345".into(),
                is_host: true,
                reconnect_seconds_left: None,
                seats: vec![],
                round: 1,
                rounds: 3,
                pick: PickMode::Alternate,
                leave_blocked,
                last_result: vec![],
                proposal: None,
                actions: vec![],
            })),
        }
    }

    fn render(view: &ArenaUiView, state: &mut ArenaPanelState) -> (String, Vec<ArenaUiAction>) {
        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        let output = ctx.run_ui(Default::default(), |ui| {
            build_arena_page(ui, state, view, Localizer::new(AppLocale::En), &mut actions);
        });
        let shown = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        (shown, actions)
    }

    #[test]
    fn leaving_is_asked_again_and_says_that_the_room_of_a_host_closes() {
        let text = Localizer::new(AppLocale::En);
        let mut state = ArenaPanelState { confirm_leave: true, ..Default::default() };
        let (shown, actions) = render(&joined(None), &mut state);
        assert!(shown.contains(&text.text("arena-leave-confirm-host")), "{shown}");
        assert!(actions.is_empty(), "nothing is left without the second click");
        // A reason not to leave takes the confirmation away.
        let (shown, _) = render(&joined(Some("arena-leave-refused")), &mut state);
        assert!(shown.contains(&text.text("arena-leave-refused")), "{shown}");
        assert!(!state.confirm_leave);
    }

    #[test]
    fn the_row_of_a_seat_shows_its_settings_in_full() {
        let mut view = joined(None);
        let ArenaRoomView::Joined(room) = &mut view.room else { unreachable!() };
        room.seats.push(ArenaSeatView {
            name: "friend".into(),
            is_you: false,
            is_host: false,
            is_picker: false,
            connected: true,
            scene: Scene::Select,
            options: "FREQ +3, EXPAND JUDGE".into(),
        });
        let (shown, _) = render(&view, &mut Default::default());
        assert!(shown.contains("FREQ +3, EXPAND JUDGE"), "{shown}");
    }

    #[test]
    fn a_relay_that_is_not_on_this_computer_offers_no_room() {
        let view = ArenaUiView {
            relay: Err(RelayUrlError::NotLoopback),
            health: ArenaHealth::Unknown,
            can_enter: true,
            notice: None,
            options_fixed: false,
            room: ArenaRoomView::Idle,
        };
        let text = Localizer::new(AppLocale::En);
        let (shown, actions) = render(&view, &mut Default::default());
        assert!(shown.contains(&text.text("arena-relay-not-local")), "{shown}");
        assert!(!shown.contains(&text.text("arena-create-button")));
        assert!(actions.is_empty(), "the relay is not asked for its health either");
    }
}
