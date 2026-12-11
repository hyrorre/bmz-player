use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, mpsc};
use std::task::{Context as TaskContext, Poll, RawWaker, RawWakerVTable, Waker};
use std::thread;
#[cfg(windows)]
use std::time::Duration;
use std::time::Instant;

use ab_glyph::{Font, FontArc, FontVec, Glyph, GlyphId, PxScale, ScaleFont, point};
use anyhow::{Context, Result, anyhow};
use image::ImageEncoder;

use crate::assets::{RgbaImageAsset, load_png_rgba};
use crate::bitmap_font::{BitmapFont, load_bitmap_font};
use crate::plan::{
    Color, DrawCommand, DrawPlan, ImageSampling, Point, Rect, RectBatchCache, RectBatchCacheKey,
    RectCommand, TextAlign, TextCaret, TextGradient, TextLayer, TextOverflow, TextSegmentEnd,
    TextStyle, TextureId, UvRect,
};
use crate::scene::AppSceneSnapshot;
use crate::skin::{
    BlendMode, DynamicTimerRuntime, SkinClickHit, SkinClickTarget, SkinContext, SkinDocument,
    SkinImageSize, SkinSliderHit,
};
use crate::ui::{EguiFrame, EguiPainter};

mod font;
mod geometry;
mod gpu;
mod offscreen;
mod pipeline;
mod screenshot;
mod text;
mod texture_upload;
mod video_texture;
use texture_upload::TextureUploads;
#[path = "renderer/text/cached_builder.rs"]
mod text_cached_builder;
#[path = "renderer/text/color_glyph.rs"]
mod text_color_glyph;
#[path = "renderer/text/face.rs"]
mod text_face;
#[path = "renderer/text/layout.rs"]
mod text_layout;
#[path = "renderer/text/shaping.rs"]
mod text_shaping;
#[path = "renderer/text/styled_fallback.rs"]
mod text_styled_fallback;

pub use api::SkinRuntimeScene;
pub use font::{
    SystemFontData, load_cjk_font_fallback_data, load_font_bytes_for_coverage,
    load_japanese_font_bytes, load_system_font_data_for_coverage,
};
use font::{block_on, load_default_font_fallbacks};
#[cfg(test)]
use font::{load_default_font, load_symbol_faces};
use geometry::*;
#[cfg(windows)]
pub use offscreen::Dx12Offscreen;
pub use offscreen::{OffscreenReadback, ReadbackLayout};
pub use pipeline::GpuUploader;
use pipeline::*;
pub use screenshot::ScreenshotClipboard;
use screenshot::*;
use text::*;
use text_cached_builder::*;
use text_color_glyph::*;
pub(crate) use text_face::TextFace;
use text_face::{FaceMetrics, FaceShapedGlyph};
use text_layout::*;
use text_shaping::*;
use text_styled_fallback::*;

mod ambient;
mod api;
mod egui_surface;
use ambient::{
    AMBIENT_MAX_DESTINATIONS, AmbientResources, ambient_output_rect, ambient_texture_id,
};
pub use egui_surface::EguiSurface;
mod backend_config;
mod canvas;
mod device_loss;
mod state;
mod surface;
mod surface_recovery;
use device_loss::DeviceLoss;
use surface_recovery::{SurfaceConfigureReason, SurfaceRecovery};
pub use surface_recovery::{SurfaceFailure, SurfaceFailureKind};

#[cfg(test)]
use backend_config::auto_wgpu_backends;
pub use backend_config::{
    InternalResolutionMode, SurfacePresentationStatus, WgpuBackend, WgpuFrameLatencyMode,
    WgpuPresentMode, available_wgpu_backends,
};
use backend_config::{
    LOW_LATENCY_MAXIMUM_FRAME_LATENCY, STABLE_MAXIMUM_FRAME_LATENCY, fallback_wgpu_backends,
};
#[cfg(test)]
use canvas::{CanvasFitMode, CanvasSize};
use canvas::{CanvasRenderPolicy, CanvasViewport, GpuRenderTimings, validate_rgba_texture};
pub use canvas::{RenderFrameTimings, RenderSurfaceStatus, Renderer, SurfaceSize};
pub use state::PreparedTexture;
use state::{
    OFFSCREEN_RECT_BATCH_TEXTURE_BASE, OFFSCREEN_RECT_BATCH_TEXTURE_MAX_ENTRIES,
    OffscreenRectBatchTextureKey, PendingSpriteSheet, PendingTexture, RenderTarget, SceneTarget,
    WgpuRenderer,
};
#[cfg(test)]
use surface::resolve_maximum_frame_latency;
mod deferred;
#[cfg(test)]
use surface::resolve_wgpu_present_mode;
use surface::{
    RendererErrorScopes, configure_surface_checked, configure_surface_settings,
    screenshot_surface_usage, wgpu_present_mode_label,
};

#[cfg(test)]
#[path = "renderer/tests.rs"]
mod tests;
