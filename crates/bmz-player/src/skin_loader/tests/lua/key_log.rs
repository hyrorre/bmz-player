use super::*;
use bmz_core::input::{InputDeviceKind, InputEvent, InputKind, InputSource};
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::lane::{KeyMode, Lane};
use bmz_gameplay::session::{SkinRuntimeEvent, SkinRuntimeEventKind};

#[path = "key_log/peaceful_play.rs"]
mod peaceful_play;

fn edge(
    sequence: u64,
    lane: Lane,
    kind: InputKind,
    time: i64,
    press_judgement: Option<(Judge, TimingSide)>,
) -> SkinRuntimeEvent {
    SkinRuntimeEvent {
        sequence,
        kind: SkinRuntimeEventKind::Input(InputEvent {
            time: TimeUs(time),
            source: InputSource::Replay,
            lane,
            kind,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        }),
        press_judgement,
    }
}

#[path = "key_log/analytics.rs"]
mod analytics;

fn play(
    context: &SkinContext,
    timers: &mut DynamicTimerRuntime,
    now: i64,
    events: &[SkinRuntimeEvent],
) -> Vec<String> {
    let snapshot = bmz_render::snapshot::RenderSnapshot {
        skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14),
        ),
        time: TimeUs(now),
        // An older chart snapshot at the next redraw must not move past timers.
        play_elapsed_time: TimeUs(5_000_000 + now + if now == 40_000 { 2_785 } else { 0 }),
        skin_events: events.to_vec(),
        resources_loaded: true,
        duration: TimeUs(20_000_000),
        ..Default::default()
    };
    draw_play(context, timers, snapshot)
}

fn draw_play(
    context: &SkinContext,
    timers: &mut DynamicTimerRuntime,
    snapshot: bmz_render::snapshot::RenderSnapshot,
) -> Vec<String> {
    let scene = AppSceneSnapshot::Play(snapshot);
    context.begin_frame();
    DrawPlan::from_scene_with_skin(&scene, context, timers)
        .commands
        .into_iter()
        .filter_map(|command| match command {
            DrawCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn key_log_total_reads_the_current_profile_at_ready_and_during_play() {
    let root = unique_test_dir("lua-key-log-total");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.luaskin");
    fs::write(
        &path,
        r#"
        local s = require('main_state')
        local all = s.key_log_total(0, 1)
        local today = s.key_log_total(0, 1, 'today')
        local wheel = s.key_log_total('1', '26', 'total')
        local scratch = s.key_log_total(1, 0, nil)
        assert(type(all) == 'function' and all() == 0 and today() == 0)
        assert(not pcall(s.key_log_total, 0, 1, 'Today'))
        assert(not pcall(s.key_log_total, 0, 1, false))
        assert(not pcall(s.key_log_total, 0))
        return {type=0, w=1280, h=720,
            text={
                {id='keys',size=20,value=function()
                    assert(s.key_log_total(2, 1)() == 0 and s.key_log_total(-1, 1)() == 0)
                    assert(s.key_log_total(0, -1)() == 0 and s.key_log_total(1, 27)() == 0)
                    return string.format('keys:%d:%d:%d:%d', all(), today(), wheel(), scratch())
                end},
                {id='visible',size=20,constantText='saved'}
            },
            destination={
                {id='keys',dst={{x=0,y=0,w=1200,h=20}}},
                {id='visible',draw=function() return all() > 0 end,
                    dst={{x=0,y=60,w=300,h=20}}}
            }
        }
        "#,
    )
    .unwrap();
    for mode in [bmz_skin::LuaSkinRuntimeMode::Auto, bmz_skin::LuaSkinRuntimeMode::Compat] {
        let loaded = bmz_skin::load_lua_skin_with_runtime_state(
            &path,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState { runtime_mode: mode, ..Default::default() },
        )
        .unwrap();
        let mut context = SkinContext::from_manifest_and_document(
            bmz_render::skin::default_skin_manifest(),
            loaded.document,
            [],
        );
        let adapter = Arc::new(LuaSkinDrawRuntimeAdapter::new(loaded.lua_runtime.unwrap()));
        context.set_lua_draw_runtime(Some(adapter.clone()));
        let mut timers = DynamicTimerRuntime::default();
        for (now, added) in [(-1_000_000, 0), (1_000_000, 2)] {
            let mut counts = bmz_render::snapshot::KeyPressTotals::default();
            counts.total[0][1] = 10 + added;
            counts.today[0][1] = 3 + added;
            counts.total[1][26] = u64::MAX;
            counts.total[1][0] = 11;
            let snapshot = bmz_render::snapshot::RenderSnapshot {
                skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                    bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
                ),
                time: TimeUs(now),
                play_elapsed_time: TimeUs(5_000_000 + now),
                resources_loaded: true,
                duration: TimeUs(20_000_000),
                key_press_totals: Some(Arc::new(counts)),
                ..Default::default()
            };
            let text = draw_play(&context, &mut timers, snapshot);
            let expected = format!("keys:{}:{}:2147483647:11", 10 + added, 3 + added);
            assert!(text.contains(&expected), "{mode:?}: {text:?}");
            assert!(text.iter().any(|s| s == "saved"));
        }
        // Reusing this VM without a provider must not leak another profile's data.
        timers.reset();
        let text = play(&context, &mut timers, 200_000, &[]);
        assert!(text.iter().any(|s| s == "keys:0:0:0:0"), "{mode:?}: {text:?}");
        assert!(!text.iter().any(|s| s == "saved"));
        assert_eq!(adapter.runtime.lock().unwrap().as_ref().unwrap().failure_log_count(), 0);
    }
}

#[test]
fn key_log_getters_follow_press_release_timers_and_rendered_frames() {
    use InputKind::{Press, Release};
    let root = unique_test_dir("lua-key-log");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("play.luaskin");
    fs::write(
        &path,
        r#"
        local s = require('main_state')
        local press = s.key_log_timer(0, 1, 1)
        local release = s.key_log_release_timer(0, 1, 1)
        local fast = s.key_log_count(0, 1, 'fast')
        local good = s.key_log_count(0, 1, {'pg', 'gr', 'gd'})
        local judge = s.key_log_judge(0, 1, 2)
        local scratch = s.key_log_judge(1, 0, 1)
        local defaults = {kinds='press', scale='max_lane'}
        local rate = s.key_log_rate(setmetatable({offset=2}, {__index=defaults}))
        local ratio = s.key_log_rate{side=0, offset=1, kinds='gr', of={'pg','gr'}}
        local hits, cached = s.key_log_hits(19), s.key_log_hits(19, 100)
        local interval = s.key_log_interval(0, 1)
        local chatter = s.key_log_chatter_timer(0, 1, 19)
        local invalid = s.key_log_timer(1, 1, 17)
        local off = s.timer_off_value
        assert(s.key_log_slots == 16 and press() == off and release() == off)
        assert(judge() == 0 and fast() == 0 and interval() == -2147483648)
        assert(not pcall(s.key_log_count, 0, 1, {}))
        assert(not pcall(s.key_log_count, 0, 1, 'cool'))
        assert(not pcall(s.key_log_rate, {kinds='pg'}))
        assert(not pcall(s.key_log_rate, {kinds='pg',offset=1,scale='all'}))
        return {type=0, w=1280, h=720,
            customTimers={{id=10001,timer=release}},
            text={
                {id='summary',size=20,value=function()
                    assert(invalid() == off and s.key_log_judge(1, 0, 0)() == 0)
                    assert(s.key_log_chatter_timer(0, 1, 18)() == off)
                    return string.format('log:%d:%d:%d:%d:%d:%d:%.2f:%.2f:%d:%d:%d:%d',
                        press(), s.timer(10001), fast(), good(), judge(), scratch(),
                        rate(), ratio(), hits(), cached(), interval(), chatter())
                end},
                {id='visible',size=20,constantText='pressed'}
            },
            destination={
                {id='summary',dst={{x=0,y=0,w=1200,h=20}}},
                {id='visible',timer=press,draw=function() return judge() == 2 end,
                    dst={{x=0,y=60,w=300,h=20}}}
            }
        }
    "#,
    )
    .unwrap();
    let events = [
        edge(0, Lane::Key1, Press, 1_000, Some((Judge::PGreat, TimingSide::Fast))),
        edge(1, Lane::Key1, Release, 10_000, None),
        edge(2, Lane::Key1, Press, 19_000, Some((Judge::Great, TimingSide::Fast))),
        edge(3, Lane::Key2, Press, 19_000, None),
        edge(4, Lane::Scratch2, Press, 20_000, Some((Judge::EmptyPoor, TimingSide::Slow))),
    ];
    for mode in [bmz_skin::LuaSkinRuntimeMode::Auto, bmz_skin::LuaSkinRuntimeMode::Compat] {
        let loaded = bmz_skin::load_lua_skin_with_runtime_state(
            &path,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &LuaLoadRuntimeState { runtime_mode: mode, ..Default::default() },
        )
        .unwrap();
        let mut context = SkinContext::from_manifest_and_document(
            bmz_render::skin::default_skin_manifest(),
            loaded.document,
            [],
        );
        let adapter = Arc::new(LuaSkinDrawRuntimeAdapter::new(loaded.lua_runtime.unwrap()));
        context.set_lua_draw_runtime(Some(adapter.clone()));
        let mut timers = DynamicTimerRuntime::default();
        for (time, hits, cached) in [(20_000, 3, 3), (40_000, 0, 3), (120_000, 0, 0)] {
            let text = play(&context, &mut timers, time, &events);
            let expected =
                format!("log:5001000:5010000:1:2:2:11:0.50:0.50:{hits}:{cached}:18:5019000");
            assert!(text.contains(&expected), "{mode:?}: {text:?}");
            assert!(text.iter().any(|s| s == "pressed"));
        }
        timers.reset();
        let text = play(&context, &mut timers, 120_000, &[]);
        assert!(
            text.iter().any(|s| s
                == "log:-2147483648:-2147483648:0:0:0:0:0.00:0.00:0:0:-2147483648:-2147483648"),
            "{mode:?}: {text:?}"
        );
        assert!(!text.iter().any(|s| s == "pressed"));
        assert_eq!(adapter.runtime.lock().unwrap().as_ref().unwrap().failure_log_count(), 0);
    }
}
