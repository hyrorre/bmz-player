use super::*;
use crate::model::{LongNoteMode, LongNoteStarts};

pub fn normalize_chart(
    source_path: &Path,
    intermediate: IntermediateChart,
    warnings: &mut Vec<ImportWarning>,
    check_resource_existence: bool,
) -> Result<PlayableChart, ImportError> {
    normalize_chart_with_assets(
        source_path,
        intermediate,
        warnings,
        AssetLookup::Resolve { warn_missing: check_resource_existence },
    )
}

/// [`normalize_chart`] with an explicit [`AssetLookup`].
pub fn normalize_chart_with_assets(
    source_path: &Path,
    intermediate: IntermediateChart,
    warnings: &mut Vec<ImportWarning>,
    assets: AssetLookup,
) -> Result<PlayableChart, ImportError> {
    let mut metadata = normalize_metadata(&intermediate.metadata);
    let resolver = bmz_song_resource::FileResolver::for_chart(source_path);
    let sound_table = build_sound_table(source_path, &intermediate, warnings, assets, &resolver);
    if intermediate.metadata.total_is_bmson_percent && intermediate.metadata.conditional.is_none() {
        // WAV keys are sorted before SoundIds are assigned. Neither the ID nor
        // the sample path identifies a BMSON channel after slicing.
        let mut sound_channels = vec![None; sound_table.assets.len()];
        for slice in &intermediate.resources.metric_sound_slices {
            if let Some(id) = sound_table.by_wav_key.get(&slice.wav_key) {
                sound_channels[id.0 as usize] = Some(slice.channel);
            }
        }
        metadata.bmson_source = Some(std::sync::Arc::new(crate::model::BmsonSource {
            popn_5k: intermediate.metadata.bmson_popn_5k,
            section_measures: intermediate.metadata.bmson_section_measures.clone(),
            sound_channels,
        }));
    }
    let bga_table = build_bga_table(source_path, &intermediate, warnings, assets, &resolver);
    let tick_objects = materialize_tick_objects(&intermediate)?;
    let tick_timing_events = collect_timing_events(&intermediate, warnings)?;
    let timing_map = build_timing_map_with_tick_scale(
        intermediate.metadata.initial_bpm.max(1.0),
        tick_timing_events.clone(),
        IMPORT_TICK_SCALE,
    );

    let mut draft = PlayableChartDraft::new(
        intermediate.identity.clone(),
        metadata,
        sound_table.assets.clone(),
        bga_table.assets.clone(),
    );
    draft.total_is_bmson_percent = intermediate.metadata.total_is_bmson_percent;
    let lane_buckets = collect_lane_objects(&tick_objects, &timing_map);

    let mut next_note_id = 0_u32;
    for lane in Lane::ALL {
        let resolved = normalize_lane_objects_with_markers(
            lane,
            &lane_buckets[lane.index()],
            intermediate.lnobj_wav_key,
            &intermediate.typed_lnobj,
            warnings,
        );
        emit_resolved_lane_events(
            lane,
            resolved,
            &sound_table,
            &mut draft,
            &mut next_note_id,
            warnings,
        );
    }
    apply_layered_note_sounds(
        &intermediate.layered_note_sounds,
        &intermediate.measures,
        &sound_table,
        &mut draft,
        warnings,
        false,
    )?;
    apply_layered_note_sounds(
        &intermediate.long_end_sounds,
        &intermediate.measures,
        &sound_table,
        &mut draft,
        warnings,
        true,
    )?;

    draft.bgm_events = build_bgm_events(&tick_objects, &timing_map, &sound_table, warnings);
    draft.bga_events = build_bga_events(&tick_objects, &timing_map, &bga_table, warnings);
    draft.timing_events = build_timing_events(
        intermediate.metadata.initial_bpm.max(1.0),
        &tick_timing_events,
        &timing_map,
    );
    draft.scroll_events = build_scroll_events(&intermediate, &timing_map)?;
    draft.speed_events = build_speed_events(&intermediate, &timing_map)?;
    draft.judge_rank_events = build_judge_rank_events(&intermediate, &timing_map)?;
    draft.bgm_volume_events = build_chart_volume_events(&intermediate, &timing_map, true)?;
    draft.key_volume_events = build_chart_volume_events(&intermediate, &timing_map, false)?;
    draft.text_events = build_text_events(&intermediate, &timing_map)?;
    draft.bga_opacity_events = build_bga_opacity_events(&intermediate, &timing_map)?;
    draft.bga_argb_events = build_bga_argb_events(&intermediate, &timing_map)?;
    draft.swbga_definitions = build_swbga_definitions(&intermediate);
    draft.bga_keybound_events = build_bga_keybound_events(&intermediate, &timing_map)?;
    draft.bga_asset_by_bmp_key = bga_table.by_bmp_key.clone();
    draft.bar_lines = if intermediate.metadata.suppress_bar_lines {
        Vec::new()
    } else {
        build_bar_lines(&intermediate.measures, &timing_map)
    };

    kaleid::emit_kaleid_objects(
        &intermediate,
        &timing_map,
        &mut draft,
        &mut next_note_id,
        warnings,
    )?;
    compress_import_ticks(&mut draft);

    let (mut chart, starts) = finalize_playable_chart(draft);
    chart.metadata.kaleid.effective =
        crate::kaleid::features_for_chart_with_starts(&chart, &starts);
    chart.metadata.kaleid.source =
        chart.metadata.kaleid.source.union(chart.metadata.kaleid.effective);
    isolate_hln_sounds(&mut chart, &starts);
    Ok(chart)
}

/// HLN の音量ゲートを、同じ WAV を使う他のノートや BGM から分離する。
fn isolate_hln_sounds(chart: &mut PlayableChart, starts: &LongNoteStarts) {
    let mut next_id = chart.sounds.iter().map(|asset| asset.id.0).max().unwrap_or(0);
    for pair in &mut chart.long_notes {
        if pair.mode.unwrap_or(chart.metadata.long_note_mode) != LongNoteMode::Hln {
            continue;
        }
        let Some(index) = starts.first_index(pair) else {
            continue;
        };
        let note = &mut chart.lane_notes[pair.lane.index()][index];
        for sound in note.sound.iter_mut().chain(note.layered_sounds.iter_mut()) {
            let Some(mut asset) = chart.sounds.iter().find(|asset| asset.id == *sound).cloned()
            else {
                continue;
            };
            next_id = next_id.checked_add(1).expect("HLN sound id space exhausted");
            asset.id = SoundId(next_id);
            chart.metadata.isolated_sound_sources.insert(next_id, sound.0);
            *sound = asset.id;
            chart.sounds.push(asset);
        }
        pair.sound = note.sound;
    }
}

pub(super) fn normalize_metadata(input: &IntermediateMetadata) -> ChartMetadata {
    ChartMetadata {
        kaleid: input.kaleid.clone(),
        key_modes: bmz_core::key_mode::PlayKeyModes::from_import(input.key_mode),
        registered_key_mode: None,
        source_note_counts: None,
        battle_first_player_total: None,
        start_note_margin: TimeUs(0),
        retimed_to_constant_bpm: false,
        free_zones: Vec::new(),
        isolated_sound_sources: Default::default(),
        conditional: input.conditional.clone(),
        conditional_bgm_keys: Vec::new(),
        legacy_note_ms: None,
        legacy_song_runtime_ms: None,
        lr2_pms_scratch: false,
        conditional_evaluation_times: Vec::new(),
        conditional_revision: 0,
        lr2_auto_scratch_assist: false,
        source_format: crate::model::ChartSourceFormat::Unknown,
        bmson_source: None,
        title: input.title.clone(),
        subtitle: input.subtitle.clone(),
        artist: input.artist.clone(),
        subartist: input.subartist.clone(),
        genre: input.genre.clone(),
        difficulty_name: input.difficulty_name.clone(),
        judge_rank: input.judge_rank,
        judge_rank_spec: input.judge_rank_spec,
        legacy_judge_rank_spec: input.legacy_judge_rank_spec,
        lr2_rank: input.lr2_rank,
        lr2_total: input.lr2_total,
        lr2_branch_headers: input.lr2_branch_headers,
        pre_lr2_headers: None,
        lr2_dsc: false,
        play_level: input.play_level.clone(),
        initial_bpm: input.initial_bpm,
        total: input.total,
        bmson_total_percent: None,
        beatoraja_modifier_total: None,
        stage_file: input.stage_file.clone(),
        banner_file: input.banner_file.clone(),
        backbmp_file: input.backbmp_file.clone(),
        preview_file: input.preview_file.clone(),
        volwav_percent: input.volwav_percent,
        long_note_mode: input.long_note_mode,
        long_note_mode_defined: input.long_note_mode_defined,
        has_bga: input.has_bga,
        has_bms_random: input.has_bms_random,
        source_url: input.source_url.clone(),
        append_url: input.append_url.clone(),
        bms_headers: input.bms_headers.clone(),
        miss_text: input.miss_text.clone(),
    }
}
