use super::*;

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires an OpenGL adapter"]
fn offscreen_video_uses_opengl_when_no_vulkan_driver_is_available() {
    // Limit the Vulkan loader to the child so other GPU tests can still use it.
    let missing = std::ffi::OsStr::new("/dev/null");
    if std::env::var_os("VK_DRIVER_FILES").as_deref() != Some(missing) {
        let module = module_path!().split_once("::").unwrap().1;
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact"])
            .arg(format!(
                "{module}::offscreen_video_uses_opengl_when_no_vulkan_driver_is_available"
            ))
            .env("VK_DRIVER_FILES", missing)
            .env("VK_ICD_FILENAMES", missing)
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut renderer = Renderer::default();
    renderer.attach_offscreen_for_video(SurfaceSize { width: 8, height: 2 }, false).unwrap();
    assert_eq!(renderer.effective_backend(), Some(WgpuBackend::Gl));
    assert_eq!(renderer.read_offscreen_rgba().unwrap().len(), 8 * 2 * 4);
}

#[test]
#[ignore = "requires an offscreen GPU adapter"]
fn lr2_blends_match_dxlib_pixels_and_keep_black_additive_texels_neutral() {
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 100, height: 100 }).unwrap();
    let clear = Color::rgb(160.0 / 255.0, 120.0 / 255.0, 80.0 / 255.0);
    // Reference RGB from DxLib (D3D9/9Ex), including non-white source and destination.
    for (blend, alpha, dst_alpha, expected) in [
        (BlendMode::Normal, 128, 255u8, [112, 120, 120]),
        (BlendMode::Add, 128, 255, [192, 180, 160]),
        (BlendMode::Subtract, 128, 255, [128, 60, 0]),
        (BlendMode::Multiply, 128, 255, [40, 56, 50]),
        (BlendMode::InvertDestination, 128, 255, [24, 64, 110]),
        (BlendMode::InvertRgb, 128, 255, [176, 128, 88]),
        (BlendMode::InvertRgb, 255, 255, [191, 135, 95]),
        (BlendMode::MultiplyAlpha, 128, 255, [100, 88, 65]),
        (BlendMode::MultiplyAlpha, 128, 127, [130, 104, 72]),
        (BlendMode::MultiplyAlpha, 0, 255, [160, 120, 80]),
    ] {
        renderer
            .upsert_rgba_texture_ref(TextureId(905), 2, 1, &[64, 120, 160, alpha, 0, 0, 0, 255])
            .unwrap();
        let mut command = sample_image(905, blend);
        let DrawCommand::Image { tint, .. } = &mut command else { unreachable!() };
        tint.a = f32::from(dst_alpha) / 255.0;
        renderer.last_plan = Some(DrawPlan { clear, commands: vec![command] });
        renderer.render_last_plan().unwrap();
        let rgba = renderer.read_offscreen_rgba().unwrap();
        let pixel = |x: usize| &rgba[(40 * 100 + x) * 4..][..3];
        let rgb = pixel(17);
        assert!(
            rgb.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= 1),
            "{blend:?} {alpha}/{dst_alpha}: {rgb:?} != {expected:?}"
        );
        if blend == BlendMode::Add {
            assert_eq!(pixel(32), &[160, 120, 80]);
        }
    }
}

#[test]
#[ignore = "requires an offscreen GPU adapter"]
fn lr2_text_blends_use_the_glyph_coverage() {
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 100, height: 100 }).unwrap();
    let clear = Color::rgb(0.5, 0.5, 0.5);
    for mode in [BlendMode::Add, BlendMode::Subtract, BlendMode::MultiplyAlpha] {
        let mut command = sample_text();
        let DrawCommand::Text { blend, style, .. } = &mut command else { unreachable!() };
        *blend = mode;
        style.size = 0.6;
        style.color = Color::rgb(0.25, 0.25, 0.25);
        renderer.last_plan = Some(DrawPlan { clear, commands: vec![command] });
        renderer.render_last_plan().unwrap();
        let rgba = renderer.read_offscreen_rgba().unwrap();
        let intensities = rgba.as_chunks::<4>().0.iter().map(|p| p[0]);
        let min = intensities.clone().min().unwrap();
        let max = intensities.max().unwrap();
        if mode == BlendMode::Add {
            assert!(min == rgba[0] && max > 180, "{mode:?}: {min}..{max}");
        } else {
            assert!(max == rgba[0] && min < 80, "{mode:?}: {min}..{max}");
        }
    }
}

#[test]
#[ignore = "requires an offscreen GPU adapter"]
fn beatoraja_bilinear_rejects_transparent_white_at_a_scaled_edge() {
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 8, height: 2 }).unwrap();
    let texture = TextureId(904);
    renderer.upsert_rgba_texture_ref(texture, 2, 1, &[255, 255, 255, 0, 0, 200, 0, 255]).unwrap();
    let image = |y, sampling| DrawCommand::Image {
        rect: Rect { x: 0.0, y, width: 1.0, height: 0.5 },
        uv: UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
        source_size: Some(SkinImageSize { width: 2.0, height: 1.0 }),
        texture,
        tint: Color::rgb(1.0, 1.0, 1.0),
        blend: BlendMode::Normal,
        sampling,
    };
    renderer.last_plan = Some(DrawPlan {
        clear: Color::rgb(0.0, 0.0, 0.0),
        commands: vec![
            image(0.0, ImageSampling::Linear),
            image(0.5, ImageSampling::BeatorajaBilinear),
        ],
    });
    renderer.render_last_plan().unwrap();
    let rgba = renderer.read_offscreen_rgba().unwrap();
    let pixel = |x: usize, y: usize| &rgba[(y * 8 + x) * 4..][..4];
    assert!(pixel(3, 0)[0] > 0);
    assert_eq!(pixel(3, 1), &[0, 0, 0, 255]);
    let edge = pixel(4, 1);
    assert_eq!([edge[0], edge[2], edge[3]], [0, 0, 255]);
    assert!((124..=126).contains(&edge[1]), "{edge:?}");
}

#[test]
#[ignore = "requires an offscreen GPU adapter"]
fn offscreen_readback_keeps_order_when_buffers_are_reused() {
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 3, height: 2 }).unwrap();
    let mut slots =
        [renderer.offscreen_readback().unwrap(), renderer.offscreen_readback().unwrap()];
    let frames: [(Color, [u8; 4]); 3] = [
        (Color::rgb(1.0, 0.0, 0.0), [255, 0, 0, 255]),
        (Color::rgb(0.0, 1.0, 0.0), [0, 255, 0, 255]),
        (Color::rgb(0.0, 0.0, 1.0), [0, 0, 255, 255]),
    ];
    for (frame, &(color, _)) in frames.iter().enumerate() {
        renderer.last_plan = Some(DrawPlan { clear: color, commands: vec![] });
        renderer.render_last_plan().unwrap();
        slots[frame % 2].enqueue().unwrap();
        if frame > 0 {
            assert_eq!(slots[(frame - 1) % 2].read().unwrap(), frames[frame - 1].1.repeat(6));
        }
    }
    assert_eq!(slots[0].read().unwrap(), frames[2].1.repeat(6));
}

#[test]
#[ignore = "requires an offscreen GPU adapter"]
fn offscreen_nv12_readback_converts_with_bt601_limited_range() {
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 8, height: 4 }).unwrap();
    assert!(renderer.supports_nv12_readback());
    renderer.last_plan = Some(DrawPlan {
        clear: Color::rgb(1.0, 0.0, 0.0),
        commands: vec![DrawCommand::Rect {
            rect: Rect { x: 0.0, y: 0.0, width: 0.5, height: 1.0 },
            color: Color::rgb(1.0, 1.0, 1.0),
        }],
    });
    renderer.render_last_plan().unwrap();
    let mut readback = renderer.offscreen_readback_nv12().unwrap();
    assert_eq!(readback.layout(), crate::renderer::ReadbackLayout::Nv12);
    for _ in 0..2 {
        readback.enqueue().unwrap();
        let nv12 = readback.read().unwrap();
        let luma_row = [235, 235, 235, 235, 81, 81, 81, 81];
        let chroma_row = [128, 128, 128, 128, 90, 240, 90, 240];
        assert_eq!(nv12, [luma_row.repeat(4), chroma_row.repeat(2)].concat());
    }
    // Width 6 cannot be packed four luma samples per word.
    renderer.attach_offscreen(SurfaceSize { width: 6, height: 4 }).unwrap();
    assert!(!renderer.supports_nv12_readback());
    assert!(renderer.offscreen_readback_nv12().is_err());
}

#[test]
#[ignore = "requires an offscreen GPU adapter"]
fn offscreen_readback_reports_a_staging_buffer_allocation_error() {
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 3, height: 2 }).unwrap();
    // Force the staging buffer descriptor past the device's buffer size limit.
    renderer.gpu.as_mut().unwrap().config.height = u32::MAX;
    let Err(error) = renderer.offscreen_readback() else {
        panic!("expected a buffer allocation error");
    };
    assert!(error.to_string().contains("cannot allocate offscreen readback buffer"));
    renderer.gpu.as_mut().unwrap().config.height = 2;
    renderer.offscreen_readback().unwrap();
}

#[test]
#[ignore = "requires an offscreen GPU adapter; run explicitly for Kaleid potion rendering"]
fn potion_rgb_inversion_preserves_source_alpha_on_gpu() {
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 3, height: 1 }).unwrap();
    let id = TextureId(903);
    renderer
        .upsert_rgba_texture_ref(id, 3, 1, &[255, 0, 0, 255, 255, 0, 0, 128, 255, 0, 0, 0])
        .unwrap();
    renderer.last_plan = Some(DrawPlan {
        clear: Color::rgb(0.0, 0.0, 0.0),
        commands: vec![DrawCommand::Image {
            rect: Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            uv: UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            source_size: None,
            tint: Color::rgb(1.0, 1.0, 1.0),
            texture: id,
            blend: BlendMode::InvertRgb,
            sampling: crate::plan::ImageSampling::Nearest,
        }],
    });
    renderer.render_last_plan().unwrap();
    let pixels = renderer.read_offscreen_rgba().unwrap();
    assert_eq!(&pixels[..4], &[0, 255, 255, 255]);
    assert!(pixels[4] == 0 && (127..=129).contains(&pixels[5]) && pixels[5] == pixels[6]);
    assert_eq!(&pixels[8..12], &[0, 0, 0, 255]);
}

#[test]
#[ignore = "requires a GPU; run explicitly for sliced image sampling changes"]
fn nearest_sliced_images_match_an_unsliced_image_when_scaled() {
    let id = TextureId(902);
    let pixels: Vec<_> = (0..16).flat_map(|x| [x * 15, 255 - x * 15, 70, 255]).collect();
    for scale in [1, 2, 3] {
        let mut renderer = Renderer::default();
        let width = 12 * scale;
        renderer.attach_offscreen(SurfaceSize { width, height: 2 }).unwrap();
        renderer.upsert_rgba_texture_ref(id, 16, 1, &pixels).unwrap();
        let image = |start: f32, len: f32, row: f32, rotated| {
            let rect = Rect { x: start / 12.0, y: row / 2.0, width: len / 12.0, height: 0.5 };
            let uv = UvRect { x: (start + 2.0) / 16.0, y: 0.0, width: len / 16.0, height: 1.0 };
            let source_size = Some(SkinImageSize { width: 16.0, height: 1.0 });
            if rotated {
                DrawCommand::RotatedImage {
                    rect,
                    uv,
                    source_size,
                    texture: id,
                    tint: Color::rgb(1.0, 1.0, 1.0),
                    blend: BlendMode::Normal,
                    sampling: crate::plan::ImageSampling::Nearest,
                    angle_rad: 0.0,
                    center: Point { x: 0.5, y: 0.5 },
                    post_scale: Point { x: 1.0, y: 1.0 },
                }
            } else {
                DrawCommand::Image {
                    rect,
                    uv,
                    source_size,
                    texture: id,
                    tint: Color::rgb(1.0, 1.0, 1.0),
                    blend: BlendMode::Normal,
                    sampling: crate::plan::ImageSampling::Nearest,
                }
            }
        };
        renderer.last_plan = Some(DrawPlan {
            clear: Color::rgb(0.0, 0.0, 0.0),
            commands: vec![
                image(0.0, 12.0, 0.0, false),
                image(0.0, 5.0, 1.0, false),
                image(5.0, 7.0, 1.0, true),
            ],
        });
        renderer.render_last_plan().unwrap();
        let rgba = renderer.read_offscreen_rgba().unwrap();
        let stride = width as usize * 4;
        let expected: Vec<_> = pixels[8..56]
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| std::iter::repeat_n(pixel, scale as usize).flatten().copied())
            .collect();
        assert_eq!(&rgba[..stride], expected, "source pixels at scale {scale}");
        assert_eq!(&rgba[..stride], &rgba[stride..], "scale {scale}");
    }
}

#[test]
#[ignore = "requires a GPU; run explicitly for LR2 blending changes"]
fn subtractive_skin_image_darkens_pixels_and_preserves_alpha_on_gpu() {
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 4, height: 4 }).unwrap();
    let id = TextureId(901);
    renderer.upsert_rgba_texture_ref(id, 1, 1, &[255, 0, 0, 128]).unwrap();
    renderer.last_plan = Some(DrawPlan {
        clear: Color::rgb(1.0, 1.0, 1.0),
        commands: vec![DrawCommand::Image {
            rect: Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            uv: UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            source_size: None,
            tint: Color::rgba(1.0, 1.0, 1.0, 1.0),
            texture: id,
            blend: BlendMode::Subtract,
            sampling: crate::plan::ImageSampling::Nearest,
        }],
    });
    renderer.render_last_plan().unwrap();
    let pixels = renderer.read_offscreen_rgba().unwrap();
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| { (126..=128).contains(&pixel[0]) && pixel[1..] == [255, 255, 255] }),
        "{pixels:?}"
    );
}

#[test]
#[ignore = "requires a GPU; run explicitly for texture upload changes"]
fn reusable_texture_uploads_preserve_pixels_order_and_resize() {
    let mut renderer = Renderer::default();
    renderer.attach_offscreen(SurfaceSize { width: 257, height: 129 }).unwrap();
    let id = TextureId(900);
    renderer.last_plan = Some(DrawPlan {
        clear: Color::rgb(0.0, 0.0, 0.0),
        commands: vec![DrawCommand::Image {
            rect: Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            uv: UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            source_size: None,
            texture: id,
            tint: Color::rgb(1.0, 1.0, 1.0),
            blend: BlendMode::Normal,
            sampling: crate::plan::ImageSampling::Nearest,
        }],
    });
    // Odd-width rows, slot exhaustion before a draw, subsequent reuse, and
    // same-ID resize must all retain the last submitted pixels.
    for (width, height) in [(257, 129), (640, 360), (257, 129), (1, 1)] {
        for cycle in 0..2 {
            for color in [
                [255, 0, 0, 255],
                [0, 255, 0, 255],
                [0, 0, 255, 255],
                [255, 255, 0, 255],
                [0, 255, 255, 255],
            ] {
                renderer
                    .upsert_rgba_texture_ref(
                        id,
                        width,
                        height,
                        &color.repeat((width * height) as usize),
                    )
                    .unwrap();
            }
            renderer.render_last_plan().unwrap();
            assert_eq!(
                renderer.read_offscreen_rgba().unwrap(),
                [0, 255, 255, 255].repeat(257 * 129),
                "size {width}x{height}, cycle {cycle}"
            );
        }
    }
    for phase in 0..2 {
        let pixels: Vec<_> = (0..129)
            .flat_map(|y| {
                (0..257).flat_map(move |x| {
                    [
                        ((x + phase) % 2 * 255) as u8,
                        (y % 2 * 255) as u8,
                        ((x + y) % 2 * 255) as u8,
                        255,
                    ]
                })
            })
            .collect();
        renderer.upsert_rgba_texture_ref(id, 257, 129, &pixels).unwrap();
        renderer.render_last_plan().unwrap();
        assert_eq!(renderer.read_offscreen_rgba().unwrap(), pixels);
    }
}

#[test]
fn gpu_texture_validation_rejects_oversized_images_before_allocation() {
    assert!(validate_rgba_texture_for_device(4, 5, 1, &[0; 20]).is_err());
    assert!(validate_rgba_texture_for_device(4, 1, 5, &[0; 20]).is_err());
    assert!(validate_rgba_texture_for_device(4, 4, 4, &[0; 64]).is_ok());
    assert!(validate_rgba_texture_for_device(4, 0, 1, &[]).is_err());
    assert!(validate_rgba_texture_for_device(4, 1, 1, &[0; 3]).is_err());
}

#[test]
fn renderer_queues_texture_assets_before_surface_attach() {
    let mut renderer = Renderer::default();
    let asset = crate::assets::RgbaImageAsset { width: 1, height: 1, pixels: vec![255, 0, 0, 255] };

    renderer.upsert_image_asset(crate::plan::TextureId(9), &asset).unwrap();

    assert_eq!(renderer.pending_textures.len(), 1);
    assert_eq!(renderer.pending_textures[0].id, crate::plan::TextureId(9));
}

fn animated_frames(count: usize, size: u32) -> std::sync::Arc<crate::assets::AnimatedImage> {
    let frames = (0..count)
        .map(|index| {
            let frame = crate::assets::RgbaImageAsset {
                width: size,
                height: size,
                pixels: vec![index as u8; (size * size * 4) as usize],
            };
            (frame, std::time::Duration::from_millis(100))
        })
        .collect();
    std::sync::Arc::new(crate::assets::AnimatedImage::new(frames, None).unwrap())
}

#[test]
fn sprite_sheets_wait_for_a_device_and_take_its_layout() {
    use crate::skin::{SkinDocumentTexture, SkinImageSize, SkinTextureId};

    let id = crate::plan::TextureId(10_000);
    let mut renderer = Renderer::default();
    // 60 frames of 64 px: 6x10 under the provisional 16384 px, 8x8 on a 512 px GPU.
    let provisional = renderer.upsert_skin_sprite_sheet(id, animated_frames(60, 64)).unwrap();
    assert_eq!(provisional, SkinImageSize { width: 384.0, height: 640.0 });
    assert_eq!(renderer.pending_sprite_sheets.len(), 1);
    assert!(renderer.pending_textures.is_empty());
    let document: crate::skin::SkinDocument =
        serde_json::from_str(r#"{"type":0,"w":100,"h":100}"#).unwrap();
    renderer.set_skin_context(SkinContext::from_manifest_and_document(
        crate::skin::default_skin_manifest(),
        document,
        [SkinDocumentTexture {
            source_id: "anim".to_string(),
            texture: SkinTextureId(id.0),
            source_size: provisional,
        }],
    ));

    renderer.layout_pending_sprite_sheets(512);

    assert!(renderer.pending_sprite_sheets.is_empty());
    let texture = renderer.pending_textures.iter().find(|texture| texture.id == id).unwrap();
    assert_eq!((texture.width, texture.height), (512, 512));
    assert_eq!(
        renderer.play_skin_context.source_size("anim"),
        Some(SkinImageSize { width: 512.0, height: 512.0 })
    );
}

#[test]
fn sprite_sheets_that_fit_no_layout_are_skipped() {
    let id = crate::plan::TextureId(10_001);
    let mut renderer = Renderer::default();
    renderer.upsert_skin_sprite_sheet(id, animated_frames(60, 64)).unwrap();

    // 64 px frames: 60 frames need more than one 100 px row or column.
    renderer.layout_pending_sprite_sheets(100);

    assert!(renderer.pending_sprite_sheets.is_empty());
    assert!(renderer.pending_textures.iter().all(|texture| texture.id != id));
}

#[test]
fn a_still_upload_replaces_a_pending_sprite_sheet() {
    let id = crate::plan::TextureId(10_002);
    let mut renderer = Renderer::default();
    renderer.upsert_skin_sprite_sheet(id, animated_frames(2, 2)).unwrap();
    let still = crate::assets::RgbaImageAsset { width: 1, height: 1, pixels: vec![0; 4] };

    renderer.upsert_image_asset(id, &still).unwrap();
    renderer.layout_pending_sprite_sheets(4096);

    assert_eq!(renderer.pending_textures.len(), 1);
    assert_eq!(renderer.pending_textures[0].width, 1);
}

#[test]
fn installing_vector_font_replaces_stale_bitmap_font_with_same_id() {
    let Some(font) = load_default_font() else { return };
    let mut renderer = Renderer::default();

    renderer.insert_bitmap_font_entry("play:0".to_string(), test_bitmap_font());
    renderer.insert_vector_font("play:0".to_string(), font);

    assert!(renderer.fonts.contains_key("play:0"));
    assert!(!renderer.bitmap_fonts.contains_key("play:0"));
}

#[test]
fn installing_bitmap_font_replaces_stale_vector_font_with_same_id() {
    let Some(font) = load_default_font() else { return };
    let mut renderer = Renderer::default();

    renderer.insert_vector_font("play:0".to_string(), font);
    renderer.insert_bitmap_font_entry("play:0".to_string(), test_bitmap_font());

    assert!(renderer.bitmap_fonts.contains_key("play:0"));
    assert!(!renderer.fonts.contains_key("play:0"));
}
