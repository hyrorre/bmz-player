//! LR2 RANDOM: the lanes LR2 draws from its seed after the chart's `#RANDOM`.

use super::*;
use bmz_chart::{import::openlr2::Lr2Placement, lr2_random::Lr2Mt19937};

/// LR2 uses a single source-to-destination table for both PMS options.
/// MIRROR replaces the table, while RANDOM shuffles its current contents.
fn pms_key_table(rng: &mut Lr2Mt19937, options: [ArrangeOption; 2]) -> [usize; 10] {
    let mut table = std::array::from_fn(|key| key);
    for option in options {
        match option {
            ArrangeOption::Mirror => table = [0, 9, 8, 7, 6, 5, 4, 3, 2, 1],
            ArrangeOption::Random => {
                let order = rng.shuffle_key_table(9);
                table = std::array::from_fn(|key| table[order[key]]);
            }
            _ => {}
        }
    }
    table
}

pub(super) fn pms_shared_table(first: ArrangeOption, second: ArrangeOption) -> bool {
    matches!(first, ArrangeOption::Normal | ArrangeOption::Mirror | ArrangeOption::Random)
        && matches!(second, ArrangeOption::Mirror | ArrangeOption::Random)
}

/// The lane pattern LR2 gives `key_mode`, continuing `rng` on the 1P side and then the
/// 2P side. Only RANDOM sides draw; MIRROR and NORMAL sides take their fixed lanes.
///
/// PMS also uses a pattern for a 2P MIRROR. Other layouts need a RANDOM side.
/// Returns `None` when the mode has no LR2 RANDOM or when a side uses
/// another option. S-RANDOM and the others keep BMZ's own arrangement, which a single
/// pattern for both sides would override.
pub(super) fn lr2_random_arrange_pattern(
    rng: &mut Lr2Mt19937,
    key_mode: KeyMode,
    arrange: ArrangeOption,
    arrange_2p: ArrangeOption,
) -> Option<Vec<u8>> {
    if key_mode == KeyMode::K9
        && (pms_shared_table(arrange, arrange_2p) || arrange == ArrangeOption::Mirror)
    {
        let table = pms_key_table(rng, [arrange, arrange_2p]);
        let mut pattern: Vec<_> = (0..key_mode.pattern_len() as u8).collect();
        for (source, destination) in table.into_iter().enumerate().skip(1) {
            pattern[destination] = source as u8;
        }
        return Some(pattern);
    }
    let sides = match key_mode {
        KeyMode::K5 | KeyMode::K7 | KeyMode::K9 => vec![(ArrangeSide::P1, arrange)],
        KeyMode::K10 | KeyMode::K14 => {
            vec![(ArrangeSide::P1, arrange), (ArrangeSide::P2, arrange_2p)]
        }
        _ => return None,
    };
    if !sides.iter().any(|&(_, arrange)| arrange == ArrangeOption::Random) {
        return None;
    }
    if sides.iter().any(|&(_, arrange)| {
        !matches!(arrange, ArrangeOption::Normal | ArrangeOption::Mirror | ArrangeOption::Random)
    }) {
        return None;
    }
    let mut pattern: Vec<usize> = (0..LANE_COUNT).collect();
    for &(side, arrange) in &sides {
        let perm = match arrange {
            ArrangeOption::Random => lr2_shuffle_side(rng, key_mode, side),
            ArrangeOption::Mirror => mirror_lane_permutation_for_side(key_mode, side),
            _ => continue,
        };
        merge_lane_permutation(&mut pattern, &perm);
    }
    Some(pattern.into_iter().take(key_mode.pattern_len()).map(|lane| lane as u8).collect())
}

/// One side's LR2 RANDOM lanes. LR2 shuffles the keys only, as
/// [`Lr2Mt19937::shuffle_key_table`] describes.
fn lr2_shuffle_side(rng: &mut Lr2Mt19937, key_mode: KeyMode, side: ArrangeSide) -> Vec<usize> {
    let mut perm: Vec<usize> = (0..LANE_COUNT).collect();
    for keys in arrange_lane_groups_for_side(key_mode, false, side) {
        let table = rng.shuffle_key_table(keys.len());
        // LR2 maps each source key to its destination; a BMZ pattern lists the
        // source lane of each destination lane.
        for (source, &destination) in table.iter().enumerate().skip(1) {
            perm[keys[destination - 1]] = keys[source - 1];
        }
    }
    perm
}

/// How OpenLR2 arranges a play with an S-RANDOM side: the lanes of the other sides, and the
/// S-RANDOM loop the chart loader runs.
pub(super) struct Lr2ArrangePlan {
    /// The lane pattern of the sides that are not S-RANDOM (RANDOM from OpenLR2's draws, MIRROR),
    /// as [`lr2_random_arrange_pattern`] gives it. `None` when no such side moves.
    pub pattern: Option<Vec<u8>>,
    /// The loader's placement. Its random sequence continues after the tables of both sides:
    /// OpenLR2 draws the RANDOM table of 1P and of 2P before the note loop.
    pub placement: Lr2Placement,
}

/// Shared by the loader and validation of score history. A single play
/// places only 1P but may also consume draws for 2P.
pub(crate) fn supports_lr2_s_random(
    key_mode: KeyMode,
    arrange: ArrangeOption,
    arrange_2p: ArrangeOption,
) -> bool {
    if arrange_2p == ArrangeOption::RandomEx {
        return false;
    }
    match key_mode {
        KeyMode::K9 => arrange == ArrangeOption::SRandom,
        KeyMode::K5 | KeyMode::K7 => is_lr2_s_random(arrange),
        KeyMode::K10 | KeyMode::K14 => {
            let sides = [arrange, arrange_2p];
            sides.into_iter().any(is_lr2_s_random)
                && sides.into_iter().all(|option| {
                    is_lr2_s_random(option)
                        || matches!(
                            option,
                            ArrangeOption::Normal | ArrangeOption::Mirror | ArrangeOption::Random
                        )
                })
        }
        _ => false,
    }
}

/// Whether a side's option is the S-RANDOM OpenLR2 places by itself.
pub(crate) fn is_lr2_s_random(arrange: ArrangeOption) -> bool {
    matches!(arrange, ArrangeOption::SRandom | ArrangeOption::SRandomEx)
}

/// A recorded FLIP applies to both sides, even when the library lists the BMS as SP.
pub(crate) fn is_fixed_lr2_flip(
    double: DoubleOption,
    first: ArrangeOption,
    second: ArrangeOption,
) -> bool {
    double == DoubleOption::Flip
        && [first, second].into_iter().all(|option| {
            matches!(option, ArrangeOption::Normal | ArrangeOption::Mirror | ArrangeOption::Random)
        })
}

/// LR2's arrangement for S-RANDOM, continuing the sequence after the
/// chart's `#RANDOM`. The nine-key table is needed inside the placement loop,
/// because the next note tests the last object on a *drawn* key before mapping it.
///
/// A single-play chart asks for the placement by its 1P side only, but the 2P option still takes
/// draws. OpenLR2 draws the RANDOM table of the 2P side of a single play too (`ParseBmsFile` runs
/// the table loop over both players for 5 and 7 keys) and drops it. Its note loop does not look at
/// the key mode either: with a 2P S-RANDOM / S-RANDOM-EX it draws for each 2P object the chart
/// keeps, and places it. A 2P RANDOM-EX has no such reproduction here and gives `None`.
pub(super) fn lr2_arrange_plan(
    mut rng: Lr2Mt19937,
    applied: crate::play_key_modes::ResolvedKeyOptions,
    arrange: ArrangeOption,
    arrange_2p: ArrangeOption,
) -> Option<Lr2ArrangePlan> {
    let key_mode = applied.modes().source().raw();
    if !supports_lr2_s_random(key_mode, arrange, arrange_2p) {
        return None;
    }
    if key_mode == KeyMode::K9 {
        let table = pms_key_table(&mut rng, [arrange, arrange_2p]);
        return Some(Lr2ArrangePlan {
            pattern: None,
            placement: Lr2Placement {
                rng,
                s_random: [true, false],
                scratch: [false; 2],
                dp_flip: false,
                pms_table: Some(table),
            },
        });
    }
    let sides = [(ArrangeSide::P1, arrange), (ArrangeSide::P2, arrange_2p)];
    let sides = &sides[..if key_mode.is_double() { 2 } else { 1 }];
    let mut pattern: Vec<usize> = (0..LANE_COUNT).collect();
    let mut moved = false;
    // The tables come first, 1P then 2P; S-RANDOM draws nothing here.
    for &(side, arrange) in sides {
        let perm = match arrange {
            ArrangeOption::Random => lr2_shuffle_side(&mut rng, key_mode, side),
            ArrangeOption::Mirror => mirror_lane_permutation_for_side(key_mode, side),
            _ => continue,
        };
        merge_lane_permutation(&mut pattern, &perm);
        moved = true;
    }
    if !key_mode.is_double() && arrange_2p == ArrangeOption::Random {
        let keys = if key_mode == KeyMode::K5 { 5 } else { 7 };
        rng.shuffle_key_table(keys);
    }
    let side_is = |index: usize, wanted: fn(ArrangeOption) -> bool| {
        sides.get(index).is_some_and(|&(_, arrange)| wanted(arrange))
    };
    let second = |wanted: fn(ArrangeOption) -> bool| {
        if key_mode.is_double() { side_is(1, wanted) } else { wanted(arrange_2p) }
    };
    let placement = Lr2Placement {
        rng,
        s_random: [side_is(0, is_lr2_s_random), second(is_lr2_s_random)],
        scratch: [
            side_is(0, |a| a == ArrangeOption::SRandomEx),
            second(|a| a == ArrangeOption::SRandomEx),
        ],
        // The tables belong to the destination sides. The loader flips each
        // visible object before drawing from the shared random sequence.
        dp_flip: applied.double_option() == DoubleOption::Flip,
        pms_table: None,
    };
    let pattern = moved
        .then(|| pattern.into_iter().take(key_mode.pattern_len()).map(|lane| lane as u8).collect());
    Some(Lr2ArrangePlan { pattern, placement })
}
