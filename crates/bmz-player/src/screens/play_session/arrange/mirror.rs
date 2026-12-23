//! RIVALCHART MIRROR: the copied rival chart mirrored left to right on each side, written
//! back as an ordinary arrangement option and beatoraja seed so that the score and the
//! replay reproduce it.

use super::*;
use crate::random_option_seed::RANDOM_OPTION_SEED_MAX;

/// The rival's chart as copied for this play.
pub(crate) struct CopiedArrangement<'a> {
    pub(crate) arrange: ArrangeOption,
    pub(crate) arrange_2p: ArrangeOption,
    pub(crate) double_option: DoubleOption,
    /// The rival's seeds; `None` when only the options were copied.
    pub(crate) seed: Option<i64>,
    pub(crate) seed_2p: Option<i64>,
    pub(crate) legacy_seed: bool,
    /// The rival's final lanes, as stored with a replay.
    pub(crate) pattern: Option<&'a [u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MirroredArrangement {
    pub(crate) arrange: ArrangeOption,
    pub(crate) arrange_2p: ArrangeOption,
    pub(crate) seed: Option<i64>,
    pub(crate) seed_2p: Option<i64>,
    pub(crate) pattern: Option<Vec<u8>>,
}

/// Mirrors each side of a copied chart. NORMAL and MIRROR swap, as do F-RANDOM and
/// MF-RANDOM; RANDOM, RANDOM-EX and R-RANDOM keep their option. Seeded sides take the
/// first beatoraja seed that produces the mirrored lanes. Per-note arrangements
/// (S-RANDOM etc.) and sides without the rival's seed or lanes keep the copied chart.
/// `None` leaves the whole copy unchanged.
pub(crate) fn mirror_copied_arrangement(
    key_mode: KeyMode,
    copied: &CopiedArrangement<'_>,
) -> Option<MirroredArrangement> {
    if !matches!(copied.double_option, DoubleOption::Off | DoubleOption::Flip) {
        return None;
    }
    let is_double = key_mode.is_double();
    let pattern = copied.pattern.and_then(|p| checked_lane_pattern(key_mode, p));
    if key_mode.is_keyboard() {
        return mirror_keyboard(key_mode, copied, pattern.as_deref());
    }
    // Legacy BMZ seeds derive the 2P seed from the 1P seed.
    let source_seed_2p = if copied.legacy_seed {
        copied.seed.map(|seed| seed.wrapping_add(0x9e37_79b9))
    } else {
        copied.seed_2p
    };
    let mirror = |side, arrange, seed| {
        mirror_side(key_mode, side, arrange, seed, copied.legacy_seed, pattern.as_deref())
    };
    let first = mirror(ArrangeSide::P1, copied.arrange, copied.seed);
    let second =
        if is_double { mirror(ArrangeSide::P2, copied.arrange_2p, source_seed_2p) } else { None };
    if first.is_none() && second.is_none() {
        return None;
    }
    // The result uses the current seed scheme: a legacy seed kept on the other side
    // would be read differently.
    if copied.legacy_seed && (first.is_none() || (is_double && second.is_none())) {
        return None;
    }
    let (arrange, seed) = first.unwrap_or((copied.arrange, copied.seed));
    let (arrange_2p, seed_2p) = second.unwrap_or((copied.arrange_2p, copied.seed_2p));
    Some(MirroredArrangement { arrange, arrange_2p, seed, seed_2p, pattern: None })
}

// The 24-bit seed space cannot cover all 24! orders. Record the actual
// destinations instead of blocking the launch thread with an inverse search.
fn mirror_keyboard(
    mode: KeyMode,
    copied: &CopiedArrangement<'_>,
    recorded: Option<&[usize]>,
) -> Option<MirroredArrangement> {
    let mut result = MirroredArrangement {
        arrange: copied.arrange,
        arrange_2p: copied.arrange_2p,
        seed: copied.seed,
        seed_2p: copied.seed_2p,
        pattern: None,
    };
    let mut combined: Vec<_> = (0..LANE_COUNT).collect();
    let mut changed = false;
    let mut save_lanes = false;
    for (side, arrange, seed) in [
        (ArrangeSide::P1, &mut result.arrange, &mut result.seed),
        (ArrangeSide::P2, &mut result.arrange_2p, &mut result.seed_2p),
    ] {
        if (side == ArrangeSide::P2 && !mode.is_double()) || arrange.is_per_note() {
            continue;
        }
        let from_seed;
        let original = match recorded {
            Some(pattern) => pattern,
            None => {
                let Some(perm) =
                    fixed_side_permutation(mode, side, *arrange, *seed, copied.legacy_seed)
                else {
                    // An option-only copy must still draw the other side afresh.
                    continue;
                };
                from_seed = perm;
                &from_seed
            }
        };
        let mirror = mirror_lane_permutation_for_side(mode, side);
        for &lane in mode.active_lanes() {
            if mode.is_second_player(lane) == (side == ArrangeSide::P2) {
                combined[lane.index()] = original[mirror[lane.index()]];
            }
        }
        changed = true;
        save_lanes |= recorded.is_some() || arrange.uses_seed();
        *arrange = match *arrange {
            ArrangeOption::Normal => ArrangeOption::Mirror,
            ArrangeOption::Mirror => ArrangeOption::Normal,
            ArrangeOption::FRandom => ArrangeOption::MFRandom,
            ArrangeOption::MFRandom => ArrangeOption::FRandom,
            other => other,
        };
        if arrange.uses_seed() {
            *seed = None;
        }
    }
    if save_lanes {
        result.pattern = Some(stored_pattern(mode, &combined));
    }
    changed.then_some(result)
}

fn mirror_side(
    key_mode: KeyMode,
    side: ArrangeSide,
    arrange: ArrangeOption,
    seed: Option<i64>,
    legacy_seed: bool,
    pattern: Option<&[usize]>,
) -> Option<(ArrangeOption, Option<i64>)> {
    let arrange = if arrange_requires_scratch(arrange) && !key_mode_has_scratch(key_mode) {
        ArrangeOption::Normal
    } else {
        arrange
    };
    let target_arrange = match arrange {
        ArrangeOption::Normal => return Some((ArrangeOption::Mirror, seed)),
        ArrangeOption::Mirror => return Some((ArrangeOption::Normal, seed)),
        ArrangeOption::FRandom => ArrangeOption::MFRandom,
        ArrangeOption::MFRandom => ArrangeOption::FRandom,
        ArrangeOption::Random | ArrangeOption::RandomEx | ArrangeOption::RRandom => arrange,
        _ => return None,
    };
    let source = match pattern {
        Some(pattern) => pattern.to_vec(),
        None => fixed_side_permutation(key_mode, side, arrange, seed, legacy_seed)?,
    };
    let mirror = mirror_lane_permutation_for_side(key_mode, side);
    let target = compose_lane_permutations(&source, &mirror);
    let found = find_seed(key_mode, side, target_arrange, &target, &mirror);
    if found.is_none() {
        tracing::warn!(
            arrange = target_arrange.as_str(),
            ?key_mode,
            "no arrangement seed produces the mirrored lanes; keeping the copied chart"
        );
    }
    found.map(|seed| (target_arrange, Some(seed)))
}

/// Finds independent beatoraja seeds that reproduce the entire recorded lane pattern.
/// NORMAL and MIRROR need no seed to reproduce their lanes. A per-note side is the identity
/// in a pattern and returns no seed: the caller's seed stays its seed.
pub(super) fn seeds_for_lane_pattern(
    key_mode: KeyMode,
    arrange_1p: ArrangeOption,
    arrange_2p: ArrangeOption,
    pattern: &[u8],
) -> Option<(Option<i64>, Option<i64>)> {
    if key_mode.is_keyboard() {
        return None;
    }
    let target = checked_lane_pattern(key_mode, pattern)?;
    let reproduce = |side, arrange: ArrangeOption| {
        if arrange.is_per_note() {
            return Some((None, (0..LANE_COUNT).collect::<Vec<usize>>()));
        }
        let seed = match arrange {
            ArrangeOption::Normal | ArrangeOption::Mirror => None,
            ArrangeOption::Random => {
                let mirror = mirror_lane_permutation_for_side(key_mode, side);
                Some(find_seed(key_mode, side, arrange, &target, &mirror)?)
            }
            _ => return None,
        };
        Some((seed, fixed_side_permutation(key_mode, side, arrange, seed, false)?))
    };
    let (seed, mut reproduced) = reproduce(ArrangeSide::P1, arrange_1p)?;
    let seed_2p = if key_mode.is_double() {
        let (seed_2p, perm) = reproduce(ArrangeSide::P2, arrange_2p)?;
        merge_lane_permutation(&mut reproduced, &perm);
        seed_2p
    } else {
        None
    };
    (reproduced == target).then_some((seed, seed_2p))
}

/// Whether the copied seeds give the recorded lane pattern by themselves, so that the pattern
/// is not needed. A per-note side is the identity in the pattern.
pub(super) fn seeds_reproduce_lane_pattern(
    key_mode: KeyMode,
    arrange_1p: ArrangeOption,
    arrange_2p: ArrangeOption,
    seed: Option<i64>,
    seed_2p: Option<i64>,
    legacy_seed: bool,
    pattern: &[u8],
) -> bool {
    if key_mode.is_keyboard() {
        return false;
    }
    let Some(target) = checked_lane_pattern(key_mode, pattern) else {
        return false;
    };
    // Legacy BMZ seeds derive the 2P seed from the 1P seed.
    let seed_2p =
        if legacy_seed { seed.map(|seed| seed.wrapping_add(0x9e37_79b9)) } else { seed_2p };
    let reproduce = |side, arrange: ArrangeOption, seed: Option<i64>| {
        if arrange.is_per_note() {
            return Some((0..LANE_COUNT).collect::<Vec<usize>>());
        }
        let seed = match arrange {
            ArrangeOption::Normal | ArrangeOption::Mirror => None,
            _ => Some(seed?),
        };
        fixed_side_permutation(key_mode, side, arrange, seed, legacy_seed)
    };
    let Some(mut reproduced) = reproduce(ArrangeSide::P1, arrange_1p, seed) else {
        return false;
    };
    if key_mode.is_double() {
        let Some(perm) = reproduce(ArrangeSide::P2, arrange_2p, seed_2p) else {
            return false;
        };
        merge_lane_permutation(&mut reproduced, &perm);
    }
    reproduced == target
}

/// The first beatoraja seed (from 0) for which `arrange` puts this side's lanes as in
/// `target`. Every lane order of up to 9 lanes has at least 20 of the 24-bit seeds.
fn find_seed(
    key_mode: KeyMode,
    side: ArrangeSide,
    arrange: ArrangeOption,
    target: &[usize],
    mirror: &[usize],
) -> Option<i64> {
    let max = i64::from(RANDOM_OPTION_SEED_MAX);
    if arrange == ArrangeOption::RRandom {
        // Only 2 * (lanes - 1) rotations and reflections: generate each candidate.
        let lanes: Vec<usize> =
            arrange_lane_groups_for_side(key_mode, false, side).into_iter().flatten().collect();
        return (0..=max).find(|&seed| {
            fixed_side_permutation(key_mode, side, arrange, Some(seed), false)
                .is_some_and(|perm| lanes.iter().all(|&lane| perm[lane] == target[lane]))
        });
    }
    let groups = match arrange {
        ArrangeOption::FRandom | ArrangeOption::MFRandom => {
            f_random_lane_groups_for_side(key_mode, side)
        }
        _ => arrange_lane_groups_for_side(key_mode, arrange == ArrangeOption::RandomEx, side),
    };
    // MF-RANDOM is F-RANDOM followed by the side's mirror, which is its own inverse.
    let shuffled = if arrange == ArrangeOption::MFRandom {
        compose_lane_permutations(target, mirror)
    } else {
        target.to_vec()
    };
    (0..=max).find(|&seed| {
        let mut rng = ArrangeRng::new(seed, false);
        groups.iter().all(|group| shuffle_lane_group_matches(&mut rng, group, &shuffled))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pattern of a play whose `side` is RANDOM with `seed` and whose other side is left.
    fn one_random_side(side: ArrangeSide, seed: i64) -> Vec<u8> {
        let perm =
            fixed_side_permutation(KeyMode::K14, side, ArrangeOption::Random, Some(seed), false)
                .unwrap();
        stored_pattern(KeyMode::K14, &perm)
    }

    #[test]
    fn a_per_note_side_is_the_identity_of_a_lane_pattern() {
        for (per_note, first) in [
            (ArrangeOption::SRandom, true),
            (ArrangeOption::HRandom, true),
            (ArrangeOption::SRandom, false),
        ] {
            let (side, arrange_1p, arrange_2p) = if first {
                (ArrangeSide::P2, per_note, ArrangeOption::Random)
            } else {
                (ArrangeSide::P1, ArrangeOption::Random, per_note)
            };
            let pattern = one_random_side(side, 6);
            let (seed, seed_2p) =
                seeds_for_lane_pattern(KeyMode::K14, arrange_1p, arrange_2p, &pattern)
                    .expect("seeds");
            let (random, other) = if first { (seed_2p, seed) } else { (seed, seed_2p) };
            assert_eq!(other, None);
            assert_eq!(one_random_side(side, random.unwrap()), pattern);
        }
    }

    #[test]
    fn a_lane_pattern_that_moves_a_per_note_side_has_no_seeds() {
        let mut combined = fixed_side_permutation(
            KeyMode::K14,
            ArrangeSide::P1,
            ArrangeOption::Random,
            Some(5),
            false,
        )
        .unwrap();
        let second = fixed_side_permutation(
            KeyMode::K14,
            ArrangeSide::P2,
            ArrangeOption::Random,
            Some(6),
            false,
        )
        .unwrap();
        merge_lane_permutation(&mut combined, &second);
        let pattern = stored_pattern(KeyMode::K14, &combined);
        assert_eq!(
            seeds_for_lane_pattern(
                KeyMode::K14,
                ArrangeOption::SRandom,
                ArrangeOption::Random,
                &pattern
            ),
            None
        );
    }

    #[test]
    fn copied_seeds_that_give_the_lane_pattern_replace_it() {
        let perm = fixed_side_permutation(
            KeyMode::K14,
            ArrangeSide::P2,
            ArrangeOption::RRandom,
            Some(7),
            false,
        )
        .unwrap();
        let pattern = stored_pattern(KeyMode::K14, &perm);
        let reproduce = |key_mode, seed_2p| {
            seeds_reproduce_lane_pattern(
                key_mode,
                ArrangeOption::SRandom,
                ArrangeOption::RRandom,
                Some(5),
                Some(seed_2p),
                false,
                &pattern,
            )
        };
        assert!(reproduce(KeyMode::K14, 7));
        assert!(!reproduce(KeyMode::K14, 8));
        assert!(!reproduce(KeyMode::K24, 7));
    }
}
