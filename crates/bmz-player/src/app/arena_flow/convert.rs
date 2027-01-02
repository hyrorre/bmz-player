//! The game's values in the types of the arena protocol.

use bmz_arena_proto::PlayedLn;
use bmz_arena_proto::{ChartInfo, JudgeEvent, LayoutNote, PlayId, PlayResult, Tick};
use bmz_chart::model::LongNoteMode;
use bmz_chart::model::{NoteKind, PlayableChart};
use bmz_core::clear::GaugeType;
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::lane::Lane;
use bmz_gameplay::session::{SkinRuntimeEvent, SkinRuntimeEventKind};
use bmz_render::snapshot::RenderSnapshot;

use crate::storage::common::hash_to_hex;
use crate::storage::library_db::ChartListItem;

pub(in crate::app) fn chart_info(chart: &ChartListItem) -> ChartInfo {
    ChartInfo {
        sha256: hash_to_hex(&chart.sha256),
        md5: hash_to_hex(&chart.md5),
        title: chart.title.clone(),
        subtitle: chart.subtitle.clone(),
        artist: chart.artist.clone(),
        key_mode: chart.mode.to_ascii_lowercase(),
        level: chart.play_level.trim().parse().ok(),
    }
}

/// The SHA-256 of a chart of the room; `None` when it is not 64 hex digits.
pub(in crate::app) fn sha256_bytes(text: &str) -> Option<[u8; 32]> {
    let text = text.as_bytes();
    if text.len() != 64 || !text.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut hash = [0; 32];
    for (byte, pair) in hash.iter_mut().zip(text.chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(hash)
}

/// The notes of an arranged chart, as `PlayStart` lists them: ascending by time, then lane.
/// Mines, invisible and dummy notes are left out, and an LN is one note.
pub(in crate::app) fn layout_notes(chart: &PlayableChart) -> Vec<LayoutNote> {
    let ends: std::collections::HashMap<_, _> = chart
        .long_notes
        .iter()
        .map(|pair| ((pair.lane, pair.start_note_id), pair.end_time.0))
        .collect();
    let mut notes: Vec<LayoutNote> = chart
        .lane_notes
        .iter()
        .flatten()
        .filter_map(|note| {
            let (kind, end_time_us) = match note.kind {
                NoteKind::Tap => (0, 0),
                NoteKind::LongStart => (1, *ends.get(&(note.lane, note.id))?),
                _ => return None,
            };
            Some(LayoutNote {
                id: note.id.0,
                time_us: note.time.0,
                lane: note.lane as u8,
                kind,
                end_time_us,
            })
        })
        .collect();
    notes.sort_by_key(|note| (note.time_us, note.lane));
    notes
}

/// The lane count for display and the scratch lanes of the chart's layout.
pub(in crate::app) fn lanes(chart: &PlayableChart) -> (u8, Vec<u8>) {
    let active = chart.layout_key_mode().active_lanes();
    let count = active.iter().map(|&lane| lane as u8 + 1).max().unwrap_or(0);
    let scratch = active.iter().filter(|lane| lane.is_scratch()).map(|&lane| lane as u8).collect();
    (count, scratch)
}

/// The judgements among the events the gameplay published.
pub(in crate::app) fn judge_events(
    events: &[SkinRuntimeEvent],
) -> impl Iterator<Item = JudgeEvent> + '_ {
    events.iter().filter_map(|event| {
        let SkinRuntimeEventKind::Judgement(judgement) = &event.kind else { return None };
        Some(JudgeEvent {
            seq: event.sequence,
            time_us: judgement.time.0,
            lane: judgement.lane as u8,
            judge: match judgement.judge {
                Judge::PGreat => 0,
                Judge::Great => 1,
                Judge::Good => 2,
                Judge::Bad => 3,
                Judge::Poor => 4,
                Judge::EmptyPoor => 5,
            },
            side: match (judgement.delta.0, judgement.side) {
                (0, _) => 0,
                (_, TimingSide::Fast) => 1,
                (_, TimingSide::Slow) => 2,
            },
            delta_us: judgement.delta.0,
            advances: judgement.advances_score,
            note_id: judgement.note_id.map(|id| id.0),
        })
    })
}

fn gauge_type_name(index: i32) -> Option<String> {
    [
        GaugeType::AssistEasy,
        GaugeType::Easy,
        GaugeType::Normal,
        GaugeType::Hard,
        GaugeType::ExHard,
        GaugeType::Hazard,
        GaugeType::Class,
        GaugeType::ExClass,
        GaugeType::ExHardClass,
    ]
    .into_iter()
    .find(|&gauge| gauge as i32 == index)
    .map(|gauge| gauge.as_str().to_string())
}

pub(in crate::app) fn tick(play_id: PlayId, snapshot: &RenderSnapshot) -> Tick {
    let keys = Lane::ALL
        .into_iter()
        .filter(|&lane| (lane as usize) < 32 && snapshot.keyon_ms[lane as usize].is_some())
        .fold(0, |bits, lane| bits | 1u32 << (lane as u32));
    Tick {
        play_id,
        time_us: snapshot.time.0,
        ex: snapshot.ex_score,
        combo: snapshot.combo,
        max_combo: snapshot.max_combo,
        past_notes: snapshot.past_notes,
        gauge: snapshot.gauge,
        keys,
        gauge_type: gauge_type_name(snapshot.gauge_type),
    }
}

pub(in crate::app) fn play_result(
    play_id: PlayId,
    result: &bmz_gameplay::result::PlayResult,
) -> PlayResult {
    let judges = &result.score.judges;
    let ex = result.score.ex_score();
    PlayResult {
        play_id,
        ex,
        max_combo: result.score.max_combo,
        bp: result.record_bp(),
        counts: [
            judges.fast_pgreat + judges.slow_pgreat,
            judges.fast_great + judges.slow_great,
            judges.fast_good + judges.slow_good,
            judges.fast_bad + judges.slow_bad,
            judges.fast_poor + judges.slow_poor,
            judges.fast_empty_poor + judges.slow_empty_poor,
        ],
        clear: result.clear_type as u8,
        gauge: result.gauge_value,
        score_rate: if result.total_notes == 0 {
            0.0
        } else {
            (ex as f32 * 50.0 / result.total_notes as f32).min(100.0)
        },
    }
}

pub(super) fn played_ln(mode: Option<LongNoteMode>) -> PlayedLn {
    match mode {
        None => PlayedLn::NoLn,
        Some(LongNoteMode::Ln) => PlayedLn::Ln,
        Some(LongNoteMode::Cn) => PlayedLn::Cn,
        Some(LongNoteMode::Hcn) => PlayedLn::Hcn,
        Some(LongNoteMode::Hln) => PlayedLn::Hln,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One tap, a mine, an invisible note and one LN, with a `#RANDOM` around the tap.
    const CHART: &str = "#BPM 120\n#WAV01 a.wav\n\
        #RANDOM 1\n#IF 1\n#00112:01\n#ENDIF\n#ENDRANDOM\n\
        #001D1:01\n#00131:01\n#00251:0101\n#00316:01\n";

    #[test]
    fn a_play_start_lists_taps_and_long_notes_and_the_taken_branches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bms");
        std::fs::write(&path, CHART).unwrap();
        let imported = bmz_chart::import::import_chart(&path, Some(1), false).unwrap();
        let notes = layout_notes(&imported.chart);
        let listed = notes.iter().map(|note| (note.lane, note.kind)).collect::<Vec<_>>();
        let (key2, key1, scratch) = (Lane::Key2 as u8, Lane::Key1 as u8, Lane::Scratch as u8);
        assert_eq!(listed, [(key2, 0), (key1, 1), (scratch, 0)]);
        assert!(notes.windows(2).all(|pair| pair[0].time_us <= pair[1].time_us));
        assert!(notes[1].end_time_us > notes[1].time_us);
        // Only keys 1 to 5 are used: a 5K layout.
        assert_eq!(lanes(&imported.chart), (6, vec![scratch]));

        assert_eq!(imported.bms_random_choices, [1]);
        let branches =
            |choices: &[i32]| bmz_arena_proto::branch_hash(choices, &imported.bms_switch_choices);
        assert_ne!(branches(&imported.bms_random_choices), branches(&[]));
    }

    #[test]
    fn a_hash_of_the_room_is_read_only_when_whole() {
        assert_eq!(sha256_bytes(&"0f".repeat(32)), Some([0x0f; 32]));
        assert_eq!(sha256_bytes("0f"), None);
        assert_eq!(sha256_bytes(&"+f".repeat(32)), None);
    }
}
