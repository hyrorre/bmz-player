use super::*;

#[test]
fn key_log_density_handles_and_adapters_track_the_current_play_only() {
    let root = unique_test_dir("lua-density");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("density.luaskin");
    fs::write(
        &path,
        r#"
        local s = require('main_state')
        local function inherited(opts) return setmetatable({}, {__index=opts}) end
        local d = s.key_log_density(inherited{offset=1})
        local smooth = s.key_log_density{kind='smooth', offset=1}
        local corrected = s.key_log_density{kind='corrected', offset=1, delay_ms=200}
        local other = s.key_log_density{side=1, tau_ms=500}
        local t = s.key_log_trend(inherited{density=d,samples=4,interval_ms=10})
        local r = s.key_log_renda(inherited{min=1,max=10,fineness=5})
        assert(type(d)=='userdata' and type(t)=='userdata' and type(r)=='userdata')
        assert(s.key_log_trend_size(t)==4 and s.key_log_renda_size(r)==46)
        assert(not pcall(s.key_log_density, {kind='fast'}))
        assert(not pcall(s.key_log_density, {tau_ms=0/0}))
        assert(not pcall(s.key_log_float, r))
        assert(not pcall(s.key_log_trend, {density=r}))
        assert(not pcall(s.key_log_trend, {density=d, samples=2147483647}))
        assert(not pcall(s.key_log_renda, {min=-2147483648, max=2147483647, fineness=2147483647}))
        assert(not pcall(s.key_log_int, d, 'half'))
        assert(not pcall(s.key_log_value_timer, 1, 1))
        local instant = s.key_log_float(d)
        local scale = s.key_log_float(d, 0.1, -0.5, 0.05)
        local peak = s.key_log_float(s.key_log_density_peak(d))
        local prior = s.key_log_float(s.key_log_density_after_press(d,1,7))
        local whole, frac = s.key_log_int(d), s.key_log_int(d,'frac',2)
        local timer = s.key_log_value_timer(d,1000)
        local latest = s.key_log_float(s.key_log_trend_sample(t,4))
        local max = s.key_log_float(s.key_log_trend_max(t))
        local avg = s.key_log_float(s.key_log_trend_avg(t))
        local updated = s.key_log_trend_max_updated(t)
        local bin = s.key_log_int(s.key_log_renda_bin(r,46))
        local rate = s.key_log_float(s.key_log_renda_rate(r,46))
        local most = s.key_log_int(s.key_log_renda_peak(r))
        local second = s.key_log_float(other)
        local smoothed = s.key_log_float(smooth)
        local delayed = s.key_log_float(corrected)
        assert(instant()==0 and peak()==0 and prior()==7 and most()==1)
        return {type=0,w=1280,h=720,
            customTimers={{id=10002,timer=timer}},
            text={{id='values',size=20,value=function()
                return string.format('d:%.4f:%.4f:%d:%d:%.4f:%.1f:%d:%.4f:%.4f:%.4f:%s:%d:%.1f:%d:%.4f:%.4f:%.4f',
                    instant(),scale(),whole(),frac(),peak(),prior(),s.timer(10002),
                    latest(),avg(),max(),tostring(updated()),bin(),rate(),most(),
                    smoothed(),delayed(),second())
            end}},
            destination={{id='values',dst={{x=0,y=0,w=1260,h=20}}}}
        }
        "#,
    ).unwrap();
    let events = [
        edge(0, Lane::Key1, InputKind::Press, 1_000, None),
        edge(1, Lane::Key1, InputKind::Press, 101_000, None),
        edge(2, Lane::Scratch, InputKind::Press, 101_000, None),
        edge(3, Lane::Key8, InputKind::Press, 101_000, None),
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
        let idle = "d:0.0000:0.0500:0:0:0.0000:7.0:5000000:0.0000:0.0000:0.0000:false:0:0.0:1:0.0000:0.0000:0.0000";
        assert_eq!(play(&context, &mut timers, 0, &[]), [idle], "{mode:?}");
        let value = 1.0 + (-0.1_f64).exp();
        let avg =
            [69, 79, 89, 99].map(|ms| (-f64::from(ms) / 1000.0).exp()).iter().sum::<f64>() / 4.0;
        // A 101ms redraw skips the overwritten part of the 4-point ring.
        // The retained maximum includes the preceding sample at 60ms.
        let expected = format!(
            "d:{value:.4}:0.1405:1:90:{value:.4}:1.0:3196163:0.9057:{avg:.4}:0.9427:false:1:1.0:1:{value:.4}:0.0000:1.0000"
        );
        for _ in 0..2 {
            assert_eq!(
                play(&context, &mut timers, 101_000, &events),
                std::slice::from_ref(&expected),
                "{mode:?}"
            );
        }
        let graph = play(&context, &mut timers, 110_000, &[]);
        assert!(graph[0].contains(":true:1:1.0:1:"), "{mode:?}: {graph:?}");
        let filled = play(&context, &mut timers, 301_000, &[]);
        assert!(filled[0].ends_with(":0.9516:0.6703"), "{mode:?}: {filled:?}");
        assert_eq!(play(&context, &mut timers, 0, &[]), [idle], "{mode:?}");
        assert_eq!(adapter.runtime.lock().unwrap().as_ref().unwrap().failure_log_count(), 0);
    }
}

#[test]
fn key_log_density_restores_nested_play_and_ignores_stale_frames() {
    use bmz_render::skin::{SkinKeyLog, SkinKeyLogFrame};

    let root = unique_test_dir("lua-density-scopes");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("nested.luaskin");
    fs::write(
        &path,
        r#"
        local s = require('main_state')
        local d = s.key_log_density{}
        local n = s.key_log_int(d)
        local timer = s.key_log_value_timer(d, 1)
        local extra
        return {type=0, text={{id='n',value=function()
            if n() == 3 then
                extra = s.key_log_int(s.key_log_renda_peak(s.key_log_renda{}))
            end
            return string.format('%d/%d/%d', n(), timer(), extra and extra() or 0)
        end}}}
    "#,
    )
    .unwrap();
    let loaded = bmz_skin::load_lua_skin_with_runtime_state(
        &path,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState {
            runtime_mode: bmz_skin::LuaSkinRuntimeMode::Compat,
            ..Default::default()
        },
    )
    .unwrap();
    let id = loaded.document.text[0].value_expr.rsplit(':').next().unwrap().parse().unwrap();
    let adapter = LuaSkinDrawRuntimeAdapter::new(loaded.lua_runtime.unwrap());
    let texts = BTreeMap::new();
    let read = |state: &SkinDrawState| adapter.evaluate_text(id, state, &[], &texts).unwrap();
    let frame = |log: &mut Arc<SkinKeyLog>, now_us: i64| {
        let SkinRuntimeEventKind::Input(input) =
            edge(0, Lane::Key1, InputKind::Press, now_us, None).kind
        else {
            unreachable!()
        };
        Arc::make_mut(log).record(input, None);
        SkinDrawState {
            key_log: Some(SkinKeyLogFrame { log: log.clone(), now_us }),
            elapsed_ms: (now_us / 1000) as i32,
            ..Default::default()
        }
    };
    let mut log = Arc::new(SkinKeyLog::new(bmz_core::key_mode::LayoutKeyMode::K7));
    let older = frame(&mut log, 1_000_735);
    let outer = frame(&mut log, 1_000_735);
    let mut other = Arc::new(SkinKeyLog::new(bmz_core::key_mode::LayoutKeyMode::K7));
    let _ = frame(&mut other, 2_000_890);
    let _ = frame(&mut other, 2_000_890);
    let inner = frame(&mut other, 2_000_890);
    assert_eq!(read(&outer), "2/998735/0");
    let _ = read(&older);
    assert_eq!(read(&outer), "2/998735/0");
    adapter.with_state(&outer, &[], &texts, &mut || {
        assert_eq!(read(&inner), "3/1997890/1");
        assert_eq!(read(&outer), "2/998735/1");
        let neutral = SkinDrawState { elapsed_ms: 70, ..Default::default() };
        assert_eq!(read(&neutral), "0/70000/1");
        assert_eq!(read(&outer), "2/998735/1");
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            adapter.with_state(&inner, &[], &texts, &mut || panic!("nested density"));
        }));
        assert!(unwound.is_err());
        assert_eq!(read(&outer), "2/998735/1");
    });
    assert_eq!(read(&outer), "2/998735/1");
    assert_eq!(adapter.runtime.lock().unwrap().as_ref().unwrap().failure_log_count(), 0);
}
