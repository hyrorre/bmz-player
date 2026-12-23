use super::*;

#[derive(Debug)]
pub(super) struct Lr2ScoreRow {
    pub(super) md5: String,
    pub(super) clear: i64,
    pub(super) perfect: u32,
    pub(super) great: u32,
    pub(super) good: u32,
    pub(super) bad: u32,
    pub(super) poor: u32,
    pub(super) total_notes: u32,
    pub(super) max_combo: u32,
    pub(super) min_bp: Option<i64>,
    pub(super) counts: Option<(u32, u32)>,
    pub(super) ghost: String,
    pub(super) random_seed: Option<i64>,
    pub(super) op_best: i64,
    pub(super) op_history: Option<i64>,
    pub(super) lamps: [Option<i64>; 3],
}

fn valid_counts(row: &Row<'_>, plays: usize, clears: usize) -> Option<(u32, u32)> {
    let plays = row.get::<_, u32>(plays).ok()?;
    let clears = row.get::<_, u32>(clears).ok()?;
    (clears <= plays).then_some((plays, clears))
}

pub(super) fn lr2_row(row: &Row<'_>) -> rusqlite::Result<Lr2ScoreRow> {
    Ok(Lr2ScoreRow {
        md5: row.get(0)?,
        clear: row.get(1)?,
        perfect: row.get(2)?,
        great: row.get(3)?,
        good: row.get(4)?,
        bad: row.get(5)?,
        poor: row.get(6)?,
        total_notes: row.get(7)?,
        max_combo: row.get(8)?,
        min_bp: row.get(9)?,
        counts: valid_counts(row, 10, 11),
        ghost: row.get::<_, Option<String>>(12)?.unwrap_or_default(),
        random_seed: row.get(13)?,
        op_best: row.get(14)?,
        op_history: row.get(15)?,
        lamps: [row.get(16)?, row.get(17)?, row.get(18)?],
    })
}

impl Lr2ScoreRow {
    pub(super) fn details(&self) -> ExternalDetails<'_> {
        ExternalDetails {
            op_history: self.op_history,
            lamps: self.lamps,
            best_gauge: Some(self.op_best % 10),
            ..Default::default()
        }
    }
    pub(super) fn import_counts(&self) -> Option<ImportCounts<'_>> {
        self.counts.map(|(plays, clears)| ImportCounts {
            key: &self.md5,
            mode: 0,
            plays,
            clears,
            date: 0,
        })
    }
}

#[derive(Debug)]
pub(super) struct BeatorajaScoreRow {
    pub(super) scoring_rule: Option<String>,
    pub(super) device_type: Option<InputDeviceKind>,
    pub(super) counts: Option<(u32, u32)>,
    pub(super) sha256: String,
    pub(super) mode: i64,
    pub(super) clear: i64,
    pub(super) epg: u32,
    pub(super) lpg: u32,
    pub(super) egr: u32,
    pub(super) lgr: u32,
    pub(super) egd: u32,
    pub(super) lgd: u32,
    pub(super) ebd: u32,
    pub(super) lbd: u32,
    pub(super) epr: u32,
    pub(super) lpr: u32,
    pub(super) ems: u32,
    pub(super) lms: u32,
    pub(super) total_notes: u32,
    pub(super) max_combo: u32,
    pub(super) min_bp: Option<i64>,
    pub(super) ghost: String,
    pub(super) random_seed: Option<i64>,
    pub(super) date: i64,
    pub(super) option: i64,
    pub(super) avg_us: Option<i64>,
    pub(super) trophy: Option<String>,
}

pub(super) fn beatoraja_row(row: &Row<'_>) -> rusqlite::Result<BeatorajaScoreRow> {
    Ok(BeatorajaScoreRow {
        counts: valid_counts(row, 22, 23),
        sha256: row.get(0)?,
        mode: row.get(1)?,
        clear: row.get(2)?,
        epg: row.get(3)?,
        lpg: row.get(4)?,
        egr: row.get(5)?,
        lgr: row.get(6)?,
        egd: row.get(7)?,
        lgd: row.get(8)?,
        ebd: row.get(9)?,
        lbd: row.get(10)?,
        epr: row.get(11)?,
        lpr: row.get(12)?,
        ems: row.get(13)?,
        lms: row.get(14)?,
        total_notes: row.get(15)?,
        max_combo: row.get(16)?,
        min_bp: row.get(17)?,
        ghost: row.get::<_, Option<String>>(18)?.unwrap_or_default(),
        random_seed: row.get(19)?,
        date: row.get(20)?,
        option: row.get(21)?,
        avg_us: valid_avg(row.get(24)?),
        trophy: row.get(25)?,
        scoring_rule: row.get(26)?,
        // ScoreDataLogDatabaseAccessor writes BMSPlayerInputDevice.Type.name().
        // Unknown or malformed optional values carry no device evidence.
        device_type: match row.get_ref(27)?.as_str().ok() {
            Some("KEYBOARD") => Some(InputDeviceKind::Keyboard),
            Some("BM_CONTROLLER") => Some(InputDeviceKind::Controller),
            Some("MIDI") => Some(InputDeviceKind::Midi),
            _ => None,
        },
    })
}

impl BeatorajaScoreRow {
    pub(super) fn details(&self) -> ExternalDetails<'_> {
        ExternalDetails {
            avg_us: self.avg_us,
            trophy: self.trophy.as_deref().filter(|s| !s.is_empty()),
            ..Default::default()
        }
    }
    pub(super) fn import_counts(&self) -> Option<ImportCounts<'_>> {
        self.counts.map(|(plays, clears)| ImportCounts {
            key: &self.sha256,
            mode: self.mode,
            plays,
            clears,
            date: normalize_imported_played_at(self.date).unwrap_or(0),
        })
    }
}

pub(super) fn score_state_from_lr2(row: &Lr2ScoreRow, expected_notes: u32) -> ScoreState {
    let ghost = decode_lr2_ghost(&row.ghost, expected_notes);
    let non_poor =
        [row.perfect, row.great, row.good, row.bad].into_iter().fold(0_u32, u32::saturating_add);
    // Only Poor beyond the remaining scoreable notes is provably Empty Poor.
    // Keep the combined Poor count unchanged, including on unfinished plays.
    let note_poor = row.poor.min(expected_notes.saturating_sub(non_poor));
    ScoreState {
        judges: JudgeCounts {
            fast_pgreat: row.perfect,
            fast_great: row.great,
            fast_good: row.good,
            fast_bad: row.bad,
            fast_poor: note_poor,
            fast_empty_poor: row.poor - note_poor,
            ..Default::default()
        },
        combo: 0,
        max_combo: row.max_combo,
        // LR2 combines Poor and Empty Poor. This is an upper bound on
        // processed notes; source minbp remains authoritative for LR2 BEST BP.
        past_notes: [row.perfect, row.great, row.good, row.bad, row.poor]
            .into_iter()
            .fold(0_u32, u32::saturating_add)
            .min(expected_notes),
        ghost,
        empty_poor_breaks_combo: false,
        ..Default::default()
    }
}

pub(super) fn score_state_from_beatoraja(
    row: &BeatorajaScoreRow,
    expected_notes: u32,
) -> ScoreState {
    let ghost = decode_external_ghost(&row.ghost, expected_notes);
    let _ = row.total_notes;
    ScoreState {
        judges: JudgeCounts {
            fast_pgreat: row.epg,
            slow_pgreat: row.lpg,
            fast_great: row.egr,
            slow_great: row.lgr,
            fast_good: row.egd,
            slow_good: row.lgd,
            fast_bad: row.ebd,
            slow_bad: row.lbd,
            fast_poor: row.epr,
            slow_poor: row.lpr,
            fast_empty_poor: row.ems,
            slow_empty_poor: row.lms,
        },
        combo: 0,
        max_combo: row.max_combo,
        // Empty Poor does not consume a note. The source lamp is an independent
        // best and cannot tell us whether these EX-score judges finished play.
        past_notes: [
            row.epg, row.lpg, row.egr, row.lgr, row.egd, row.lgd, row.ebd, row.lbd, row.epr,
            row.lpr,
        ]
        .into_iter()
        .fold(0_u32, u32::saturating_add)
        .min(expected_notes),
        ghost,
        empty_poor_breaks_combo: false,
        ..Default::default()
    }
}
