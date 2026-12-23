use super::*;

pub(super) fn best_score_option_index(ref_id: i32, state: &SkinDrawState) -> i64 {
    state
        .skin_attempt
        .best_score_options
        .and_then(|options| options.index(ref_id))
        .map_or(-1, |index| index as i64)
}

pub fn select_arrange_index(arrange: &str) -> usize {
    match arrange {
        "MIRROR" => 1,
        "RANDOM" | "F-RANDOM" | "MF-RANDOM" => 2,
        "R-RANDOM" => 3,
        "S-RANDOM" => 4,
        "SPIRAL" => 5,
        "H-RANDOM" => 6,
        "ALL-SCR" => 7,
        "RANDOM-EX" => 8,
        "S-RANDOM-EX" => 9,
        _ => 0,
    }
}

pub fn extended_arrange_index(arrange: &str) -> usize {
    match arrange {
        "F-RANDOM" => 10,
        "MF-RANDOM" => 11,
        _ => select_arrange_index(arrange),
    }
}

pub fn select_double_option_index(double_option: &str) -> usize {
    match double_option {
        "FLIP" => 1,
        "BATTLE" => 2,
        "BATTLE AS" => 3,
        _ => 0,
    }
}

pub fn select_hs_fix_index(hs_fix: &str) -> usize {
    match hs_fix {
        "START BPM" => 1,
        "MAX BPM" => 2,
        "MAIN BPM" => 3,
        "MIN BPM" => 4,
        _ => 0,
    }
}

pub(crate) fn select_battle_lane_refs(
    battle: &crate::scene::SelectBattleSnapshot,
) -> [u8; SKIN_RANDOM_LANE_REF_COUNT] {
    let mut pattern = battle.lane_shuffle_pattern.clone();
    if matches!(battle.key_mode.raw(), KeyMode::K10 | KeyMode::K14) {
        // The DP option label carries FLIP; key tiles show numbers within each
        // source side, including patterns that moved that side across the screen.
        for (destination, source) in pattern.iter_mut().enumerate() {
            if destination <= 7 {
                *source = match *source {
                    8..=14 => *source - 7,
                    15 => 0,
                    other => other,
                };
            } else {
                *source = match *source {
                    1..=7 => *source + 7,
                    0 => 15,
                    other => other,
                };
            }
        }
    }
    random_lane_refs(&pattern, battle.key_mode.raw())
}

pub(crate) fn random_lane_refs(
    pattern: &[u8],
    key_mode: KeyMode,
) -> [u8; SKIN_RANDOM_LANE_REF_COUNT] {
    let mut refs = [0; SKIN_RANDOM_LANE_REF_COUNT];
    if pattern.is_empty() {
        return refs;
    }

    if key_mode.is_keyboard() {
        // Legacy random refs only have nine key slots per player.
        for &lane in key_mode.active_lanes() {
            let key = key_mode.side_key(lane);
            if key <= 9
                && let Some(&source) = pattern.get(lane.index())
                && let Some(source) = Lane::ALL.get(usize::from(source))
                && source.keyboard_index().is_some()
            {
                let offset = if key_mode.is_second_player(lane) { 10 } else { 0 };
                refs[offset + key - 1] = key_mode.side_key(*source) as u8;
            }
        }
        return refs;
    }
    let mut p1_slot = 0;
    let mut p2_slot = 0;
    for &lane in key_mode.active_lanes() {
        if is_p1_random_key_lane(key_mode, lane) {
            if p1_slot < 9 {
                refs[p1_slot] = random_lane_display_value(pattern, lane, key_mode, false);
            }
            p1_slot += 1;
        } else if is_p2_random_key_lane(lane) {
            if p2_slot < 9 {
                refs[10 + p2_slot] = random_lane_display_value(pattern, lane, key_mode, true);
            }
            p2_slot += 1;
        }
    }

    if key_mode.active_lanes().contains(&Lane::Scratch) {
        refs[9] = random_lane_display_value(pattern, Lane::Scratch, key_mode, false);
    }
    if key_mode.active_lanes().contains(&Lane::Scratch2) {
        refs[19] = random_lane_display_value(pattern, Lane::Scratch2, key_mode, true);
    }

    refs
}

pub(crate) fn fixed_random_lane_refs(
    pattern: &[u8],
    arrangement_layout: LayoutKeyMode,
    arrange: &str,
    arrange_2p: &str,
) -> [u8; SKIN_RANDOM_LANE_REF_COUNT] {
    let mut refs = random_lane_refs(pattern, arrangement_layout.raw());
    let arrange_index = select_arrange_index(arrange);
    let arrange_2p_index = select_arrange_index(arrange_2p);
    for (slot, value) in refs.iter_mut().enumerate() {
        let side_arrange_index = if slot < 10 { arrange_index } else { arrange_2p_index };
        let scratch_ref = matches!(slot, 9 | 19);
        let displayable_arrange = if scratch_ref {
            side_arrange_index == 8
        } else {
            matches!(side_arrange_index, 2 | 3 | 8)
        };
        if !displayable_arrange {
            *value = 0;
        }
    }
    refs
}

pub(super) fn random_lane_display_value(
    pattern: &[u8],
    display_lane: Lane,
    key_mode: KeyMode,
    is_2p_side: bool,
) -> u8 {
    let Some(source) = pattern.get(display_lane.index()).copied().map(usize::from) else {
        return 0;
    };
    if source >= LANE_COUNT {
        return 0;
    }
    if is_2p_side {
        p2_random_lane_number(source, key_mode)
    } else {
        p1_random_lane_number(source, key_mode)
    }
}

pub(super) fn is_p1_random_key_lane(key_mode: KeyMode, lane: Lane) -> bool {
    matches!(
        lane,
        Lane::Key1 | Lane::Key2 | Lane::Key3 | Lane::Key4 | Lane::Key5 | Lane::Key6 | Lane::Key7
    ) || (key_mode == KeyMode::K9 && matches!(lane, Lane::Key8 | Lane::Key9))
}

pub(super) fn is_p2_random_key_lane(lane: Lane) -> bool {
    matches!(
        lane,
        Lane::Key8
            | Lane::Key9
            | Lane::Key10
            | Lane::Key11
            | Lane::Key12
            | Lane::Key13
            | Lane::Key14
    )
}

pub(super) fn p1_random_lane_number(source: usize, key_mode: KeyMode) -> u8 {
    match Lane::ALL[source] {
        Lane::Scratch => p1_random_side_key_count(key_mode),
        Lane::Key1 => 1,
        Lane::Key2 => 2,
        Lane::Key3 => 3,
        Lane::Key4 => 4,
        Lane::Key5 => 5,
        Lane::Key6 => 6,
        Lane::Key7 => 7,
        Lane::Key8 if key_mode == KeyMode::K9 => 8,
        Lane::Key9 if key_mode == KeyMode::K9 => 9,
        _ => 0,
    }
}

pub(super) fn p2_random_lane_number(source: usize, key_mode: KeyMode) -> u8 {
    match Lane::ALL[source] {
        Lane::Key8 => 1,
        Lane::Key9 => 2,
        Lane::Key10 => 3,
        Lane::Key11 => 4,
        Lane::Key12 => 5,
        Lane::Key13 => 6,
        Lane::Key14 => 7,
        Lane::Scratch2 => p2_random_side_key_count(key_mode),
        _ => 0,
    }
}

pub(super) fn p1_random_side_key_count(key_mode: KeyMode) -> u8 {
    match key_mode {
        KeyMode::K4 => 4,
        KeyMode::K5 => 6,
        KeyMode::K6 => 6,
        KeyMode::K7 | KeyMode::K8 | KeyMode::K14 => 8,
        KeyMode::K9 => 9,
        KeyMode::K10 => 6,
        KeyMode::K24 | KeyMode::K48 => 26,
    }
}

pub(super) fn p2_random_side_key_count(key_mode: KeyMode) -> u8 {
    match key_mode {
        KeyMode::K10 => 6,
        KeyMode::K14 => 8,
        KeyMode::K48 => 26,
        _ => 0,
    }
}

pub(super) fn select_gauge_index(gauge: &str) -> usize {
    match gauge {
        "A-EASY" => 0,
        "EASY" => 1,
        "NORMAL" => 2,
        "HARD" => 3,
        "EX-HARD" => 4,
        "HAZARD" => 5,
        _ => 2,
    }
}

pub fn select_gauge_auto_shift_index(mode: &str) -> usize {
    match mode {
        "CONTINUE" => 1,
        "HARD TO GROOVE" => 2,
        "BEST CLEAR" => 3,
        "SELECT TO UNDER" => 4,
        _ => 0,
    }
}

pub fn select_bottom_shiftable_gauge_index(mode: &str) -> usize {
    match mode {
        "EASY" => 1,
        "NORMAL" => 2,
        _ => 0,
    }
}

/// beatoraja の既定 target list と、play skin の target graph (ref 41/77) が
/// 使う 11 段階の画像 index。選曲画面用の BMZ target 列挙順とは別物。
pub(crate) fn play_target_image_index(target: &str) -> usize {
    match target {
        "RANK_A" | "A" => 1,
        "RANK_AA-" => 3,
        "RANK_AA" | "AA" => 4,
        "RANK_AAA-" => 6,
        "RANK_AAA" | "AAA" => 7,
        "RANK_MAX-" => 9,
        "MAX" => 10,
        // BMZ 固有の動的 target は専用 sprite を持たないため、先頭へ
        // fallback する（従来の NONE と同じ扱い）。
        _ => 0,
    }
}

// The Select label table has extra ranks and IR targets absent from ref 41.
pub(super) fn kaleid_target_index(target: &str) -> i32 {
    match target {
        "NONE" | "None" | "OFF" | "" => 0,
        "RANK_A" | "A" => 3,
        "RANK_AA-" => 5,
        "RANK_AA" | "AA" => 6,
        "RANK_AAA-" => 8,
        "RANK_AAA" | "AAA" => 9,
        "RANK_MAX-" => 11,
        "MAX" => 12,
        "RANK_NEXT" => 13,
        "IR_TOP" => 15,
        "IR_NEXT" => 16,
        // Rival targets have no corresponding label.
        _ => -1,
    }
}

pub(super) fn select_bga_index(bga: &str) -> usize {
    match bga {
        "AUTO" => 1,
        "OFF" => 2,
        _ => 0,
    }
}

pub(super) fn select_assist_index(assist: &str) -> usize {
    match assist {
        "AUTOPLAY" | "AUTOPLAY BATTLE" => 1,
        _ => 0,
    }
}

pub(super) fn select_session_mode_index(assist: &str) -> usize {
    match assist {
        "PRACTICE" => 1,
        "AUTOPLAY" => 2,
        "AUTOPLAY BATTLE" => 3,
        "G-BATTLE" | "GHOST BATTLE" => 4,
        _ => 0,
    }
}

/// LR2 BATTLE value of the select settings: 0 OFF, 2 D-BATTLE, 3 SP-TO-DP, 4 G-BATTLE.
/// G-BATTLE wins over a DP battle, which wins over key conversion, as at play start.
/// LR2's two-player BATTLE (1) has no BMZ setting.
pub fn lr2_select_battle_index(snapshot: &SelectSnapshot) -> i32 {
    if select_session_mode_index(&snapshot.assist) == 4 {
        4
    } else if matches!(select_double_option_index(&snapshot.double_option), 2 | 3) {
        2
    } else if snapshot.key_mode_conversion == "SP TO DP" {
        3
    } else {
        0
    }
}

/// Display label of the select key filter. The snapshot keeps the internal value
/// ("ALL", "7K", ...) that is also stored in the profile.
pub fn select_mode_label(mode: &str) -> &str {
    match mode {
        "ALL" => "ALL KEYS",
        "4K" => "4KEYS",
        "5K" => "5KEYS",
        "6K" => "6KEYS",
        "7K" => "7KEYS",
        "8K" => "8KEYS",
        "9K" => "9KEYS",
        "10K" => "10KEYS",
        "14K" => "14KEYS",
        "24K" => "24KEYS",
        "48K" | "24K_DOUBLE" => "48KEYS",
        other => other,
    }
}

pub(super) fn select_mode_index(mode: &str) -> usize {
    match mode {
        "5K" => 1,
        "7K" => 2,
        "10K" => 3,
        "14K" => 4,
        "9K" => 5,
        "24K" => 6,
        "24K_DOUBLE" | "48K" => 7,
        _ => 0,
    }
}

/// BMZ `ref=19250`: beatoraja indices `0..=9` plus 4K/6K/8K at `10..=12`.
/// The published values are fixed; future modes must use new indices.
pub(super) fn select_mode_index_extended(mode: &str) -> usize {
    match mode {
        "4K" => 10,
        "6K" => 11,
        "8K" => 12,
        _ => select_mode_index(mode),
    }
}

pub(super) fn select_sort_index(sort: &str) -> usize {
    match sort {
        "ARTIST" => 1,
        "BPM" => 2,
        "LENGTH" => 3,
        "LEVEL" => 4,
        "CLEAR" => 5,
        "SCORE" => 6,
        "BPCOUNT" => 7,
        _ => 0,
    }
}

pub fn select_ln_mode_index(mode: &str) -> usize {
    match mode {
        "CN" | "AUTO(CN)" | "FORCE(CN)" => 1,
        "HCN" | "AUTO(HCN)" | "FORCE(HCN)" => 2,
        "HLN" | "FORCE(HLN)" => 3,
        _ => 0,
    }
}

pub fn select_judge_algorithm_index(algorithm: &str) -> usize {
    match algorithm {
        "Duration" | "DURATION" => 1,
        "Lowest" | "LOWEST" => 2,
        _ => 0,
    }
}

pub(super) fn select_scroll_progress(snapshot: &SelectSnapshot) -> f32 {
    if snapshot.chart_count <= 1 {
        return 0.0;
    }
    snapshot.selected_index.min(snapshot.chart_count - 1) as f32 / (snapshot.chart_count - 1) as f32
}
