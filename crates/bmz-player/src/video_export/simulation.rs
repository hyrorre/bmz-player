use super::*;
use crate::{
    screens::play_snapshot::*,
    system_sound::{SoundSetSelection, SoundType},
};
use bmz_audio::{
    clock::AudioClock,
    queue::{ScheduledSound, ScheduledSoundQueue},
};
use bmz_core::ids::SoundId;
use bmz_gameplay::session::{PlayState, advance_offline_session_frame};
use std::collections::HashMap;

const PCM_BLOCK_FRAMES: usize = 4096;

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
    target_note_count: u32,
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
        let config = &prepared.profile.system_sound;
        let bgm_root = paths
            .resolve_optional_path_ref(&config.bgm_dir)?
            .and_then(|path| crate::system_sound::scan_bgm_sound_sets(&path).into_iter().next());
        let selection = SoundSetSelection {
            allowed_roots: [&config.bgm_dir, &config.se_dir, &config.default_sound_dir]
                .into_iter()
                .map(|path| paths.resolve_optional_path_ref(path))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect(),
            bgm_dir: bgm_root.as_ref().map(|root| root.dir.clone()),
            bgm_variant_dir: bgm_root.and_then(|root| root.variants.into_iter().next()),
            se_dir: paths.resolve_optional_path_ref(&config.se_dir)?.and_then(|p| {
                crate::system_sound::scan_sound_sets(&p, "clear.wav").into_iter().next()
            }),
            default_dir: paths.resolve_optional_path_ref(&config.default_sound_dir)?,
        };
        let mut sounds = HashMap::new();
        use bmz_audio::loader::SampleLoader;
        let mut loader = bmz_audio::ffmpeg_loader::FfmpegSampleLoader::default();
        let candidates_by_type = selection.candidates_for_all();
        for (index, (kind, candidates)) in
            SoundType::ALL.into_iter().zip(candidates_by_type).enumerate()
        {
            // 動画出力はPlayだけを描画するため、RESULT専用BGMはロードしない。
            if kind.is_result_bgm() {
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
        let target_note_count =
            bmz_gameplay::score::scored_note_count(&prepared.play.session.chart);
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
            target_note_count,
        };
        let volume = result.system_volume();
        result.skin_audio.start_scene(result.system_bgm_volume(), volume);
        Ok(result)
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
        // The live scratch accumulator consumes whole milliseconds. Preserve its
        // fractional interval when the offline owner ticks at audio-sample rate.
        let scratch_anchor = session.scratch_angle_last_render_at;
        let previous_chart =
            session.chart.metadata.conditional.is_some().then(|| session.chart.clone());
        let frame = advance_offline_session_frame(session, &mut self.queue);
        if previous_chart.is_some_and(|before| !std::sync::Arc::ptr_eq(&before, &session.chart)) {
            self.target_note_count = bmz_gameplay::score::scored_note_count(&session.chart);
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
        if let Some(anchor) = scratch_anchor
            && session.audio_clock.now().0 - anchor.0 < 1000
        {
            session.scratch_angle_last_render_at = Some(anchor);
        }
        let play_finished = self.finish_us.is_none()
            && matches!(frame.state, PlayState::Finished | PlayState::Failed);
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
            self.prepared.play.audio.set_sound_volume(id, volume);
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
                        let session = &mut self.prepared.play.session;
                        session.audio_mix =
                            crate::config::play::audio_mix_from_profile_with_chart_gain(
                                profile,
                                session.audio_mix.chart_normalization_gain,
                            );
                    }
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
            play.target_option.resolve_local_target(self.target_note_count, self.prepared.best)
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
        snapshot.target = play.target_option.as_string();
        snapshot.effective_target_name = target.map(|target| target.display_name().to_string());
        snapshot.skin_attempt = play.skin_attempt;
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
            self.prepared.profile.judge.fast_slow_display_threshold_ms,
            self.prepared.profile.judge.fast_slow_display_scope,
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
