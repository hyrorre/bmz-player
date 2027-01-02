use bmz_chart::model::LongNoteMode;
use bmz_core::lane::Lane;
use bmz_core::time::TimeUs;

use crate::scene::{
    AppSceneSnapshot, PlayerStatsSnapshot, ResultSnapshot, SelectRowSnapshot, SelectSnapshot,
};
use crate::snapshot::{
    DisplayJudgeCounts, DisplayJudgement, FastSlowJudgeCounts, LongBodyState, NoteVisualKind,
    OverlaySnapshot, RenderSnapshot, VisibleBarLine, VisibleLongNote, VisibleNote,
};

pub fn sample_select_scene() -> AppSceneSnapshot {
    let rows = (0..7)
        .map(|index| SelectRowSnapshot {
            index,
            title: format!("Sample BMS {}", index + 1),
            artist: "bmz".to_string(),
            difficulty_name: "NORMAL".to_string(),
            play_level: (index + 1).to_string(),
            table_level: String::new(),
            total_notes: 1200 + index * 10,
            initial_bpm: 128.0,
            min_bpm: 128.0,
            max_bpm: 160.0,
            length_ms: 90_000 + i64::from(index) * 1_000,
            clear_type: if index == 0 { "Normal".to_string() } else { String::new() },
            ex_score: (index == 0).then_some(1888),
            max_combo: (index == 0).then_some(777),
            gauge_value: (index == 0).then_some(80.0),
            replay_slots: [index == 0, false, false, false],
            is_folder: false,
            kind: Default::default(),
            ..SelectRowSnapshot::default()
        })
        .collect();

    AppSceneSnapshot::Select(SelectSnapshot {
        local_battle: None,
        screen_size: [0, 0],
        difficulty_tables: Default::default(),
        time: TimeUs(12_345_000),
        player_name: "Sample Player".to_string(),
        current_fps: 60,
        operating_time_ms: 12_345,
        skin_input: Default::default(),
        skin_attempt: Default::default(),
        skin_offsets: Default::default(),
        selection_time: TimeUs(345_000),
        option_panel_time: TimeUs(0),
        option_panel_off_times: [None; 7],
        option_panel: 0,
        detail_options: None,
        detail_options_scroll: 0.0,
        detail_options_closing: None,
        chart_count: 7,
        selected_index: 0,
        bar_scroll_direction: 0,
        bar_scroll_progress: 0.0,
        bar_scroll_rows: None,
        selected_chart_id: Some(1),
        lane_note_counts: [None; bmz_core::lane::LANE_COUNT],
        selected_score_date_sec: 0,
        last_played_at: None,
        lr2_skin_settings: None,
        selected_replay_slot: Some(0),
        selected_title: "Sample BMS".to_string(),
        battle: None,
        hispeed: 2.0,
        hispeed_mode_index: 0,
        base_hispeed_index: 0,
        normal_hispeed_level: 18,
        hispeed_config_index: 4,
        note_display_duration_ms: Some(1_000),
        guide_se_enabled: false,
        constant_enabled: false,
        rows,
        arrange: "NORMAL".to_string(),
        arrange_2p: "NORMAL".to_string(),
        lane_shuffle_pattern: Vec::new(),
        target: "NONE".to_string(),
        rival_selected: false,
        rival_name: String::new(),
        chart_replication_mode: "RIVALCHART".to_string(),
        gauge: "NORMAL".to_string(),
        gauge_auto_shift: "OFF".to_string(),
        bottom_shiftable_gauge: "A-EASY".to_string(),
        double_option: "OFF".to_string(),
        hs_fix: "OFF".to_string(),
        assist: "NORMAL".to_string(),
        assist_flags: [false; 7],
        assist_extra_note_depth: 0,
        assist_mine_mode: 0,
        assist_scroll_mode: 0,
        assist_long_note_mode: 0,
        auto_scratch: false,
        key_mode_conversion: "OFF".to_string(),
        select_mode: "ALL".to_string(),
        select_difficulty_filter: 0,
        random_mix_options: [0, 0, 0, 10, 0, 0, 5],
        select_sort: "TITLE".to_string(),
        select_ln_mode: "LN".to_string(),
        rule_mode_index: 0,
        ln_policy_setting_index: 0,
        ln_score_policy_index: None,
        judge_algorithm: "Combo".to_string(),
        bga: "ON".to_string(),
        bga_expanded: false,
        first_select: true,
        judge_timing_offset_ms: 0,
        judge_timing_auto_adjust: false,
        lanecover_enabled: false,
        lift_enabled: true,
        hidden_enabled: false,
        hispeed_auto_adjust: false,
        mixer: Default::default(),
        master_volume: 1.0,
        key_volume: 1.0,
        bgm_volume: 1.0,
        current_folder: String::new(),
        directory: String::new(),
        current_folder_lamp_counts: None,
        current_folder_score_rank_counts: None,
        key_hint: "UP DOWN  RIGHT/Z/X/C/V:ENTER  LEFT/S:BACK".to_string(),
        option_hint:
            "F1 SELECT  F2 RELOAD  F3 RESULT  F4 PLAY   Q+Z:ARRANGE  Q+X:GAUGE  Q+C:ASSIST"
                .to_string(),
        exit_hold: Default::default(),
        overlay: OverlaySnapshot::default(),
        stage_background: false,
        stage_image_size: None,
        backbmp_image: false,
        backbmp_image_size: None,
        banner_image: false,
        banner_image_size: None,
        in_settings: false,
        settings_editing: false,
        search_word: String::new(),
        search_word_alpha: 1.0,
        search_caret_byte_index: None,
        search_input_active: false,
        mouse_position: None,
        skin_cursor_hidden: false,
        ir: crate::scene::ResultIrSnapshot::default(),
        rival: None,
        replay_slot_rule_indices: [10, 1, 3, 0],
        player_stats: PlayerStatsSnapshot::default(),
    })
}

pub fn sample_play_scene() -> AppSceneSnapshot {
    let mut snapshot = RenderSnapshot {
        time: TimeUs(12_345_000),
        duration: TimeUs(90_000_000),
        title: "BMZ Sample Playable".to_string(),
        artist: "bmz".to_string(),
        genre: "BMS".to_string(),
        difficulty_name: "NORMAL".to_string(),
        play_level: "7".to_string(),
        combo: 1234,
        gauge: 82.0,
        hispeed: 2.0,
        ..Default::default()
    };

    for (index, lane) in snapshot.layout_key_mode().active_lanes().iter().copied().enumerate() {
        snapshot.visible_notes[lane.index()].push(VisibleNote {
            lane,
            time: TimeUs(12_500_000 + index as i64 * 80_000),
            y: 0.18 + index as f32 * 0.08,
            alpha: 1.0,
            kind: NoteVisualKind::Tap,
            processed_judge: None,
            pms_miss_fall: None,
        });
    }
    snapshot.visible_notes[Lane::Key2.index()].push(VisibleNote {
        lane: Lane::Key2,
        time: TimeUs(13_200_000),
        y: 0.86,
        alpha: 1.0,
        kind: NoteVisualKind::Tap,
        processed_judge: None,
        pms_miss_fall: None,
    });
    snapshot.bar_lines.push(VisibleBarLine {
        time: TimeUs(12_000_000),
        y: 0.25,
        alpha: 1.0,
        label: String::new(),
    });
    snapshot.bar_lines.push(VisibleBarLine {
        time: TimeUs(13_000_000),
        y: 0.78,
        alpha: 1.0,
        label: String::new(),
    });
    // ホールド中のロングノート（Key4）と上空に伸びるロングノート（Key6）
    snapshot.visible_long_notes.push(VisibleLongNote {
        lane: Lane::Key4,
        mode: LongNoteMode::Ln,
        head_y: 0.0,
        tail_y: 0.45,
        tail_clipped: false,
        alpha: 1.0,
        body_state: LongBodyState::Processing,
    });
    snapshot.visible_long_notes.push(VisibleLongNote {
        lane: Lane::Key6,
        mode: LongNoteMode::Hcn,
        head_y: 0.3,
        tail_y: 0.82,
        tail_clipped: false,
        alpha: 1.0,
        body_state: LongBodyState::Inactive,
    });
    snapshot.recent_judgements.push(DisplayJudgement {
        lane: Lane::Key3,
        judge: bmz_core::judge::Judge::PGreat,
        side: Some(bmz_core::judge::TimingSide::Fast),
        text: "PGREAT FAST".to_string(),
        combo: 1234,
        delta_us: -12_000,
        time: TimeUs(12_300_000),
        is_miss: false,
        timing_ms_suppressed: false,
    });

    AppSceneSnapshot::Play(snapshot)
}

pub fn sample_result_scene() -> AppSceneSnapshot {
    AppSceneSnapshot::Result(ResultSnapshot {
        difficulty_tables: Default::default(),
        chart_md5: None,
        chart_sha256: None,
        screen_size: [0, 0],
        last_played_at: None,
        lr2_progress: Default::default(),
        operating_time_ms: 12_345,
        player_name: "Sample Player".to_string(),
        effective_target_name: Some("RANK AAA".to_string()),
        target: "RANK_AAA".to_string(),
        current_fps: 60,
        skin_input: Default::default(),
        skin_attempt: Default::default(),
        skin_offsets: Default::default(),
        mouse_position: None,
        skin_cursor_hidden: false,
        hispeed_auto_adjust: false,
        clear_type: bmz_core::clear::ClearType::Normal,
        result_failed: false,
        autoplay: false,
        arrange: "NORMAL".to_string(),
        arrange_2p: "NORMAL".to_string(),
        double_option: "OFF".to_string(),
        lane_shuffle_pattern: Vec::new(),
        ex_score: 1888,
        ex_score_rate: 0.944,
        max_combo: 777,
        bp: 8,
        cb: 17,
        gauge_value: 84.0,
        gauge_type: bmz_core::clear::GaugeType::Normal as i32,
        total_notes: 1000,
        lane_scores: [None; bmz_core::lane::LANE_COUNT],
        duration_ms: 120_000,
        note_display_duration_ms: None,
        initial_bpm: 150.0,
        min_bpm: 150.0,
        max_bpm: 180.0,
        main_bpm: 150.0,
        total_gauge: 260.0,
        judge_rank: Some(75),
        note_judge_window: None,

        has_long_notes: true,
        ln_mode_index: 1,
        rule_mode_index: 0,
        ln_score_policy_index: Some(0),
        result_gauge_graph_type: bmz_core::clear::GaugeType::Normal as i32,
        result_panel: 0,
        result_panel_changed_at_ms: None,
        favorite_chart: false,
        favorite_song: false,
        judge_counts: DisplayJudgeCounts {
            pgreat: 777,
            great: 334,
            good: 22,
            bad: 3,
            poor: 5,
            empty_poor: 9,
        },
        fast_slow_counts: FastSlowJudgeCounts {
            fast_pgreat: 350,
            slow_pgreat: 427,
            fast_great: 180,
            slow_great: 154,
            fast_good: 12,
            slow_good: 10,
            fast_bad: 2,
            slow_bad: 1,
            fast_poor: 3,
            slow_poor: 2,
            fast_empty_poor: 5,
            slow_empty_poor: 4,
        },
        score_save_enabled: true,
        assist_flags: [false; 7],
        assist_extra_note_depth: 0,
        assist_mine_mode: 0,
        assist_scroll_mode: 0,
        assist_long_note_mode: 0,
        auto_scratch: false,
        score_history_id: 42,
        replay_saved: true,
        replay_slots: [true, false, false, false],
        saved_replay_slots: [true, false, false, false],
        best_ex_score: Some(1700),
        best_clear_type: Some(bmz_core::clear::ClearType::Hard),
        target_ex_score: Some(1900),
        best_max_combo: Some(820),
        target_max_combo: Some(1000),
        best_bp: Some(15),
        target_bp: Some(0),
        previous_best_ex_score: Some(1600),
        previous_best_clear_type: Some(bmz_core::clear::ClearType::Easy),
        previous_best_max_combo: Some(800),
        previous_best_bp: Some(20),
        target_clear_type: Some(bmz_core::clear::ClearType::FullCombo),
        elapsed_time: TimeUs(0),
        fadeout_elapsed: None,
        title: "BMZ Sample Playable".to_string(),
        subtitle: String::new(),
        artist: "bmz".to_string(),
        subartist: String::new(),
        genre: "BMS".to_string(),
        difficulty_name: "NORMAL".to_string(),
        play_level: "7".to_string(),
        table_text_primary: String::new(),
        table_text_secondary: String::new(),
        table_text_fallback: String::new(),
        stagefile_background: false,
        stagefile_image_size: None,
        course_stage: None,
        course_titles: Default::default(),
        course_levels: [None; 10],
        battle_opponent: None,
        course_result: Default::default(),
        graph: std::sync::Arc::new(crate::snapshot::ResultGraphSnapshot::default()),
        overlay: OverlaySnapshot::default(),
        ir: crate::scene::ResultIrSnapshot::default(),
        player_stats: PlayerStatsSnapshot::default(),
    })
}

#[cfg(test)]
mod tests {
    use crate::plan::DrawPlan;

    use super::*;

    #[test]
    fn sample_play_scene_builds_non_empty_draw_plan() {
        let plan = DrawPlan::from_scene(&sample_play_scene());

        assert!(plan.commands.len() > 20);
    }

    #[test]
    fn sample_scenes_cover_all_scene_kinds() {
        assert!(matches!(sample_select_scene(), AppSceneSnapshot::Select(_)));
        assert!(matches!(sample_play_scene(), AppSceneSnapshot::Play(_)));
        assert!(matches!(sample_result_scene(), AppSceneSnapshot::Result(_)));
    }
}
