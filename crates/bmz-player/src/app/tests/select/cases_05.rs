use super::*;
use crate::app::play_flow_replay::{cycle_replay_slot, normalize_replay_slot};

#[test]
fn random_select_index_can_reach_every_candidate_for_common_even_counts() {
    for len in [2, 4, 10, 100] {
        let reached = (0..len as u64)
            .map(|value| {
                crate::random_index::uniform_random_index(value, len)
                    .expect("small values are inside the unbiased range")
            })
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(reached.len(), len);
    }

    assert_eq!(crate::random_index::uniform_random_index(0, 0), None);
}

#[test]
fn moved_select_index_handles_empty_rows() {
    assert_eq!(moved_select_index(9, 0, SelectMove::Last), 0);
}

#[test]
fn select_scroll_duration_config_uses_beatoraja_bounds() {
    let mut config = AppConfig::default();
    config.select.scroll_duration_low_ms = 0;
    config.select.scroll_duration_high_ms = 0;
    assert_eq!(select_scroll_duration_low_ms(&config), 2);
    assert_eq!(select_scroll_duration_high_ms(&config), 1);

    config.select.scroll_duration_low_ms = 5_000;
    config.select.scroll_duration_high_ms = 5_000;
    assert_eq!(select_scroll_duration_low_ms(&config), 1000);
    assert_eq!(select_scroll_duration_high_ms(&config), 1000);
}

#[test]
fn select_move_scroll_rows_matches_row_movement() {
    assert_eq!(select_move_scroll_rows(SelectMove::Previous), -1);
    assert_eq!(select_move_scroll_rows(SelectMove::Next), 1);
    assert_eq!(select_move_scroll_rows(SelectMove::PagePrevious), -7);
    assert_eq!(select_move_scroll_rows(SelectMove::PageNext), 7);
    assert_eq!(select_move_scroll_rows(SelectMove::JumpPrevious), -5);
    assert_eq!(select_move_scroll_rows(SelectMove::JumpNext), 5);
    assert_eq!(select_move_scroll_rows(SelectMove::First), 0);
    assert_eq!(select_move_scroll_rows(SelectMove::Last), 0);
}

#[test]
fn clicked_rows_scroll_across_the_near_side_of_the_list() {
    assert_eq!(select_row_scroll_rows(0, 0, 0), 0);
    assert_eq!(select_row_scroll_rows(2, 3, 5), 1);
    assert_eq!(select_row_scroll_rows(2, 0, 5), -2);
    assert_eq!(select_row_scroll_rows(4, 0, 5), 1);
    assert_eq!(select_row_scroll_rows(0, 4, 5), -1);
    assert_eq!(select_row_scroll_rows(2, 2, 5), 0);
}

#[test]
fn select_skin_event_state_cycles_supported_mode_filters() {
    assert_eq!(SelectModeFilter::All.next(), SelectModeFilter::K7);
    assert_eq!(SelectModeFilter::All.previous(), SelectModeFilter::K48);
    assert_eq!(SelectDifficultyFilter::All.next(), SelectDifficultyFilter::Beginner);
    assert_eq!(SelectDifficultyFilter::All.previous(), SelectDifficultyFilter::Insane);
    assert_eq!(SelectSort::Title.next(), SelectSort::Artist);
    assert_eq!(SelectSort::Title.previous(), SelectSort::Bp);
    assert_eq!(
        crate::ln_policy::LnPolicySetting::AutoLn.next(),
        crate::ln_policy::LnPolicySetting::AutoCn
    );
    assert_eq!(
        crate::ln_policy::LnPolicySetting::AutoLn.previous(),
        crate::ln_policy::LnPolicySetting::ForceHcn
    );
    assert_eq!(crate::ln_policy::LnPolicySetting::ForceHcn.display_label(), "FORCE(HCN)");
    assert_eq!(
        cycle_gauge_option_with_direction(GaugeTypeConfig::Normal, 1),
        GaugeTypeConfig::Hard
    );
    assert_eq!(
        cycle_gauge_option_with_direction(GaugeTypeConfig::Normal, -1),
        GaugeTypeConfig::Easy
    );
    assert_eq!(
        cycle_arrange_option_with_direction(ArrangeOption::Normal, -1),
        ArrangeOption::MFRandom
    );
    assert_eq!(
        cycle_double_option_with_direction(DoubleOption::Off, -1),
        DoubleOption::BattleAutoScratch
    );
    assert_eq!(cycle_hs_fix_option_with_direction(HsFixOption::Off, 1), HsFixOption::StartBpm);
    assert_eq!(cycle_hs_fix_option_with_direction(HsFixOption::StartBpm, 1), HsFixOption::MaxBpm);
    assert_eq!(cycle_hs_fix_option_with_direction(HsFixOption::MaxBpm, 1), HsFixOption::MainBpm);
    assert_eq!(cycle_hs_fix_option_with_direction(HsFixOption::MainBpm, 1), HsFixOption::MinBpm);
    assert_eq!(cycle_hs_fix_option_with_direction(HsFixOption::Off, -1), HsFixOption::MinBpm);
    assert_eq!(cycle_bga_option_with_direction(BgaModeConfig::On, -1), BgaModeConfig::Off);
    assert_eq!(
        cycle_bga_expand_with_direction(BgaExpandConfig::KeepAspect, 1),
        BgaExpandConfig::Full
    );
    assert_eq!(
        cycle_gauge_auto_shift_option_with_direction(GaugeAutoShiftConfig::Off, -1),
        GaugeAutoShiftConfig::SelectToUnder
    );
    assert_eq!(
        cycle_judge_algorithm_with_direction(JudgeAlgorithmConfig::Combo, 1),
        JudgeAlgorithmConfig::Duration
    );
    assert_eq!(
        cycle_judge_algorithm_with_direction(JudgeAlgorithmConfig::Combo, -1),
        JudgeAlgorithmConfig::Lowest
    );
}

#[test]
fn replay_slot_cycle_skips_empty_slots_and_wraps() {
    let slots = [true, false, true, false];

    assert_eq!(cycle_replay_slot(slots, None, 1), Some(0));
    assert_eq!(cycle_replay_slot(slots, Some(0), 1), Some(2));
    assert_eq!(cycle_replay_slot(slots, Some(2), 1), Some(0));
    assert_eq!(cycle_replay_slot(slots, Some(0), -1), Some(2));
    assert_eq!(cycle_replay_slot([false; 4], None, 1), None);
}

#[test]
fn replay_slot_normalization_keeps_available_selection_or_uses_first() {
    let slots = [false, true, false, true];

    assert_eq!(normalize_replay_slot(slots, Some(3)), Some(3));
    assert_eq!(normalize_replay_slot(slots, Some(0)), Some(1));
    assert_eq!(normalize_replay_slot(slots, None), Some(1));
}

#[test]
fn select_ir_context_separates_source_resolved_score_keys() {
    let auto_ln = select_ir_cache_context(
        crate::ln_policy::LnPolicySetting::AutoLn,
        crate::ln_policy::LnScorePolicy::AutoLn,
        crate::select_options::DoubleOptionScoreBucket::Off,
        bmz_gameplay::rule::RuleMode::Beatoraja,
    );
    let auto_cn = select_ir_cache_context(
        crate::ln_policy::LnPolicySetting::AutoLn,
        crate::ln_policy::LnScorePolicy::AutoCn,
        crate::select_options::DoubleOptionScoreBucket::Off,
        bmz_gameplay::rule::RuleMode::Beatoraja,
    );

    assert_ne!(auto_ln, auto_cn);
}

const FILTER_RULES: crate::config::profile_config::ScoreModes =
    crate::config::profile_config::ScoreModes::Single(bmz_gameplay::rule::RuleMode::Beatoraja);

#[test]
fn dsc_uses_the_nine_key_filter_only_for_lr2() {
    let mut row = select_chart_row(1);
    let chart = row.chart.as_mut().unwrap();
    chart.mode = "10K".into();
    chart.lr2_dsc = true;
    let items = vec![SelectItem::Chart(row)];
    let lr2 = crate::config::profile_config::ScoreModes::Single(bmz_gameplay::rule::RuleMode::Lr2);
    for (rules, key) in [(FILTER_RULES, SelectModeFilter::K10), (lr2, SelectModeFilter::K9)] {
        for filter in [SelectModeFilter::K9, SelectModeFilter::K10] {
            let mut list = items.clone();
            apply_select_mode_filter(&mut list, filter, rules);
            assert_eq!(!list.is_empty(), key == filter);
        }
    }
}

#[test]
fn select_mode_filter_keeps_matching_chart_rows() {
    let mut k7 = select_chart_row(1);
    k7.chart.as_mut().unwrap().mode = "7K".to_string();
    let mut k14 = select_chart_row(2);
    k14.chart.as_mut().unwrap().mode = "14K".to_string();
    let mut items = vec![
        SelectItem::Folder {
            path: "folder".to_string(),
            name: "folder".to_string(),
            kind: SelectRowKind::Folder,
            summary: None,
        },
        SelectItem::Chart(k7),
        SelectItem::Chart(k14),
    ];

    apply_select_mode_filter(&mut items, SelectModeFilter::K14, FILTER_RULES);

    assert_eq!(items.len(), 2);
    assert!(matches!(items[0], SelectItem::Folder { .. }));
    assert_eq!(items[1].display_name(), "Title 2");
}

#[test]
fn resolve_mode_filter_keeps_mode_with_matching_charts() {
    let items = vec![chart_row_with_mode(1, "7K"), chart_row_with_mode(2, "5K")];
    // 7K のチャートがあるので据え置く。
    assert_eq!(
        resolve_non_empty_mode_filter(&items, SelectModeFilter::K7, FILTER_RULES),
        SelectModeFilter::K7
    );
}

#[test]
fn resolve_mode_filter_advances_when_all_charts_mismatch() {
    // 5K しか無いフォルダで 7K フィルターを掛けると全消えになるため、
    // beatoraja 同様に前方向 (K7 -> K14 -> K9 -> K5) へ送って K5 で止まる。
    let items = vec![chart_row_with_mode(1, "5K"), chart_row_with_mode(2, "5K")];
    assert_eq!(
        resolve_non_empty_mode_filter(&items, SelectModeFilter::K7, FILTER_RULES),
        SelectModeFilter::K5
    );
}

#[test]
fn resolve_mode_filter_does_not_advance_when_folder_remains() {
    // フォルダ行が残るなら全消えにはならないので据え置く（beatoraja 準拠）。
    let items = vec![
        SelectItem::Folder {
            path: "folder".to_string(),
            name: "folder".to_string(),
            kind: SelectRowKind::Folder,
            summary: None,
        },
        chart_row_with_mode(1, "5K"),
    ];
    assert_eq!(
        resolve_non_empty_mode_filter(&items, SelectModeFilter::K7, FILTER_RULES),
        SelectModeFilter::K7
    );
}

#[test]
fn resolve_mode_filter_keeps_all_filter() {
    let items = vec![chart_row_with_mode(1, "5K")];
    assert_eq!(
        resolve_non_empty_mode_filter(&items, SelectModeFilter::All, FILTER_RULES),
        SelectModeFilter::All
    );
}

#[test]
fn select_mode_filter_keeps_unknown_missing_charts_in_every_mode() {
    let items = vec![SelectItem::Chart(missing_select_chart_row("14K in the title"))];
    for filter in SelectModeFilter::ORDER {
        assert_eq!(resolve_non_empty_mode_filter(&items, filter, FILTER_RULES), filter);
        let mut filtered = items.clone();
        apply_select_mode_filter(&mut filtered, filter, FILTER_RULES);
        assert_eq!(filtered, items);
    }
    assert_eq!(
        resolve_non_empty_mode_filter(&[], SelectModeFilter::K7, FILTER_RULES),
        SelectModeFilter::K7
    );
}

#[test]
fn select_mode_filter_advances_for_known_missing_charts() {
    for (table_mode, expected) in [
        ("7K", SelectModeFilter::K7),
        ("14K", SelectModeFilter::K14),
        ("24K", SelectModeFilter::K24),
        ("48K", SelectModeFilter::K48),
    ] {
        let mut row = missing_select_chart_row("Missing");
        row.table_mode = Some(table_mode.into());
        let mut items = vec![SelectItem::Chart(row)];
        assert_eq!(
            resolve_non_empty_mode_filter(&items, SelectModeFilter::K7, FILTER_RULES),
            expected
        );
        let mut filtered = items.clone();
        apply_select_mode_filter(&mut filtered, expected, FILTER_RULES);
        assert_eq!(filtered, items);
        apply_select_mode_filter(&mut items, SelectModeFilter::K7, FILTER_RULES);
        assert_eq!(items.len(), usize::from(table_mode == "7K"));
    }
}

#[test]
fn select_mode_filter_roundtrips_through_str() {
    for mode in SelectModeFilter::ORDER {
        assert_eq!(SelectModeFilter::from_str_or_default(mode.as_str()), mode);
    }
    assert_eq!(SelectModeFilter::from_str_or_default("24K"), SelectModeFilter::K24);
    assert_eq!(SelectModeFilter::from_str_or_default("24K_DOUBLE"), SelectModeFilter::K48);
    assert_eq!(SelectModeFilter::from_str_or_default("unknown"), SelectModeFilter::All);
}

#[test]
fn select_extended_mode_filters_cycle_filter_and_restore() {
    let order = ["ALL", "7K", "14K", "9K", "5K", "10K", "4K", "6K", "8K", "24K", "48K"];
    for (index, name) in order.iter().enumerate() {
        let filter = SelectModeFilter::from_str_or_default(name);
        assert_eq!(filter.next().as_str(), order[(index + 1) % order.len()]);
        assert_eq!(filter.previous().as_str(), order[(index + order.len() - 1) % order.len()]);
    }
    for (name, expected_mode) in [
        ("4K", KeyMode::K4),
        ("6K", KeyMode::K6),
        ("8K", KeyMode::K8),
        ("24K", KeyMode::K24),
        ("48K", KeyMode::K48),
    ] {
        let config = crate::config::profile_config::SelectStateConfig {
            mode_filter: name.to_string(),
            ..Default::default()
        };
        let restored: crate::config::profile_config::SelectStateConfig =
            toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        let filter = SelectModeFilter::from_str_or_default(&restored.mode_filter);
        assert_eq!(filter.key_mode(), Some(expected_mode));
        let mut items = vec![
            chart_row_with_mode(1, "4K"),
            chart_row_with_mode(2, "6K"),
            chart_row_with_mode(3, "8K"),
            chart_row_with_mode(4, "7K"),
            chart_row_with_mode(5, "24K"),
            chart_row_with_mode(6, "48K"),
        ];
        assert_eq!(resolve_non_empty_mode_filter(&items, filter, FILTER_RULES), filter);
        apply_select_mode_filter(&mut items, filter, FILTER_RULES);
        assert_eq!(items.len(), 1);
        assert!(
            matches!(&items[0], SelectItem::Chart(row) if row.chart.as_ref().unwrap().mode == name)
        );
        assert_eq!(
            resolve_non_empty_mode_filter(&items, SelectModeFilter::K10, FILTER_RULES),
            filter
        );
    }
    assert_eq!(
        resolve_non_empty_mode_filter(
            &[chart_row_with_mode(1, "7K")],
            SelectModeFilter::K4,
            FILTER_RULES
        ),
        SelectModeFilter::All
    );
}

#[test]
fn select_difficulty_filter_roundtrips_through_str() {
    for filter in SelectDifficultyFilter::ORDER {
        assert_eq!(SelectDifficultyFilter::from_str_or_default(filter.as_str()), filter);
    }
    assert_eq!(SelectDifficultyFilter::from_str_or_default("unknown"), SelectDifficultyFilter::All);
}

#[test]
fn select_difficulty_filter_keeps_matching_charts_per_song_folder() {
    let mut beginner = select_chart_row(1);
    beginner.chart.as_mut().unwrap().folder_path = "song-a".to_string();
    beginner.chart.as_mut().unwrap().difficulty_name = "BEGINNER".to_string();
    let mut normal = select_chart_row(2);
    normal.chart.as_mut().unwrap().folder_path = "song-a".to_string();
    normal.chart.as_mut().unwrap().difficulty_name = "NORMAL".to_string();
    let mut hyper = select_chart_row(3);
    hyper.chart.as_mut().unwrap().folder_path = "song-b".to_string();
    hyper.chart.as_mut().unwrap().difficulty_name = "HYPER".to_string();
    let mut another = select_chart_row(4);
    another.chart.as_mut().unwrap().folder_path = "song-b".to_string();
    another.chart.as_mut().unwrap().difficulty_name = "ANOTHER".to_string();
    let mut items = vec![
        SelectItem::Chart(beginner),
        SelectItem::Chart(normal),
        SelectItem::Chart(hyper),
        SelectItem::Chart(another),
    ];

    apply_select_difficulty_filter(&mut items, SelectDifficultyFilter::Normal);

    assert_eq!(
        items.iter().map(SelectItem::display_name).collect::<Vec<_>>(),
        ["Title 2", "Title 4"]
    );
}

#[test]
fn select_difficulty_filter_keeps_unknown_when_it_is_only_chart() {
    let mut unknown = select_chart_row(1);
    unknown.chart.as_mut().unwrap().folder_path = "song-a".to_string();
    unknown.chart.as_mut().unwrap().difficulty_name.clear();
    let mut items = vec![SelectItem::Chart(unknown)];

    apply_select_difficulty_filter(&mut items, SelectDifficultyFilter::Insane);

    assert_eq!(items.len(), 1);
}

#[test]
fn select_sort_roundtrips_through_str() {
    for sort in SelectSort::ORDER {
        assert_eq!(SelectSort::from_str_or_default(sort.as_str()), sort);
    }
    assert_eq!(SelectSort::from_str_or_default("unknown"), SelectSort::Title);
}

#[test]
fn select_sort_orders_chart_rows_without_moving_folders() {
    let mut slow = select_chart_row(1);
    slow.chart.as_mut().unwrap().title = "Slow".to_string();
    slow.chart.as_mut().unwrap().initial_bpm = 200.0;
    slow.chart_analysis.as_mut().unwrap().main_bpm = 100.0;
    let mut fast = select_chart_row(2);
    fast.chart.as_mut().unwrap().title = "Fast".to_string();
    fast.chart.as_mut().unwrap().initial_bpm = 100.0;
    fast.chart_analysis.as_mut().unwrap().main_bpm = 200.0;
    let mut items = vec![
        SelectItem::Folder {
            path: "folder".to_string(),
            name: "folder".to_string(),
            kind: SelectRowKind::Folder,
            summary: None,
        },
        SelectItem::Chart(fast),
        SelectItem::Chart(slow),
    ];

    apply_select_sort(&mut items, SelectSort::Bpm);

    assert!(matches!(items[0], SelectItem::Folder { .. }));
    assert_eq!(items[1].display_name(), "Slow");
    assert_eq!(items[2].display_name(), "Fast");
}

#[test]
fn select_bpm_sort_uses_initial_bpm_for_charts_without_analysis() {
    let mut analyzed = select_chart_row(1);
    analyzed.chart.as_mut().unwrap().title = "Analyzed".to_string();
    analyzed.chart.as_mut().unwrap().initial_bpm = 100.0;
    analyzed.chart_analysis.as_mut().unwrap().main_bpm = 200.0;
    let mut unanalyzed = select_chart_row(2);
    unanalyzed.chart.as_mut().unwrap().title = "Unanalyzed".to_string();
    unanalyzed.chart.as_mut().unwrap().initial_bpm = 150.0;
    unanalyzed.chart_analysis = None;
    let mut items = vec![SelectItem::Chart(analyzed), SelectItem::Chart(unanalyzed)];

    apply_select_sort(&mut items, SelectSort::Bpm);

    assert_eq!(items[0].display_name(), "Unanalyzed");
    assert_eq!(items[1].display_name(), "Analyzed");
}

fn missing_select_chart_row(title: &str) -> SelectChartRow {
    let mut row = select_chart_row(1);
    row.chart = None;
    row.chart_analysis = None;
    row.fallback_title = title.to_string();
    row
}

#[test]
fn select_sorts_place_missing_charts_last() {
    for sort in SelectSort::ORDER {
        let mut owned = select_chart_row(2);
        owned.chart.as_mut().unwrap().title = "Owned".to_string();
        let mut items =
            vec![SelectItem::Chart(missing_select_chart_row("Missing")), SelectItem::Chart(owned)];

        apply_select_sort(&mut items, sort);

        assert_eq!(items[0].display_name(), "Owned", "{sort:?}");
        assert_eq!(items[1].display_name(), "Missing", "{sort:?}");
    }
}

fn scored_select_chart_row(
    index: usize,
    title: &str,
    total_notes: u32,
    ex_score: u32,
) -> SelectChartRow {
    let mut row = select_chart_row(index);
    let chart = row.chart.as_mut().unwrap();
    chart.title = title.to_string();
    chart.total_notes = total_notes;
    row.best_score = Some(best_score_with_replay(ex_score, ""));
    row
}

#[test]
fn select_score_sort_uses_ex_score_rate() {
    let mut items = vec![
        SelectItem::Chart(scored_select_chart_row(1, "High Rate", 100, 180)),
        SelectItem::Chart(scored_select_chart_row(2, "Low Rate", 1000, 1000)),
    ];

    apply_select_sort(&mut items, SelectSort::Score);

    assert_eq!(items[0].display_name(), "Low Rate");
    assert_eq!(items[1].display_name(), "High Rate");
}

#[test]
fn select_score_sort_counts_notes_with_the_score_ln_policy() {
    let mut force_ln = scored_select_chart_row(1, "Force LN", 100, 100);
    force_ln.chart.as_mut().unwrap().ln_counts.undefined_ln_pairs = 100;
    let mut force_cn = scored_select_chart_row(2, "Force CN", 100, 150);
    force_cn.chart.as_mut().unwrap().ln_counts.undefined_ln_pairs = 100;
    force_cn.best_score.as_mut().unwrap().ln_policy = crate::ln_policy::LnScorePolicy::ForceCn;
    let mut items = vec![SelectItem::Chart(force_ln), SelectItem::Chart(force_cn)];

    apply_select_sort(&mut items, SelectSort::Score);

    assert_eq!(items[0].display_name(), "Force CN");
    assert_eq!(items[1].display_name(), "Force LN");
}

#[test]
fn select_score_sorts_keep_unplayed_first_and_missing_last() {
    for sort in [SelectSort::Clear, SelectSort::Score] {
        let played = scored_select_chart_row(1, "Played", 100, 10);
        let mut unplayed = select_chart_row(2);
        unplayed.chart.as_mut().unwrap().title = "Unplayed".to_string();
        let mut missing = missing_select_chart_row("Missing");
        missing.best_score = Some(best_score_with_replay(1000, ""));
        let mut items = vec![
            SelectItem::Chart(missing),
            SelectItem::Chart(played),
            SelectItem::Chart(unplayed),
        ];

        apply_select_sort(&mut items, sort);

        assert_eq!(items[0].display_name(), "Unplayed", "{sort:?}");
        assert_eq!(items[1].display_name(), "Played", "{sort:?}");
        assert_eq!(items[2].display_name(), "Missing", "{sort:?}");
    }
}

#[test]
fn select_bp_sort_places_scored_missing_charts_after_unplayed_charts() {
    let played = scored_select_chart_row(1, "Played", 100, 10);
    let mut unplayed = select_chart_row(2);
    unplayed.chart.as_mut().unwrap().title = "Unplayed".to_string();
    let mut missing = missing_select_chart_row("Missing");
    missing.best_score = Some(best_score_with_replay(1000, ""));
    let mut items =
        vec![SelectItem::Chart(missing), SelectItem::Chart(unplayed), SelectItem::Chart(played)];

    apply_select_sort(&mut items, SelectSort::Bp);

    assert_eq!(items[0].display_name(), "Played");
    assert_eq!(items[1].display_name(), "Unplayed");
    assert_eq!(items[2].display_name(), "Missing");
}

#[test]
fn restored_select_index_keeps_chart_when_clear_sort_moves_after_score_update() {
    let mut played = select_chart_row(1);
    played.chart.as_mut().unwrap().title = "Played".to_string();
    let mut other = select_chart_row(2);
    other.chart.as_mut().unwrap().title = "Other".to_string();
    let old_items = [SelectItem::Chart(played.clone()), SelectItem::Chart(other.clone())];
    let selected_key = select_item_key(&old_items[0]);

    played.best_score = Some(BestScoreSummary {
        clear_type: "Hard".to_string(),
        ..best_score_with_replay(100, "played.json")
    });
    let mut new_items = vec![SelectItem::Chart(played), SelectItem::Chart(other)];
    apply_select_sort(&mut new_items, SelectSort::Clear);

    assert_eq!(restored_select_index(&new_items, Some(&selected_key), 0), 1);
    assert_eq!(new_items[1].display_name(), "Played");
}

#[test]
fn select_item_key_uses_typed_settings_identity() {
    let config = SelectItem::Config(crate::screens::settings_model::ConfigSelectRow {
        entry_id: SettingsEntryId::MasterVolume,
    });
    assert_eq!(select_item_key(&config), SelectItemKey::Config(SettingsEntryId::MasterVolume));

    let app_config = SelectItem::AppConfig(crate::screens::settings_model::AppConfigSelectRow {
        entry_id: AppSettingsEntryId::VideoVsyncMode,
    });
    assert_eq!(
        select_item_key(&app_config),
        SelectItemKey::AppConfig(AppSettingsEntryId::VideoVsyncMode)
    );

    let binding = SelectItem::KeyBinding(crate::screens::settings_model::KeyBindingSelectRow {
        key_mode: KeyMode::K7,
        target: KeyBindingTarget::Action {
            action: InputActionConfig::E1,
            slot: KeyBindingSlot::KeyboardPrimary,
        },
    });
    assert_eq!(
        select_item_key(&binding),
        SelectItemKey::KeyBinding {
            key_mode: KeyMode::K7,
            target: KeyBindingTarget::Action {
                action: InputActionConfig::E1,
                slot: KeyBindingSlot::KeyboardPrimary,
            },
        }
    );
}

#[test]
fn restored_select_index_bridges_missing_hashes_without_merging_local_copies() {
    for sha256 in [true, false] {
        let row = select_chart_row(7);
        let mut missing = row.clone();
        missing.download_metadata.md5 = hash_to_hex(&row.chart.as_ref().unwrap().md5);
        missing.entry_sha256 = sha256.then_some(row.chart.as_ref().unwrap().sha256);
        missing.chart = None;
        let key = select_item_key(&SelectItem::Chart(missing));
        let mut other = select_chart_row(8);
        other.chart.as_mut().unwrap().sha256 = [99; 32];
        other.chart.as_mut().unwrap().md5 = [99; 16];
        let items = [SelectItem::Chart(other), SelectItem::Chart(row.clone())];
        assert_eq!(restored_select_index(&items, Some(&key), 0), 1);
        let mut duplicate = row.clone();
        duplicate.chart.as_mut().unwrap().chart_id = 123;
        let local_key = select_item_key(&SelectItem::Chart(row.clone()));
        assert_eq!(
            restored_select_index(
                &[SelectItem::Chart(duplicate), SelectItem::Chart(row)],
                Some(&local_key),
                0
            ),
            1
        );
    }
}

#[test]
fn download_selection_respects_generation_folder_filters_and_file_identity() {
    let row = select_chart_row(7);
    let selection = DownloadSelection {
        task_id: 1,
        selected_index: 0,
        request_id: 1,
        identity: crate::song_download::ChartDownloadIdentity {
            sha256: Some(row.chart.as_ref().unwrap().sha256),
            md5: None,
        },
        folder_stack: vec!["table".into()],
        selected_key: None,
        generation: 10,
    };
    let items = [SelectItem::Chart(row)];
    assert_eq!(download_selection_index(&selection, &["table".into()], 10, &items), Some(0));
    assert_eq!(download_selection_index(&selection, &["other".into()], 10, &items), None);
    assert_eq!(download_selection_index(&selection, &["table".into()], 11, &items), None);
    assert_eq!(download_selection_index(&selection, &["table".into()], 10, &[]), None);
    let mut same_title = select_chart_row(7);
    same_title.chart.as_mut().unwrap().sha256 = [99; 32];
    assert_eq!(
        download_selection_index(
            &selection,
            &["table".into()],
            10,
            &[SelectItem::Chart(same_title)]
        ),
        None
    );
}

#[test]
fn downloaded_chart_is_restored_after_clear_sort_changes_its_position() {
    let mut local = select_chart_row(1);
    local.chart.as_mut().unwrap().md5 = [1; 16];
    let mut missing = local.clone();
    missing.chart = None;
    missing.entry_sha256 = Some([1; 32]);
    missing.download_metadata.md5 = hash_to_hex(&[1; 16]);
    let before = [SelectItem::Chart(missing)];
    let key = select_item_key(&before[0]);
    let mut played = select_chart_row(2);
    played.best_score = Some(BestScoreSummary {
        clear_type: "Hard".into(),
        ..best_score_with_replay(100, "played.json")
    });
    local.best_score = Some(BestScoreSummary {
        clear_type: "ExHard".into(),
        ..best_score_with_replay(200, "local.json")
    });
    let mut after = vec![SelectItem::Chart(local), SelectItem::Chart(played)];
    apply_select_sort(&mut after, SelectSort::Clear);
    assert_eq!(restored_select_index(&after, Some(&key), 0), 1);
    let selection = DownloadSelection {
        task_id: 1,
        selected_index: 0,
        request_id: 1,
        identity: crate::song_download::ChartDownloadIdentity {
            sha256: Some([1; 32]),
            md5: Some([1; 16]),
        },
        folder_stack: vec!["table".into()],
        selected_key: Some(key),
        generation: 1,
    };
    assert_eq!(download_selection_index(&selection, &["table".into()], 1, &after), Some(1));
    assert_eq!(download_selection_index(&selection, &["table".into()], 2, &after), None);
    assert_eq!(download_selection_index(&selection, &["other table".into()], 1, &after), None);
    assert_eq!(download_selection_index(&selection, &["table".into()], 1, &before), None);
}

#[test]
fn download_restoration_keeps_the_nearest_duplicate_hash_reference() {
    let row = select_chart_row(7);
    let mut duplicate = row.clone();
    duplicate.chart.as_mut().unwrap().chart_id = 99;
    let selection = DownloadSelection {
        task_id: 1,
        request_id: 1,
        selected_index: 1,
        identity: crate::song_download::ChartDownloadIdentity { sha256: Some([7; 32]), md5: None },
        folder_stack: vec!["table".into()],
        selected_key: Some(SelectItemKey::ChartSha256([7; 32])),
        generation: 1,
    };
    assert_eq!(
        download_selection_index(
            &selection,
            &["table".into()],
            1,
            &[SelectItem::Chart(row), SelectItem::Chart(duplicate)]
        ),
        Some(1)
    );
}

#[test]
fn acquisition_metadata_keeps_hashes_known_only_by_the_select_row() {
    let mut row = select_chart_row(7);
    row.chart = None;
    row.entry_sha256 = Some([7; 32]);
    row.download_metadata.sha256.clear();
    let metadata = row.acquisition_metadata();
    assert_eq!(metadata.sha256, hash_to_hex(&[7; 32]));
    let config = crate::config::app_config::ChartDownloadsConfig {
        http_enabled: true,
        http_api_url: "https://fixture.invalid/{sha256}".into(),
        ..Default::default()
    };
    assert!(matches!(
        choose_missing_chart_action(&config, &metadata),
        MissingChartAction::Http { .. }
    ));
}

#[test]
fn select_skin_key_config_preserves_folder_history_for_return() {
    let original_folders = vec!["songs".to_string(), "songs/genre".to_string()];
    let original_indices = vec![3, 5];
    let mut folders = original_folders.clone();
    let mut indices = original_indices.clone();

    assert!(crate::app::select_flow_navigation::push_key_config_folder_history(
        &mut folders,
        &mut indices,
        7,
    ));
    assert_eq!(folders.last().map(String::as_str), Some(CONFIG_KEYS_PATH));
    assert_eq!(indices.last(), Some(&7));

    folders.pop();
    let restored = indices.pop();
    assert_eq!(folders, original_folders);
    assert_eq!(indices, original_indices);
    assert_eq!(restored, Some(7));
}

#[test]
fn select_skin_key_config_does_not_duplicate_current_key_config_folder() {
    let mut folders = vec!["songs".to_string(), CONFIG_KEYS_PATH.to_string()];
    let mut indices = vec![3, 5];

    assert!(!crate::app::select_flow_navigation::push_key_config_folder_history(
        &mut folders,
        &mut indices,
        7,
    ));
    assert_eq!(folders, ["songs", CONFIG_KEYS_PATH]);
    assert_eq!(indices, [3, 5]);
}

#[test]
fn same_folder_does_not_reopen_inside_a_same_folder_view() {
    use crate::app::select_flow_navigation::same_folder_target;
    let mut row = select_chart_row(1);
    row.chart.as_mut().unwrap().folder_path = "songs/a".into();
    let chart = SelectItem::Chart(row);
    let opened = same_folder_path("songs/a");

    assert_eq!(
        same_folder_target(Some(&chart), &["table".into()]),
        Some((opened.clone(), "songs/a".into()))
    );
    // Issue #40: pressing SAME FOLDER again must not stack the same view.
    assert_eq!(same_folder_target(Some(&chart), &["table".into(), opened.clone()]), None);
    // A course's stage list is not a same-folder view, so its charts still open one.
    assert_eq!(
        same_folder_target(Some(&chart), &[course_contents_path(3)]),
        Some((opened, "songs/a".into()))
    );
    let course = SelectItem::Course(select_course_row(3, 4));
    assert_eq!(
        same_folder_target(Some(&course), &[]),
        Some((course_contents_path(3), "Course 3/4".into()))
    );
    let mut missing = select_chart_row(2);
    missing.chart = None;
    assert_eq!(same_folder_target(Some(&SelectItem::Chart(missing)), &[]), None);
    assert_eq!(same_folder_target(None, &[]), None);
}

#[test]
fn select_explorer_file_resolves_registered_copy_and_missing_files() {
    use crate::app::select_flow_navigation::select_explorer_file_path;
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (boot, path, copy) = crate::app::tests::boot_chart::registered_charts(&data);
    let id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let chart = boot.library_db.list_charts_by_ids(&[id]).unwrap().remove(0);
    assert_eq!(select_explorer_file_path(&boot.library_db, &chart).unwrap(), Some(path.clone()));
    std::fs::remove_file(&path).unwrap();
    assert_eq!(select_explorer_file_path(&boot.library_db, &chart).unwrap(), Some(copy.clone()));
    std::fs::remove_file(&copy).unwrap();
    assert_eq!(select_explorer_file_path(&boot.library_db, &chart).unwrap(), None);
}

#[test]
fn select_skin_explorer_target_accepts_chart_and_real_folder_only() {
    let mut row = select_chart_row(1);
    row.chart.as_mut().unwrap().folder_path = "songs/genre/song".to_string();
    let chart = SelectItem::Chart(row);
    let folder = SelectItem::Folder {
        path: "songs/genre".to_string(),
        name: "genre".to_string(),
        kind: SelectRowKind::Folder,
        summary: None,
    };
    let virtual_folder = SelectItem::Folder {
        path: "table://example".to_string(),
        name: "table".to_string(),
        kind: SelectRowKind::TableFolder,
        summary: None,
    };

    assert_eq!(
        crate::app::select_flow_navigation::select_explorer_path(&chart),
        Some(std::path::PathBuf::from("songs/genre/song"))
    );
    assert_eq!(
        crate::app::select_flow_navigation::select_explorer_path(&folder),
        Some(std::path::PathBuf::from("songs/genre"))
    );
    assert_eq!(crate::app::select_flow_navigation::select_explorer_path(&virtual_folder), None);
}

#[test]
fn directory_string_names_each_open_folder_like_beatoraja() {
    use crate::app::select_flow_snapshot::{FolderNameSources, folder_directory};
    use crate::screens::select_model::{
        COURSE_ROOT_PATH, SEARCH_PATH_PREFIX, TABLE_LEVEL_SEPARATOR, TABLE_ROOT_PATH,
        VirtualFolderCatalog, search_folder_name,
    };
    let text = Localizer::new(crate::i18n::AppLocale::Ja);
    let catalog = VirtualFolderCatalog::load(Path::new("missing-profile")).unwrap();
    let table = |source_url: &str| {
        assert_eq!(source_url, "https://example.com/stella");
        TableBreadcrumb { name: "Stella".into(), symbol: "st".into() }
    };
    let sources = FolderNameSources { text, virtual_folders: Some(&catalog), table: &table };
    let directory = |stack: &[String]| folder_directory(stack, &[], &sources);

    assert_eq!(directory(&[]), "");
    assert_eq!(
        folder_directory(
            &[COURSE_ROOT_PATH.into(), course_contents_path(3)],
            &[None, Some("Dan 3".into())],
            &sources
        ),
        "COURSE > Dan 3 > "
    );
    let stella = format!("{TABLE_ROOT_PATH}https://example.com/stella");
    assert_eq!(
        directory(&[stella.clone(), format!("{stella}{TABLE_LEVEL_SEPARATOR}0")]),
        "Stella > st0 > "
    );
    assert_eq!(
        directory(&["bmz-filter:clear-type".into(), "bmz-filter:clear-type/full-combo".into()]),
        "CLEAR TYPE > FULL COMBO > "
    );
    assert_eq!(
        folder_directory(
            &["C:/songs".into(), "C:/songs/set.7z!".into(), same_folder_path("songs/a")],
            &[None, Some("set".into()), Some("Song [ANOTHER]".into())],
            &sources
        ),
        "songs > set > Song [ANOTHER] > "
    );
    let same = same_folder_path("songs/a");
    let stack = [same.clone(), format!("{SEARCH_PATH_PREFIX}song"), same];
    let titles = [Some("Song [NORMAL]".into()), None, Some("Song [ANOTHER]".into())];
    assert_eq!(
        folder_directory(&stack, &titles, &sources),
        format!("Song [NORMAL] > {} > Song [ANOTHER] > ", search_folder_name("song", text))
    );
    assert_eq!(folder_directory(&stack[..1], &titles[..1], &sources), "Song [NORMAL] > ");
    // Without the entered bar's title, a same-folder view falls back to the folder name.
    assert_eq!(directory(&[same_folder_path("songs/b")]), "b > ");
    assert_eq!(
        directory(&[format!("{SEARCH_PATH_PREFIX}angel")]),
        format!("{} > ", search_folder_name("angel", text))
    );
}

#[test]
fn settings_folder_names_match_their_bars_in_every_locale() {
    use crate::screens::settings_model::{
        CONFIG_ROOT_PATH, load_settings_items_for_locale, settings_folder_name_for_locale,
        settings_root_item_for_locale,
    };
    for locale in [crate::i18n::AppLocale::Ja, crate::i18n::AppLocale::En] {
        let mut pending = vec![settings_root_item_for_locale(locale)];
        let mut checked = 0;
        while let Some(SelectItem::Folder { path, name, .. }) = pending.pop() {
            assert_eq!(settings_folder_name_for_locale(&path, locale), name, "{path}");
            checked += 1;
            assert!(checked < 100, "settings folders should not loop");
            pending.extend(load_settings_items_for_locale(&path, locale).into_iter().filter(
                |item| matches!(item, SelectItem::Folder { path, .. } if path.starts_with(CONFIG_ROOT_PATH)),
            ));
        }
        assert!(checked > 10, "{locale:?}: only {checked} settings folders");
    }
}

#[test]
fn entered_folder_title_uses_the_bar_beatoraja_enters() {
    use crate::app::select_flow_navigation::entered_folder_title;
    let mut row = select_chart_row(7);
    row.chart.as_mut().unwrap().folder_path = "songs/a".into();
    row.chart.as_mut().unwrap().subtitle = "[ANOTHER]".into();
    let path = same_folder_path(&row.chart.as_ref().unwrap().folder_path);
    assert_eq!(
        entered_folder_title(&SelectItem::Chart(row), &path).as_deref(),
        Some("Title 7 [ANOTHER]")
    );
    let course = SelectItem::Course(select_course_row(3, 4));
    assert_eq!(
        entered_folder_title(&course, &course_contents_path(3)).as_deref(),
        Some("Course 3/4")
    );
    let folder = SelectItem::Folder {
        path: "C:/songs/pack".into(),
        name: "pack".into(),
        kind: SelectRowKind::Folder,
        summary: None,
    };
    assert_eq!(entered_folder_title(&folder, "C:/songs/pack").as_deref(), Some("pack"));
    assert_eq!(entered_folder_title(&folder, "C:/songs/other"), None);
}
