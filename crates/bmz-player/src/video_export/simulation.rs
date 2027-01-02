use super::*;
use crate::{
    screens::play_snapshot::*,
    system_sound::{SoundSetCatalog, SoundType},
};
use bmz_audio::{
    clock::AudioClock,
    queue::{ScheduledSound, ScheduledSoundQueue},
};
use bmz_core::ids::SoundId;
use bmz_gameplay::session::{PlayState, advance_offline_session_frame};
use std::collections::HashMap;

const PCM_BLOCK_FRAMES: usize = 4096;

fn check_export_duration(end_time: TimeUs) -> Result<()> {
    ensure!(
        end_time.0 <= bmz_render::chart_graph::MAX_GRAPH_DURATION_US,
        "video export does not support charts longer than 24 hours"
    );
    Ok(())
}

#[derive(Clone, Copy)]
pub struct SceneTiming {
    pub ready_us: i64,
    pub chart_zero_us: i64,
    /// Skin `playstart`: the chart countdown before chart time 0.
    pub countdown_us: i64,
    pub finishmargin_us: i64,
    pub close_us: i64,
    pub completion_us: i64,
}
impl SceneTiming {
    pub fn from_document(d: &bmz_render::skin::SkinDocument) -> Self {
        let ready_us = i64::from(d.loadstart.max(0)) * 1000 + i64::from(d.loadend.max(0)) * 1000;
        Self {
            ready_us,
            chart_zero_us: ready_us + i64::from(d.playstart.max(0)) * 1000,
            countdown_us: i64::from(d.playstart.max(0)) * 1000,
            finishmargin_us: i64::from(d.finishmargin.max(0)) * 1000,
            close_us: i64::from(d.close.max(0)) * 1000,
            completion_us: 0,
        }
    }

    /// Extends Loading and READY for an animated STAGEFILE like live play: READY starts
    /// after the longer of the skin's load animation and the first cycle, and lasts the
    /// longer of `playstart` and that cycle.
    pub fn with_presentation(mut self, loading_us: i64, ready_cycle_us: i64) -> Self {
        self.ready_us = self.ready_us.max(loading_us);
        self.chart_zero_us = self.ready_us
            + crate::play_presentation::ready_wait_us(self.countdown_us, ready_cycle_us);
        self
    }

    fn chart_time(&self, scene_us: i64, rate: u16) -> i64 {
        let elapsed = (scene_us - self.chart_zero_us).max(-self.countdown_us);
        (i128::from(elapsed) * i128::from(rate) / 100) as i64
    }
}

pub struct Simulation {
    pub prepared: prepare::Prepared,
    timing: SceneTiming,
    pub cursor: u64,
    audio_cursor: u64,
    pcm: Vec<f32>,
    system_pcm: Vec<f32>,
    processed: bool,
    queue: ScheduledSoundQueue,
    pub exit_us: Option<i64>,
    finish_us: Option<i64>,
    fadeout_us: Option<i64>,
    fadeout_duration_us: i64,
    fc_duration_us: i64,
    system_handle: bmz_audio::command::AudioEngineHandle,
    system_processor: bmz_audio::command::CommandedAudioEngine,
    skin_audio: crate::skin_audio::SkinAudioRuntime,
    sounds: HashMap<SoundType, SoundId>,
    ready_played: bool,
    fadeout_triggered: bool,
    skin_events: Vec<bmz_gameplay::session::SkinRuntimeEvent>,
    judge_graph: crate::screens::result_model::PlayJudgeGraphTracker,
    note_graphs: bmz_render::snapshot::PlayNoteGraphs,
    result_graph: Option<crate::screens::result_model::ResultGraphCollector>,
}

impl Simulation {
    pub fn new(
        mut prepared: prepare::Prepared,
        timing: SceneTiming,
        fadeout_ms: i32,
        fc_ms: i32,
        system_handle: bmz_audio::command::AudioEngineHandle,
        skin_audio: crate::skin_audio::SkinAudioRuntime,
        paths: &AppPaths,
    ) -> Result<Self> {
        check_export_duration(prepared.play.session.chart.end_time)?;
        let rate = prepared.play.session.audio_clock.playback_rate_percent();
        prepared.play.session.audio_clock = AudioClock::with_position(
            48_000,
            0,
            timing.chart_time(0, rate),
            Arc::new(AtomicU64::new(0)),
            false,
        );
        // Anchor at the end of Loading. Skin/READY timers use scene time;
        // chart time and sample playback use the recorded FREQ.
        prepared.play.session.audio_clock.start_output_frame =
            ((timing.chart_zero_us - timing.countdown_us) as u64 * 48_000) / 1_000_000;
        prepared.play.session.audio_clock.set_playback_rate_percent(rate);
        prepared.play.session.audio_clock.running = true;
        prepared.play.audio.set_playback_rate_percent(rate);
        let selection =
            SoundSetCatalog::scan_profile(paths, &prepared.profile.system_sound).select_first();
        let mut sounds = HashMap::new();
        use bmz_audio::loader::SampleLoader;
        let mut loader = bmz_audio::ffmpeg_loader::FfmpegSampleLoader::default();
        let candidates_by_type = selection.candidates_for_all();
        for (index, (kind, candidates)) in
            SoundType::ALL.into_iter().zip(candidates_by_type).enumerate()
        {
            if !matches!(
                kind,
                SoundType::PlayReady
                    | SoundType::PlayStop
                    | SoundType::Landmine
                    | SoundType::GuideSePGreat
                    | SoundType::GuideSeGreat
                    | SoundType::GuideSeGood
                    | SoundType::GuideSeBad
                    | SoundType::GuideSePoor
                    | SoundType::GuideSeMiss
            ) {
                continue;
            }
            for candidate in candidates {
                let sample = match loader.load(&candidate.path) {
                    Ok(sample) => sample,
                    Err(error) => {
                        tracing::warn!(?kind, path = %candidate.path.display(), %error,
                            "failed to decode export system sound; trying next candidate");
                        continue;
                    }
                };
                let id = SoundId(100_000 + index as u32);
                ensure!(system_handle.insert_sample(id, sample), "system sound queue full");
                sounds.insert(kind, id);
                break;
            }
        }
        let note_graphs = prepared.play.render_snapshot_cache.play_note_graphs.clone();
        let judge_graph = crate::screens::result_model::PlayJudgeGraphTracker::new(
            &prepared.play.session.chart,
            &prepared.play.session.result_judgements,
            &note_graphs,
        );
        let result = Self {
            prepared,
            timing,
            cursor: 0,
            audio_cursor: 0,
            pcm: Vec::with_capacity(PCM_BLOCK_FRAMES * 2),
            system_pcm: vec![0.0; PCM_BLOCK_FRAMES * 2],
            processed: false,
            queue: ScheduledSoundQueue::new(),
            exit_us: None,
            finish_us: None,
            fadeout_us: None,
            fadeout_duration_us: i64::from(fadeout_ms) * 1000,
            fc_duration_us: i64::from(fc_ms) * 1000,
            system_processor: system_handle.processor(),
            system_handle,
            skin_audio,
            sounds,
            ready_played: false,
            fadeout_triggered: false,
            skin_events: Vec::new(),
            judge_graph,
            note_graphs,
            result_graph: None,
        };
        let volume = result.system_volume();
        result.skin_audio.start_scene(result.system_bgm_volume(), volume);
        Ok(result)
    }
    pub(super) fn collect_result(&mut self) {
        self.result_graph = Some(crate::screens::result_model::ResultGraphCollector::for_runtime(
            &self.prepared.play.session.chart,
        ));
    }

    pub(super) fn result_scene(
        &self,
    ) -> (bmz_render::scene::ResultSnapshot, bmz_skin::LuaLoadRuntimeState) {
        let play = &self.prepared.play;
        let session = &play.session;
        let finished = crate::screens::play_finish::FinishSessionSnapshot::from_session(
            session,
            play.source_ln_profile,
            &play.applied_arrange,
        );
        let mut summary = finished.summary(&Default::default(), &play.applied_arrange);
        summary.graph = Arc::new(
            self.result_graph
                .as_ref()
                .expect("result collection enabled")
                .snapshot_for_session(session),
        );
        summary.target = play.target_option;
        let target = play.resolved_target.clone().or_else(|| {
            play.target_option.resolve_local_target(session.scored_total_notes, self.prepared.best)
        });
        summary.apply_effective_target(target.as_ref());
        if let Some(best) = &self.prepared.result_best {
            summary.best_ex_score = self.prepared.best;
            summary.best_clear_type =
                crate::screens::play_finish::clear_type_from_name(&best.clear);
            // Result excludes numeric placeholders from clear-only rows.
            summary.best_max_combo =
                best.records.max_combo.filter(|_| best.numeric_score_available);
            summary.best_bp = best.records.min_bp;
            summary.previous_best_ex_score = summary.best_ex_score;
            summary.previous_best_clear_type = summary.best_clear_type;
            summary.previous_best_max_combo = summary.best_max_combo;
            summary.previous_best_bp = summary.best_bp;
        }
        let lanes = finished.lane_details(&play.applied_arrange);
        let (mut snapshot, runtime) = crate::app::offline_result_state(
            &summary,
            &self.prepared.profile,
            play,
            &lanes,
            &self.prepared.table_level,
        );
        snapshot.difficulty_tables = self.prepared.difficulty_tables.clone();
        (snapshot, runtime)
    }

    fn system_volume(&self) -> f32 {
        let mix = &self.prepared.profile.audio_mix;
        crate::config::play::volume_unit_to_f32(mix.master_volume)
            * crate::config::play::volume_unit_to_f32(mix.system_se_volume)
    }
    fn system_bgm_volume(&self) -> f32 {
        let mix = &self.prepared.profile.audio_mix;
        crate::config::play::volume_unit_to_f32(mix.master_volume)
            * crate::config::play::volume_unit_to_f32(mix.system_bgm_volume)
    }
    fn sound(&self, kind: SoundType) -> Result<()> {
        if let Some(id) = self.sounds.get(&kind) {
            ensure!(
                self.system_handle.schedule_sound(ScheduledSound::one_shot(
                    self.cursor,
                    *id,
                    self.system_volume(),
                    0.0
                )),
                "system sound queue full"
            );
        }
        Ok(())
    }
    fn process(&mut self) -> Result<()> {
        if self.processed {
            return Ok(());
        }
        self.processed = true;
        let scene_us = (u128::from(self.cursor) * 1_000_000 / 48_000) as i64;
        if scene_us >= self.timing.ready_us && !self.ready_played {
            self.mix_before_cursor()?;
            self.sound(SoundType::PlayReady)?;
            self.ready_played = true;
            self.skin_audio.trigger_timer(40, self.system_bgm_volume(), self.system_volume());
        }
        let session = &mut self.prepared.play.session;
        // Like live play, keep the prepared chart frozen while the STAGEFILE extends READY.
        if scene_us < self.timing.chart_zero_us - self.timing.countdown_us {
            return Ok(());
        }
        session.audio_clock.current_frame.store(self.cursor, Ordering::Relaxed);
        if matches!(session.state, PlayState::Finished | PlayState::Failed) {
            let now = session.audio_clock.now();
            bmz_gameplay::session::apply_auto_key_release(session, now);
            bmz_gameplay::session::update_recent_inputs(session, &[], now);
            bmz_gameplay::session::update_recent_judgements(session, &[], now);
        }
        let previous_chart =
            session.chart.metadata.conditional.is_some().then(|| session.chart.clone());
        let frame = advance_offline_session_frame(session, &mut self.queue);
        if previous_chart.is_some_and(|before| !std::sync::Arc::ptr_eq(&before, &session.chart)) {
            check_export_duration(session.chart.end_time)?;
            self.prepared.play.render_snapshot_cache =
                crate::screens::play_snapshot::PlayRenderSnapshotCache::from_chart(&session.chart);
            self.judge_graph.rebind_chart(
                session,
                &self.prepared.play.render_snapshot_cache.play_note_graphs,
                &mut self.note_graphs,
            );
        } else {
            self.judge_graph.record(&session.result_judgements, &frame.judgements);
        }
        let play_finished = self.finish_us.is_none()
            && matches!(frame.state, PlayState::Finished | PlayState::Failed);
        if let Some(graph) = &mut self.result_graph {
            graph.record_runtime_frame(session, &frame);
            if play_finished && let Some(at) = session.result_settled_at() {
                graph.record_terminal_gauges(&session.gauge, at);
            }
        }
        let start_fadeout =
            !self.fadeout_triggered && self.fadeout_us.is_some_and(|start| scene_us >= start);
        if !self.queue.is_empty()
            || !frame.keysound_volumes.is_empty()
            || !frame.mine_hits.is_empty()
            || (self.prepared.profile.play.guide_se && !frame.judgements.is_empty())
            || play_finished
            || start_fadeout
        {
            // Mutations at the cursor must see every earlier sample already mixed.
            self.mix_before_cursor()?;
        }
        if !self.queue.is_empty() {
            self.prepared.play.audio.schedule_all(self.queue.drain_in_request_order());
        }
        for (id, volume) in frame.keysound_volumes {
            self.prepared.play.audio.set_note_volume(id, volume);
        }
        self.skin_events.extend(frame.skin_events);
        self.judge_graph.publish(
            std::time::Duration::from_micros(scene_us.max(0) as u64),
            &mut self.note_graphs,
        );
        if !frame.mine_hits.is_empty() {
            self.sound(SoundType::Landmine)?;
        }
        if self.prepared.profile.play.guide_se {
            for judge in &frame.judgements {
                use bmz_core::judge::Judge;
                self.sound(match judge.judge {
                    Judge::PGreat => SoundType::GuideSePGreat,
                    Judge::Great => SoundType::GuideSeGreat,
                    Judge::Good => SoundType::GuideSeGood,
                    Judge::Bad => SoundType::GuideSeBad,
                    Judge::Poor => SoundType::GuideSePoor,
                    Judge::EmptyPoor => SoundType::GuideSeMiss,
                })?;
            }
        }
        if play_finished {
            self.finish_us = Some(scene_us);
            if frame.state == PlayState::Failed {
                self.exit_us = Some(scene_us + self.timing.close_us);
                self.sound(SoundType::PlayStop)?;
                self.skin_audio.trigger_timer(3, self.system_bgm_volume(), self.system_volume());
            } else {
                let snapshot = self.snapshot(scene_us, &BgaFrameCatalog::new());
                let remaining = i64::from(play_completion_remaining_ms(
                    &snapshot,
                    (self.fc_duration_us / 1000).clamp(0, i64::from(i32::MAX)) as i32,
                    (self.timing.completion_us / 1000).clamp(0, i64::from(i32::MAX)) as i32,
                )) * 1000;
                self.fadeout_us = Some(scene_us + self.timing.finishmargin_us.max(remaining));
                self.exit_us = self.fadeout_us.map(|start| start + self.fadeout_duration_us);
            }
        }
        if !self.fadeout_triggered && self.fadeout_us.is_some_and(|start| scene_us >= start) {
            self.skin_audio.trigger_timer(2, self.system_bgm_volume(), self.system_volume());
            self.fadeout_triggered = true;
        }
        Ok(())
    }

    fn mix_before_cursor(&mut self) -> Result<()> {
        let frames = (self.cursor - self.audio_cursor) as usize;
        if frames == 0 {
            return Ok(());
        }
        let offset = self.pcm.len();
        self.pcm.resize(offset + 2 * frames, 0.0);
        let pcm = &mut self.pcm[offset..];
        let system = &mut self.system_pcm[..2 * frames];
        self.prepared.play.audio.render_stereo(self.audio_cursor, pcm);
        ensure!(
            self.system_processor.render_stereo(self.audio_cursor, system),
            "offline audio command processing failed"
        );
        let audible = self.exit_us.map_or(frames, |end| {
            let end_frame = (u128::from(end.max(0) as u64) * 48_000).div_ceil(1_000_000) as u64;
            end_frame.saturating_sub(self.audio_cursor).min(frames as u64) as usize
        });
        for (sample, system) in pcm[..2 * audible].iter_mut().zip(system) {
            *sample += *system;
        }
        pcm[2 * audible..].fill(0.0);
        self.audio_cursor = self.cursor;
        Ok(())
    }

    pub fn advance_to(
        &mut self,
        target: u64,
        mut write: impl FnMut(&[f32]) -> Result<()>,
    ) -> Result<()> {
        // A sample-clock simulation keeps judgement/HCN/volume changes independent
        // of the requested video FPS. No audio callback or wall clock is consulted.
        while self.cursor < target {
            let end = self.cursor.saturating_add(PCM_BLOCK_FRAMES as u64).min(target);
            while self.cursor < end {
                self.process()?;
                self.cursor += 1;
                self.processed = false;
            }
            self.mix_before_cursor()?;
            write(&self.pcm)?;
            self.pcm.clear();
        }
        self.process()
    }
    pub fn acknowledge_frame(&mut self) {
        self.skin_events.clear();
    }
    pub(super) fn sync_audio_mix(&mut self) {
        let session = &mut self.prepared.play.session;
        session.audio_mix = crate::config::play::audio_mix_from_profile(&self.prepared.profile)
            .with_chart_normalization_gain(session.audio_mix.chart_normalization_gain);
        self.prepared
            .play
            .audio
            .set_chart_limiter_enabled(session.audio_mix.normalize_chart_volume);
    }

    /// Applies what the Play skin's Lua `customEvents` requested while the frame
    /// was drawn, like live play does after `prepare_scene`. Sounds start at the
    /// current sample cursor; volume changes stay in this export's profile copy.
    pub fn apply_skin_lua_effects(&mut self, effects: Vec<bmz_render::skin::SkinLuaEffect>) {
        use bmz_render::skin::SkinLuaEffect;
        for effect in effects {
            match effect {
                SkinLuaEffect::Audio(action) => {
                    let (bgm_volume, se_volume) = (self.system_bgm_volume(), self.system_volume());
                    self.skin_audio.run_lua_action(&action, bgm_volume, se_volume);
                }
                SkinLuaEffect::SetVolume { channel, value } => {
                    let profile = &mut self.prepared.profile;
                    if crate::app::set_audio_mix_volume(&mut profile.audio_mix, channel, value) {
                        self.sync_audio_mix();
                    }
                }
                // Mirror configuration for Lua only. Exported audio bypasses EQ and FX.
                SkinLuaEffect::Mixer(edit) => {
                    edit.apply(&mut self.prepared.profile.audio_mix.mixer)
                }
                // Play has no built-in event for a Lua event action, as in live play.
                SkinLuaEffect::Event { .. } => {}
            }
        }
    }
    pub fn snapshot(
        &self,
        scene_us: i64,
        catalog: &BgaFrameCatalog,
    ) -> bmz_render::snapshot::RenderSnapshot {
        let play = &self.prepared.play;
        let session = &play.session;
        let chart_us =
            self.timing.chart_time(scene_us, session.audio_clock.playback_rate_percent());
        let target = play.resolved_target.clone().or_else(|| {
            play.target_option.resolve_local_target(session.scored_total_notes, self.prepared.best)
        });
        let mut snapshot = build_render_snapshot_with_target_and_bga_frames_cached(
            session,
            TimeUs(chart_us),
            &session.recent_judgements,
            self.prepared.best,
            self.prepared.ghost.as_deref(),
            target.as_ref().map(|target| target.ex_score),
            catalog,
            &play.render_snapshot_cache,
        );
        snapshot.difficulty_tables = self.prepared.difficulty_tables.clone();
        snapshot.play_elapsed_time = TimeUs(scene_us);
        snapshot.skin_input.mixer = self.prepared.profile.audio_mix.mixer;
        snapshot.skin_input.freq_semitones = play.applied_arrange.freq_semitones;
        snapshot.audio_spectrum = play.audio.spectrum().bands();
        snapshot.play_note_graphs.clone_from(&self.note_graphs);
        refresh_play_skin_visuals(&mut snapshot, session);
        snapshot.operating_time_ms = (scene_us / 1000).min(i64::from(i32::MAX)) as i32;
        snapshot.ready_elapsed_time =
            (scene_us >= self.timing.ready_us).then_some(TimeUs(scene_us - self.timing.ready_us));
        snapshot.resources_loaded = true;
        snapshot.resource_load_progress = 1.0;
        snapshot.player_name = self.prepared.profile.display_name.clone();
        crate::screens::play_loop::apply_play_arrange_to_snapshot(
            &mut snapshot,
            &play.applied_arrange,
        );
        snapshot.target = play.target_option.as_string();
        snapshot.effective_target_name = target.map(|target| target.display_name().to_string());
        crate::screens::play_loop::apply_play_mode_to_snapshot(
            &mut snapshot,
            play.skin_attempt,
            play.score_key,
            play.practice_mode,
            play.score_save_disabled,
            session.result_assist().score_update_enabled(),
        );
        snapshot.skin_events = self.skin_events.clone();
        snapshot.fadeout_elapsed_ms = self
            .fadeout_us
            .filter(|start| scene_us >= *start)
            .map(|start| ((scene_us - start) / 1000) as i32);
        snapshot.failed_elapsed_ms = self
            .finish_us
            .filter(|_| session.state == PlayState::Failed)
            .map(|start| ((scene_us - start) / 1000) as i32);
        snapshot.music_end_elapsed_ms = self
            .finish_us
            .filter(|_| session.state != PlayState::Failed)
            .map(|start| ((scene_us - start) / 1000) as i32);
        apply_fast_slow_display_filter(
            &mut snapshot,
            self.prepared.input_judge.fast_slow_display_threshold_ms,
            self.prepared.input_judge.fast_slow_display_scope,
        );
        snapshot
    }
    pub fn estimated_exit_us(&self) -> i64 {
        self.exit_us.unwrap_or(
            self.timing.chart_zero_us
                + (self.prepared.play.session.chart.end_time.0
                    + bmz_gameplay::session::SESSION_END_MARGIN_US)
                    * 100
                    / i64::from(self.prepared.play.session.audio_clock.playback_rate_percent())
                + self.timing.finishmargin_us
                + self.fadeout_duration_us,
        )
    }
}

#[test]
fn export_duration_rejects_extreme_chart_times_before_estimation() {
    let limit = bmz_render::chart_graph::MAX_GRAPH_DURATION_US;
    assert!(check_export_duration(TimeUs(limit)).is_ok());
    assert!(check_export_duration(TimeUs(limit + 1)).is_err());
    assert!(check_export_duration(TimeUs(i64::MAX)).is_err());
}
