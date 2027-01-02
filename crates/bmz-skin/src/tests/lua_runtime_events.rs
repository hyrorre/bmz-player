//! Runtime `act`, `customEvents` and `main_state.event_exec` (beatoraja
//! `SkinLuaAccessor.loadEvent`, `CustomEvent`, `MainState.executeEvent`).

use super::*;
#[path = "lua_inference.rs"]
mod inference;
use bmz_skin_document::{
    SkinAudioActionDef, SkinAudioActionKind, SkinLuaEffect, SkinVolumeChannel, lua_act_callback_id,
};

fn load(source: &str, runtime_mode: LuaSkinRuntimeMode) -> (TestDir, LoadedSkinDocument) {
    let root = unique_test_dir("bmz-lua-runtime-events");
    fs::create_dir_all(&*root).unwrap();
    fs::write(root.join("se.wav"), b"").unwrap();
    let path = root.join("skin.luaskin");
    fs::write(&path, source).unwrap();
    let state = LuaLoadRuntimeState { runtime_mode, ..Default::default() };
    let loaded =
        load_lua_skin_with_runtime_state(&path, &BTreeMap::new(), &BTreeMap::new(), &state)
            .unwrap();
    (root, loaded)
}

fn image_act(document: &SkinDocument, id: &str) -> usize {
    let act = document.image.iter().find(|image| image.id == id).unwrap().act.unwrap();
    lua_act_callback_id(act).expect("a Lua act keeps its function")
}

fn callback(runtime: &LuaSkinRuntime, path: &str) -> usize {
    (0..runtime.callback_count()).find(|&id| runtime.callback_path(id) == Some(path)).unwrap()
}

fn frame(runtime: &mut LuaSkinRuntime, state: &TestLuaMainState) {
    runtime.begin_frame();
    runtime.advance_custom_events(state);
}

#[test]
fn play_audio_chart_records_distinguish_zero_absent_and_other_scenes() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            local lamp, bp, combo = s.clear_best, s.minbp_best, s.maxcombo_best
            local function status()
                return table.concat({tostring(lamp()), tostring(bp()), tostring(combo()),
                    tostring(s.playcount()), tostring(s.clearcount())}, ':')
            end
            return {type=0, name=status(), text={{id='status',value=status}}}
        "#,
            mode,
        );
        let empty = "nil:nil:nil:nil:nil";
        assert_eq!(loaded.document.name, empty);
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let text = callback(runtime, "$.text[1].value");
        let saved = crate::SkinChartRecords {
            clear: 8,
            min_bp: Some(0),
            max_combo: Some(846),
            play_count: 12,
            clear_count: 7,
        };
        for (records, expected) in [
            (None, empty),
            (Some(Default::default()), "0:nil:nil:0:0"),
            (Some(saved), "8:0:846:12:7"),
            (
                Some(crate::SkinChartRecords {
                    clear: 2,
                    min_bp: None,
                    max_combo: Some(0),
                    ..saved
                }),
                "2:nil:0:12:7",
            ),
            (None, empty),
        ] {
            let state = TestLuaMainState { records, ..Default::default() };
            runtime.begin_frame();
            assert_eq!(runtime.evaluate_text(text, &state).as_deref(), Some(expected), "{mode:?}");
        }
        assert_eq!(runtime.failure_log_count(), 0);
    }
}

#[test]
fn play_audio_protected_calls_cannot_be_replaced_by_their_probe_fallbacks() {
    use bmz_skin_document::mixer::{MixerEdit, MixerSettings};
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            local observe = require('timer_util').timer_observe_boolean
            return {type=0,
                value={{id='previous',value=function()
                    local ok, v = pcall(s.clear_best)
                    if ok then return v end
                    return s.number(371)
                end},{id='plain',value=function() return s.number(371) end}},
                text={{id='setter',value=function()
                    pcall(s.set_equalizer_gain, 2, 4)
                    return s.text(1)
                end}},
                destination={{id='previous',timer=observe(function()
                    local ok, v = pcall(s.equalizer_enabled)
                    if ok then return v end
                    return s.option(2)
                end)}}
            }
        "#,
            mode,
        );
        assert_eq!(loaded.dependencies.mixer, None);
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let state = TestLuaMainState {
            records: Some(crate::SkinChartRecords { clear: 8, ..Default::default() }),
            mixer: Some(MixerSettings { eq_enabled: true, ..Default::default() }),
            texts: [(1, "title".to_string())].into(),
            now_us: 200_000,
            ..Default::default()
        };
        runtime.begin_frame();
        let previous = callback(runtime, "$.value[1].value");
        assert_eq!(runtime.evaluate_number(previous, &state), Some(8.0), "{mode:?}");
        let setter = callback(runtime, "$.text[1].value");
        assert_eq!(runtime.evaluate_text(setter, &state).as_deref(), Some("title"));
        assert_eq!(runtime.take_effects(), [SkinLuaEffect::Mixer(MixerEdit::Gain(2, 4))]);
        let timer = callback(runtime, "$.destination[1].timer");
        assert_eq!(runtime.evaluate_timer(timer, &state), Some(state.now_us));
        if mode == LuaSkinRuntimeMode::Auto {
            assert!(
                !(0..runtime.callback_count())
                    .any(|id| runtime.callback_path(id) == Some("$.value[2].value"))
            );
        }
    }
}

#[test]
fn play_audio_timer_scripts_resolve_expressions_and_protected_factories_in_the_live_vm() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            local observe = require('timer_util').timer_observe_boolean
            local yes = observe(function() return s.number(30) == 0 end)
            local no = observe(function() return s.number(30) > 0 end)
            function pick()
                local ok = pcall(s.equalizer_enabled)
                return ok and yes or no
            end
            function enabled() return s.equalizer_enabled() and 0 or s.timer_off_value end
            function best() return s.clear_best() > 0 and 123 or s.timer_off_value end
            return {type=0, destination={
                {id='chosen', timer='pick()'}, {id='eq', timer='enabled()'},
                {id='best', timer='best()'}
            }}
        "#,
            mode,
        );
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let chosen = callback(runtime, "$.destination[1].timer");
        let enabled = callback(runtime, "$.destination[2].timer");
        let best = callback(runtime, "$.destination[3].timer");
        let mut state = TestLuaMainState {
            records: Some(crate::SkinChartRecords { clear: 7, ..Default::default() }),
            now_us: 200_000,
            ..Default::default()
        };
        runtime.begin_frame();
        assert_eq!(runtime.evaluate_timer(chosen, &state), Some(state.now_us), "{mode:?}");
        assert_eq!(runtime.evaluate_timer(enabled, &state), None);
        assert_eq!(runtime.evaluate_timer(best, &state), Some(123));
        state.mixer = Some(bmz_skin_document::mixer::MixerSettings {
            eq_enabled: true,
            ..Default::default()
        });
        runtime.begin_frame();
        assert_eq!(runtime.evaluate_timer(enabled, &state), Some(0));
        assert_eq!(runtime.failure_log_count(), 0);
    }
}

#[test]
fn play_audio_event_exec_and_runtime_float_cannot_be_folded_to_fallback_refs() {
    use bmz_skin_document::mixer::MixerEdit;
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            return {type=5,
                customEvents={{id=1000,action=function() s.set_equalizer_gain(0,6) end}},
                text={{id='fire',value=function() s.event_exec(1000) return s.number(30) end},
                    {id='gain',value=function()
                        local ok, value = pcall(s.float, 10)
                        if ok then return math.floor(100 * value) end
                        return s.number(30)
                    end}}
            }
        "#,
            mode,
        );
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let fire = callback(runtime, "$.text[1].value");
        let gain = callback(runtime, "$.text[2].value");
        let state = TestLuaMainState { select_panel: true, ..Default::default() };
        runtime.begin_frame();
        assert_eq!(runtime.evaluate_text(fire, &state).as_deref(), Some("0"));
        assert_eq!(runtime.evaluate_text(gain, &state).as_deref(), Some("75"));
        assert_eq!(runtime.take_effects(), [SkinLuaEffect::Mixer(MixerEdit::Gain(0, 6))]);
    }
}

#[test]
fn play_audio_select_panel_aliases_keep_non_callback_timers_and_json_refs() {
    let (root, loaded) = load(
        r#"
        local s = require('main_state')
        local observe = require('timer_util').timer_observe_boolean
        local timer = observe(function() return s.event_index(29) == 1 end)
        function makeTimer()
            return observe(function() return s.event_index(29) == 0 end)
        end
        return {type=5,
            image={{id='lamp', timer=timer}, {id='off', timer='makeTimer()'}},
            value={{id='band',value=function() return s.number(50) end}},
            destination={{id='lamp', timer=timer}, {['if']={}, values={{id='off', timer=timer}}}}
        }
    "#,
        LuaSkinRuntimeMode::Auto,
    );
    for image in &loaded.document.image {
        let image_timer = image.timer.unwrap();
        assert!(
            loaded
                .document
                .dynamic_timers
                .iter()
                .any(|timer| timer.id == image_timer && timer.observe.contains("event_index(29)"))
        );
    }
    let runtime = loaded.lua_runtime.as_ref().unwrap();
    callback(runtime, "$.destination[1].timer");
    callback(runtime, "$.destination[2].values[1].timer");
    callback(runtime, "$.value[1].value");
    let output = root.join("skin.json");
    crate::convert_lua_skin_to_json_file(
        &root.join("skin.luaskin"),
        &output,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .unwrap();
    let converted: serde_json::Value = serde_json::from_slice(&fs::read(output).unwrap()).unwrap();
    assert_eq!(converted["value"][0]["ref"], 50);
    assert_eq!(converted["image"][0]["timer"], converted["destination"][0]["timer"]);
}

#[test]
fn play_audio_mixer_updates_are_ordered_bounded_and_read_back_in_frame() {
    use bmz_skin_document::mixer::{Bus, Effect, MixerSettings};
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            local gain, param = s.equalizer_gain, s.set_effect_param
            assert(not s.set_equalizer_gain(0, 6) and gain(0) == 0)
            return {type=5, image={{id='btn',act=function()
                assert(s.equalizer_supported() and s.effect_supported())
                assert(s.equalizer_bands() == 7 and s.effect_slots() == 3)
                assert(s.equalizer_frequency(0) == 62 and s.equalizer_frequency(6) == 16000)
                assert(s.equalizer_frequency(7) == nil and gain(-1) == 0)
                assert(not s.effect_enabled(3) and s.effect_type(-1) == nil)
                assert(s.effect_target(3) == nil and s.effect_param(0,2) == nil)
                assert(not s.set_effect_enabled(-1, true))
                assert(not s.set_effect_type(0, 8) and not s.set_effect_target(2, -1))
                assert(not param(0,2,1) and not param(3,0,1))
                assert(not s.set_equalizer_gain(7, 4) and not s.set_equalizer_gain(4294967296, 9))
                assert(not pcall(s.effect_type, 'hi'))
                assert(not pcall(s.effect_param, -1, {}))
                assert(not pcall(s.set_effect_type, -1, {}))
                assert(not pcall(s.set_effect_target, -1, {}))
                assert(not pcall(param, -1, {}, 10))
                assert(gain(0) == 5 and s.set_equalizer_enabled(true))
                assert(s.reset_equalizer() and s.equalizer_enabled() and gain(0) == 0)
                assert(s.set_equalizer_gain(1,-2.5) and gain(1) == -2)
                assert(s.set_equalizer_gain(6,20) and gain(6) == 12)
                assert(s.set_equalizer_gain(0,-25) and gain(0) == -12)
                assert(s.set_effect_enabled(2, true) and s.effect_enabled(2))
                assert(s.set_effect_type(2,7) and s.effect_type(2) == 7)
                assert(s.set_effect_target(2,2) and s.effect_target(2) == 2)
                assert(param(2,0,-5) and param(2,1,120))
                assert(s.effect_param(2,0) == 0 and s.effect_param(2,1) == 100)
                assert(param(2,1,100))
            end}}, text={{id='live',value=function()
                return tostring(gain(0)) .. ':' .. tostring(s.effect_param(2,1))
            end}}}
        "#,
            mode,
        );
        let act = image_act(&loaded.document, "btn");
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let text = callback(runtime, "$.text[1].value");
        let mut mix = MixerSettings { gains: [5; 7], bypass: true, ..Default::default() };
        let state = TestLuaMainState { mixer: Some(mix), ..Default::default() };
        runtime.begin_frame();
        assert!(runtime.execute_act(act, 1, 0, &state));
        let effects = runtime.take_effects();
        assert_eq!(runtime.failure_log_count(), 0);
        assert_eq!(effects.len(), 10);
        for effect in effects {
            let SkinLuaEffect::Mixer(edit) = effect else { panic!("unexpected effect") };
            edit.apply(&mut mix);
        }
        assert!(mix.eq_enabled && mix.bypass && mix.slots[2].enabled);
        assert_eq!(mix.gains, [-12, -2, 0, 0, 0, 0, 12]);
        assert_eq!(mix.slots[2].effect, Effect::Distortion);
        assert_eq!(mix.slots[2].target, Bus::Bgm);
        assert_eq!(mix.slots[2].params, [0, 100]);
        assert_eq!(runtime.evaluate_text(text, &state).as_deref(), Some("-12:100"));
        runtime.begin_frame();
        assert_eq!(runtime.evaluate_text(text, &state).as_deref(), Some("5:50"));
    }
}

#[test]
fn play_audio_full_queue_rejects_a_write_without_changing_the_getter() {
    let (_root, mut loaded) = load(
        r#"
        local s = require('main_state')
        return {type=5, image={{id='btn',act=function()
            for i=1,256 do assert(s.set_effect_enabled(0, i%2==1)) end
            assert(not s.set_effect_enabled(0,true))
            assert(not s.effect_enabled(0))
        end}}}
    "#,
        LuaSkinRuntimeMode::Auto,
    );
    let act = image_act(&loaded.document, "btn");
    let runtime = loaded.lua_runtime.as_mut().unwrap();
    runtime.begin_frame();
    assert!(runtime.execute_act(act, 1, 0, &TestLuaMainState::default()));
    assert_eq!(runtime.take_effects().len(), 256);
    assert_eq!(runtime.failure_log_count(), 0);
}

#[test]
fn play_audio_select_buttons_and_setters_share_one_ordered_mixer() {
    use bmz_skin_document::mixer::MixerEdit;
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require("main_state")
            return {type=5, customEvents={{id=1000,action=29}},image={{id='btn',act=function()
                s.event_exec(1000)
                assert(s.equalizer_enabled() and s.event_index(29) == 1)
                assert(s.set_equalizer_enabled(false) and s.event_index(29) == 0)
                assert(s.set_equalizer_gain(0,6) and s.number(50)==6 and s.float_number(10)==0.75)
                assert(s.set_equalizer_gain(4,5) and s.number(54)==71 and s.number(93054)==5)
                assert(s.set_effect_type(0,2) and s.event_index(20)==2)
                assert(s.set_effect_param(0,0,0) and s.number(60)==0 and s.float_number(20)==0)
            end}}}
        "#,
            mode,
        );
        let act = image_act(&loaded.document, "btn");
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let state = TestLuaMainState {
            select_panel: true,
            numbers: [(54, 71), (60, 50)].into(),
            ..Default::default()
        };
        runtime.begin_frame();
        assert!(runtime.execute_act(act, 1, 0, &state), "{mode:?}");
        let effects = runtime.take_effects();
        assert!(matches!(
            effects.as_slice(),
            [
                SkinLuaEffect::Event { id: 29, .. },
                SkinLuaEffect::Mixer(MixerEdit::Equalizer(false)),
                ..
            ]
        ));
        assert_eq!(runtime.failure_log_count(), 0);
    }
}

#[test]
fn play_audio_explicit_edits_survive_guarded_select_buttons_and_lr2_aliases() {
    use bmz_skin_document::mixer::MixerEdit;
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            return {type=5, customEvents={
                {id=1000,action=15}, {id=1001,action=29}, {id=1002,action=90023}
            }, image={{id='btn',act=function()
                s.event_exec(1000)
                s.event_exec(1001)
                assert(s.equalizer_enabled() and s.set_equalizer_enabled(true))
                assert(s.set_equalizer_enabled(true))
                s.event_exec(1002)
                assert(s.effect_enabled(0) and s.event_index(23) == 1 and s.event_index(90023) == 1)
                assert(s.set_effect_enabled(0,false) and not s.effect_enabled(0))
            end}}}
        "#,
            mode,
        );
        let act = image_act(&loaded.document, "btn");
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let state = TestLuaMainState { select_panel: true, ..Default::default() };
        runtime.begin_frame();
        assert!(runtime.execute_act(act, 1, 0, &state), "{mode:?}");
        // Opening a folder (15) can block subsequent button events. Even if the
        // predicted value matches, the first absolute edit must reach the app.
        assert!(matches!(
            runtime.take_effects().as_slice(),
            [
                SkinLuaEffect::Event { id: 15, .. },
                SkinLuaEffect::Event { id: 29, .. },
                SkinLuaEffect::Mixer(MixerEdit::Equalizer(true)),
                SkinLuaEffect::Event { id: 90023, .. },
                SkinLuaEffect::Mixer(MixerEdit::Enabled(0, false)),
            ]
        ));
        assert_eq!(runtime.failure_log_count(), 0);
    }
}

#[test]
fn play_audio_observed_mixer_predicate_stays_live() {
    use bmz_skin_document::mixer::MixerSettings;
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            local observe = require('timer_util').timer_observe_boolean
            return {type=5, destination={{id="live",timer=observe(function()
                return s.option(2) and not s.equalizer_enabled()
            end)}}}
        "#,
            mode,
        );
        assert_eq!(loaded.dependencies.mixer, None);
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let timer = callback(runtime, "$.destination[1].timer");
        let mut state =
            TestLuaMainState { options: [(2, true)].into(), now_us: 200_000, ..Default::default() };
        runtime.begin_frame();
        assert_eq!(runtime.evaluate_timer(timer, &state), Some(200_000), "{mode:?}");
        state.mixer = Some(MixerSettings { eq_enabled: true, ..Default::default() });
        state.now_us += 100_000;
        runtime.begin_frame();
        assert_eq!(runtime.evaluate_timer(timer, &state), None, "{mode:?}");
    }
}

#[test]
fn scoring_rule_acts_and_custom_events_preserve_click_direction() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            return {type=7,
                customEvents={{id=1000,action=345},{id=1001,action="scoring_rule"}},
                image={{id='rule',act="scoring_rule"},{id='custom',act=function(a,b)
                    s.event_exec(1000,a,b)
                    s.event_exec(1001,-a,b)
                    s.event_exec(345,a,b) -- direct builtin calls are not custom events
                end}},
                imageset={{id='cycle',act="scoring_rule",ref=345,images={'rule'}}},
                destination={{id='rule',act="scoring_rule",dst={{x=0,y=0,w=10,h=10}}}}}
            "#,
            mode,
        );
        assert_eq!(loaded.document.image[0].act, Some(345));
        assert_eq!(loaded.document.imageset[0].act, Some(345));
        assert_eq!(loaded.document.imageset[0].ref_id, 345);
        let bmz_skin_document::DestinationListEntry::Single(destination) =
            &loaded.document.destination[0]
        else {
            panic!("expected one scoring rule button");
        };
        assert_eq!(destination.act, Some(345));
        let act = image_act(&loaded.document, "custom");
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        runtime.begin_frame();
        assert!(runtime.execute_act(act, -1, 0, &TestLuaMainState::default()));
        assert_eq!(
            runtime.take_effects(),
            [
                SkinLuaEffect::Event { id: 345, arg1: -1, arg2: 0 },
                SkinLuaEffect::Event { id: 345, arg1: 1, arg2: 0 },
            ]
        );
    }
}

#[test]
fn native_result_panel_keeps_stateful_and_parameterized_integer_actions() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local visible = false
            return {type=7, resultPanel={},
                image={
                    {id='btn',act=function() visible=not visible; return visible and 1 or 0 end},
                    {id='arg',act=function(x) return x and 19 or 90 end},
                    {id='args',act=function(...) return (...) or 90 end},
                    {id='fixed',act=function() return 90 end}},
                text={{id='status',value=function() return tostring(visible) end}}}
        "#,
            mode,
        );
        let act = image_act(&loaded.document, "btn");
        image_act(&loaded.document, "arg");
        image_act(&loaded.document, "args");
        assert_eq!(loaded.document.image[3].act, Some(90));
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let status = callback(runtime, "$.text[1].value");
        let state = TestLuaMainState::default();
        for expected in ["true", "false"] {
            runtime.begin_frame();
            assert!(runtime.execute_act(act, 1, 0, &state));
            assert_eq!(runtime.evaluate_text(status, &state).as_deref(), Some(expected));
        }
    }
}

#[test]
fn slider_event_receives_a_float_and_preserves_closure_state() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            local position = 0
            return {type=5, slider={{id='drag', range=100, value=function() return position end,
                event=function(value)
                    assert(math.type(value) == 'float')
                    position = value
                    s.set_volume_key(value)
                end}}, text={{id='position', value=function() return tostring(position) end}}}
        "#,
            mode,
        );
        assert!(
            !loaded
                .warnings
                .iter()
                .any(|warning| warning.message.contains("unsupported field `event`"))
        );
        let writer = lua_act_callback_id(loaded.document.slider[0].event.unwrap()).unwrap();
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let text = callback(runtime, "$.text[1].value");
        let state = TestLuaMainState::default();
        assert!(!runtime.execute_act(writer, 1, 0, &state));
        assert!(!runtime.execute_float_writer(writer, f32::NAN, &state));
        assert!(runtime.execute_float_writer(writer, 0.375, &state));
        assert_eq!(runtime.evaluate_text(text, &state).as_deref(), Some("0.375"));
        assert_eq!(
            runtime.take_effects(),
            [SkinLuaEffect::SetVolume { channel: SkinVolumeChannel::Key, value: 0.375 }]
        );
        assert_eq!(runtime.failure_log_count(), 0);
    }
}

#[test]
fn string_act_and_timer_properties_share_the_clean_runtime_vm() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            local opened, ticks = false, 0
            function switchMenu() opened = not opened end
            function timerValue() return opened and s.time() - 250000 or s.timer_off_value end
            function update() ticks = ticks + 1; return 0 end
            return {type=5, customTimers={{id=10001, timer='update'}},
                image={{id='btn', act='switchMenu()'}},
                destination={{id='panel', timer='timerValue', dst={{x=0,y=0,w=10,h=10}}}},
                text={{id='ticks', value=function() return tostring(ticks) end}}}
        "#,
            mode,
        );
        let act = image_act(&loaded.document, "btn");
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let timer = callback(runtime, "$.destination[1].timer");
        let ticks = callback(runtime, "$.text[1].value");
        let state = TestLuaMainState { now_us: 5_000_000_000, ..Default::default() };
        assert_eq!(runtime.evaluate_timer(timer, &state), None);
        runtime.begin_frame();
        runtime.advance_custom_timers(&state);
        assert_eq!(runtime.evaluate_text(ticks, &state).as_deref(), Some("1"));
        assert!(runtime.execute_act(act, 1, 0, &state));
        assert_eq!(runtime.evaluate_timer(timer, &state), Some(4_999_750_000));
        assert_eq!(runtime.failure_log_count(), 0);
    }
}

#[test]
fn act_function_runs_in_the_runtime_vm_with_click_arguments() {
    let (_root, mut loaded) = load(
        r#"
        local s = require('main_state')
        local opened = false
        local last = 'none'
        return {type=0,
            image={{id='btn', src=0, x=0, y=0, w=1, h=1,
                act=function(a, b) opened = not opened; last = a .. ':' .. b end}},
            destination={{id='btn', dst={{x=0, y=0, w=1, h=1}}},
                {id='panel', draw=function() return opened end, dst={{x=0, y=0, w=1, h=1}}}},
            text={{id='last', value=function() return last end}}}
        "#,
        LuaSkinRuntimeMode::Compat,
    );
    let act = image_act(&loaded.document, "btn");
    let runtime = loaded.lua_runtime.as_mut().unwrap();
    let draw = callback(runtime, "$.destination[2].draw");
    let text = callback(runtime, "$.text[1].value");
    let state = TestLuaMainState::default();
    assert!(!runtime.evaluate_draw(draw, &state));
    assert!(runtime.execute_act(act, -1, 0, &state));
    // The click mutates the same closure state the draw callbacks read.
    assert!(runtime.evaluate_draw(draw, &state));
    assert_eq!(runtime.evaluate_text(text, &state).as_deref(), Some("-1:0"));
    assert!(runtime.execute_act(act, 1, 0, &state));
    assert!(!runtime.evaluate_draw(draw, &state));
    // Only act callbacks run from a click.
    assert!(!runtime.execute_act(draw, 1, 0, &state));
    assert_eq!(runtime.failure_log_count(), 0);
}

#[test]
fn custom_events_follow_condition_interval_and_event_exec() {
    let (_root, mut loaded) = load(
        r#"
        local s = require('main_state')
        local count = 0
        local nested = 0
        local log = {}
        return {type=0,
            customEvents={
                {id=1000, action=function() count = count + 1 end,
                    condition=function() return s.option(900) end, minInterval=100},
                {id=1001, action=function(a, b) table.insert(log, a .. ':' .. b) end},
                {id=1002, action=17},
                {id=1003, action=function() nested = nested + 1; s.event_exec(1003) end},
            },
            image={{id='btn', src=0, x=0, y=0, w=1, h=1, act=function(a)
                s.event_exec(1001, a, 7); s.event_exec(1002, 3, 4); s.event_exec(17); s.event_exec(1003)
            end}},
            text={{id='state', value=function()
                return count .. '/' .. table.concat(log, ',') .. '/' .. nested
            end}}}
        "#,
        LuaSkinRuntimeMode::Compat,
    );
    let act = image_act(&loaded.document, "btn");
    let runtime = loaded.lua_runtime.as_mut().unwrap();
    let text = callback(runtime, "$.text[1].value");
    assert!(runtime.has_custom_events());
    let at = |now_us, enabled| TestLuaMainState {
        now_us,
        options: BTreeMap::from([(900, enabled)]),
        ..Default::default()
    };
    frame(runtime, &at(0, true));
    // Once per frame, then the 100 ms minimum interval.
    runtime.advance_custom_events(&at(0, true));
    frame(runtime, &at(50_000, true));
    assert_eq!(runtime.evaluate_text(text, &at(50_000, true)).as_deref(), Some("1//0"));
    frame(runtime, &at(100_000, true));
    frame(runtime, &at(300_000, false));
    assert_eq!(runtime.evaluate_text(text, &at(300_000, false)).as_deref(), Some("2//0"));

    assert!(runtime.execute_act(act, 5, 0, &at(400_000, false)));
    // event_exec runs custom events synchronously with its arguments, sends
    // built-in actions to the app and ignores other IDs. Recursion stops at the
    // nesting limit (the act itself is the first level).
    assert_eq!(runtime.evaluate_text(text, &at(400_000, false)).as_deref(), Some("2/5:7/15"));
    assert_eq!(runtime.take_effects(), vec![SkinLuaEffect::Event { id: 17, arg1: 3, arg2: 4 }]);
    assert!(runtime.take_effects().is_empty());
    assert_eq!(runtime.failure_log_count(), 1);
}

#[test]
fn audio_and_volume_effects_come_from_events_and_volume_reads_are_live() {
    let (root, mut loaded) = load(
        r#"
        local s = require('main_state')
        local timer_util = require('timer_util')
        return {type=7,
            customEvents={{id=1000, action=function() s.audio_play('se.wav', 0.5) end,
                condition=function() return timer_util.is_timer_on(s.timer(2)) end}},
            image={{id='btn', src=0, x=0, y=0, w=1, h=1, act=function()
                s.event_exec(1000); s.audio_loop('se.wav', 3); s.audio_stop('se.wav')
                s.audio_play('missing.wav'); s.set_volume_sys(0.25)
            end}},
            destination={{id='noisy', draw=function() s.audio_play('se.wav'); return true end,
                dst={{x=0, y=0, w=1, h=1}}}},
            text={{id='volume', value=function() return tostring(s.volume_sys()) end},
                {id='key', value=function() return tostring(s.volume_key()) end}}}
        "#,
        LuaSkinRuntimeMode::Compat,
    );
    // The timer-triggered sound stays declarative and is not updated at runtime.
    assert_eq!(loaded.document.custom_events.len(), 1);
    assert_eq!(loaded.document.custom_events[0].timer, 2);
    let act = image_act(&loaded.document, "btn");
    let runtime = loaded.lua_runtime.as_mut().unwrap();
    assert!(!runtime.has_custom_events());
    let draw = callback(runtime, "$.destination[1].draw");
    let text = callback(runtime, "$.text[1].value");
    let state =
        TestLuaMainState { numbers: BTreeMap::from([(57, 40), (58, 58)]), ..Default::default() };
    assert!(runtime.evaluate_draw(draw, &state));
    assert!(runtime.take_effects().is_empty(), "draw callbacks never play sounds");
    assert!(runtime.execute_act(act, 1, 0, &state));
    // The app gets the checked file, not the skin-relative name.
    let path = crate::path_context::canonicalize_skin_path(&root.join("se.wav")).unwrap();
    let path = path.to_string_lossy().into_owned();
    let audio = |action, volume| {
        SkinLuaEffect::Audio(SkinAudioActionDef { action, path: path.clone(), volume })
    };
    assert_eq!(
        runtime.take_effects(),
        vec![
            audio(SkinAudioActionKind::Play, 0.5),
            // beatoraja clamps the volume to 0..=2.
            audio(SkinAudioActionKind::Loop, 2.0),
            audio(SkinAudioActionKind::Stop, 1.0),
            SkinLuaEffect::SetVolume { channel: SkinVolumeChannel::System, value: 0.25 },
        ]
    );
    // The missing file is reported once and skipped.
    assert_eq!(runtime.failure_log_count(), 1);
    // A volume set this frame reads back at once, like beatoraja's config.
    let key = callback(runtime, "$.text[2].value");
    assert_eq!(runtime.evaluate_text(text, &state).as_deref(), Some("0.25"));
    assert_eq!(runtime.evaluate_text(key, &state).as_deref(), Some("0.58"));
    // From the next frame on, the state carries what the app applied.
    runtime.begin_frame();
    assert_eq!(runtime.evaluate_text(text, &state).as_deref(), Some("0.4"));
}

#[test]
fn runtime_vm_is_built_only_for_events_that_need_it() {
    let (_root, declarative) = load(
        r#"
        local s = require('main_state')
        local timer_util = require('timer_util')
        return {type=7, customEvents={{id=1000, action=function() s.audio_play('se.wav') end,
            condition=function() return timer_util.is_timer_on(s.timer(2)) end}}}
        "#,
        LuaSkinRuntimeMode::Auto,
    );
    assert!(declarative.lua_runtime.is_none());
    assert!(!declarative.dependencies.opaque);

    let (_root, observed) = load(
        r#"
        local s = require('main_state')
        local fired = false
        return {type=0, customEvents={{id=1000, action=function() fired = true end,
            condition=function() return s.option(900) end}}}
        "#,
        LuaSkinRuntimeMode::Auto,
    );
    let runtime = observed.lua_runtime.expect("observed customEvents need the runtime VM");
    assert!(runtime.has_custom_events());
    assert!(observed.dependencies.opaque);
}

#[test]
fn numeric_custom_event_actions_chain_synchronously_and_bound_cycles() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s = require('main_state')
            local count, last = 0, ''
            return {type=5, customEvents={
                {id=1000, action=1001},
                {id=1001, action=function(a,b)
                    count=count+1; last=a..':'..b; s.audio_play('se.wav')
                end},
                {id=1002, action=1003}, {id=1003, action=1002},
                {id=1004, action=17}},
                image={{id='btn', src=0, x=0, y=0, w=1, h=1, act=function(a,b)
                    s.event_exec(1000,a,b); s.event_exec(1002); s.event_exec(1004,a,b)
                end}},
                text={{id='log', value=function() return count..':'..last end}}}
            "#,
            mode,
        );
        let act = image_act(&loaded.document, "btn");
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let text = callback(runtime, "$.text[1].value");
        let state = TestLuaMainState::default();
        for (count, arg1, arg2) in [(1, -3, 7), (2, 5, 9)] {
            runtime.begin_frame();
            assert!(runtime.execute_act(act, arg1, arg2, &state));
            assert_eq!(
                runtime.evaluate_text(text, &state).unwrap(),
                format!("{count}:{arg1}:{arg2}"),
                "{mode:?}"
            );
            let effects = runtime.take_effects();
            assert!(matches!(
                effects.as_slice(),
                [SkinLuaEffect::Audio(_), SkinLuaEffect::Event { id: 17, .. }]
            ));
            assert_eq!(effects[1], SkinLuaEffect::Event { id: 17, arg1, arg2 });
            assert_eq!(
                runtime.failure_log_count(),
                1,
                "cycles fail once and leave the depth restored"
            );
        }
    }
}

#[test]
fn timer_audio_events_use_runtime_without_a_declarative_scene_trigger() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        for skin_type in [0, 5, 6, 7, 15] {
            for timer in [1, 2, 10001] {
                if matches!(skin_type, 7 | 15) && timer == 2 {
                    continue;
                }
                let (_root, mut loaded) = load(
                    &format!(
                        r#"
                        local s=require('main_state')
                        local t=require('timer_util')
                        return {{type={skin_type}, customEvents={{{{id=1000,
                            condition=function() return t.is_timer_on(s.timer({timer})) end,
                            action=function() s.audio_play('se.wav') end}}}}}}
                    "#
                    ),
                    mode,
                );
                assert_eq!(loaded.document.custom_events[0].timer, timer);
                let runtime = loaded.lua_runtime.as_mut().unwrap_or_else(|| {
                    panic!("type={skin_type}, timer={timer}, mode={mode:?} needs a runtime")
                });
                let state =
                    TestLuaMainState { timers: BTreeMap::from([(timer, 0)]), ..Default::default() };
                runtime.begin_frame();
                runtime.advance_custom_timers(&state);
                runtime.advance_custom_events(&state);
                assert!(matches!(runtime.take_effects().as_slice(), [SkinLuaEffect::Audio(_)]));
                runtime.advance_custom_events(&state);
                assert!(runtime.take_effects().is_empty(), "update only once in a frame");
                assert_eq!(runtime.failure_log_count(), 0);
            }
        }
    }
}

#[test]
fn result_fadeout_audio_keeps_its_single_declarative_trigger() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        for skin_type in [7, 15] {
            let (_root, loaded) = load(
                &format!(
                    r#"
                    local s=require('main_state')
                    local t=require('timer_util')
                    return {{type={skin_type}, customEvents={{{{id=1000,
                        condition=function() return t.is_timer_on(s.timer(2)) end,
                        action=function() s.audio_play('se.wav') end}}}}}}
                "#
                ),
                mode,
            );
            assert!(loaded.lua_runtime.is_none());
            assert!(!loaded.dependencies.opaque);
            assert_eq!(loaded.document.custom_events[0].timer, 2);
            assert_eq!(loaded.document.custom_events[0].audio_actions.len(), 1);
        }
    }
}

#[test]
fn custom_event_conditions_run_during_intervals_and_recheck_nested_execution() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s=require('main_state')
            local checks, fires=0,0
            return {type=5,customEvents={{id=1000,minInterval=100,
                condition=function()
                    checks=checks+1
                    if s.option(901) then s.event_exec(1000) end
                    return s.option(900)
                end,
                action=function() fires=fires+1 end}},
                text={{id='counts',value=function() return checks..':'..fires end}}}
            "#,
            mode,
        );
        let runtime = loaded.lua_runtime.as_mut().unwrap();
        let text = callback(runtime, "$.text[1].value");
        for (now_us, nested, expected) in [
            (0, false, "1:1"),
            (50_000, false, "2:1"),
            (100_000, false, "3:2"),
            (150_000, true, "4:3"),
            (250_000, true, "5:4"),
        ] {
            let state = TestLuaMainState {
                now_us,
                options: BTreeMap::from([(900, true), (901, nested)]),
                ..Default::default()
            };
            frame(runtime, &state);
            assert_eq!(runtime.evaluate_text(text, &state).as_deref(), Some(expected), "{mode:?}");
        }
        assert_eq!(runtime.failure_log_count(), 0);
    }
}
