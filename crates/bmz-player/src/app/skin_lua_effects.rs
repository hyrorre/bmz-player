use super::*;
use crate::config::profile_config::AudioMixConfig;
use crate::skin_audio::SkinAudioRuntime;
use bmz_render::skin::{SkinAudioActionDef, SkinLuaEffect, SkinVolumeChannel};

/// Lua `audio_*` of the Select / Decide / Play skins. The Result skin uses
/// `result_skin_audio`, which also holds its declarative sounds.
#[derive(Default)]
pub(super) struct SkinLuaAudio {
    select: Option<SkinAudioRuntime>,
    decide: Option<SkinAudioRuntime>,
    play: Option<SkinAudioRuntime>,
    /// The scene whose skin last applied effects; its loops stop when it changes.
    scene: Option<SkinRuntimeScene>,
}

impl SkinLuaAudio {
    fn slot(&mut self, scene: SkinRuntimeScene) -> Option<&mut Option<SkinAudioRuntime>> {
        match scene {
            SkinRuntimeScene::Select => Some(&mut self.select),
            SkinRuntimeScene::Decide => Some(&mut self.decide),
            SkinRuntimeScene::Play => Some(&mut self.play),
            SkinRuntimeScene::Result => None,
        }
    }

    /// The scene's skin was replaced; the sounds its Lua VM started stop.
    pub(super) fn reset(&mut self, scene: SkinRuntimeScene) {
        if let Some(slot) = self.slot(scene) {
            *slot = None;
        }
    }
}

impl WinitApp {
    /// Apply the active skin's queued effects after all frame callbacks finish.
    pub(super) fn apply_skin_lua_effects(&mut self, scene_kind: AppSceneKind) {
        let effects = self.renderer.take_skin_lua_effects(skin_runtime_scene(scene_kind));
        self.apply_skin_lua_effect_batch(scene_kind, effects);
    }

    fn apply_skin_lua_effect_batch(
        &mut self,
        scene_kind: AppSceneKind,
        effects: Vec<SkinLuaEffect>,
    ) {
        let scene = skin_runtime_scene(scene_kind);
        self.track_skin_lua_audio_scene(scene);
        let mut audio_started = false;
        // An intervening event may save the whole profile or sync audio. Keep
        // intermediate mixer values private until all clicks and edits are applied.
        let mixer_before = self.boot.profile_config.audio_mix.mixer;
        let mut mixer = mixer_before;
        for effect in effects {
            match effect {
                SkinLuaEffect::Event { id, arg1, arg2: _ } => {
                    if scene_kind == AppSceneKind::Select
                        && let Some(button) = bmz_render::skin::mixer::panel_button_id(id)
                    {
                        if !self.select_skin_event_blocked() {
                            bmz_render::skin::mixer::click(&mut mixer, button, arg1);
                        }
                    } else {
                        self.execute_skin_lua_event(scene, id, arg1);
                    }
                }
                SkinLuaEffect::Audio(action) => {
                    audio_started |= self.run_skin_lua_audio(scene, &action);
                }
                SkinLuaEffect::SetVolume { channel, value } => self.set_skin_volume(channel, value),
                SkinLuaEffect::Mixer(edit) => edit.apply(&mut mixer),
            }
        }
        if mixer != mixer_before {
            self.boot.profile_config.audio_mix.mixer = mixer;
            self.apply_skin_mixer_change(Some(scene_kind));
        }
        if audio_started {
            self.start_audio_output_stream();
        }
    }

    /// beatoraja's system / key / BGM volume from a skin (Lua `set_volume_*` or
    /// the Select volume sliders 17..=19). It is saved with the profile like the
    /// other Select settings.
    pub(super) fn set_skin_volume(&mut self, channel: SkinVolumeChannel, value: f32) {
        if set_audio_mix_volume(&mut self.boot.profile_config.audio_mix, channel, value) {
            self.sync_realtime_profile_settings();
            tracing::info!(?channel, value, "skin changed the volume");
        }
    }

    /// A `customEvents` action given as a built-in event ID, executed like the
    /// same event from a click in that scene.
    fn execute_skin_lua_event(&mut self, scene: SkinRuntimeScene, id: i32, arg1: i32) {
        match scene {
            SkinRuntimeScene::Select => self.execute_select_skin_event(id, arg1),
            SkinRuntimeScene::Result => self.execute_result_skin_event(id, arg1),
            SkinRuntimeScene::Decide | SkinRuntimeScene::Play => {
                if !self.try_skin_display_event(id) {
                    tracing::debug!(
                        id,
                        ?scene,
                        "Lua custom event action has no built-in event here"
                    );
                }
            }
        }
    }

    fn run_skin_lua_audio(&mut self, scene: SkinRuntimeScene, action: &SkinAudioActionDef) -> bool {
        let (bgm_volume, se_volume) = self.result_skin_audio_volumes();
        let runtime = match self.audio.skin_lua_audio.slot(scene) {
            Some(slot) => {
                let Some(system_audio) = &self.audio.system_audio else { return false };
                slot.get_or_insert_with(|| SkinAudioRuntime::for_lua(system_audio.engine(), scene))
            }
            None => match self.result.result_skin_audio.as_mut() {
                Some(runtime) => runtime,
                None => return false,
            },
        };
        runtime.run_lua_action(action, bgm_volume, se_volume)
    }

    /// Loops a skin started end with its scene; one-shot sounds play out.
    fn track_skin_lua_audio_scene(&mut self, scene: SkinRuntimeScene) {
        let Some(previous) = self.audio.skin_lua_audio.scene.replace(scene) else { return };
        if previous == scene {
            return;
        }
        let runtime = match self.audio.skin_lua_audio.slot(previous) {
            Some(slot) => slot.as_mut(),
            None => self.result.result_skin_audio.as_mut(),
        };
        if let Some(runtime) = runtime {
            runtime.stop_loops();
        }
    }
}

pub(super) fn skin_runtime_scene(scene_kind: AppSceneKind) -> SkinRuntimeScene {
    match scene_kind {
        AppSceneKind::Select => SkinRuntimeScene::Select,
        AppSceneKind::Decide => SkinRuntimeScene::Decide,
        AppSceneKind::Play => SkinRuntimeScene::Play,
        AppSceneKind::Result => SkinRuntimeScene::Result,
    }
}

pub(super) fn skin_runtime_scene_for_kind(kind: SkinKind) -> SkinRuntimeScene {
    match kind {
        SkinKind::Select => SkinRuntimeScene::Select,
        SkinKind::Decide => SkinRuntimeScene::Decide,
        SkinKind::Play => SkinRuntimeScene::Play,
        SkinKind::Result => SkinRuntimeScene::Result,
    }
}

/// beatoraja's system volume is BMZ's master volume. Returns whether it changed.
pub(crate) fn set_audio_mix_volume(
    mix: &mut AudioMixConfig,
    channel: SkinVolumeChannel,
    value: f32,
) -> bool {
    let value = volume_f32_to_unit(value);
    let volume = match channel {
        SkinVolumeChannel::System => &mut mix.master_volume,
        SkinVolumeChannel::Key => &mut mix.key_volume,
        SkinVolumeChannel::Bgm => &mut mix.bgm_volume,
    };
    std::mem::replace(volume, value) != value
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
#[test]
#[ignore = "requires an isolated Winit event loop and a CPAL output device; run alone"]
fn play_audio_lua_syncs_the_final_mixer_without_saving_transient_viewer_edits() {
    use bmz_render::skin::mixer::MixerEdit;
    #[cfg(target_os = "windows")]
    use winit::platform::windows::EventLoopBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use winit::platform::x11::EventLoopBuilderExtX11;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let path = boot.profile_paths.profile_toml.clone();
    let before = std::fs::read(&path).unwrap();
    let output = AudioRuntime::open(&boot.app_config.audio).unwrap();
    output.play().unwrap();
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        Some(output.clone()),
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    assert!(app.viewer_mode && !app.viewer_resident);
    let edit = |change| SkinLuaEffect::Mixer(change);
    app.apply_skin_lua_effect_batch(AppSceneKind::Play, vec![edit(MixerEdit::Gain(0, 6))]);
    assert_eq!(output.applied_mixer().gains[0], 6);
    app.apply_skin_lua_effect_batch(
        AppSceneKind::Play,
        vec![
            edit(MixerEdit::Equalizer(true)),
            SkinLuaEffect::SetVolume { channel: SkinVolumeChannel::System, value: 0.25 },
            edit(MixerEdit::Equalizer(false)),
        ],
    );
    assert!(!output.applied_mixer().eq_enabled);
    assert_eq!(output.applied_mixer(), app.boot.profile_config.audio_mix.mixer);
    assert!(app.select.detail_options.mixer_changed_at.is_none());
    app.flush_select_slider_saves();
    app.jobs.config_saver.flush();
    assert_eq!(std::fs::read(&path).unwrap(), before);

    app.viewer_mode = false;
    app.viewer_waiting = false;
    let scene = app.current_scene_kind();
    app.apply_skin_lua_effect_batch(scene, vec![edit(MixerEdit::Param(2, 1, 94))]);
    assert_eq!(output.applied_mixer().slots[2].params[1], 94);
    let (at, origin) = app.select.detail_options.mixer_changed_at.as_mut().unwrap();
    assert_eq!(*origin, Some(scene));
    *at -= Duration::from_secs(1);
    app.flush_select_slider_saves();
    app.jobs.config_saver.flush();
    let saved = crate::config::load::load_profile_config(&path).unwrap();
    assert_eq!(saved.audio_mix.mixer, output.applied_mixer());
    // Button 344 saves the profile immediately. Neither it nor the idle save
    // should observe an intermediate EQ value that the last setter cancels.
    let event = |id| SkinLuaEffect::Event { id, arg1: 1, arg2: 0 };
    for enable in [edit(MixerEdit::Equalizer(true)), event(29), event(90029)] {
        let previous = app.boot.profile_config.rival.chart_replication_mode;
        app.apply_skin_lua_effect_batch(
            AppSceneKind::Select,
            vec![enable, event(344), edit(MixerEdit::Equalizer(false))],
        );
        let saved = crate::config::load::load_profile_config(&path).unwrap();
        assert_ne!(saved.rival.chart_replication_mode, previous);
        assert!(!saved.audio_mix.mixer.eq_enabled);
        assert!(!output.applied_mixer().eq_enabled);
        assert!(app.select.detail_options.mixer_changed_at.is_none());
    }
    app.prepare_for_process_exit(false, "Lua mixer test");
}
