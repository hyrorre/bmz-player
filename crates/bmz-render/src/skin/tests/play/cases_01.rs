use super::*;

#[test]
fn default_render_state_does_not_attempt_asset_loading() {
    // Run alone in a fresh process: an accidentally restored OnceLock must not
    // hide first-use I/O merely because another parallel test warmed it already.
    const COLD_PROBE: &str = "BMZ_TEST_DEFAULT_STATE_COLD_PROBE";
    if std::env::var_os(COLD_PROBE).is_none() {
        let module = module_path!().split_once("::").unwrap().1;
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::default_render_state_does_not_attempt_asset_loading"),
                "--nocapture",
            ])
            .env(COLD_PROBE, "1")
            .status()
            .unwrap();
        assert!(status.success(), "cold default-state probe failed");
        return;
    }
    let before = crate::assets::PNG_LOAD_ATTEMPTS.get();
    for _ in 0..2 {
        let manifest = default_skin_manifest();
        let context = SkinContext::default();
        let _renderer = crate::renderer::Renderer::default();
        assert_eq!(context.manifest().play, manifest.play);
        assert!(manifest.play_gauge_frame_image().source_size.is_some());
    }
    assert_eq!(crate::assets::PNG_LOAD_ATTEMPTS.get(), before);
}

#[test]
fn initial_source_sizes_match_bundled_pngs_and_explicit_loading() {
    let initial = default_skin_manifest();
    let root = default_skin_root(); // Intentional test-only reference to checkout assets.
    let loaded = default_skin_manifest_for_root(&root);
    assert_eq!(initial.play, loaded.play);
    let sizes: HashMap<_, _> = initial
        .resolve_textures(&root)
        .into_iter()
        .map(|texture| {
            let asset = load_png_rgba(&texture.path).unwrap();
            (texture.id.0, SkinImageSize { width: asset.width as f32, height: asset.height as f32 })
        })
        .collect();
    for image in [
        initial.play_note_image(),
        initial.play_receptor_image(),
        initial.play_judge_line_image(),
        initial.play_gauge_frame_image(),
        initial.play_gauge_fill_image(),
        initial.play_combo_panel_image(true),
        initial.play_combo_panel_image(false),
    ] {
        assert_eq!(image.source_size, sizes.get(&image.texture).copied());
        for variant in [image.key_even_texture, image.scratch_texture].into_iter().flatten() {
            assert_eq!(image.source_size, sizes.get(&variant).copied());
        }
    }
}

#[test]
fn explicit_default_manifest_sizes_are_specific_to_each_runtime_root() {
    let roots: Vec<_> = (0..2).map(|_| tempfile::tempdir().unwrap()).collect();
    for (root, width) in roots.iter().zip([64, 96]) {
        image::RgbaImage::new(width, 20).save(root.path().join("note.png")).unwrap();
        let manifest = default_skin_manifest_for_root(root.path());
        assert_eq!(
            manifest.play_note_image().source_size,
            Some(SkinImageSize { width: width as f32, height: 20.0 })
        );
    }
    assert_eq!(default_skin_manifest().play_note_image().source_size.unwrap().width, 32.0);
}

#[test]
fn bundled_default_skin_manifest_defines_play_lane_images() {
    let manifest = default_skin_manifest();
    let note = manifest.play_note_image();
    let receptor = manifest.play_receptor_image();
    let judge_line = manifest.play_judge_line_image();
    let gauge_frame = manifest.play_gauge_frame_image();
    let gauge_fill = manifest.play_gauge_fill_image();
    let combo_panel = manifest.play_combo_panel_image(true);
    let combo_panel_inactive = manifest.play_combo_panel_image(false);

    assert_eq!(note.texture, 1);
    assert_eq!(note.texture_for_lane(Lane::Key1), 1);
    assert_eq!(note.texture_for_lane(Lane::Key2), 2);
    assert_eq!(note.texture_for_lane(Lane::Key4), 2);
    assert_eq!(note.texture_for_lane(Lane::Key6), 2);
    assert_eq!(note.texture_for_lane(Lane::Scratch), 3);
    assert_eq!(note.uv, TextureRegion::default());
    assert_eq!(receptor.texture, 4);
    assert_eq!(receptor.texture_for_lane(Lane::Key1), 4);
    assert_eq!(receptor.texture_for_lane(Lane::Key2), 5);
    assert_eq!(receptor.texture_for_lane(Lane::Key4), 5);
    assert_eq!(receptor.texture_for_lane(Lane::Key6), 5);
    assert_eq!(receptor.texture_for_lane(Lane::Scratch), 6);
    assert_eq!(receptor.uv, TextureRegion::default());
    assert_eq!(judge_line.texture, 7);
    assert_eq!(judge_line.uv, TextureRegion::default());
    assert_eq!(gauge_frame.texture, 8);
    assert_eq!(gauge_frame.scale, SkinImageScale::NineSlice);
    assert_eq!(gauge_frame.source_size, Some(SkinImageSize { width: 12.0, height: 48.0 }));
    assert!(matches!(
        gauge_frame.border,
        Some(SkinImageBorder { unit: SkinImageBorderUnit::Pixels, .. })
    ));
    assert_eq!(gauge_fill.texture, 9);
    assert_eq!(gauge_fill.source_size, Some(SkinImageSize { width: 8.0, height: 48.0 }));
    assert_eq!(combo_panel.texture, 10);
    assert_eq!(combo_panel.scale, SkinImageScale::NineSlice);
    assert_eq!(combo_panel.source_size, Some(SkinImageSize { width: 48.0, height: 16.0 }));
    assert!(matches!(
        combo_panel.border,
        Some(SkinImageBorder { unit: SkinImageBorderUnit::Pixels, .. })
    ));
    assert_eq!(combo_panel_inactive.texture, 11);
    assert_eq!(combo_panel_inactive.scale, SkinImageScale::NineSlice);
    assert_eq!(combo_panel_inactive.source_size, Some(SkinImageSize { width: 48.0, height: 16.0 }));
    assert!(matches!(
        combo_panel_inactive.border,
        Some(SkinImageBorder { unit: SkinImageBorderUnit::Pixels, .. })
    ));
}

#[test]
fn bga_destination_renders_placeholder_only_when_chart_has_bga() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "bga": { "id": "bga" },
                "destination": [
                    { "id": "bga", "dst": [{ "x": 10, "y": 20, "w": 30, "h": 40, "a": 128 }] }
                ]
            }
            "#,
    )
    .unwrap();

    let no_bga_items = document.static_render_items(
        &HashMap::new(),
        &SkinDrawState { has_bga: false, ..SkinDrawState::default() },
        &SkinTextState::default(),
    );
    let bga_items = document.static_render_items(
        &HashMap::new(),
        &SkinDrawState { has_bga: true, ..SkinDrawState::default() },
        &SkinTextState::default(),
    );

    assert!(no_bga_items.is_empty());
    assert!(matches!(
        bga_items.as_slice(),
        [SkinRenderItem::Rect {
            rect: Rect { x, y, width, height },
            color: Color { r: 0.0, g: 0.0, b: 0.0, a },
            ..
        }] if approx_eq(*x, 0.1)
            && approx_eq(*y, 0.4)
            && approx_eq(*width, 0.3)
            && approx_eq(*height, 0.4)
            && approx_eq(*a, 128.0 / 255.0)
    ));
}

#[test]
fn bga_destination_is_hidden_when_bga_is_disabled() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "bga": { "id": "bga" },
                "destination": [
                    { "id": "bga", "dst": [{ "x": 10, "y": 20, "w": 30, "h": 40 }] }
                ]
            }
            "#,
    )
    .unwrap();

    let items = document.static_render_items(
        &HashMap::new(),
        &SkinDrawState {
            has_bga: true,
            bga_enabled: false,
            bga_base: Some(SkinBgaFrame {
                texture: SkinTextureId(20000),
                source_size: SkinImageSize { width: 256.0, height: 256.0 },
                tint_r: 1.0,
                tint_g: 1.0,
                tint_b: 1.0,
                tint_a: 1.0,
                is_video: false,
            }),
            ..SkinDrawState::default()
        },
        &SkinTextState::default(),
    );

    assert!(items.is_empty());
}

#[test]
fn bga_option_conditions_still_reflect_song_bga_when_disabled() {
    let disabled = SkinDrawState { has_bga: true, bga_enabled: false, ..SkinDrawState::default() };

    assert!(test_skin_op(40, &[], &disabled));
    assert!(!test_skin_op(41, &[], &disabled));
    assert!(!test_skin_op(170, &[], &disabled));
    assert!(test_skin_op(171, &[], &disabled));

    let enabled_no_song_bga =
        SkinDrawState { has_bga: false, bga_enabled: true, ..SkinDrawState::default() };
    assert!(!test_skin_op(40, &[], &enabled_no_song_bga));
    assert!(test_skin_op(41, &[], &enabled_no_song_bga));
    assert!(test_skin_op(170, &[], &enabled_no_song_bga));
    assert!(!test_skin_op(171, &[], &enabled_no_song_bga));
}

#[test]
fn score_save_and_play_mode_ops_are_scene_scoped() {
    let select = SkinDrawState::default();
    let normal = SkinDrawState {
        play_screen: true,
        score_save_enabled: Some(true),
        ..SkinDrawState::default()
    };
    let replay = SkinDrawState {
        play_screen: true,
        replay_playback: true,
        score_save_enabled: Some(false),
        ..SkinDrawState::default()
    };
    let practice = SkinDrawState {
        play_screen: true,
        practice_mode: true,
        score_save_enabled: Some(false),
        ..SkinDrawState::default()
    };

    assert!(!test_skin_op(60, &[], &select));
    assert!(!test_skin_op(61, &[], &select));
    assert!(!test_skin_op(82, &[], &select));
    assert!(test_skin_op(61, &[], &normal));
    assert!(test_skin_op(82, &[], &normal));
    assert!(!test_skin_op(84, &[], &normal));
    assert!(test_skin_op(60, &[], &replay));
    assert!(!test_skin_op(82, &[], &replay));
    assert!(test_skin_op(84, &[], &replay));
    assert!(test_skin_op(60, &[], &practice));
    assert!(test_skin_op(82, &[], &practice));
    assert!(test_skin_op(1080, &[], &practice));
}

#[test]
fn play_asset_and_loading_ops_reflect_skin_state() {
    let unloaded = SkinDrawState { skin_loaded: false, ..SkinDrawState::default() };
    assert!(test_skin_op(80, &[], &unloaded));
    assert!(!test_skin_op(81, &[], &unloaded));

    let loaded = SkinDrawState::default();
    assert!(!test_skin_op(80, &[], &loaded));
    assert!(test_skin_op(81, &[], &loaded));
    assert!(test_skin_op(190, &[], &loaded));
    assert!(!test_skin_op(191, &[], &loaded));
    assert!(test_skin_op(194, &[], &loaded));
    assert!(!test_skin_op(195, &[], &loaded));

    let with_stagefile = SkinDrawState { has_stagefile: true, ..SkinDrawState::default() };
    assert!(!test_skin_op(190, &[], &with_stagefile));
    assert!(test_skin_op(191, &[], &with_stagefile));

    let with_backbmp = SkinDrawState { has_backbmp: true, ..SkinDrawState::default() };
    assert!(!test_skin_op(194, &[], &with_backbmp));
    assert!(test_skin_op(195, &[], &with_backbmp));
}

#[test]
fn lane_cover_changing_op_is_true_while_lane_cover_is_visible() {
    assert!(!test_skin_op(270, &[], &SkinDrawState::default()));
    assert!(!test_skin_op(
        270,
        &[],
        &SkinDrawState { lane_cover: 0.2, ..SkinDrawState::default() }
    ));
    assert!(test_skin_op(
        270,
        &[],
        &SkinDrawState { lane_cover_changing: true, ..SkinDrawState::default() }
    ));
    assert!(test_skin_op(
        271,
        &[],
        &SkinDrawState { lanecover_enabled: true, ..SkinDrawState::default() }
    ));
}

#[test]
fn play_key_mode_ops_use_play_key_mode() {
    let play_14k = SkinDrawState {
        skin_attempt: crate::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14),
        ),
        ..SkinDrawState::default()
    };

    assert!(test_skin_op(162, &[], &play_14k));
    assert!(!test_skin_op(160, &[], &play_14k));

    let play_6k = SkinDrawState {
        skin_attempt: crate::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K6),
        ),
        ..SkinDrawState::default()
    };
    assert!(test_skin_op(SKIN_OPTION_BMZ_KEY_MODE_BASE + 2, &[], &play_6k));
    assert!(test_skin_op(SKIN_OPTION_BMZ_NO_SCRATCH, &[], &play_6k));
    assert_eq!(skin_state_number(SKIN_REF_BMZ_KEY_MODE, &play_6k), Some(6));
}

#[test]
fn attempt_key_refs_and_buttons_are_replaced_as_one_unit() {
    use crate::snapshot::{SkinKeyState, SkinPlayKeys};
    use KeyMode::*;
    use bmz_core::key_mode::{KeyTransformation::*, PlayKeyModes, SourceKeyMode};

    for (source, change, layout, effective, button, double) in [
        (K7, Native, K7, K7, 0, 0),
        (K14, Native, K14, K14, 0, 0),
        (K5, OpponentBattle, K10, K5, 0, 0),
        (K7, OpponentBattle, K14, K7, 0, 0),
        (K24, OpponentBattle, K48, K24, 0, 0),
        (K7, DoubleBattle { auto_scratch: false }, K14, K14, 2, 2),
        (K7, DoubleBattle { auto_scratch: true }, K14, K14, 2, 3),
        (K7, SpToDp, K14, K14, 0, 0),
        (K7, SevenToNine { keep_seven_key_rules: true }, K9, K7, 1, 0),
        (K7, SevenToNine { keep_seven_key_rules: false }, K9, K9, 1, 0),
        (K7, SevenToSix, K6, K6, 0, 0),
        (K7, SevenToEight, K8, K8, 0, 0),
    ] {
        let modes = PlayKeyModes::try_new(SourceKeyMode::new(source), change).unwrap();
        let plan = SkinAttemptState {
            keys: SkinKeyState::Planned(SkinPlayKeys {
                flip: true,
                ..SkinPlayKeys::new(PlayKeyModes::from_import(K48))
            }),
            hsfix_index: Some(4),
            ..Default::default()
        };
        let mut attempt = plan;
        let actual = SkinAttemptState {
            keys: SkinKeyState::Resolved(SkinPlayKeys {
                seven_to_nine_pattern: 5,
                ..SkinPlayKeys::new(modes)
            }),
            hsfix_index: Some(1),
            ..Default::default()
        };
        attempt.merge_known(actual);
        attempt.merge_known(plan);
        assert_eq!(attempt, actual);
        let state =
            SkinDrawState { skin_attempt: attempt, play_screen: true, ..Default::default() };
        assert_eq!(state.layout_key_mode().raw(), layout);
        for (id, value) in [(19180, source), (1903, effective)] {
            assert_eq!(skin_state_number(id, &state), Some(skin_key_mode_number_i64(value)));
            assert_eq!(skin_state_event_index(id, &state), skin_key_mode_number(value));
        }
        assert_eq!(skin_state_number(1904, &state), Some(effective.lane_count() as i64));
        assert_eq!(skin_state_event_index(54, &state), double);
        assert_eq!(skin_state_event_index(355, &state), button);
        assert_eq!(skin_state_event_index(356, &state), i32::from(double == 3));
        assert_eq!(skin_state_event_index(360, &state), if button == 1 { 5 } else { 0 });
        assert_eq!(test_skin_op(19189, &[], &state), change == SevenToSix);
        assert_eq!(test_skin_op(19197, &[], &state), change == SevenToEight);
    }
}

#[test]
fn play_attempt_refs_use_frozen_source_and_effective_state() {
    let source_ln_bits = SKIN_SOURCE_LN_UNDEFINED_BIT | SKIN_SOURCE_LN_DEFINED_CN_BIT;
    let state = SkinDrawState {
        play_screen: true,
        chart_has_long_notes: Some(true),
        min_bpm: 150.0,
        max_bpm: 150.0,
        skin_attempt: SkinAttemptState {
            display_rule_index: None,
            best_score_options: None,
            chart_records: Default::default(),
            keys: crate::snapshot::SkinKeyState::Resolved(crate::snapshot::SkinPlayKeys {
                seven_to_nine_type: 2,
                ..crate::snapshot::SkinPlayKeys::new(
                    bmz_core::key_mode::PlayKeyModes::try_new(
                        bmz_core::key_mode::SourceKeyMode::new(KeyMode::K7),
                        bmz_core::key_mode::KeyTransformation::SevenToSix,
                    )
                    .unwrap(),
                )
            }),
            source_ln_profile_bits: Some(source_ln_bits),
            session_mode_index: Some(3),
            ghost_display: 0,
            hsfix_index: Some(4),
            gauge_auto_shift_index: Some(2),
            bottom_shiftable_gauge_index: Some(1),
            judge_algorithm_index: Some(2),
            ln_mode_index: Some(2),
            has_bga: Some(false),
            has_random_sequence: Some(true),
        },
        ..SkinDrawState::default()
    };

    assert_eq!(skin_state_number(SKIN_REF_BMZ_KEY_MODE, &state), Some(6));
    assert_eq!(skin_state_number(SKIN_REF_BMZ_SOURCE_KEY_MODE, &state), Some(7));
    assert_eq!(skin_state_number(SKIN_REF_BMZ_SOURCE_LN_PROFILE, &state), Some(5));
    assert_eq!(skin_state_number(SKIN_REF_BMZ_SELECT_SESSION_MODE, &state), Some(3));
    assert_eq!(skin_state_number(54, &state), Some(0));
    let flip = SkinDrawState {
        skin_attempt: SkinAttemptState {
            keys: crate::snapshot::SkinKeyState::Resolved(crate::snapshot::SkinPlayKeys {
                flip: true,
                ..crate::snapshot::SkinPlayKeys::new(
                    bmz_core::key_mode::PlayKeyModes::try_new(
                        bmz_core::key_mode::SourceKeyMode::new(KeyMode::K14),
                        bmz_core::key_mode::KeyTransformation::Native,
                    )
                    .unwrap(),
                )
            }),
            ..state.skin_attempt
        },
        ..state.clone()
    };
    assert_eq!(skin_state_number(54, &flip), Some(1));
    assert_eq!(skin_state_number(55, &state), Some(4));
    assert_eq!(skin_state_number(78, &state), Some(2));
    assert_eq!(skin_state_number(308, &state), Some(2));
    assert_eq!(skin_state_number(340, &state), Some(2));
    assert_eq!(skin_state_number(341, &state), Some(1));
    assert_eq!(skin_state_number(360, &state), Some(0));
    let nine = SkinDrawState {
        skin_attempt: SkinAttemptState {
            keys: crate::snapshot::SkinKeyState::Resolved(crate::snapshot::SkinPlayKeys {
                seven_to_nine_pattern: 5,
                seven_to_nine_type: 2,
                ..crate::snapshot::SkinPlayKeys::new(
                    bmz_core::key_mode::PlayKeyModes::try_new(
                        bmz_core::key_mode::SourceKeyMode::new(KeyMode::K7),
                        bmz_core::key_mode::KeyTransformation::SevenToNine {
                            keep_seven_key_rules: true,
                        },
                    )
                    .unwrap(),
                )
            }),
            ..state.skin_attempt
        },
        ..state.clone()
    };
    assert_eq!(skin_state_number(360, &nine), Some(5));
    assert_eq!(skin_state_number(361, &state), Some(2));
    assert_eq!(skin_image_index_number(308, &state), Some(2));
    assert_eq!(skin_image_index_number(360, &nine), Some(5));
    assert_eq!(skin_image_index_number(361, &state), Some(2));
    assert_eq!(skin_state_event_index(360, &nine), 5);
    assert_eq!(skin_state_event_index(361, &state), 2);
    assert_eq!(skin_state_event_index(308, &state), 2);

    assert!(test_skin_op(SKIN_OPTION_BMZ_KEY_MODE_BASE + 2, &[], &state));
    assert!(test_skin_op(SKIN_OPTION_BMZ_SOURCE_KEY_MODE_BASE + 3, &[], &state));
    assert!(test_skin_op(SKIN_OPTION_BMZ_SEVEN_TO_SIX, &[], &state));
    assert!(!test_skin_op(SKIN_OPTION_BMZ_SEVEN_TO_EIGHT, &[], &state));
    let seven_to_eight = SkinDrawState {
        skin_attempt: SkinAttemptState {
            keys: crate::snapshot::SkinKeyState::Resolved(crate::snapshot::SkinPlayKeys {
                ..crate::snapshot::SkinPlayKeys::new(
                    bmz_core::key_mode::PlayKeyModes::try_new(
                        bmz_core::key_mode::SourceKeyMode::new(KeyMode::K7),
                        bmz_core::key_mode::KeyTransformation::SevenToEight,
                    )
                    .unwrap(),
                )
            }),
            ..state.skin_attempt
        },
        ..state.clone()
    };
    assert!(!test_skin_op(SKIN_OPTION_BMZ_SEVEN_TO_SIX, &[], &seven_to_eight));
    assert!(test_skin_op(SKIN_OPTION_BMZ_SEVEN_TO_EIGHT, &[], &seven_to_eight));
    assert!(test_skin_op(SKIN_OPTION_BMZ_SOURCE_LN_UNDEFINED, &[], &state));
    assert!(test_skin_op(SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_CN, &[], &state));
    assert!(test_skin_op(SKIN_OPTION_BMZ_SOURCE_LN_MIXED, &[], &state));
    assert!(test_skin_op(SKIN_OPTION_BMZ_SOURCE_LN_PROFILE_AVAILABLE, &[], &state));
    assert!(test_skin_op(170, &[], &state));
    assert!(test_skin_op(176, &[], &state));
    assert!(test_skin_op(179, &[], &state));
}

#[test]
fn play_rank_ops_reflect_current_ex_score() {
    let aa_state = SkinDrawState {
        ex_score: 1556,
        total_notes: 1000,
        past_notes: 1000,
        ..SkinDrawState::default()
    };
    let aaa_state = SkinDrawState {
        ex_score: 1800,
        total_notes: 1000,
        past_notes: 1000,
        ..SkinDrawState::default()
    };
    let current_aaa_state = SkinDrawState {
        ex_score: 90,
        total_notes: 1000,
        past_notes: 50,
        ..SkinDrawState::default()
    };
    let before_first_note_state = SkinDrawState { total_notes: 1000, ..SkinDrawState::default() };

    assert!(test_skin_op(201, &[], &aa_state));
    assert!(!test_skin_op(200, &[], &aa_state));
    assert!(test_skin_op(200, &[], &aaa_state));
    assert!(test_skin_op(200, &[], &current_aaa_state));
    assert!(test_skin_op(200, &[], &before_first_note_state));
}

#[test]
fn bga_destination_renders_current_bga_images() {
    let document: SkinDocument = serde_json::from_str(
            r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "bga": { "id": "bga" },
                "destination": [
                    { "id": "bga", "stretch": 1, "dst": [{ "x": 10, "y": 20, "w": 30, "h": 40, "a": 128 }] }
                ]
            }
            "#,
        )
        .unwrap();

    let items = document.static_render_items(
        &HashMap::new(),
        &SkinDrawState {
            has_bga: true,
            bga_base: Some(SkinBgaFrame {
                texture: SkinTextureId(20000),
                source_size: SkinImageSize { width: 256.0, height: 128.0 },
                tint_r: 1.0,
                tint_g: 1.0,
                tint_b: 1.0,
                tint_a: 1.0,
                is_video: false,
            }),
            bga_layer: Some(SkinBgaFrame {
                texture: SkinTextureId(20001),
                source_size: SkinImageSize { width: 256.0, height: 256.0 },
                tint_r: 1.0,
                tint_g: 1.0,
                tint_b: 1.0,
                tint_a: 1.0,
                is_video: false,
            }),
            ..SkinDrawState::default()
        },
        &SkinTextState::default(),
    );

    assert!(matches!(
        items.as_slice(),
        [
            SkinRenderItem::Image {
                texture: SkinTextureId(20000),
                rect: Rect { x, y, width, height },
                tint: Color { a, .. },
                ..
            },
            SkinRenderItem::Image { texture: SkinTextureId(20001), .. },
        ] if approx_eq(*x, 0.1)
            && approx_eq(*y, 0.525)
            && approx_eq(*width, 0.3)
            && approx_eq(*height, 0.15)
            && approx_eq(*a, 128.0 / 255.0)
    ));
}

#[test]
fn bga_destination_renders_poor_bga_instead_of_base_and_layer() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "bga": { "id": "bga" },
                "destination": [
                    { "id": "bga", "dst": [{ "x": 10, "y": 20, "w": 30, "h": 40 }] }
                ]
            }
            "#,
    )
    .unwrap();

    let items = document.static_render_items(
        &HashMap::new(),
        &SkinDrawState {
            has_bga: true,
            bga_base: Some(SkinBgaFrame {
                texture: SkinTextureId(20000),
                source_size: SkinImageSize { width: 256.0, height: 256.0 },
                tint_r: 1.0,
                tint_g: 1.0,
                tint_b: 1.0,
                tint_a: 1.0,
                is_video: false,
            }),
            bga_layer: Some(SkinBgaFrame {
                texture: SkinTextureId(20001),
                source_size: SkinImageSize { width: 256.0, height: 256.0 },
                tint_r: 1.0,
                tint_g: 1.0,
                tint_b: 1.0,
                tint_a: 1.0,
                is_video: false,
            }),
            bga_poor: Some(SkinBgaFrame {
                texture: SkinTextureId(20002),
                source_size: SkinImageSize { width: 256.0, height: 256.0 },
                tint_r: 1.0,
                tint_g: 1.0,
                tint_b: 1.0,
                tint_a: 1.0,
                is_video: false,
            }),
            ..SkinDrawState::default()
        },
        &SkinTextState::default(),
    );

    assert!(matches!(
        items.as_slice(),
        [SkinRenderItem::Image { texture: SkinTextureId(20002), .. }]
    ));
}

#[test]
fn bga_destination_uses_profile_stretch_when_destination_omits_stretch() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "bga": { "id": "bga" },
                "destination": [
                    { "id": "bga", "dst": [{ "x": 10, "y": 20, "w": 30, "h": 40 }] }
                ]
            }
            "#,
    )
    .unwrap();

    let items = document.static_render_items(
        &HashMap::new(),
        &SkinDrawState {
            has_bga: true,
            bga_base: Some(SkinBgaFrame {
                texture: SkinTextureId(20000),
                source_size: SkinImageSize { width: 256.0, height: 128.0 },
                tint_r: 1.0,
                tint_g: 1.0,
                tint_b: 1.0,
                tint_a: 1.0,
                is_video: false,
            }),
            bga_stretch: 1,
            ..SkinDrawState::default()
        },
        &SkinTextState::default(),
    );

    assert!(matches!(
        items.as_slice(),
        [SkinRenderItem::Image {
            texture: SkinTextureId(20000),
            rect: Rect { x, y, width, height },
            ..
        }] if approx_eq(*x, 0.1)
            && approx_eq(*y, 0.525)
            && approx_eq(*width, 0.3)
            && approx_eq(*height, 0.15)
    ));
}

#[test]
fn lr2_unspecified_stretch_keeps_ordinary_image_geometry() {
    let rect = Rect { x: 0.1, y: 0.2, width: 0.3, height: 0.4 };
    let uv = TextureRegion { x: 0.0, y: 0.0, width: 1.0, height: 1.0 };
    let source = SkinImageSize { width: 256.0, height: 128.0 };
    for stretch in [-1, 0] {
        let (actual_rect, actual_uv) =
            stretch_skin_image_geometry(stretch, rect, uv, source, 100, 100);
        assert_eq!(actual_rect, rect);
        assert_eq!(actual_uv, uv);
    }
}

#[test]
fn bga_destination_stretch_overrides_profile_stretch() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "bga": { "id": "bga" },
                "destination": [
                    { "id": "bga", "stretch": 0, "dst": [{ "x": 10, "y": 20, "w": 30, "h": 40 }] }
                ]
            }
            "#,
    )
    .unwrap();

    let items = document.static_render_items(
        &HashMap::new(),
        &SkinDrawState {
            has_bga: true,
            bga_base: Some(SkinBgaFrame {
                texture: SkinTextureId(20000),
                source_size: SkinImageSize { width: 256.0, height: 128.0 },
                tint_r: 1.0,
                tint_g: 1.0,
                tint_b: 1.0,
                tint_a: 1.0,
                is_video: false,
            }),
            bga_stretch: 1,
            ..SkinDrawState::default()
        },
        &SkinTextState::default(),
    );

    assert!(matches!(
        items.as_slice(),
        [SkinRenderItem::Image {
            texture: SkinTextureId(20000),
            rect: Rect { x, y, width, height },
            ..
        }] if approx_eq(*x, 0.1)
            && approx_eq(*y, 0.4)
            && approx_eq(*width, 0.3)
            && approx_eq(*height, 0.4)
    ));
}

#[test]
fn song_bga_options_are_evaluated_from_draw_state() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "source": [{ "id": "src", "path": "dummy.png" }],
                "image": [
                    { "id": "no-bga", "src": "src", "x": 0, "y": 0, "w": 10, "h": 10 },
                    { "id": "has-bga", "src": "src", "x": 0, "y": 0, "w": 10, "h": 10 }
                ],
                "destination": [
                    { "id": "no-bga", "op": [170], "dst": [{ "x": 0, "y": 0, "w": 10, "h": 10 }] },
                    { "id": "has-bga", "op": [171], "dst": [{ "x": 20, "y": 0, "w": 10, "h": 10 }] }
                ]
            }
            "#,
    )
    .unwrap();
    let sources = HashMap::from([(
        "src".to_string(),
        SkinDocumentTexture {
            source_id: "src".to_string(),
            texture: SkinTextureId(1),
            source_size: SkinImageSize { width: 10.0, height: 10.0 },
        },
    )]);

    let no_bga_items = document.static_image_render_items(
        &sources,
        &SkinDrawState { has_bga: false, ..SkinDrawState::default() },
    );
    let bga_items = document.static_image_render_items(
        &sources,
        &SkinDrawState { has_bga: true, ..SkinDrawState::default() },
    );

    assert!(matches!(
        no_bga_items.as_slice(),
        [SkinRenderItem::Image { rect: Rect { x, .. }, .. }] if approx_eq(*x, 0.0)
    ));
    assert!(matches!(
        bga_items.as_slice(),
        [SkinRenderItem::Image { rect: Rect { x, .. }, .. }] if approx_eq(*x, 0.2)
    ));
}

#[test]
fn static_render_items_split_at_notes_marker() {
    let document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 100,
                "h": 100,
                "source": [{ "id": 1, "path": "system.png" }],
                "image": [
                    { "id": "behind", "src": 1, "x": 0, "y": 0, "w": 8, "h": 8 },
                    { "id": "cover", "src": 1, "x": 0, "y": 0, "w": 8, "h": 8 },
                    { "id": "frame", "src": 1, "x": 0, "y": 0, "w": 8, "h": 8 }
                ],
                "destination": [
                    { "id": "behind", "dst": [{ "x": 0, "y": 0, "w": 100, "h": 100 }] },
                    { "id": "notes" },
                    { "id": "cover", "dst": [{ "x": 10, "y": 10, "w": 20, "h": 20 }] },
                    { "id": "frame", "dst": [{ "x": 5, "y": 5, "w": 90, "h": 90 }] }
                ]
            }
            "#,
    )
    .unwrap();
    let sources = mock_source("1", 8.0, 8.0);

    let (behind, front, failed_overlay) = document.static_render_items_split(
        &sources,
        &SkinDrawState::default(),
        &SkinTextState::default(),
    );

    // `{"id":"notes"}` マーカーより前の destination は背面、後ろは前面に入る。
    assert_eq!(behind.len(), 1, "behind = destinations before the notes marker");
    assert_eq!(front.len(), 2, "front = destinations after the notes marker");
    assert!(failed_overlay.is_empty());
    // 結合版 static_render_items は behind→front→failed の順で全アイテムを返す。
    let all = document.static_render_items(
        &sources,
        &SkinDrawState::default(),
        &SkinTextState::default(),
    );
    assert_eq!(all.len(), 3);
}

#[test]
fn lift_judge_line_at_note_origin_follows_destination_order() {
    let mut document: SkinDocument = serde_json::from_str(
        r#"
            {
                "type": 0,
                "w": 720,
                "h": 720,
                "source": [{ "id": 1, "path": "system.png" }],
                "image": [
                    { "id": "backdrop", "src": 1, "x": 0, "y": 0, "w": 8, "h": 8 },
                    { "id": 15, "src": 1, "x": 16, "y": 0, "w": 8, "h": 8 },
                    { "id": "note", "src": 1, "x": 0, "y": 0, "w": 51, "h": 36 }
                ],
                "destination": [
                    { "id": "backdrop", "dst": [{ "x": 0, "y": 0, "w": 720, "h": 720 }] },
                    { "id": 15, "offset": 3, "dst": [{ "x": 76, "y": 357, "w": 431, "h": 8 }] },
                    { "id": "notes" }
                ],
                "note": {
                    "id": "notes",
                    "note": ["note"],
                    "dst": [{ "x": 168, "y": 345, "w": 51, "h": 723 }]
                }
            }
            "#,
    )
    .unwrap();
    let sources = mock_source("1", 720.0, 720.0);

    for after_notes in [false, true] {
        if after_notes {
            document.destination.swap(1, 2);
        }
        let (behind, front, failed_overlay) = document.static_render_items_split(
            &sources,
            &SkinDrawState::default(),
            &SkinTextState::default(),
        );
        assert_eq!(behind.len(), if after_notes { 1 } else { 2 });
        assert_eq!(front.len(), usize::from(after_notes));
        assert!(failed_overlay.is_empty());
        let line = if after_notes { front.first() } else { behind.last() };
        assert!(matches!(
            line,
            Some(SkinRenderItem::Image { rect, .. })
                if approx_eq(rect.y, 355.0 / 720.0)
                    && approx_eq(rect.height, 8.0 / 720.0)
        ));
    }
}
