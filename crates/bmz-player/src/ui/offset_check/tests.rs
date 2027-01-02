use super::*;
use crate::config::profile_config::ProfileConfig;
use bmz_core::key_mode::InputKeyMode;

fn profile() -> ProfileConfig {
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.normalize_play_mode_configs();
    profile.edit_mode_settings([KeyMode::K7], |_, profile| {
        profile.judge.input_offset_us = -12_000;
        profile.judge.visual_offset_us = 8_000;
    });
    profile
}

fn frame(
    ctx: &egui::Context,
    check: &mut OffsetCheckUi,
    profile: &mut ProfileConfig,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1400.0));
    ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
        check.show(ui.ctx(), profile, Localizer::new(AppLocale::En))
    })
}

/// Clicks the widget showing `label`.
fn click(ctx: &egui::Context, check: &mut OffsetCheckUi, profile: &mut ProfileConfig, label: &str) {
    frame(ctx, check, profile, vec![]);
    let output = frame(ctx, check, profile, vec![]);
    let pos = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            // A label outside the clip rect cannot be clicked by a player either.
            egui::Shape::Text(text) if text.galley.job.text == label => {
                let center = text.galley.rect.translate(text.pos.to_vec2()).center();
                assert!(shape.clip_rect.contains(center), "{label:?} is clipped");
                Some(center)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{label:?} is visible"));
    for pressed in [true, false] {
        let button = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(ctx, check, profile, vec![egui::Event::PointerMoved(pos), button]);
    }
}

fn label(key: &str) -> String {
    Localizer::new(AppLocale::En).text(key)
}

/// Clicks Start on the intro page and lets the app report the play screen.
fn start(ctx: &egui::Context, profile: &mut ProfileConfig) -> OffsetCheckUi {
    let mut check = OffsetCheckUi::default();
    check.open(KeyMode::K7);
    set_available(ctx, true);
    click(ctx, &mut check, profile, &label("offset-check-start"));
    assert_eq!(check.starting(), Some(KeyMode::K7));
    check.started();
    assert!(check.in_play());
    check
}

/// Plays, changes the value and decides it.
fn decided(ctx: &egui::Context, profile: &mut ProfileConfig) -> OffsetCheckUi {
    let mut check = start(ctx, profile);
    assert_eq!(check.play_update(None), Some(8_000));
    check.key(KeyCode::ArrowRight);
    check.key(KeyCode::ArrowUp);
    check.key(KeyCode::ArrowLeft);
    check.key(KeyCode::ArrowDown);
    check.key(KeyCode::ArrowRight);
    assert_eq!(check.draft_for_test(), Some(9_000));
    check.request_for_test(PanelRequest::Decide);
    check.play_ended();
    assert!(check.confirming_for_test());
    check
}

#[test]
fn profile_changes_only_when_applied_and_undo_restores_it() {
    let ctx = egui::Context::default();
    let mut profile = profile();
    let original = profile.clone();
    let mut check = decided(&ctx, &mut profile);
    frame(&ctx, &mut check, &mut profile, vec![]);
    assert!(profile.persisted_eq(&original));
    // A click beside the dialog keeps the result.
    assert!(check.confirming_for_test());

    click(&ctx, &mut check, &mut profile, &label("offset-check-apply"));
    assert_eq!(visual_offset_us(&profile, KeyMode::K7), 9_000);
    assert_eq!(profile.judge.input_offset_us, -12_000, "the input offset stays");
    assert_eq!(
        mode_config(&profile, KeyMode::K14),
        mode_config(&original, KeyMode::K14),
        "unselected modes stay"
    );
    assert_eq!(profile.active_play_mode, InputKeyMode::K7);

    click(&ctx, &mut check, &mut profile, &label("offset-check-undo"));
    assert!(check.in_intro_for_test());
    assert!(profile.persisted_eq(&original));
}

#[test]
fn every_selected_key_mode_gets_the_same_offset() {
    let mut profile = profile();
    let other = mode_config(&profile, KeyMode::K5);
    apply_draft(&mut profile, &HashSet::from([KeyMode::K7, KeyMode::K14]), -100_000);
    assert_eq!(visual_offset_us(&profile, KeyMode::K7), -100_000);
    assert_eq!(visual_offset_us(&profile, KeyMode::K14), -100_000);
    assert_eq!(mode_config(&profile, KeyMode::K5), other);
}

#[test]
fn every_way_out_but_apply_leaves_the_profile() {
    let ctx = egui::Context::default();
    let mut profile = profile();
    let original = profile.clone();

    let mut check = start(&ctx, &mut profile);
    check.play_update(None);
    check.request_for_test(PanelRequest::Cancel);
    check.play_ended();
    assert!(check.in_intro_for_test());

    // The menu cannot close a running check.
    let mut check = start(&ctx, &mut profile);
    check.close();
    assert!(check.in_play());
    // Ending while the chart is still loading leaves no result.
    check.play_ended();
    assert!(check.in_intro_for_test());
    frame(&ctx, &mut check, &mut profile, vec![]);
    let notice = label("offset-check-ended");
    let output = frame(&ctx, &mut check, &mut profile, vec![]);
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == notice)
    }));

    let mut check = decided(&ctx, &mut profile);
    click(&ctx, &mut check, &mut profile, &label("offset-check-discard"));
    assert!(!check.is_open());
    assert!(profile.persisted_eq(&original));
}

#[test]
fn nothing_changes_once_a_request_is_made() {
    let mut check = OffsetCheckUi::default();
    check.begin_for_test(KeyMode::K7, 0);
    check.started();
    check.play_update(None);
    check.request_for_test(PanelRequest::Decide);
    check.key(KeyCode::ArrowUp);
    check.nudge(1_000);
    assert_eq!(check.play_update(None), None);
    check.request_for_test(PanelRequest::Cancel);
    assert_eq!(check.request(), Some(PanelRequest::Decide));
    assert_eq!(check.draft_for_test(), Some(0));
    check.play_ended();
    assert!(check.confirming_for_test());
}

#[test]
fn a_skin_without_lanes_is_measured_only_a_few_times() {
    let mut check = OffsetCheckUi::default();
    check.begin_for_test(KeyMode::K7, 0);
    check.started();
    for _ in 0..LANE_TRIES {
        assert!(check.needs_lanes());
        check.play_update(None);
    }
    assert!(!check.needs_lanes());
}

#[test]
fn the_intro_names_an_input_offset_that_is_not_zero_and_leaves_it() {
    let ctx = egui::Context::default();
    let mut profile = profile();
    let original = profile.clone();
    let mut check = OffsetCheckUi::default();
    let note = Localizer::new(AppLocale::En).format("offset-check-input-offset", &{
        let mut args = FluentArgs::new();
        args.set("ms", "-12");
        args
    });
    for (mode, shown) in [(KeyMode::K7, true), (KeyMode::K4, false)] {
        check.open(mode);
        frame(&ctx, &mut check, &mut profile, vec![]);
        let output = frame(&ctx, &mut check, &mut profile, vec![]);
        let found = output.shapes.iter().any(
            |shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == note),
        );
        assert_eq!(found, shown, "{mode:?}");
        check.close();
    }
    assert!(profile.persisted_eq(&original));
}

#[test]
fn changing_the_offset_starts_the_press_reading_over() {
    let mut check = OffsetCheckUi::default();
    check.begin_for_test(KeyMode::K7, 500_000);
    check.started();
    check.play_update(None);
    let mut ring = bmz_render::snapshot::HitErrorRingSnapshot::default();
    (ring.sequence, ring.index, ring.values[1]) = (1, 1, -12);
    check.presses(&ring);
    // At the limit nothing changes, so the reading stays.
    check.key(KeyCode::ArrowRight);
    assert_eq!(check.presses_for_test().unwrap().samples(), 1);
    check.key(KeyCode::ArrowLeft);
    check.presses(&ring);
    assert_eq!(check.presses_for_test().unwrap().samples(), 0);
}

fn panel_frame(
    ctx: &egui::Context,
    check: &mut OffsetCheckUi,
    screen: egui::Vec2,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, screen);
    ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
        check.show_play_panel(ui.ctx(), Localizer::new(AppLocale::Ja))
    })
}

/// The panel's rectangle once egui knows its size.
fn panel_rect(
    ctx: &egui::Context,
    check: &mut OffsetCheckUi,
    screen: egui::Vec2,
) -> (egui::Rect, egui::FullOutput) {
    panel_frame(ctx, check, screen, vec![]);
    panel_frame(ctx, check, screen, vec![]);
    let output = panel_frame(ctx, check, screen, vec![]);
    let lanes = check.playing().and_then(|playing| playing.lanes);
    let placement = panel_placement(egui::Rect::from_min_size(egui::Pos2::ZERO, screen), lanes).0;
    let id = egui::Id::new(("offset_check_play", placement));
    let rect = ctx.memory(|memory| memory.area_rect(id)).expect("panel");
    (rect, output)
}

#[test]
fn the_panel_starts_beside_the_lanes_and_inside_the_window() {
    // A 4K window at 150 %, and a small one.
    for screen in [egui::vec2(2560.0, 1440.0), egui::vec2(1280.0, 720.0)] {
        for lanes in [(0.02, 0.35), (0.65, 0.98), (0.35, 0.65)] {
            let ctx = egui::Context::default();
            let mut check = OffsetCheckUi::default();
            check.begin_for_test(KeyMode::K7, 0);
            check.started();
            check.play_update(Some(lanes));
            // With the press reading shown.
            let mut ring = bmz_render::snapshot::HitErrorRingSnapshot::default();
            (ring.sequence, ring.index, ring.values[1]) = (1, 1, -12);
            check.presses(&ring);
            let (rect, _) = panel_rect(&ctx, &mut check, screen);
            assert!(!check.click_sound());
            let (left, right) = (lanes.0 * screen.x, lanes.1 * screen.x);
            assert!(rect.right() <= left || rect.left() >= right, "{screen:?} {lanes:?} {rect:?}");
            assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, screen).contains_rect(rect));
        }
    }
}

#[test]
fn the_panel_buttons_work_and_keep_no_focus() {
    let ctx = egui::Context::default();
    let screen = egui::vec2(1600.0, 900.0);
    let mut check = OffsetCheckUi::default();
    check.begin_for_test(KeyMode::K7, 0);
    check.started();
    let press = |ctx: &egui::Context, check: &mut OffsetCheckUi, key: &str| {
        // The adjust buttons are not translated.
        let label = match ADJUST_BUTTONS.iter().any(|(label, _)| *label == key) {
            true => key.to_string(),
            false => Localizer::new(AppLocale::Ja).text(key),
        };
        let (_, output) = panel_rect(ctx, check, screen);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()).center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{label:?} is visible"));
        for pressed in [true, false] {
            let button = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            panel_frame(ctx, check, screen, vec![egui::Event::PointerMoved(pos), button]);
        }
    };
    // Before the chart plays there is only the way back.
    press(&ctx, &mut check, "offset-check-decide");
    assert_eq!(check.request(), None);
    press(&ctx, &mut check, "offset-check-cancel");
    assert_eq!(check.request(), Some(PanelRequest::Cancel));

    let mut check = OffsetCheckUi::default();
    check.begin_for_test(KeyMode::K7, 0);
    check.started();
    check.play_update(None);
    // The click is off until ticked, and can be switched back.
    assert!(!check.click_sound());
    for on in [true, false] {
        press(&ctx, &mut check, "offset-check-click");
        assert_eq!(check.click_sound(), on);
    }
    for (label, draft) in [("−5 ms", -5_000), ("+1 ms", -4_000), ("−1 ms", -5_000)] {
        press(&ctx, &mut check, label);
        assert_eq!(check.draft_for_test(), Some(draft));
    }
    press(&ctx, &mut check, "+5 ms");
    press(&ctx, &mut check, "+5 ms");
    assert_eq!(check.draft_for_test(), Some(5_000));
    assert_eq!(ctx.memory(|memory| memory.focused()), None);
    press(&ctx, &mut check, "offset-check-decide");
    assert_eq!(check.request(), Some(PanelRequest::Decide));
    // The panel stays while the screen fades out, and no longer reacts.
    press(&ctx, &mut check, "+5 ms");
    press(&ctx, &mut check, "offset-check-cancel");
    assert_eq!(check.request(), Some(PanelRequest::Decide));
    assert_eq!(check.draft_for_test(), Some(5_000));
}
