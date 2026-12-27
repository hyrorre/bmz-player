use super::*;
use crate::config::profile_config::{GaugeAutoShiftConfig, ProfileConfig};
use crate::i18n::{AppLocale, Localizer};
use crate::select_detail_options::{CATALOG, DetailContext};
use bmz_render::scene::detail_options::{DetailOptionsSnapshot, detail_options_viewport};

pub(super) fn decode_experimental(path: &Path, kind: SkinKind) -> anyhow::Result<DecodedSkin> {
    decode_with_shared_fonts(
        path,
        kind,
        &BTreeMap::from([("bmz_detail_options".into(), "1".into())]),
    )
}

#[test]
fn detail_default_skin_preserves_song_info_when_closed() {
    let path = default_skin_document_path_from_paths(&test_app_paths(), SkinKind::Select);
    for experimental in [false, true] {
        let decoded = if experimental {
            decode_experimental(&path, SkinKind::Select)
        } else {
            decode_with_shared_fonts(&path, SkinKind::Select, &BTreeMap::new())
        }
        .unwrap();
        let mut ids = std::collections::HashSet::new();
        for text in &decoded.document.text {
            assert!(ids.insert(&text.id), "duplicate text ID: {:?}", text.id);
        }
        let mut renderer = Renderer::default();
        install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
            .unwrap();
        renderer.prepare_scene(AppSceneSnapshot::Select(SelectSnapshot {
            selected_title: "Selected chart title".into(),
            rows: vec![bmz_render::scene::SelectRowSnapshot {
                title: "Selected chart title".into(),
                is_folder: true,
                kind: bmz_render::scene::SelectRowKind::Folder,
                folder_lamp_counts: [12345, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                ..Default::default()
            }],
            time: TimeUs(2_000_000),
            ..Default::default()
        }));
        let commands = &renderer.last_plan().unwrap().commands;
        for expected in ["Selected chart title", "12345"] {
            assert!(
                commands.iter().any(|command| matches!(command,
                DrawCommand::Text { text, .. } if text == expected)),
                "experimental={experimental}: missing {expected}"
            );
        }
    }
}

#[test]
fn detail_experimental_off_keeps_legacy_default() {
    assert_detail_options_toggle("default/select.json");
}

#[test]
fn detail_experimental_off_keeps_legacy_mz_select() {
    assert_detail_options_toggle("mz-select/music_select.luaskin");
}

#[test]
fn detail_experimental_off_keeps_legacy_luxez_flat() {
    assert_detail_options_toggle("Luxez-Flat/music_select.luaskin");
}

fn assert_detail_options_toggle(name: &str) {
    let path = test_app_paths().resource_dir.join("skins").join(name);
    assert!(path.exists());
    let old = decode_with_shared_fonts(&path, SkinKind::Select, &BTreeMap::new()).unwrap();
    assert!(!old.document.uses_detail_options(), "{name}: defaults off");
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, old, bmz_render::skin::default_skin_manifest()).unwrap();
    let mut s = snapshot(AppLocale::En, cursor_of(304));
    s.time = TimeUs(2_000_000);
    renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
    assert!(!renderer.last_plan().unwrap().commands.iter().any(|command| matches!(command,
            DrawCommand::Text { text, .. } if text == "GREEN NUMBER")));
    let new = decode_experimental(&path, SkinKind::Select).unwrap();
    assert!(new.document.bmz_detail_options_numbers);
    install_decoded_skin(&mut renderer, new, bmz_render::skin::default_skin_manifest()).unwrap();
    for cursor in [cursor_of(304), cursor_of(702)] {
        s = if name.starts_with("default") {
            snapshot(AppLocale::En, cursor)
        } else {
            menu_snapshot(AppLocale::En, cursor)
        };
        s.time = TimeUs(2_000_000);
        renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
        let row = s.detail_options.as_ref().unwrap().selected().unwrap();
        assert!(renderer.last_plan().unwrap().commands.iter().any(|command| matches!(command,
                DrawCommand::Text { text, .. } if text == &row.value_label)));
        assert!(!renderer.last_plan().unwrap().commands.iter().any(|command| matches!(command,
                DrawCommand::Text { text, .. } if text == "+" || text == "−")));
        for direction in 0..2 {
            let (x, y) = if name.starts_with("default") {
                ((64.0 + 165.0 * 3.0 + 42.0 + direction as f32 * 75.0) / 1280.0, 225.0 / 720.0)
            } else {
                ((9.0 + 274.0 * 3.0 + 68.0 + direction as f32 * 122.0) / 1920.0, 355.0 / 1080.0)
            };
            // Removing the buttons must also remove their invisible edit targets.
            let hit = renderer.select_skin_click_hit(&s, x, y);
            assert!(
                hit.as_ref().is_none_or(|hit| matches!(
                    hit.target,
                    bmz_render::skin::SkinClickTarget::Event { event_id, .. }
                        if legacy_equivalent_event(event_id) == 19313
                )),
                "{name}: {hit:?}"
            );
        }
    }
}

/// Asserts that number rows show their value in an unselected button: the centre
/// column of a numeric item draws nothing from the cursor `region` of the source
/// whose id or path is `source`, while a choice row there still does.
pub(super) fn assert_number_values_unselected(
    decoded: DecodedSkin,
    source: &str,
    region: (f32, f32, f32, f32),
) {
    let texture = bmz_render::plan::TextureId(
        decoded
            .sources
            .iter()
            .find(|s| s.source_id == source || s.path.ends_with(source))
            .unwrap()
            .texture
            .0,
    );
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    for (id, highlighted) in [(304, false), (702, false), (104, true)] {
        let s = menu_snapshot(AppLocale::Ja, cursor_of(id));
        renderer.prepare_scene(AppSceneSnapshot::Select(s));
        let drawn = renderer.last_plan().unwrap().commands.iter().any(|command| {
            let DrawCommand::Image { texture: t, rect, uv, source_size: Some(size), .. } = command
            else {
                return false;
            };
            let (x0, y0) = (uv.x * size.width, uv.y * size.height);
            let (x1, y1) = (x0 + uv.width * size.width, y0 + uv.height * size.height);
            // The centre column starts at 831; its glow may reach 19 px further left.
            *t == texture
                && (820.0..1100.0).contains(&(rect.x * 1920.0))
                && x0 >= region.0 - 0.5
                && y0 >= region.1 - 0.5
                && x1 <= region.2 + 0.5
                && y1 <= region.3 + 0.5
        });
        assert_eq!(drawn, highlighted, "item {id}");
    }
}

/// Asserts that every visible column draws its left frame piece (`size` in
/// 1920x1080 canvas pixels, at the column's left edge) from the source that
/// `source_x` assigns to the row's category, that all categories appear, and
/// that the selected centre column is raised by 24 px.
pub(super) fn assert_frames_follow_categories(
    renderer: &mut Renderer,
    cases: Vec<(i64, SelectSnapshot)>,
    size: (f32, f32),
    source_x: impl Fn(i64) -> f32,
) {
    let mut seen = std::collections::BTreeSet::new();
    for (id, s) in cases {
        renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
        let commands = &renderer.last_plan().unwrap().commands;
        let panel =
            s.detail_options.as_ref().or(s.detail_options_closing.as_ref().map(|c| &c.panel));
        let mut tops = Vec::new();
        for slot in 0..7 {
            let category = panel.unwrap().row(slot).unwrap().category_id;
            seen.insert(category);
            let pieces: Vec<_> = commands
                .iter()
                .filter_map(|command| match command {
                    DrawCommand::Image { rect, uv, source_size: Some(source), .. }
                        if (rect.width * 1920.0 - size.0).abs() < 0.1
                            && (rect.height * 1080.0 - size.1).abs() < 0.1
                            && (rect.x * 1920.0 - (9.0 + 274.0 * slot as f32)).abs() < 0.5 =>
                    {
                        Some((uv.x * source.width, rect.y * 1080.0))
                    }
                    _ => None,
                })
                .collect();
            tops.push(pieces.first().map_or(f32::NAN, |piece| piece.1));
            let mut sources: Vec<_> = pieces.iter().map(|piece| piece.0).collect();
            // Skins may layer a dim and a bright rim of the same colour.
            sources.dedup();
            assert!(
                matches!(sources.as_slice(), [x] if (*x - source_x(category)).abs() < 0.01),
                "item {id}, slot {slot}, category {category}: {sources:?}"
            );
        }
        // The selected item's centre column stands 24 px above its neighbours.
        for (slot, top) in tops.iter().enumerate().filter(|(slot, _)| *slot != 3) {
            assert!((top - tops[3] - 24.0).abs() < 0.5, "item {id}, slot {slot}: tops {tops:?}");
        }
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), [1, 2, 4, 5, 6, 7, 8]);
}

/// Display index of a stable item ID, so tests survive catalog reordering.
/// The exiting detail panel is only drawn: clicks and sliders hit the select
/// screen exactly as they would once the panel has gone. Returns the click hits.
pub(super) fn assert_exit_passes_pointer_input(
    renderer: &Renderer,
    s: &SelectSnapshot,
    points: &[(f32, f32)],
) -> Vec<Option<bmz_render::skin::SkinClickHit>> {
    assert!(s.closing_detail_options().is_some());
    let closed = SelectSnapshot { detail_options_closing: None, ..s.clone() };
    let hit_at = renderer.prepare_select_skin_click_test(s);
    points
        .iter()
        .map(|&(x, y)| {
            let hit = hit_at(x, y);
            assert_eq!(hit, renderer.select_skin_click_hit(&closed, x, y));
            assert!(!hit.is_some_and(|hit| matches!(hit.target,
                bmz_render::skin::SkinClickTarget::Event { event_id, .. }
                    if bmz_render::skin::is_detail_options_event(event_id))));
            assert_eq!(
                renderer.select_skin_slider_hit(s, x, y),
                renderer.select_skin_slider_hit(&closed, x, y)
            );
            hit
        })
        .collect()
}

pub(super) fn cursor_of(id: i64) -> usize {
    CATALOG.iter().position(|item| item.id == id).unwrap()
}

pub(super) fn snapshot(locale: AppLocale, cursor: usize) -> SelectSnapshot {
    let mut p = ProfileConfig::new_default("test", "Test", 0);
    p.play.rule_mode = bmz_gameplay::rule::RuleMode::Lr2Oraja;
    for provider in &mut p.ir.providers {
        provider.provider_key = provider.provider.clone();
        provider.enabled = true;
    }
    p.ir.primary_provider = p.ir.providers[0].provider_key.clone();
    let text = Localizer::new(locale);
    SelectSnapshot {
        rule_mode_index: crate::skin_extension::rule_mode_index(p.play.rule_mode),
        option_panel: 2,
        option_panel_time: TimeUs(500_000),
        detail_options: Some(std::sync::Arc::new(DetailOptionsSnapshot {
            cursor,
            viewport_start: detail_options_viewport(cursor, CATALOG.len()),
            menu_geometry: None,
            items: CATALOG
                .iter()
                .map(|item| {
                    item.row(
                        &p,
                        DetailContext {
                            mode: Some(InputKeyMode::K7),
                            gas: GaugeAutoShiftConfig::Off,
                            practice: false,
                            course: false,
                        },
                        &text,
                    )
                })
                .collect(),
            title: text.text("detail-options-title"),
            scope_label: if CATALOG[cursor].mode_scoped || CATALOG[cursor].id == 801 {
                "7K".into()
            } else {
                text.text("detail-options-scope-global")
            },
            guide: text.text(CATALOG[cursor].guide_key(false)),
            position: format!("{} / {}", cursor + 1, CATALOG.len()),
        })),
        ..Default::default()
    }
}

pub(super) fn menu_snapshot(locale: AppLocale, cursor: usize) -> SelectSnapshot {
    let mut snapshot = snapshot(locale, cursor);
    std::sync::Arc::make_mut(snapshot.detail_options.as_mut().unwrap()).menu_geometry =
        Some([7, 3]);
    snapshot.time = TimeUs(2_000_000);
    snapshot
}

#[test]
#[ignore = "requires an offscreen GPU adapter; writes primary and assist option previews"]
fn primary_detail_options_gpu_previews() {
    let temporary = unique_test_dir("bmz-primary-detail-preview");
    let output = std::env::var_os("BMZ_SKIN_PREVIEW_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temporary.to_path_buf());
    std::fs::create_dir_all(&output).unwrap();
    for skin in ["mz-select", "Luxez-Flat"] {
        let mut renderer = Renderer::default();
        let path =
            test_app_paths().resource_dir.join("skins").join(skin).join("music_select.luaskin");
        let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
        install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
            .unwrap();
        renderer.set_default_font_search_paths(vec![test_app_paths().resource_dir.join("fonts")]);
        let (width, height) = (1920, 1080);
        renderer.attach_offscreen(bmz_render::renderer::SurfaceSize { width, height }).unwrap();
        for (id, expected) in [
            (701, "SCORE / IR"),
            (801, "SCORE / IR"),
            (802, "SCORE / IR"),
            (509, "AUTO SCRATCH"),
            (510, "HIDE AUTO SCRATCH NOTES"),
            (511, "SHOW HIDDEN NOTES"),
            (512, "SHOW REPLAY INPUTS"),
        ] {
            let mut s = menu_snapshot(AppLocale::Ja, cursor_of(id));
            s.player_name = "BMZ Player".into();
            s.selected_title = "Sample song".into();
            s.directory = "Sample folder > ".into();
            s.rows = vec![bmz_render::scene::SelectRowSnapshot {
                title: "Sample song".into(),
                ..Default::default()
            }];
            s.chart_count = 1;
            renderer.render_scene(AppSceneSnapshot::Select(s)).unwrap();
            assert!(
                renderer
                    .last_plan()
                    .unwrap()
                    .commands
                    .iter()
                    .any(|cmd| matches!(cmd, DrawCommand::Text { text, .. } if text == expected)),
                "{skin} should draw {expected}"
            );
            image::RgbaImage::from_raw(width, height, renderer.read_offscreen_rgba().unwrap())
                .unwrap()
                .save(output.join(format!("{skin}-{id}.png")))
                .unwrap();
        }
    }
    println!("Primary and assist detail previews: {}", output.display());
}

pub(super) fn legacy_equivalent_event(event: i32) -> i32 {
    use bmz_render::skin::DetailMenuAction;
    match DetailMenuAction::from_event(event) {
        Some((slot, _, DetailMenuAction::Select)) => 19310 + slot as i32,
        Some((slot, Some(choice), DetailMenuAction::Choose)) => {
            19500 + slot as i32 * 64 + choice as i32 * 4
        }
        _ => event,
    }
}

fn hit_event(hit: Option<bmz_render::skin::SkinClickHit>) -> Option<i32> {
    match hit?.target {
        bmz_render::skin::SkinClickTarget::Event { event_id, .. } => {
            Some(legacy_equivalent_event(event_id))
        }
        _ => None,
    }
}

pub(super) fn event_at(
    renderer: &Renderer,
    snapshot: &SelectSnapshot,
    x: f32,
    y: f32,
) -> Option<i32> {
    hit_event(renderer.select_skin_click_hit(snapshot, x / 1920.0, y / 1080.0))
}

pub(super) fn panel_event_test(
    renderer: &Renderer,
    snapshot: &SelectSnapshot,
) -> impl Fn(f32, f32) -> Option<i32> {
    let hit_at = renderer.prepare_select_skin_click_test(snapshot);
    move |x, y| hit_event(hit_at(x / 1920.0, y / 1080.0))
}

pub(super) fn v1_detail_part(prefix: &str) -> String {
    r#"
    return {load = function()
        if bmz and bmz.get_option("bmz_detail_options", "0") == "1" then
            return {
                bmzDetailOptions = 1, bmzDetailOptionsNumbers = true, bmzDetailOptionsClose = true,
                source = {{id = "detail_prefix_art", path = "old-detail.png"},
                    {id = "test-v1-only-source", path = "old-detail-only.png"}},
                image = {{id = "detail_prefix_fill0", src = -1}},
                text = {{id = "detail_prefix_value", align = 0, size = 77},
                    {id = "test-v1-only-text", size = 12}},
                destination = {{id = "test-v1-detail", op = {19300}, timer = 22,
                    dst = {{x = 0, y = 0, w = 1, h = 1}}}}
            }
        end
    end}
"#
    .replace("detail_prefix", prefix)
}

pub(super) fn assert_mixed_detail_part_definitions(
    document: &SkinDocument,
    prefix: &str,
    value_size: i32,
) {
    use bmz_render::skin::{DETAIL_MENU_FOOTER, DetailMenuField};

    let art = format!("{prefix}_art");
    let sources: Vec<_> = document.source.iter().filter(|def| def.id == art).collect();
    assert_eq!(sources.len(), 1);
    assert!(sources[0].path.ends_with("detail-options.png"));
    let fill = format!("{prefix}_fill0");
    let images: Vec<_> = document.image.iter().filter(|def| def.id == fill).collect();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].src, art);

    let value = format!("{prefix}_value");
    assert_eq!(document.text.iter().filter(|def| def.id == value).count(), 1);
    let reference = DetailMenuField::ValueLabel.binding(DETAIL_MENU_FOOTER, None);
    let bound = document.text.iter().find(|def| def.ref_id == reference).unwrap();
    assert_eq!((bound.align, bound.size), (2, value_size));
    assert!(!document.source.iter().any(|def| def.id == "test-v1-only-source"));
    assert!(!document.text.iter().any(|def| def.id == "test-v1-only-text"));
}

#[test]
fn invalid_detail_menu_keeps_the_full_error_in_the_log_and_summarizes_the_unknown_field() {
    use crate::logging::{LogBuffer, LogBufferLayer, LogLevel};
    use tracing_subscriber::prelude::*;

    let root = unique_test_dir("bmz-detail-fallback-warning");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.json");
    std::fs::write(
        &path,
        r#"{
            "type":5,
            "panel":[{"id":"legacy","color":"FFFFFFFF"}],
            "destination":[
                {"id":"legacy","bmzLegacyAssist":true,"dst":[{"w":20,"h":20}]},
                {"id":"menu","bmzDetailMenuOnly":true}
            ],
            "bmzDetailMenu":{"id":"menu","slots":1,"center":0,"step":[30,0],
                "rows":[{"categroies":[1],"open":{"id":"legacy","dst":[{"w":20,"h":20}]}}]}
        }"#,
    )
    .unwrap();

    let logs = LogBuffer::default();
    let subscriber = tracing_subscriber::registry().with(LogBufferLayer::new(logs.clone()));
    let decoded = crate::test_tracing::with_subscriber(subscriber, || {
        decode_experimental(&path, SkinKind::Select).unwrap()
    });

    assert!(!decoded.document.uses_detail_options());
    assert!(matches!(
        decoded.document.destination.as_slice(),
        [DestinationListEntry::Single(dst)] if dst.id == "legacy"
    ));
    let entry = logs
        .snapshot()
        .into_iter()
        .find(|entry| {
            entry.level == LogLevel::Warn && entry.message.contains("using legacy Assist panel")
        })
        .expect("falling back to legacy Assist should log a warning");
    let expected_path = bmz_skin_assets::canonicalize_skin_path(&path).unwrap();
    assert!(
        entry.message.contains(&format!("path={}", expected_path.display())),
        "{}",
        entry.message
    );
    assert_eq!(
        decoded.detail_menu_warning.as_deref(),
        Some("bmzDetailMenu.rows[0]: unknown field `categroies`")
    );
    assert!(entry.message.contains("rows[0]"), "{}", entry.message);
    assert!(
        entry.message.contains("unknown field `categroies`, expected one of"),
        "{}",
        entry.message
    );
    assert!(entry.message.contains("`categories`"), "{}", entry.message);
}

#[test]
fn declarative_detail_menu_falls_back_when_rows_or_artwork_are_unavailable() {
    use serde_json::json;
    let root = unique_test_dir("bmz-detail-art-fallback");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.json");
    let atlas = root.join("atlas.png");
    for state in [
        "missing",
        "corrupt",
        "empty-choices",
        "background-only",
        "unknown-object",
        "empty-imageset",
        "blank-imageset",
        "registered-minus-one",
        "registered-minus-one-missing",
        "valid-with-blank",
        "valid",
    ] {
        match state {
            "missing" => {}
            "corrupt" => std::fs::write(&atlas, "invalid PNG").unwrap(),
            _ => image::RgbaImage::from_pixel(2, 2, image::Rgba([255; 4])).save(&atlas).unwrap(),
        }
        let object = if state == "unknown-object" { "typo" } else { "row" };
        let images: &[&str] = match state {
            "empty-imageset" => &[],
            "blank-imageset" => &["", "-1"],
            "registered-minus-one" | "registered-minus-one-missing" => &["-1"],
            "valid-with-blank" => &["sprite", "-1"],
            _ => &["sprite"],
        };
        let sprite_id = if state.starts_with("registered-minus-one") { "-1" } else { "sprite" };
        let source_path =
            if state == "registered-minus-one-missing" { "absent.png" } else { "atlas.png" };
        let is_choice = state == "empty-choices";
        let document = json!({
            "type": 5,
            "source": [{"id":"atlas","path":source_path}],
            "image": [{"id":sprite_id,"src":"atlas","w":2,"h":2}],
            "imageset": [{"id":"row","images":images}],
            "panel": [{"id":"legacy","color":"FFFFFFFF"}, {"id":"shade","color":"00000080"}],
            "destination": [
                {"id":"legacy","bmzLegacyAssist":true,"dst":[{"w":2,"h":2}]},
                {"id":"menu","bmzDetailMenuOnly":true}
            ],
            "bmzDetailMenu": {"id":"menu","slots":4,"center":0,"step":[20,0],
                "background":[{"open":{"id":"shade","dst":[{"w":2,"h":2}]}}],
                "rows":[{"choices":is_choice,"action":if is_choice { "choose" } else { "select" },
                    "open":{"id":object,"dst":if state == "background-only" { json!([]) } else {
                        json!([{"w":2,"h":2}])
                    }}}]}
        });
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
        let document = &decoded.document;
        let active = matches!(state, "valid" | "valid-with-blank" | "registered-minus-one");
        assert_eq!(decoded.detail_menu_warning.is_none(), active, "{state}");
        if state == "background-only" {
            assert!(decoded.detail_menu_warning.as_ref().unwrap().contains("no open rows"));
        }
        assert_eq!(document.uses_detail_options(), active, "{state}");
        assert_eq!(document.detail_menu_layout.is_some(), active, "{state}");
        assert_eq!(
            document.destination.iter().any(|entry| matches!(
                entry, DestinationListEntry::Single(dst) if dst.id == "legacy")),
            !active,
            "{state}"
        );
        assert!(!document.destination.iter().any(|entry| matches!(
            entry, DestinationListEntry::Single(dst) if dst.id == "menu")));
        if !active {
            assert!(!document.destination.iter().any(|entry| matches!(
                entry, DestinationListEntry::Single(dst) if dst.act.is_some())));
        }
        if state == "registered-minus-one" {
            let mut renderer = Renderer::default();
            install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
                .unwrap();
            let mut s = menu_snapshot(AppLocale::En, 3);
            std::sync::Arc::make_mut(s.detail_options.as_mut().unwrap()).menu_geometry =
                Some([4, 0]);
            renderer.prepare_scene(AppSceneSnapshot::Select(s));
            assert!(renderer.last_plan().unwrap().commands.iter().any(|command| {
                matches!(command, DrawCommand::Image { source_size: Some(size), .. }
                    if size.width == 2.0 && size.height == 2.0)
            }));
        }
    }
}

#[test]
fn declarative_detail_options_validate_the_last_image_definition() {
    use serde_json::json;

    let root = unique_test_dir("bmz-detail-duplicate-image");
    std::fs::create_dir_all(&root).unwrap();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255; 4])).save(root.join("atlas.png")).unwrap();
    let path = root.join("select.json");
    for ([first, last], active) in [(["missing", "atlas"], true), (["atlas", "missing"], false)] {
        let document = json!({
            "type": 5, "w": 200, "h": 100,
            "source": [{"id":"atlas","path":"atlas.png"},{"id":"missing","path":"absent.png"}],
            "image": [
                {"id":-1,"src":first,"w":2,"h":2},
                {"id":-1,"src":last,"w":2,"h":2},
                {"id":"sprite","src":"atlas","w":2,"h":2}
            ],
            "imageset": [{"id":"row","images":[-1,"sprite"]}],
            "panel": [{"id":"legacy","color":"FFFFFFFF"}],
            "destination": [
                {"id":"legacy","bmzLegacyAssist":true,"dst":[{"w":20,"h":20}]},
                {"id":"menu","bmzDetailMenuOnly":true}
            ],
            "bmzDetailMenu": {"id":"menu","slots":1,"center":0,"step":[30,0],
                "rows":[{"open":{"id":"row","dst":[{"w":20,"h":20}]}}]}
        });
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
        assert_eq!(decoded.document.uses_detail_options(), active, "last source {last}");
        let mut renderer = Renderer::default();
        install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
            .unwrap();
        let mut s = menu_snapshot(AppLocale::En, 3);
        std::sync::Arc::make_mut(s.detail_options.as_mut().unwrap()).menu_geometry = Some([1, 0]);
        renderer.prepare_scene(AppSceneSnapshot::Select(s));
        let commands = &renderer.last_plan().unwrap().commands;
        assert_eq!(
            commands.iter().any(|command| matches!(command, DrawCommand::Image { .. })),
            active
        );
        assert_eq!(
            commands.iter().any(|command| matches!(command, DrawCommand::Rect { .. })),
            !active
        );
    }
}

#[test]
fn declarative_detail_options_draw_runtime_chart_images() {
    use bmz_render::skin::{SkinImageSize, SkinRenderItem};
    use serde_json::json;

    let root = unique_test_dir("bmz-detail-chart-images");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.json");
    let chart_images = [("stage", 100, 191), ("back", 101, 195), ("banner", 102, 193)];
    let mut image = Vec::new();
    let mut footer = Vec::new();
    for (name, source, option) in chart_images {
        image.push(json!({"id":name,"src":source,"x":0,"y":0,"w":20,"h":12}));
        for id in [name.to_owned(), format!("-{source}")] {
            footer.push(json!({"open":{"id":id,"op":[option],"dst":[{"w":20,"h":12}]}}));
        }
    }
    let document = json!({
        "type":5, "w":200, "h":100,
        "image":image,
        "panel":[{"id":"row","color":"FFFFFFFF"}],
        "destination":[{"id":"menu","bmzDetailMenuOnly":true}],
        "bmzDetailMenu":{"id":"menu","slots":7,"center":3,"step":[20,0],
            "rows":[{"open":{"id":"row","dst":[{"w":20,"h":12}]}}],
            "footer":footer}
    });
    std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
    assert!(decoded.document.uses_detail_options());
    assert!(decoded.sources.is_empty());
    let context = SkinContext::from_manifest_and_document(
        bmz_render::skin::default_skin_manifest(),
        decoded.document,
        [],
    );
    let mut s = menu_snapshot(AppLocale::En, 3);
    assert!(
        context
            .select_document_items(&s)
            .iter()
            .all(|item| { !matches!(item, SkinRenderItem::Image { .. }) })
    );
    s.stage_background = true;
    s.stage_image_size = Some(SkinImageSize { width: 40.0, height: 20.0 });
    s.backbmp_image = true;
    s.backbmp_image_size = Some(SkinImageSize { width: 50.0, height: 20.0 });
    s.banner_image = true;
    s.banner_image_size = Some(SkinImageSize { width: 60.0, height: 20.0 });
    let items = context.select_document_items(&s);
    for width in [40.0, 50.0, 60.0] {
        assert_eq!(
            items
                .iter()
                .filter(|item| matches!(
                    item,
                    SkinRenderItem::Image { source_size: Some(size), .. } if size.width == width
                ))
                .count(),
            2
        );
    }
}

#[test]
fn declarative_detail_options_animate_clickable_text_on_exit_without_hits() {
    use bmz_render::scene::detail_options::DetailOptionsClosingSnapshot;
    use std::sync::Arc;

    let root = unique_test_dir("bmz-detail-text-exit");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.json");
    std::fs::write(
        &path,
        r#"{
        "type":5, "w":200, "h":100,
        "text":[{"id":"row","size":18}],
        "destination":[{"id":"menu","bmzDetailMenuOnly":true}],
        "bmzDetailMenu":{"id":"menu","slots":1,"center":0,"step":[30,0],
            "rows":[{"bind":"label","action":"select",
                "open":{"id":"row","dst":[{"x":20,"y":10,"w":20,"h":18}]},
                "close":{"id":"row","loop":-1,"dst":[
                    {"time":0,"x":20,"y":10,"w":20,"h":18},
                    {"time":250,"x":100,"a":0}
                ]}
            }]}
    }"#,
    )
    .unwrap();
    let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
    assert!(decoded.document.uses_detail_options());
    assert!(decoded.document.bmz_detail_options_close);
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    let mut s = menu_snapshot(AppLocale::En, 3);
    let panel = Arc::make_mut(s.detail_options.as_mut().unwrap());
    panel.menu_geometry = Some([1, 0]);
    let label = panel.menu_row(0).unwrap().label.clone();
    assert!(renderer.select_skin_click_hit(&s, 0.15, 0.8).is_some());

    s.option_panel = 0;
    s.option_panel_time = TimeUs(125_000);
    s.option_panel_off_times[1] = Some(s.option_panel_time);
    s.detail_options_closing =
        Some(DetailOptionsClosingSnapshot { panel: s.detail_options.take().unwrap(), scroll: 0.0 });
    renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
    assert!(renderer.last_plan().unwrap().commands.iter().any(|command| {
        matches!(command, DrawCommand::Text { text, origin, style, .. }
            if text == &label && origin.x > 0.1 && (0.0..1.0).contains(&style.color.a))
    }));
    assert!(renderer.select_skin_click_hit(&s, 0.15, 0.8).is_none());
    assert!(renderer.select_skin_click_hit(&s, 0.35, 0.8).is_none());
}

#[test]
fn declarative_detail_options_exit_does_not_capture_sliders_in_other_panels() {
    use bmz_render::scene::detail_options::DetailOptionsClosingSnapshot;
    use std::sync::Arc;

    let root = unique_test_dir("bmz-detail-slider-exit");
    std::fs::create_dir_all(&root).unwrap();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255; 4])).save(root.join("atlas.png")).unwrap();
    let path = root.join("select.json");
    std::fs::write(
        &path,
        r#"{
        "type":5, "w":200, "h":100,
        "source":[{"id":"atlas","path":"atlas.png"}],
        "slider":[
            {"id":"detail-slider","src":"atlas","w":2,"h":2,"type":17,"angle":1,"range":60},
            {"id":"normal-slider","src":"atlas","w":2,"h":2,"type":18,"angle":1,"range":50}
        ],
        "destination":[
            {"id":"menu","bmzDetailMenuOnly":true},
            {"id":"normal-slider","op":[21],"dst":[{"x":20,"y":40,"w":20,"h":20}]},
            {"id":"normal-slider","op":[23],"dst":[{"x":20,"y":40,"w":20,"h":20}]}
        ],
        "bmzDetailMenu":{"id":"menu","slots":1,"center":0,"step":[30,0],
            "rows":[{"action":"select",
                "open":{"id":"detail-slider","dst":[{"x":20,"y":10,"w":20,"h":18}]},
                "close":{"id":"detail-slider","loop":-1,"dst":[
                    {"time":0,"x":20,"y":10,"w":20,"h":18},
                    {"time":250,"x":100}
                ]}
            }]}
    }"#,
    )
    .unwrap();
    let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
    assert!(decoded.document.bmz_detail_options_close);
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    let mut s = menu_snapshot(AppLocale::En, 3);
    Arc::make_mut(s.detail_options.as_mut().unwrap()).menu_geometry = Some([1, 0]);
    s.option_panel_off_times[1] = Some(TimeUs(125_000));
    s.detail_options_closing =
        Some(DetailOptionsClosingSnapshot { panel: s.detail_options.take().unwrap(), scroll: 0.0 });
    for panel in [0, 1, 3] {
        s.option_panel = panel;
        assert!(s.closing_detail_options().is_some());
        assert!(renderer.select_skin_slider_hit(&s, 0.35, 0.81).is_none(), "panel {panel}");
        if panel != 0 {
            let hit = renderer.select_skin_slider_hit(&s, 0.2, 0.5).unwrap();
            assert_eq!(hit.slider_type, 18);
            let drag = renderer.select_skin_slider_drag(&s, hit, 0.7, 0.5).unwrap();
            assert_eq!((drag.slider_type, drag.value), (18, 1.0));
        }
    }
}

#[test]
fn declarative_detail_options_exit_does_not_capture_search_input() {
    use bmz_render::scene::detail_options::DetailOptionsClosingSnapshot;

    let root = unique_test_dir("bmz-detail-search-exit");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.json");
    std::fs::write(
        &path,
        r#"{
        "type":5, "w":200, "h":100,
        "text":[
            {"id":"normal-search","ref":30,"size":12},
            {"id":"detail-search","ref":30,"size":12}
        ],
        "panel":[{"id":"row","color":"FFFFFFFF"}],
        "destination":[
            {"id":"normal-search","op":[21],"dst":[{"x":120,"y":50,"w":60,"h":20}]},
            {"id":"normal-search","op":[23],"dst":[{"x":120,"y":50,"w":60,"h":20}]},
            {"id":"menu","bmzDetailMenuOnly":true}
        ],
        "bmzDetailMenu":{"id":"menu","slots":1,"center":0,"step":[30,0],
            "rows":[{"open":{"id":"row","dst":[{"x":20,"y":10,"w":20,"h":18}]},
                "close":{"id":"detail-search","loop":-1,"dst":[
                    {"time":0,"x":20,"y":10,"w":20,"h":18},
                    {"time":250,"x":60}
                ]}
            }]}
    }"#,
    )
    .unwrap();
    let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
    assert!(decoded.document.bmz_detail_options_close);
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    let mut s = menu_snapshot(AppLocale::En, 3);
    std::sync::Arc::make_mut(s.detail_options.as_mut().unwrap()).menu_geometry = Some([1, 0]);
    s.option_panel_off_times[1] = Some(TimeUs(125_000));
    s.detail_options_closing =
        Some(DetailOptionsClosingSnapshot { panel: s.detail_options.take().unwrap(), scroll: 0.0 });
    for panel in [0, 1, 3] {
        s.option_panel = panel;
        assert!(s.closing_detail_options().is_some());
        let without_exit = SelectSnapshot { detail_options_closing: None, ..s.clone() };
        let expected = renderer.select_skin_search_input_rect(&without_exit);
        assert_eq!(expected.is_some(), panel != 0);
        assert_eq!(renderer.select_skin_search_input_rect(&s), expected, "panel {panel}");
    }
}

#[test]
fn declarative_detail_options_skip_disabled_json_layers() {
    let root = unique_test_dir("bmz-detail-json-optional-layer");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.json");
    std::fs::write(
        &path,
        r#"{
        "type":5, "w":200, "h":100,
        "property":[{"name":"Rows","def":"Primary","item":[
            {"name":"Both","op":901},{"name":"Primary","op":902},{"name":"Hidden","op":903}
        ]}],
        "panel":[
            {"id":"primary","color":"FFFFFFFF"},{"id":"optional","color":"FFFFFFFF"},
            {"id":"footer","color":"FFFFFFFF"},{"id":"legacy","color":"FFFFFFFF"}
        ],
        "destination":[
            {"id":"legacy","bmzLegacyAssist":true,"dst":[{"x":170,"y":10,"w":20,"h":20}]},
            {"id":"menu","bmzDetailMenuOnly":true}
        ],
        "bmzDetailMenu":{"id":"menu","slots":1,"center":0,"step":[30,0],"rows":[
            {"action":"select","open":{"id":"primary","dst":[
                {"if":[-903],"value":{"x":20,"y":10,"w":20,"h":20}}
            ]}},
            {"action":"select","open":{"id":"optional","dst":[
                {"if":[901],"value":{"x":80,"y":10,"w":20,"h":20}}
            ]},"close":{"id":"optional","dst":[
                {"if":[901],"value":{"x":80,"y":10,"w":20,"h":20}}
            ]}}
        ],"footer":[
            {"open":{"id":"footer","dst":[
                {"if":[901],"value":{"x":140,"y":10,"w":20,"h":20}}
            ]}}
        ]}
    }"#,
    )
    .unwrap();
    for (rows, primary, optional) in
        [("Both", true, true), ("Primary", true, false), ("Hidden", false, false)]
    {
        let decoded = decode_beatoraja_skin_with_options(
            &path,
            SkinKind::Select,
            &BTreeMap::from([
                ("bmz_detail_options".to_owned(), "1".to_owned()),
                ("Rows".to_owned(), rows.to_owned()),
            ]),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(decoded.document.uses_detail_options(), primary, "{rows}");
        assert_eq!(decoded.document.bmz_detail_options_close, optional, "{rows}");
        let mut renderer = Renderer::default();
        install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
            .unwrap();
        let mut s = menu_snapshot(AppLocale::En, 3);
        std::sync::Arc::make_mut(s.detail_options.as_mut().unwrap()).menu_geometry = Some([1, 0]);
        renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
        let commands = &renderer.last_plan().unwrap().commands;
        for (x, visible) in [(20, primary), (80, optional), (140, optional), (170, !primary)] {
            let drawn = commands.iter().any(|command| {
                matches!(command, DrawCommand::Rect { rect, .. }
                    if (rect.x * 200.0 - x as f32).abs() < 0.01)
            });
            assert_eq!(drawn, visible, "{rows}: x={x}");
        }
        assert_eq!(renderer.select_skin_click_hit(&s, 0.15, 0.8).is_some(), primary, "{rows}");
        assert_eq!(renderer.select_skin_click_hit(&s, 0.45, 0.8).is_some(), optional, "{rows}");
    }
}

#[test]
fn declarative_detail_options_resolve_lua_conditions_for_auxiliary_frames() {
    use bmz_render::skin::SkinRenderItem;
    use std::sync::Arc;

    let root = unique_test_dir("bmz-detail-conditional-overscan");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.luaskin");
    std::fs::write(&path, r#"
        return {
          type=5, w=200, h=100,
          property={{name="Position",def="Left",item={
            {name="Left",op=901},{name="Right",op=902},{name="Hidden",op=904},
          }}},
          panel={{id="row",color="FFFFFFFF"},{id="optional",color="FFFFFFFF"},
                 {id="legacy",color="FFFFFFFF"}},
          destination={
            {id="legacy",bmzLegacyAssist=true,dst={{x=10,y=10,w=20,h=18}}},
            {id="menu",bmzDetailMenuOnly=true},
          },
          bmzDetailMenu={id="menu",slots=1,center=0,step={30,0},overscanStart=200,
            rows={
              {open={id="row",loop=400,dst={
                {["if"]={901},values={{time=0,x=30,y=10,w=20,h=18},{time=200,x=50},{time=400,x=60},{x=100}}},
                {["if"]={902},values={{time=0,x=80,y=10,w=20,h=18},{time=200,x=90},{time=400,x=100},{x=140}}},
              }},
              close={id="row",dst={{x=30,y=10,w=20,h=18}}}},
              {open={id="optional",dst={
                {["if"]={903},value={time=0,x=0,y=0,w=1,h=1}},
              }}},
            },
          },
        }
    "#).unwrap();
    for (position, settled_x) in [("Left", Some(50)), ("Right", Some(90)), ("Hidden", None)] {
        let decoded = decode_beatoraja_skin_with_options(
            &path,
            SkinKind::Select,
            &BTreeMap::from([
                ("bmz_detail_options".to_owned(), "1".to_owned()),
                ("Position".to_owned(), position.to_owned()),
            ]),
            &BTreeMap::new(),
        )
        .unwrap();
        let Some(settled_x) = settled_x else {
            assert!(!decoded.document.uses_detail_options());
            assert!(matches!(
                decoded.document.destination.as_slice(),
                [DestinationListEntry::Single(dst)] if dst.id == "legacy"
            ));
            continue;
        };
        assert!(decoded.document.uses_detail_options(), "{position}");
        let context = SkinContext::from_manifest_and_document(
            bmz_render::skin::default_skin_manifest(),
            decoded.document,
            [],
        );
        let mut s = menu_snapshot(AppLocale::En, 3);
        Arc::make_mut(s.detail_options.as_mut().unwrap()).menu_geometry = Some([1, 0]);
        for (time, expected) in [
            (199, vec![settled_x]),
            (200, vec![settled_x - 30, settled_x, settled_x + 30]),
            (300, vec![settled_x - 25, settled_x + 5, settled_x + 35]),
            (400, vec![settled_x + 20, settled_x + 50, settled_x + 80]),
        ] {
            s.option_panel_time = TimeUs(time * 1000);
            let mut xs = context
                .select_document_items(&s)
                .iter()
                .filter_map(|item| {
                    let SkinRenderItem::Rect { rect, .. } = item else { return None };
                    assert!((rect.width - 0.1).abs() < 0.0001);
                    Some((rect.x * 200.0).round() as i32)
                })
                .collect::<Vec<_>>();
            xs.sort_unstable();
            assert_eq!(xs, expected, "{position} at {time}ms");
        }
    }
}

#[test]
fn declarative_detail_text_uses_bound_labels_and_implicit_row_origins_for_paint_and_hits() {
    use bmz_render::skin::{DetailMenuAction, SkinClickTarget};
    use serde_json::json;
    let root = unique_test_dir("bmz-detail-text-hits");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.json");
    for (align, mut text) in [
        (1, json!({"constantText":"placeholder","numberRef":71})),
        (2, json!({"value_expr":"bmz:play_level","judgeRegion":0})),
    ] {
        text["id"] = json!("label");
        text["align"] = json!(align);
        let document = json!({
            "type":5, "w":200, "h":100, "text":[text],
            "destination":[{"id":"menu","bmzDetailMenuOnly":true}],
            "bmzDetailMenu":{"id":"menu","slots":2,"center":0,"step":[0,30],
                "rows":[{"bind":"label","action":"select","open":{"id":"label","dst":[
                    {"time":0,"x":80,"w":30,"h":14,"clip_x":52,"clip_y":0,"clip_w":24,"clip_h":14},
                    {"time":500}
                ]}}]}
        });
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
        assert!(decoded.document.uses_detail_options());
        let mut renderer = Renderer::default();
        install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
            .unwrap();
        let mut s = menu_snapshot(AppLocale::En, 3);
        let panel = std::sync::Arc::make_mut(s.detail_options.as_mut().unwrap());
        panel.menu_geometry = Some([2, 0]);
        renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
        for (slot, y) in [(0, 0.93), (1, 0.63)] {
            let label = &s.detail_options.as_ref().unwrap().menu_row(slot).unwrap().label;
            let shown = renderer.last_plan().unwrap().commands.iter().any(|command| {
                matches!(command, DrawCommand::Text { text, origin, .. }
                    if text == label && (origin.y - (y - 0.07_f32)).abs() < 0.0001)
            });
            assert!(shown, "{align}: {label} at row {slot}");
            let hit = renderer.select_skin_click_hit(&s, 0.35, y).unwrap();
            let SkinClickTarget::Event { event_id, .. } = hit.target else { panic!() };
            assert_eq!(
                DetailMenuAction::from_event(event_id),
                Some((slot, None, DetailMenuAction::Select))
            );
            assert!(renderer.select_skin_click_hit(&s, 0.41, y).is_none());
        }
    }
}

#[test]
fn detail_options_transition_draws_and_hits_rows_with_omitted_coordinates() {
    use bmz_render::skin::{DetailMenuAction, SkinClickTarget};

    let root = unique_test_dir("bmz-detail-transition-origin");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.json");
    std::fs::write(
        &path,
        r#"{
            "type":5, "w":200, "h":100,
            "panel":[{"id":"row","color":"FFFFFFFF"}],
            "destination":[{"id":"menu","bmzDetailMenuOnly":true}],
            "bmzDetailMenu":{"id":"menu","slots":1,"center":0,"step":[30,0],
                "transition":{"dx":-80,"dy":-60,"time":200},"overscanStart":200,
                "rows":[{"action":"select","destination":{"id":"row","dst":[{"w":24,"h":20}]}}]}
        }"#,
    )
    .unwrap();
    let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
    assert!(decoded.document.uses_detail_options());
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    let mut s = menu_snapshot(AppLocale::En, 3);
    std::sync::Arc::make_mut(s.detail_options.as_mut().unwrap()).menu_geometry = Some([1, 0]);
    s.option_panel_time = TimeUs(200_000);
    renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
    for x in [0.0, 0.15] {
        assert!(
            renderer.last_plan().unwrap().commands.iter().any(|command| {
                matches!(command, DrawCommand::Rect { rect, .. }
                if (rect.x - x).abs() < 0.0001 && (rect.y - 0.8).abs() < 0.0001)
            }),
            "missing row at x={x}"
        );
    }
    let hit = renderer.select_skin_click_hit(&s, 0.05, 0.9).unwrap();
    let SkinClickTarget::Event { event_id, .. } = hit.target else { panic!() };
    assert_eq!(DetailMenuAction::from_event(event_id), Some((0, None, DetailMenuAction::Select)));
}

#[test]
fn declarative_detail_menu_clips_moving_hits_and_uses_the_displayed_item() {
    use bmz_render::skin::{DetailMenuAction, SkinClickTarget};

    let root = unique_test_dir("bmz-declarative-detail");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("select.json");
    std::fs::write(
        &path,
        r#"{
            "type":5, "w":200, "h":100,
            "panel":[{"id":"row","color":"FFFFFFFF"}],
            "destination":[{"id":"menu","bmzDetailMenuOnly":true}],
            "bmzDetailMenu":{"id":"menu","slots":4,"center":1,"step":[40,0],"raise":16,
                "rows":[{"action":"select","open":{"id":"row","dst":[{
                    "x":5,"y":10,"w":32,"h":18,"clip_x":8,"clip_y":11,"clip_w":11,"clip_h":10
                }]}}]}
        }"#,
    )
    .unwrap();
    let decoded = decode_experimental(&path, SkinKind::Select).unwrap();
    assert!(decoded.document.uses_detail_options());
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    let mut s = menu_snapshot(AppLocale::En, 3);
    let panel = std::sync::Arc::make_mut(s.detail_options.as_mut().unwrap());
    panel.menu_geometry = Some([4, 1]);
    panel.viewport_start = detail_options_viewport(2, panel.items.len());
    assert_eq!(panel.menu_row(1).unwrap().item_id, CATALOG[2].id);
    assert_eq!(panel.selected().unwrap().item_id, CATALOG[3].id);
    s.detail_options_scroll = 0.5;
    let hit = renderer.select_skin_click_hit(&s, 0.36, 0.75).unwrap();
    let SkinClickTarget::Event { event_id, .. } = hit.target else { panic!() };
    assert_eq!(DetailMenuAction::from_event(event_id), Some((1, None, DetailMenuAction::Select)));
    assert!(renderer.select_skin_click_hit(&s, 0.326, 0.75).is_none());
    assert!(renderer.select_skin_click_hit(&s, 0.36, 0.85).is_none());
}

#[test]
#[ignore = "requires baseline skin checkouts and an offscreen GPU adapter"]
fn detail_menu_reassembled_art_matches_original_rgba() {
    use bmz_render::renderer::SurfaceSize;
    use std::time::Instant;

    let baseline = std::path::PathBuf::from(std::env::var_os("BMZ_DETAIL_BASELINE").unwrap());
    let candidate = std::env::var_os("BMZ_DETAIL_CANDIDATE_SKINS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| test_app_paths().resource_dir.join("skins"));
    let capture = std::env::var_os("BMZ_DETAIL_CAPTURE_DIR").map(std::path::PathBuf::from);
    if let Some(directory) = &capture {
        std::fs::create_dir_all(directory).unwrap();
    }
    let output = std::env::var_os("BMZ_SKIN_PREVIEW_DIR").map(std::path::PathBuf::from);
    let mut failures = Vec::new();
    for skin in ["mz-select", "Luxez-Flat"] {
        let rel = std::path::Path::new(skin).join("music_select.luaskin");
        let current = candidate.join(&rel);
        for (width, height) in [(1920, 1080), (1280, 720), (2560, 1080), (3840, 2160)] {
            let mut renderers = Vec::new();
            for (variant, path) in [baseline.join(&rel), current.clone()].into_iter().enumerate() {
                let start = Instant::now();
                let mut decoded = decode_experimental(&path, SkinKind::Select).unwrap();
                let elapsed = start.elapsed();
                assert!(decoded.document.uses_detail_options(), "{}", path.display());
                let declarative = decoded.document.detail_menu_layout.is_some();
                assert!(variant == 0 || declarative, "{}", path.display());
                // Luxez-Flat displays the wall clock beside the panel. Use the
                // same clock digits on both sides of the GPU readback.
                for value in &mut decoded.document.value {
                    if (24..=26).contains(&value.ref_id) {
                        value.expr = "12".to_owned();
                    }
                }
                println!(
                    "{skin} {width}x{height} variant {variant}: {elapsed:?}, {} destinations",
                    decoded.document.destination.len()
                );
                let mut renderer = Renderer::default();
                renderer.set_default_font_search_paths(vec![
                    test_app_paths().resource_dir.join("fonts"),
                ]);
                install_decoded_skin(
                    &mut renderer,
                    decoded,
                    bmz_render::skin::default_skin_manifest(),
                )
                .unwrap();
                renderer.attach_offscreen(SurfaceSize { width, height }).unwrap();
                renderers.push((renderer, declarative));
            }
            for (case, (locale, id, time, scroll, closing)) in [
                (AppLocale::Ja, 104, 500, 0.0, false),
                (AppLocale::En, 702, 500, 0.0, false),
                (AppLocale::Ja, 501, 500, -0.437, false),
                (AppLocale::En, 104, 210, 0.33, false),
                (AppLocale::Ja, 702, 125, 0.23, true),
            ]
            .into_iter()
            .enumerate()
            {
                let mut frames = Vec::new();
                for (variant, (renderer, declarative)) in renderers.iter_mut().enumerate() {
                    let mut s = if !*declarative {
                        SelectSnapshot {
                            time: TimeUs(2_000_000),
                            ..snapshot(locale, cursor_of(id))
                        }
                    } else {
                        menu_snapshot(locale, cursor_of(id))
                    };
                    s.option_panel_time = TimeUs(time * 1000);
                    s.detail_options_scroll = scroll;
                    if closing {
                        s.option_panel = 0;
                        s.option_panel_off_times[1] = Some(s.option_panel_time);
                        s.detail_options_closing =
                            Some(bmz_render::scene::detail_options::DetailOptionsClosingSnapshot {
                                panel: s.detail_options.take().unwrap(),
                                scroll,
                            });
                    }
                    let start = Instant::now();
                    for _ in 0..12 {
                        renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
                    }
                    println!(
                        "{skin} {width}x{height} case {case} variant {variant}: {:?} per warmed plan",
                        start.elapsed() / 12
                    );
                    renderer.render_scene(AppSceneSnapshot::Select(s)).unwrap();
                    frames.push(renderer.read_offscreen_rgba().unwrap());
                }
                let (before, before_remainder) = frames[0].as_chunks::<4>();
                let (after, after_remainder) = frames[1].as_chunks::<4>();
                if let Some(directory) = &capture {
                    std::fs::write(
                        directory.join(format!("{skin}-{width}x{height}-{case}.rgba")),
                        &frames[1],
                    )
                    .unwrap();
                }
                assert!(before_remainder.is_empty() && after_remainder.is_empty());
                assert_eq!(before.len(), after.len());
                let different = before.iter().zip(after).filter(|(a, b)| a != b).count();
                println!("{skin} {width}x{height} case {case}: {different} differing pixels");
                if different != 0 {
                    failures.push((skin, width, height, case, different));
                    if let Some(output) = &output {
                        std::fs::create_dir_all(output).unwrap();
                        for (variant, rgba) in frames.into_iter().enumerate() {
                            image::RgbaImage::from_raw(width, height, rgba)
                                .unwrap()
                                .save(
                                    output.join(format!(
                                        "{skin}-{width}-{height}-{case}-{variant}.png"
                                    )),
                                )
                                .unwrap();
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "differing frames: {failures:?}");
}

#[test]
fn detail_default_skin_decodes_all_rows_and_routes_only_panel_clicks() {
    let path = default_skin_document_path_from_paths(&test_app_paths(), SkinKind::Select);
    let decoded = detail_options::decode_experimental(&path, SkinKind::Select).unwrap();
    assert_eq!(decoded.document.bmz_detail_options, 1);
    let mut renderer = Renderer::default();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    for locale in [AppLocale::Ja, AppLocale::En] {
        for cursor in 0..CATALOG.len() {
            let s = snapshot(locale, cursor);
            renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
            let plan = renderer.last_plan().unwrap();
            let panel = s.detail_options.as_ref().unwrap();
            for slot in 0..7 {
                let row = panel.row(slot).unwrap();
                assert!(
                    plan.commands.iter().any(
                        |cmd| matches!(cmd,DrawCommand::Text { text, .. } if text == &row.label)
                    ),
                    "missing row {}",
                    row.item_id
                );
                for (choice, value) in row.choices.iter().enumerate() {
                    assert!(plan.commands.iter().any(|cmd| matches!(cmd, DrawCommand::Text { text, .. } if text == &value.label)), "missing choice {} for {}", choice, row.item_id);
                    let hit = renderer
                        .select_skin_click_hit(
                            &s,
                            0.10 + slot as f32 * 0.129,
                            0.29 + choice as f32 * 0.041,
                        )
                        .unwrap();
                    assert!(
                        matches!(hit.target, bmz_render::skin::SkinClickTarget::Event { event_id, .. } if event_id == 19500 + slot as i32 * 64 + choice as i32 * 4)
                    );
                }
            }
            assert!(
                plan.commands.iter().any(
                    |cmd| matches!(cmd,DrawCommand::Text { text, .. } if text == &panel.title)
                )
            );
            assert!(
                plan.commands.iter().any(
                    |cmd| matches!(cmd,DrawCommand::Text { text, .. } if text == &panel.guide)
                )
            );
            let hit = renderer.select_skin_click_hit(&s, 0.10, 0.20).unwrap();
            assert!(matches!(
                hit.target,
                bmz_render::skin::SkinClickTarget::Event { event_id: 19310, .. }
            ));
            for (x, expected) in [(0.74, 19302), (0.85, 19303)] {
                let hit = renderer.select_skin_click_hit(&s, x, 0.87);
                if matches!(
                    panel.selected().unwrap().kind,
                    bmz_render::scene::detail_options::DetailValueKind::Number { .. }
                ) {
                    assert!(hit.is_none(), "numeric rows must hide the footer edit buttons");
                } else {
                    assert!(matches!(hit.unwrap().target,
                        bmz_render::skin::SkinClickTarget::Event { event_id, .. } if event_id == expected));
                }
            }
            assert!(renderer.select_skin_click_hit(&s, 0.98, 0.98).is_none());
            assert!(renderer.select_skin_slider_hit(&s, 0.5, 0.3).is_none());
        }
    }
    let closed = SelectSnapshot::default();
    renderer.prepare_scene(AppSceneSnapshot::Select(closed.clone()));
    assert!(
        !renderer.last_plan().unwrap().commands.iter().any(
            |cmd| matches!(cmd,DrawCommand::Text { text,.. } if text.contains("DETAIL OPTIONS"))
        )
    );
    assert!(!renderer.select_skin_click_hit(&closed, 0.85, 0.87).is_some_and(|hit| matches!(
        hit.target,
        bmz_render::skin::SkinClickTarget::Event { event_id: 19303, .. }
    )));
}

#[test]
fn detail_undeclared_skins_keep_legacy_panel_and_events_without_overlay() {
    for declaration in [None, Some(0), Some(2)] {
        let mut document = serde_json::json!({"type":5, "bmzDetailOptionsClose":true,
        "text":[{"id":"legacy","constantText":"ASSIST OPTIONS","size":24},
            {"id":"partial","ref":19300,"size":24}],
        "image":[{"id":"toggle","src":-1,"w":1,"h":1,"act":301,"clickable":true}],
        "destination":[
            {"id":"legacy","op":[22],"timer":22,"dst":[{"time":0,"x":10,"y":500,"w":300,"h":30}]},
            {"id":"toggle","op":[22],"dst":[{"x":640,"y":360,"w":128,"h":72}]},
            {"id":"partial","op":[19300],"dst":[{"x":10,"y":400,"w":300,"h":30}]}
        ]});
        if let Some(version) = declaration {
            document["bmzDetailOptions"] = version.into();
        }
        let document: bmz_render::skin::SkinDocument = serde_json::from_value(document).unwrap();
        assert!(!document.uses_detail_options());
        let mut renderer = Renderer::default();
        set_decoded_skin_context(
            &mut renderer,
            SkinKind::Select,
            bmz_render::skin::default_skin_manifest(),
            document,
            None,
            vec![],
            false,
        );
        // Even stale active/closing data after a skin switch cannot replace the old UI.
        for closing in [false, true] {
            let mut s = snapshot(AppLocale::Ja, cursor_of(501));
            if closing {
                s.detail_options_closing =
                    Some(bmz_render::scene::detail_options::DetailOptionsClosingSnapshot {
                        panel: s.detail_options.take().unwrap(),
                        scroll: 0.5,
                    });
                s.option_panel = 0;
                s.option_panel_off_times[1] = Some(TimeUs(100_000));
            }
            renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
            let commands = &renderer.last_plan().unwrap().commands;
            assert!(!commands.iter().any(|cmd| matches!(cmd,DrawCommand::Text {text,..} if text.contains("DETAIL OPTIONS") || text == "BPM GUIDE")));
            assert!(!commands.iter().any(|cmd| matches!(cmd,DrawCommand::Rect {rect,color} if rect.width==1.0 && rect.height==1.0 && color.a==1.0)));
            if !closing {
                assert!(commands.iter().any(
                    |cmd| matches!(cmd,DrawCommand::Text {text,..} if text == "ASSIST OPTIONS")
                ));
                assert!(matches!(
                    renderer.select_skin_click_hit(&s, 0.55, 0.45).unwrap().target,
                    bmz_render::skin::SkinClickTarget::Event { event_id: 301, .. }
                ));
            }
            assert!(renderer.select_skin_click_hit(&s, 0.85, 0.87).is_none());
        }
    }
}

#[test]
fn detail_unskinned_path_keeps_native_legacy_assist_panel() {
    let mut renderer = Renderer::default();
    let s = snapshot(AppLocale::Ja, cursor_of(501));
    renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
    let commands = &renderer.last_plan().unwrap().commands;
    assert!(
        commands
            .iter()
            .any(|cmd| matches!(cmd,DrawCommand::Text {text,..} if text == "ASSIST OPTIONS"))
    );
    assert!(
        commands
            .iter()
            .any(|cmd| matches!(cmd,DrawCommand::Text {text,..} if text.starts_with("K7 NO MINE")))
    );
    assert!(
        !commands.iter().any(
            |cmd| matches!(cmd,DrawCommand::Text {text,..} if text.contains("DETAIL OPTIONS"))
        )
    );
    assert!(renderer.select_skin_click_hit(&s, 0.85, 0.87).is_none());
}

#[test]
fn detail_carousel_draw_and_click_positions_follow_the_same_animation() {
    let mut renderer = Renderer::default();
    let path = default_skin_document_path_from_paths(&test_app_paths(), SkinKind::Select);
    let decoded = detail_options::decode_experimental(&path, SkinKind::Select).unwrap();
    install_decoded_skin(&mut renderer, decoded, bmz_render::skin::default_skin_manifest())
        .unwrap();
    for cursor in [cursor_of(104), cursor_of(501)] {
        let mut s = snapshot(AppLocale::En, cursor);
        let selected_label = s.detail_options.as_ref().unwrap().selected().unwrap().label.clone();
        let mut rest_x = 0.0;
        let mut marker_x = 0.0;
        for scroll in [0.0, 1.0, 0.5, -1.0, -0.5, 0.0] {
            s.detail_options_scroll = scroll;
            renderer.prepare_scene(AppSceneSnapshot::Select(s.clone()));
            let commands = &renderer.last_plan().unwrap().commands;
            let text_x = |label: &str| {
                commands
                    .iter()
                    .find_map(|cmd| match cmd {
                        DrawCommand::Text { text, origin, .. } if text == label => Some(origin.x),
                        _ => None,
                    })
                    .unwrap()
            };
            if scroll == 0.0 {
                rest_x = text_x(&selected_label);
                marker_x = text_x("▼");
            } else {
                let pitch = 165.0 / 1280.0;
                assert!((text_x(&selected_label) - rest_x - scroll * pitch).abs() < 0.001);
                assert_eq!(text_x("▼"), marker_x);
            }
            for slot in 1..6 {
                let x = 0.10 + (slot as f32 + scroll) * 0.129;
                let hit = renderer.select_skin_click_hit(&s, x, 0.29).unwrap();
                assert!(
                    matches!(hit.target, bmz_render::skin::SkinClickTarget::Event { event_id, .. } if event_id == if s.detail_options.as_ref().unwrap().row(slot as usize).unwrap().choices.is_empty() { 19310 + slot } else { 19500 + slot * 64 })
                );
            }
            // Departing columns remain present and clickable in the
            // visible edge strip, then disappear behind its fixed mask.
            if scroll != 0.0 {
                let (slot, x) = if scroll > 0.0 { (7, 0.075) } else { (8, 0.925) };
                let hit = renderer.select_skin_click_hit(&s, x, 0.29).unwrap();
                assert!(
                    matches!(hit.target, bmz_render::skin::SkinClickTarget::Event { event_id, .. } if event_id == if s.detail_options.as_ref().unwrap().row(slot as usize).unwrap().choices.is_empty() { 19310 + slot } else { 19500 + slot * 64 })
                );
            }
            // The fixed edge masks consume clicks, including during movement.
            assert!(renderer.select_skin_click_hit(&s, 0.025, 0.29).is_none());
            assert!(renderer.select_skin_click_hit(&s, 0.975, 0.29).is_none());
            assert!(renderer.select_skin_slider_hit(&s, 0.5, 0.3).is_none());
        }
    }
}

/// Explicit opt-in visual QA; no window, profile, DB, audio, or input device.
#[test]
#[ignore = "requires an available GPU adapter; writes preview PNGs to a temporary directory"]
fn detail_options_gpu_previews() {
    let output = unique_test_dir("bmz-detail-options-preview");
    std::fs::create_dir_all(&output).unwrap();
    let path = default_skin_document_path_from_paths(&test_app_paths(), SkinKind::Select);
    for native in [false, true] {
        for (width, height) in [(1280, 720), (960, 540), (1024, 768), (1920, 1080)] {
            let mut renderer = Renderer::default();
            if !native {
                let decoded = detail_options::decode_experimental(&path, SkinKind::Select).unwrap();
                install_decoded_skin(
                    &mut renderer,
                    decoded,
                    bmz_render::skin::default_skin_manifest(),
                )
                .unwrap();
            }
            renderer
                .set_default_font_search_paths(vec![test_app_paths().resource_dir.join("fonts")]);
            renderer.attach_offscreen(bmz_render::renderer::SurfaceSize { width, height }).unwrap();
            for (locale, cursor, scroll) in [
                (AppLocale::Ja, cursor_of(104), 0.0),
                (AppLocale::Ja, cursor_of(702), 0.0),
                (AppLocale::En, cursor_of(702), 0.0),
                (AppLocale::En, cursor_of(501), 0.0),
                (AppLocale::Ja, cursor_of(104), 0.5),
                (AppLocale::En, cursor_of(501), -0.5),
            ] {
                let mut s = snapshot(locale, cursor);
                s.detail_options_scroll = scroll;
                if native {
                    s.detail_options = None;
                }
                renderer.render_scene(AppSceneSnapshot::Select(s)).unwrap();
                let rgba = renderer.read_offscreen_rgba().unwrap();
                let image = image::RgbaImage::from_raw(width, height, rgba).unwrap();
                image
                    .save(output.join(format!(
                        "{}-{}-{cursor}-{scroll}-{width}x{height}.png",
                        if native { "native" } else { "default" },
                        locale.code()
                    )))
                    .unwrap();
            }
        }
    }
    println!("DETAIL OPTIONS previews: {}", output.display());
}
