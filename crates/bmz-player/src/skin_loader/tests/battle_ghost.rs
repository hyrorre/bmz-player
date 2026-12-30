//! Exercise a live G-BATTLE session through the installed WMII 5K/7K skins.
use super::*;
use crate::config::profile_config::ProfileConfig;
use crate::screens::play_session::{BattleOpponentOptions, PlaySessionOptions, build_game_session};
use crate::screens::play_snapshot::build_render_snapshot;
use crate::select_options::{ArrangeOption, DoubleOption};
use bmz_chart::import::{BmsRandomSource, import_chart_bytes_with_random_source};
use bmz_core::input::InputKind;
use bmz_core::judge::Judge;
use bmz_core::lane::Lane;
use bmz_core::replay::ReplayEvent;
use bmz_gameplay::replay::ReplayPlayer;
use bmz_render::renderer::SurfaceSize;
use bmz_render::snapshot::RenderSnapshot;

fn battle_frames(keys: u8) -> Vec<(&'static str, RenderSnapshot, &'static str)> {
    let (mode, expanded, last) = match keys {
        5 => (KeyMode::K5, KeyMode::K10, 5),
        7 => (KeyMode::K7, KeyMode::K14, 9),
        _ => unreachable!(),
    };
    let bms = format!("#TITLE G-BATTLE\n#BPM 120\n#00211:01010101\n#0031{last}:01\n");
    let mut primary = import_chart_bytes_with_random_source(
        Path::new("battle.bms"),
        bms.as_bytes(),
        BmsRandomSource::Seed(None),
        false,
    )
    .unwrap()
    .chart;
    let opponent = Arc::new(primary.clone());
    crate::screens::play_session::expand_opponent_for_test(&mut primary);
    let primary = Arc::new(primary);
    assert_eq!(
        (opponent.layout_key_mode().raw(), primary.layout_key_mode().raw()),
        (mode, expanded)
    );
    let notes = &opponent.lane_notes[Lane::Key1.index()];
    let seed = BattleOpponentOptions {
        ghost: None,
        replay_player: None,
        replay_judge_rate_percent: 100,
        gauge: None,
        arrange: ArrangeOption::Normal,
        arrange_2p: ArrangeOption::Normal,
        double_option: DoubleOption::Off,
        arrange_seed: None,
        arrange_seed_2p: None,
        legacy_arrange_seed: false,
        packed_seed: Some(42),
        lr2_seed: None,
        bms_random_choices: None,
        bms_switch_choices: None,
        arrange_pattern: None,
        s_random_scheme: Default::default(),
        s_random_scheme_2p: None,
        h_random_threshold_ms: None,
        lr2_read_version: Default::default(),
        bmz_chart_modifiers: None,
    };
    let ghost = BattleOpponentOptions {
        ghost: Some(Arc::from([Judge::PGreat, Judge::Great, Judge::Poor, Judge::Good, Judge::Bad])),
        ..seed.clone()
    };
    // Only the second note is pressed in the replay.
    let replay = BattleOpponentOptions {
        replay_player: Some(ReplayPlayer {
            events: vec![ReplayEvent {
                lane: Lane::Key1,
                kind: InputKind::Press,
                time: notes[1].time,
                applied_after: None,
                device_kind: Default::default(),
                scratch_direction: None,
            }],
            ..Default::default()
        }),
        ..seed.clone()
    };
    let mut frames = Vec::new();
    for (name, target, index, ex, sprite) in [
        ("off", None, 1, 4, "judgef-pg"),
        ("seed", Some(seed), 1, 4, "judgef-pg"),
        ("replay", Some(replay), 1, 2, "judgef-pg"),
        ("ghost-great", Some(ghost.clone()), 1, 3, "judgef-gr"),
        ("ghost-poor", Some(ghost), 2, 3, "judgef-pr"),
    ] {
        let mut session = build_game_session(
            primary.clone(),
            &ProfileConfig::new_default("test", "Test", 1),
            PlaySessionOptions {
                session_mode: SessionMode::GBattle,
                opponent_chart: target.as_ref().map(|_| opponent.clone()),
                battle_opponent: target,
                ..Default::default()
            },
        );
        let mut audio = bmz_audio_contract::queue::ScheduledSoundQueue::new();
        for note in &notes[..=index] {
            session.audio_clock.pause_at(note.time);
            bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
        }
        let now = TimeUs(notes[index].time.0 + 10_000);
        let mut snapshot = build_render_snapshot(&session, now, &session.recent_judgements, None);
        snapshot.ready_elapsed_time = Some(now);
        assert_eq!(
            snapshot.skin_attempt.keys.source_key_mode(),
            Some(bmz_core::key_mode::SourceKeyMode::new(mode))
        );
        assert_eq!(snapshot.ex_score, 0);
        assert_eq!(snapshot.opponent.as_ref().unwrap().ex_score, ex, "{keys}K {name}");
        frames.push((name, snapshot, sprite));
    }
    frames
}

#[test]
#[ignore = "requires BMZ_BATTLE_SKIN_ROOT with WMII_FHD and an offscreen GPU"]
fn wmii_battle_ghost_renders_opponent_judges() {
    let root = PathBuf::from(std::env::var_os("BMZ_BATTLE_SKIN_ROOT").expect("skin root"));
    let output = std::env::var_os("BMZ_BATTLE_PREVIEW_DIR").map(PathBuf::from);
    let size = SurfaceSize { width: 1920, height: 1080 };
    for keys in [5, 7] {
        let path = root.join(format!("WMII_FHD/play/play{keys}ac_battle.luaskin"));
        assert!(path.is_file(), "missing {}", path.display());
        let decoded = decode_beatoraja_skin_request(BeatorajaSkinDecodeRequest {
            skin_path: &path,
            kind: SkinKind::Play,
            options: &BTreeMap::new(),
            files: &BTreeMap::new(),
            runtime_state: &LuaLoadRuntimeState::default(),
            library_roots: std::slice::from_ref(&root),
            pinned_sources: None,
            document_cache: None,
            source_cache: None,
            texture_cache: None,
            font_cache: None,
            installed_fonts: None,
        })
        .unwrap();
        let label = decoded.document.image.iter().find(|i| i.id == "judgef-pg").unwrap();
        let atlas = decoded.sources.iter().find(|s| s.source_id == label.src).unwrap();
        let (texture_id, height) = (atlas.texture.0, atlas.size.height);
        let mut renderer = Renderer::default();
        renderer.attach_offscreen(size).unwrap();
        install_decoded_skin(&mut renderer, decoded, SkinManifest::default()).unwrap();
        for (name, snapshot, sprite) in battle_frames(keys) {
            renderer.render_scene(AppSceneSnapshot::Play(snapshot)).unwrap();
            let pixels = renderer.read_offscreen_rgba().unwrap();
            if let Some(dir) = &output {
                fs::create_dir_all(dir).unwrap();
                image::save_buffer(
                    dir.join(format!("wmii-{keys}k-{name}.png")),
                    &pixels,
                    size.width,
                    size.height,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            let document = renderer.play_skin_document().unwrap();
            let image = document.image.iter().find(|i| i.id == sprite).unwrap();
            let rows = (image.y as f32 - 0.5)..(image.y + image.h) as f32;
            assert!(
                renderer.last_plan().unwrap().commands.iter().any(|command| matches!(
                    command, DrawCommand::Image { texture, rect, uv, tint, .. }
                        if texture.0 == texture_id && rect.x > 0.5 && tint.a > 0.0
                            && uv.x < 0.01 && rows.contains(&(uv.y * height))
                )),
                "{keys}K {name}: missing 2P {sprite}"
            );
        }
    }
}
