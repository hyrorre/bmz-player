//! The lanes OpenLR2 gives a play: the RANDOM / MIRROR tables of both sides, drawn in
//! OpenLR2's order, and the S-RANDOM placement the loader runs itself.
//!
//! OpenLR2 draws the RANDOM table of the 1P side and then the 2P side, before its note loop
//! (`ParseBmsFile`, L3353-L3466). The 2P table is drawn for a single-play chart as well when the
//! replay records RANDOM there, and S-RANDOM then continues the same sequence in the loop.
use anyhow::{Result, bail, ensure};
use bmz_chart::{import::openlr2::Lr2Placement, lr2_random::Lr2Mt19937, model::PlayableChart};
use bmz_core::lane::{KeyMode, Lane};

/// OpenLR2 `OPTION_RANDOM_*`: the values this runner knows.
pub const NORMAL: i64 = 0;
pub const MIRROR: i64 = 1;
pub const RANDOM: i64 = 2;
pub const SRANDOM: i64 = 3;

/// The options a replay (op 103 / 153, 105, 106 / 156, 206) or a loader request gives.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub arrange: [i64; 2],
    /// `randSC` of each side. Only S-RANDOM takes it.
    pub randsc: [i64; 2],
    /// The 1P fixed key of RANDOM (op 105). The 2P value never matches in OpenLR2.
    pub fixed_key: usize,
    pub dp_flip: bool,
}

impl Options {
    pub fn needs_placement(&self) -> bool {
        self.arrange.contains(&SRANDOM) || self.dp_flip
    }
}

/// Keys per side and the number of sides.
pub fn key_layout(key_mode: KeyMode) -> Result<(usize, usize)> {
    Ok(match key_mode {
        KeyMode::K5 => (5, 1),
        KeyMode::K7 => (7, 1),
        KeyMode::K9 => (9, 1),
        KeyMode::K10 => (5, 2),
        KeyMode::K14 => (7, 2),
        mode => bail!("unsupported key mode {mode:?}"),
    })
}

/// The placement the loader runs, if a side is S-RANDOM (or the DP flip is on), and the table
/// that moves the other sides' lanes afterwards. `table[lane index]` is the lane index the notes of
/// that lane end on (the S-RANDOM side's entries are the identity).
pub struct Prepared {
    pub table: Vec<usize>,
    pub placement: Option<Lr2Placement>,
}

pub fn prepare(mut rng: Lr2Mt19937, key_mode: KeyMode, options: &Options) -> Result<Prepared> {
    let (keys, sides) = key_layout(key_mode)?;
    // On a single-play chart the 2P side counts for the draw of its RANDOM table and for the
    // S-RANDOM draws of the 2P objects the chart keeps.
    let mut options = *options;
    let table_sides = if key_mode == KeyMode::K9 { 2 } else { sides };
    if table_sides == 1 && !(NORMAL..=SRANDOM).contains(&options.arrange[1]) {
        options.arrange[1] = NORMAL;
    }
    for side in 0..table_sides {
        ensure!(
            (NORMAL..=SRANDOM).contains(&options.arrange[side]),
            "unsupported arrangement {}",
            options.arrange[side]
        );
        // The scratch of RANDOM and MIRROR is not rebuilt here.
        ensure!(
            options.randsc[side] == 0
                || (key_mode != KeyMode::K9 && options.arrange[side] == SRANDOM),
            "unsupported randSC {} with arrangement {}",
            options.randsc[side],
            options.arrange[side]
        );
    }
    // OpenLR2 draws the 2P table of a single play with `randSC` one time more than
    // `shuffle_key_table(keys)` does, which would move the later S-RANDOM draws.
    ensure!(
        !(sides == 1
            && options.arrange[1] == RANDOM
            && options.randsc[1] != 0
            && options.arrange.contains(&SRANDOM)),
        "unsupported 2P randSC {} with RANDOM on a single-play chart",
        options.randsc[1]
    );
    ensure!(options.fixed_key <= keys, "invalid fixed key {}", options.fixed_key);
    ensure!(!options.dp_flip || sides == 2, "the DP flip needs a double chart");
    let mut table: Vec<usize> = (0..16).collect();
    if key_mode == KeyMode::K9 {
        // Both options update the same table. MIRROR replaces any earlier draw.
        for option in options.arrange {
            match option {
                MIRROR => {
                    for (key, dest) in table.iter_mut().enumerate().take(10).skip(1) {
                        *dest = 10 - key;
                    }
                }
                RANDOM => {
                    for key in 1..9 {
                        let other = key + rng.get_rand((9 - key) as i64) as usize;
                        table.swap(key, other);
                    }
                }
                _ => {}
            }
        }
    } else {
        for side in 0..2 {
            // The 2P table of a single-play chart is drawn too and then not used.
            let draws = side < sides || options.arrange[side] == RANDOM;
            let mut side_table: Vec<usize> = match options.arrange[side] {
                MIRROR => std::iter::once(0).chain((1..=keys).rev()).collect(),
                RANDOM if draws => rng.shuffle_key_table(keys),
                _ => (0..=keys).collect(),
            };
            // LR2 compares the 2P table values (11..) with the key number, so a 2P fixed key
            // never matches and has no effect.
            if options.arrange[side] == RANDOM && side == 0 && options.fixed_key > 0 {
                let position = side_table.iter().position(|&key| key == options.fixed_key).unwrap();
                side_table.swap(1, position);
            }
            if side < sides {
                for key in 1..=keys {
                    table[side * 7 + key] = side * 7 + side_table[key];
                }
            }
        }
    }
    // The note loop uses the side of each object.
    let s_random =
        [options.arrange[0] == SRANDOM, key_mode != KeyMode::K9 && options.arrange[1] == SRANDOM];
    let pms_table = (key_mode == KeyMode::K9 && s_random[0]).then(|| {
        let inside = std::array::from_fn(|key| table[key]);
        // The loop will use the table before recording each key's last object.
        // Do not apply it a second time to the rebuilt chart.
        for (key, lane) in table.iter_mut().enumerate() {
            *lane = key;
        }
        inside
    });
    let placement = (s_random[0] || s_random[1] || options.dp_flip).then(|| Lr2Placement {
        rng,
        s_random,
        scratch: [options.randsc[0] != 0 && s_random[0], options.randsc[1] != 0 && s_random[1]],
        dp_flip: options.dp_flip,
        pms_table,
    });
    Ok(Prepared { table, placement })
}

/// Moves every note and long note of the chart by `table`. Invisible notes stay where they are
/// written: OpenLR2's placement moves the notes, LNs and mines only.
pub fn apply_table(chart: &mut PlayableChart, table: &[usize]) {
    let mut table = table.to_vec();
    if chart.metadata.lr2_pms_scratch {
        let source = table.iter().position(|&lane| lane == 9).expect("nine-key permutation");
        table.swap(9, source);
    }
    let mut lanes = std::array::from_fn(|_| Vec::new());
    for notes in &chart.lane_notes {
        for note in notes {
            let mut note = note.clone();
            if note.kind != bmz_chart::model::NoteKind::Invisible {
                note.lane = Lane::ALL[table[note.lane.index()]];
            }
            lanes[note.lane.index()].push(note);
        }
    }
    chart.lane_notes = lanes;
    for pair in &mut chart.long_notes {
        pair.lane = Lane::ALL[table[pair.lane.index()]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(arrange: [i64; 2], randsc: [i64; 2]) -> Result<Prepared> {
        let options = Options { arrange, randsc, ..Default::default() };
        prepare(Lr2Mt19937::new(1), KeyMode::K7, &options)
    }

    #[test]
    fn pms_validates_both_options_and_reuses_the_table_for_the_next_shuffle() {
        for (arrange, expected) in [
            ([RANDOM, NORMAL], [8, 9, 3, 4, 1, 7, 2, 6, 5]),
            ([MIRROR, RANDOM], [2, 1, 7, 6, 9, 3, 8, 4, 5]),
            ([RANDOM, RANDOM], [3, 5, 7, 4, 2, 8, 9, 1, 6]),
        ] {
            for fixed_key in [0, 4] {
                let options = Options { arrange, fixed_key, ..Default::default() };
                let result = prepare(Lr2Mt19937::new(1), KeyMode::K9, &options).unwrap();
                assert_eq!(result.table[1..=9], expected);
            }
        }
        for (arrange, randsc) in
            [([0, -1], [0, 0]), ([0, 4], [0, 0]), ([0, 2], [0, 1]), ([3, 0], [1, 0])]
        {
            let options = Options { arrange, randsc, ..Default::default() };
            assert!(prepare(Lr2Mt19937::new(1), KeyMode::K9, &options).is_err());
        }
    }

    #[test]
    fn pms_s_random_uses_the_shared_table_inside_the_draw_loop_only() {
        for (first, second) in [(SRANDOM, MIRROR), (SRANDOM, RANDOM), (MIRROR, SRANDOM)] {
            let options = Options { arrange: [first, second], ..Default::default() };
            let prepared = prepare(Lr2Mt19937::new(1), KeyMode::K9, &options).unwrap();
            if first == SRANDOM {
                let placement = prepared.placement.unwrap();
                assert_eq!(placement.s_random, [true, false]);
                assert_eq!(prepared.table, (0..16).collect::<Vec<_>>());
                let keys = if second == MIRROR {
                    [9, 8, 7, 6, 5, 4, 3, 2, 1]
                } else {
                    [8, 9, 3, 4, 1, 7, 2, 6, 5]
                };
                assert_eq!(placement.pms_table.unwrap()[1..], keys);
            } else {
                assert!(prepared.placement.is_none());
                assert_eq!(prepared.table[1..=9], [9, 8, 7, 6, 5, 4, 3, 2, 1]);
            }
        }
    }

    #[test]
    fn a_single_play_asks_for_the_placement_of_either_side() {
        for (arrange, expected) in [
            ([0, 3], Some([false, true])),
            ([3, 3], Some([true, true])),
            ([3, 0], Some([true, false])),
            ([0, 0], None),
        ] {
            let placement = prepared(arrange, [0, 0]).unwrap().placement;
            assert_eq!(placement.map(|p| p.s_random), expected, "{arrange:?}");
        }
        let placement = prepared([3, 3], [0, 1]).unwrap().placement.unwrap();
        assert_eq!(placement.scratch, [false, true]);
    }

    #[test]
    fn a_single_play_second_side_random_with_rand_sc_is_refused_beside_s_random() {
        assert!(prepared([3, 2], [0, 1]).is_err());
        assert!(prepared([0, 2], [0, 1]).is_ok());
    }
}
