use super::*;

fn fixture(body: &str) -> (TestDir, LoadedSkinDocument) {
    load(&format!("local s=require('main_state')\n{body}"), LuaSkinRuntimeMode::Auto)
}

fn state() -> TestLuaMainState {
    TestLuaMainState {
        options: BTreeMap::from([(46, true), (51, true), (180, true)]),
        numbers: BTreeMap::from([(344, 2), (71, 40), (74, 100), (106, 100), (112, 1)]),
        texts: BTreeMap::from([(10, "Longer name".into()), (120, "Player".into())]),
        timers: BTreeMap::from([(41, 100), (121, 100), (2, 100)]),
        result_panel: Some(2),
        now_us: 1_000_000,
        ..Default::default()
    }
}

#[test]
fn selected_config_is_visible_to_both_constant_draw_and_observe() {
    for (choice, on, off) in [("yes", ">= 0", "< 0"), ("no", "< 0", ">= 0")] {
        let (_root, loaded) = fixture(&r#"
            local function visible() return skin_config.option.mode == 923 end
            return {type=7, property={{name="mode",def="CHOICE",item={{name="yes",op=923},{name="no",op=924}}}},
              destination={{id="gauge",draw=visible,timer=require('timer_util').timer_observe_boolean(visible)},
                           {id="inverse",draw=function() return skin_config.option.mode ~= 923 end}}}
        "#.replace("CHOICE",choice));
        let doc = &loaded.document;
        let dest = doc.all_destinations(&doc.enabled_options());
        assert_eq!(dest[0].draw, format!("number(0) {on}"));
        assert_eq!(dest[1].draw, format!("number(0) {off}"));
        assert_eq!(doc.dynamic_timers[0].observe, format!("number(0) {on}"));
    }
}

#[test]
fn judge_count_guard_can_be_disabled_without_replaying_lua_each_frame() {
    for (choice, expected) in [("yes", "number(411) > number(410)"), ("no", "number(0) < 0")] {
        let (_root, loaded) = fixture(&r#"
            if skin_config then skin_config.option.graph = 901 end
            local function is_judge_count_enabled() return skin_config.option.mode == 906 end
            return {type=0, property={{name="mode",def="CHOICE",item={{name="yes",op=906},{name="no",op=905}}}},
                destination={{id="PF_S",draw=function()
                  local n,f,l=s.number(110),s.number(410),s.number(411)
                  return is_judge_count_enabled() and l>f
                end},{id="graph",draw=function()return skin_config.option.graph == 901 end}}}
        "#.replace("CHOICE",choice));
        assert_eq!(loaded.document.all_destinations(&[])[0].draw, expected);
        assert!(
            loaded.document.all_destinations(&[])[1].draw.starts_with("bmz:lua_draw_callback:")
        );
    }
}

#[test]
fn every_draw_input_and_every_panel_branch_matters() {
    for (body, expected) in [
        ("return s.option(51) and s.number(344)==5", false),
        ("return s.option(51) and (s.number(344)==5 or s.number(42)==5)", false),
        ("return s.float_number(113)==0 and s.number(344)==5", false),
        ("return s.number(344)>0 and s.timer(41)==s.timer_off_value", false),
        ("return s.event_index(344)==0 and s.number(71)==0", false),
        ("return s.gauge_type()==0 and s.number(71)==0", false),
        ("if Expand_op==1 then return s.number(344)>0 end return s.number(344)==2", true),
    ] {
        let (_root, mut loaded) = fixture(&format!(
            "Expand_op=2; return {{type=7,destination={{{{id='x',draw=function() {body} end}}}}}}"
        ));
        let rt = loaded.lua_runtime.as_mut().unwrap_or_else(|| panic!("{body}"));
        assert_eq!(
            rt.evaluate_draw(callback(rt, "$.destination[1].draw"), &state()),
            expected,
            "{body}"
        );
    }
    let (_root, mut loaded) = fixture(
        r#"return {type=7,destination={
        {id='a',draw=function() local n=s.number(344); return n==0 or n==9 end},
        {id='b',draw=function() return s.number(71)>0 or s.number(74)>0 or s.number(112)==5 end},
        {id='c',draw=function() local t=os.clock(); return t>=0.15 and t<0.45 end},
        {id='d',draw=function() return s.event_index(344)==2 or s.event_index(344)==12 end}}}"#,
    );
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let st =
        TestLuaMainState { numbers: BTreeMap::from([(344, 9), (112, 1)]), ..Default::default() };
    assert!(rt.evaluate_draw(callback(rt, "$.destination[1].draw"), &st));
    assert!(!rt.evaluate_draw(callback(rt, "$.destination[2].draw"), &st));
    callback(rt, "$.destination[3].draw");
    assert!(loaded.document.all_destinations(&[])[3].draw.contains("== 12"));
}

#[test]
fn verify_transforms_and_switches_before_replacing_value_callbacks() {
    let (_root, mut loaded) = fixture(
        r#"
        return {type=7, value={
            {id='default_chart_total_count',value=function()return math.max(50,s.number(71)) end},
            {id='b',value=function()return s.number(71)%10 end},
            {id='c',value=function()return 0.5*s.number(71)+1 end},
            {id='d',value=function()if s.option(46) then return s.number(71) end if s.option(51) then return s.number(74) end return 0 end},
            {id='e',value=function()return s.option(180) and 1 or 0 end},
            {id='f',value=function()if s.number(101)<1 then return 0 end return s.number(71) end}},
          graph={
            {id='a',value=function()return 1-s.number(71)/100 end},
            {id='default_chart_gauge',value=function()return math.min(s.number(71),20)/100 end},
            {id='c',value=function()return s.option(51) and s.number(74)/200 or s.number(71)/200 end},
            {id='d',value=function()local a,b=s.number(71),s.number(74);return a*a/(a*a+b*b) end},
            {id='ir_scoreGraph1',value=function()return s.number(380)/(2*s.number(74))+0.015 end}},
          text={{id='default_chart_total_count',value=function()return s.text(10):sub(1,6) end},
                {id='ir_username1',value=function()return "User "..s.text(120) end}},
          slider={{id='adjustedcover',value=function()return 0.7 end},{id='p',value=function()return s.number(71)/100 end}},
          imageset={{id='g',images={'x','y'},value=function()return s.gauge_type()+1 end}}
        }"#,
    );
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let st = state();
    for (group, values) in [
        ("value", &[50., 0., 21., 40., 1., 0.][..]),
        ("graph", &[0.6, 0.2, 0.5, 1600. / 11600., 0.015][..]),
        ("imageset", &[1.][..]),
    ] {
        for (i, &expected) in values.iter().enumerate() {
            let path = format!("$.{group}[{}].value", i + 1);
            let id = callback(rt, &path);
            assert_eq!(rt.evaluate_number(id, &st), Some(expected), "{path}");
        }
    }
    for (i, expected) in ["Longer", "User Player"].iter().enumerate() {
        let id = callback(rt, &format!("$.text[{}].value", i + 1));
        assert_eq!(rt.evaluate_text(id, &st).as_deref(), Some(*expected));
    }
    assert_eq!(loaded.document.slider[0].value_expr, "0.7");
    assert_eq!(loaded.document.slider[1].value_expr, "0.01*number(71)");
    assert!(
        loaded.document.imageset[0]
            .value
            .as_ref()
            .unwrap()
            .expression()
            .unwrap()
            .starts_with("bmz:lua_value_callback:")
    );
}

#[test]
fn custom_and_destination_timers_keep_guards_and_real_start_times() {
    let (_root, mut loaded) = fixture(
        r#"
        CUSTOMS={show=true}; is_gauge_iidx=true
        local observe=require('timer_util').timer_observe_boolean
        return {type=7,customTimers={
            {id=10001,timer=function() if s.option(51) then return s.timer_off_value end return s.timer(41) end},
            {id=10002,timer=function() local t=s.timer(41); if t==s.timer_off_value or s.time()<200000 then return s.timer_off_value end return 200000 end}},
            destination={
            {id='a',timer=function()if s.option(51) then return s.timer_off_value end return s.timer(121) end},
            {id='b',timer=observe(function()return CUSTOMS.show and not s.option(51) end)},
            {id='c',timer=observe(function()return is_gauge_iidx and not s.option(51) end)},
            {id='d',timer=function()if s.timer(41)~=s.timer_off_value then return s.timer_off_value end return s.timer(121) end},
            {id='e',timer=function()local t=s.timer(121); if s.time()-t<2000 then return t end return s.timer_off_value end}}}"#,
    );
    let st = state();
    let rt = loaded.lua_runtime.as_mut().unwrap();
    rt.begin_frame();
    let values = rt.advance_custom_timers(&st);
    assert_eq!(values[&10001], None);
    assert_eq!(values[&10002], Some(200_000));
    for i in 1..=5 {
        let id = callback(rt, &format!("$.destination[{i}].timer"));
        assert_eq!(rt.evaluate_timer(id, &st), None);
    }
    assert!(loaded.document.fixed_delay_timers.is_empty());
}

#[test]
fn state_writes_and_click_arguments_survive_a_global_result_panel() {
    let (_root, mut loaded) = fixture(
        r#"
        Expand_op=2; local last=0; local show=true; CUSTOMS={flag=true}
        return {type=7, image={
          {id='arg',act=function(a) if a==1 then return 11 end return 12 end},
          {id='change',act=function() show=not show end},
          {id='toggle',act=function() CUSTOMS.flag=not CUSTOMS.flag; last=last+1 end}},
          value={{id='v',value=function() last=s.number(71);return last end}},
          text={{id='memo',value=function()return tostring(last) end}},
          destination={{id='v',draw=function() return show and s.number(344)>0 end,
          timer=require('timer_util').timer_observe_boolean(function()return CUSTOMS.flag end)}}}"#,
    );
    let st = state();
    image_act(&loaded.document, "arg");
    let change = image_act(&loaded.document, "change");
    let toggle = image_act(&loaded.document, "toggle");
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let draw = callback(rt, "$.destination[1].draw");
    let timer = callback(rt, "$.destination[1].timer");
    let n = callback(rt, "$.value[1].value");
    let text = callback(rt, "$.text[1].value");
    rt.begin_frame();
    assert!(rt.evaluate_draw(draw, &st));
    assert!(rt.evaluate_timer(timer, &st).is_some());
    assert_eq!(rt.evaluate_number(n, &st), Some(40.));
    assert!(rt.execute_act(change, 1, 0, &st));
    assert!(rt.execute_act(toggle, 1, 0, &st));
    rt.begin_frame();
    assert!(!rt.evaluate_draw(draw, &st));
    assert_eq!(rt.evaluate_timer(timer, &st), None);
    assert_eq!(rt.evaluate_text(text, &st).as_deref(), Some("41"));
}

#[test]
fn sibling_callbacks_share_cells_even_through_a_helper() {
    let (_root, mut loaded) = fixture(
        r#"
        local mode, flag, last = 0, true, 0
        local st = {visible=true}
        local function record(v) last=v; flag=false; return v end
        return {type=7,
          image={{id="switch",act=function() mode=1-mode; st.visible=false end}},
          value={{id="v",value=function() return record(s.number(71)) end}},
          text={{id="last",value=function() return tostring(last) end}},
          destination={
              {id="flag",draw=function() return flag and s.number(344)>0 end},
              {id="mode",draw=function() return mode==0 and s.number(344)>0 end},
              {id="table",draw=function() return st.visible and s.number(344)>0 end}}}
    "#,
    );
    let switch = image_act(&loaded.document, "switch");
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let st = state();
    rt.begin_frame();
    for i in 1..=3 {
        assert!(rt.evaluate_draw(callback(rt, &format!("$.destination[{i}].draw")), &st));
    }
    assert_eq!(rt.evaluate_number(callback(rt, "$.value[1].value"), &st), Some(40.));
    assert!(rt.execute_act(switch, 1, 0, &st));
    rt.begin_frame();
    assert_eq!(rt.evaluate_text(callback(rt, "$.text[1].value"), &st).as_deref(), Some("40"));
    for i in 1..=3 {
        assert!(!rt.evaluate_draw(callback(rt, &format!("$.destination[{i}].draw")), &st));
    }
}

#[test]
fn global_side_effects_and_resets_keep_customs_and_observers_together() {
    let (_root, mut loaded) = fixture(
        r#"
        CUSTOMS={show=true}; clicks=0
        return {type=7,
          image={{id="toggle",act=function() CUSTOMS.show=not CUSTOMS.show; clicks=clicks+1 end},
                 {id="reset",act=function() CUSTOMS.show=false end}},
          text={{id="clicks",value=function() return tostring(clicks) end}},
          destination={{id="x",timer=require("timer_util").timer_observe_boolean(function()return CUSTOMS.show end)}}}
    "#,
    );
    let toggle = image_act(&loaded.document, "toggle");
    let reset = image_act(&loaded.document, "reset");
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let st = state();
    let timer = callback(rt, "$.destination[1].timer");
    rt.begin_frame();
    assert!(rt.evaluate_timer(timer, &st).is_some());
    for (act, visible) in [(toggle, false), (toggle, true), (reset, false)] {
        assert!(rt.execute_act(act, 1, 0, &st));
        rt.begin_frame();
        assert_eq!(rt.evaluate_timer(timer, &st).is_some(), visible);
    }
    assert_eq!(rt.evaluate_text(callback(rt, "$.text[1].value"), &st).as_deref(), Some("2"));
}

#[test]
fn preserve_extra_inputs_in_clock_rank_and_remaining_notes() {
    let (_root, mut loaded) = fixture(
        r#"
        local start_time; local enabled=true
        return {type=7, image={{id="toggle",act=function() enabled=not enabled end}},
          graph={{id="g",value=function()
            if s.option(180) then return 0.5*s.number(71) end
            if s.option(181) then return 0.25*s.number(71) end
            return s.float_number(113)
          end},{id="r",value=function()
            return (s.number(106)-s.number(110)-s.number(111)-s.number(112)-s.number(113)-s.number(114))*10
          end}},
          destination={{id="x",draw=function()
            start_time=start_time or os.clock()
            return enabled and os.clock()-start_time>=0.5
          end}}}
    "#,
    );
    let rt = loaded.lua_runtime.as_mut().unwrap();
    callback(rt, "$.destination[1].draw");
    callback(rt, "$.graph[1].value");
    assert_eq!(rt.evaluate_number(callback(rt, "$.graph[2].value"), &state()), Some(990.));
}

#[test]
fn result_audio_cannot_discard_a_condition_or_side_effect() {
    for (guard, action, sound) in [
        ("and not s.option(51)", "s.audio_play('se.wav')", false),
        ("and s.timer(2)==123456", "s.audio_play('se.wav')", false),
        ("", "if not s.option(51) then s.audio_play('se.wav') end", false),
        ("", "show=true; s.audio_play('se.wav')", true),
        ("", "if not called then show=true; s.audio_play('se.wav') end", true),
        ("", "mark(); s.audio_play('se.wav')", true),
    ] {
        let (_root, mut loaded) = fixture(&format!(
            r#"
            local show, called=false,false
            function mark() show=true end
            return {{type=7,customEvents={{{{id=1001,
              condition=function()return s.timer(2)~=s.timer_off_value {guard} end,
              action=function() {action} end}}}},
              text={{{{id='flag',value=function()return tostring(show) end}}}}}}"#
        ));
        let event = &loaded.document.custom_events[0];
        assert!(!event.once && event.audio_actions.is_empty());
        let rt = loaded.lua_runtime.as_mut().unwrap();
        let st = state();
        rt.begin_frame();
        rt.advance_custom_timers(&st);
        rt.advance_custom_events(&st);
        assert_eq!(rt.take_effects().len(), usize::from(sound), "{guard} {action}");
        assert_eq!(
            rt.evaluate_text(callback(rt, "$.text[1].value"), &st).unwrap(),
            sound.to_string()
        );
    }
}

#[test]
fn observers_methods_and_nested_tables_follow_runtime_changes() {
    let (_root, mut loaded) = fixture(
        r#"
        local mode=0; STATE={show=true, count=0}
        local t={panel={visible=true}}; local ui={}; local seen={value=false}
        function ui:is_on() return mode==0 end
        local function mark(v) v.value=true end
        local observe=require('timer_util').timer_observe_boolean
        return {type=7,
          image={{id="change",act=function()
            mode=1-mode; STATE.show=false; local p=t.panel; p.visible=false
          end}},
          value={{id="a",value=function()
            local x=STATE or {}; x.count=x.count+1; mark(seen); return s.number(71)
          end}},
          text={{id="count",value=function() return tostring(STATE.count) end}},
          destination={
            {id="a",timer=observe(function() return mode==0 and s.number(344)>0 end),
                    draw=function() return ui:is_on() and s.number(344)>0 end},
            {id="b",draw=function() return STATE.show and s.number(344)>0 end},
            {id="c",draw=function() return t.panel.visible and s.number(344)>0 end},
            {id="d",draw=function() return not seen.value and s.number(344)>0 end},
            {id="e",draw=function()
              local ok,v=pcall(function() return STATE.show and s.number(344)>0 end)
              return ok and v
            end}}}
    "#,
    );
    let switch = image_act(&loaded.document, "change");
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let st = state();
    let timer = callback(rt, "$.destination[1].timer");
    for expected in [true, false] {
        rt.begin_frame();
        assert_eq!(rt.evaluate_timer(timer, &st).is_some(), expected);
        for i in 1..=5 {
            let id = callback(rt, &format!("$.destination[{i}].draw"));
            assert_eq!(rt.evaluate_draw(id, &st), expected, "{i}");
        }
        if expected {
            assert_eq!(rt.evaluate_number(callback(rt, "$.value[1].value"), &st), Some(40.));
            assert!(rt.execute_act(switch, 1, 0, &st));
        }
    }
    assert_eq!(rt.evaluate_text(callback(rt, "$.text[1].value"), &st).as_deref(), Some("1"));
}

#[test]
fn preserve_shared_clock_audio_guard_and_timer_off_branch() {
    let (_root, mut loaded) = fixture(
        r#"
        local start_time; local called=false; local sound='se.wav'
        return {type=7,
          image={{id="reset",act=function() start_time=nil; called=false; sound='other.wav' end}},
          destination={{id="x",draw=function()
            start_time=start_time or os.clock()
            return os.clock()-start_time>=0.5
          end,timer=function() local t=s.timer(121); if t~=s.timer_off_value then return t end return 0 end}},
          customEvents={
            {id=1001,condition=function()return s.timer(2)~=s.timer_off_value end,
             action=function()if not called then called=true; s.audio_play('se.wav') end end},
            {id=1002,condition=function()return s.timer(2)~=s.timer_off_value end,
             action=function()s.audio_play(sound) end},
            {id=1003,condition=function()return s.timer(2)~=s.timer_off_value end,
             action=(function() local called=false; return function()
               if not called then called=true; s.audio_play('se.wav') end
               s.audio_play('se.wav')
             end end)()}}}
    "#,
    );
    for e in &loaded.document.custom_events {
        assert!(e.audio_actions.is_empty() && !e.once, "{e:?}");
    }
    let rt = loaded.lua_runtime.as_mut().unwrap();
    callback(rt, "$.destination[1].draw");
    let timer = callback(rt, "$.destination[1].timer");
    assert_eq!(rt.evaluate_timer(timer, &TestLuaMainState::default()), Some(0));
}

#[test]
fn customs_helpers_and_observers_share_the_same_toggle() {
    let (_root, mut loaded) = fixture(
        r#"
        CUSTOMS={show=true}
        local seen=0
        local function shown() seen=seen+1; return CUSTOMS.show end
        return {type=7,
          image={{id="toggle",act=function() CUSTOMS.show=not CUSTOMS.show end}},
          destination={{id="a",timer=require("timer_util").timer_observe_boolean(function()return CUSTOMS.show end)},
                       {id="b",draw=function() return shown() end}}}
    "#,
    );
    let toggle = image_act(&loaded.document, "toggle");
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let timer = callback(rt, "$.destination[1].timer");
    let draw = callback(rt, "$.destination[2].draw");
    let st = state();
    for expected in [true, false] {
        rt.begin_frame();
        assert_eq!(rt.evaluate_timer(timer, &st).is_some(), expected);
        assert_eq!(rt.evaluate_draw(draw, &st), expected);
        assert!(rt.execute_act(toggle, 1, 0, &st));
    }
}

#[test]
fn legacy_panel_acts_forward_the_changed_panel_to_the_app() {
    for (init, change) in [
        ("Expand_op=2", "Expand_op=3-Expand_op"),
        ("local result_mode=0", "result_mode=1-result_mode"),
    ] {
        let (_root, mut loaded) = fixture(&format!(
            r#"
            {init}
            return {{type=7,image={{{{id="cycle",act=function() {change} end}}}}}}
        "#
        ));
        let cycle = image_act(&loaded.document, "cycle");
        let rt = loaded.lua_runtime.as_mut().unwrap();
        assert!(rt.execute_act(cycle, 1, 0, &state()));
        assert!(matches!(rt.take_effects().as_slice(), [SkinLuaEffect::Event { id, .. }]
            if *id == bmz_skin_document::SKIN_EVENT_RESULT_PANEL_IR));
    }
}

#[test]
fn direct_gauge_function_and_global_alias_stay_native() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, loaded) = load(
            r#"
            ms=require('main_state')
            return {type=7, resultPanel={}, imageset={
                {id='g',images={'a','b'},value=ms.gauge_type},
                {id='h',images={'a','b'},value=function() return ms.gauge_type() end}}}
        "#,
            mode,
        );
        assert!(loaded.document.imageset.iter().all(|item| item.ref_id == 44));
    }
}

#[test]
fn identifiers_alone_do_not_override_unrelated_callbacks() {
    let (_root, loaded) = fixture(
        r#"return {type=7,
        value={{id='val-gauge-percent-integer',value=function()return 999 end}},
        destination={{id='rank_diff_aaa_plus',draw=function()return false end},
                     {id='note_N',draw=function()local a,b,c=s.number(110),s.number(410),s.number(411);return false end}}}"#,
    );
    assert_eq!(loaded.document.value[0].value_expr, "999");
    let dst = loaded.document.all_destinations(&[]);
    assert_eq!(dst[0].draw, "number(0) < 0");
    assert!(dst[1].draw.starts_with("bmz:lua_draw_callback:"));
}

#[test]
fn array_aliases_and_fields_named_like_getters_follow_clicks() {
    let (_root, mut loaded) = fixture(
        r#"
        STATE = { true, number=1 }
        local outer = {inner={true}}
        local alias = outer.inner
        local passed = {true}
        local function change(t) t[1]=false end
        local visible = true
        local helper = {text=function(_) return visible and s.number(344)>0 end}
        return {type=7,image={{id="toggle",act=function()
          STATE[1]=false; STATE.number=0; alias[1]=false; change(passed); visible=false
        end}},destination={
            {id="a",draw=function() return STATE[1] and s.number(344)>0 end},
            {id="b",draw=function() return STATE.number==1 and s.number(344)>0 end},
            {id="c",draw=function() return outer.inner[1] and s.number(344)>0 end},
            {id="d",draw=function() return passed[1] and s.number(344)>0 end},
            {id="e",draw=function()
                local ok,v=pcall(function() return helper.text(1) end)
                return ok and v
            end}
        }}
    "#,
    );
    let toggle = image_act(&loaded.document, "toggle");
    let rt = loaded.lua_runtime.as_mut().unwrap();
    for expected in [true, false] {
        rt.begin_frame();
        for i in 1..=5 {
            let id = callback(rt, &format!("$.destination[{i}].draw"));
            assert_eq!(rt.evaluate_draw(id, &state()), expected, "draw {i}");
        }
        assert!(rt.execute_act(toggle, 1, 0, &state()));
    }
}

#[test]
fn loop_reassignments_and_nested_actions_keep_their_side_effects() {
    let (_root, mut loaded) = fixture(
        r#"
        STATE={count=0}
        local start_time
        local seen=false
        return {type=7, value={{id="v",value=function()
            local x={}
            for i=1,2 do x.count=i; x=STATE end
            return s.number(71)
        end}},text={{id="count",value=function()return tostring(STATE.count)..tostring(seen) end}},
        destination={{id="clock",draw=function()
            start_time=start_time or os.clock()
            pcall(function() seen=true end)
            return os.clock()-start_time>=0.5
        end}}}
    "#,
    );
    let rt = loaded.lua_runtime.as_mut().unwrap();
    assert_eq!(rt.evaluate_number(callback(rt, "$.value[1].value"), &state()), Some(40.));
    rt.evaluate_draw(callback(rt, "$.destination[1].draw"), &state());
    assert_eq!(
        rt.evaluate_text(callback(rt, "$.text[1].value"), &state()).as_deref(),
        Some("2true")
    );
}

#[test]
fn multiple_key_timers_and_time_do_not_imply_a_keybeam_tracker() {
    let (_root, mut loaded) = fixture(
        r#"
        return {type=0,destination={{id="custom_beam",timer=function()
            local now=s.time()
            local on,t1,t2=s.timer(101),s.timer(121),s.timer(122)
            if on~=s.timer_off_value then return s.timer_off_value end
            if t1~=s.timer_off_value and now-t1<2000 then return t1 end
            return t2
        end}}}
    "#,
    );
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let id = callback(rt, "$.destination[1].timer");
    let mut st = state();
    st.timers.insert(122, 42);
    // Main-state timer inputs are elapsed milliseconds. Lua sees the start in microseconds.
    assert_eq!(rt.evaluate_timer(id, &st), Some(st.now_us - 42_000));
}

#[test]
fn nested_toggle_side_effects_remain_visible_to_observers() {
    let (_root, mut loaded) = fixture(
        r#"
        CUSTOMS={show=true,sub={flag=true}}
        local c=CUSTOMS
        function CUSTOMS.toggle() c.show=not c.show; c.sub.flag=not c.sub.flag end
        return {type=7,image={{id="toggle",act=function()return CUSTOMS.toggle() end}},
        destination={{id="a",timer=require("timer_util").timer_observe_boolean(function()return CUSTOMS.show end)},
                     {id="b",draw=function() return CUSTOMS.sub.flag end}}}
    "#,
    );
    let toggle = image_act(&loaded.document, "toggle");
    let rt = loaded.lua_runtime.as_mut().unwrap();
    for expected in [true, false] {
        rt.begin_frame();
        assert_eq!(
            rt.evaluate_timer(callback(rt, "$.destination[1].timer"), &state()).is_some(),
            expected
        );
        assert_eq!(rt.evaluate_draw(callback(rt, "$.destination[2].draw"), &state()), expected);
        assert!(rt.execute_act(toggle, 1, 0, &state()));
    }
}

#[test]
fn indirect_writes_in_children_methods_and_branches_reach_siblings() {
    for (init, change, read) in [
        ("local show=true", "pcall(function() show=false end)", "show"),
        ("local t={true};function t:hide() self[1]=false end", "t:hide()", "t[1]"),
        ("local a,b={true},{true}", "local t=a; if s.option(52) then t=b end; t[1]=false", "a[1]"),
        ("local flags={a=true}", "flags.a=nil", "next(flags)~=nil"),
        ("local t={show=true}", "rawset(t,'show',false)", "t.show"),
        ("local t={}", "table.insert(t,42)", "#t==0"),
        ("local t={true}", "table.remove(t)", "t[1]==true"),
        ("local t={2,1}", "table.sort(t)", "t[1]==2"),
        ("local t={true,false}", "table.move(t,2,2,1)", "t[1]"),
        ("local t={}; local mt={__index={show=false}}", "setmetatable(t,mt)", "t.show==nil"),
        ("local t={true}; local write=rawset; rawset=nil", "write(t,1,false)", "t[1]"),
        ("local t={true}", "pcall(rawset,t,1,false)", "t[1]"),
        ("local t={true}; local ops={table.remove}", "ops[1](t)", "t[1]==true"),
        ("local t={true}; local ops={table.remove}", "local i=1; ops[i](t)", "t[1]==true"),
        ("local rows={{show=true}}", "local i=1; rawset(rows[i],'show',false)", "rows[1].show"),
        ("local t={true}; local ops={[-2]=table.remove}", "local i=-2; ops[i](t)", "t[1]==true"),
        ("local t={true}; local ops={table.remove}", "local i=1.0; ops[i](t)", "t[1]==true"),
        (
            "local t={true}; local ops={[70000]=table.remove}",
            "local i=70000; ops[i](t)",
            "t[1]==true",
        ),
        ("local t={true}; local ops={[1.5]=table.remove}", "local i=1.5; ops[i](t)", "t[1]==true"),
        ("local t={true}; local key='remove'", "table[key](t)", "t[1]==true"),
        ("local t={true}", "local key='remove'; table[key](t)", "t[1]==true"),
        ("local t={true}; local ops={function(a) rawset(a,1,false) end}", "ops[1](t)", "t[1]"),
        (
            "local t={true}",
            "local f=rawset; if s.option(52) then f=print end; f(t,1,false)",
            "t[1]",
        ),
        (
            "local t={true}; local function hide(a) rawset(a,1,false) end; local function call(t) hide(t) end",
            "call(t)",
            "t[1]",
        ),
        ("local t={true}; local function hide(a) table.remove(a) end", "hide(t)", "t[1]==true"),
    ] {
        let (_root, mut loaded) = fixture(&format!(
            r#"
           {init}
           return {{type=7,image={{{{id="switch",act=function() {change} end}}}},
             destination={{{{id="d",draw=function()return {read} and s.number(344)>0 end}}}}}}
        "#
        ));
        let switch = image_act(&loaded.document, "switch");
        let condition = &loaded.document.all_destinations(&[])[0].draw;
        assert!(condition.starts_with("bmz:lua_draw_callback:"), "{change} became {condition}");
        let rt = loaded.lua_runtime.as_mut().unwrap();
        let draw = callback(rt, "$.destination[1].draw");
        assert!(rt.evaluate_draw(draw, &state()), "{change}");
        assert!(rt.execute_act(switch, 1, 0, &state()));
        rt.begin_frame();
        assert!(!rt.evaluate_draw(draw, &state()), "{change}");
    }
}

#[test]
fn native_table_writes_in_a_custom_event_only_change_the_move_destination() {
    let (_root, mut loaded) = fixture(
        r#"
local src, outer = {false}, {data={true}}
local function shown() return outer.data[1] and s.number(344)>0 end
local ops = {copy=table.move, insert=math.abs}
return {type=7,
customEvents={{id=1001,condition=function() return s.option(46) end,
action=function() ops.copy(src,1,1,1,outer.data) end}},
destination={{id="d",draw=shown,timer=require("timer_util").timer_observe_boolean(shown)},
{id="same",draw=function() return not src[1] and ops.insert(-1)==1 and s.number(344)>0 end}}}
"#,
    );
    let doc = &loaded.document;
    let dest = doc.all_destinations(&doc.enabled_options());
    assert_eq!(dest[1].draw, "number(344) > 0");
    assert!(
        dest[0].draw.starts_with("bmz:lua_draw_callback:"),
        "destination reader became {}",
        dest[0].draw
    );
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let draw = callback(rt, "$.destination[1].draw");
    let timer = callback(rt, "$.destination[1].timer");
    assert!(rt.evaluate_draw(draw, &state()));
    assert!(rt.evaluate_timer(timer, &state()).is_some());
    frame(rt, &state());
    assert!(!rt.evaluate_draw(draw, &state()));
    assert!(rt.evaluate_timer(timer, &state()).is_none());
}

#[test]
fn native_table_writes_before_a_loop_do_not_taint_unrelated_helpers() {
    let (_root, mut loaded) = fixture(
        r#"
local digits = {}
ui = {sound={click=function() end}, graph={visible=function() return s.number(344)>0 end}}
return {type=7,
image={{id="switch",act=function()
    ui.sound.click()
    table.insert(digits, 1)
    for i=1,#digits do if digits[i] == 0 then ui.sound.click() end end
end}},
destination={{id="value",draw=function() return #digits==0 and s.number(344)>0 end},
{id="graph",draw=function() return ui.graph.visible() end}}}
"#,
    );
    let switch = image_act(&loaded.document, "switch");
    assert_eq!(loaded.document.all_destinations(&[])[1].draw, "number(344) > 0");
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let draw = callback(rt, "$.destination[1].draw");
    assert!(rt.evaluate_draw(draw, &state()));
    assert!(rt.execute_act(switch, 1, 0, &state()));
    rt.begin_frame();
    assert!(!rt.evaluate_draw(draw, &state()));
}

#[test]
fn native_table_writes_in_draw_and_value_survive_repeated_frames() {
    let (_root, mut loaded) = fixture(
        r#"
local t = {n=0}
return {type=7,
destination={{id="d",draw=function() rawset(t,'n',t.n+1); return s.number(344)>0 end}},
value={{id="v",value=function() table.insert(t,t.n); return s.number(71) end}},
text={{id="log",value=function() return table.concat(t,',') end}}}
"#,
    );
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let draw = callback(rt, "$.destination[1].draw");
    let value = callback(rt, "$.value[1].value");
    let log = callback(rt, "$.text[1].value");
    for expected in ["1", "1,2"] {
        rt.begin_frame();
        assert!(rt.evaluate_draw(draw, &state()));
        assert_eq!(rt.evaluate_number(value, &state()), Some(40.0));
        assert_eq!(rt.evaluate_text(log, &state()).as_deref(), Some(expected));
    }
}

#[test]
fn runtime_observers_are_writers_and_watchers_follow_panel_changes() {
    let (_root, mut loaded) = fixture(
        r#"
        Expand_op=1
        local active=true
        local observe=require("timer_util").timer_observe_boolean
        return {type=7,destination={
            {id="observer",timer=observe(function()
                if s.number(71)>10 then active=false end
                return not active
            end)},
            {id="d",draw=function()return active and s.number(344)>0 end},
            {id="tab",timer=observe(function()return Expand_op==1 and s.number(344)>0 end)}
        },value={{id="v",value=function()return Expand_op==1 and s.number(71) or s.number(74) end}},
        customEvents={{id=1001,condition=function()return Expand_op==1 and s.timer(2)~=s.timer_off_value end,
                       action=function()s.audio_play("se.wav") end}}}
    "#,
    );
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let st = state();
    let draw = callback(rt, "$.destination[2].draw");
    assert!(rt.evaluate_draw(draw, &st));
    assert!(rt.evaluate_timer(callback(rt, "$.destination[1].timer"), &st).is_some());
    assert!(!rt.evaluate_draw(draw, &st));
    for (panel, expected) in [(2, 100.), (1, 40.)] {
        rt.begin_frame();
        let st = TestLuaMainState { result_panel: Some(panel), ..state() };
        assert_eq!(rt.evaluate_number(callback(rt, "$.value[1].value"), &st), Some(expected));
        assert_eq!(
            rt.evaluate_timer(callback(rt, "$.destination[3].timer"), &st).is_some(),
            panel == 1
        );
    }
}

#[test]
fn keybeam_lookalike_keeps_its_inactive_timer_branch() {
    let (_root, mut loaded) = fixture(
        r#"
        return {type=0,destination={{id="beam",draw=function()
           local on,hold=s.timer(101),s.timer(71)
           if on~=s.timer_off_value and hold==s.timer_off_value then
             return s.event_index(344)==2
           end
           return s.timer(41)~=s.timer_off_value
        end}}}
    "#,
    );
    let rt = loaded.lua_runtime.as_mut().unwrap();
    let draw = callback(rt, "$.destination[1].draw");
    assert!(rt.evaluate_draw(draw, &state()));
    assert!(!rt.evaluate_draw(draw, &TestLuaMainState::default()));
}

#[test]
fn local_panel_reaches_observers_and_events_without_a_draw_binding() {
    for observer in [true, false] {
        let part = if observer {
            r#"destination={{id="panel",timer=require("timer_util").timer_observe_boolean(show)}}"#
        } else {
            r#"customEvents={{id=1001,condition=show,action=function()s.audio_play("se.wav") end}}"#
        };
        let (_root, mut loaded) = fixture(&format!(
            r#"
            local result_mode=0
            local function show() return result_mode==1 and s.timer(2)~=s.timer_off_value end
            return {{type=7,{part}}}
        "#
        ));
        let rt = loaded.lua_runtime.as_mut().unwrap();
        for panel in [2, 1, 2] {
            let st = TestLuaMainState { result_panel: Some(panel), ..state() };
            rt.begin_frame();
            rt.advance_custom_timers(&st);
            rt.advance_custom_events(&st);
            let enabled = if observer {
                rt.evaluate_timer(callback(rt, "$.destination[1].timer"), &st).is_some()
            } else {
                !rt.take_effects().is_empty()
            };
            assert_eq!(enabled, panel == 1, "observer={observer}, panel={panel}");
        }
    }
}

#[test]
fn panel_hidden_in_a_helper_changes_its_callers_draw() {
    for mode in [LuaSkinRuntimeMode::Auto, LuaSkinRuntimeMode::Compat] {
        let (_root, mut loaded) = load(
            r#"
            local s=require('main_state')
            local result_mode=1
            local function visible() return result_mode==1 end
            return {type=7,destination={{id="d",draw=function() return visible() and s.number(344)>0 end}}}
        "#,
            mode,
        );
        let rt = loaded.lua_runtime.as_mut().unwrap();
        let draw = callback(rt, "$.destination[1].draw");
        for panel in [1, 2, 1] {
            rt.begin_frame();
            assert_eq!(
                rt.evaluate_draw(draw, &TestLuaMainState { result_panel: Some(panel), ..state() }),
                panel == 1
            );
        }
    }
}
