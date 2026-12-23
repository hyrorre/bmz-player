//! BPM change preview added to the separately installed ADFX02 (EC:FN / Starseeker) 7K play skins.
//! These skins must not be redistributed, so the tests are ignored and require local assets.
use super::*;
use bmz_render::skin::{SkinAnimationDef, SkinDestinationDef, SkinDocument, SkinDstEntry};

const DIGIT_W: i32 = 16;
const DIGITS: i32 = 3;
const TYPES: [&str; 4] = [
    "TYPE A (判定文字の上)",
    "TYPE B (判定文字の下)",
    "TYPE C (レーン外・判定文字の横)",
    "TYPE D (レーン外・判定線の横)",
];

#[derive(Clone, Copy)]
enum Skin {
    Ecfn,
    Starseeker,
}

impl Skin {
    fn path(self) -> PathBuf {
        let relative = match self {
            Self::Ecfn => "skins/ADFX02/ECFN/play/play7.luaskin",
            Self::Starseeker => "skins/ADFX02/Starseeker/play/play7.luaskin",
        };
        let path = test_app_paths().resource_dir.join(relative);
        assert!(path.is_file(), "install ADFX02 at {}", path.display());
        path
    }

    fn atlas(self) -> &'static str {
        match self {
            Self::Ecfn => "bg",
            Self::Starseeker => "system",
        }
    }
}

fn load(skin: Skin, options: &[(&str, &str)]) -> SkinDocument {
    let path = skin.path();
    let context = SkinPathContext::new(&path, test_app_paths().skin_library_roots()).unwrap();
    load_skin_document_with_path_context(
        &path,
        SkinKind::Play,
        &options.iter().map(|(key, value)| ((*key).into(), (*value).into())).collect(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState::default(),
        None,
        Some(&context),
    )
    .unwrap()
    .document
}

fn minus_reference(skin: Skin) -> image::RgbaImage {
    let path = skin.path();
    let path = path.parent().unwrap().join(match skin {
        Skin::Ecfn => "frame/SP/Default/main.png",
        Skin::Starseeker => "system.png",
    });
    let atlas = image::open(path).unwrap().to_rgba8();
    image::imageops::crop_imm(&atlas, 383, 3230, 16, 16).to_image()
}

fn preview_destinations(document: &SkinDocument) -> Vec<SkinDestinationDef> {
    document
        .all_destinations(&document.enabled_options())
        .into_iter()
        .filter(|destination| {
            destination.id.starts_with("num_bpm_preview_")
                || destination.id.starts_with("txt_bpm_preview_arrow_")
        })
        .cloned()
        .collect()
}

fn frame(destination: &SkinDestinationDef) -> &SkinAnimationDef {
    let SkinDstEntry::Frame(frame) = &destination.dst[0] else { panic!("preview frame") };
    frame
}

fn is_arrow(destination: &SkinDestinationDef) -> bool {
    destination.id.starts_with("txt_bpm_preview_arrow")
}

/// `(left, right, bottom, top)`. The arrow box is taller than its glyph, so the
/// vertical range comes from the digits.
fn bounds(destinations: &[SkinDestinationDef]) -> (i32, i32, i32, i32) {
    destinations.iter().fold((i32::MAX, i32::MIN, i32::MAX, i32::MIN), |b, destination| {
        let frame = frame(destination);
        let (x, w) = (frame.x.unwrap(), frame.w.unwrap());
        let (left, right) =
            if is_arrow(destination) { (x - w / 2, x + w / 2) } else { (x, x + w * DIGITS) };
        let (bottom, top) = if is_arrow(destination) {
            (b.2, b.3)
        } else {
            (b.2.min(frame.y.unwrap()), b.3.max(frame.y.unwrap() + frame.h.unwrap()))
        };
        (b.0.min(left), b.1.max(right), bottom, top)
    })
}

#[test]
#[ignore = "requires separately installed ADFX02 assets"]
fn adfx02_bpm_preview_defaults_off_and_adds_bmz_options() {
    for skin in [Skin::Ecfn, Skin::Starseeker] {
        let document = load(skin, &[]);
        assert_eq!(document.bmz_bpm_change_preview, None);
        assert!(preview_destinations(&document).is_empty());
        let names =
            document.property.iter().map(|property| property.name.as_str()).collect::<Vec<_>>();
        assert!(names.contains(&"BPM変化予告 (BMZ)") && names.contains(&"BPM変化予告タイミング"));
    }
}

#[test]
#[ignore = "requires separately installed ADFX02 assets"]
fn adfx02_bpm_preview_signed_values_have_only_negative_signs_and_correct_digit_spacing() {
    use bmz_render::snapshot::{BpmChangePreviewSnapshot, RenderSnapshot, UpcomingBpmChange};
    for skin in [Skin::Ecfn, Skin::Starseeker] {
        let reference = minus_reference(skin);
        for side in ["1P", "2P"] {
            for type_label in TYPES {
                let options = BTreeMap::from([
                    ("プレーサイド".to_string(), side.to_string()),
                    ("BPM変化予告 (BMZ)".to_string(), type_label.to_string()),
                ]);
                let mut decoded = decode_beatoraja_skin_request(BeatorajaSkinDecodeRequest {
                    pinned_sources: None,
                    skin_path: &skin.path(),
                    kind: SkinKind::Play,
                    options: &options,
                    files: &BTreeMap::new(),
                    runtime_state: &LuaLoadRuntimeState::default(),
                    library_roots: &test_app_paths().skin_library_roots(),
                    document_cache: None,
                    source_cache: None,
                    texture_cache: None,
                    font_cache: None,
                    installed_fonts: None,
                })
                .unwrap();
                decoded.document.destination = decoded
                    .document
                    .all_destinations(&decoded.document.enabled_options())
                    .into_iter()
                    .filter(|destination| destination.op.contains(&19064))
                    .cloned()
                    .map(|destination| {
                        bmz_render::skin::DestinationListEntry::Single(Box::new(destination))
                    })
                    .collect();
                let mut renderer = Renderer::default();
                install_decoded_skin(&mut renderer, decoded, SkinManifest::default()).unwrap();
                for (from_bpm, to_bpm) in [
                    (98.0, 150.0),
                    (155.0, 85.0),
                    (155.0, -85.0),
                    (-155.0, 85.0),
                    (-155.0, -85.0),
                    (-155.0, -205.0),
                    (155.0, 0.0),
                    (0.0, 155.0),
                    (0.0, -85.0),
                    (-85.0, 0.0),
                    (-9.0, -10.0),
                    (-99.0, -100.0),
                    (-10.0, -9.0),
                    (-100.0, -99.0),
                ] {
                    renderer.prepare_scene(AppSceneSnapshot::Play(RenderSnapshot {
                        time: TimeUs(10_000_000),
                        play_elapsed_time: TimeUs(15_000_000),
                        ready_elapsed_time: Some(TimeUs(12_000_000)),
                        resources_loaded: true,
                        skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
                        ),
                        bpm_change_preview: BpmChangePreviewSnapshot {
                            next: Some(UpcomingBpmChange { remaining_ms: 500, from_bpm, to_bpm }),
                            since_last_change_ms: None,
                        },
                        ..Default::default()
                    }));
                    let label =
                        format!("{} {side} {type_label}: {from_bpm} -> {to_bpm}", skin.atlas());
                    let commands = &renderer.last_plan().unwrap().commands;
                    let texts = commands
                        .iter()
                        .filter_map(|command| match command {
                            DrawCommand::Text { text, .. } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(texts, vec!["»"], "{label}: positive/zero have no plus sign");
                    let digits = commands
                        .iter()
                        .filter_map(|command| match command {
                            DrawCommand::Image { rect, .. }
                                if (rect.width * 1920.0 - 16.0).abs() < 0.01
                                    && (rect.height * 1080.0 - 16.0).abs() < 0.01 =>
                            {
                                Some(rect)
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(
                        digits.len(),
                        (from_bpm.abs() as u32).to_string().len()
                            + (to_bpm.abs() as u32).to_string().len(),
                        "{label}"
                    );
                    let mut bars = Vec::new();
                    for command in commands {
                        match command {
                            DrawCommand::Rect { rect, color } => bars.push((*rect, *color)),
                            DrawCommand::RectBatch { rects, .. } => {
                                bars.extend(rects.iter().map(|item| (item.rect, item.color)))
                            }
                            _ => {}
                        }
                    }
                    let negative_count = usize::from(from_bpm < 0.0) + usize::from(to_bpm < 0.0);
                    let mut cells = BTreeMap::<i32, [[u8; 4]; 256]>::new();
                    for (bar, color) in bars {
                        assert!((bar.height * 1080.0 - 1.0).abs() < 0.01, "{label}");
                        let next_digit = digits
                            .iter()
                            .filter(|digit| digit.x > bar.x)
                            .min_by(|a, b| a.x.total_cmp(&b.x))
                            .unwrap();
                        let cell_x = (next_digit.x * 1920.0).round() as i32 - 16;
                        let x = (bar.x * 1920.0).round() as i32 - cell_x;
                        let y = ((bar.y - next_digit.y) * 1080.0).round() as usize;
                        let width = (bar.width * 1920.0).round() as usize;
                        assert!(x >= 0 && x as usize + width <= 16 && y < 16, "{label}");
                        let rgba =
                            [color.r, color.g, color.b, color.a].map(|v| (v * 255.0).round() as u8);
                        assert_ne!(rgba[3], 0);
                        let cell = cells.entry(cell_x).or_insert([[0; 4]; 256]);
                        for column in x as usize..x as usize + width {
                            assert_eq!(cell[y * 16 + column][3], 0, "{label}: overlapping runs");
                            cell[y * 16 + column] = rgba;
                        }
                    }
                    assert_eq!(cells.len(), negative_count, "{label}");
                    for cell in cells.values() {
                        let mut colors = std::collections::BTreeSet::new();
                        for (index, actual) in cell.iter().enumerate() {
                            let mut expected =
                                reference.get_pixel((index % 16) as u32, (index / 16) as u32).0;
                            if expected[3] == 0 {
                                expected = [0; 4];
                            }
                            assert_eq!(actual[3], expected[3], "{label}: alpha at {index}");
                            if to_bpm < from_bpm {
                                assert_eq!(*actual, expected, "{label}: original red at {index}");
                            } else if expected[3] != 0 {
                                assert!(actual[0] <= 73 && actual[1] <= 156 && actual[2] <= 229);
                                assert!(actual[0] <= actual[1] && actual[1] <= actual[2]);
                                if expected == [248, 79, 79, 255] {
                                    assert_eq!(*actual, [73, 156, 229, 255]);
                                }
                                colors.insert([actual[0], actual[1], actual[2]]);
                            }
                        }
                        if to_bpm > from_bpm {
                            assert!(colors.len() > 2, "{label}: intermediate shades");
                        }
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "requires separately installed ADFX02 assets"]
fn adfx02_bpm_preview_uses_pgreat_ms_digits_and_places_each_type() {
    // Both skins: 1P lane x=76..515, 2P lane x=1413..1852, judge text y=470.., judge line y=357.
    for skin in [Skin::Ecfn, Skin::Starseeker] {
        for (side, lane) in [("1P", (76, 515)), ("2P", (1413, 1852))] {
            for (index, type_label) in TYPES.into_iter().enumerate() {
                let document = load(
                    skin,
                    &[
                        ("プレーサイド", side),
                        ("BPM変化予告 (BMZ)", type_label),
                        ("BPM変化予告タイミング", "1500ms"),
                    ],
                );
                let label = format!("{} {side} {type_label}", skin.atlas());
                assert_eq!(
                    document.bmz_bpm_change_preview.map(|preview| preview.lead_ms),
                    Some(1_500),
                    "{label}"
                );
                let outside = index >= 2;
                // The PGREAT ±ms rows: blue for increase, red for decrease.
                for (key, src_y) in [("inc", 3214), ("dec", 3230)] {
                    for (part, ref_id) in [("from", 19062), ("to", 19061)] {
                        let id = format!("num_bpm_preview_{part}_{key}");
                        let value = document.value.iter().find(|value| value.id == id).unwrap();
                        assert_eq!(value.src, skin.atlas(), "{label} {id}");
                        assert_eq!((value.x, value.y, value.w, value.h), (207, src_y, 160, 16));
                        assert_eq!((value.divx, value.digit, value.ref_id), (10, DIGITS, ref_id));
                    }
                }
                // The arrow outline matches the dark rim of each digit row.
                for (key, outline) in [("inc", "04080cff"), ("dec", "1e0c0cff")] {
                    let id = format!("txt_bpm_preview_arrow_{key}");
                    let arrow = document.text.iter().find(|text| text.id == id).unwrap();
                    assert_eq!(arrow.outline_color, outline, "{label} {id}");
                }
                let destinations = preview_destinations(&document);
                assert_eq!(destinations.len(), if outside { 14 } else { 6 }, "{label}");
                // Like FAST/SLOW and the score difference, the preview has no backing panel.
                assert!(
                    document.panel.iter().all(|panel| panel.id != "pnl_bpm_preview"),
                    "{label}"
                );
                let (left, right, bottom, top) = bounds(&destinations);
                assert_eq!(top - bottom, DIGIT_W, "{label}");
                if !outside {
                    let center = (lane.0 + lane.1) / 2;
                    assert!(((left + right) / 2 - center).abs() <= 1, "{label}: {left}..{right}");
                } else if side == "1P" {
                    // The lane-side number starts right next to the lane.
                    assert_eq!(left, lane.1 + 17, "{label}");
                } else {
                    assert_eq!(right, lane.0 - 17, "{label}");
                }
                match index {
                    0 => assert!(bottom >= 576, "{label}: above judge detail at {bottom}"),
                    1 => assert!(bottom > 359 && top <= 470, "{label}: {bottom}..{top}"),
                    2 => assert!(bottom >= 470 && top <= 560, "{label}: {bottom}..{top}"),
                    _ => assert!(bottom < 358 && top > 358, "{label}: {bottom}..{top}"),
                }
            }
        }
    }
}

/// Starseeker places FAST/SLOW and score difference next to the lane; the
/// preview moves 6px above them instead of overlapping or crowding them.
#[test]
#[ignore = "requires separately installed ADFX02 assets"]
fn starseeker_bpm_preview_moves_above_outside_judge_details() {
    let preview_rect =
        |options: &[(&str, &str)]| bounds(&preview_destinations(&load(Skin::Starseeker, options)));
    for side in ["1P", "2P"] {
        let free = preview_rect(&[
            ("プレーサイド", side),
            ("fast/slow", "Off"),
            ("スコア差分", "Off"),
            ("BPM変化予告 (BMZ)", TYPES[2]),
        ]);
        // FAST/SLOW TYPE-B: y=524..542.
        let above_fast_slow = preview_rect(&[
            ("プレーサイド", side),
            ("fast/slow", "EARLY/LATE"),
            ("fast/slow位置", "TYPE-B"),
            ("スコア差分", "Off"),
            ("BPM変化予告 (BMZ)", TYPES[2]),
        ]);
        assert!(free.2 < 542, "{side}: TYPE C overlaps FAST/SLOW TYPE-B by default");
        assert_eq!(above_fast_slow.2, 548, "{side}");
        assert_eq!((above_fast_slow.0, above_fast_slow.1), (free.0, free.1), "{side}");

        // Score difference TYPE-C: y=354..370 next to the judge line.
        let above_score = preview_rect(&[
            ("プレーサイド", side),
            ("fast/slow", "Off"),
            ("スコア差分", "mybest"),
            ("スコア差分位置", "TYPE-C"),
            ("BPM変化予告 (BMZ)", TYPES[3]),
        ]);
        assert_eq!(above_score.2, 376, "{side}");
    }
}

#[test]
#[ignore = "requires ADFX02 assets and a GPU; set BMZ_BPM_PREVIEW_DIR to save images"]
fn adfx02_bpm_preview_gpu_draws_colored_digits_next_to_the_lane() {
    use bmz_render::renderer::SurfaceSize;
    use bmz_render::snapshot::{BpmChangePreviewSnapshot, RenderSnapshot, UpcomingBpmChange};
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 1920, height: 1080 }).unwrap();
    let preview_dir = std::env::var_os("BMZ_BPM_PREVIEW_DIR").map(PathBuf::from);
    for skin in [Skin::Ecfn, Skin::Starseeker] {
        let reference = minus_reference(skin);
        for (side, type_index, lane_edge) in ["1P", "2P"].into_iter().flat_map(|side| {
            (0..4).map(move |index| {
                (
                    side,
                    index,
                    if index < 2 { None } else { Some(if side == "1P" { 532 } else { 1396 }) },
                )
            })
        }) {
            let option_pairs = [("プレーサイド", side), ("BPM変化予告 (BMZ)", TYPES[type_index])];
            let name = format!("{}-{side}-{}", skin.atlas(), (b'a' + type_index as u8) as char);
            let (left, right, bottom, top) =
                bounds(&preview_destinations(&load(skin, &option_pairs)));
            let decoded = decode_beatoraja_skin_request(BeatorajaSkinDecodeRequest {
                pinned_sources: None,
                skin_path: &skin.path(),
                kind: SkinKind::Play,
                options: &option_pairs
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect(),
                files: &BTreeMap::new(),
                runtime_state: &LuaLoadRuntimeState::default(),
                library_roots: &test_app_paths().skin_library_roots(),
                document_cache: None,
                source_cache: None,
                texture_cache: None,
                font_cache: None,
                installed_fonts: None,
            })
            .unwrap();
            install_decoded_skin(&mut renderer, decoded, SkinManifest::default()).unwrap();
            let mut frames: Vec<Vec<u8>> = Vec::new();
            for (case, remaining_ms, from_bpm, to_bpm) in [
                ("before", 2_500, 153.0, 156.0),
                ("increase", 500, 98.0, 150.0),
                ("decrease", 500, 155.0, 85.0),
                ("negative-to", 500, 155.0, -85.0),
                ("negative-from", 500, -155.0, 85.0),
                ("negative-both", 500, -155.0, -85.0),
                ("negative-decrease", 500, -155.0, -205.0),
                ("stop", 500, 155.0, 0.0),
                ("resume", 500, 0.0, 155.0),
                ("zero-negative", 500, 0.0, -85.0),
            ] {
                renderer.prepare_scene(AppSceneSnapshot::Play(RenderSnapshot {
                    time: TimeUs(10_000_000),
                    play_elapsed_time: TimeUs(15_000_000),
                    ready_elapsed_time: Some(TimeUs(12_000_000)),
                    resources_loaded: true,
                    skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
                    ),
                    now_bpm: from_bpm,
                    bpm_change_preview: BpmChangePreviewSnapshot {
                        next: Some(UpcomingBpmChange { remaining_ms, from_bpm, to_bpm }),
                        since_last_change_ms: None,
                    },
                    ..Default::default()
                }));
                renderer.render_last_plan().unwrap();
                let pixels = renderer.read_offscreen_rgba().unwrap();
                if case == "negative-to" {
                    let marker_rgba = reference.get_pixel(3, 5).0;
                    let matches_marker =
                        |rect: &bmz_render::plan::Rect, color: &bmz_render::plan::Color| {
                            (rect.width * 1920.0 - 1.0).abs() < 0.01
                                && (rect.height * 1080.0 - 1.0).abs() < 0.01
                                && rect.x * 1920.0 >= (left - 16) as f32
                                && rect.x * 1920.0 < (right + 16) as f32
                                && [color.r, color.g, color.b, color.a]
                                    .map(|v| (v * 255.0).round() as u8)
                                    == marker_rgba
                        };
                    let marker = renderer
                        .last_plan()
                        .unwrap()
                        .commands
                        .iter()
                        .find_map(|command| match command {
                            DrawCommand::Rect { rect, color } if matches_marker(rect, color) => {
                                Some(*rect)
                            }
                            DrawCommand::RectBatch { rects, .. } => rects
                                .iter()
                                .find(|item| matches_marker(&item.rect, &item.color))
                                .map(|item| item.rect),
                            _ => None,
                        })
                        .expect("red minus material marker");
                    let (cell_x, cell_y) = (
                        (marker.x * 1920.0).round() as usize - 3,
                        (marker.y * 1080.0).round() as usize - 5,
                    );
                    let mut expected = image::RgbaImage::new(16, 16);
                    let mut actual = image::RgbaImage::new(16, 16);
                    let mut max_delta = 0u8;
                    for y in 0..16usize {
                        for x in 0..16usize {
                            let index = ((cell_y + y) * 1920 + cell_x + x) * 4;
                            let source = reference.get_pixel(x as u32, y as u32).0;
                            let a = u32::from(source[3]);
                            let mut rgba = [0u8; 4];
                            for channel in 0..4 {
                                let foreground =
                                    if channel == 3 { 255 } else { u32::from(source[channel]) };
                                rgba[channel] = ((foreground * a
                                    + u32::from(frames[0][index + channel]) * (255 - a)
                                    + 127)
                                    / 255) as u8;
                                max_delta =
                                    max_delta.max(rgba[channel].abs_diff(pixels[index + channel]));
                            }
                            expected.put_pixel(x as u32, y as u32, image::Rgba(rgba));
                            actual.put_pixel(
                                x as u32,
                                y as u32,
                                image::Rgba(pixels[index..index + 4].try_into().unwrap()),
                            );
                        }
                    }
                    assert!(max_delta <= 1, "{name}: original material GPU delta {max_delta}");
                    println!("{name}: original material GPU max channel delta = {max_delta}");
                    if let Some(directory) = &preview_dir {
                        let mut pair =
                            image::RgbaImage::from_pixel(36, 16, image::Rgba([20, 20, 20, 255]));
                        image::imageops::replace(&mut pair, &expected, 0, 0);
                        image::imageops::replace(&mut pair, &actual, 20, 0);
                        image::imageops::resize(
                            &pair,
                            288,
                            128,
                            image::imageops::FilterType::Nearest,
                        )
                        .save(directory.join(format!("{name}-material-8x.png")))
                        .unwrap();
                    }
                }
                if let Some(directory) = &preview_dir {
                    std::fs::create_dir_all(directory).unwrap();
                    image::save_buffer(
                        directory.join(format!("{name}-{case}.png")),
                        &pixels,
                        1920,
                        1080,
                        image::ColorType::Rgba8,
                    )
                    .unwrap();
                    let image = image::RgbaImage::from_raw(1920, 1080, pixels.clone()).unwrap();
                    let x = (left - 32).max(0) as u32;
                    let y = (1080 - top - 64).max(0) as u32;
                    image::imageops::crop_imm(
                        &image,
                        x,
                        y,
                        (right + 32).min(1920) as u32 - x,
                        (1080 - bottom + 64).min(1080) as u32 - y,
                    )
                    .to_image()
                    .save(directory.join(format!("{name}-{case}-crop.png")))
                    .unwrap();
                }
                frames.push(pixels);
            }
            // Skin y is bottom-up; image rows are top-down. Include the arrow glyph margin.
            let rows = (1080 - top - 4).max(0) as usize..(1080 - bottom + 4).min(1080) as usize;
            let columns = left.max(0) as usize..right.min(1920) as usize;
            let matching = |frame: &[u8], matches: fn(&[u8]) -> bool| {
                let mut found = Vec::new();
                for x in columns.clone() {
                    for y in rows.clone() {
                        let index = (y * 1920 + x) * 4;
                        if matches(&frame[index..index + 3]) {
                            found.push((x as i32, y as i32));
                        }
                    }
                }
                found
            };
            // Digit fills are #499ce5 and #f84f4f.
            let blue = |p: &[u8]| p[2] > 180 && p[0] < 120 && p[2] as i32 - p[0] as i32 > 80;
            let red = |p: &[u8]| p[0] > 200 && p[2] < 120 && p[0] as i32 - p[2] as i32 > 80;
            assert!(matching(&frames[0], blue).is_empty(), "{name}: hidden before lead");
            assert!(matching(&frames[0], red).is_empty(), "{name}: hidden before lead");
            for (index, matches) in [
                (3, red as fn(&[u8]) -> bool),
                (4, blue),
                (5, blue),
                (6, red),
                (7, red),
                (8, blue),
                (9, red),
            ] {
                assert!(
                    matching(&frames[index], matches).len() > 30,
                    "{name}: signed/zero color at {index}"
                );
            }
            for (frame, matches, color) in
                [(&frames[1], blue as fn(&[u8]) -> bool, "blue"), (&frames[2], red, "red")]
            {
                let pixels = matching(frame, matches);
                assert!(pixels.len() > 60, "{name}: {color} preview drawn");
                let first = pixels.iter().map(|p| p.0).min().unwrap();
                let last = pixels.iter().map(|p| p.0).max().unwrap();
                // Narrow glyphs such as "1" sit inside their 16px cell.
                match lane_edge {
                    Some(edge) if edge < 960 => {
                        assert!(
                            (edge..edge + 8).contains(&first),
                            "{name} {color}: starts at {first}"
                        )
                    }
                    Some(edge) => {
                        assert!((edge - 8..edge).contains(&last), "{name} {color}: ends at {last}")
                    }
                    None => {
                        // The arrow is centered on the lane; digits sit on both sides.
                        let mid = (left + right) / 2;
                        let center = |selected: &dyn Fn(i32) -> bool| {
                            let ys = pixels.iter().filter(|p| selected(p.0)).map(|p| p.1);
                            let (min, max) =
                                ys.fold((i32::MAX, i32::MIN), |r, y| (r.0.min(y), r.1.max(y)));
                            (min + max) as f32 / 2.0
                        };
                        let arrow = center(&|x| (mid - 10..mid + 10).contains(&x));
                        let digits = center(&|x| !(mid - 10..mid + 10).contains(&x));
                        assert!(
                            (arrow - digits).abs() <= 1.0,
                            "{name} {color}: digits {digits}, arrow {arrow}"
                        );
                    }
                }
            }
        }
    }
}

/// Writes screenshots of every preview type next to each FAST/SLOW and score
/// difference position, with a judgement on screen so those details are drawn.
#[test]
#[ignore = "requires ADFX02 assets and a GPU; writes screenshots to BMZ_BPM_PREVIEW_DIR"]
fn adfx02_bpm_preview_judge_detail_screenshots() {
    use bmz_core::judge::{Judge, TimingSide};
    use bmz_core::lane::Lane;
    use bmz_render::renderer::SurfaceSize;
    use bmz_render::snapshot::{
        BpmChangePreviewSnapshot, DisplayJudgement, RenderSnapshot, UpcomingBpmChange,
    };
    let directory =
        PathBuf::from(std::env::var_os("BMZ_BPM_PREVIEW_DIR").expect("set BMZ_BPM_PREVIEW_DIR"));
    std::fs::create_dir_all(&directory).unwrap();

    let mut cases: Vec<(Skin, String, Vec<(&str, &str)>)> = Vec::new();
    for side in ["1P", "2P"] {
        for (type_index, type_label) in TYPES.into_iter().enumerate() {
            let type_name = (b'a' + type_index as u8) as char;
            for fast_slow in ["TYPE-A", "TYPE-B", "TYPE-C"] {
                for score in ["TYPE-A", "TYPE-B", "TYPE-C"] {
                    cases.push((
                        Skin::Starseeker,
                        format!("starseeker-{side}-{type_name}-fs{fast_slow}-diff{score}"),
                        vec![
                            ("プレーサイド", side),
                            ("fast/slow", "EARLY/LATE"),
                            ("fast/slow位置", fast_slow),
                            ("スコア差分", "mybest"),
                            ("スコア差分位置", score),
                            // Starseeker defines the score difference in the graph module.
                            ("スコアグラフ", "On"),
                            ("BPM変化予告 (BMZ)", type_label),
                        ],
                    ));
                }
            }
            cases.push((
                Skin::Ecfn,
                format!("ecfn-{side}-{type_name}"),
                vec![
                    ("プレーサイド", side),
                    ("判定タイミング表示", "EARLY/LATE"),
                    ("スコア差分", "mybest"),
                    ("BPM変化予告 (BMZ)", type_label),
                ],
            ));
        }
    }
    // Mirror a normal (non-autoplay) play start with a saved best, as the app passes
    // to play skins; score difference draw callbacks read NUMBER_HIGHSCORE (150).
    let runtime_state = LuaLoadRuntimeState {
        runtime_mode: bmz_skin::LuaSkinRuntimeMode::Compat,
        number_values: BTreeMap::from([(150, 1_200)]),
        option_values: BTreeMap::from([(32, true), (33, false), (61, true), (82, true)]),
        ..Default::default()
    };
    for (skin, name, options) in cases {
        let decoded = decode_beatoraja_skin_request(BeatorajaSkinDecodeRequest {
            pinned_sources: None,
            skin_path: &skin.path(),
            kind: SkinKind::Play,
            options: &options.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
            files: &BTreeMap::new(),
            runtime_state: &runtime_state,
            library_roots: &test_app_paths().skin_library_roots(),
            document_cache: None,
            source_cache: None,
            texture_cache: None,
            font_cache: None,
            installed_fonts: None,
        })
        .unwrap();
        // A fresh renderer per screenshot: skins reuse texture IDs between installs.
        let mut renderer = Renderer::default();
        renderer.attach_offscreen(SurfaceSize { width: 1920, height: 1080 }).unwrap();
        install_decoded_skin(&mut renderer, decoded, SkinManifest::default()).unwrap();
        // The judge image blinks between a text frame and a blank frame every 30ms;
        // 130ms after the judgement shows the text frame.
        let now = TimeUs(10_000_000);
        renderer.prepare_scene(AppSceneSnapshot::Play(RenderSnapshot {
            time: now,
            play_elapsed_time: TimeUs(15_000_000),
            ready_elapsed_time: Some(TimeUs(12_000_000)),
            resources_loaded: true,
            skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
            ),
            now_bpm: 155.0,
            ex_score: 1_234,
            past_notes: 700,
            total_notes: 1_000,
            best_ex_score: Some(1_200),
            projected_best_ex_score: Some(1_100),
            target_ex_score: Some(1_300),
            recent_judgements: vec![DisplayJudgement {
                lane: Lane::Key4,
                judge: Judge::Great,
                side: Some(TimingSide::Fast),
                text: "GREAT".into(),
                combo: 345,
                delta_us: 23_000,
                time: TimeUs(now.0 - 130_000),
                is_miss: false,
                timing_ms_suppressed: false,
            }],
            bpm_change_preview: BpmChangePreviewSnapshot {
                next: Some(UpcomingBpmChange {
                    remaining_ms: 500,
                    from_bpm: -155.0,
                    to_bpm: -85.0,
                }),
                since_last_change_ms: None,
            },
            ..Default::default()
        }));
        renderer.render_last_plan().unwrap();
        let pixels = renderer.read_offscreen_rgba().unwrap();
        image::save_buffer(
            directory.join(format!("{name}.png")),
            &pixels,
            1920,
            1080,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

fn load_with_offset(
    skin: Skin,
    options: &[(&str, &str)],
    offset: bmz_skin::LuaSkinOffsetValue,
) -> SkinDocument {
    let path = skin.path();
    let context = SkinPathContext::new(&path, test_app_paths().skin_library_roots()).unwrap();
    load_skin_document_with_path_context(
        &path,
        SkinKind::Play,
        &options.iter().map(|(key, value)| ((*key).into(), (*value).into())).collect(),
        &BTreeMap::new(),
        &LuaLoadRuntimeState {
            offset_values: BTreeMap::from([("BPM変化予告の表示位置".to_string(), offset)]),
            offset_id_values: BTreeMap::from([(48, offset)]),
            ..Default::default()
        },
        None,
        Some(&context),
    )
    .unwrap()
    .document
}

/// TYPE A sits above FAST/SLOW (offsets 3, 33); B/C follow the judge text (3, 32); D follows LIFT.
#[test]
#[ignore = "requires separately installed ADFX02 assets"]
fn adfx02_bpm_preview_offset_ids_follow_neighbors() {
    for skin in [Skin::Ecfn, Skin::Starseeker] {
        for (index, expected) in
            [vec![3, 33], vec![3, 32], vec![3, 32], vec![3]].into_iter().enumerate()
        {
            let document = load(skin, &[("BPM変化予告 (BMZ)", TYPES[index])]);
            for destination in preview_destinations(&document) {
                assert_eq!(destination.offsets, expected, "{} {}", TYPES[index], destination.id);
            }
            let offset =
                document.offset.iter().find(|offset| offset.name == "BPM変化予告の表示位置");
            assert_eq!(offset.map(|offset| offset.id), Some(48));
        }
    }
}

/// x/y move the preview; w/h resize each digit, the arrow and the gaps; a changes alpha.
#[test]
#[ignore = "requires separately installed ADFX02 assets"]
fn adfx02_bpm_preview_custom_offset_adjusts_position_size_and_alpha() {
    for skin in [Skin::Ecfn, Skin::Starseeker] {
        let options = [("BPM変化予告 (BMZ)", TYPES[0])];
        let base = load(skin, &options);
        let offset = bmz_skin::LuaSkinOffsetValue {
            x: 10,
            y: -5,
            w: 16,
            h: 16,
            a: -55,
            ..Default::default()
        };
        let adjusted = load_with_offset(skin, &options, offset);
        let find = |document: &SkinDocument, id: &str| {
            let destination = preview_destinations(document)
                .into_iter()
                .find(|destination| destination.id == id && destination.op.contains(&19066))
                .unwrap();
            let SkinDstEntry::Frame(last) = destination.dst.last().unwrap() else {
                panic!("frame")
            };
            (*frame(&destination), last.a)
        };
        let (base_to, _) = find(&base, "num_bpm_preview_to_dec");
        let (to, alpha) = find(&adjusted, "num_bpm_preview_to_dec");
        assert_eq!((to.w, to.h, alpha), (Some(32), Some(32), Some(200)), "{}", skin.atlas());
        assert_eq!(to.y, base_to.y.map(|y| y - 5));
        let (base_arrow, _) = find(&base, "txt_bpm_preview_arrow_dec");
        let (arrow, _) = find(&adjusted, "txt_bpm_preview_arrow_dec");
        assert_eq!(arrow.x, base_arrow.x.map(|x| x + 10));
        assert_eq!(arrow.w, base_arrow.w.map(|w| w * 2));
        assert_eq!(
            to.x.unwrap() - arrow.x.unwrap(),
            (base_to.x.unwrap() - base_arrow.x.unwrap()) * 2
        );
        let size = |document: &SkinDocument| {
            document.text.iter().find(|text| text.id == "txt_bpm_preview_arrow_dec").unwrap().size
        };
        assert_eq!(size(&adjusted), size(&base) * 2);
        let bars = |document: &SkinDocument| {
            document
                .all_destinations(&document.enabled_options())
                .into_iter()
                .filter(|destination| destination.id == "-111" && destination.op.contains(&19064))
                .cloned()
                .collect::<Vec<_>>()
        };
        let base_bars = bars(&base);
        let adjusted_bars = bars(&adjusted);
        assert!(!base_bars.is_empty());
        assert_eq!(base_bars.len(), adjusted_bars.len());
        for (base_bar, adjusted_bar) in base_bars.iter().zip(&adjusted_bars) {
            let (base_frame, adjusted_frame) = (frame(base_bar), frame(adjusted_bar));
            assert_eq!(base_frame.h, Some(1));
            assert_eq!(
                (adjusted_frame.w, adjusted_frame.h),
                (base_frame.w.map(|w| w * 2), Some(2))
            );
            assert_eq!(
                adjusted_frame.x.unwrap() - arrow.x.unwrap(),
                (base_frame.x.unwrap() - base_arrow.x.unwrap()) * 2
            );
            assert_eq!(
                adjusted_frame.y.unwrap() - to.y.unwrap(),
                (base_frame.y.unwrap() - base_to.y.unwrap()) * 2
            );
            assert_eq!(base_bar.offsets, adjusted_bar.offsets);
            let SkinDstEntry::Frame(base_last) = base_bar.dst.last().unwrap() else {
                panic!("frame")
            };
            let SkinDstEntry::Frame(last) = adjusted_bar.dst.last().unwrap() else {
                panic!("frame")
            };
            assert_eq!(last.a, base_last.a.map(|a| (a * 200 + 127) / 255));
        }
    }
}

/// In the draw plan, LIFT and the judge / judge detail offsets move the preview as its neighbors move.
#[test]
#[ignore = "requires separately installed ADFX02 assets"]
fn adfx02_bpm_preview_moves_with_lift_and_judge_offsets() {
    use bmz_core::judge::{Judge, TimingSide};
    use bmz_core::lane::Lane;
    use bmz_render::skin_offset::{SkinOffsetValue, SkinOffsetValues};
    use bmz_render::snapshot::{
        BpmChangePreviewSnapshot, DisplayJudgement, RenderSnapshot, UpcomingBpmChange,
    };
    let positions = |skin: Skin, type_label: &str, lift: f32, offsets: &[(i32, i32)]| {
        let options = BTreeMap::from([
            ("判定タイミング表示".to_string(), "EARLY/LATE".to_string()),
            ("fast/slow".to_string(), "EARLY/LATE".to_string()),
            ("BPM変化予告 (BMZ)".to_string(), type_label.to_string()),
        ]);
        let decoded = decode_beatoraja_skin_request(BeatorajaSkinDecodeRequest {
            pinned_sources: None,
            skin_path: &skin.path(),
            kind: SkinKind::Play,
            options: &options,
            files: &BTreeMap::new(),
            runtime_state: &LuaLoadRuntimeState::default(),
            library_roots: &test_app_paths().skin_library_roots(),
            document_cache: None,
            source_cache: None,
            texture_cache: None,
            font_cache: None,
            installed_fonts: None,
        })
        .unwrap();
        let mut renderer = Renderer::default();
        install_decoded_skin(&mut renderer, decoded, SkinManifest::default()).unwrap();
        let mut skin_offsets = SkinOffsetValues::default();
        for &(id, y) in offsets {
            skin_offsets.set(id, SkinOffsetValue { y, ..Default::default() });
        }
        renderer.prepare_scene(AppSceneSnapshot::Play(RenderSnapshot {
            time: TimeUs(10_000_000),
            play_elapsed_time: TimeUs(15_000_000),
            ready_elapsed_time: Some(TimeUs(12_000_000)),
            resources_loaded: true,
            skin_attempt: bmz_render::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
            ),
            lift,
            skin_offsets,
            recent_judgements: vec![DisplayJudgement {
                lane: Lane::Key1,
                judge: Judge::Great,
                side: Some(TimingSide::Fast),
                text: "GREAT".into(),
                combo: 1,
                delta_us: 20_000,
                time: TimeUs(9_870_000),
                is_miss: false,
                timing_ms_suppressed: false,
            }],
            bpm_change_preview: BpmChangePreviewSnapshot {
                next: Some(UpcomingBpmChange { remaining_ms: 500, from_bpm: 155.0, to_bpm: 85.0 }),
                since_last_change_ms: None,
            },
            ..Default::default()
        }));
        let commands = &renderer.last_plan().unwrap().commands;
        let arrow = commands
            .iter()
            .find_map(|command| match command {
                DrawCommand::Text { text, origin, .. } if text == "»" => Some(origin.y * 1080.0),
                _ => None,
            })
            .expect("preview arrow");
        // EARLY/LATE image: 74x18 skin pixels.
        let fast = commands
            .iter()
            .find_map(|command| match command {
                DrawCommand::Image { rect, .. }
                    if (rect.width * 1920.0 - 74.0).abs() < 0.5
                        && (rect.height * 1080.0 - 18.0).abs() < 0.5 =>
                {
                    Some(rect.y * 1080.0)
                }
                _ => None,
            })
            .expect("FAST image");
        (arrow, fast)
    };
    // (type, lift, offsets, expected arrow movement minus FAST movement in image rows).
    // FAST uses offsets 3 and 33; a positive offset y moves up (negative rows).
    let cases: [(usize, f32, &[(i32, i32)], f32); 4] = [
        (0, 0.1, &[(33, 30)], 0.0),
        (1, 0.1, &[(32, 20)], -20.0),
        (2, 0.1, &[(32, 20)], -20.0),
        (3, 0.1, &[(33, 30)], 30.0),
    ];
    for skin in [Skin::Ecfn, Skin::Starseeker] {
        for (type_index, lift, offsets, expected) in cases {
            let label = format!("{} {}", skin.atlas(), TYPES[type_index]);
            let (arrow, fast) = positions(skin, TYPES[type_index], 0.0, &[]);
            let (moved_arrow, moved_fast) = positions(skin, TYPES[type_index], lift, offsets);
            let fast_delta = moved_fast - fast;
            assert!(fast_delta.abs() > 1.0, "{label}: FAST moved by {fast_delta}");
            let relative = (moved_arrow - arrow) - fast_delta;
            assert!(
                (relative - expected).abs() < 0.5,
                "{label} {offsets:?}: {relative} vs {expected}"
            );
        }
    }
}
