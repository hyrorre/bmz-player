//! The lines of the room shown at the top left of every screen.

use bmz_arena::ArenaSnapshot;
use bmz_arena_proto::{
    ErrorCode, KeyConversion, Outcome, Phase, PickMode, PlayExtras, PlayedLn, Scene, Seat,
    SeatLink, SeatStart, StartStage, assist, branches_differ, conditions_differ,
};

use super::battle::{Battle, LastRound, open_attempt, refusal_key, waiting_key};
use crate::i18n::{FluentArgs, Localizer};

/// What the lines are made from.
pub(in crate::app) struct ArenaLineInput<'a> {
    /// `None` until the room is entered.
    pub snapshot: Option<&'a ArenaSnapshot>,
    pub battle: Option<&'a Battle>,
    pub scene: Scene,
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
        room_lines(&mut lines, text, snapshot, input.battle, input.scene);
        if input.scene == Scene::Select && input.own_freq < 0 {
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

fn round_text(text: Localizer, round: u32, total: u32) -> String {
    let mut args = FluentArgs::new();
    args.set("round", i64::from(round));
    args.set("total", i64::from(total));
    text.format(if total == 0 { "arena-round-unlimited" } else { "arena-round" }, &args)
}

fn with_name(text: Localizer, key: &str, name: String) -> String {
    let mut args = FluentArgs::new();
    args.set("name", name);
    text.format(key, &args)
}

/// The name of a seat as shown to this player.
fn seat_name(text: Localizer, snapshot: &ArenaSnapshot, seat: Seat) -> Option<String> {
    let view = snapshot.room.seats.iter().find(|view| view.seat == seat)?;
    Some(if seat == snapshot.my_seat { text.text("arena-seat-you") } else { view.name.clone() })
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

fn ln_word(ln: PlayedLn) -> &'static str {
    match ln {
        PlayedLn::NoLn => "NO LN",
        PlayedLn::Ln => "LN",
        PlayedLn::Cn => "CN",
        PlayedLn::Hcn => "HCN",
        PlayedLn::Hln => "HLN",
        PlayedLn::Unknown => "LN ?",
    }
}

/// `name: options` for each seat with something to say.
fn options_list(text: Localizer, seats: impl Iterator<Item = (String, String)>) -> Vec<String> {
    seats
        .filter(|(_, options)| !options.is_empty())
        .map(|(name, options)| {
            let mut args = FluentArgs::new();
            args.set("name", name);
            args.set("options", options);
            text.format("arena-line-option-seat", &args)
        })
        .collect()
}

/// The round and the picker of the next proposal, as the room will decide them: after a decided
/// round the next ones, and after the last round of a match the first of a new one.
pub(in crate::app) fn next_plan(snapshot: &ArenaSnapshot) -> (u32, Seat) {
    let room = &snapshot.room;
    let same = (room.round, room.picker);
    let Some(attempt) = room.attempt.as_ref().filter(|_| room.phase == Phase::Finished) else {
        return same;
    };
    let decided = match attempt.outcome {
        Some(Outcome::Decided { .. }) => true,
        Some(Outcome::Void { .. }) => false,
        None => return same,
    };
    let rounds = room.settings.rounds;
    let consumed = if decided { room.round } else { room.round.saturating_sub(1) };
    if rounds > 0 && consumed >= rounds {
        return (1, room.host);
    }
    if !decided {
        return same;
    }
    let picker = if room.settings.pick == PickMode::Host {
        room.host
    } else {
        let from = attempt.picker.unwrap_or(room.picker);
        // A cut seat is passed over only among three or more, and the host never.
        let duel = room.seats.len() <= 2;
        let seats = || {
            room.seats
                .iter()
                .filter(|view| {
                    duel || matches!(view.link, SeatLink::Connected | SeatLink::Unconfirmed)
                })
                .map(|view| view.seat)
                .chain([room.host])
        };
        seats().filter(|&seat| seat > from).min().or_else(|| seats().min()).unwrap_or(room.host)
    };
    (room.round.saturating_add(1), picker)
}

/// The reading and waiting line of a start procedure, on the screens of the play.
fn start_counts(text: Localizer, snapshot: &ArenaSnapshot) -> Option<String> {
    let attempt = open_attempt(snapshot)?;
    if snapshot.room.phase != Phase::Starting
        || !matches!(attempt.stage, Some(StartStage::Loading | StartStage::Released))
    {
        return None;
    }
    let held = snapshot
        .room
        .seats
        .iter()
        .filter(|view| {
            attempt.players.contains(&view.seat)
                && matches!(
                    view.start,
                    Some(SeatStart::Held | SeatStart::Released | SeatStart::Started)
                )
        })
        .count();
    let players = attempt.players.len();
    let mut args = FluentArgs::new();
    args.set("loading", players.saturating_sub(held) as i64);
    args.set("held", held as i64);
    args.set("total", players as i64);
    Some(text.format("arena-line-loading", &args))
}

/// The result of a round: who won, the scores, and who proposes next.
pub(in crate::app) fn result_lines(
    text: Localizer,
    snapshot: &ArenaSnapshot,
    last: &LastRound,
) -> Vec<String> {
    let room = &snapshot.room;
    let mine = snapshot.my_seat;
    // The seat number alone may have been another device's.
    let took_part = last.took_part(mine, snapshot.my_membership_id);
    let verdict = match &last.outcome {
        Outcome::Void { reason } => {
            let mut args = FluentArgs::new();
            args.set("reason", text.text(refusal_key(Some(reason.code))));
            Some(text.format("arena-result-void", &args))
        }
        Outcome::Decided { winner, forfeits } if took_part => {
            let mut verdict = text.text(match winner {
                None => "arena-result-draw",
                Some(seat) if *seat == mine => "arena-result-win",
                Some(_) => "arena-result-lose",
            });
            if forfeits.contains(&mine) {
                verdict.push_str(&text.text("arena-result-forfeit"));
            } else if !forfeits.is_empty() {
                verdict.push_str(&text.text("arena-result-peer-forfeit"));
            }
            if let Some(scores) = &last.scores {
                let wins = |own: bool| {
                    scores
                        .iter()
                        .filter(|score| (score.seat == mine) == own)
                        .map(|score| score.wins)
                        .sum::<u32>()
                };
                let mut args = FluentArgs::new();
                args.set("mine", i64::from(wins(true)));
                args.set("theirs", i64::from(wins(false)));
                verdict.push_str(&text.format("arena-result-total", &args));
            }
            Some(verdict)
        }
        Outcome::Decided { .. } => None,
    };
    // A forfeit is decided by itself, not by comparing the scores.
    let reference = matches!(&last.outcome, Outcome::Decided { forfeits, .. } if forfeits.is_empty())
        && conditions_differ(&last.results);
    let mut head = text.text("arena-line-title");
    if let Some(round) = last.round {
        head = format!("{head}  {}", round_text(text, round, room.settings.rounds));
    }
    if let Some(verdict) = verdict {
        head = format!("{head}  {verdict}");
    }
    if reference {
        head.push_str(&text.text("arena-result-reference"));
    }
    let mut lines = vec![head];
    let mut results = last.results.iter().collect::<Vec<_>>();
    results.sort_by_key(|(seat, _)| (!(took_part && *seat == mine), *seat));
    let named = results
        .into_iter()
        .map(|(seat, result)| {
            let name = if took_part && *seat == mine {
                text.text("arena-seat-you")
            } else if let Some((_, name)) = last.names.iter().find(|(named, _)| named == seat) {
                name.clone()
            } else {
                // Not seen while the round went on: the number, never another's name.
                let mut args = FluentArgs::new();
                args.set("seat", i64::from(*seat));
                text.format("arena-seat-number", &args)
            };
            (name, result)
        })
        .collect::<Vec<_>>();
    let scores = named
        .iter()
        .map(|(name, result)| {
            format!("{name} EX {} / {} ({})", result.ex, result.max_ex, result.rule_mode)
        })
        .collect::<Vec<_>>();
    if !scores.is_empty() {
        lines.push(scores.join("   "));
    }
    let mut conditions = Vec::new();
    if branches_differ(last.results.iter().map(|(_, result)| result.play)) {
        conditions.push(text.text("arena-result-branch-differs"));
    }
    let ln_differs =
        last.results.windows(2).any(|pair| pair[0].1.play.played_ln != pair[1].1.play.played_ln);
    conditions.extend(options_list(
        text,
        named.iter().map(|(name, result)| {
            let mut words = seat_options(result.play.extras, 2);
            if ln_differs {
                if !words.is_empty() {
                    words.push_str(", ");
                }
                words.push_str(ln_word(result.play.played_ln));
            }
            (name.clone(), words)
        }),
    ));
    if !conditions.is_empty() {
        let mut args = FluentArgs::new();
        args.set("list", conditions.join("   "));
        let key = if reference { "arena-result-conditions" } else { "arena-line-options" };
        lines.push(text.format(key, &args));
    }
    let mut next = Vec::new();
    if let Some(name) = seat_name(text, snapshot, next_plan(snapshot).1) {
        next.push(with_name(text, "arena-result-next-picker", name));
    }
    let away = room.seats.iter().filter(|view| view.scene != Scene::Select).count();
    if away > 0 {
        let mut args = FluentArgs::new();
        args.set("count", away as i64);
        next.push(text.format("arena-result-away", &args));
    }
    if !next.is_empty() {
        lines.push(next.join("   "));
    }
    lines
}

/// What the song select says below the members.
fn select_state_lines(
    lines: &mut Vec<String>,
    text: Localizer,
    snapshot: &ArenaSnapshot,
    battle: Option<&Battle>,
) {
    let room = &snapshot.room;
    let pending = battle.is_some_and(|battle| battle.pending.is_some());
    let picker = next_plan(snapshot).1;
    if let Some(key) = waiting_key(snapshot).filter(|_| !pending && !snapshot.cancelling) {
        lines.push(text.text(key));
    } else if let Some(attempt) = open_attempt(snapshot) {
        let mut args = FluentArgs::new();
        let title = format!("{} {}", attempt.chart.title, attempt.chart.subtitle);
        args.set("title", title.trim_end().to_string());
        lines.push(text.format("arena-line-proposal", &args));
        let owned = room
            .seats
            .iter()
            .find(|view| view.seat == snapshot.my_seat)
            .is_none_or(|view| view.have != Some(false));
        let key = if snapshot.cancelling {
            "arena-line-cancelling"
        } else if room.phase == Phase::Starting {
            "arena-line-preparing"
        } else if snapshot.locked || pending {
            "arena-line-locked"
        } else if !owned {
            "arena-error-chart-missing-here"
        } else {
            "arena-line-decide-ready"
        };
        lines.push(text.text(key));
    } else if snapshot.cancelling {
        lines.push(text.text("arena-line-cancelling"));
    } else if pending {
        lines.push(text.text("arena-line-proposing"));
        return;
    }
    if snapshot.cancelling || open_attempt(snapshot).is_some() || waiting_key(snapshot).is_some() {
        return;
    }
    // A proposal withdrawn because the other side lacks the chart: only here does the proposer
    // hear of it. The room drops the notice when the next proposal is accepted.
    if room.phase == Phase::Idle
        && room.notice.is_some_and(|notice| {
            notice.code == ErrorCode::ChartNotFound
                && notice.seat != Some(snapshot.my_seat)
                && room.seats.iter().any(|view| Some(view.seat) == notice.seat)
        })
    {
        lines.push(text.text("arena-error-chart-not-found"));
    }
    if room.seats.len() < usize::from(ROOM_CAPACITY) {
        lines.push(text.text("arena-line-waiting-peer"));
    } else if picker == snapshot.my_seat {
        lines.push(text.text("arena-line-choose"));
    } else if let Some(name) = seat_name(text, snapshot, picker) {
        lines.push(with_name(text, "arena-line-waiting-pick", name));
    }
}

fn room_lines(
    lines: &mut Vec<String>,
    text: Localizer,
    snapshot: &ArenaSnapshot,
    battle: Option<&Battle>,
    scene: Scene,
) {
    let room = &snapshot.room;
    // Between the songs the select already shows the round and picker of the next one.
    let (next_round, picker) = next_plan(snapshot);
    let shown_round = if scene == Scene::Select { next_round } else { room.round };
    let round = round_text(text, shown_round, room.settings.rounds);
    if scene == Scene::Result
        && let Some(last) = battle.and_then(|battle| battle.last_round.as_ref())
    {
        lines.extend(result_lines(text, snapshot, last));
        return;
    }
    // One line while a chart is read or played, so that the lanes are not covered.
    let compact = scene != Scene::Select;
    let title = text.text("arena-line-title");
    // Nothing of the room is known before the host's first state.
    if room.seats.is_empty() {
        lines.push(format!("{title}  {}", snapshot.room_id.0));
        if !compact {
            lines.push(text.text("arena-line-waiting-state"));
        }
        return;
    }
    if compact {
        lines.push(format!("{title}  {round}"));
        // One line once the play runs, so that the lanes are not covered.
        lines.extend(start_counts(text, snapshot));
        if room.phase == Phase::Starting
            && let Some(attempt) = open_attempt(snapshot)
            && branches_differ(
                room.seats
                    .iter()
                    .filter(|view| attempt.players.contains(&view.seat))
                    .filter_map(|view| view.play),
            )
        {
            lines.push(text.text("arena-line-branch-differs"));
        }
        // This player finished and the battle still runs.
        if scene == Scene::Result && room.phase == Phase::Playing {
            lines.push(text.text("arena-line-waiting-finish"));
        }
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
    if let Some(name) = name_of(picker) {
        let mut args = FluentArgs::new();
        args.set("name", name);
        line = format!("{}   {line}", text.format("arena-line-picker", &args));
    }
    lines.push(line);
    let mut others = room.seats.iter().collect::<Vec<_>>();
    others.sort_by_key(|view| (view.seat != snapshot.my_seat, view.seat));
    let options = options_list(
        text,
        others.into_iter().map(|view| {
            let name = if view.seat == snapshot.my_seat { you.clone() } else { view.name.clone() };
            (name, seat_options(view.extras, 2))
        }),
    );
    if !options.is_empty() {
        let mut args = FluentArgs::new();
        args.set("list", options.join("   "));
        lines.push(text.format("arena-line-options", &args));
    }
    select_state_lines(lines, text, snapshot, battle);
}
