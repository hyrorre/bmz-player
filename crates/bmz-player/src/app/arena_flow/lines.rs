//! The lines of the room shown at the top left of every screen.

use bmz_arena::ArenaSnapshot;
use bmz_arena_proto::{KeyConversion, PlayExtras, assist};

use crate::i18n::{FluentArgs, Localizer};

/// What the lines are made from.
pub(in crate::app) struct ArenaLineInput<'a> {
    /// `None` until the room is entered.
    pub snapshot: Option<&'a ArenaSnapshot>,
    pub reconnecting: bool,
    pub leaving: bool,
    /// How far a long press of Escape at the root of the song select has come.
    pub leave_progress: Option<f32>,
    /// The FREQ of this player's profile.
    pub own_freq: i8,
}

/// The number of seats of a room made by this version.
pub(in crate::app) const ROOM_CAPACITY: u8 = 2;

pub(in crate::app) fn arena_lines(text: Localizer, input: &ArenaLineInput<'_>) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(snapshot) = input.snapshot {
        room_lines(&mut lines, text, snapshot);
        if input.own_freq < 0 {
            let mut args = FluentArgs::new();
            args.set("freq", input.own_freq.to_string());
            lines.push(text.format("arena-error-freq-negative", &args));
        }
        // The state of the connection comes first, at the end of the first line.
        let state = if input.leaving {
            Some("arena-line-leaving")
        } else if input.reconnecting {
            Some("arena-line-reconnecting")
        } else {
            None
        };
        if let (Some(state), Some(first)) = (state, lines.first_mut()) {
            first.push_str("  ");
            first.push_str(&text.text(state));
        }
    }
    if let Some(progress) = input.leave_progress.filter(|progress| *progress > 0.0) {
        let mut args = FluentArgs::new();
        args.set("percent", (progress.min(1.0) * 100.0) as i64);
        lines.push(text.format("arena-line-leave-progress", &args));
    }
    lines
}

/// The words of the settings, the same as on the settings screens. At most `max_assists` assists
/// are named and the rest are counted. Empty without any.
pub(in crate::app) fn seat_options(extras: PlayExtras, max_assists: usize) -> String {
    const ASSISTS: [(u32, &str); 8] = [
        (assist::EXPAND_JUDGE, "EXPAND JUDGE"),
        (assist::SCROLL_REMOVE, "SCROLL REMOVE"),
        (assist::LONGNOTE_REMOVE, "LONGNOTE REMOVE"),
        (assist::BPM_GUIDE, "BPM GUIDE"),
        (assist::MINE_REMOVE, "MINE REMOVE"),
        (assist::EXTRA_NOTE, "EXTRA NOTE"),
        (assist::AUTO_SCRATCH, "AUTO SCRATCH"),
        (assist::LONGNOTE_ADD, "LONGNOTE ADD"),
    ];
    let mut parts = Vec::new();
    if extras.freq != 0 {
        parts.push(format!("FREQ {:+}", extras.freq));
    }
    let conversion = match extras.key_mode_conversion {
        KeyConversion::Off => None,
        KeyConversion::SpToDp => Some("SP TO DP"),
        KeyConversion::SevenToNine => Some("7K TO 9K"),
        KeyConversion::SevenToNineKeys9 => Some("7K TO 9K (9K)"),
        KeyConversion::SevenToSix => Some("7K TO 6K"),
        KeyConversion::SevenToEight => Some("7K TO 8K"),
        KeyConversion::Unknown => Some("KEY CONVERSION ?"),
    };
    parts.extend(conversion.map(str::to_string));
    let named = ASSISTS
        .iter()
        .filter(|(bit, _)| extras.assists & bit != 0)
        .map(|(_, word)| *word)
        .collect::<Vec<_>>();
    if named.is_empty() && extras.assists != 0 {
        // Only assists a newer version knows.
        parts.push("ASSIST ?".to_string());
    }
    parts.extend(named.iter().take(max_assists).map(|word| word.to_string()));
    let mut line = parts.join(", ");
    if named.len() > max_assists {
        line.push_str(&format!(" +{}", named.len() - max_assists));
    }
    line
}

/// `name: options` for each seat with something to say, this player first.
fn options_line(text: Localizer, snapshot: &ArenaSnapshot) -> Option<String> {
    let mut seats = snapshot.room.seats.iter().collect::<Vec<_>>();
    seats.sort_by_key(|view| (view.seat != snapshot.my_seat, view.seat));
    let list = seats
        .into_iter()
        .filter_map(|view| {
            let options = seat_options(view.extras, 2);
            if options.is_empty() {
                return None;
            }
            let mut args = FluentArgs::new();
            if view.seat == snapshot.my_seat {
                args.set("name", text.text("arena-seat-you"));
            } else {
                args.set("name", view.name.clone());
            }
            args.set("options", options);
            Some(text.format("arena-line-option-seat", &args))
        })
        .collect::<Vec<_>>();
    if list.is_empty() {
        return None;
    }
    let mut args = FluentArgs::new();
    args.set("list", list.join("   "));
    Some(text.format("arena-line-options", &args))
}

fn room_lines(lines: &mut Vec<String>, text: Localizer, snapshot: &ArenaSnapshot) {
    let room = &snapshot.room;
    let round = {
        let mut args = FluentArgs::new();
        args.set("round", i64::from(room.round));
        args.set("total", i64::from(room.settings.rounds));
        let key = if room.settings.rounds == 0 { "arena-round-unlimited" } else { "arena-round" };
        text.format(key, &args)
    };
    let title = text.text("arena-line-title");
    // Nothing of the room is known before the host's first state.
    if room.seats.is_empty() {
        lines.push(format!("{title}  {}", snapshot.room_id.0));
        lines.push(text.text("arena-line-waiting-state"));
        return;
    }
    let mut args = FluentArgs::new();
    args.set("count", room.seats.len() as i64);
    // Only the host knows the number of seats: it made the room. A room joined by ID can have
    // more, and the snapshot does not tell how many.
    let count_key = if snapshot.is_host {
        args.set("capacity", i64::from(ROOM_CAPACITY));
        "arena-line-count"
    } else {
        "arena-line-count-joined"
    };
    let count = text.format(count_key, &args);
    lines.push(format!("{title}  {}  {count}  {round}", snapshot.room_id.0));
    let you = text.text("arena-seat-you");
    let name_of = |seat| {
        room.seats
            .iter()
            .find(|view| view.seat == seat)
            .map(|view| if seat == snapshot.my_seat { you.clone() } else { view.name.clone() })
    };
    let members = room
        .seats
        .iter()
        .map(|view| if view.seat == snapshot.my_seat { &you } else { &view.name }.as_str())
        .collect::<Vec<_>>()
        .join(" / ");
    let mut args = FluentArgs::new();
    args.set("names", members);
    let mut line = text.format("arena-line-members", &args);
    if let Some(name) = name_of(room.picker) {
        let mut args = FluentArgs::new();
        args.set("name", name);
        line = format!("{}   {line}", text.format("arena-line-picker", &args));
    }
    lines.push(line);
    lines.extend(options_line(text, snapshot));
    lines.push(text.text(if room.seats.len() < usize::from(ROOM_CAPACITY) {
        "arena-line-waiting-peer"
    } else {
        "arena-not-yet"
    }));
}
