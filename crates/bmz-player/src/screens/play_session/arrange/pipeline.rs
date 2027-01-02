use super::*;
use crate::assist::battle_copy_ids;

/// Compute only a fixed permutation; never draw a missing seed or import a chart.
pub(crate) fn preview_arrange_pattern(
    source: SourceKeyMode,
    arrangement: &crate::screens::play_start::BattleTargetArrangement,
) -> Option<Vec<u8>> {
    let key_mode = source.raw();
    let is_double = source.is_double();
    // A saved DP pattern may describe only the fixed side. The preview
    // displays a full permutation and cannot represent a per-note side.
    if arrangement.arrange.is_per_note() || (is_double && arrangement.arrange_2p.is_per_note()) {
        return None;
    }
    let mut pattern = if let Some(pattern) = &arrangement.arrange_pattern {
        checked_lane_pattern(key_mode, pattern)?
    } else if let Some(pattern) = arrangement.lr2_seed.and_then(|seed| {
        // A preview has no chart. Assume it has no `#RANDOM`, so RANDOM continues a
        // fresh LR2 sequence; a chart that draws `#RANDOM` first gets other lanes.
        lr2_random_arrange_pattern(
            &mut bmz_chart::lr2_random::Lr2Mt19937::new(seed),
            key_mode,
            arrangement.arrange,
            arrangement.arrange_2p,
        )
    }) {
        pattern.into_iter().map(usize::from).collect()
    } else {
        let packed = arrangement
            .packed_seed
            .and_then(|seed| u64::try_from(seed).ok())
            .and_then(|seed| RandomOptionSeeds::unpack(seed, is_double));
        let seed =
            arrangement.arrange_seed.or_else(|| packed.map(|seeds| i64::from(seeds.p1.value())));
        let seed_2p = if arrangement.legacy_arrange_seed {
            seed.map(|seed| seed.wrapping_add(0x9e37_79b9))
        } else {
            arrangement
                .arrange_seed_2p
                .or_else(|| packed.and_then(|seeds| seeds.p2).map(|seed| i64::from(seed.value())))
        };
        let mut combined: Vec<usize> = (0..LANE_COUNT).collect();
        for (side, arrange, seed) in [
            (ArrangeSide::P1, arrangement.arrange, seed),
            (ArrangeSide::P2, arrangement.arrange_2p, seed_2p),
        ] {
            if matches!(side, ArrangeSide::P2) && !is_double {
                continue;
            }
            let perm = fixed_side_permutation(
                key_mode,
                side,
                arrange,
                seed,
                arrangement.legacy_arrange_seed,
            )?;
            merge_lane_permutation(&mut combined, &perm);
        }
        combined
    };
    if is_double && arrangement.double_option == DoubleOption::Flip {
        // FLIP is applied before the per-side arrangement during launch.
        for lane in &mut pattern {
            *lane = key_mode.flipped_lane(Lane::ALL[*lane]).index();
        }
    } else if !matches!(arrangement.double_option, DoubleOption::Off | DoubleOption::Flip) {
        return None;
    }
    Some(stored_pattern(key_mode, &pattern))
}

pub fn generate_arrange_seed() -> i64 {
    i64::from(RandomOptionSeeds::fresh(false).p1.value())
}

pub(super) fn normal_applied_arrange(
    seed: i64,
    legacy_seed: bool,
    s_random_scheme: SRandomScheme,
    h_random_threshold_ms: Option<u32>,
) -> AppliedArrange {
    AppliedArrange {
        lr2_placement: Default::default(),
        source_key_mode: None,
        arrange: ArrangeOption::Normal,
        arrange_2p: ArrangeOption::Normal,
        double_option: DoubleOption::Off,
        seed: Some(seed),
        seed_2p: None,
        legacy_seed,
        s_random_scheme,
        s_random_scheme_2p: None,
        h_random_threshold_ms,
        lr2_seed: None,
        bms_random_choices: Vec::new(),
        bms_switch_choices: Vec::new(),
        pattern: None,
        local_display_pattern: None,
        pattern_is_partial: false,
        draws_for_2p: false,
        auto_scratch_applied: false,
        requested_keys: None,
        key_mode_conversion: KeyModeConversionConfig::Off,
        seven_to_nine_pattern: SevenToNinePattern::default(),
        seven_to_nine_type: SevenToNineType::default(),
        seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
        beatoraja_replay_layout: None,
        bmz_chart_modifiers: None,
        freq_semitones: 0,
        freq_audio_mode: Default::default(),
    }
}

pub fn apply_arrange(
    chart: &mut PlayableChart,
    arrange: ArrangeOption,
    seed: Option<i64>,
    pattern: Option<&[u8]>,
) -> AppliedArrange {
    apply_arrange_internal(chart, arrange, seed, pattern, false, SRandomScheme::Lm120HzV1, None)
}

pub(super) fn apply_arrange_internal(
    chart: &mut PlayableChart,
    arrange: ArrangeOption,
    seed: Option<i64>,
    pattern: Option<&[u8]>,
    legacy_seed: bool,
    s_random_scheme: SRandomScheme,
    h_random_threshold_ms: Option<u32>,
) -> AppliedArrange {
    let key_mode = chart.layout_key_mode().raw();
    let used_seed = seed.unwrap_or_else(generate_arrange_seed);
    if arrange_requires_scratch(arrange) && !key_mode_has_scratch(key_mode) {
        return normal_applied_arrange(
            used_seed,
            legacy_seed,
            s_random_scheme,
            h_random_threshold_ms,
        );
    }

    if !arrange.is_per_note()
        && let Some(perm) = pattern.and_then(|pattern| checked_lane_pattern(key_mode, pattern))
    {
        apply_lane_permutation(chart, &perm);
        return AppliedArrange {
            lr2_placement: Default::default(),
            source_key_mode: None,
            arrange,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            seed: recorded_side_seed(
                key_mode,
                ArrangeSide::P1,
                arrange,
                used_seed,
                legacy_seed,
                &perm,
            ),
            seed_2p: None,
            legacy_seed,
            s_random_scheme,
            s_random_scheme_2p: None,
            h_random_threshold_ms,
            lr2_seed: None,
            bms_random_choices: Vec::new(),
            bms_switch_choices: Vec::new(),
            pattern: Some(stored_pattern(key_mode, &perm)),
            local_display_pattern: None,
            pattern_is_partial: false,
            draws_for_2p: false,
            auto_scratch_applied: false,
            requested_keys: None,
            key_mode_conversion: KeyModeConversionConfig::Off,
            seven_to_nine_pattern: SevenToNinePattern::default(),
            seven_to_nine_type: SevenToNineType::default(),
            seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
            beatoraja_replay_layout: None,
            bmz_chart_modifiers: None,
            freq_semitones: 0,
            freq_audio_mode: Default::default(),
        };
    }

    match arrange {
        ArrangeOption::Normal => {
            normal_applied_arrange(used_seed, legacy_seed, s_random_scheme, h_random_threshold_ms)
        }
        ArrangeOption::Mirror => {
            let perm = mirror_permutation(key_mode);
            apply_lane_permutation(chart, &perm);
            AppliedArrange {
                lr2_placement: Default::default(),
                source_key_mode: None,
                arrange: ArrangeOption::Mirror,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                seed: Some(used_seed),
                seed_2p: None,
                legacy_seed,
                s_random_scheme,
                s_random_scheme_2p: None,
                h_random_threshold_ms,
                lr2_seed: None,
                bms_random_choices: Vec::new(),
                bms_switch_choices: Vec::new(),
                pattern: Some(stored_pattern(key_mode, &perm)),
                local_display_pattern: None,
                pattern_is_partial: false,
                draws_for_2p: false,
                auto_scratch_applied: false,
                requested_keys: None,
                key_mode_conversion: KeyModeConversionConfig::Off,
                seven_to_nine_pattern: SevenToNinePattern::default(),
                seven_to_nine_type: SevenToNineType::default(),
                seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
                beatoraja_replay_layout: None,
                bmz_chart_modifiers: None,
                freq_semitones: 0,
                freq_audio_mode: Default::default(),
            }
        }
        ArrangeOption::Random => {
            let perm = random_lane_permutation(used_seed, key_mode, false, legacy_seed);
            apply_lane_permutation(chart, &perm);
            AppliedArrange {
                lr2_placement: Default::default(),
                source_key_mode: None,
                arrange: ArrangeOption::Random,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                seed: Some(used_seed),
                seed_2p: None,
                legacy_seed,
                s_random_scheme,
                s_random_scheme_2p: None,
                h_random_threshold_ms,
                lr2_seed: None,
                bms_random_choices: Vec::new(),
                bms_switch_choices: Vec::new(),
                pattern: Some(stored_pattern(key_mode, &perm)),
                local_display_pattern: None,
                pattern_is_partial: false,
                draws_for_2p: false,
                auto_scratch_applied: false,
                requested_keys: None,
                key_mode_conversion: KeyModeConversionConfig::Off,
                seven_to_nine_pattern: SevenToNinePattern::default(),
                seven_to_nine_type: SevenToNineType::default(),
                seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
                beatoraja_replay_layout: None,
                bmz_chart_modifiers: None,
                freq_semitones: 0,
                freq_audio_mode: Default::default(),
            }
        }
        ArrangeOption::RRandom => {
            let perm = rotate_lane_permutation(used_seed, key_mode, false, legacy_seed);
            apply_lane_permutation(chart, &perm);
            AppliedArrange {
                lr2_placement: Default::default(),
                source_key_mode: None,
                arrange: ArrangeOption::RRandom,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                seed: Some(used_seed),
                seed_2p: None,
                legacy_seed,
                s_random_scheme,
                s_random_scheme_2p: None,
                h_random_threshold_ms,
                lr2_seed: None,
                bms_random_choices: Vec::new(),
                bms_switch_choices: Vec::new(),
                pattern: Some(stored_pattern(key_mode, &perm)),
                local_display_pattern: None,
                pattern_is_partial: false,
                draws_for_2p: false,
                auto_scratch_applied: false,
                requested_keys: None,
                key_mode_conversion: KeyModeConversionConfig::Off,
                seven_to_nine_pattern: SevenToNinePattern::default(),
                seven_to_nine_type: SevenToNineType::default(),
                seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
                beatoraja_replay_layout: None,
                bmz_chart_modifiers: None,
                freq_semitones: 0,
                freq_audio_mode: Default::default(),
            }
        }
        ArrangeOption::RandomEx => {
            let perm = random_lane_permutation(used_seed, key_mode, true, legacy_seed);
            apply_lane_permutation(chart, &perm);
            AppliedArrange {
                lr2_placement: Default::default(),
                source_key_mode: None,
                arrange: ArrangeOption::RandomEx,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                seed: Some(used_seed),
                seed_2p: None,
                legacy_seed,
                s_random_scheme,
                s_random_scheme_2p: None,
                h_random_threshold_ms,
                lr2_seed: None,
                bms_random_choices: Vec::new(),
                bms_switch_choices: Vec::new(),
                pattern: Some(stored_pattern(key_mode, &perm)),
                local_display_pattern: None,
                pattern_is_partial: false,
                draws_for_2p: false,
                auto_scratch_applied: false,
                requested_keys: None,
                key_mode_conversion: KeyModeConversionConfig::Off,
                seven_to_nine_pattern: SevenToNinePattern::default(),
                seven_to_nine_type: SevenToNineType::default(),
                seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
                beatoraja_replay_layout: None,
                bmz_chart_modifiers: None,
                freq_semitones: 0,
                freq_audio_mode: Default::default(),
            }
        }
        ArrangeOption::FRandom | ArrangeOption::MFRandom => {
            let perm = f_random_lane_permutation(used_seed, key_mode, arrange, legacy_seed);
            apply_lane_permutation(chart, &perm);
            AppliedArrange {
                lr2_placement: Default::default(),
                source_key_mode: None,
                arrange,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                seed: Some(used_seed),
                seed_2p: None,
                legacy_seed,
                s_random_scheme,
                s_random_scheme_2p: None,
                h_random_threshold_ms,
                lr2_seed: None,
                bms_random_choices: Vec::new(),
                bms_switch_choices: Vec::new(),
                pattern: Some(stored_pattern(key_mode, &perm)),
                local_display_pattern: None,
                pattern_is_partial: false,
                draws_for_2p: false,
                auto_scratch_applied: false,
                requested_keys: None,
                key_mode_conversion: KeyModeConversionConfig::Off,
                seven_to_nine_pattern: SevenToNinePattern::default(),
                seven_to_nine_type: SevenToNineType::default(),
                seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
                beatoraja_replay_layout: None,
                bmz_chart_modifiers: None,
                freq_semitones: 0,
                freq_audio_mode: Default::default(),
            }
        }
        ArrangeOption::SRandom
        | ArrangeOption::Spiral
        | ArrangeOption::HRandom
        | ArrangeOption::AllScratch
        | ArrangeOption::SRandomEx => {
            apply_note_arrange(
                chart,
                arrange,
                used_seed,
                legacy_seed,
                s_random_scheme,
                h_random_threshold_ms,
            );
            AppliedArrange {
                lr2_placement: Default::default(),
                source_key_mode: None,
                arrange,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                seed: Some(used_seed),
                seed_2p: None,
                legacy_seed,
                s_random_scheme,
                s_random_scheme_2p: None,
                h_random_threshold_ms,
                lr2_seed: None,
                bms_random_choices: Vec::new(),
                bms_switch_choices: Vec::new(),
                pattern: None,
                local_display_pattern: None,
                pattern_is_partial: false,
                draws_for_2p: false,
                auto_scratch_applied: false,
                requested_keys: None,
                key_mode_conversion: KeyModeConversionConfig::Off,
                seven_to_nine_pattern: SevenToNinePattern::default(),
                seven_to_nine_type: SevenToNineType::default(),
                seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
                beatoraja_replay_layout: None,
                bmz_chart_modifiers: None,
                freq_semitones: 0,
                freq_audio_mode: Default::default(),
            }
        }
    }
}

pub(super) fn arrange_requires_scratch(arrange: ArrangeOption) -> bool {
    matches!(
        arrange,
        ArrangeOption::AllScratch | ArrangeOption::RandomEx | ArrangeOption::SRandomEx
    )
}

pub(super) fn key_mode_has_scratch(key_mode: KeyMode) -> bool {
    key_mode.active_lanes().iter().any(|&lane| lane.is_scratch_or_wheel())
}

pub fn apply_arrange_pair(
    chart: &mut PlayableChart,
    arrange_1p: ArrangeOption,
    arrange_2p: ArrangeOption,
    seed: Option<i64>,
    seed_2p: Option<i64>,
    legacy_seed: bool,
    s_random_scheme: SRandomScheme,
    s_random_scheme_2p: Option<SRandomScheme>,
    h_random_threshold_ms: Option<u32>,
    pattern: Option<&[u8]>,
) -> AppliedArrange {
    let used_seed = seed.unwrap_or_else(generate_arrange_seed);
    let key_mode = chart.layout_key_mode().raw();
    if !key_mode.is_double() {
        return apply_arrange_internal(
            chart,
            arrange_1p,
            Some(used_seed),
            pattern,
            legacy_seed,
            s_random_scheme,
            h_random_threshold_ms,
        );
    }

    let used_seed_2p = if legacy_seed {
        used_seed.wrapping_add(0x9e37_79b9)
    } else {
        seed_2p.unwrap_or_else(generate_arrange_seed)
    };
    let used_s_random_scheme_2p = s_random_scheme_2p.unwrap_or(s_random_scheme);
    let recorded = pattern.and_then(|pattern| checked_lane_pattern(key_mode, pattern));
    // Apply the stored mapping in one pass. Legacy 16-entry permutations may
    // include a side swap. A partial DP recording leaves the dynamic side at
    // identity and still needs its per-note algorithm below.
    if let Some(perm) = &recorded {
        apply_lane_permutation(chart, perm);
    }
    let mut apply_side = |side, arrange: ArrangeOption, used_seed, scheme| {
        if recorded.is_some() && !arrange.is_per_note() {
            return None;
        }
        apply_arrange_side(
            chart,
            arrange,
            Some(used_seed),
            side,
            legacy_seed,
            scheme,
            h_random_threshold_ms,
        )
    };
    let perm_1p = apply_side(ArrangeSide::P1, arrange_1p, used_seed, s_random_scheme);
    let perm_2p = apply_side(ArrangeSide::P2, arrange_2p, used_seed_2p, used_s_random_scheme_2p);
    let seed_for = |side, arrange, seed| match &recorded {
        Some(perm) => recorded_side_seed(key_mode, side, arrange, seed, legacy_seed, perm),
        None => Some(seed),
    };
    let first_seed = seed_for(ArrangeSide::P1, arrange_1p, used_seed);
    let second_seed = seed_for(ArrangeSide::P2, arrange_2p, used_seed_2p);
    let has_perm = recorded.is_some() || perm_1p.is_some() || perm_2p.is_some();
    let pattern_is_partial = has_perm && (arrange_1p.is_per_note() || arrange_2p.is_per_note());
    let mut combined_perm = recorded.unwrap_or_else(|| (0..LANE_COUNT).collect());
    for perm in [perm_1p, perm_2p].into_iter().flatten() {
        merge_lane_permutation(&mut combined_perm, &perm);
    }

    AppliedArrange {
        lr2_placement: Default::default(),
        source_key_mode: None,
        arrange: arrange_1p,
        arrange_2p,
        double_option: DoubleOption::Off,
        seed: first_seed,
        seed_2p: second_seed,
        legacy_seed,
        s_random_scheme,
        s_random_scheme_2p: Some(used_s_random_scheme_2p),
        h_random_threshold_ms,
        lr2_seed: None,
        bms_random_choices: Vec::new(),
        bms_switch_choices: Vec::new(),
        pattern: has_perm.then(|| stored_pattern(key_mode, &combined_perm)),
        local_display_pattern: None,
        pattern_is_partial,
        draws_for_2p: false,
        auto_scratch_applied: false,
        requested_keys: None,
        key_mode_conversion: KeyModeConversionConfig::Off,
        seven_to_nine_pattern: SevenToNinePattern::default(),
        seven_to_nine_type: SevenToNineType::default(),
        seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
        beatoraja_replay_layout: None,
        bmz_chart_modifiers: None,
        freq_semitones: 0,
        freq_audio_mode: Default::default(),
    }
}

pub(crate) fn apply_double_option(chart: &mut PlayableChart, double_option: DoubleOption) {
    match double_option {
        DoubleOption::Off => return,
        DoubleOption::Flip => {
            if !chart.layout_key_mode().is_double() {
                return;
            }
        }
        DoubleOption::Battle | DoubleOption::BattleAutoScratch => {
            apply_battle_double_option(
                chart,
                KeyTransformation::DoubleBattle {
                    auto_scratch: double_option == DoubleOption::BattleAutoScratch,
                },
            );
            return;
        }
    }

    let perm = Lane::ALL.map(|lane| chart.layout_key_mode().flipped_lane(lane).index());
    apply_lane_permutation(chart, &perm);
}

fn battle_pairs(modes: PlayKeyModes) -> impl Iterator<Item = (Lane, Lane)> {
    let target = modes.layout();
    modes.source().raw().active_lanes().iter().map(move |&lane| (lane, target.flipped_lane(lane)))
}

pub(super) fn apply_battle_double_option(
    chart: &mut PlayableChart,
    transformation: KeyTransformation,
) {
    if !matches!(
        transformation,
        KeyTransformation::OpponentBattle | KeyTransformation::DoubleBattle { .. }
    ) {
        return;
    }
    let Some(modes) = prepare_key_transformation(chart, transformation) else {
        return;
    };
    let mut copy_id = battle_copy_ids(chart, None);
    let mut cloned_ids = std::collections::HashMap::new();
    for (source, dest) in battle_pairs(modes) {
        let source_index = source.index();
        let dest_index = dest.index();
        let clones: Vec<NoteEvent> = chart.lane_notes[source_index]
            .iter()
            .cloned()
            .map(|mut note| {
                let new_id = copy_id(note.id);
                cloned_ids.insert(note.id, new_id);
                note.id = new_id;
                note.lane = dest;
                note
            })
            .collect();
        chart.lane_notes[dest_index].extend(clones);
    }
    // A copy is judged at its source's OpenLR2 time.
    copy_legacy_note_times(chart, None, &cloned_ids);

    let source_to_dest: std::collections::HashMap<_, _> = battle_pairs(modes).collect();
    let mut cloned_long_notes = Vec::new();
    for pair in &chart.long_notes {
        let Some(&dest) = source_to_dest.get(&pair.lane) else {
            continue;
        };
        let (Some(&start_note_id), Some(&end_note_id)) =
            (cloned_ids.get(&pair.start_note_id), cloned_ids.get(&pair.end_note_id))
        else {
            continue;
        };
        let mut cloned = pair.clone();
        cloned.lane = dest;
        cloned.start_note_id = start_note_id;
        cloned.end_note_id = end_note_id;
        cloned_long_notes.push(cloned);
    }
    chart.long_notes.extend(cloned_long_notes);
    let zones: Vec<_> = chart
        .metadata
        .free_zones
        .iter()
        .filter_map(|zone| {
            let mut cloned = zone.clone();
            cloned.lane = *source_to_dest.get(&zone.lane)?;
            cloned.note_id = *cloned_ids.get(&zone.note_id)?;
            cloned.inner_notes =
                zone.inner_notes.iter().filter_map(|id| cloned_ids.get(id).copied()).collect();
            Some(cloned)
        })
        .collect();
    chart.metadata.free_zones.extend(zones);
    chart.total_notes = chart.total_notes.saturating_mul(2);
    chart.metadata.key_modes = modes;
}

/// Build the 2P presentation lanes from an independently arranged opponent.
/// The primary chart remains the score source; the opponent chart is judged by
/// `BattleOpponentSession` and these cloned notes are display-only.
pub(super) fn apply_battle_opponent_chart(chart: &mut PlayableChart, opponent: &PlayableChart) {
    if opponent.layout_key_mode() != chart.layout_key_mode() {
        return;
    }
    let Some(modes) = prepare_key_transformation(chart, KeyTransformation::OpponentBattle) else {
        return;
    };
    let mut copy_id = battle_copy_ids(chart, Some(opponent));
    let mut cloned_ids = std::collections::HashMap::new();
    for (source, destination) in battle_pairs(modes) {
        let notes = opponent.lane_notes[source.index()]
            .iter()
            .cloned()
            .map(|mut note| {
                let cloned_id = copy_id(note.id);
                cloned_ids.insert(note.id, cloned_id);
                note.id = cloned_id;
                note.lane = destination;
                note
            })
            .collect();
        chart.lane_notes[destination.index()] = notes;
    }
    copy_legacy_note_times(chart, Some(opponent), &cloned_ids);
    let source_to_destination: std::collections::HashMap<_, _> = battle_pairs(modes).collect();
    for pair in &opponent.long_notes {
        let Some(&destination) = source_to_destination.get(&pair.lane) else {
            continue;
        };
        let (Some(&start_note_id), Some(&end_note_id)) =
            (cloned_ids.get(&pair.start_note_id), cloned_ids.get(&pair.end_note_id))
        else {
            continue;
        };
        let mut cloned = pair.clone();
        cloned.lane = destination;
        cloned.start_note_id = start_note_id;
        cloned.end_note_id = end_note_id;
        chart.long_notes.push(cloned);
    }
    for zone in &opponent.metadata.free_zones {
        if let (Some(&lane), Some(&note_id)) =
            (source_to_destination.get(&zone.lane), cloned_ids.get(&zone.note_id))
        {
            let mut cloned = zone.clone();
            cloned.lane = lane;
            cloned.note_id = note_id;
            cloned.inner_notes =
                zone.inner_notes.iter().filter_map(|id| cloned_ids.get(id).copied()).collect();
            chart.metadata.free_zones.push(cloned);
        }
    }
    // Opponent notes are display-only. Keep the semantic TOTAL NOTES owned by
    // the primary chart so preload/skin/result paths cannot observe a doubled
    // value from the 14-lane presentation container.
    chart.metadata.key_modes = modes;
}

/// Gives each copy (`copies`: source note ID to the copy's ID) the OpenLR2 time of its source.
/// The source is a note of `from`, or of `chart` itself when that is `None`. A chart with no
/// such times (not an LR2 chart in OpenLR2's order) is left alone.
fn copy_legacy_note_times(
    chart: &mut PlayableChart,
    from: Option<&PlayableChart>,
    copies: &std::collections::HashMap<NoteId, NoteId>,
) {
    let source = from.unwrap_or(chart).metadata.legacy_note_ms.clone();
    let Some(source) = source else { return };
    let copied: Vec<_> =
        copies.iter().filter_map(|(old, new)| source.get(old).map(|&ms| (*new, ms))).collect();
    if copied.is_empty() {
        return;
    }
    let table = chart.metadata.legacy_note_ms.get_or_insert_with(Default::default);
    std::sync::Arc::make_mut(table).extend(copied);
}

pub(crate) fn second_player_lane_mask(
    mode: bmz_core::key_mode::LayoutKeyMode,
) -> [bool; LANE_COUNT] {
    Lane::ALL.map(|lane| mode.is_second_player(lane))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ArrangeSide {
    P1,
    P2,
}
